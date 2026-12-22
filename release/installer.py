#!/usr/bin/env python3
"""Build a native Oxide installer from release/package.py's verified archive.

Run on the target OS and CPU. No downloads, privileged commands or system
installation are performed by this builder. See installer-smoke.py for CI.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET

import runtime
from package import TARGETS, check_executable
from smoke import extract, file_hash, verify_checksum

TEMPLATES = Path(__file__).resolve().with_name("installer")
MAC_ID = "local.oxide.editor.pkg"
DEB_NAME = "oxide-editor"
LINUX_ARCH = {"linux-x64": "amd64", "linux-arm64": "arm64"}
LINUX_LINK = "usr/bin/oxide"
LINUX_DESKTOP = "usr/share/applications/oxide.desktop"
LINUX_FILES = {
    "usr/share/icons/hicolor/scalable/apps/oxide.svg": "oxide.svg",
    "usr/share/icons/hicolor/1024x1024/apps/oxide.png": "oxide.png",
    f"usr/share/doc/{DEB_NAME}/copyright": "LICENSE.txt",
}


def version():
    value = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8-sig"))["package"]["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", value) or any(int(v) > 65535 for v in value.split(".")):
        raise ValueError(f"Expected a numeric major.minor.patch release, got {value!r}")
    return value


def installer_path(archive, target):
    suffix, extension = (".tar.gz", ".deb") if target in LINUX_ARCH else (
        ".zip", ".pkg" if target.startswith("darwin-") else "-Setup.exe")
    if not archive.name.endswith(suffix) or not archive.name.removesuffix(suffix):
        raise ValueError(f"Expected a portable {suffix} archive")
    return archive.with_name(archive.name.removesuffix(suffix) + extension)


def check_host(target):
    cpu = {"x86_64": "x64", "amd64": "x64", "arm64": "arm64", "aarch64": "arm64"}
    system = {"win32": "win", "linux": "linux", "darwin": "darwin"}.get(sys.platform)
    if target != f"{system}-{cpu.get(platform.machine().lower())}":
        raise RuntimeError(f"Build and test this installer on a native {target} host")


def payload_files(root):
    """Fingerprint regular payload bytes and their Unix execute permissions."""
    files = {}
    if not root.is_dir() or root.is_symlink():
        raise ValueError(f"Invalid installation root {root}")
    for path in root.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"Unexpected symlink in payload: {path}")
        if path.is_dir():
            continue
        if not path.is_file():
            raise ValueError(f"Unexpected file in payload: {path}")
        mode = path.stat().st_mode
        if os.name != "nt" and mode & (stat.S_ISUID | stat.S_ISGID | 0o022):
            raise ValueError(f"Unsafe permissions on {path}")
        files[path.relative_to(root).as_posix()] = (file_hash(path), mode & 0o111)
    return files


def verify_files(root, expected, extra=()):
    actual = payload_files(root)
    for name in extra:
        actual.pop(name, None)
    if actual != expected:
        names = sorted(k for k in actual.keys() | expected.keys() if actual.get(k) != expected.get(k))
        raise ValueError(f"Installed payload differs from the verified archive: {names[:5]}")
    print(f"Verified all {len(actual)} installed files and executable modes", flush=True)


def restore(archive, target, stage):
    """Recheck the sealed archive, executable, runtime manifest and target."""
    unpacked = stage / "portable"
    unpacked.mkdir()
    exe, tools = extract(archive, target, unpacked)
    check_executable(exe, target)
    mac = target.startswith("darwin-")
    payload = unpacked / ("Oxide.app" if mac else "Oxide")
    files = payload_files(payload)
    prefix = "Contents/Resources/" if mac else ""
    if mac:
        info = plistlib.loads((payload / "Contents/Info.plist").read_bytes())
        if info["CFBundleShortVersionString"] != version() or info["CFBundleIdentifier"] != "local.oxide.editor":
            raise ValueError("Wrong macOS app ID or version")
    icon = "Oxide.icns" if mac else "oxide.ico" if target == "win-x64" else "oxide.png"
    for name in ("DEPENDENCIES.txt", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "oxide.svg", icon):
        if prefix + name not in files:
            raise ValueError(f"Missing release resource: {name}")
    metadata = json.loads((tools / "provenance.json").read_text(encoding="utf-8"))
    if (metadata["target"] != target or metadata["node"]["sha256"] != runtime.SHA256[target]
            or metadata["typescript"]["version"] != runtime.TYPESCRIPT):
        raise ValueError("The bundled runtime does not match the release target")
    manifest = {}
    for line in (tools / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
        digest, name = line.split("  ", 1)
        if name in manifest or not re.fullmatch(r"[a-f0-9]{64}", digest):
            raise ValueError("Invalid runtime manifest")
        manifest[name] = digest
    prefix += "runtime/"
    actual = {k[len(prefix):]: digest for k, (digest, _) in files.items()
              if k.startswith(prefix) and k != prefix + "SHA256SUMS"}
    if actual != manifest:
        raise ValueError("A bundled extension or runtime file was altered")
    if os.name != "nt":
        executable = {k[len(prefix):] for k, (_, mode) in files.items() if k.startswith(prefix) and mode}
        if executable != set(metadata["unix_executables"]) or not os.access(exe, os.X_OK):
            raise ValueError("Incorrect executable modes in portable release")
    return payload, files


def build_setup(payload, output):
    locations = [shutil.which("ISCC.exe")]
    for variable in ("ProgramFiles(x86)", "ProgramFiles"):
        if variable in os.environ:
            locations += [Path(os.environ[variable]) / f"Inno Setup {n}/ISCC.exe" for n in (6, 7)]
    compiler = next((Path(p).resolve() for p in locations if p and Path(p).is_file()), None)
    if not compiler:
        raise RuntimeError("Install Inno Setup 6.7+ or place ISCC.exe on PATH")
    script = payload.parent / "oxide.iss"
    shutil.copyfile(TEMPLATES / script.name, script)
    shutil.copyfile("assets/oxide.png", script.with_name("logo.png"))
    subprocess.run([compiler, "/Q", f"/DOxideVersion={version()}", "/O" + str(output.parent),
                    script], check=True, timeout=600)
    (output.parent / "Oxide-Setup.exe").replace(output)


def check_setup(path):
    # Read VERSIONINFO without executing an installer on a developer machine.
    probe = "(Get-Item -LiteralPath $env:OXIDE_SETUP_FILE).VersionInfo | Select-Object ProductName,FileVersion | ConvertTo-Json"
    info = json.loads(subprocess.check_output(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", probe],
        env={**os.environ, "OXIDE_SETUP_FILE": str(path)}, timeout=30))
    if {k: v.strip() for k, v in info.items()} != {"ProductName": "Oxide", "FileVersion": version() + ".0"}:
        raise ValueError(f"Incorrect setup version resource: {info}")


def dependencies(stage, payload):
    """Use actual ELF symbol requirements, plus winit/glutin's dlopen libraries."""
    (stage / "debian").mkdir()
    (stage / "debian/control").write_text(
        f"Source: {DEB_NAME}\n\nPackage: {DEB_NAME}\nArchitecture: any\n", encoding="ascii")
    result = subprocess.check_output(
        ["dpkg-shlibdeps", "-O", payload / "oxide", payload / "runtime/bin/node"],
        cwd=stage, text=True, timeout=90)
    linked = next(line.removeprefix("shlibs:Depends=") for line in result.splitlines()
                  if line.startswith("shlibs:Depends="))
    loaded = ("libegl1", "libgl1", "libwayland-client0", "libwayland-cursor0", "libwayland-egl1",
              "libx11-6", "libx11-xcb1", "libxcb1", "libxcb-xkb1", "libxcursor1", "libxi6",
              "libxinerama1", "libxkbcommon0", "libxkbcommon-x11-0", "libxrandr2")
    names = {item.split()[0] for item in linked.split(",")}
    return ", ".join([linked] + [dep for dep in loaded if dep not in names])


