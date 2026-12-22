"""Build, extract and re-test a ZIP of the current desktop host's Workbench."""
import hashlib
import os
from pathlib import Path
import stat
import sys
import tempfile
import zipfile
from release import HOST, Release, run


def member_name(root: Path, path: Path):
    relative = path.relative_to(root).as_posix()
    return 'workbench/' + relative + ('/' if path.is_dir() and not path.is_symlink() else '')


def archive(root: Path, dest: Path):
    root = root.resolve(strict=True)
    dest = dest.resolve()
    checksum = dest.with_name(dest.name + '.sha256')
    if dest.exists() or checksum.exists() or dest.suffix.lower() != '.zip' or root in dest.parents:
        raise ValueError('Use a new ZIP path outside the installation')
    Release(root).audit()
    files = sorted(root.rglob('*'))
    entries = [(member_name(root, path), path) for path in files]
    if len(set(name.casefold() for name, _ in entries)) != len(entries):
        raise ValueError('Duplicate case-insensitive paths')
    dest.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(dest, 'x', zipfile.ZIP_DEFLATED, compresslevel=7) as package:
        for name, path in entries:
            if path.is_symlink():
                target = os.readlink(path)
                if HOST != 'darwin' or os.path.isabs(target) or not path.resolve(strict=True).is_relative_to(root):
                    raise ValueError('Unexpected external link in release')
                info = zipfile.ZipInfo(name)
                info.create_system = 3
                info.external_attr = (stat.S_IFLNK | 0o777) << 16
                package.writestr(info, os.fsencode(target))
            else:
                package.write(path, name)
    # Work in a new location beside the original distribution. Keep the
    # extracted files available for inspection and launch only this build.
    scratch = Path(tempfile.mkdtemp(prefix='check-', dir=root.parent))
    print('Verifying an isolated extraction in', scratch, flush=True)
    with zipfile.ZipFile(dest) as package:
        if package.namelist() != [name for name, _ in entries] or package.testzip() is not None:
            raise OSError('ZIP validation failed')
        if HOST == 'win32':
            package.extractall(scratch)
        elif HOST == 'darwin':
            run('/usr/bin/ditto', '-x', '-k', dest, scratch)
        else:
            run('unzip', '-q', dest, '-d', scratch)
    for name, path in entries:
        extracted = scratch / name
        if path.is_symlink():
            if not extracted.is_symlink() or os.readlink(path) != os.readlink(extracted):
                raise OSError('Symlink extraction failed for ' + name)
        elif extracted.is_symlink() or path.is_dir() != extracted.is_dir():
            raise OSError('Unexpected extracted entry ' + name)
        elif path.is_file():
            if path.stat().st_size != extracted.stat().st_size:
                raise OSError('Unexpected extracted size for ' + name)
            if HOST != 'win32' and (path.stat().st_mode ^ extracted.stat().st_mode) & 0o111:
                raise OSError('Executable permissions lost for ' + name)
    release = Release(scratch / 'workbench')
    release.audit()
    release.test()
    with dest.open('rb') as content:
        digest = hashlib.file_digest(content, 'sha256').hexdigest()
    with checksum.open('x', encoding='ascii', newline='\n') as report:
        report.write(f'{digest}  {dest.name}\n')
    print(f'{len(entries)} entries, {dest.stat().st_size} bytes')
    print(digest, dest.name)


if __name__ == '__main__':
    if len(sys.argv) != 3:
        raise SystemExit('Usage: python archive.py <built distribution> <new ZIP path>')
    archive(Path(sys.argv[1]), Path(sys.argv[2]))
