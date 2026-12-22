"""Ad hoc signatures for the newly built macOS tree. No identity or keychain required."""
from pathlib import Path
import sys
from release import HOST, TARGET, Release, run


def sign(release: Release):
    root = release.root.resolve(strict=True)
    if HOST != 'darwin' or root.name != 'VSCode-' + TARGET or root.parent.name != '.oxide':
        raise ValueError('Sign only a new local macOS build in its own .oxide directory')
    release.validate()
    app = release.bundle.parent
    if app.is_symlink() or app.resolve(strict=True).parent != root:
        raise ValueError('Unexpected bundle location')
    entries = list(app.rglob('*'))
    for entry in entries:
        if not entry.resolve(strict=True).is_relative_to(app):
            raise ValueError('External link in generated app')
    # Mach-O and universal binaries in both byte orders. A bundled Java
    # class also starts with CAFEBABE, so verify fat binaries via file(1).
    magic = {bytes.fromhex(value) for value in ('feedface', 'cefaedfe', 'feedfacf', 'cffaedfe')}
    fat = {bytes.fromhex(value) for value in ('cafebabe', 'bebafeca', 'cafebabf', 'bfbafeca')}
    def sign_one(item: Path):
        run('/usr/bin/codesign', '--force', '--sign', '-', '--timestamp=none', item)
    for entry in sorted(entries, key=lambda x: -len(x.parts)):
        if entry.is_symlink():
            continue
        if entry.is_dir():
            if entry.suffix in ('.framework', '.app', '.xpc', '.appex'):
                sign_one(entry)
            continue
        with entry.open('rb') as binary:
            header = binary.read(4)
        if header in fat:
            import subprocess
            if 'Mach-O' not in subprocess.check_output(['/usr/bin/file', '-b', entry], text=True):
                continue
        if header in magic or header in fat:
            sign_one(entry)
    sign_one(app)
    run('/usr/bin/codesign', '--verify', '--deep', '--strict', app)


if __name__ == '__main__':
    if len(sys.argv) != 2:
        raise SystemExit('Usage: python macos_sign.py <new .oxide/VSCode-darwin-... directory>')
    sign(Release(Path(sys.argv[1]).resolve(strict=True)))
