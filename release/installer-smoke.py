#!/usr/bin/env python3
"""Verify an installer. Only --install on disposable GitHub runners changes OS state."""

import argparse
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import time

import installer as pkg
from check import test_environment
from smoke import test_installed, verify_checksum


def require_disposable_runner():
    if (os.environ.get("GITHUB_ACTIONS") != "true"
            or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
            or not os.environ.get("RUNNER_TEMP")):
        raise RuntimeError("Installation tests require a disposable GitHub-hosted CI runner")


def require_absent(paths):
    for path in paths:
        if path.exists() or path.is_symlink():
            raise RuntimeError(f"Unexpected pre-existing or leftover path: {path}")


def exercise(root, exe, tools, target, stage, files, graphical, extra=()):
    pkg.verify_files(root, files, extra)
    home = stage / "profile-check"
    home.mkdir()
    node = tools / ("node.exe" if os.name == "nt" else "bin/node")
    result = subprocess.check_output(
        [exe, "--user-data-dir", home, "--version"], cwd=home, env=test_environment(home, node),
        encoding="utf-8", timeout=30)
    if result.splitlines()[0] != "Oxide " + pkg.version():
        raise ValueError(f"Installed binary version differs from Cargo.toml: {result!r}")
    test_installed(exe, tools, target, stage, graphical)


def windows(path, target, stage, files, graphical):
    import winreg

    app_id = "{BA32C622-6ADB-40A9-84E4-0FC7B6003169}"
    uninstaller = r"Software\Microsoft\Windows\CurrentVersion\Uninstall" + "\\" + app_id + "_is1"
    verbs = [rf"Software\Classes\{kind}\shell\OxideEditor\command" for kind in ("*", "Directory")]

    def read(key, name=""):
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as handle:
                return winreg.QueryValueEx(handle, name)[0]
        except FileNotFoundError:
            return None

    def powershell(code, **env):
        return subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", code],
                                       env={**os.environ, **env}, text=True, timeout=30).strip()

    def check_shortcut(shortcut):
        if not shortcut.is_file():
            raise RuntimeError(f"Missing shortcut: {shortcut}")
        target_path = powershell("(New-Object -ComObject WScript.Shell).CreateShortcut($env:LNK).TargetPath",
                                 LNK=str(shortcut))
        if Path(target_path).resolve() != exe.resolve():
            raise RuntimeError("Shortcut targets the wrong binary")

    def inno(binary, label, *flags):
        log = stage / f"{label}.log"
        result = subprocess.run([binary, "/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES", "/SP-",
                                 "/LOG=" + str(log), *flags], timeout=300)
        if result.returncode:
            if log.is_file():
                print(log.read_text(encoding="utf-8", errors="replace")[-1400:])
            raise RuntimeError(f"Silent {label} failed, exit code {result.returncode}")

    folders = json.loads(powershell(
        "@('LocalApplicationData','Programs','DesktopDirectory') | ForEach-Object {"
        "[Environment]::GetFolderPath($_, 'DoNotVerify')} | ConvertTo-Json"))
    if not all(Path(p).is_absolute() for p in folders):
        raise RuntimeError("Cannot locate current user's application directories")
    root = Path(folders[0]) / "Programs/Oxide"
    exe = root / "oxide.exe"
    start = Path(folders[1]) / "Oxide.lnk"
    desktop = Path(folders[2]) / "Oxide.lnk"
    remove = root / "unins000.exe"
    current_path = read("Environment", "Path")
    extra = ("unins000.dat", "unins000.exe", "unins000.msg")
    require_absent([root, start, desktop])
    if read(uninstaller, "UninstallString") or any(read(k) for k in verbs):
        raise RuntimeError("An Oxide installation already exists on this runner")
    inno(path, "install")
    try:
        if read(uninstaller, "DisplayVersion") != pkg.version() or not remove.is_file():
            raise RuntimeError("Missing or incorrect per-user uninstall registration")
        if Path(read(uninstaller, "UninstallString").strip('"')) != remove:
            raise RuntimeError("Unexpected uninstaller location")
        check_shortcut(start)
        require_absent([desktop])
        if any(read(k) for k in verbs) or read("Environment", "Path") != current_path:
            raise RuntimeError("Setup changed file bindings or PATH without opting in")
        exercise(root, exe, root / "runtime", target, stage, files, graphical, extra)

        # A second install exercises upgrades and explicitly selected integrations.
        inno(path, "upgrade", "/TASKS=desktopicon,shellmenu")
        pkg.verify_files(root, files, extra)
        check_shortcut(desktop)
        for key in verbs:
            command = read(key)
            if command != f'"{exe}" "%1"':
                raise RuntimeError(f"Incorrect optional File Explorer command {key}: {command!r}")
        marker = root / "ci-user-owned.txt"
        marker.write_bytes(b"keep")
    finally:
        if remove.is_file():
            inno(remove, "uninstall")
    deadline = time.monotonic() + 30
    while remove.exists() and time.monotonic() < deadline:
        time.sleep(0.2)
    if marker.read_bytes() != b"keep":
        raise RuntimeError("Uninstall removed an unmanaged file")
    marker.unlink()
    root.rmdir()  # Must be empty apart from the synthetic user file.
    require_absent([root, start, desktop])
    if read(uninstaller, "UninstallString") or any(read(k) for k in verbs) or read("Environment", "Path") != current_path:
        raise RuntimeError("Uninstall left unexpected registry changes")


