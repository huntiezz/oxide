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
function createFixture(t, useDemo = false, { offline = false } = {}) {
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
        'secrets',
        'links',
        'output',
        'quick-input',
        'types',
        'workspace',
        'schemas',
        'providers',
        'tasks',
        'environment',
        'testing',
        'test-bridge',
        'views',
        'notebooks',
        'scm',
        'webview',
        'debug',
        'comments',
        'comment-gutter',
        'chat-edits',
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
    const noNetwork = path.join(root, '.network-attempt');
    let env = process.env;
    if (offline) {
        const preload = path.join(runtime, 'fixture-offline.cjs');

        fs.writeFileSync(
            preload,
            [
                "'use strict';",
                "const fs=require('node:fs');",
                "require('node:net').Socket.prototype.connect=function(){",
                '  fs.writeFileSync(' + JSON.stringify(noNetwork) + ",'attempted');",
                "  throw new Error('These upstream tests require offline operation');",
                '};'
            ].join('\n')
        );
        env = Object.fromEntries(
            [
                'SystemRoot',
                'windir',
                'ComSpec',
                'PATH',
                'PATHEXT',
                'TEMP',
                'TMP',
                'TMPDIR',
                'LANG',
                'LC_ALL',
                'SHELL',
                'TERM'
            ]
                .filter(k => process.env[k])
                .map(k => [k, process.env[k]])
        );
        Object.assign(env, {
            GIT_CONFIG_NOSYSTEM: '1',
            GIT_CONFIG_GLOBAL: path.join(root, 'empty'),
            GIT_TERMINAL_PROMPT: '0',
            GIT_ALLOW_PROTOCOL: 'file',
            GIT_CEILING_DIRECTORIES: root,
            HOME: root,
            USERPROFILE: root,
            APPDATA: root,
            LOCALAPPDATA: root,
            XDG_CONFIG_HOME: root,
            XDG_DATA_HOME: root,
            NODE_OPTIONS: '--require=' + JSON.stringify(preload.replaceAll('\\', '/')),
            OTEL_SDK_DISABLED: 'true',
            NO_TELEMETRY: '1',
            DISABLE_TELEMETRY: '1'
        });
    }
    const child = cp.spawn(process.execPath, [path.join(runtime, path.basename(host))], {
        windowsHide: true,
        env,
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
        const attempted = offline && fs.existsSync(noNetwork);
        // Clean up this fixture's disposable workspace only.
        if (path.dirname(root) === base && path.basename(root).startsWith('oxide-host-test-'))
            fs.rmSync(root, { recursive: true, force: true, maxRetries: 8, retryDelay: 90 });
        assert.equal(attempted, false, 'The offline fixture attempted a network connection');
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
test('native notification actions preserve original objects, modal detail and explicit dismissal', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const apply = { title: 'Apply', metadata: 'extension private' };
        apply.circular = apply;
        const close = { title: 'Keep Editing', isCloseAffordance: true };
        const choice = await v.window.showWarningMessage(
            'Replace this file?',
            { modal: true, detail: 'The saved version will change.' },
            apply,
            close
        );
        assert.equal(choice, close);
        assert.equal(await v.window.showErrorMessage('Build failed', 'Retry', 'Logs'), 'Logs');
        assert.equal(await v.window.showInformationMessage('Review'), undefined);
        assert.equal(await v.window.showInformationMessage('Read before continuing', { modal: true }), undefined);
        assert.equal(await v.window.showWarningMessage('Can be closed', 'Retry', close), undefined);
    });
    f.start(f.doc, ['messageActions', 'quickInput']);
    const first = await f.take('messageAction');
    assert.equal(first.extension, 'fixture.check');
    assert.equal(first.level, 'warn');
    assert.equal(first.modal, true);
    assert.equal(first.detail, 'The saved version will change.');
    assert.deepEqual(first.actions, [
        { title: 'Apply', close: false },
        { title: 'Keep Editing', close: true }
    ]);
    assert.ok(!JSON.stringify(first).includes('extension private'));
    f.reply(first, 1);
    const second = await f.take('messageAction');
    assert.equal(second.modal, false);
    assert.equal(second.level, 'error');
    f.reply(second, 1);
    await f.take('message', e => e.text === 'Review');
    const info = await f.take('messageAction');
    assert.deepEqual(info.actions, []);
    f.reply(info, null);
    f.reply(await f.take('messageAction'), null);
    await f.take('ready');
});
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
            " const warning=new v.Diagnostic(word,'warning',v.DiagnosticSeverity.Warning);warning.source='Fixture';collection.set(d.uri,[warning]);",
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
    assert.deepEqual(result.items, [{ start: 2, end: 5, message: 'warning', severity: 2, source: 'Fixture' }]);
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

