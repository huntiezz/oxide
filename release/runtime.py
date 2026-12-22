#!/usr/bin/env python3
"""Stage Node.js, TypeScript and the CSS, HTML and JSON language servers.

    python release/runtime.py win-x64 --out dist/Oxide --cache dist/downloads
    python release/runtime.py linux-x64 --out dist/linux/Oxide --cache dist/downloads
    python release/runtime.py win-x64 --out dist/Oxide --cache dist/downloads --offline --verify

No npm install, package hooks, subprocesses or native binaries run during staging.
Node includes npm and npx. TypeScript 6 ships the JavaScript tsserver expected
by the editor protocol client. All downloads are for the selected target only.
"""

import argparse
import base64
import hashlib
import io
import json
import os
from pathlib import Path
import stat
import tarfile
import tempfile
import urllib.request
import zipfile

import debugger


NODE = "24.24.0"
RELEASE = f"https://nodejs.org/dist/v{NODE}"
# From https://nodejs.org/dist/v24.24.0/SHASUMS256.txt. Update these pins only
# after checking the new release and the official checksum list.
SHA256 = {
    "win-x64": "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc",
    "win-arm64": "e182bd1026a6811c5ef22d8380dcc0bbb78006f752ee911f830f9b418e0da22f",
    "linux-x64": "dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937",
    "linux-arm64": "b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8",
    "darwin-x64": "584e8ea7a28ae61bd74d550c23883026b6febf7c0def35588a0ff62128875272",
    "darwin-arm64": "a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14",
}
TYPESCRIPT = "6.0.3"
TS_URL = f"https://registry.npmjs.org/typescript/-/typescript-{TYPESCRIPT}.tgz"
# dist.integrity from https://registry.npmjs.org/typescript/6.0.3
TS_SRI = ("sha512-y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43S"
          "soXqNuAisEf1GdCxqWcdBw==")
CHUNK = 1024 * 1024
MAX_DOWNLOAD = 100 * CHUNK


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ValueError(f"Unexpected redirect downloading {req.full_url}")


def digest(path, algorithm="sha256"):
    value = hashlib.new(algorithm)
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(CHUNK), b""):
            value.update(block)
    return value.hexdigest()


def acquire(url, algorithm, expected, cache, offline):
    """Check both fresh downloads and cached bytes against a source-controlled hash."""
    filename = url.rsplit("/", 1)[1]
    archive = cache / filename
    if archive.is_symlink():
        raise ValueError(f"Refusing a linked cache entry: {archive}")
    if archive.exists():
        if not archive.is_file() or archive.stat().st_size > MAX_DOWNLOAD:
            raise ValueError(f"Invalid cached file: {archive}")
        if digest(archive, algorithm) != expected:
            raise ValueError(f"Checksum mismatch: {archive}")
        print(f"Verified cached {filename}")
        return archive
    if offline:
        raise FileNotFoundError(f"Offline and missing {archive}")
    print(f"Fetching {url}", flush=True)
    opener = urllib.request.build_opener(NoRedirect())
    with tempfile.TemporaryDirectory(dir=cache, prefix=".download-") as directory:
        download = Path(directory) / filename
        with opener.open(url, timeout=90) as response, download.open("xb") as output:
            if response.status != 200 or response.geturl() != url:
                raise ValueError(f"Unexpected response for {url}")
            for block in iter(lambda: response.read(CHUNK), b""):
                if output.tell() + len(block) > MAX_DOWNLOAD:
                    raise ValueError(f"Archive too large: {filename}")
                output.write(block)
        if digest(download, algorithm) != expected:
            raise ValueError(f"Checksum mismatch downloading {filename}")
        download.replace(archive)
    print(f"Verified {filename}")
    return archive


def downloads(target, cache, offline):
    prefix = f"node-v{NODE}-{target}"
    url = f"{RELEASE}/{prefix}" + (".zip" if target.startswith("win-") else ".tar.gz")
    node = acquire(url, "sha256", SHA256[target], cache, offline)
    ts_hash = base64.b64decode(TS_SRI[len("sha512-"):], validate=True).hex()
    ts = acquire(TS_URL, "sha512", ts_hash, cache, offline)
    return node, ts, debugger.download(cache, offline)


def member_path(name, prefix):
    """Interpret portable archive names without honoring links or special paths."""
    root, _, rest = name.partition("/")
    if root != prefix or "\\" in rest or ":" in rest:
        raise ValueError(f"Unexpected member {name!r}")
    if any(part in ("", ".", "..") or part.endswith((" ", "."))
           for part in rest.split("/")):
        raise ValueError(f"Unsafe archive name {name!r}")
    return rest