def installed_deb():
    state = subprocess.run(["dpkg-query", "-W", "-f=${Status}", pkg.DEB_NAME],
                           capture_output=True, text=True, timeout=30)
    return state.stdout if state.returncode == 0 else None


def linux(path, target, stage, files, graphical):
    root = Path("/opt/oxide")
    paths = [root] + [Path("/") / f for f in (*pkg.LINUX_FILES, pkg.LINUX_LINK, pkg.LINUX_DESKTOP)]
    require_absent(paths)
    if installed_deb() is not None:
        raise RuntimeError(f"Package {pkg.DEB_NAME} already exists on this runner")
    subprocess.run(["sudo", "-n", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install",
                    "-y", "--no-install-recommends", "--no-remove", path], check=True, timeout=300)
    try:
        if installed_deb() != "install ok installed":
            raise RuntimeError(f"dpkg did not register {pkg.DEB_NAME}")
        pkg.check_desktop(Path("/"))
        exercise(root, Path("/") / pkg.LINUX_LINK, root / "runtime", target, stage, files, graphical)
        issues = subprocess.check_output(["dpkg", "--verify", pkg.DEB_NAME], text=True, timeout=60)
        if issues.strip():
            raise ValueError(f"dpkg verification failed: {issues[:500]}")
    finally:
        subprocess.run(["sudo", "-n", "dpkg", "--purge", pkg.DEB_NAME], check=True, timeout=120)
    require_absent(paths)
    if installed_deb() is not None:
        raise RuntimeError(f"dpkg retained a stale receipt for {pkg.DEB_NAME}")


def receipt():
    result = subprocess.run(["pkgutil", "--pkg-info-plist", pkg.MAC_ID], capture_output=True, timeout=30)
    return plistlib.loads(result.stdout) if result.returncode == 0 else None


def macos(path, target, stage, files, graphical):
    app = Path("/Applications/Oxide.app")
    require_absent([app])
    if receipt() is not None:
        raise RuntimeError("An Oxide receipt already exists on this runner")
    subprocess.run(["sudo", "-n", "/usr/sbin/installer", "-pkg", path, "-target", "/"],
                   check=True, timeout=300)
    if app.resolve(strict=True) != app or app.is_symlink() or not app.is_dir():
        raise ValueError("Unexpected installation target")
    info = receipt()
    if not info or info.get("pkg-version") != pkg.version():
        raise RuntimeError("Incorrect macOS installer receipt")
    subprocess.run(["codesign", "--verify", "--strict", app], check=True, timeout=60)
    exercise(app, app / "Contents/MacOS/oxide", app / "Contents/Resources/runtime",
             target, stage, files, graphical)
    # Installer.app has no automatic uninstall. Remove only this fresh, verified
    # bundle on the disposable VM. Never recurse into another app or the profile.
    pkg.verify_files(app, files)
    subprocess.run(["sudo", "-n", "/bin/rm", "-R", "/Applications/Oxide.app"], check=True, timeout=60)
    subprocess.run(["sudo", "-n", "/usr/sbin/pkgutil", "--forget", pkg.MAC_ID], check=True, timeout=60)
    require_absent([app])
    if receipt() is not None:
        raise RuntimeError("The test receipt was not removed")


def smoke(archive, target, install, graphical):
    if install:
        require_disposable_runner()
    pkg.check_host(target)
    setup = pkg.installer_path(archive, target)
    verify_checksum(setup)
    with tempfile.TemporaryDirectory(prefix="oxide-install-test-") as directory:
        stage = Path(directory).resolve()
        _, files = pkg.restore(archive, target, stage)
        pkg.verify_installer(setup, stage, target, files)
        print(f"Verified release checksum and installer metadata for {setup.name}", flush=True)
        if install:
            run = {"win32": windows, "linux": linux, "darwin": macos}[sys.platform]
            run(setup, target, stage, files, graphical)
            print(f"Silent installation, installed runtime, CLI and removal passed on {target}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=list(pkg.TARGETS))
    parser.add_argument("archive", type=Path, help="Corresponding portable release with its .sha256 file")
    parser.add_argument("--install", action="store_true", help="Exercise installation on a disposable GitHub runner")
    parser.add_argument("--skip-window", action="store_true", help="For CI hosts without a desktop GL device")
    args = parser.parse_args()
    smoke(args.archive.resolve(), pkg.TARGETS[args.host], args.install, not args.skip_window)
