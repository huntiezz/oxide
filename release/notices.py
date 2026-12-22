"""Rebuild the combined notices from the exact Cargo.lock for each shipped target."""

import json
from pathlib import Path
import subprocess
import sys

from package import TARGETS


HEADER = """Oxide {version} | Third-party software

This editor is independent of Microsoft. Product names and trademarks belong
to their owners. See LICENSE.txt for the MIT license for this project and
Code - OSS. Some declarations, snippets, default settings, language mappings,
color data and test fixtures use material from the MIT-licensed upstream.
https://github.com/microsoft/vscode/tree/5333c1dd678257d8b3d71cbd683e0923ad2d3d0d

Icons and theme data

Microsoft Codicons, copyright Microsoft Corporation, CC BY 4.0. The icon
font and glyph table are used to draw editor commands and extension icons.
The glyph table is exported as CSV. The Oxide application mark is separate.
https://github.com/microsoft/vscode-codicons
https://creativecommons.org/licenses/by/4.0/
See assets/CODICONS-LICENSE.txt in the source or CODICONS-LICENSE.txt in
the distribution. The unused upstream product marks are not the app icon.

Material Icon Theme 5.41.0, copyright 2025 Material Extensions, MIT.
See material-LICENSE.txt for source, license, atlas and mapping changes.
The themes/NOTICE.md file identifies the bundled themes and reproduces
their licenses in a sibling licenses folder. These files live under assets
in the source. Operating system fonts are loaded from the local machine.

Runtime and desktop

Release packages include Node.js, npm, TypeScript and the CSS, HTML and
JSON language servers. Their license files, source locations and notices
are included alongside the runtime. The separate Workbench distribution
has its own notices, including information about Chromium and Electron.
The website's fonts and map data are described in site/credits.txt.

Rust dependencies

The list below covers normal and build dependencies resolved from the
locked source tree for Windows x64, Linux x64 and arm64, and both macOS
architectures. The individual platform packages also include DEPENDENCIES.txt.
Libraries can be shared by multiple platforms. Names and version links
identify unmodified upstream source, including MPL-covered files. The text
identifiers refer to the full notices following this list.
"""


def references(pkg):
    base = Path(pkg["manifest_path"]).parent
    files = {path for path in base.iterdir()
             if path.name.upper().startswith(("LICENSE", "COPYING", "NOTICE", "UNLICENSE"))}
    if pkg.get("license_file"):
        files.add(base / pkg["license_file"])
    if pkg["name"] == "epaint_default_fonts":
        files.update(base.rglob("*.txt"))
    for source in sorted(files):
        if source.is_file():
            yield source.read_text(encoding="utf-8-sig", errors="replace").strip()
        elif source.is_dir():
            for child in sorted(source.rglob("*")):
                if child.is_file() and child.suffix.lower() in ("", ".md", ".txt"):
                    yield child.read_text(encoding="utf-8-sig", errors="replace").strip()


def inventory():
    packages = {}
    version = None
    for target in TARGETS:
        metadata = json.loads(subprocess.check_output([
            "cargo", "metadata", "--locked", "--format-version", "1",
            "--filter-platform", target,
        ]))
        for pkg in metadata["packages"]:
            if pkg["id"] == metadata["resolve"]["root"]:
                version = pkg["version"]
            else:
                packages[pkg["name"], pkg["version"]] = pkg
    assert version and packages
    documents = [HEADER.format(version=version)]
    sources = {}
    for (name, number), pkg in sorted(packages.items()):
        keys = [str(sources.setdefault(body, len(sources) + 1)) for body in references(pkg) if body]
        authors = ", ".join(pkg["authors"])
        lines = [f'{name} v{number}    {pkg.get("license") or ""}']
        if keys:
            lines[0] += "    texts " + ", ".join(dict.fromkeys(keys))
        if authors:
            lines.append("    " + authors)
        lines.append(f"    https://crates.io/crates/{name}/{number}")
        documents.append("\n".join(lines))
    documents.extend(f"======  {index}  ======\n{text}" for text, index in sources.items())
    print(f"{len(packages)} dependency versions, {len(sources)} distinct notices")
    return "\n\n".join(documents) + "\n"


if __name__ == "__main__":
    contents = inventory()
    target = Path("THIRD-PARTY-NOTICES.txt")
    if "--check" in sys.argv:
        if target.read_text(encoding="utf-8") != contents:
            raise SystemExit("Rebuild THIRD-PARTY-NOTICES.txt with python release/notices.py")
    else:
        target.write_bytes(contents.encode("utf-8"))

