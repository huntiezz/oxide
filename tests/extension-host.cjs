'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
const cp = require('node:child_process');
const { test } = require('node:test');
const { once } = require('node:events');
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const host = path.resolve(__dirname, '../assets/extension-host.cjs');
const demo = path.resolve(__dirname, '../examples/hello-oxide');
function createFixture(t, useDemo = false) {
    const base = fs.realpathSync(require('node:os').tmpdir());
    const root = fs.mkdtempSync(path.join(base, 'oxide-host-test-'));
    const storage = path.join(root, 'storage');
    const doc = {
        path: path.join(root, 'δοκιμή test#1.abc'),
        text: '😀one\r\ntwo',
        language: 'abc',
        version: 3,
        anchor: 2,
        head: 5,
        dirty: true
    };
    fs.writeFileSync(doc.path, 'On disk', 'utf8');
    const extensions = useDemo ? [{ dir: demo, id: 'oxide-examples.hello-oxide' }] : [];
    function fixture(name, manifest, body) {
        const dir = path.join(root, name);
        const info = { publisher: 'fixture', name, version: '1.0.0', main: './index.js', ...manifest };
        fs.mkdirSync(dir);
        fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify(info));
        fs.writeFileSync(path.join(dir, info.main), body);
        extensions.push({ dir, id: 'fixture.' + name });
    }
    // Exercise the same relative module loading as the embedded production
    // bundle. These copies and product metadata live only in the fixture.
    const runtime = path.join(root, 'runtime');
    fs.mkdirSync(runtime);
    for (const name of [
        'host',
        'output',
        'quick-input',
        'types',
        'workspace',
        'providers',
        'tasks',
        'testing',
        'webview',
        'debug',
        'chat'
    ]) {
        const file = 'extension-' + name + '.cjs';
        fs.copyFileSync(path.join(path.dirname(host), file), path.join(runtime, file));
    }
    fs.writeFileSync(
        path.join(runtime, 'product.json'),
        JSON.stringify({
            nameShort: 'Oxide',
            nameLong: 'Oxide',
            applicationName: 'oxide',
            version: '1.151.1',
            oxideVersion: '0.4.0',
            enableTelemetry: false
        })
    );
    const child = cp.spawn(process.execPath, [path.join(runtime, path.basename(host))], {
        windowsHide: true,
        cwd: root
    });
    const output = [],
        errors = [];
    child.stderr.on('data', data => errors.push(data.toString()));
    readline.createInterface({ input: child.stdout }).on('line', line => output.push(JSON.parse(line)));
    function send(data) {
        child.stdin.write(JSON.stringify(data) + '\n');
    }
    const start = (document = doc, features = [], extras = {}) =>
        send({ op: 'start', root, storage, extensions, document, features, prompts: true, ...extras });
    async function take(op, condition = () => true) {
        for (let i = 0; i < 600; i++) {
            const index = output.findIndex(v => v.op === op && condition(v));
            if (index >= 0) return output.splice(index, 1)[0];
            const failed = output.find(v => v.op === 'message' && v.level === 'error');
            if (failed) throw new Error(failed.text);
            if (child.exitCode != null) break;
            await wait(10);
        }
        throw new Error('Missing ' + op + ': ' + JSON.stringify(output) + ' stderr=' + errors.join(''));
    }
    t.after(async () => {
        if (child.exitCode == null) {
            child.stdin.end();
            await once(child, 'close');
        }
        assert.equal(
            fs.readFileSync(doc.path, 'utf8'),
            'On disk',
            'Host must never save editor transactions to disk'
        );
        assert.equal(child.exitCode, 0, errors.join(''));
        // Clean up this fixture's disposable workspace only.
        if (path.dirname(root) === base && path.basename(root).startsWith('oxide-host-test-'))
            fs.rmSync(root, { recursive: true, force: true });
        assert.deepEqual(
            output.filter(o => o.op === 'message' && o.level === 'error'),
            []
        );
    });
    function extension(fn, extra = {}) {
        fixture(
            'check',
            { activationEvents: ['*'], ...extra },
            [
                "const v = require('vscode'), assert = require('node:assert/strict');",
                "const path = require('node:path');",
                'exports.activate = async ctx => {',
                'try { return await (' + fn.toString() + ')(v,assert,ctx,path); }',
                'catch (err) { throw new Error(err.stack); }',
                '};'
            ].join('\n')
        );
    }
    const reply = (req, value = true) => send({ op: 'reply', key: req.key, value });
    const addPackage = (dir, id, options = {}) => extensions.push({ dir, id, ...options });
    return { doc, root, storage, fixture, extension, start, send, take, reply, output, errors, addPackage };
}
test('enabled manifest-only dependencies are discoverable without running their entry points', async t => {
    const f = createFixture(t);
    const dir = path.join(f.root, 'library');
    fs.mkdirSync(dir);
    fs.writeFileSync(
        path.join(dir, 'package.json'),
        JSON.stringify({
            name: 'theme',
            publisher: 'fixture',
            version: '1.2.3',
            activationEvents: ['*'],
            main: './index.cjs',
            contributes: {
                commands: [{ command: 'fixture.nativeOnly', title: 'Hidden' }],
                configuration: { properties: { 'fixture.preference': { default: 'local' } } }
            }
        })
    );
    fs.writeFileSync(path.join(dir, 'index.cjs'), 'throw new Error("Manifest-only module was executed")');
    f.addPackage(dir, 'fixture.theme', { version: '1.2.3', manifestOnly: true });
    f.extension(
        async (v, assert) => {
            const ext = v.extensions.getExtension('fixture.theme');
            assert.equal(ext.packageJSON.version, '1.2.3');
            assert.equal(await ext.activate(), undefined);
            assert.equal(v.workspace.getConfiguration('fixture').get('preference'), 'local');
        },
        { extensionDependencies: ['fixture.theme'] }
    );
    f.start();
    await f.take('ready');
    assert.ok(!f.output.some(m => m.op === 'commands' && m.commands.some(c => c.id === 'fixture.nativeOnly')));
});
test('example extension onStartupFinished, completion, snippet, no editor', async t => {
    const { start, send, doc, take } = createFixture(t, true);
    start(null);
    await take('ready');
    send({ op: 'command', id: 'hello-oxide.greet' });
    assert.match((await take('message')).text, /Open a file/);
    send({ op: 'sync', document: { ...doc, text: 'oxh', head: 3, anchor: 3 } });
    send({ op: 'complete', offset: 3 });
    const completion = (await take('complete')).items[0];
    assert.equal(completion.label, 'oxhello');
    assert.equal(completion.kind, 15);
    assert.equal(completion.insert, 'Hello, $' + '{1:world}!$0');
    send({ op: 'command', id: 'hello-oxide.greet' });
    assert.deepEqual(await take('snippet'), {
        op: 'snippet',
        version: 3,
        path: doc.path,
        start: 3,
        end: 3,
        text: completion.insert
    });
});
test('CommonJS, implicit activation, UTF-16, edits, selection, logging isolation, status', async t => {
    const { start, send, take, doc, fixture, errors, output } = createFixture(t);
    fixture(
        'cjs',
        { contributes: { commands: [{ command: 'run-test', title: 'Run test' }] } },
        [
            "const v=require('vscode'), assert=require('node:assert/strict');",
            'exports.activate=ctx=>{',
            " console.log('logged to stderr');",
            ' const editor=v.window.activeTextEditor, d=editor.document;',
            ' assert.equal(v.Uri.parse(d.uri.toString()).fsPath,d.fileName);',
            " assert.equal(v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, 'file').fsPath, require('path').join(v.workspace.rootPath,'file'));",
            " assert.equal(d.getText(editor.selection),'one');",
            ' assert.equal(d.lineCount,2);assert.equal(d.positionAt(6).character,5);',
            ' assert.equal(d.offsetAt(new v.Position(1,1)),8);',
            " assert.equal(d.getText(d.lineAt(0).rangeIncludingLineBreak),'😀one\\r\\n');",
            " const item=v.window.createStatusBarItem();item.text='$(check) running';item.show();",
            " ctx.subscriptions.push(item,v.commands.registerTextEditorCommand('run-test',(ed,b)=>{",
            " b.replace(ed.selection,'ONE'); b.insert(new v.Position(1,0),'TWO');",
            ' ed.selection=new v.Selection(1,2,1,1);',
            ' }));',
            '};'
        ].join('\n')
    );
    start();
    await take('ready');
    assert.ok(!output.some(m => m.op === 'status'));
    send({ op: 'command', id: 'run-test' });
    assert.equal((await take('status')).text, 'running');
    assert.deepEqual(await take('select'), { op: 'select', path: doc.path, version: 3, anchor: 9, head: 8 });
    assert.deepEqual((await take('edit')).edits, [
        { start: 2, end: 5, text: 'ONE' },
        { start: 7, end: 7, text: 'TWO' }
    ]);
    assert.match(errors.join(''), /logged to stderr/);
});
test('ESM onLanguage activation, completion, definition, hover, diagnostics, formatting', async t => {
    const { start, send, take, doc, fixture } = createFixture(t);
    fixture(
        'esm',
        { type: 'module', activationEvents: ['onLanguage:abc'] },
        [
            "import * as v from 'vscode';",
            "import {window} from 'vscode';",
            'export function activate(ctx){',
            " const s={language:'abc',scheme:'file',pattern:'**/*.abc'}, d=window.activeTextEditor.document;",
            " const collection=v.languages.createDiagnosticCollection('diag');",
            ' const word=new v.Range(0,2,0,5);',
            " collection.set(d.uri,[new v.Diagnostic(word,'warning',v.DiagnosticSeverity.Warning)]);",
            ' v.languages.registerCompletionItemProvider(s,{provideCompletionItems(){',
            " return new v.CompletionList([new v.CompletionItem('onlyOne',v.CompletionItemKind.Method)]);}});",
            ' v.languages.registerDefinitionProvider(s,{provideDefinition(){return new v.Location(d.uri,new v.Position(1,2));}});',
            " v.languages.registerHoverProvider(s,{provideHover(doc,p){return new v.Hover(new v.MarkdownString('**'+doc.getText(doc.getWordRangeAtPosition(p))+'**'));}});",
            " v.languages.registerDocumentFormattingEditProvider(s,{provideDocumentFormattingEdits(){return [v.TextEdit.replace(word,'Uno')];}});",
            '}'
        ].join('\n')
    );
    start(null);
    await take('ready');
    send({ op: 'sync', document: doc });
    const result = await take('diagnostics');
    assert.deepEqual(result.items, [{ start: 2, end: 5, message: 'warning', severity: 2 }]);
    for (const op of ['complete', 'definition', 'hover', 'format']) send({ op, offset: 4 });
    assert.equal((await take('complete')).items[0].label, 'onlyOne');
    assert.equal((await take('definition')).column, 2);
    assert.equal((await take('hover')).text, '**one**');
    assert.deepEqual((await take('edit')).edits, [{ start: 2, end: 5, text: 'Uno' }]);
});
test('configuration, storage, prompts, workspace edit and inactive command failure', async t => {
    const { start, send, take, fixture } = createFixture(t);
    fixture(
        'ask',
        {
            activationEvents: ['onCommand:ask'],
            contributes: {
                configuration: {
                    properties: {
                        'ask.text': { type: 'string', default: 'Default' }
                    }
                }
            }
        },
        [
            "const v=require('vscode');",
            "exports.activate=ctx=>v.commands.registerCommand('ask',async()=>{",
            " const c=v.workspace.getConfiguration('ask');",
            ' const name=await v.window.showInputBox({value:c.text});',
            " const response=await v.window.showQuickPick([{label:'No'},{label:'Yes'}]);",
            " if(response.label!=='Yes')return;",
            " await ctx.workspaceState.update('name',name);",
            " await c.update('text',ctx.workspaceState.get('name'));",
            ' const ed=v.window.activeTextEditor, edit=new v.WorkspaceEdit();',
            " edit.replace(ed.document.uri,ed.selection,v.workspace.getConfiguration().get('ask.text'));",
            ' await v.workspace.applyEdit(edit);',
            '});'
        ].join('\n')
    );
    start();
    await take('ready');
    send({ op: 'command', id: 'ask' });
    const input = await take('prompt');
    assert.equal(input.value, 'Default');
    send({ op: 'reply', key: input.key, value: 'Modified' });
    const pick = await take('prompt');
    assert.equal(pick.items[1].label, 'Yes');
    send({ op: 'reply', key: pick.key, value: 1 });
    assert.deepEqual((await take('edit')).edits, [{ start: 2, end: 5, text: 'Modified' }]);
    send({ op: 'command', id: 'not-real' });
    const msg = await take('message');
    assert.equal(msg.level, 'error');
    assert.match(msg.text, /not-real/);
});
test('selection-only sync, document lifecycle, stale async provider cancellation', async t => {
    const { start, send, take, doc, fixture, output } = createFixture(t);
    fixture(
        'events',
        { activationEvents: ['*'] },
        [
            "const v=require('vscode');",
            'exports.activate=()=>{',
            " v.window.onDidChangeTextEditorSelection(e=>v.window.showInformationMessage('sel: '+e.textEditor.document.getText(e.selections[0])));",
            " v.workspace.onDidChangeTextDocument(e=>v.window.showInformationMessage('changed: '+e.document.version));",
            " v.workspace.onDidSaveTextDocument(()=>v.window.showInformationMessage('saved'));",
            " v.workspace.onDidCloseTextDocument(()=>v.window.showInformationMessage('closed'));",
            " v.languages.registerHoverProvider('*',{async provideHover(d,p,t){",
            '  await new Promise(resolve=>setTimeout(resolve,100));',
            "  if(t.isCancellationRequested)v.window.showInformationMessage('cancelled');",
            "  return new v.Hover('obsolete');",
            ' }});',
            '};'
        ].join('\n')
    );
    start();
    await take('ready');
    send({ op: 'sync', document: { ...doc, text: undefined, anchor: 7, head: 10 } });
    assert.equal((await take('message')).text, 'sel: two');
    send({ op: 'hover', offset: 8 });
    send({ op: 'sync', document: { ...doc, version: 4, text: 'updated' } });
    await take('message', m => m.text === 'changed: 4');
    send({ op: 'save' });
    await take('message', m => m.text === 'saved');
    send({ op: 'sync', document: null });
    await take('message', m => m.text === 'closed');
    await take('message', m => m.text === 'cancelled');
    assert.ok(!output.some(m => m.op === 'hover'));
});

