// Optional online test. Restrict the packaged CLI to the public gallery and
// its download CDN and record only the method and request category.
'use strict';
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const {pathToFileURL}=require('node:url');
const {syncBuiltinESMExports}=require('node:module');

const dir=fs.realpathSync(process.cwd());
assert.match(path.basename(dir),/^oxide-gallery-[A-Za-z0-9]+$/);
const temp=process.env.VSCODE_PORTABLE;
assert.equal(fs.realpathSync(temp),dir);
const [cli,...args]=process.argv.slice(2);
const product=JSON.parse(fs.readFileSync(path.resolve(path.dirname(cli),'../product.json'),'utf8'));
assert.equal(product.applicationName,'oxide-workbench');
assert.equal(product.enableTelemetry,false);
assert.equal(product.extensionsGallery.serviceUrl,'https://open-vsx.org/vscode/gallery');
assert.equal(args[0],'--user-data-dir='+path.join(temp,'user-data'));
assert.equal(args[1],'--extensions-dir='+path.join(temp,'extensions'));
const operations=[
    ['--list-extensions','--show-versions'],
    ['--install-extension','akamud.vscode-theme-onedark@2.3.0','--do-not-sync','--do-not-include-pack-dependencies'],
    ['--uninstall-extension','akamud.vscode-theme-onedark']
];
assert.ok(operations.some(op=>JSON.stringify(op)===JSON.stringify(args.slice(2))));

function inspect(url,method,headers) {
    const target=new URL(url);
    const kind=method==='POST'?'search':target.pathname.endsWith('.vsix')?'vsix':'metadata';
    const blocked=target.protocol!=='https:' || !['open-vsx.org','openvsx.eclipsecontent.org'].includes(target.host)
        || target.username || target.password || !['GET','HEAD','POST'].includes(method)
        || (method==='POST' && target.pathname!=='/vscode/gallery/extensionquery')
        || /statistic/i.test(target.pathname) || target.searchParams.has('install') || target.searchParams.has('update')
        || [...new Headers(headers).keys()].some(key=>/^(authorization|cookie|x-market-user-id|vscode-sessionid|x-market-search-activity-id|x-machine-id)$/i.test(key));
    fs.appendFileSync(path.join(temp,'gallery.log'),blocked?'blocked\n':method+' '+kind+'\n');
    if(blocked) throw Error('Unexpected request in gallery verification');
}
for(const protocol of ['http','https']) {
    const api=require('node:'+protocol);
    for(const key of ['get','request']) {
        const original=api[key];
        api[key]=function(first,...rest) {
            const direct=typeof first==='string' || first instanceof URL;
            const options=(direct?rest[0]:first) ?? {};
            const url=direct?first:(options.url ?? (options.protocol ?? protocol+':')+'//'+(options.hostname ?? options.host)+options.path);
            inspect(url,options.method ?? 'GET',options.headers);
            return original.apply(this,[first,...rest]);
        };
    }
}
const fetch=globalThis.fetch;
globalThis.fetch=(input,init)=>{
    inspect(input.url ?? input,init?.method ?? input.method ?? 'GET',init?.headers ?? input.headers);
    return fetch(input,init);
};
syncBuiltinESMExports();
process.argv.splice(1,1);
import(pathToFileURL(cli).href).catch(error=>{console.error(error);process.exitCode=1;});
