"""Ad hoc signatures for the newly built macOS tree. No identity or keychain required."""
import hashlib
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
    # The Node-API checksum module has embedded source paths from its own CI.
    # Check the unsigned upstream artifact before ad hoc signing updates Mach-O.
    checksums = {
        'arm64': '32039b02cd2521990fb8a2d81b7bbf20eb5e6e82280ee467f95e7ab9390c4909',
        'x64': '420dd73e647470fcd0e2f06769494a769410b9743fc24b409299d41717dcb541',
    }
    arch = TARGET.rsplit('-', 1)[-1]
    crc_dir = release.app / 'node_modules/oxide-ovsx-sign/node_modules/@node-rs' / f'crc32-darwin-{arch}'
    original = crc_dir / f'crc32.darwin-{arch}.node'
    if hashlib.sha256(original.read_bytes()).hexdigest() != checksums[arch]:
        raise ValueError('Unexpected pre-signing checksum module')
    # Microsoft's precompiled resolver includes the upstream Azure Cargo root
    # in the runner scratch folder. Verify the complete npm binary before
    # codesign rewrites the Mach-O signature and its digest changes.
    resolver = release.app / 'node_modules.asar.unpacked/@vscode' / f'os-proxy-resolver-darwin-{arch}'
    resolvers = {
        'arm64': '6246763c418c25c2d0f99c2416b9f600ae62bc5416adb3a36912952be6047571',
        'x64': '144b199db0e585ae329103060ab88ad06c5e1eba5f0be3eaf28a9765b553dca6',
    }
    if hashlib.sha256((resolver / 'os_proxy_resolver.node').read_bytes()).hexdigest() != resolvers[arch]:
        raise ValueError('Unexpected pre-signing proxy resolver')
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
