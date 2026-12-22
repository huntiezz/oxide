#!/usr/bin/env python3
"""Offline installer boundary tests. No setup, root privileges or downloads."""

import importlib.util
import io
import os
from pathlib import Path
import plistlib
import stat
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

RELEASE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(RELEASE))
import installer as pkg
import smoke

spec = importlib.util.spec_from_file_location("installer_smoke", RELEASE / "installer-smoke.py")
installed = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installed)


class InstallerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.stage = Path(temp.name).resolve()

    def checksum(self, path):
        digest = path.with_name(path.name + ".sha256")
        digest.write_text(f"{smoke.file_hash(path)}  {path.name}\n", encoding="utf-8")
        return digest

    def test_artifacts_match_portable_names(self):
        names = {
            "win-x64": ("Windows-x64.zip", "Windows-x64-Setup.exe"),
            "linux-x64": ("Linux-x64.tar.gz", "Linux-x64.deb"),
            "linux-arm64": ("Linux-arm64.tar.gz", "Linux-arm64.deb"),
            "darwin-x64": ("macOS-x64.zip", "macOS-x64.pkg"),
            "darwin-arm64": ("macOS-arm64.zip", "macOS-arm64.pkg"),
        }
        self.assertEqual(set(names), set(pkg.TARGETS.values()))
        for target, (archive, output) in names.items():
            source = self.stage / "test release" / ("Oxide-" + archive)
            self.assertEqual(pkg.installer_path(source, target), source.with_name("Oxide-" + output))
            with self.assertRaises(ValueError):
                pkg.installer_path(source.with_suffix(".txt"), target)

    def test_windows_setup_has_distinct_opt_in_file_and_folder_commands(self):
        script = (pkg.TEMPLATES / "oxide.iss").read_text(encoding="utf-8")
        self.assertIn("PrivilegesRequired=lowest", script)
        commands = [s for s in script.splitlines() if '\\command"; ValueType:' in s]
        self.assertEqual(len(commands), 2)
        for kind in ("*", "Directory"):
            key = rf"Software\Classes\{kind}\shell\OxideEditor\command"
            [entry] = (line for line in commands if key in line)
            self.assertIn("Root: HKCU;", entry)
            self.assertIn("Tasks: shellmenu", entry)
            self.assertIn('""%1""', entry)
        [task] = (s for s in script.splitlines() if s.startswith('Name: "shellmenu";'))
        self.assertIn("Flags: unchecked", task)

    def test_refuse_non_disposable_runner_before_any_command(self):
        with patch.object(pkg.subprocess, "run") as call:
            for environment in ({}, {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "self-hosted",
                                    "RUNNER_TEMP": str(self.stage)},
                                {"RUNNER_ENVIRONMENT": "github-hosted", "RUNNER_TEMP": str(self.stage)}):
                with patch.dict(os.environ, environment, clear=True), self.assertRaises(RuntimeError):
                    installed.smoke(self.stage / "test.zip", "win-x64", True, False)
            call.assert_not_called()

    def test_preserve_existing_install_and_unrelated_paths(self):
        existing = self.stage / "Oxide.app"
        existing.mkdir()
        (existing / "profile").write_bytes(b"untouched")
        with self.assertRaises(RuntimeError):
            installed.require_absent([existing])
        self.assertEqual((existing / "profile").read_bytes(), b"untouched")

    def test_archive_and_setup_digest_mismatch(self):
        for suffix in (".zip", ".tar.gz", ".pkg", ".deb", "-Setup.exe"):
            path = self.stage / ("Oxide" + suffix)
            path.write_bytes(b"original")
            self.checksum(path)
            smoke.verify_checksum(path)
            path.write_bytes(b"tampered")
            with self.assertRaises(ValueError):
                smoke.verify_checksum(path)

    def test_malformed_zip_is_rejected_before_extracting_anything(self):
        archive = self.stage / "windows.zip"
        for name in ("Other/bin", "Oxide/../bad", "Oxide/a\\b", "Oxide/x:alternate", "oxide/OXIDE.EXE",
                     "Oxide/OXIDE.EXE", "Oxide/linked", "Oxide/NUL.txt", "Oxide/folder*/file"):
            with self.subTest(name=name):
                with zipfile.ZipFile(archive, "w") as out:
                    out.writestr("Oxide/oxide.exe", b"sample")
                    entry = zipfile.ZipInfo(name)
                    entry.filename = name  # Preserve raw backslashes on Windows.
                    if name.endswith("/linked"):
                        entry.external_attr = (stat.S_IFLNK | 0o777) << 16
                    out.writestr(entry, b"cannot install")
                self.checksum(archive)
                with self.assertRaises(ValueError):
                    smoke.extract(archive, "win-x64", self.stage)
                self.assertFalse((self.stage / "Oxide").exists())

    def test_tar_requires_relative_regular_files_and_normal_modes(self):
        archive = self.stage / "linux.tar.gz"
        for name, kind, mode in (("Oxide/../../outside", tarfile.REGTYPE, 0o644),
                                ("Oxide/link", tarfile.SYMTYPE, 0o755),
                                ("Oxide/setuid", tarfile.REGTYPE, 0o4755)):
            with self.subTest(name=name):
                with tarfile.open(archive, "w:gz") as out:
                    entry = tarfile.TarInfo(name)
                    entry.type, entry.mode, entry.size = kind, mode, 1
                    out.addfile(entry, io.BytesIO(b"x"))
                self.checksum(archive)
                with self.assertRaises(ValueError):
                    smoke.extract(archive, "linux-x64", self.stage)
                self.assertFalse((self.stage / "Oxide").exists())

    def test_installed_payload_checks_exact_bytes_files_and_execute_bits(self):
        exe = self.stage / "oxide"
        exe.write_bytes(b"program")
        exe.chmod(0o755)
        files = pkg.payload_files(self.stage)
        extra = self.stage / "unins000.dat"
        extra.write_bytes(b"uninstall metadata")
        with self.assertRaises(ValueError):
            pkg.verify_files(self.stage, files)
        pkg.verify_files(self.stage, files, extra=(extra.name,))
        extra.unlink()
        if os.name != "nt":
            exe.chmod(0o644)
            with self.assertRaises(ValueError):
                pkg.verify_files(self.stage, files)
            exe.chmod(0o755)
        exe.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            pkg.verify_files(self.stage, files)
        exe.unlink()
        with self.assertRaises(ValueError):
            pkg.verify_files(self.stage, files)

    def test_mac_component_never_relocates_a_portable_app(self):
        app = self.stage / "portable/Oxide.app"
        app.mkdir(parents=True)
        for target, arch in (("darwin-x64", "x86_64"), ("darwin-arm64", "arm64")):
            with patch.object(pkg.subprocess, "run") as run:
                pkg.build_pkg(app, self.stage / "Oxide.pkg", target)
                first, second = [call.args[0] for call in run.call_args_list]
                self.assertEqual(first[first.index("--install-location") + 1], "/Applications")
                self.assertEqual(second[0], "productbuild")
            [component] = plistlib.loads((self.stage / "components.plist").read_bytes())
            self.assertFalse(component["BundleIsRelocatable"])
            self.assertEqual(component["RootRelativeBundlePath"], "Oxide.app")
            requirements = plistlib.loads((self.stage / "requirements.plist").read_bytes())
            self.assertEqual(requirements["arch"], [arch])

    def test_linux_dependencies_preserve_minimum_symbol_versions(self):
        linked = "shlibs:Depends=libc6 (>= 2.35), libx11-6 (>= 2:1.6)\n"
        with patch.object(pkg.subprocess, "check_output", return_value=linked):
            result = pkg.dependencies(self.stage, self.stage / "opt/oxide")
        self.assertIn("libc6 (>= 2.35)", result)
        self.assertIn("libx11-6 (>= 2:1.6)", result)
        self.assertEqual(result.count("libx11-6"), 1)
        self.assertIn("libwayland-client0", result)


if __name__ == "__main__":
    unittest.main()