class Bundle:
    """Stream regular files into a fresh staging directory or compare an existing one."""

    def __init__(self, base, verify):
        self.base = base
        self.verify = verify
        self.checksums = {}
        self.executables = []
        self.remaining = 320 * CHUNK

    def write(self, name, stream, size, executable=False):
        if name in self.checksums or size < 0 or size > self.remaining:
            raise ValueError(f"Unexpected archive entry {name!r}")
        self.remaining -= size
        path = self.base / name
        if executable:
            self.executables.append(name)
        checksum = hashlib.sha256()
        if self.verify:
            if (not path.is_file() or path.is_symlink() or path.stat().st_size != size
                    or not path.resolve().is_relative_to(self.base)):
                raise ValueError(f"Missing, linked or altered runtime file: {name}")
            for block in iter(lambda: stream.read(CHUNK), b""):
                checksum.update(block)
            if digest(path) != checksum.hexdigest():
                raise ValueError(f"Runtime content mismatch: {name}")
            if executable and os.name != "nt" and not path.stat().st_mode & 0o111:
                raise ValueError(f"Runtime file is not executable: {name}")
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as output:
                for block in iter(lambda: stream.read(CHUNK), b""):
                    checksum.update(block)
                    output.write(block)
                if output.tell() != size:
                    raise ValueError(f"Unexpected file length: {name}")
            if os.name != "nt":
                path.chmod(0o755 if executable else 0o644)
        self.checksums[name] = checksum.hexdigest()

    def text(self, name, text, executable=False):
        data = text.encode("utf-8")
        self.write(name, io.BytesIO(data), len(data), executable)

    def finish(self):
        manifest = "".join(f"{sha}  {path}\n" for path, sha in sorted(self.checksums.items()))
        self.text("SHA256SUMS", manifest)
        if self.verify:
            for path in self.base.rglob("*"):
                name = path.relative_to(self.base).as_posix()
                if path.is_symlink() or (not path.is_dir() and name not in self.checksums):
                    raise ValueError(f"Unexpected runtime file: {name}")


def stage_windows(archive, root, bundle):
    # Keep the distribution's own launchers and the complete npm package,
    # including transitive license notices and dotfiles. Exclude installers.
    standalone = {"node.exe", "LICENSE", "npm", "npx", "npm.cmd", "npx.cmd",
                  "npm.ps1", "npx.ps1"}
    with zipfile.ZipFile(archive) as source:
        for entry in source.infolist():
            if entry.is_dir():
                continue
            name = member_path(entry.filename, root)
            if name not in standalone and not name.startswith("node_modules/npm/"):
                continue
            if stat.S_ISLNK(entry.external_attr >> 16):
                raise ValueError(f"Unexpected ZIP link: {name}")
            with source.open(entry) as stream:
                bundle.write(name, stream, entry.file_size)


def stage_tar(archive, root, bundle, *, typescript=False, unix=True):
    with tarfile.open(archive, "r|gz") as source:
        for entry in source:
            if entry.isdir():
                continue
            name = member_path(entry.name, root)
            if typescript:
                name = "node_modules/typescript/" + name
            elif name not in ("bin/node", "LICENSE") and not name.startswith("lib/node_modules/npm/"):
                continue
            if not entry.isfile():
                raise ValueError(f"Unexpected tar member: {name}")
            with source.extractfile(entry) as stream:
                bundle.write(name, stream, entry.size, unix and bool(entry.mode & 0o111))


def stage_unix(archive, root, bundle):
    stage_tar(archive, root, bundle)
    # Node's Unix tarballs use symlinks for npm and npx. Portable launchers
    # keep these functional even when a Windows packager builds a Linux tarball.
    for command in ("npm", "npx"):
        script = f"""#!/bin/sh
bin=$(CDPATH= cd -P "$(dirname "$0")" && pwd) || exit 1
export PATH="$bin:$PATH"
exec "$bin/node" "$bin/../lib/node_modules/npm/bin/{command}-cli.js" "$@"
"""
        bundle.text("bin/" + command, script, True)


def package_version(bundle, folder, module):
    path = bundle.base / folder / "package.json"
    package = json.loads(path.read_text(encoding="utf-8"))
    if package["name"] != module:
        raise ValueError(f"Invalid {module} manifest in {folder}")
    return package["version"]


WEB_SERVERS_SHA256 = "0f51761593ebc7e6319ade6714f60ab2627f3a4311f16b90aa65f99a4f11e2cb"


def web_servers(bundle):
    """Ship the pinned Code - OSS servers without needing an installed editor."""
    base = Path(__file__).resolve().parent / "web-servers"
    raw = (base / "manifest.json").read_bytes()
    if hashlib.sha256(raw).hexdigest() != WEB_SERVERS_SHA256:
        raise ValueError("Unexpected Code - OSS server manifest")
    manifest = json.loads(raw)
    bundle.write("extensions/manifest.json", io.BytesIO(raw), len(raw))
    for relative, expected in manifest["sha256"].items():
        name = member_path("servers/" + relative, "servers")
        source = base / name
        if not source.resolve().is_relative_to(base) or digest(source) != expected:
            raise ValueError(f"Unverified server asset {name}")
        with source.open("rb") as stream:
            bundle.write("extensions/" + name, stream, source.stat().st_size)
    return {
        "version": manifest["version"], "source": manifest["upstream"],
        "manifest": "extensions/manifest.json", "sha256": WEB_SERVERS_SHA256,
        "license": "extensions/LICENSE.txt", "notices": [
            "extensions/ThirdPartyNotices.txt", "extensions/ServerNotices.txt"
        ],
    }


