// Run from a disposable checkout of Microsoft's MIT-licensed Code - OSS.
// The port and the optional desktop engine keep separate app profiles.
import { readFileSync as read, writeFileSync as write, existsSync, lstatSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { desktopIcons } from './icons.mjs';
import { applyPrivacy } from './privacy.mjs';

const pin = '5333c1dd678257d8b3d71cbd683e0923ad2d3d0d';
const git = (...args) => execFileSync('git', args, {encoding:'utf8'}).trim();
const dryRun=process.argv[2]==='--check';
const verify=process.argv[2]==='--verify';
if(process.argv.length>3 || (process.argv.length===3 && !dryRun && !verify))
    throw Error('Usage: node prepare.mjs [--check|--verify]');
if(resolve(git('rev-parse','--show-toplevel'))!==resolve('.') ||
    git('rev-parse','HEAD')!==pin || (!verify && git('status','--porcelain','--untracked-files=no')!==''))
    throw Error('Run from the root of a clean, disposable checkout of 1.151.1.');
if (!existsSync('node_modules/.pnpm')) throw Error('Install upstream dependencies first.');
if (!verify && existsSync('.oxide')) throw Error('Start with a fresh disposable checkout. A prior .oxide output already exists.');

// Validate the entire overlay before changing any source file. Each replacement
// must match the pinned release. Normalize line endings for both git defaults.
const files=new Map();
function source(file) {
    if (files.has(file)) return files.get(file);
    const original=verify ? execFileSync('git',['show','HEAD:'+file],{encoding:'utf8',maxBuffer:10_000_000}) : read(file,'utf8');
    return original.replace(/\r\n/g,'\n');
}
function replace(file,before,after,all=false) {
    const text=source(file);
    if (!text.includes(before)) throw Error('Unexpected upstream content in '+file+' near '+before);
    files.set(file,all ? text.replaceAll(before,()=>after) : text.replace(before,()=>after));
}
function range(file,start,end,after) {
    const text=source(file);
    const a=text.indexOf(start),b=text.indexOf(end,a+start.length);
    if(a<0 || b<0) throw Error('Unexpected range in '+file+' near '+start);
    files.set(file,text.slice(0,a)+after+text.slice(b));
}
function defaults(file,key,before,after) {
    const text=source(file), start=text.indexOf(key);
    const i=text.indexOf(before,start);
    if(start===-1 || i<0 || i-start>1700) throw Error('Could not find '+key+' in '+file);
    files.set(file,text.slice(0,i)+after+text.slice(i+before.length));
}
function moduleBody(file,start,lines) {
    const text=source(file),index=text.indexOf(start);
    if(index<0) throw Error('Unexpected upstream imports in '+file);
    files.set(file,text.slice(0,index)+lines.join('\n')+'\n');
}

const product=JSON.parse(source('product.json'));
Object.assign(product,{
    nameShort:'Oxide Workbench', nameLong:'Oxide Workbench', applicationName:'oxide-workbench',
    dataFolderName:'.oxide-workbench', sharedDataFolderName:'.oxide-workbench-shared',
    serverDataFolderName:'.oxide-workbench-server', urlProtocol:'oxide-workbench',
    serverApplicationName:'oxide-workbench-server',tunnelApplicationName:'oxide-workbench-tunnel',
    win32DirName:'Oxide Workbench',win32NameVersion:'Oxide Workbench',win32RegValueName:'OxideWorkbench',
    win32AppUserModelId:'Oxide.Workbench',win32MutexName:'oxide-workbench',win32TunnelMutex:'oxide-workbench-tunnel',
    win32ShellNameShort:'Oxide Workbench',win32TunnelServiceMutex:'oxide-workbench-tunnel-service',
    win32x64AppId:'{{F822F35F-1958-40CC-B540-6C383A5368EA}',win32arm64AppId:'{{E72815D6-B310-42BF-A5D1-A31E672090E1}',
    win32x64UserAppId:'{{B0749CDB-A5A1-459F-BB27-374BF3E0B02B}',win32arm64UserAppId:'{{C7B16414-3317-48EF-A95B-553D8617A4C1}',
    darwinProfileUUID:'FD012235-F94A-4070-B977-614410D0D338',darwinProfilePayloadUUID:'325D2BEE-11A4-446A-9CD9-088E24E2B5FF',
    darwinBundleIdentifier:'dev.oxide.workbench',linuxDesktopName:'oxide-workbench.desktop',linuxIconName:'oxide-workbench',
    quality:'oss',enableTelemetry:false,showTelemetryOptOut:false,removeTelemetryMachineId:true,
    reportIssueUrl:'https://github.com/huntiezz/oxide/issues/new',
    builtInExtensions:[],webBuiltInExtensions:[],builtInExtensionsEnabledWithAutoUpdates:[],
    extensionsGallery:{
        serviceUrl:'https://open-vsx.org/vscode/gallery',
        itemUrl:'https://open-vsx.org/vscode/item',
        resourceUrlTemplate:'https://open-vsx.org/vscode/unpkg/{publisher}/{name}/{version}/{path}',
        extensionUrlTemplate:'https://open-vsx.org/vscode/gallery/{publisher}/{name}/latest'
    }
});
// Public authentication-provider metadata remains for upstream API consumers.
// No chat extension, first-party account, or Microsoft marketplace is bundled.
for(const name of ['electronArtifactFeed','nodejsArtifactFeed','agentsTelemetryAppName','voiceWsUrl','aiConfig','ariaKey',
    'updateUrl','crashReporter','appCenter','telemetryEndpoint','experiments','tasConfig']) delete product[name];
files.set('product.json',JSON.stringify(product,null,2)+'\n');
for(const [path,data] of Object.entries(desktopIcons())) files.set(path,data);
replace('resources/win32/VisualElementsManifest.xml','ShortDisplayName="Code - OSS"','ShortDisplayName="Oxide Workbench"');
replace('build/lib/electron.ts',"companyName: 'Microsoft Corporation'","companyName: 'Oxide contributors'");
replace('build/lib/electron.ts',"copyright: 'Copyright (C) 2026 Microsoft. All rights reserved'","copyright: 'Copyright (C) Microsoft Corporation and Oxide contributors. MIT license.'");
replace('src/vs/workbench/services/themes/common/workbenchThemeService.ts',
    "FILE_ICON_THEME = 'vs-seti'", "FILE_ICON_THEME = 'oxide-material'");
replace('src/vs/workbench/services/themes/browser/workbenchThemeService.ts',
    "'vscode.vscode-theme-seti-vs-seti'","'oxide.workbench-defaults-oxide-material'");

const build='build/gulpfile.vscode.ts';
replace(build,', compileCopilotExtensionBuildTask }',' }');
replace(build,'ensureCopilotPlatformPackage, getCopilotExcludeFilter, getCopilotRuntimePrebuildFiles, getCopilotRuntimeVersion, getCopilotTgrepExcludeFilter, getRipgrepExcludeFilter, renderCopilotShimLauncher',
    'getCopilotExcludeFilter, getCopilotRuntimeVersion, getCopilotTgrepExcludeFilter, getRipgrepExcludeFilter');
// Isolate all package output in this checkout, including the upstream clean task.
const backtick=String.fromCharCode(96);
replace(build,'const destinationFolderName = '+backtick+'VSCode',
    'const destinationFolderName = '+backtick+'$'+'{path.basename(root)}/.oxide/VSCode');
// Preserve Electron's license beside the binary. Skip packaged debug maps and
// the optional Node prewarm cache which embeds the compiler's local path.
replace(build,"\t\t\t\t'!LICENSE',\n",'');
replace(build,'const stripSourceMapsInPackagingTasks = isCI;', 'const stripSourceMapsInPackagingTasks = true;');
replace(build,'const useCdnSourceMapsForPackagingTasks = isCI;', 'const useCdnSourceMapsForPackagingTasks = false;');
replace(build,'\t\t\t.pipe(util.rewriteSourceMappingURL(sourceMappingURLBase))\n','');
replace('build/lib/nodeCompileCache.ts','if (!product.quality) {',"if (!product.quality || product.applicationName === 'oxide-workbench') {");

// Retain the actual upstream API host and built-in language extensions.
// The optional Copilot service, its CLI shim and platform runtime occupy
// hundreds of MB and are independent of the extension API.
range('build/gulpfile.extensions.ts','/**\n * brings in the marketplace extensions for the build','/**\n * Compiles the non-native extensions for the build','');
replace('build/gulpfile.extensions.ts',"\tbundleMarketplaceExtensionsBuildTask,","\t// The distribution uses local extensions and Open VSX.",true);
replace(build,"\t\t\tcompileCopilotExtensionBuildTask,","\t\t\t// No extra extension bundles.");
range(build,'\t\t\t\tjson.copilotVersions = {','\t\t\t\t// Stamp agentSdks','');
range(build,'\t\tensureCopilotPlatformPackage(platform, arch);','\t\tensureOSProxyResolverPlatformPackage(platform, arch);','');
replace(build,'merge(cleanedDeps, copilotRuntimePrebuilds, osProxyResolverPlatformPackage)',
    "merge(cleanedDeps, osProxyResolverPlatformPackage)\n\t\t\t.pipe(filter(['**','!**/@microsoft/copilot-sdk-*/**','!**/@vscode/deviceid/**','!**/@microsoft/1ds-*/**','!**/@microsoft/applicationinsights-*/**','!**/tas-client/**','!**/*.d.ts.map'], { dot: true }))");
range(build,'\t\t\t// Setup publishes it next to the copilot.exe shim;',"\t\t\tresult = merge(result, gulp.src('.build/policies/win32/**'",'');
for(const name of ['agentHostMain','agentHostServerMain']) {
    const host='src/vs/platform/agentHost/node/'+name+'.ts';
    replace(host,"import { CopilotAgent } from './copilot/copilotAgent.js';\n",'');
    range(host,'\t\tproviderService.registerProvider(instantiationService.createInstance(CopilotAgent,',
        '\t\t// Claude and Codex providers','');
}
// Keep extension, workspace and user-configured agent plugin sources. Drop
// only the discovery provider that requires the omitted Copilot CLI runtime.
const chat='src/vs/workbench/contrib/chat/browser/chat.shared.contribution.ts';
replace(chat,'ConfiguredAgentPluginDiscovery, CopilotCliAgentPluginDiscovery, ExtensionAgentPluginDiscovery',
    'ConfiguredAgentPluginDiscovery, ExtensionAgentPluginDiscovery');
replace(chat,'agentPluginDiscoveryRegistry.register(new SyncDescriptor(CopilotCliAgentPluginDiscovery), AgentPluginDiscoveryPriority.CopilotCli);\n','');
// Open VSX and the Microsoft Marketplace use different signature formats.
// Preserve the upstream verification policy and provide the matching verifier.
const signature='src/vs/platform/extensionManagement/node/extensionSignatureVerificationService.ts';
replace(signature,"const mod = '@vscode/vsce-sign';","const mod = 'oxide-ovsx-sign';");
replace(signature,"Could not load vsce-sign module","Could not load Open VSX signature verifier");
// Strip instrumentation keys before bundling, including extensions that
// statically inline their own package.json at build time.
for(const name of ['git','github','github-authentication','html-language-features','json-language-features',
    'markdown-language-features','markdown-math','merge-conflict','mermaid-markdown-features',
    'microsoft-authentication','simple-browser','typescript-language-features']) {
    const file='extensions/'+name+'/package.json';
    const original=source(file);
    const text=original.replace(/^[\t ]*"aiKey": *"[^"]+",\n/m,'');
    if(text===original || 'aiKey' in JSON.parse(text)) throw Error('Unexpected manifest in '+file);
    files.set(file,text);
}
applyPrivacy({replace,range,defaults,moduleBody});
for(const file of files.keys()){
    if(!lstatSync(file).isFile()) throw Error('Expected upstream regular file: '+file);
}
if (verify) {
    for(const [file,data] of files) {
        if(!read(file).equals(Buffer.from(data))) throw Error('Unexpected overlay bytes in '+file);
    }
    const changed=git('-c','core.safecrlf=false','diff','--name-only','HEAD').split('\n').filter(Boolean);
    if(changed.some(file=>!files.has(file))) throw Error('Additional upstream changes detected.');
} else if (!dryRun) {
    for(const [file,data] of files) write(file,data);
}
console.log(verify?'Verified':dryRun?'Validated':'Applied',files.size,'Oxide Workbench overlays for',pin);
