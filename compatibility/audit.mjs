// Read-only release audit. No dependency installation and no network access.
import assert from 'node:assert/strict';
import {
    readFileSync as read, existsSync as exists, readdirSync, openSync, readSync, closeSync,
    statSync, realpathSync
} from 'node:fs';
import {basename, dirname, join, relative, resolve, isAbsolute, sep} from 'node:path';
import {createHash} from 'node:crypto';
import {homedir} from 'node:os';
import {desktopIcons} from './icons.mjs';
import {verifyIcons} from './material.mjs';
import {verifyVerifier} from './open-vsx.mjs';

if(process.argv.length!==3) throw Error('Usage: node audit.mjs <built resources/app>');
const app=realpathSync(resolve(process.argv[2]));
const product=JSON.parse(read(join(app,'product.json')));
const pkg=JSON.parse(read(join(app,'package.json')));
assert.equal(product.applicationName,'oxide-workbench');
assert.equal(product.commit,'5333c1dd678257d8b3d71cbd683e0923ad2d3d0d');
assert.equal(product.version,'1.151.1-oss');
assert.equal(pkg.version,product.version);
assert.equal(pkg.name,product.nameShort);
assert.equal(product.enableTelemetry,false);
assert.equal(product.removeTelemetryMachineId,true);
assert.equal(product.extensionsGallery.serviceUrl,'https://open-vsx.org/vscode/gallery');
assert.equal(product.extensionsGallery.extensionUrlTemplate,'https://open-vsx.org/vscode/gallery/{publisher}/{name}/latest');
for(const key of ['aiConfig','ariaKey','appCenter','crashReporter','telemetryEndpoint','tasConfig','updateUrl'])
    assert.ok(!(key in product),'Unexpected service configuration '+key);
for(const dependency of ['@vscode/deviceid','@microsoft/1ds-core-js','@microsoft/1ds-post-js','tas-client'])
    assert.ok(!(dependency in pkg.dependencies),'Unexpected dependency '+dependency);

const bundle=dirname(dirname(app));
const windows=exists(join(bundle,'Oxide Workbench.exe'));
const mac=exists(join(bundle,'MacOS','Oxide Workbench'));
const dist=mac?dirname(dirname(bundle)):bundle;
if(mac) {
    assert.equal(basename(dirname(bundle)),'Oxide Workbench.app');
    assert.match(basename(dist),/^(?:VSCode-darwin-(?:arm64|x64)|workbench)$/);
}
const binary=join(bundle,windows?'Oxide Workbench.exe':mac?'MacOS/Oxide Workbench':'oxide-workbench');
verifyVerifier(join(app,'node_modules','oxide-ovsx-sign'));
const extension=join(app,'extensions','oxide-defaults');
assert.ok(statSync(binary).isFile());
const icons=desktopIcons();
const manifest=JSON.parse(read(join(extension,'package.json')));
assert.equal(manifest.contributes.configurationDefaults['workbench.iconTheme'],'oxide-material');
assert.equal(manifest.contributes.configurationDefaults['workbench.colorTheme'],'Dark 2026');
assert.equal(verifyIcons(extension,{packaged:true}).icons.size,1261);
for(const name of ['extension.cjs','launch.cjs'])
    assert.ok(read(join(extension,name)).equals(read(new URL(name,import.meta.url))),'Bridge mismatch '+name);
for(const name of ['LICENSE.txt','ThirdPartyNotices.txt','OXIDE-NOTICES.txt'])
    assert.ok(statSync(join(app,name)).size>500,'Missing notice '+name);
assert.match(read(join(app,'LICENSE.txt'),'utf8'),/Microsoft Corporation/);
assert.match(read(join(extension,'LICENSE.txt'),'utf8'),/Permission is hereby granted/);
assert.ok(!exists(join(app,'node-compile-cache')));
const titleIcon=read(join(app,'out/vs/workbench/browser/media/code-icon.svg'),'utf8');
for(const token of ['>Oxide</title>','#ff8156','#fc4128','#ff6036','#eb361b'])
    assert.ok(titleIcon.includes(token),'Wrong workbench icon');
