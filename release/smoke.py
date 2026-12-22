"""Launch the *extracted* package with an isolated home and the Aurora project."""

import argparse
import hashlib
import json
import math
import os
import re
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile

from check import test_environment, test_runtime
from package import check_executable, TARGETS
from runtime import member_path


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_checksum(archive):
    digest = archive.with_name(archive.name + ".sha256").read_text(encoding="utf-8").split(maxsplit=1)
    if not digest or len(digest[0]) != 64 or digest[0] != file_hash(archive):
        raise ValueError("The package checksum does not match")


def extract(archive, target, stage):
    verify_checksum(archive)
    if not target.startswith("linux-"):
        root = "Oxide.app" if target.startswith("darwin-") else "Oxide"
        # ditto puts its AppleDouble sidecars under __MACOSX.
        with zipfile.ZipFile(archive) as package:
            seen = set()
            for item in package.infolist():
                name = item.filename.removesuffix("/")
                if item.orig_filename != item.filename or any(ord(c) < 32 for c in name):
                    raise ValueError(f"Ambiguous ZIP name: {item.orig_filename!r}")
                if target.startswith("win-") and any(
                        re.fullmatch(r"(?i)CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]", part.split(".")[0])
                        or any(c in part for c in '<>"|?*') for part in name.split("/")):
                    raise ValueError(f"Reserved Windows name: {name}")
                base = "__MACOSX" if root == "Oxide.app" and name.split("/")[0] == "__MACOSX" else root
                if not item.is_dir() or name != base:
                    member_path(name, base)
                mode = stat.S_IFMT(item.external_attr >> 16)
                if name.casefold() in seen or mode not in (0, stat.S_IFDIR, stat.S_IFREG):
                    raise ValueError(f"Unexpected ZIP entry: {name}")
                seen.add(name.casefold())
    if target.startswith("darwin-"):
        subprocess.run(["ditto", "-x", "-k", archive, stage], check=True)
        app = stage / "Oxide.app"
        subprocess.run(["codesign", "--verify", "--strict", app], check=True)
        return app / "Contents/MacOS/oxide", app / "Contents/Resources/runtime"
    if target.startswith("win-"):
        with zipfile.ZipFile(archive) as package:
            package.extractall(stage)
        return stage / "Oxide/oxide.exe", stage / "Oxide/runtime"
    with tarfile.open(archive, "r:gz") as package:
        for member in package:
            if member.isdir():
                continue
            path = stage / "Oxide" / member_path(member.name, "Oxide")
            if not member.isfile() or member.mode not in (0o644, 0o755):
                raise ValueError("Unexpected archive member")
            path.parent.mkdir(parents=True, exist_ok=True)
            with package.extractfile(member) as source, path.open("xb") as output:
                shutil.copyfileobj(source, output)
            path.chmod(member.mode & 0o777)
    return stage / "Oxide/oxide", stage / "Oxide/runtime"


def cli_test(exe, home, env):
    """Run real CLI commands without touching the invoking user's home."""
    def run(*options, ok=True):
        result = subprocess.run(
            [exe, "--user-data-dir", home / "data", *options],
            cwd=home, env=env, timeout=30, check=False,
            text=True, encoding="utf-8", capture_output=True,
        )
        if (result.returncode == 0) != ok:
            raise RuntimeError(f"Unexpected result from {options[0]}: {result.stderr[:250]}")
        return result.stdout.strip()

    fixture = Path("examples/hello-oxide-1.0.0.vsix").resolve()
    identifier = "oxide-examples.hello-oxide"
    if not run("--version").startswith("Oxide ") or "--install-extension" not in run("--help"):
        raise ValueError("Missing version or help")
    if run("--list-extensions"):
        raise ValueError("A new profile must have no personal extensions")
    run("--install-extension", fixture)
    if run("--list-extensions", "--show-versions") != identifier + "@1.0.0":
        raise ValueError("Cannot list the installed fixture")
    installed = Path(run("--locate-extension", identifier))
    if installed.resolve() != (home / "data" / "extensions" / identifier).resolve():
        raise ValueError("Bad extension path")
    if run("--profile", "Second", "--list-extensions"):
        raise ValueError("Extensions leaked between profiles")
    run("--profile", "../escape", "--list-extensions", ok=False)
    run("--uninstall-extension", identifier)
    if installed.exists() or run("--list-extensions"):
        raise ValueError("The test extension was not removed")
    print("Native CLI, profile isolation, offline VSIX installation and removal passed", flush=True)


def smoke(archive, host, graphical):
    target = TARGETS[host]
    with tempfile.TemporaryDirectory(prefix="oxide-smoke-") as directory:
        stage = Path(directory).resolve()
        exe, runtime = extract(archive, target, stage)
        test_installed(exe, runtime, target, stage, graphical)


def test_installed(exe, runtime, target, stage, graphical):
    """Exercise an on-disk installation through the same checks as a portable archive."""
    check_executable(exe, target)
    home = stage / "home"
    home.mkdir()
    node = runtime / ("node.exe" if os.name == "nt" else "bin/node")
    env = test_environment(home, node)
    if sys.platform.startswith("linux"):
        for name in ("DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "LIBGL_ALWAYS_SOFTWARE"):
            if name in os.environ:
                env[name] = os.environ[name]
    test_runtime(node, runtime, env, home)
    cli_test(exe, home, env)
    if not graphical:
        return

    project = stage / "aurora"
    shutil.copytree("examples/aurora", project)
    source = project / "src/animation.ts"
    before = file_hash(source)
    report = home / "report.json"
    startup = None
    if os.name == "nt":
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = subprocess.SW_HIDE
    subprocess.run([exe, "--user-data-dir", home / "data", "--benchmark", report, project, source],
                   cwd=home, env=env, timeout=60, check=True, startupinfo=startup)
    if file_hash(source) != before:
        raise RuntimeError("The typing test changed its input file")
    data = json.loads(report.read_bytes())
    if data["input_events"] < 10 or data["frames"] < 10 or data["width"] < 400:
        raise RuntimeError("The real window did not exercise enough typing frames")
    if not all(math.isfinite(value) and value > 0 for value in data.values()):
        raise RuntimeError("The typing benchmark contains invalid timing results")
    print("Native window and typing passed", json.dumps(data, sort_keys=True), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=list(TARGETS))
    parser.add_argument("archive", type=Path)
    parser.add_argument("--skip-window", action="store_true", help="For CI hosts without a desktop GL device.")
    args = parser.parse_args()
    smoke(args.archive.resolve(), args.host, not args.skip_window)