test('signature help includes the active argument documentation', async t => {
    const { start, send, fixture, take } = createFixture(t);
    fixture(
        'signature',
        { activationEvents: ['onLanguage'] },
        [
            "const v=require('vscode');",
            "exports.activate=()=>v.languages.registerSignatureHelpProvider('*',{",
            ' provideSignatureHelp(){',
            "  const result=new v.SignatureHelp(), sig=new v.SignatureInformation('sum(x, y)','Add numbers.');",
            "  sig.parameters.push(new v.ParameterInformation('x','First'),new v.ParameterInformation('y','Second'));",
            '  result.signatures.push(sig); result.activeParameter=1; return result;',
            ' }',
            "},'(',',');"
        ].join('\n')
    );
    start();
    await take('ready');
    send({ op: 'signature', offset: 5 });
    assert.equal((await take('hover')).text, 'sum(x, y)\n\nAdd numbers.\n\nSecond');
});

test('machine and session IDs rotate per process even for the same workspace and storage', async t => {
    const first = createFixture(t);
    fs.mkdirSync(path.join(first.root, '.vscode'));
    fs.writeFileSync(
        path.join(first.root, '.vscode', 'settings.json'),
        JSON.stringify({
            'telemetry.telemetryLevel': 'all',
            'telemetry.enableTelemetry': true,
            'telemetry.enableCrashReporter': true
        })
    );
    async function readDigest(f) {
        f.extension(async (v, assert) => {
            const { machineId, sessionId } = v.env;
            const uuid = /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
            assert.match(machineId, uuid);
            assert.match(sessionId, uuid);
            assert.notEqual(machineId, sessionId);
            assert.equal(Reflect.set(v.env, 'machineId', 'stable'), false);
            assert.equal(Reflect.set(v.env, 'isTelemetryEnabled', true), false);
            assert.equal(v.env.isTelemetryEnabled, false);
            const telemetry = v.workspace.getConfiguration('telemetry');
            assert.equal(telemetry.get('telemetryLevel'), 'off');
            assert.equal(telemetry.get('enableTelemetry'), false);
            assert.equal(telemetry.get('enableCrashReporter'), false);
            await assert.rejects(telemetry.update('telemetryLevel', 'all'), /disabled/);
            await assert.rejects(v.workspace.getConfiguration().update('telemetry', {}), /disabled/);
            let calls = 0;
            const logger = v.env.createTelemetryLogger({
                sendEventData() {
                    calls++;
                },
                sendErrorData() {
                    calls++;
                }
            });
            logger.logUsage('test');
            logger.logError(new Error('test'));
            logger.dispose();
            assert.equal(calls, 0);
            assert.equal(logger.isUsageEnabled, false);
            assert.equal(logger.isErrorsEnabled, false);
            assert.equal(v.env.machineId, machineId);
            // Return fingerprints from the test extension, never the underlying IDs.
            const hash = value => require('node:crypto').createHash('sha256').update(value).digest('hex');
            await v.window.showInformationMessage(JSON.stringify([hash(machineId), hash(sessionId)]));
        });
        f.start(first.doc, [], { root: first.root, storage: first.storage });
        await f.take('ready');
        return JSON.parse((await f.take('message', m => m.level === 'info')).text);
    }
    const one = await readDigest(first);
    const two = await readDigest(createFixture(t));
    assert.notEqual(one[0], two[0]);
    assert.notEqual(one[1], two[1]);
});

