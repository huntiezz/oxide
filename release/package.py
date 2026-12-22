#!/usr/bin/env python3
"""Package a native Cargo build and verify the resulting release archive.

Run from the Oxide source root. The CI workflow supplies --runtime-cache,
which must contain the verified downloads prepared by check.py. Without
that flag local build.sh keeps supporting offline, system-Node builds.
"""

import argparse
import json
from pathlib import Path
import plistlib
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile

import runtime


TARGETS = {
    "x86_64-pc-windows-msvc": "win-x64",
    "x86_64-unknown-linux-gnu": "linux-x64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-apple-darwin": "darwin-x64",
    "aarch64-apple-darwin": "darwin-arm64",
}


def notices(resources, host):
    """Preserve the theme notice's relative links and include target dependencies."""
    for name in ("LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "assets/CODICONS-LICENSE.txt",
                 "assets/material-LICENSE.txt", "assets/oxide.svg"):
        shutil.copyfile(name, resources / Path(name).name)
    theme = resources / "themes"
    shutil.copytree("assets/themes/licenses", theme / "licenses")
    shutil.copyfile("assets/themes/NOTICE.md", theme / "NOTICE.md")
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host,
    ]))
    root = metadata["resolve"]["root"]
    manifest = next(pkg for pkg in metadata["packages"] if pkg["id"] == root)
    references = []
    texts = {}
    for pkg in sorted(metadata["packages"], key=lambda p: p["id"]):
        if pkg["id"] == root:
            continue
        base = Path(pkg["manifest_path"]).parent
        names = [p for p in base.iterdir()
                 if p.name.upper().startswith(("LICENSE", "COPYING", "NOTICE", "UNLICENSE"))]
        if pkg.get("license_file"):
            names.append(base / pkg["license_file"])
        refs = []
        for path in sorted(set(names)):
            if not path.is_file():
                continue
            body = path.read_text(encoding="utf-8", errors="replace").strip()
            refs.append(str(texts.setdefault(body, len(texts) + 1)))
        name, version = pkg["name"], pkg["version"]
        references.append(f'{name} {version}  {pkg.get("license") or ""}  {", ".join(refs)}\n'
                          f'https://crates.io/crates/{name}/{version}')
    references.extend(f"====== {number} ======\n{text}" for text, number in texts.items())
    (resources / "DEPENDENCIES.txt").write_text("\n\n".join(references), encoding="utf-8")
    return manifest["version"]


def check_executable(path, target):
    """Reject an accidentally cross-built binary or a missing Windows icon."""
    with path.open("rb") as stream:
        header = stream.read(4096)
    arch = target.split("-")[-1]
    if target.startswith("win-"):
        pe = struct.unpack_from("<I", header, 60)[0]
        if header[:2] != b"MZ" or header[pe:pe+6] != b"PE\x00\x00\x64\x86":
            raise ValueError(f"{path} is not a Windows x64 executable")
        ico = Path("assets/oxide.ico").read_bytes()
        count = struct.unpack_from("<H", ico, 4)[0]
        data = path.read_bytes()
        def icon_present(index):
            length, offset = struct.unpack_from("<II", ico, 14 + index * 16)
            return length > 500 and ico[offset:offset + length] in data
        if not any(icon_present(i) for i in range(count)):
            raise ValueError("Oxide icon missing from the Windows executable. Check the Windows SDK.")
    elif target.startswith("linux-"):
        machine = 62 if arch == "x64" else 183
        if header[:5] != b"\x7fELF\x02" or int.from_bytes(header[18:20], "little") != machine:
            raise ValueError(f"{path} does not match {target}")
    else:
        cpu = 7 if arch == "x64" else 12
        if header[:4] != b"\xcf\xfa\xed\xfe" or header[4] != cpu:
            raise ValueError(f"{path} does not match {target}")