test('native multi-document highlights include only selected visible splits and honor single-file mode', async t => {
    const f = createFixture(t);
    f.extension(
        async (v, assert) => {
            const hit = new v.DocumentHighlight(new v.Range(0, 2, 0, 5), v.DocumentHighlightKind.Write);
            v.languages.registerDocumentHighlightProvider('abc', { provideDocumentHighlights: () => [] });
            v.languages.registerMultiDocumentHighlightProvider('abc', {
                provideMultiDocumentHighlights(doc, p, others, token) {
                    assert.equal(others.length, 1);
                    assert.equal(p.character, 3);
                    assert.equal(token.isCancellationRequested, false);
                    return [
                        new v.MultiDocumentHighlight(doc.uri, [hit]),
                        new v.MultiDocumentHighlight(others[0].uri, [hit]),
                        new v.MultiDocumentHighlight(v.Uri.joinPath(doc.uri, 'unrelated'), [hit])
                    ];
                }
            });
        },
        { enabledApiProposals: ['multiDocumentHighlightProvider'] }
    );
    f.start(f.doc, ['tabs', 'tabGroups', 'documentHighlights']);
    await f.take('ready');
    const other = { ...f.doc, path: path.join(f.root, 'second.abc'), version: 12 };
    const hidden = { ...f.doc, path: path.join(f.root, 'hidden.abc') };
    f.send({
        op: 'tabs',
        tabs: [f.doc, other, hidden],
        active: f.doc.path,
        activeGroup: 1,
        groups: [
            { id: 1, viewColumn: 1, active: f.doc.path, tabs: [f.doc.path, hidden.path] },
            { id: 2, viewColumn: 2, active: other.path, tabs: [other.path] }
        ]
    });
    f.send({ op: 'documentHighlights', offset: 3, ticket: 1, multiFile: true });
    const both = await f.take('documentHighlights');
    assert.equal(both.handled, true);
    assert.deepEqual(both.items, [{ start: 2, end: 5, kind: 2 }]);
    assert.deepEqual(both.otherDocuments, [{ path: other.path, version: 12, language: 'abc', items: both.items }]);
    f.send({ op: 'documentHighlights', offset: 3, ticket: 2, multiFile: false });
    const single = await f.take('documentHighlights');
    assert.deepEqual(single.items, []);
    assert.deepEqual(single.otherDocuments, []);
});
test('native hover verbosity remembers the exact previous hover only at the same document position', async t => {
    const f = createFixture(t);
    f.extension(
        async (v, assert) => {
            let last,
                level = 0;
            v.languages.registerHoverProvider('*', {
                provideHover(doc, pos, token, context) {
                    if (pos.character === 0) return;
                    if (pos.character === 4) {
                        assert.equal(context.previousHover, undefined);
                        return new v.Hover('Plain');
                    }
                    assert.equal(context.previousHover, last);
                    level += context.verbosityDelta;
                    last = new v.VerboseHover('Level ' + level, undefined, level < 2, level > 0);
                    return last;
                }
            });
        },
        { enabledApiProposals: ['editorHoverVerbosityLevel'] }
    );
    f.start(f.doc);
    await f.take('ready');
    let ticket = 0;
    const ask = async (offset, verbosityLevel) => {
        f.send({ op: 'hover', ticket: ++ticket, offset, verbosityLevel });
        const result = await f.take('hover');
        assert.equal(result.ticket, ticket);
        return result;
    };
    for (const level of [0, 1, 2, 0]) {
        const result = await ask(3, level);
        assert.equal(result.text, 'Level ' + level);
        assert.deepEqual(result.verbosity, { level, more: level < 2, less: level > 0 });
    }
    assert.equal((await ask(4, 0)).verbosity, undefined);
    assert.equal((await ask(0, 0)).handled, false);
});
test('native completions preserve prefixes and word initials ahead of large subsequence lists', async t => {
    const f = createFixture(t);
    f.extension(async v => {
        v.languages.registerCompletionItemProvider('*', {
            provideCompletionItems() {
                return [
                    ...Array.from({ length: 130 }, (_, i) => 'globalcameraoption' + i),
                    'getComputedProperty',
                    'get_config_path',
                    'gcpFirst',
                    'getProperty'
                ].map(label => new v.CompletionItem(label));
            }
        });
    });
    f.start({ ...f.doc, text: 'gcp', head: 3, anchor: 3 });
    await f.take('ready');
    f.send({ op: 'complete', offset: 3 });
    const { items } = await f.take('complete');
    assert.equal(items.length, 100);
    assert.equal(items[0].label, 'gcpFirst');
    assert.deepEqual(
        new Set(items.slice(1, 3).map(i => i.label)),
        new Set(['getComputedProperty', 'get_config_path'])
    );
    assert.ok(items.some(i => i.label.startsWith('globalcameraoption')));
    assert.ok(!items.some(i => i.label === 'getProperty'));
});
test('native document highlights preserve UTF-16 positions and read/write kinds, including empty responses', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const hit = (line, start, end, kind) => new v.DocumentHighlight(new v.Range(line, start, line, end), kind);
        v.languages.registerDocumentHighlightProvider('abc', {
            provideDocumentHighlights(doc, p) {
                assert.equal(doc.languageId, 'abc');
                if (p.character === 0) return [];
                if (p.character === 2)
                    return [
                        hit(0, 2, 5, v.DocumentHighlightKind.Read),
                        hit(1, 0, 3, v.DocumentHighlightKind.Write),
                        hit(1, 4, 8, v.DocumentHighlightKind.Write),
                        hit(0, 1, 1, v.DocumentHighlightKind.Text)
                    ];
            }
        });
        v.languages.registerDocumentHighlightProvider('*', {
            provideDocumentHighlights(doc, p) {
                if (p.character === 3) return;
                return Array(5000).fill(hit(0, 2, 5));
            }
        });
    });
    f.start(f.doc, ['documentHighlights']);
    await f.take('ready');
    const ask = async offset => {
        f.send({ op: 'documentHighlights', offset, ticket: 90 + offset });
        const res = await f.take('documentHighlights');
        assert.equal(res.ticket, 90 + offset);
        assert.equal(res.handled, offset !== 3);
        assert.equal(res.offset, offset);
        assert.equal(res.path, f.doc.path);
        assert.equal(res.version, f.doc.version);
        assert.equal(res.language, 'abc');
        return res.items;
    };
    assert.deepEqual(await ask(0), []);
    assert.deepEqual(await ask(3), []);
    assert.deepEqual(await ask(2), [
        { start: 2, end: 5, kind: 1 },
        { start: 7, end: 10, kind: 2 }
    ]);
    const bulk = await ask(4);
    assert.equal(bulk.length, 4096);
    assert.equal(bulk[0].kind, 0);
});
test('native semantic tokens keep each provider legend and absolute UTF-16 document deltas', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const changes = new v.EventEmitter();
        const wrong = new v.SemanticTokensLegend(['variable']);
        // A missing and a malformed result must not contaminate the fallback legend.
        const skip = v.languages.registerDocumentSemanticTokensProvider(
            'abc',
            {
                provideDocumentSemanticTokens: () => undefined
            },
            wrong
        );
        const invalid = v.languages.registerDocumentSemanticTokensProvider(
            'abc',
            {
                provideDocumentSemanticTokens: () => new v.SemanticTokens(new Uint32Array([0, 2, 1, 1, 0]))
            },
            wrong
        );
        const legend = new v.SemanticTokensLegend(['keyword', 'property'], ['readonly']);
        const full = v.languages.registerDocumentSemanticTokensProvider(
            '*',
            {
                onDidChangeSemanticTokens: changes.event,
                provideDocumentSemanticTokens(doc) {
                    assert.equal(doc.getText(), '😀one\r\ntwo');
                    const builder = new v.SemanticTokensBuilder(legend);
                    builder.push(new v.Range(1, 0, 1, 3), 'keyword');
                    builder.push(new v.Range(0, 2, 0, 5), 'property', ['readonly']);
                    return builder.build('a');
                }
            },
            legend
        );
        const range = v.languages.registerDocumentRangeSemanticTokensProvider(
            'abc',
            {
                provideDocumentRangeSemanticTokens(doc, r) {
                    assert.equal(doc.getText(r), 'two');
                    const builder = new v.SemanticTokensBuilder(wrong);
                    builder.push(r, 'variable');
                    return builder.build();
                }
            },
            wrong
        );
        v.commands.registerCommand('fixture.refresh', () => {
            changes.fire();
            changes.fire();
            changes.fire();
        });
        v.commands.registerCommand('fixture.remove', () => {
            skip.dispose();
            invalid.dispose();
            full.dispose();
            range.dispose();
        });
    });
    f.start(f.doc, ['semanticTokens']);
    await f.take('ready');
    const refresh = await f.take('refreshSemanticTokens');
    assert.equal(refresh.path, f.doc.path);
    assert.equal(refresh.language, 'abc');
    f.send({ op: 'semanticTokens', ticket: 6 });
    const whole = await f.take('semanticTokens');
    assert.equal(whole.ticket, 6);
    assert.equal(whole.handled, true);
    assert.equal(whole.version, 3);
    assert.equal(whole.language, 'abc');
    assert.equal(whole.path, f.doc.path);
    assert.deepEqual(whole.legend, { tokenTypes: ['keyword', 'property'], tokenModifiers: ['readonly'] });
    assert.deepEqual(whole.data, [0, 2, 3, 1, 1, 1, 0, 3, 0, 0]);
    f.send({ op: 'semanticTokens', ticket: 7, start: 7, end: 10 });
    const part = await f.take('semanticTokens');
    assert.equal(part.ticket, 7);
    assert.deepEqual(part.legend, { tokenTypes: ['variable'], tokenModifiers: [] });
    assert.deepEqual(part.data, [1, 0, 3, 0, 0]);
    f.send({ op: 'command', id: 'fixture.refresh' });
    await f.take('refreshSemanticTokens');
    await wait(100);
    assert.equal(
        f.output.some(x => x.op === 'refreshSemanticTokens'),
        false
    );
    f.send({ op: 'command', id: 'fixture.remove' });
    await f.take('refreshSemanticTokens');
    f.send({ op: 'semanticTokens', ticket: 8 });
    const none = await f.take('semanticTokens');
    assert.equal(none.handled, false);
    assert.deepEqual(none.data, []);
    assert.deepEqual(none.legend, { tokenTypes: [], tokenModifiers: [] });
});
test('native semantic tokens cancel superseded work and bound large documents to requested ranges', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const legend = new v.SemanticTokensLegend(['class']);
        let first = true;
        v.languages.registerDocumentSemanticTokensProvider(
            '*',
            {
                async provideDocumentSemanticTokens(doc, token) {
                    assert.ok(doc.getText().length <= 100000);
                    if (first) {
                        first = false;
                        await v.window.showInformationMessage('Waiting');
                        await new Promise(resolve =>
                            token.isCancellationRequested ? resolve() : token.onCancellationRequested(resolve)
                        );
                        await v.window.showInformationMessage('Cancelled');
                    }
                    return new v.SemanticTokens(new Uint32Array([0, 2, 1, 0, 0]));
                }
            },
            legend
        );
        v.languages.registerDocumentRangeSemanticTokensProvider(
            '*',
            {
                provideDocumentRangeSemanticTokens(doc, r) {
                    const b = new v.SemanticTokensBuilder(legend);
                    b.push(r, 'class');
                    return b.build();
                }
            },
            legend
        );
    });
    f.start(f.doc, ['semanticTokens']);
    await f.take('ready');
    f.send({ op: 'semanticTokens', ticket: 10 });
    await f.take('message', x => x.text === 'Waiting');
    f.send({ op: 'semanticTokens', ticket: 11 });
    await f.take('message', x => x.text === 'Cancelled');
    assert.equal((await f.take('semanticTokens')).ticket, 11);
    f.send({ op: 'sync', document: { ...f.doc, text: 'x'.repeat(100007), version: 4 } });
    for (const [ticket, params] of [
        [12, {}],
        [13, { start: 1, end: 100007 }],
        [14, { start: -5, end: 4 }]
    ]) {
        f.send({ op: 'semanticTokens', ticket, ...params });
        const response = await f.take('semanticTokens');
        assert.equal(response.ticket, ticket);
        assert.deepEqual(response.data, []);
    }
    f.send({ op: 'semanticTokens', ticket: 15, start: 100001, end: 100007 });
    assert.deepEqual((await f.take('semanticTokens')).data, [0, 100001, 6, 0, 0]);
    assert.equal(
        f.output.some(x => x.op === 'semanticTokens'),
        false
    );
});
test('structured signature help preserves UTF-16 ranges, overload and argument selection and clears empty results', async t => {
    const f = createFixture(t);
    f.extension(async v => {
        v.languages.registerSignatureHelpProvider('*', {
            provideSignatureHelp(doc, pos) {
                if (pos.character === 0) return;
                if (pos.character === 2) throw new Error('test signature failure');
                const result = new v.SignatureHelp();
                result.activeSignature = 1;
                result.activeParameter = 0;
                const sig = new v.SignatureInformation('sum(\u{1f34e}, y)', new v.MarkdownString('Two numbers'));
                sig.activeParameter = 1;
                sig.parameters.push(
                    new v.ParameterInformation([4, 6], 'First'),
                    new v.ParameterInformation('y', 'Second')
                );
                result.signatures.push(new v.SignatureInformation('sum()'), sig);
                return result;
            }
        });
    });
    f.start(f.doc, ['signatureHelp']);
    await f.take('ready');
    f.send({ op: 'command', id: 'editor.action.triggerParameterHints' });
    const request = await f.take('requestSignature');
    assert.equal(request.path, f.doc.path);
    assert.equal(request.version, f.doc.version);
    assert.equal(request.offset, f.doc.head);
    const ask = offset => f.send({ op: 'signature', offset, ticket: 42 });
    ask(5);
    const selected = await f.take('signature');
    assert.equal(selected.offset, 5);
    assert.equal(selected.ticket, 42);
    assert.equal(selected.activeSignature, 1);
    assert.equal(selected.signatures[1].activeParameter, 1);
    assert.equal(selected.signatures[1].documentation, 'Two numbers');
    assert.deepEqual(selected.signatures[1].parameters, [
        { label: [4, 6], documentation: 'First' },
        { label: 'y', documentation: 'Second' }
    ]);
    ask(0);
    assert.deepEqual((await f.take('signature')).signatures, []);
    ask(2);
    assert.match((await f.take('message', e => e.level === 'error')).text, /test signature failure/);
    assert.deepEqual((await f.take('signature')).signatures, []);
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
require('./extension-scm.cjs')(createFixture);
require('./extension-notebooks.cjs')(createFixture);
require('./extension-views.cjs')(createFixture);
require('./extension-workspace.cjs')(createFixture);
require('./extension-quick-input.cjs')(createFixture);
require('./extension-output.cjs')(createFixture);
require('./extension-providers.cjs')(createFixture);
require('./extension-tasks.cjs')(createFixture);
require('./extension-webview.cjs')(createFixture);
if (process.env.OXIDE_WEBVIEW_PLAYWRIGHT) require('./extension-browser.cjs')(createFixture);
require('./extension-debug.cjs')(createFixture);
require('./extension-chat.cjs')(createFixture);
require('./extension-comments.cjs')(createFixture);
require('./extension-secrets.cjs')(createFixture);
if (process.env.OXIDE_OSS_SOURCE) require('./extension-upstream.cjs')(createFixture);
if (
    process.env.OXIDE_OSS_SOURCE &&
    process.env.OXIDE_GIT_FIXTURE &&
    (process.env.OXIDE_OSS_ESBUILD || process.env.OXIDE_WEBVIEW_ESBUILD)
)
    require('./extension-git.cjs')(createFixture);

test('native inlay hints and code lenses resolve visible rows, preserve UTF-16 and reject stale click keys', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const id = { private: 'stored inside host' };
        let clicks = 0,
            resolved = 0;
        const hints = new v.EventEmitter(),
            lenses = new v.EventEmitter();
        v.languages.registerInlayHintsProvider('abc', {
            onDidChangeInlayHints: hints.event,
            provideInlayHints(d, r) {
                assert.equal(d.offsetAt(r.start), 2);
                assert.equal(d.offsetAt(r.end), 7);
                const label = new v.InlayHintLabelPart('name');
                const hint = new v.InlayHint(
                    new v.Position(0, 2),
                    [label, new v.InlayHintLabelPart(':')],
                    v.InlayHintKind.Parameter
                );
                hint.paddingRight = true;
                const end = new v.InlayHint(new v.Position(0, 5), ': bool', v.InlayHintKind.Type);
                end.paddingLeft = true;
                end.textEdits = [
                    v.TextEdit.delete(new v.Range(0, 0, 0, 4)),
                    v.TextEdit.insert(new v.Position(0, 2), 'x')
                ];
                return [
                    end,
                    hint,
                    new v.InlayHint(new v.Position(0, 0), 'outside'),
                    new v.InlayHint(new v.Position(0, 40), 'invalid')
                ];
            },
            resolveInlayHint(hint) {
                hint.tooltip = new v.MarkdownString('Prefix');
                hint.textEdits = [v.TextEdit.insert(hint.position, 'name: ')];
                return hint;
            }
        });
        v.languages.registerCodeLensProvider('abc', {
            onDidChangeCodeLenses: lenses.event,
            provideCodeLenses() {
                const lens = i => new v.CodeLens(new v.Range(i, 0, i, 1));
                return [lens(0), lens(1)];
            },
            resolveCodeLens(lens) {
                assert.equal(lens.range.start.line, 1);
                lens.command = {
                    command: 'privateClick',
                    title: '1 reference',
                    tooltip: 'Open references',
                    arguments: [id]
                };
                resolved++;
                return lens;
            }
        });
        v.commands.registerCommand('privateClick', arg => {
            assert.equal(arg, id);
            v.window.showInformationMessage('clicked ' + ++clicks);
        });
        v.commands.registerCommand('refreshLenses', () => {
            for (let i = 0; i < 5; i++) {
                hints.fire();
                lenses.fire();
            }
        });
        v.commands.registerCommand('check', () => {
            assert.equal(resolved, 1);
            assert.equal(clicks, 1);
            v.window.showInformationMessage('checked clicks');
        });
    });
    f.start(f.doc, ['inlayHints', 'codeLenses']);
    await f.take('ready');
    await f.take('refreshInlayHints');
    await f.take('refreshCodeLenses');
    f.send({ op: 'inlayHints', ticket: 5, offset: 2, end: 7 });
    const result = await f.take('inlayHints');
    assert.equal(result.handled, true);
    assert.deepEqual([result.offset, result.end, result.ticket], [2, 7, 5]);
    assert.deepEqual(result.items, [
        {
            offset: 2,
            label: 'name:',
            tooltip: 'Prefix',
            kind: 2,
            paddingLeft: false,
            paddingRight: true,
            edits: [{ start: 2, end: 2, text: 'name: ' }]
        },
        { offset: 5, label: ': bool', kind: 1, paddingLeft: true, paddingRight: false }
    ]);
    f.send({ op: 'codeLenses', ticket: 6, offset: 7, end: 10 });
    const response = await f.take('codeLenses');
    assert.equal(response.handled, true);
    assert.equal(response.ticket, 6);
    assert.equal(response.items.length, 1);
    const key = response.items[0].key;
    assert.ok(Number.isSafeInteger(key));
    assert.deepEqual(response.items[0], { offset: 7, title: '1 reference', tooltip: 'Open references', key });
    const invoke = { op: 'invokeLens', key, path: f.doc.path, version: f.doc.version };
    f.send({ ...invoke, path: 'bad' });
    f.send({ ...invoke, version: 100 });
    f.send(invoke);
    await f.take('message', v => v.text === 'clicked 1');
    f.send({ op: 'command', id: 'refreshLenses' });
    await f.take('refreshInlayHints');
    await f.take('refreshCodeLenses');
    f.send(invoke);
    f.send({ op: 'command', id: 'check' });
    await f.take('message', v => v.text === 'checked clicks');
    assert.ok(!f.output.some(o => o.op === 'refreshInlayHints' || o.op === 'refreshCodeLenses'));
});
test('native inline completions retain snippet, default ranges, command identity and bounded text', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const id = { private: 'private argument' };
        let count = 0;
        v.languages.registerInlineCompletionItemProvider('abc', {
            provideInlineCompletionItems(d, p, c) {
                assert.equal(d.offsetAt(p), 4);
                const trigger = c.triggerKind === v.InlineCompletionTriggerKind.Invoke ? 'manual' : 'automatic';
                const item = new v.InlineCompletionItem(new v.SnippetString('one$0'), undefined, {
                    command: 'accepted',
                    arguments: [id]
                });
                item.filterText = 'one';
                return new v.InlineCompletionList([
                    item,
                    new v.InlineCompletionItem('one ' + trigger, new v.Range(0, 2, 0, 4)),
                    new v.InlineCompletionItem('a'.repeat(65537)),
                    new v.InlineCompletionItem('🚀'.repeat(17000)),
                    new v.InlineCompletionItem('crosses lines', new v.Range(0, 2, 1, 1)),
                    ...Array(25).fill(new v.InlineCompletionItem('one last'))
                ]);
            }
        });
        v.commands.registerCommand('request', () =>
            v.commands.executeCommand('editor.action.inlineSuggest.trigger')
        );
        v.commands.registerCommand('accepted', arg => {
            assert.equal(id, arg);
            assert.equal(++count, 1);
            v.window.showInformationMessage('inline accepted');
        });
    });
    f.start(f.doc, ['inlineCompletions']);
    await f.take('ready');
    f.send({ op: 'command', id: 'request' });
    const trigger = await f.take('requestInlineCompletions');
    assert.equal(trigger.offset, 5);
    let stale, key;
    for (const kind of [0, 1]) {
        f.send({ op: 'inlineCompletions', offset: 4, ticket: 42 + kind, triggerKind: kind });
        const r = await f.take('inlineCompletions');
        assert.equal(r.ticket, 42 + kind);
        assert.equal(r.handled, true);
        assert.equal(r.items.length, 20);
        key = r.items[0].acceptKey;
        assert.ok(Number.isSafeInteger(key));
        assert.deepEqual(r.items[0], {
            start: 2,
            end: 5,
            text: 'one$0',
            snippet: true,
            filter: 'one',
            acceptKey: key
        });
        assert.deepEqual(r.items[1], {
            start: 2,
            end: 4,
            text: 'one ' + (kind ? 'automatic' : 'manual'),
            snippet: false
        });
        assert.equal(JSON.stringify(r).includes('private'), false);
        if (!kind) stale = key;
    }
    f.send({ op: 'completionAccepted', key: stale });
    f.send({ op: 'sync', document: { ...f.doc, text: '😀one!\r\ntwo', version: 4 } });
    f.send({ op: 'completionAccepted', key });
    await f.take('message', e => e.text === 'inline accepted');
    f.send({ op: 'completionAccepted', key });
});