def add_desktop(root, payload):
    def copy(source, destination):
        destination.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(source, destination)
        destination.chmod(0o644)

    copy(TEMPLATES / "oxide.desktop", root / LINUX_DESKTOP)
    for name, resource in LINUX_FILES.items():
        copy(payload / resource, root / name)
    cli = root / LINUX_LINK
    cli.parent.mkdir(parents=True, exist_ok=True)
    cli.symlink_to("../../opt/oxide/oxide")


def build_deb(payload, output, target):
    stage = payload.parent.parent
    root = stage / "debian-root"
    install = root / "opt/oxide"
    shutil.copytree(payload, install)
    add_desktop(root, install)
    # The installed size is in KiB rounded up per regular file.
    kib = sum((p.stat().st_size + 1023) // 1024 if p.is_file() and not p.is_symlink() else 1
              for p in root.rglob("*"))
    control = root / "DEBIAN/control"
    control.parent.mkdir(mode=0o755)
    control.write_text(f"""Package: {DEB_NAME}
Version: {version()}
Section: devel
Priority: optional
Architecture: {LINUX_ARCH[target]}
Installed-Size: {kib}
Maintainer: Oxide contributors <huntiezz@users.noreply.github.com>
Homepage: https://oxide-editor.vercel.app
Depends: {dependencies(stage, install)}
Description: Native code editor with TypeScript and web language tools
 Oxide includes a Rust editor, a terminal, Git tools and extension support.
""", encoding="utf-8")
    checksums = []
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink() and control.parent not in path.parents:
            with path.open("rb") as stream:
                # The Debian package format calls this member md5sums. We
                # independently verify every installed byte against SHA-256.
                digest = hashlib.file_digest(stream, "md5").hexdigest()
            checksums.append(f"{digest}  {path.relative_to(root).as_posix()}\n")
    control.with_name("md5sums").write_text("".join(checksums), encoding="utf-8")
    subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "-z3", "--build", root, output],
                   check=True, timeout=600)