// Optional live VS Code language-client adapter test. The supplied path is
// the absolute path to the locally installed vscode-languageclient package.
// The server runs entirely over in-memory streams and does no network I/O.
const clients = [process.env.OXIDE_LANGUAGECLIENT_NODE];
if (process.env.OXIDE_LANGUAGECLIENT_NEXT) clients.push(process.env.OXIDE_LANGUAGECLIENT_NEXT);
for (const library of clients) {
    const label = library ? require(path.join(library, 'package.json')).version : 'optional';
    test('vscode-languageclient ' + label + ' and in-memory protocol server', { skip: !library }, async t => {
        assert.ok(path.isAbsolute(library));
        const entry = require.resolve('vscode-languageclient/node', { paths: [library] });
        const { start, send, fixture, take } = createFixture(t);
        fixture(
            'client',
            { activationEvents: ['onLanguage:abc'] },
            [
                "const vscode=require('vscode');",
                "const { PassThrough }=require('node:stream');",
                'const { LanguageClient }=require(' + JSON.stringify(entry) + ');',
                'const clientData=new PassThrough(), serverData=new PassThrough();',
                'let buffer=Buffer.alloc(0);',
                "clientData.on('data', chunk=>{",
                ' buffer=Buffer.concat([buffer,chunk]);',
                ' for(;;){',
                "   const end=buffer.indexOf('\\r\\n\\r\\n'); if(end===-1)return;",
                '   const size=Number(/Content-Length: (\\d+)/i.exec(buffer.subarray(0,end).toString())[1]);',
                '   const stop=end+4+size;if(buffer.length<stop)return;',
                '   const msg=JSON.parse(buffer.subarray(end+4,stop)); buffer=buffer.subarray(stop);',
                '   if(msg.id===undefined)continue;',
                '   let result=null;',
                "   if(msg.method==='initialize')result={capabilities:{textDocumentSync:1,completionProvider:{},hoverProvider:true}};",
                "   if(msg.method==='textDocument/completion')result=[{label:'only',kind:2,detail:'from server'}];",
                "   if(msg.method==='textDocument/hover')result={contents:{kind:'plaintext',value:'server hover'}};",
                "   const body=JSON.stringify({jsonrpc:'2.0',id:msg.id,result});",
                "   serverData.write('Content-Length: '+Buffer.byteLength(body)+'\\r\\n\\r\\n'+body);",
                ' }',
                '});',
                'let client;',
                'exports.activate=async()=>{',
                ' try {',
                "   client=new LanguageClient('abc','ABC',async()=>({reader:serverData,writer:clientData}),",
                "     {documentSelector:[{scheme:'file',language:'abc'}]});",
                '   await client.start();',
                ' }catch(error){throw new Error(error.stack)}',
                '};',
                'exports.deactivate=()=>client?.stop();'
            ].join('\n')
        );
        start();
        await take('ready');
        send({ op: 'hover', offset: 4 });
        send({ op: 'complete', offset: 4 });
        assert.equal((await take('hover')).text, 'server hover');
        const completion = (await take('complete')).items[0];
        assert.equal(completion.label, 'only');
        assert.equal(completion.detail, 'from server');
    });
}