for(const folder of readdirSync(join(app,'extensions'),{withFileTypes:true})) {
    if(!folder.isDirectory()) continue;
    const filename=join(app,'extensions',folder.name,'package.json');
    if(!exists(filename)) continue;
    const metadata=JSON.parse(read(filename));
    assert.ok(!metadata.aiKey,'Instrumentation key remains in '+folder.name);
    for(const id of ['@vscode/extension-telemetry','vscode-tas-client'])
        assert.ok(!metadata.dependencies?.[id],'Collector dependency in '+folder.name);
}
const checksums=Object.entries(product.checksums);
assert.ok(checksums.length>=10);
for(const [name,expected] of checksums) {
    const file=resolve(app,'out',name);
    assert.ok(file.startsWith(join(app,'out')+sep));
    const hash=createHash('sha256').update(read(file)).digest('base64').replace(/=+$/,'');
    assert.equal(hash,expected,'Upstream integrity check '+name);
}

// The Electron ASAR header contains a directory tree. Inspect it directly
// rather than trusting package.json or the unpacked dependency directories.
const asar=openSync(join(app,'node_modules.asar'),'r');
try {
    const header=Buffer.alloc(16);
    assert.equal(readSync(asar,header),header.length);
    const length=header.readUInt32LE(12);
    assert.ok(length>0 && length<32*1024*1024,'Invalid ASAR header');
    const data=Buffer.alloc(length);
    assert.equal(readSync(asar,data),length);
    const modules=JSON.parse(data).files;
    assert.ok(!modules['@vscode']?.files?.deviceid && !modules['tas-client']);
    for(const name of Object.keys(modules['@microsoft']?.files ?? {}))
        assert.doesNotMatch(name,/^(?:1ds-|applicationinsights-|copilot-sdk-)/);
} finally {closeSync(asar);}

let embeddedImage, foundImage=false;
if(windows) {
    const ico=icons['resources/win32/code.ico'];
    for(const name of ['code.ico','code_70x70.png','code_150x150.png']) {
        const path='resources/win32/'+name;
        assert.ok(read(join(app,path)).equals(icons[path]),'Windows shell icon '+name);
    }
    assert.ok(read(join(app,'resources/win32/sessions.ico')).equals(ico));
    const tile=read(join(bundle,'Oxide Workbench.VisualElementsManifest.xml'),'utf8');
    assert.match(tile,/ShortDisplayName="Oxide Workbench"/);
    const launcher=read(join(bundle,'bin/oxide-workbench.cmd'),'utf8');
    assert.ok(launcher.includes('Oxide Workbench.exe') && launcher.includes('cli.js'));
    for(let n=0;n<ico.readUInt16LE(4);n++) {
        const pos=6+n*16;
        if(ico[pos]!==0) continue;
        const start=ico.readUInt32LE(pos+12);
        embeddedImage=ico.subarray(start,start+ico.readUInt32LE(pos+8));
    }
    assert.ok(embeddedImage?.length>1024);
} else if(mac) {
    assert.ok(readdirSync(dirname(app)).filter(p=>p.endsWith('.icns'))
        .some(p=>read(join(dirname(app),p)).equals(icons['resources/darwin/code.icns'])));
} else {
    assert.ok(read(join(app,'resources/linux/code.png')).equals(icons['resources/linux/code.png']));
}

