// Fetch the pinned asset archive without running any npm package scripts.
import { readFileSync as read, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { join, resolve, basename, relative, isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';

export const version='5.41.0';
const sourceUrl='https://registry.npmjs.org/material-icon-theme/-/material-icon-theme-'+version+'.tgz';
const integrity='IRjOqhhqX0ELmXCVMvNcnLmvE/ARlSTfTF7OtiFQWQSMcD9F0uZSZY/5og+CphDZaIbifITHpNIOldiev7/NYw==';
const manifestHash='f68e0618bb7a1a8dff6e8e36a318579d138f06da47a443b73d59be29d23a30a8';
const assetHash='e1bb4413752974b48e3615684bc79ba4f64e8e9072ce62d87d0aa5805690ad4f';

export function verifyIcons(folder, {packaged=false}={}) {
    const source=JSON.parse(read(join(folder,'package.json'),'utf8'));
    if (packaged) {
        assert.equal(source.name,'workbench-defaults');
        assert.equal(source.publisher,'oxide');
    } else {
        assert.equal(source.version,version);
        assert.equal(source.name,'material-icon-theme');
    }
    assert.equal(source.license,'MIT');
    const iconData=read(join(folder,'dist','material-icons.json'));
    assert.equal(createHash('sha256').update(iconData).digest('hex'),manifestHash,'Unexpected Material manifest');
    const theme=JSON.parse(iconData.toString());
    const names=new Set();
    for(const item of Object.values(theme.iconDefinitions)) {
        if(typeof item.iconPath!=='string') continue;
        const file=resolve(folder,'dist',item.iconPath);
        const rel=relative(join(folder,'icons'),file);
        if(isAbsolute(rel) || rel.includes('..') || basename(rel)!==rel || !rel.endsWith('.svg'))
            throw Error('Unsafe Material icon reference');
        names.add(rel);
    }
    const icons=new Map();
    const hash=createHash('sha256');
    for (const name of [...names].sort()){
        const data=read(join(folder,'icons',name));
        hash.update(name).update('\0').update(data).update('\0');
        icons.set(name,data);
    }
    const license=read(join(folder,packaged?'MATERIAL-LICENSE.txt':'LICENSE'));
    assert.equal(hash.update(license).digest('hex'),assetHash,'A Material icon or license was modified');
    return {icons,license,manifest:iconData};
}

async function fetchIcons() {
    const root=resolve('.oxide','vendor','material-icon-theme-'+version);
    const dir=join(root,'package');
    const product=JSON.parse(read('product.json','utf8'));
    if (product.applicationName!=='oxide-workbench' || product.enableTelemetry!==false)
        throw Error('Run prepare.mjs first.');
    if (!existsSync(dir)){
        mkdirSync(root,{recursive:true});
        const dest=join(root,'material-icon-theme.tgz');
        if(!existsSync(dest)){
            const response=await fetch(sourceUrl,{signal:AbortSignal.timeout(60000),redirect:'error'});
            if(!response.ok) throw Error('Material icons request failed with status '+response.status);
            const bytes=Buffer.from(await response.arrayBuffer());
            assert.equal(createHash('sha512').update(bytes).digest('base64'),integrity);
            writeFileSync(dest,bytes,{flag:'wx'});
        }
        assert.equal(createHash('sha512').update(read(dest)).digest('base64'),integrity);
        const unpack=spawnSync('tar',['-xzf',dest,'-C',root],{stdio:'inherit',windowsHide:true});
        if(unpack.error) throw unpack.error;
        assert.equal(unpack.status,0,'tar extraction failed');
    }
    console.log('Verified',verifyIcons(dir).icons.size,'Material icons in',dir);
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) await fetchIcons();
