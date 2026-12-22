// Pin Eclipse's offline verifier and the Open VSX production registry key.
// Resolve the small locked ZIP reader tree, including its platform-specific
// optional Node-API module. No package install scripts or CLI dependencies run.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {readFileSync as read, writeFileSync as write, existsSync, mkdirSync, copyFileSync,
    cpSync,lstatSync} from 'node:fs';
import {join,resolve,basename,dirname} from 'node:path';
import {fileURLToPath} from 'node:url';

const here=dirname(fileURLToPath(import.meta.url));
const lock=JSON.parse(read(join(here,'verifier/package-lock.json')));
const sha256=data=>createHash('sha256').update(data).digest('hex');
const publicKey='https://open-vsx.org/api/-/public-key/14ccb407-4e79-41ed-be5a-6d608325c45a';
const keyHash='ef5759c51be559f00443ab7d568d26304430bdd422592bfa63e6ac584bfe983b';
const verifier='https://registry.npmjs.org/ovsx/-/ovsx-1.5.0.tgz';
const integrity='sha512-ohEnUIrsZEGpbGs3yCIKo8ltMDOLZNy+P8SOV+g4IZzpBFojm1xA3X/TMnNb/sYULOLXFraYSTY2nflat0fgmQ==';
export const staged=resolve('.oxide/vendor/ovsx-verifier-1.5.0');
const packages=Object.entries(lock.packages).filter(([id,p])=>id &&
    (!p.os || p.os.includes(process.platform)) && (!p.cpu || p.cpu.includes(process.arch)) &&
    (!p.libc || p.libc.includes('glibc')));
assert.equal(packages.filter(([,p])=>p.optional).length,1,'Expected one native CRC32 module');

function unpack(url,digest,target,files=[]) {
    return fetch(url,{redirect:'error',signal:AbortSignal.timeout(60000)}).then(async response=>{
        assert.equal(response.status,200,'Download failed for '+url);
        const data=Buffer.from(await response.arrayBuffer());
        assert.equal('sha512-'+createHash('sha512').update(data).digest('base64'),digest);
        mkdirSync(target,{recursive:true});
        const result=spawnSync('tar',['-xzf','-','--strip-components','1','-C',target,...files],
            {input:data,windowsHide:true,encoding:'utf8'});
        if(result.error) throw result.error;
        assert.equal(result.status,0,result.stderr);
    });
}

export function verifyVerifier(folder) {
    assert.equal(sha256(read(join(folder,'open-vsx.pem'))),keyHash);
    for(const [name,digest] of Object.entries({
        'lib/verify-signature.js':'3c8883523d723482290ed5c0f561ec9dcbf5a5a60a1216b891ee672dec667ede',
        'lib/zip.js':'094dc7a6f7cf1f0f6aa6399df3f9aeaff88b76d5640edcbfa6c332bf66ab425c',
        'LICENSE':'8c349f80764d0648e645f41ef23772a70c995a0924b5235f735f4a3d09df127c'
    })) assert.equal(sha256(read(join(folder,'ovsx',name))),digest,name);
    assert.ok(read(join(folder,'index.cjs')).equals(read(join(here,'verifier/index.cjs'))));
    for (const [id,spec] of packages) {
        const manifest=JSON.parse(read(join(folder,id,'package.json')));
        assert.equal('node_modules/'+manifest.name,id);
        assert.equal(manifest.version,spec.version);
        if(spec.optional) {
            const native=join(folder,id,manifest.main);
            assert.ok(lstatSync(native).isFile());
            if(process.platform==='linux'){
                const digests={
                    x64:'28245b7fed8fd0353752098af5ee51950f0500915d0e380a56ded30dfd8f48e3',
                    arm64:'726e7974c2ec44dd1cdeaa9b8c413dc2a53145d3679786384e0b1885c01c57b2'
                };
                assert.equal(sha256(read(native)),digests[process.arch],'Unrecognized Linux checksum library');
            }
        }
    }
}

export function installVerifier(app) {
    verifyVerifier(staged);
    const target=join(app,'node_modules','oxide-ovsx-sign');
    cpSync(staged,target,{recursive:true,filter:path=>{
        const info=lstatSync(path);
        assert.ok(!info.isSymbolicLink(),'Unexpected link in dependency tree');
        const name=basename(path);
        if(info.isDirectory()) return !['test','tests','.github','coverage','example','examples'].includes(name);
        return /^(?:licen[cs]e|notice|copyright)/i.test(name) || /\.(?:[cm]?js|ts|json|node|pem)$/i.test(name);
    }});
    verifyVerifier(target);
}

async function prepare() {
    const product=JSON.parse(read('product.json','utf8'));
    assert.equal(product.applicationName,'oxide-workbench');
    assert.equal(product.enableTelemetry,false);
    if(!existsSync(staged)) {
        const response=await fetch(publicKey,{redirect:'error',signal:AbortSignal.timeout(30000)});
        assert.equal(response.status,200);
        const pem=Buffer.from(await response.arrayBuffer());
        assert.equal(sha256(pem),keyHash);
        mkdirSync(staged,{recursive:true});
        write(join(staged,'open-vsx.pem'),pem,{flag:'wx'});
        for(const name of ['package.json','index.cjs','package-lock.json'])
            copyFileSync(join(here,'verifier',name),join(staged,name));
        copyFileSync(join(here,'../LICENSE.txt'),join(staged,'LICENSE.txt'));
        await unpack(verifier,integrity,join(staged,'ovsx'),[
            'package/LICENSE','package/package.json','package/lib/verify-signature.js','package/lib/zip.js',
            'package/src/verify-signature.ts','package/src/verify-signature-options.ts','package/src/zip.ts'
        ]);
        for(let i=0;i<packages.length;i+=4) await Promise.all(packages.slice(i,i+4).map(([id,spec])=>{
            assert.match(id,/^node_modules\/(?:@[\w-]+\/)?[\w-]+$/);
            assert.equal(new URL(spec.resolved).origin,'https://registry.npmjs.org');
            assert.match(spec.integrity,/^sha512-/);
            return unpack(spec.resolved,spec.integrity,join(staged,id));
        }));
    }
    verifyVerifier(staged);
    console.log('Verified Eclipse ovsx 1.5.0, pinned Open VSX public key and',packages.length,'runtime packages.');
}
if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) await prepare();