def macos_app(stage, app, version):
    """Seal the final bundle only after installing resources and its runtime."""
    contents = app / "Contents"
    resources = contents / "Resources"
    iconset = stage / "Oxide.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for factor, suffix in ((1, ""), (2, "@2x")):
            pixels = str(size * factor)
            subprocess.run(["sips", "-z", pixels, pixels, "assets/oxide.png", "--out",
                            iconset / f"icon_{size}x{size}{suffix}.png"],
                           stdout=subprocess.DEVNULL, check=True)
    subprocess.run(["iconutil", "-c", "icns", iconset, "-o", resources / "Oxide.icns"], check=True)
    plist = contents / "Info.plist"
    with plist.open("wb") as stream:
        plistlib.dump(dict(
            CFBundleName="Oxide", CFBundleDisplayName="Oxide", CFBundlePackageType="APPL",
            CFBundleExecutable="oxide", CFBundleIdentifier="local.oxide.editor",
            CFBundleInfoDictionaryVersion="6.0", CFBundleIconFile="Oxide.icns",
            CFBundleVersion=version, CFBundleShortVersionString=version,
            NSHighResolutionCapable=True, NSPrincipalClass="NSApplication"), stream)
    subprocess.run(["plutil", "-lint", plist], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", app], check=True)
    subprocess.run(["codesign", "--verify", "--strict", app], check=True)


def archive(stage, folder, output, target, archives):
    """Test the exact archive going to the user, including executable modes."""
    path = stage / output.name
    restored = stage / "unpacked"
    restored.mkdir()
    mac = target.startswith("darwin-")
    linux = target.startswith("linux-")
    if mac:
        subprocess.run(["ditto", "-c", "-k", "--keepParent", folder, path], check=True)
        subprocess.run(["ditto", "-x", "-k", path, restored], check=True)
        subprocess.run(["codesign", "--verify", "--strict", restored / folder.name], check=True)
    elif linux:
        # Windows does not retain Unix mode bits. Encode the declared executable
        # list when preparing a Linux archive from a cross-compiled binary.
        executable_names = {folder.name + "/oxide"}
        if archives:
            info = json.loads((folder / "runtime/provenance.json").read_text(encoding="utf-8"))
            executable_names.update(folder.name + "/runtime/" + name for name in info["unix_executables"])

        def tar_metadata(member):
            member.mode = 0o755 if member.isdir() or member.name in executable_names else 0o644
            member.uid = member.gid = 0
            member.uname = member.gname = ""
            return member

        with tarfile.open(path, "w:gz", compresslevel=6) as result:
            result.add(folder, arcname=folder.name, filter=tar_metadata)
        with tarfile.open(path) as result:
            # This archive has just been created from the private staging tree.
            # Only restore the regular files we placed there.
            for member in result:
                if member.isdir():
                    continue
                name = runtime.member_path(member.name, folder.name)
                if not member.isfile():
                    raise ValueError(f"Unexpected tar entry {name}")
                if bool(member.mode & 0o111) != (member.name in executable_names):
                    raise ValueError(f"Incorrect tar mode: {name}")
                destination = restored / folder.name / name
                destination.parent.mkdir(exist_ok=True, parents=True)
                with result.extractfile(member) as src, destination.open("xb") as dst:
                    shutil.copyfileobj(src, dst)
                destination.chmod(member.mode & 0o777)
    else:
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as result:
            for file in sorted(folder.rglob("*")):
                if file.is_file():
                    result.write(file, file.relative_to(stage).as_posix())
        with zipfile.ZipFile(path) as result:
            result.extractall(restored)
    copied = restored / folder.name
    for source in folder.rglob("*"):
        if not source.is_file():
            continue
        packaged = copied / source.relative_to(folder)
        if runtime.digest(source) != runtime.digest(packaged):
            raise ValueError(f"Packaged file mismatch: {packaged}")
        if (linux or mac) and (source.stat().st_mode ^ packaged.stat().st_mode) & 0o111:
            raise ValueError(f"Incorrect executable permissions: {packaged}")
    if archives:
        parent = copied / "Contents" / "Resources" if mac else copied
        runtime.stage(target, archives[0], archives[1], parent / "runtime", True)
    sha = runtime.digest(path)
    path.replace(output)
    checksum = f"{sha}  {output.name}\n"
    output.with_name(output.name + ".sha256").write_bytes(checksum.encode("utf-8"))
    print(checksum, end="")
    print(output.resolve())


def package(host, binary, output, cache):
    target = TARGETS.get(host)
    if not target:
        # Keep local system-runtime builds possible on other Linux CPUs.
        if cache or "-linux-" not in host:
            raise ValueError(f"Unsupported Rust target {host}")
        target = "linux-other"
    mac = target.startswith("darwin-")
    windows = target.startswith("win-")
    if mac and sys.platform != "darwin":
        raise ValueError("A macOS host is required to create and sign an application bundle.")
    if target != "linux-other":
        check_executable(binary, target)
    output.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=output.parent, prefix=".oxide-") as directory:
        stage = Path(directory).resolve()
        folder = stage / ("Oxide.app" if mac else "Oxide")
        resources = folder / "Contents" / "Resources" if mac else folder
        executable_dir = folder / "Contents" / "MacOS" if mac else folder
        executable = executable_dir / ("oxide.exe" if windows else "oxide")
        resources.mkdir(parents=True)
        executable_dir.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(binary, executable)
        executable.chmod(0o755)
        version = notices(resources, host)
        archives = None
        if cache:
            archives = runtime.downloads(target, cache, offline=True)
            runtime.stage(target, archives[0], archives[1], resources / "runtime", False)

        if mac:
            macos_app(stage, folder, version)
        elif windows:
            shutil.copyfile("assets/oxide.ico", resources / "oxide.ico")
        else:
            shutil.copyfile("assets/oxide.png", resources / "oxide.png")
        archive(stage, folder, output, target, archives)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Package native Oxide with its icons and notices.")
    parser.add_argument("host", help="Rust host triple")
    parser.add_argument("binary", type=Path)
    parser.add_argument("--output", type=Path, help="Override the local archive filename.")
    parser.add_argument("--runtime-cache", type=Path, help="Include Node and TypeScript from pinned downloads.")
    opts = parser.parse_args()
    suffix = ".tar.gz" if "-linux-" in opts.host else ".zip"
    out = opts.output or (Path("dist") / f"oxide-{opts.host}{suffix}")
    if not out.name.endswith(suffix):
        parser.error(f"Expected archive name ending in {suffix}")
    package(opts.host, opts.binary, out, opts.runtime_cache)
