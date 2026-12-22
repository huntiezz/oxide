// Adapter for the Open VSX registry signature format. The Eclipse Open VSX
// implementation performs the offline signature and manifest checks.
'use strict';
const fs=require('node:fs/promises');
const {join}=require('node:path');
const {tmpdir}=require('node:os');
const {pipeline}=require('node:stream/promises');
const zip=require('yauzl-promise');
const {verifySignature}=require('./ovsx/lib/verify-signature.js');

const expected=new Map([['.signature.sig',4096],['.signature.manifest',64*1024*1024]]);
async function unpack(archive,dir) {
    const file=await zip.open(archive);
    const found=new Set();
    try {
        for await(const entry of file) {
            const name=entry.filename;
            if(!expected.has(name)) continue;
            if(found.has(name) || !entry.uncompressedSize || entry.uncompressedSize>expected.get(name))
                throw Error('Unexpected signature archive entry');
            found.add(name);
            const out=await fs.open(join(dir,name),'wx',0o600);
            try {
                await pipeline(await file.openReadStream(entry),out.createWriteStream());
            } finally {await out.close();}
        }
    } finally {await file.close();}
    if(!found.has('.signature.sig')) return 'SignatureIsMissing';
    if(!found.has('.signature.manifest')) return 'SignatureManifestIsMissing';
}

exports.verify=async (packagePath,signatureArchiveFilePath)=>{
    const dir=await fs.mkdtemp(join(tmpdir(),'oxide-verify-'));
    try {
        let missing;
        try {missing=await unpack(signatureArchiveFilePath,dir);}
        catch {return {code:'SignatureArchiveIsUnreadable',didExecute:true};}
        if(missing) return {code:missing,didExecute:true};
        try {
            await verifySignature({
                packagePath,manifestPath:join(dir,'.signature.manifest'),
                signaturePath:join(dir,'.signature.sig'),publicKeyPath:join(__dirname,'open-vsx.pem')
            });
            return {code:'Success',didExecute:true};
        } catch {
            return {code:'SignatureIsInvalid',didExecute:true};
        }
    } finally {
        for(const name of expected.keys()) await fs.rm(join(dir,name),{force:true});
        await fs.rmdir(dir);
    }
};
