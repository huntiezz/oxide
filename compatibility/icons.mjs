// Produce packaged shell icons directly from the same vector used in the title bar.
// Regeneration is optional. The three generated PNG files travel with the source.
import { readFileSync as read, writeFileSync as write, mkdirSync } from 'node:fs';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import assert from 'node:assert/strict';
const here = dirname(fileURLToPath(import.meta.url));
const root = join(here,'../assets');
const aux = join(here,'branding');
const sizes = [70,150,512];

function render(module) {
    // @resvg/resvg-js 2.6.2 accepts an object. Its low-level Node binding
    // accepts the same options serialized as JSON.
    const {Resvg} = createRequire(import.meta.url)(module);
    const svg = read(join(root,'oxide.svg'),'utf8');
    mkdirSync(aux,{recursive:true});
    for (const size of sizes) {
        const options = {fitTo:{mode:'width',value:size}};
        const image = new Resvg(svg,module.endsWith('.node') ? JSON.stringify(options) : options);
        write(join(aux,'oxide-'+size+'.png'),image.render().asPng());
    }
}

function png(bytes,size) {
    assert.equal(bytes.subarray(0,8).toString('hex'),'89504e470d0a1a0a');
    assert.equal(bytes.readUInt32BE(16),size);
    assert.equal(bytes.readUInt32BE(20),size);
    return bytes;
}
function chunk(type,payload) {
    const header=Buffer.alloc(8);
    header.write(type,0,'ascii');
    header.writeUInt32BE(payload.length+8,4);
    return Buffer.concat([header,payload]);
}

export function desktopIcons() {
    const ico=read(join(root,'oxide.ico'));
    assert.equal(ico.readUInt16LE(2),1);
    const images=new Map();
    for(let n=0;n<ico.readUInt16LE(4);n++){
        const pos=6+n*16;
        const size=ico[pos] || 256;
        const start=ico.readUInt32LE(pos+12);
        images.set(size,png(ico.subarray(start,start+ico.readUInt32LE(pos+8)),size));
    }
    for (const size of sizes) images.set(size,png(read(join(aux,'oxide-'+size+'.png')),size));
    const mark=png(read(join(root,'oxide.png')),1024);
    images.set(1024,mark);
    // ICNS image records at 1x and 2x, including high-DPI Finder thumbnails.
    const types={icp4:16,icp5:32,icp6:64,ic07:128,ic08:256,ic09:512,ic10:1024,ic11:32,ic12:64,ic13:256,ic14:512};
    const icns=chunk('icns',Buffer.concat(Object.entries(types).map(([type,size])=>chunk(type,images.get(size)))));
    return {
        'resources/win32/code.ico':ico,
        'resources/win32/code_70x70.png':images.get(70),
        'resources/win32/code_150x150.png':images.get(150),
        'resources/darwin/code.icns':icns,
        'resources/linux/code.png':mark,
        'src/vs/workbench/browser/media/code-icon.svg':read(join(root,'oxide.svg'))
    };
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
    if (process.argv[2]==='--render') render(process.argv[3] || '@resvg/resvg-js');
    for (const [name,data] of Object.entries(desktopIcons())) console.log(name,data.length);
}