test('QuickPick event handlers, language status, and navigation to a second document', async t => {
    const { root, doc, fixture, start, send, take } = createFixture(t);
    const second = path.join(root, 'second.abc');
    fs.writeFileSync(second, 'second');
    fixture(
        'picker',
        { activationEvents: ['onLanguage:abc'] },
        [
            "const v=require('vscode');",
            'exports.activate=ctx=>{',
            " const status=v.languages.createLanguageStatusItem('abc-status','abc');",
            " status.text='ABC ready';",
            ' const pick=v.window.createQuickPick();',
            " pick.title='Choose a file'; pick.items=[{label:'second.abc'}];",
            ' pick.onDidAccept(async()=>{',
            "  const uri=v.Uri.joinPath(ctx.extensionUri,'..',pick.activeItems[0].label);",
            '  const ed=await v.window.showTextDocument(uri,{selection:new v.Range(0,0,0,3)});',
            '  v.window.showInformationMessage(ed.document.getText(ed.selection));',
            ' });',
            " ctx.subscriptions.push(pick,status,v.commands.registerCommand('pick',()=>pick.show()));",
            '};'
        ].join('\n')
    );
    start();
    await take('ready');
    await take('status', m => m.text === 'ABC ready');
    send({ op: 'command', id: 'pick' });
    const prompt = await take('prompt');
    assert.equal(prompt.items[0].label, 'second.abc');
    send({ op: 'reply', key: prompt.key, value: 0 });
    assert.equal((await take('definition')).target, second);
    send({ op: 'sync', document: { ...doc, path: second, text: 'second', anchor: 0, head: 0 } });
    assert.equal((await take('select')).head, 3);
    assert.equal((await take('message')).text, 'sec');
});

