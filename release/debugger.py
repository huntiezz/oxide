"""Pin and stage the stand-alone Microsoft JavaScript debugger.

The matching release VSIX supplies ThirdPartyNotices.txt. No extension code,
install scripts, package hooks, or optional native browser modules are run or
copied from that VSIX. The debugger itself comes from the official DAP build.
The archive digests are published with the GitHub release assets.
"""

import hashlib
import io
import os
from pathlib import Path
import tarfile
import tempfile
import urllib.parse
import urllib.request
import zipfile


VERSION = "1.151.0"
RELEASE = f"https://github.com/microsoft/vscode-js-debug/releases/download/v{VERSION}/"
ASSETS = {
    f"js-debug-dap-v{VERSION}.tar.gz": "e106f4b93e28240a6d02587709c9b243b866f0fa4a2db3fc44d6e7f69bef27d4",
    f"ms-vscode.js-debug.{VERSION}.vsix": "d2192e1dc0475330b306f637e286189981f54ab498655e746a4d81aa3758a4a1",
}
NOTICES_SHA256 = "0362a5a36749e24e92ab852b802c309f1ff10b17ff2b5115e4faa676f50e5e83"
LIMIT = 4 * 1024 * 1024
ENTRY = "js-debug/src/dapDebugServer.js"
# Only these regular files from the verified DAP release are shipped.
# Browser app-container binaries, screenshots and development files are omitted.
FILES = frozenset("js-debug/" + name for name in (
    "LICENSE",
    "package.nls.json",
    "src/bootloader.js",
    "src/chromehash_bg.wasm",
    "src/dapDebugServer.js",
    "src/diagnosticTool.css",
    "src/diagnosticTool.js",
    "src/fsWorker.js",
    "src/hash.js",
    "src/renameWorker.js",
    "src/targets/node/terminateProcess.sh",
    "src/ui/basic-wat.configuration.json",
    "src/ui/basic-wat.tmLanguage.json",
    "src/vendor/acorn-loose.js",
    "src/vendor/acorn.js",
    "src/watchdog.js",
))


class _ReleaseRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        dest = urllib.parse.urlsplit(newurl)
        if dest.scheme != "https" or dest.netloc not in {
            "release-assets.githubusercontent.com", "objects.githubusercontent.com",
            "github-releases.githubusercontent.com", "github.com",
        }:
            raise ValueError("Unexpected debugger download redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def _verify(path, expected):
    if (path.is_symlink() or not path.is_file() or path.stat().st_size > LIMIT
            or hashlib.sha256(path.read_bytes()).hexdigest() != expected):
        raise ValueError(f"Unverified JavaScript debugger archive: {path.name}")


def download(cache: Path, offline=False):
    """Fetch or verify both release assets. Also used in offline packaging."""
    cache = Path(cache)
    cache.mkdir(parents=True, exist_ok=True)
    opener = urllib.request.build_opener(_ReleaseRedirect())
    paths = []
    for name, expected in ASSETS.items():
        dest = cache / name
        if not dest.exists() and not offline:
            with tempfile.TemporaryDirectory(dir=cache, prefix=".js-debug-") as work:
                tmp = Path(work) / name
                with opener.open(RELEASE + name, timeout=90) as response:
                    if response.status != 200:
                        raise ValueError(f"Unexpected response downloading {name}")
                    raw = response.read(LIMIT + 1)
                if len(raw) > LIMIT:
                    raise ValueError(f"Excessive JavaScript debugger archive: {name}")
                tmp.write_bytes(raw)
                _verify(tmp, expected)
                os.replace(tmp, dest)
        _verify(dest, expected)
        paths.append(dest)
    return tuple(paths)


def stage(bundle, archives, target):
    """Write into runtime.Bundle and return a provenance.json record."""
    dap, vsix = map(Path, archives)
    for path, (name, expected) in zip((dap, vsix), ASSETS.items()):
        if path.name != name:
            raise ValueError("Unexpected JavaScript debugger asset")
        _verify(path, expected)
    files = set()
    license_hash = None
    with tarfile.open(dap, "r:gz") as archive:
        for entry in archive:
            if entry.name not in FILES:
                continue
            if (not entry.isfile() or entry.name in files
                    or not 0 < entry.size <= LIMIT):
                raise ValueError(f"Invalid JavaScript debugger member: {entry.name}")
            files.add(entry.name)
            with archive.extractfile(entry) as stream:
                raw = stream.read()
            if len(raw) != entry.size:
                raise ValueError("Truncated JavaScript debugger member")
            if entry.name == "js-debug/LICENSE":
                license_hash = hashlib.sha256(raw).digest()
            script = entry.name.endswith("/terminateProcess.sh")
            bundle.write(entry.name, io.BytesIO(raw), entry.size,
                         executable=script and not target.startswith("win-"))
    if files != FILES:
        raise ValueError(f"Missing debugger files: {sorted(FILES - files)}")
    with zipfile.ZipFile(vsix) as archive:
        if hashlib.sha256(archive.read("extension/LICENSE.txt")).digest() != license_hash:
            raise ValueError("Debugger and extension licenses differ")
        notices = archive.read("extension/ThirdPartyNotices.txt")
    if hashlib.sha256(notices).hexdigest() != NOTICES_SHA256:
        raise ValueError("Unexpected JavaScript debugger third-party notices")
    bundle.write("js-debug/ThirdPartyNotices.txt", io.BytesIO(notices), len(notices))
    # These are CommonJS bundles. Without a local boundary Node inherits the
    # package type of an unrelated project containing a portable installation.
    bundle.text("js-debug/package.json", '{"private":true,"type":"commonjs"}\n')
    return {
        "version": VERSION,
        "url": RELEASE + dap.name,
        "sha256": ASSETS[dap.name],
        "entry": ENTRY,
        "license": "js-debug/LICENSE",
        "notices": "js-debug/ThirdPartyNotices.txt",
        "notices_source": RELEASE + vsix.name,
        "notices_source_sha256": ASSETS[vsix.name],
    }