def stage(target, node_archive, ts_archive, debugger_archives, destination, verify):
    bundle = Bundle(destination, verify)
    windows = target.startswith("win-")
    npm_dir = ("node_modules" if windows else "lib/node_modules") + "/npm"
    prefix = f"node-v{NODE}-{target}"
    (stage_windows if windows else stage_unix)(node_archive, prefix, bundle)
    stage_tar(ts_archive, "package", bundle, typescript=True, unix=not windows)
    npm = package_version(bundle, npm_dir, "npm")
    ts_dir = "node_modules/typescript"
    if package_version(bundle, ts_dir, "typescript") != TYPESCRIPT:
        raise ValueError("Unexpected TypeScript version")
    required = [
        "node.exe" if windows else "bin/node", "LICENSE",
        "npm.cmd" if windows else "bin/npm", "npx.cmd" if windows else "bin/npx",
        npm_dir + "/LICENSE", npm_dir + "/bin/npm-cli.js", npm_dir + "/bin/npx-cli.js",
        ts_dir + "/LICENSE.txt", ts_dir + "/ThirdPartyNoticeText.txt",
        ts_dir + "/lib/tsserver.js", ts_dir + "/lib/typescript.js",
    ]
    for name in required:
        if name not in bundle.checksums:
            raise ValueError(f"Missing required file {name}")
    metadata = {
        "target": target,
        "web_language_servers": web_servers(bundle),
        "node": {
            "version": NODE, "url": RELEASE + "/" + node_archive.name,
            "sha256": SHA256[target], "checksums": RELEASE + "/SHASUMS256.txt",
            "license": "LICENSE",
        },
        "npm": {
            "version": npm, "source": "Bundled in the official Node.js archive.",
            "license": npm_dir + "/LICENSE",
            "launchers": ("Original Windows launchers." if windows else
                          "Oxide shell launchers in bin/ replace the two upstream symbolic links."),
        },
        "typescript": {
            "version": TYPESCRIPT, "url": TS_URL, "integrity": TS_SRI,
            "registry": "https://registry.npmjs.org/typescript/" + TYPESCRIPT,
            "license": ts_dir + "/LICENSE.txt", "notices": ts_dir + "/ThirdPartyNoticeText.txt",
        },
        "javascript_debugger": debugger.stage(bundle, debugger_archives, target),
        "unix_executables": sorted(bundle.executables),
    }
    bundle.text("provenance.json", json.dumps(metadata, indent=2, sort_keys=True) + "\n")
    bundle.finish()
    print(f"Node.js {NODE}, npm {npm}, TypeScript {TYPESCRIPT}, HTML/CSS/JSON, js-debug {debugger.VERSION}, {len(bundle.checksums)} files")


def main():
    parser = argparse.ArgumentParser(description="Stage or verify the pinned portable Oxide runtime.")
    parser.add_argument("target", choices=sorted(SHA256))
    parser.add_argument("--out", type=Path, required=True,
                        help="Package root. Files go under its runtime/ directory.")
    parser.add_argument("--cache", type=Path, help="Reuse verified upstream archives in this directory.")
    parser.add_argument("--offline", action="store_true", help="Only use previously downloaded archives.")
    parser.add_argument("--verify", action="store_true",
                        help="Compare installed bytes with the pinned archives without changing the runtime.")
    args = parser.parse_args()
    if args.offline and not args.cache:
        parser.error("--offline requires --cache")
    root = args.out.resolve()
    destination = root / "runtime"
    if destination.is_symlink() or destination.resolve() != destination:
        parser.error("The runtime directory must not be a symlink or junction.")
    if args.verify and not destination.is_dir():
        parser.error(f"No runtime to verify at {destination}")
    if not args.verify and destination.exists():
        parser.error("A runtime already exists. Use --verify or stage in a fresh directory.")
    if args.cache and args.cache.resolve().is_relative_to(destination):
        parser.error("Keep cached downloads outside the runtime directory.")
    root.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=root, prefix=".oxide-stage-") as temporary:
        scratch = Path(temporary)
        cache = args.cache.resolve() if args.cache else scratch
        cache.mkdir(exist_ok=True, parents=True)
        archives = downloads(args.target, cache, args.offline)
        if args.verify:
            stage(args.target, *archives, destination, True)
            print(f"Verified {destination}")
        else:
            staging = scratch / "runtime"
            staging.mkdir()
            stage(args.target, *archives, staging, False)
            staging.rename(destination)
            print(f"Staged {destination}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, tarfile.TarError, zipfile.BadZipFile) as error:
        raise SystemExit(f"Runtime staging failed: {error}")