test('workspaceContains activation, dependencies, file search, and lifecycle', async t => {
    const { fixture, start, take } = createFixture(t);
    fixture('common', {}, 'exports.activate=()=>({ready:true});');
    fixture(
        'search',
        { activationEvents: ['workspaceContains:**/*.abc'], extensionDependencies: ['fixture.common'] },
        [
            "const v=require('vscode');",
            'exports.activate=async ctx=>{',
            " const pattern=new v.RelativePattern(v.workspace.workspaceFolders[0],'**/*.abc');",
            ' const files=await v.workspace.findFiles(pattern);',
            ' const watch=v.workspace.createFileSystemWatcher(pattern);',
            ' ctx.subscriptions.push(watch);',
            " if(v.extensions.getExtension('fixture.common').exports.ready)",
            "  await v.window.showInformationMessage('Found '+files.length);",
            '};'
        ].join('\n')
    );
    start(null);
    await take('ready');
    assert.equal((await take('message')).text, 'Found 1');
});

if (process.env.OXIDE_LANGUAGECLIENT_NEXT) {
    test('real language server and JSON language service handle validation, hover, IntelliSense and formatting', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert, ctx) => {
            const moduleFromLibrary = name =>
                require(require.resolve(name, { paths: [process.env.OXIDE_LANGUAGECLIENT_NEXT] }));
            const { LanguageClient } = moduleFromLibrary('vscode-languageclient/node');
            const lsp = moduleFromLibrary('vscode-languageserver/node');
            const { TextDocument } = moduleFromLibrary('vscode-languageserver-textdocument');
            const { getLanguageService } = moduleFromLibrary('vscode-json-languageservice');
            const { PassThrough } = require('node:stream');
            const toServer = new PassThrough(),
                fromServer = new PassThrough();
            const service = getLanguageService({});
            const schema = {
                type: 'object',
                additionalProperties: false,
                properties: {
                    mode: { type: 'string', description: 'Select a local mode', enum: ['enabled', 'disabled'] },
                    maxItems: { type: 'integer', description: 'Limit the count' }
                }
            };
            service.configure({
                validate: true,
                schemas: [{ uri: 'fixture://schema/test', fileMatch: ['*.json'], schema }]
            });
            const connection = lsp.createConnection(toServer, fromServer);
            const docs = new lsp.TextDocuments(TextDocument);
            const get = params => docs.get(params.textDocument.uri);
            connection.onInitialize(() => ({
                capabilities: {
                    textDocumentSync: lsp.TextDocumentSyncKind.Full,
                    hoverProvider: true,
                    completionProvider: {},
                    documentFormattingProvider: true
                }
            }));
            connection.onHover(params => {
                const doc = get(params);
                return service.doHover(doc, params.position, service.parseJSONDocument(doc));
            });
            connection.onCompletion(params => {
                const doc = get(params);
                return service.doComplete(doc, params.position, service.parseJSONDocument(doc));
            });
            connection.onDocumentFormatting(params => service.format(get(params), undefined, params.options));
            docs.onDidChangeContent(async event => {
                const doc = event.document;
                const diagnostics = await service.doValidation(doc, service.parseJSONDocument(doc));
                await connection.sendDiagnostics({ uri: doc.uri, diagnostics });
            });
            docs.listen(connection);
            connection.listen();
            const client = new LanguageClient(
                'json',
                'Test JSON',
                async () => ({ reader: fromServer, writer: toServer }),
                {
                    documentSelector: [{ scheme: 'file', language: 'json' }]
                }
            );
            await client.start();
            assert.ok(client.isRunning());
            ctx.subscriptions.push(client);
        });
        const text = '{"mode":"bad","ma":1}';
        const doc = {
            ...f.doc,
            text,
            path: path.join(f.root, 'sample.json'),
            language: 'json',
            anchor: 2,
            head: 2
        };
        fs.writeFileSync(doc.path, text);
        f.start(doc, ['tabs', 'document', 'workspaceEdits', 'editAck']);
        await f.take('ready');
        const diagnostics = await f.take('diagnostics', d => d.items.length > 0);
        assert.ok(diagnostics.items.some(d => d.message.includes('enabled')));
        f.send({ op: 'hover', offset: 3 });
        assert.match((await f.take('hover')).text, /Select a local mode/);
        f.send({ op: 'complete', offset: text.indexOf('ma') + 2 });
        const suggestions = await f.take('complete');
        assert.ok(suggestions.items.some(item => item.label === 'maxItems'));
        f.send({ op: 'format', tabSize: 2, insertSpaces: true });
        const format = await f.take('edit');
        assert.ok(format.edits.some(edit => edit.text.includes('\n')));
        f.reply(format, true);
    });
}
require('./extension-workspace.cjs')(createFixture);
require('./extension-quick-input.cjs')(createFixture);
require('./extension-output.cjs')(createFixture);
require('./extension-providers.cjs')(createFixture);
require('./extension-tasks.cjs')(createFixture);
require('./extension-webview.cjs')(createFixture);
require('./extension-debug.cjs')(createFixture);
require('./extension-chat.cjs')(createFixture);
if (process.env.OXIDE_OSS_SOURCE) require('./extension-upstream.cjs')(createFixture);
