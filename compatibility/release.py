"""Host-specific paths and local verification for the optional Workbench."""
from dataclasses import dataclass
from pathlib import Path
import json
import platform
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
PIN = '5333c1dd678257d8b3d71cbd683e0923ad2d3d0d'
HOST = sys.platform
ARCH = {'AMD64':'x64', 'x86_64':'x64', 'arm64':'arm64', 'ARM64':'arm64', 'aarch64':'arm64'}.get(platform.machine())
if HOST not in ('darwin', 'linux', 'win32') or ARCH is None:
    raise RuntimeError('Build on a supported x64 or arm64 desktop OS')
NAME = {'win32':'Windows', 'darwin':'macOS', 'linux':'Linux'}[HOST]
TARGET = f'{HOST}-{ARCH}'
STEM = f'Oxide-Workbench-{NAME}-{ARCH}'


def run(*args, **kwargs):
    subprocess.run([str(x) for x in args], check=True, **kwargs)


@dataclass(frozen=True)
class Release:
    root: Path

    @property
    def bundle(self):
        return self.root / 'Oxide Workbench.app' / 'Contents' if HOST == 'darwin' else self.root

    @property
    def app(self):
        return self.bundle / ('Resources' if HOST == 'darwin' else 'resources') / 'app'

    @property
    def binary(self):
        return self.bundle / {'win32':'Oxide Workbench.exe', 'darwin':'MacOS/Oxide Workbench',
                              'linux':'oxide-workbench'}[HOST]

    def validate(self):
        if self.root.name not in (f'VSCode-{TARGET}', 'workbench') or not self.binary.is_file():
            raise ValueError(f'Expected an isolated {TARGET} Workbench distribution')
        for part in (self.app, self.binary):
            if not part.resolve(strict=True).is_relative_to(self.root.resolve()):
                raise ValueError('Unexpected external application path')
        product = json.loads((self.app / 'product.json').read_text('utf-8'))
        if product.get('applicationName') != 'oxide-workbench' or product.get('commit') != PIN or \
                product.get('enableTelemetry') is not False:
            raise ValueError('Expected the prepared Oxide Workbench checkout')
        return self

    def audit(self):
        self.validate()
        run('node', HERE / 'audit.mjs', self.app)
        if HOST == 'darwin':
            run('/usr/bin/codesign', '--verify', '--deep', '--strict', self.bundle.parent)

    def test(self):
        self.validate()
        cmd = ['node', HERE / 'test.mjs', self.binary]
        if HOST == 'linux' and shutil.which('xvfb-run'):
            cmd = ['xvfb-run', '-a', '--server-args=-screen 0 1600x1000x24', *cmd]
        run(*cmd)