// Check *all* files, including native dependencies, archive contents, hidden
// files, UTF-16 paths and JSON-escaped paths. Never print personal paths.
const home=homedir();
// The locked, precompiled crc32 packages contain Cargo source paths from
// node-rs's public hosted runners. They can coincide with our runner HOME.
// Only pinned upstream files can have that prefix (before local signing).
// All local builds and any other file (including a changed binary) must pass.
const upstreamCrc32=new Map([
    ['crc32.linux-x64-gnu.node','28245b7fed8fd0353752098af5ee51950f0500915d0e380a56ded30dfd8f48e3'],
    ['crc32.linux-arm64-gnu.node','726e7974c2ec44dd1cdeaa9b8c413dc2a53145d3679786384e0b1885c01c57b2'],
    ['crc32.darwin-x64.node','420dd73e647470fcd0e2f06769494a769410b9743fc24b409299d41717dcb541'],
    ['crc32.darwin-arm64.node','32039b02cd2521990fb8a2d81b7bbf20eb5e6e82280ee467f95e7ab9390c4909'],
]);
function pinnedRunnerArtifact(file) {
    if(process.env.GITHUB_ACTIONS!=='true' || !['/home/runner','/Users/runner'].includes(home)) return false;
    const filename=basename(file);
    const digest=upstreamCrc32.get(filename);
    if(!digest) return false;
    const component=filename.slice('crc32.'.length,-'.node'.length);
    const pinned=join(app,'node_modules','oxide-ovsx-sign','node_modules','@node-rs','crc32-'+component,filename);
    if(pinned!==file) return false;
    const bytes=read(file);
    if(createHash('sha256').update(bytes).digest('hex')===digest) return true;
    // macOS replaces the Mach-O signature after checking the original digest
    // in macos_sign.py. Restrict its strings to the two known upstream roots.
    if(!mac || home!=='/Users/runner' || !component.startsWith('darwin-')) return false;
    const paths=bytes.toString('latin1')
        .replaceAll('/Users/runner/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/', '')
        .replaceAll('/Users/runner/work/node-rs/node-rs/target/', '');
    return !homePatterns.some(pattern=>paths.includes(pattern.toString('latin1')));
}
const variants=new Set();
if(home.split(/[\\/]+/).filter(Boolean).length>1) {
    for(const path of [home,home.toLowerCase(),home.toUpperCase()])
        for(const stem of [path,path.replaceAll('\\','/'),path.replaceAll('\\','\\\\')]) variants.add(stem);
}
const homePatterns=[...variants].flatMap(stem=>[Buffer.from(stem),Buffer.from(stem,'utf16le')]);
const collectors=['vortex.data.microsoft.com','events.data.microsoft.com','applicationinsights.azure.com',
    'applicationinsights-core-js','/OneCollector/','tas.services.visualstudio.com'].map(s=>Buffer.from(s));
const overlap=Math.max(embeddedImage?.length ?? 0,...[...homePatterns,...collectors].map(b=>b.length))-1;
const block=Buffer.alloc(1024*1024+overlap);
let count=0,total=0;
const notices=new Set();
function scan(file) {
    const rel=relative(dist,file);
    assert.doesNotMatch(rel,/\.(?:map|pdb|log|vscdb|sqlite)$/i,'Unexpected release file '+rel);
    if(['LICENSE','LICENSES.chromium.html'].includes(basename(file))) {
        if(basename(file)==='LICENSES.chromium.html' || /Electron contributors/.test(read(file,'utf8')))
            notices.add(basename(file));
    }
    const checkCollectors=/\.(?:[mc]?js|asar|html|json)$/i.test(file);
    const fd=openSync(file,'r');
    try {
        let carry=0;
        for(;;) {
            const bytes=readSync(fd,block,carry,block.length-carry,null);
            if(!bytes) break;
            total+=bytes;
            const data=block.subarray(0,bytes+carry);
            assert.ok(!homePatterns.some(pattern=>data.includes(pattern)) || pinnedRunnerArtifact(file),
                'Local profile path in '+rel);
            if(checkCollectors) assert.ok(!collectors.some(pattern=>data.includes(pattern)),'Unexpected collector in '+rel);
            if(embeddedImage && file===binary && data.includes(embeddedImage)) foundImage=true;
            carry=Math.min(overlap,data.length);
            data.copy(block,0,data.length-carry);
        }
    } finally {closeSync(fd);}
    count++;
}
function walk(dir) {
    for(const entry of readdirSync(dir,{withFileTypes:true})) {
        const path=join(dir,entry.name);
        if(entry.isSymbolicLink()) {
            const rel=relative(dist,realpathSync(path));
            assert.ok(mac && !isAbsolute(rel) && !rel.split(sep).includes('..'),'Unexpected symlink');
        } else if(entry.isDirectory()) walk(path);
        else if(entry.isFile()) scan(path);
        else throw Error('Unexpected non-file inside the desktop package');
    }
}
walk(dist);
assert.equal(notices.size,2,'Electron and Chromium license files');
if(windows) assert.ok(foundImage,'Embedded Windows executable icon');
console.log('Verified',count,'files ('+total+' bytes),',checksums.length,'workbench checksums, 1,261 Material icons, shell branding, notices, bridge, gallery, privacy and local path scan.');
