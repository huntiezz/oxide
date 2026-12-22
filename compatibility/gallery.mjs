// Optional integration test. Installs only a pinned, declarative theme in
// a disposable CLI profile. No extension process or workbench window runs.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {readFileSync as read, mkdtempSync, realpathSync, mkdirSync, existsSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve,dirname} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';

if(process.argv.length!==3) throw Error('Usage: node gallery.mjs <built Workbench executable>');
const binary=resolve(process.argv[2]);
const app=resolve(dirname(binary),process.platform==='darwin'?'../Resources/app':'resources/app');
const product=JSON.parse(read(join(app,'product.json')));
assert.equal(product.applicationName,'oxide-workbench');
assert.equal(product.enableTelemetry,false);
const gallery=product.extensionsGallery;
assert.equal(gallery.serviceUrl,'https://open-vsx.org/vscode/gallery');

const id='akamud.vscode-theme-onedark',version='2.3.0';
const endpoint=gallery.serviceUrl+'/extensionquery';
const query=await fetch(endpoint,{
    method:'POST',headers:{'Content-Type':'application/json',Accept:'application/json;api-version=3.0-preview.1'},
    body:JSON.stringify({filters:[{criteria:[{filterType:7,value:id}],pageSize:1,pageNumber:1,sortBy:0,sortOrder:0}],
        assetTypes:[],flags:914}),redirect:'error',signal:AbortSignal.timeout(15000)
});
assert.equal(query.status,200);
const entry=(await query.json()).results[0].extensions[0];
assert.equal(entry.publisher.publisherName+'.'+entry.extensionName,id);
const url='https://open-vsx.org/api/akamud/vscode-theme-onedark/2.3.0/file/akamud.vscode-theme-onedark-2.3.0.vsix';
const response=await fetch(url,{signal:AbortSignal.timeout(15000)});
assert.equal(response.status,200);
assert.ok(['https://open-vsx.org','https://openvsx.eclipsecontent.org'].includes(new URL(response.url).origin));
const vsix=Buffer.from(await response.arrayBuffer());
assert.equal(createHash('sha256').update(vsix).digest('hex'),
    '46b7471523cc2c0fcf526ed63b87b502e4102f3c3cde68d9f2eae9c9887a2e85');

const temp=realpathSync(mkdtempSync(join(tmpdir(),'oxide-gallery-')));
// The CLI path must use the installed registry verifier and reject a
// mismatched download. Exercise the same module directly before the CLI.
const verifier=await import(pathToFileURL(join(app,'node_modules/oxide-ovsx-sign/index.cjs')).href);
const signature=await fetch(url.replace(/\.vsix$/,'.sigzip'),{signal:AbortSignal.timeout(15000)});
assert.equal(signature.status,200);
const file=join(temp,'theme.vsix'),signed=join(temp,'theme.sigzip'),mismatch=join(temp,'empty.vsix');
writeFileSync(file,vsix);
writeFileSync(signed,Buffer.from(await signature.arrayBuffer()));
writeFileSync(mismatch,Buffer.alloc(0));
assert.deepEqual(await verifier.verify(file,signed),{code:'Success',didExecute:true});
assert.equal((await verifier.verify(mismatch,signed)).code,'SignatureIsInvalid');
assert.notEqual((await verifier.verify(file,mismatch)).code,'Success');
const profile=join(temp,'user-data');
const extensions=join(temp,'extensions');
mkdirSync(extensions);
mkdirSync(profile);
const env={...process.env,VSCODE_PORTABLE:temp,ELECTRON_RUN_AS_NODE:'1'};
for(const k of ['NODE_OPTIONS','VSCODE_DEV','NODE_PATH','VSCODE_IPC_HOOK_CLI','OXIDE_NATIVE_BINARY']) delete env[k];
const wrapper=fileURLToPath(new URL('./test/gallery-cli.cjs',import.meta.url));
function cli(...operation){
    const args=[wrapper,join(app,'out','cli.js'),'--user-data-dir='+profile,'--extensions-dir='+extensions,...operation];
    const r=spawnSync(binary,args,{cwd:temp,env,windowsHide:true,encoding:'utf8',timeout:45000});
    if(r.error) throw r.error;
    if(r.status!==0) throw Error('Gallery CLI test failed\n'+r.stdout+'\n'+r.stderr);
    return r.stdout.split(/\r?\n/).map(x=>x.trim());
}
const installed=()=>cli('--list-extensions','--show-versions').includes(id+'@'+version);
assert.equal(installed(),false);
cli('--install-extension',id+'@'+version,'--do-not-sync','--do-not-include-pack-dependencies');
assert.equal(installed(),true);
try {
    const manifest=['-universal',''].map(suffix=>join(extensions,id+'-'+version+suffix,'package.json')).find(existsSync);
    assert.ok(manifest,'Installed package manifest');
    const ext=JSON.parse(read(manifest));
    assert.equal(ext.version,version);
    assert.equal(ext.license,'MIT');
    for(const key of ['main','browser','activationEvents','extensionPack','extensionDependencies']) assert.ok(!(key in ext));
    assert.deepEqual(Object.keys(ext.contributes),['themes']);
} finally {
    cli('--uninstall-extension',id);
    assert.equal(installed(),false);
}
const requests=read(join(temp,'gallery.log'),'utf8');
assert.doesNotMatch(requests,/blocked/);
assert.match(requests,/GET vsix/);
console.log('Verified public Open VSX lookup, pinned theme download, installation, listing and removal.');
console.log('Observed',requests.trim().split('\n').length,'CLI requests with no installation or device reporting.');
