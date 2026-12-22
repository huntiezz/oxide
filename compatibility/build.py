"""Build the optional Workbench from a fresh local checkout on the current host."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from archive import archive
from release import HERE, HOST, PIN, STEM, TARGET, Release, run


def executable(name):
    result = shutil.which(name + '.cmd' if HOST == 'win32' else name)
    if not result:
        raise RuntimeError(f'Missing executable {name}')
    return result


def build(dest: Path, parent: Path, online: bool):
    dest = dest.resolve()
    target = dest / (STEM + '.zip')
    if target.exists() or target.with_name(target.name + '.sha256').exists():
        raise ValueError('Provide a fresh destination for the release ZIP')
    if not parent.is_dir():
        raise ValueError('Specify an existing parent directory for a fresh checkout')
    root = Path(tempfile.mkdtemp(prefix='ox-', dir=parent)).resolve()
    src = root / 'src'
    print('Disposable build directory', root, flush=True)
    pnpm = executable('pnpm')
    if subprocess.check_output(['node', '-p', 'process.versions.node'], text=True).strip() != '24.22.3':
        raise RuntimeError('Expected upstream Node 24.22.3')
    if subprocess.check_output([pnpm, '--version'], text=True).strip() != '12.26.0':
        raise RuntimeError('Expected upstream pnpm 12.26.0')
    run('git', '-c', 'core.longpaths=true', 'clone', '--depth=1', '--branch', '1.151.1',
        '--single-branch', '--config', 'core.autocrlf=false', '--config', 'core.longpaths=true',
        'https://github.com/microsoft/vscode.git', src)
    if subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=src, text=True).strip() != PIN:
        raise ValueError('Unexpected upstream commit')
    env = dict(os.environ)
    env.update({
        'DO_NOT_TRACK':'1', 'PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD':'1', 'VSCODE_SKIP_PRELAUNCH':'1',
        'VSCODE_SEQUENTIAL_NATIVE_INSTALLS':'1', 'PNPM_CONFIG_CHILD_CONCURRENCY':'2',
        'PNPM_CONFIG_NETWORK_CONCURRENCY':'10', 'PNPM_CONFIG_ENABLE_PRE_POST_SCRIPTS':'true',
        'PNPM_CONFIG_SIDE_EFFECTS_CACHE':'false', 'PNPM_CONFIG_SIDE_EFFECTS_CACHE_READONLY':'false',
        'PNPM_CONFIG_FROZEN_LOCKFILE':'true', 'PNPM_CONFIG_VERIFY_DEPS_BEFORE_RUN':'false',
        'PNPM_CONFIG_VIRTUAL_STORE_DIR_MAX_LENGTH':'45', 'PNPM_CONFIG_FETCH_RETRIES':'2',
        'npm_config_python':sys.executable, 'npm_config_jobs':'2', 'NUMBER_OF_PROCESSORS':'4',
        'NODE_OPTIONS':'--max-old-space-size=4056', 'GOMAXPROCS':'2',
        'PNPM_CONFIG_STORE_DIR':str(root / 'store'), 'PNPM_CONFIG_CACHE_DIR':str(root / 'pnpm-cache'),
        'npm_config_cache':str(root / 'npm-cache'), 'npm_config_devdir':str(root / 'headers'),
        'VSCODE_NODE_GYP_HOME':str(root / 'headers'), 'ELECTRON_CACHE':str(root / 'electron-cache')
    })
    if HOST == 'win32':
        env.update({'npm_config_msvs_version':'2026', '_LINK_':'/PDBALTPATH:%_PDB%'})
    elif HOST == 'darwin':
        env['GOMEMLIMIT'] = '2100MiB'
    def step(*args):
        run(*args, cwd=src, env=env)
    step(pnpm, 'install', '--frozen-lockfile')
    step('node', HERE / 'prepare.mjs', '--check')
    step('node', HERE / 'prepare.mjs')
    step('node', HERE / 'prepare.mjs', '--verify')
    step('node', HERE / 'material.mjs')
    step('node', HERE / 'open-vsx.mjs')
    step(pnpm, 'run', 'gulp', 'vscode-' + TARGET + '-min')
    release = Release(src / '.oxide' / ('VSCode-' + TARGET)).validate()
    step('node', HERE / 'package.mjs', release.app)
    if HOST == 'darwin':
        from macos_sign import sign
        sign(release)
    step('node', '--test', HERE / 'test/bridge.test.cjs', HERE / 'test/collectors.test.mjs')
    if online:
        run('node', HERE / 'gallery.mjs', release.binary)
    archive(release.root, target)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--build-parent', type=Path, default=Path(tempfile.gettempdir()))
    parser.add_argument('--gallery', action='store_true', help='Also verify a real Open VSX theme install')
    args = parser.parse_args()
    build(args.output, args.build_parent.resolve(), args.gallery)
