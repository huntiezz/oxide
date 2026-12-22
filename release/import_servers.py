#!/usr/bin/env python3
"""Refresh the standalone web servers used in all native bundles.

Run after building the pinned Code - OSS checkout with source maps enabled.
This consumes artifacts and license files only. It never imports third-party JS.
"""
from pathlib import Path
import argparse
import hashlib
import json
import re
import subprocess

COMMIT = "5333c1dd678257d8b3d71cbd683e0923ad2d3d0d"
UPSTREAM = "https://github.com/microsoft/vscode/tree/" + COMMIT
SERVERS = ("css", "html", "json")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def generate(src, app, output):
    revision = subprocess.check_output(["git", "-C", src, "rev-parse", "HEAD"], text=True).strip()
    if revision != COMMIT:
        raise ValueError(f"Expected {COMMIT}, found {revision}")
    if not json.loads((app / "package.json").read_text(encoding="utf-8"))["version"].startswith("1.151.1"):
        raise ValueError("Expected a 1.151.1 build")
    result = {}
    packages = {"path-browserify@1.0.1", "vscode-uri@3.2.0"}
    for language in SERVERS:
        file = f"{language}-language-features/server/dist/node/{language}ServerMain.js"
        bundle = app / "extensions" / file
        source = bundle.read_bytes()
        if not source.startswith(b"import ") or any(marker in source.lower() for marker in
                                                      (b":\\\\users\\\\", b":/users/", b"/home/", b"/users/")):
            raise ValueError(f"Unexpected module format or local path in {file}")
        # The source maps are intentionally omitted from the portable package.
        data = re.sub(rb"\n//# sourceMappingURL=[\w.]+\.js\.map\s*\Z", b"\n", source)
        if b"//# sourceMappingURL=" in data:
            raise ValueError(f"Unrecognized source map URL in {file}")
        result[file] = data
        mapping = json.loads(bundle.with_suffix(".js.map").read_bytes())
        for path in mapping["sources"]:
            match = re.search(r"/\.pnpm/([^/]+)/node_modules/", path)
            if match:
                packages.add(match[1])

    # The source maps include vscode-uri's own bundled path-browserify.
    # Preserve the texts and versions for each transitive package as well.
    result["LICENSE.txt"] = (src / "LICENSE.txt").read_bytes()
    result["ThirdPartyNotices.txt"] = (src / "ThirdPartyNotices.txt").read_bytes()
    notices = []
    for package in sorted(packages):
        if not re.fullmatch(r"@?[A-Za-z0-9+_.-]+@[0-9][A-Za-z0-9+_.-]*", package):
            raise ValueError("Unexpected package key")
        name, version = package.rsplit("@", 1)
        name = name.replace("+", "/")
        root = src / "node_modules/.pnpm" / package / "node_modules" / name
        manifest = json.loads((root / "package.json").read_text(encoding="utf-8"))
        if (manifest["name"], manifest["version"]) != (name, version):
            raise ValueError("Package tuple mismatch")
        if name == "@vscode/l10n" and manifest.get("license") == "MIT":
            license_text = (src / "LICENSE.txt").read_text(encoding="utf-8-sig")
        else:
            license_file = next(p for p in root.iterdir()
                                if p.is_file() and p.name.lower().startswith(("license", "licence", "copying")))
            license_text = license_file.read_text(encoding="utf-8-sig")
        notices.append(f"{name} {version}\n\n{license_text.strip()}\n")
    result["ServerNotices.txt"] = ("\n" + "-" * 70 + "\n\n").join(notices).encode("utf-8")
    result["package.json"] = b'{"type":"module","private":true}\n'
    entries = {path: sha(data) for path, data in result.items()}
    manifest = {"upstream": UPSTREAM, "version": "1.151.1", "sha256": entries}
    result["manifest.json"] = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")
    output.mkdir(parents=True, exist_ok=True)
    for name, data in result.items():
        dest = output / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(data)
    print("Web language services manifest", sha(result["manifest.json"]))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("checkout", type=Path)
    cli.add_argument("app", type=Path, help="Built resources/app directory")
    cli.add_argument("--out", type=Path, default=Path(__file__).parent / "web-servers")
    args = cli.parse_args()
    generate(args.checkout.resolve(), args.app.resolve(), args.out.resolve())