test('native inline proposal callbacks preserve object identity, partial lengths and lifecycle', async t => {
    const f = createFixture(t);
    f.extension(
        async (v, assert) => {
            let list,
                current,
                sequence = 0;
            const report = text => v.window.showInformationMessage(text);
            v.languages.registerInlineCompletionItemProvider('abc', {
                provideInlineCompletionItems(doc, p, context) {
                    assert.ok(context.requestUuid && context.requestIssuedDateTime);
                    assert.equal(p.character, 4);
                    current = new v.InlineCompletionItem('one 🚀');
                    list = new v.InlineCompletionList([current]);
                    return list;
                },
                handleDidShowCompletionItem(item, text) {
                    assert.equal(item, current);
                    assert.equal(text, current.insertText);
                    report('shown ' + ++sequence);
                },
                handleDidPartiallyAcceptCompletionItem(item, info) {
                    assert.equal(item, current);
                    if (typeof info === 'number') assert.equal(info, 3);
                    else {
                        assert.equal(info.acceptedLength, 3);
                        assert.equal(info.kind, v.PartialAcceptTriggerKind.Word);
                        report('word');
                    }
                },
                handleEndOfLifetime(item, reason) {
                    assert.equal(item, current);
                    report('end ' + reason.kind);
                },
                handleDidRejectCompletionItem(item) {
                    assert.equal(item, current);
                    report('reject');
                },
                handleListEndOfLifetime(value, reason) {
                    assert.equal(value, list);
                    assert.equal(reason.kind, v.InlineCompletionsDisposeReasonKind.Other);
                    report('list');
                }
            });
        },
        { enabledApiProposals: ['inlineCompletionsAdditions'] }
    );
    f.start(f.doc, ['inlineCompletions', 'inlineFeedback']);
    await f.take('ready');
    const say = text => f.take('message', m => m.text === text);
    for (const i of [1, 2]) {
        f.send({ op: 'inlineCompletions', offset: 4, ticket: i });
        const key = (await f.take('inlineCompletions')).items[0].acceptKey;
        assert.ok(key);
        f.send({ op: 'inlineShown', key });
        f.send({ op: 'inlineShown', key });
        await say('shown ' + i);
        if (i === 1) {
            f.send({ op: 'inlinePartial', key, acceptedLength: 100, kind: 1 });
            f.send({ op: 'inlinePartial', key, acceptedLength: 3, kind: 1 });
            await say('word');
            f.send({ op: 'completionAccepted', key });
            await say('end 0');
        } else {
            f.send({ op: 'inlineRejected', key });
            await say('reject');
            await say('end 1');
        }
        await say('list');
        f.send({ op: 'completionAccepted', key });
    }
});
test('native reference commands and provider results send bounded trusted locations at the exact anchor', async t => {
    const f = createFixture(t);
    f.extension(async (v, assert) => {
        const doc = v.window.activeTextEditor.document;
        const position = new v.Position(0, 3);
        const first = new v.Location(doc.uri, new v.Range(0, 2, 0, 5));
        const second = new v.Location(doc.uri, new v.Range(1, 0, 1, 3));
        const outside = new v.Location(v.Uri.file(process.execPath), new v.Range(0, 0, 0, 1));
        const all = [first, second, outside];
        v.languages.registerReferenceProvider('abc', {
            provideReferences(d, p) {
                assert.equal(d, doc);
                assert.equal(p.character, 3);
                return all;
            }
        });
        v.languages.registerDefinitionProvider('abc', {
            provideDefinition() {
                return [first, second];
            }
        });
        v.commands.registerCommand('request', command => {
            if (command === 'findReferences')
                return v.commands.executeCommand('editor.action.' + command, doc.uri, position);
            if (command === 'many')
                return v.commands.executeCommand(
                    'editor.action.peekLocations',
                    doc.uri,
                    position,
                    Array(3000).fill(first)
                );
            return v.commands.executeCommand(
                'editor.action.' + command,
                doc.uri,
                position,
                all,
                command === 'goToLocations' ? 'goto' : 'peek'
            );
        });
    });
    f.start(f.doc, ['showReferences']);
    await f.take('ready');
    for (const op of [
        'references',
        'definition',
        'showReferences',
        'peekLocations',
        'goToLocations',
        'findReferences',
        'many'
    ]) {
        if (['references', 'definition'].includes(op)) f.send({ op, offset: 3 });
        else f.send({ op: 'command', id: 'request', args: [op] });
        const res = await f.take('showReferences');
        assert.equal(res.version, f.doc.version);
        assert.equal(res.offset, 3);
        assert.equal(res.path, f.doc.path);
        assert.equal(res.mode, op === 'goToLocations' ? 'goto' : 'peek');
        assert.equal(res.items.length, op === 'goToLocations' ? 1 : op === 'many' ? 2048 : 2);
        assert.ok(res.items.every(i => i.path === f.doc.path));
        assert.deepEqual(res.items[0], { path: f.doc.path, line: 0, column: 2, endLine: 0, endColumn: 5 });
    }
});
