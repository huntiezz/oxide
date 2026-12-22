// Finalize a disposable, built Oxide Workbench. Dependencies are supplied
// explicitly. This script never modifies a globally installed editor.
import { readFileSync as read, writeFileSync as write, copyFileSync as copy, mkdirSync, lstatSync, existsSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyIcons, version as iconVersion } from './material.mjs';
import { installVerifier } from './open-vsx.mjs';

const [appArg, iconsArg] = process.argv.slice(2);
if (!appArg) throw Error('Usage: node package.mjs <built resources/app> [material-icon-theme package]');
const here=dirname(fileURLToPath(import.meta.url));
const app=resolve(appArg);
const product=JSON.parse(read(join(app,'product.json'),'utf8'));
const pkg=JSON.parse(read(join(app,'package.json'),'utf8'));
if (product.applicationName!=='oxide-workbench' || product.enableTelemetry!==false ||
    product.commit!=='5333c1dd678257d8b3d71cbd683e0923ad2d3d0d' || pkg.version!=='1.151.1-oss' || product.extensionsGallery?.serviceUrl!=='https://open-vsx.org/vscode/gallery')
    throw Error('Expected the Oxide Workbench package prepared by prepare.mjs.');
const { icons, manifest:iconData, license } = verifyIcons(resolve(iconsArg ?? '.oxide/vendor/material-icon-theme-'+iconVersion+'/package'));
installVerifier(app);
// Match runtime dependency metadata to the payload. Upstream's full
// build dependency lock and its third-party notices remain unchanged.
for(const id of ['@vscode/deviceid','@microsoft/1ds-core-js','@microsoft/1ds-post-js','tas-client'])
    delete pkg.dependencies[id];
pkg.dependencies['oxide-ovsx-sign']='file:node_modules/oxide-ovsx-sign';
write(join(app,'package.json'),JSON.stringify(pkg,null,2)+'\n');
for(const folder of readdirSync(join(app,'extensions'),{withFileTypes:true})) {
    if(!folder.isDirectory()) continue;
    const path=join(app,'extensions',folder.name,'package.json');
    if(!existsSync(path)) continue;
    const manifest=JSON.parse(read(path,'utf8'));
    if(!manifest.dependencies) continue;
    let changed=false;
    for(const id of ['@vscode/extension-telemetry','vscode-tas-client']) {
        if(id in manifest.dependencies) {
            delete manifest.dependencies[id];
            changed=true;
        }
    }
    if (changed) write(path,JSON.stringify(manifest,null,2)+'\n');
}
const dist=join(app,'extensions','oxide-defaults');
for(const folder of [dist,join(dist,'icons'),join(dist,'dist')]){
    mkdirSync(folder,{recursive:true});
    if(!lstatSync(folder).isDirectory()) throw Error('Expected generated theme directory.');
}
for (const [name,data] of icons) write(join(dist,'icons',name),data);
write(join(dist,'dist','material-icons.json'),iconData);
write(join(dist,'MATERIAL-LICENSE.txt'),license);
copy(join(here,'../assets/oxide.png'),join(dist,'oxide.png'));
for(const name of ['extension.cjs','launch.cjs']) copy(join(here,name),join(dist,name));
copy(join(here,'../LICENSE.txt'),join(dist,'LICENSE.txt'));
copy(join(here,'NOTICES.txt'),join(app,'OXIDE-NOTICES.txt'));
// Windows uses a separate icon for the sessions window and its jump list.
const shellIcons=join(app,'resources','win32');
if(existsSync(join(shellIcons,'sessions.ico'))) copy(join(shellIcons,'code.ico'),join(shellIcons,'sessions.ico'));
const manifest={
    name:'workbench-defaults',publisher:'oxide',displayName:'Oxide Workbench',
    description:'Open this folder or editor in the native Oxide app. Includes Material file icons.',
    version:read(join(here,'../Cargo.toml'),'utf8').match(/^version = "([^"]+)"$/m)[1],
    license:'MIT',icon:'oxide.png',engines:{vscode:'^1.151.0'},main:'./extension.cjs',
    contributes:{
        commands:[{command:'oxide.openNative',title:'Open in Native Editor',category:'Oxide'}],
        menus:{'commandPalette':[{command:'oxide.openNative'}]},
        iconThemes:[{id:'oxide-material',label:'Material Icon Theme',path:'./dist/material-icons.json'}],
        configurationDefaults:{
            'workbench.colorTheme':'Dark 2026',
            'workbench.iconTheme':'oxide-material',
            'workbench.startupEditor':'none',
            'workbench.secondarySideBar.defaultVisibility':'hidden',
            'editor.cursorSmoothCaretAnimation':'on',
            'editor.smoothScrolling':true,
            'workbench.list.smoothScrolling':true,
            'editor.cursorBlinking':'smooth',
            'editor.fontSize':14,
            'editor.minimap.enabled':true,
            'editor.inlineSuggest.enabled':true,
            'editor.bracketPairColorization.enabled':true,
            'editor.quickSuggestions':{other:'on',strings:'off',comments:'off'},
            'extensions.ignoreRecommendations':true,
            'git.openRepositoryInParentFolders':'never'
        }
    }
};
write(join(dist,'package.json'),JSON.stringify(manifest,null,2)+'\n');
console.log('Installed',icons.size,'Material icons and the Oxide bridge for',pkg.version);

