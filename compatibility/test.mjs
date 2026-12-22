// Launch only a locally built workbench in a disposable profile for the test suite.
import { readFileSync, mkdtempSync, realpathSync, mkdirSync, existsSync, writeFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import {crc32} from 'node:zlib';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
const here = dirname(fileURLToPath(import.meta.url));
if(!process.argv[2]) throw Error('Provide the path to the built Oxide Workbench executable.');
const binary=resolve(process.argv[2]);
const app = process.platform === 'darwin'
    ? resolve(dirname(binary), '../Resources/app')
    : join(dirname(binary), 'resources', 'app');
const product=JSON.parse(readFileSync(join(app, 'product.json'),'utf8'));
if (product.applicationName!=='oxide-workbench' || product.enableTelemetry!==false)
    throw Error('Run only the isolated Oxide Workbench build with telemetry disabled.');
const commonSettings={
    'typescript.disableAutomaticTypeAcquisition':true,
    'json.schemaDownload.enable':false,
    'git.autoRepositoryDetection':false
};
const dir=realpathSync(mkdtempSync(join(tmpdir(),'oxide-api-')));
const root=join(dir,'fixture');
mkdirSync(root);
const profile=join(dir,'user-data');
mkdirSync(join(profile,'User'),{recursive:true});
writeFileSync(join(profile,'User','settings.json'),JSON.stringify(commonSettings));
// Exercise the installed extension scanner with exactly one known local package
// in addition to the extension under development. Never scan user extensions.
const extensions=join(dir,'extensions');
const demo=join(extensions,'oxide-examples.hello-oxide-1.0.0');
mkdirSync(extensions);
const result=join(dir,'result.json');
const env={...process.env,OXIDE_TEST_FIXTURE:root,OXIDE_TEST_RESULTS:result,OXIDE_TEST_DEMO:demo,VSCODE_PORTABLE:dir};
for(const k of ['NODE_OPTIONS','VSCODE_DEV','NODE_PATH','ELECTRON_RUN_AS_NODE','VSCODE_IPC_HOOK_CLI','OXIDE_NATIVE_BINARY',
    'DO_NOT_TRACK','NO_TELEMETRY','OTEL_SDK_DISABLED','VSCODE_TELEMETRY_LEVEL','DISABLE_TELEMETRY'])delete env[k];
function runCli(...operation) {
    const r=spawnSync(binary,[join(here,'test','offline-cli.cjs'),join(app,'out','cli.js'),
        '--user-data-dir='+profile,'--extensions-dir='+extensions,...operation],{
        cwd:dir,env:{...env,ELECTRON_RUN_AS_NODE:'1'},windowsHide:true,encoding:'utf8',timeout:30000
    });
    if (r.error) throw r.error;
    if (r.status!==0) throw new Error('Workbench CLI failed\n'+r.stdout+'\n'+r.stderr);
    return r.stdout.split(/\r?\n/).map(line=>line.trim()).filter(Boolean);
}
const installed=()=>runCli('--list-extensions','--show-versions')
    .includes('oxide-examples.hello-oxide@1.0.0');
const vsix=join(dir,'fixture.vsix');
writeFileSync(vsix,demoPackage());
assert.equal(installed(),false);
runCli('--install-extension',vsix,'--do-not-sync','--do-not-include-pack-dependencies');
assert.equal(installed(),true);
assert.ok(existsSync(join(demo,'package.json')));
console.log('Installed local VSIX in isolated Workbench profile.');
const args=['--user-data-dir='+profile,'--extensions-dir='+extensions,'--disable-updates',
    '--disable-crash-reporter','--skip-welcome','--skip-release-notes','--disable-workspace-trust','--new-window',
    '--extensionDevelopmentPath='+join(here,'test'),'--extensionTestsPath='+join(here,'test','suite.cjs'),root];
const r=spawnSync(binary,args,{cwd:dir,env,windowsHide:true,stdio:'inherit',timeout:90000});
console.log('Test diagnostics:',dir);
const data=existsSync(result)?JSON.parse(readFileSync(result,'utf8')):null;
console.log(data?.checks, data?.error || '');
if(data?.success) console.log('Passed '+data.checks.length+' isolated extension checks in Oxide Workbench '+data.version+'.');
if(r.error) throw r.error;
if(r.status || !data?.success)process.exitCode=1;
else {
    runCli('--uninstall-extension','oxide-examples.hello-oxide');
    assert.equal(installed(),false);
    console.log('Uninstalled the fixture VSIX and verified the profile list.');
    testPrivateRestart();
}

// The upstream extension test runner uses in-memory storage. Exercise a
// normal startup twice with an actual, persistent, disposable profile.
function testPrivateRestart() {
    const dir=realpathSync(mkdtempSync(join(tmpdir(),'oxide-privacy-')));
    const extDir=join(dir,'extensions');
    const ext=join(extDir,'oxide.privacy-probe-1.0.0');
    const data=join(dir,'user-data');
    const fixture=join(dir,'fixture');
    mkdirSync(ext,{recursive:true});
    mkdirSync(join(data,'User'),{recursive:true});
    mkdirSync(fixture);
    writeFileSync(join(ext,'package.json'),JSON.stringify({
        name:'privacy-probe',publisher:'oxide',version:'1.0.0',engines:{vscode:'^1.151.0'},
        activationEvents:['onStartupFinished'],main:'./privacy.cjs'
    }));
    writeFileSync(join(ext,'privacy.cjs'),readFileSync(join(here,'test','privacy.cjs')));
    console.log('Private restart diagnostics:',dir);
    function probe(stage) {
        const settings={...commonSettings};
        if(stage==='imported') Object.assign(settings,{
            'telemetry.telemetryLevel':'all','telemetry.enableTelemetry':true,
            'telemetry.enableCrashReporter':true
        });
        writeFileSync(join(data,'User','settings.json'),JSON.stringify(settings));
        const args=['--user-data-dir='+data,'--extensions-dir='+extDir,'--skip-welcome','--skip-release-notes',
            '--disable-workspace-trust','--new-window',fixture];
        const e={...env,OXIDE_PRIVACY_FIXTURE:dir,OXIDE_PRIVACY_STAGE:stage,VSCODE_PORTABLE:dir};
        const run=spawnSync(binary,args,{cwd:dir,env:e,windowsHide:true,stdio:'inherit',timeout:45000});
        if(run.error) throw run.error;
        assert.equal(run.status,0);
        const result=JSON.parse(readFileSync(join(dir,stage+'.json'),'utf8'));
        assert.ok(!result.error,result.error);
        assert.equal(existsSync(join(data,'machineid')),false);
        if(existsSync(join(dir,'argv.json')))
            assert.doesNotMatch(readFileSync(join(dir,'argv.json'),'utf8'),/crash-reporter-id/);
        const storage=JSON.parse(readFileSync(join(data,'User','globalStorage','storage.json'),'utf8'));
        for(const key of Object.keys(storage))
            assert.doesNotMatch(key,/^(?:telemetry\.(?:machineId|sqmId|devDeviceId)|storage\.serviceMachineId)$/i);
        return result;
    }
    const a=probe('initial');
    const b=probe('imported');
    for (const key of ['machine','session']) {
        assert.match(a[key],/^[a-f0-9]{64}$/);
        assert.match(b[key],/^[a-f0-9]{64}$/);
        assert.notEqual(a[key],b[key]);
    }
    console.log('Passed persistent-profile restart, ephemeral IDs and imported telemetry opt-in checks.');
}

// A tiny uncompressed ZIP with a fixed set of trusted local sources. Avoid an
// npm dependency or a package installer during a desktop smoke test.
function demoPackage() {
    const files={
        'extension/package.json':readFileSync(join(here,'../examples/hello-oxide/package.json')),
        'extension/extension.js':readFileSync(join(here,'../examples/hello-oxide/extension.js')),
        '[Content_Types].xml':Buffer.from(
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'+
            '<Default Extension="vsixmanifest" ContentType="text/xml"/>'+
            '<Default Extension="js" ContentType="application/javascript"/>'+
            '<Default Extension="json" ContentType="application/json"/></Types>'),
        'extension.vsixmanifest':Buffer.from(
            '<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">'+
            '<Metadata><Identity Language="en-US" Id="hello-oxide" Version="1.0.0" Publisher="oxide-examples"/>'+
            '<DisplayName>Hello Oxide</DisplayName><Description>Offline test</Description>'+
            '<Properties><Property Id="Microsoft.VisualStudio.Code.Engine" Value="^1.85.0"/></Properties></Metadata>'+
            '<Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>'+
            '<Dependencies/><Assets><Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>'+
            '</Assets></PackageManifest>')
    };
    const local=[],central=[];
    let offset=0;
    for (const [file,data] of Object.entries(files)) {
        const name=Buffer.from(file);
        const header=Buffer.alloc(30);
        header.writeUInt32LE(0x04034b50);
        header.writeUInt16LE(20,4);
        header.writeUInt16LE(0x21,12);
        header.writeUInt32LE(crc32(data),14);
        header.writeUInt32LE(data.length,18);
        header.writeUInt32LE(data.length,22);
        header.writeUInt16LE(name.length,26);
        const entry=Buffer.alloc(46);
        entry.writeUInt32LE(0x02014b50);
        entry.writeUInt16LE(20,4);
        header.copy(entry,6,4);
        entry.writeUInt32LE(offset,42);
        central.push(entry,name);
        local.push(header,name,data);
        offset+=header.length+name.length+data.length;
    }
    const index=Buffer.concat(central);
    const end=Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50);
    end.writeUInt16LE(Object.keys(files).length,8);
    end.writeUInt16LE(Object.keys(files).length,10);
    end.writeUInt32LE(index.length,12);
    end.writeUInt32LE(offset,16);
    return Buffer.concat([...local,index,end]);
}