def check_desktop(root):
    cli = root / LINUX_LINK
    if not cli.is_symlink() or cli.resolve(strict=True) != (root / "opt/oxide/oxide").resolve():
        raise ValueError("The installed oxide command points at the wrong executable")
    desktop = root / LINUX_DESKTOP
    subprocess.run(["desktop-file-validate", desktop], check=True)
    if desktop.read_bytes() != (TEMPLATES / "oxide.desktop").read_bytes():
        raise ValueError("Installed desktop entry differs from the release template")
    for name, resource in LINUX_FILES.items():
        if file_hash(root / name) != file_hash(root / "opt/oxide" / resource):
            raise ValueError(f"Incorrect resource in package: {name}")


def check_deb(path, stage, target, files):
    for field, expected in (("Package", DEB_NAME), ("Version", version()),
                            ("Architecture", LINUX_ARCH[target])):
        actual = subprocess.check_output(["dpkg-deb", "--field", path, field], text=True).strip()
        if actual != expected:
            raise ValueError(f"Incorrect Debian {field}: {actual}")
    root = stage / "expanded"
    subprocess.run(["dpkg-deb", "--extract", path, root], check=True, timeout=120)
    verify_files(root / "opt/oxide", files)
    check_desktop(root)
    expected = {"opt/oxide/" + k for k in files} | set(LINUX_FILES) | {LINUX_DESKTOP, LINUX_LINK}
    actual = {p.relative_to(root).as_posix() for p in root.rglob("*") if not p.is_dir()}
    if expected != actual:
        raise ValueError("Debian package has unexpected files outside /opt/oxide")


def build_pkg(payload, output, target):
    stage = payload.parent.parent
    if list(payload.parent.iterdir()) != [payload]:
        raise ValueError("The macOS package may only contain Oxide.app")
    # Avoid pkgbuild's relocatable default: a parallel copy of the portable
    # archive must never be treated as an upgrade target by Installer.app.
    components = stage / "components.plist"
    components.write_bytes(plistlib.dumps([{
        "RootRelativeBundlePath": "Oxide.app",
        "BundleIsRelocatable": False,
        "BundleIsVersionChecked": True,
        "BundleHasStrictIdentifier": True,
        "BundleOverwriteAction": "upgrade",
    }]))
    requirements = stage / "requirements.plist"
    arch = "arm64" if target.endswith("-arm64") else "x86_64"
    requirements.write_bytes(plistlib.dumps({"arch": [arch]}))
    component = stage / "OxideComponent.pkg"
    subprocess.run(["pkgbuild", "--root", payload.parent, "--install-location", "/Applications",
                    "--component-plist", components, "--identifier", MAC_ID, "--version", version(),
                    "--ownership", "recommended", component], check=True, timeout=600)
    subprocess.run(["productbuild", "--product", requirements, "--package", component, output],
                   check=True, timeout=600)


def check_pkg(path, stage):
    root = stage / "expanded"
    subprocess.run(["pkgutil", "--expand", path, root], check=True, timeout=120)
    [metadata] = root.rglob("PackageInfo")
    info = ET.parse(metadata).getroot()
    fields = {"identifier": MAC_ID, "version": version(), "install-location": "/Applications"}
    if any(info.get(k) != v for k, v in fields.items()):
        raise ValueError(f"Incorrect package metadata: {info.attrib}")
    if not (root / "Distribution").is_file() or not (metadata.parent / "Payload").is_file():
        raise ValueError("Incomplete macOS product archive")


def verify_installer(path, stage, target, files):
    if target == "win-x64":
        check_setup(path)
    elif target in LINUX_ARCH:
        check_deb(path, stage, target, files)
    else:
        check_pkg(path, stage)


def build(archive, target):
    check_host(target)
    installer = installer_path(archive, target)
    # Use the system temp area so deeply nested npm files fit Win32 paths.
    with tempfile.TemporaryDirectory(prefix="oxide-builder-") as directory:
        stage = Path(directory).resolve()
        payload, files = restore(archive, target, stage)
        output = stage / installer.name
        if target == "win-x64":
            build_setup(payload, output)
        elif target in LINUX_ARCH:
            build_deb(payload, output, target)
        else:
            build_pkg(payload, output, target)
        verify_installer(output, stage, target, files)
        checksum = f"{file_hash(output)}  {installer.name}\n"
        # Rename only after verifying the output, including across volumes.
        with tempfile.TemporaryDirectory(dir=installer.parent, prefix=".oxide-installer-") as temp:
            complete = Path(temp) / installer.name
            shutil.copyfile(output, complete)
            digest = complete.with_name(complete.name + ".sha256")
            digest.write_bytes(checksum.encode("utf-8"))
            verify_checksum(complete)
            complete.replace(installer)
            digest.replace(installer.with_name(digest.name))
        print(checksum, end="")
        print(installer)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=list(TARGETS))
    parser.add_argument("archive", type=Path, help="Verified portable release with its .sha256 file")
    args = parser.parse_args()
    build(args.archive.resolve(), TARGETS[args.host])

