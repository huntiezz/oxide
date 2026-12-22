'use strict';
// This optional suite runs selected built-in extension sources from an
// explicitly supplied local checkout. It never uses the user's extensions.
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { test } = require('node:test');
const checkout = path.resolve(process.env.OXIDE_OSS_SOURCE);
const ts = require(path.join(checkout, 'node_modules/typescript'));
const features = [
    'tabs',
    'document',
    'workspaceEdits',
    'editAck',
    'dialogs',
    'saveAs',
    'decorations',
    'clipboard'
];

function install(fixture, name) {
    const source = path.join(checkout, 'extensions', name);
    const dir = path.join(fixture.root, 'upstream', name);
    fs.mkdirSync(dir, { recursive: true });
    for (const file of ['package.json', 'package.nls.json']) {
        const input = path.join(source, file);
        if (fs.existsSync(input)) fs.copyFileSync(input, path.join(dir, file));
    }
    const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
    assert.equal(manifest.publisher, 'vscode');
    assert.equal(manifest.name, name);
    function compile(folder = '') {
        const base = path.join(source, 'src', folder);
        for (const entry of fs.readdirSync(base, { withFileTypes: true })) {
            const rel = path.join(folder, entry.name);
            if (entry.isDirectory() && !['test', 'tests'].includes(entry.name)) compile(rel);
            if (!entry.isFile() || !entry.name.endsWith('.ts') || entry.name.endsWith('.d.ts')) continue;
            const sourceText = fs.readFileSync(path.join(base, entry.name), 'utf8');
            const { outputText, diagnostics } = ts.transpileModule(sourceText, {
                fileName: entry.name,
                reportDiagnostics: true,
                compilerOptions: {
                    target: ts.ScriptTarget.ES2022,
                    module: ts.ModuleKind.CommonJS,
                    esModuleInterop: true,
                    useDefineForClassFields: false,
                    experimentalDecorators: true
                }
            });
            assert.deepEqual(
                diagnostics?.map(d => d.messageText),
                []
            );
            const file = path.join(dir, 'out', rel.slice(0, -3) + '.js');
            fs.mkdirSync(path.dirname(file), { recursive: true });
            fs.writeFileSync(file, outputText);
        }
    }
    compile();
    fixture.addPackage(dir, 'vscode.' + name);
    return dir;
}

module.exports = createFixture => {
    if (process.env.OXIDE_OSS_ESBUILD || process.env.OXIDE_WEBVIEW_ESBUILD)
        require('./extension-language-clients.cjs')(createFixture);
    if (process.env.OXIDE_WEBVIEW_PLAYWRIGHT && process.env.OXIDE_WEBVIEW_ESBUILD) {
        require('./extension-browser.cjs').pdf(createFixture, install, features);
        require('./extension-browser.cjs').markdown(createFixture, features);
    }
    test('upstream Git Base supplies comment and diff folds and exports a live extension API', async t => {
        const f = createFixture(t);
        install(f, 'git-base');
        f.extension(async (v, assert) => {
            const extension = v.extensions.getExtension('vscode.git-base');
            assert.equal(extension.isActive, true);
            assert.equal(typeof extension.exports.getAPI, 'function');
            const uri = v.window.activeTextEditor.document.uri;
            const folds = await v.commands.executeCommand('vscode.executeFoldingRangeProvider', uri);
            assert.deepEqual(
                folds.map(x => [x.start, x.end]),
                [
                    [1, 2],
                    [4, 6]
                ]
            );
            assert.equal(folds[0].kind, v.FoldingRangeKind.Comment);
            assert.ok((await v.commands.getCommands()).includes('git-base.api.getRemoteSources'));
        });
        f.start(
            { ...f.doc, language: 'git-commit', text: 'Title\n# Message\n# Body\n\ndiff --git a b\n-a\n+b' },
            features
        );
        await f.take('ready');
    });
    test('upstream Search Result registers real styled lines, directives, document links, symbols and navigation', async t => {
        const f = createFixture(t);
        install(f, 'search-result');
        const target = path.join(f.root, 'source.txt');
        fs.writeFileSync(target, 'value\nhere');
        f.extension(
            async (v, assert) => {
                const extension = v.extensions.getExtension('vscode.search-result');
                assert.equal(extension.isActive, true);
                const uri = v.window.activeTextEditor.document.uri;
                const links = await v.commands.executeCommand('vscode.executeLinkProvider', uri);
                assert.equal(links.length, 1);
                assert.equal(
                    links[0].target.fsPath,
                    v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, 'source.txt').fsPath
                );
                const symbols = await v.commands.executeCommand('vscode.executeDocumentSymbolProvider', uri);
                assert.equal(symbols[0].name, 'source.txt');
            },
            { activationEvents: ['onStartupFinished'] }
        );
        const text = '#\n# Query: here\n\nsource.txt:\n  1  value\n  2: here\n';
        f.start({ ...f.doc, language: 'search-result', text }, features);
        await f.take('ready');
        const bold = (await f.take('decorations', x => x.style.fontWeight === 'bold')).ranges;
        const dim = (await f.take('decorations', x => x.style.opacity === '0.7')).ranges;
        assert.ok(bold.some(r => text.slice(r.start, r.end) === '  2: '));
        assert.equal(bold.length + dim.length, 2);
        f.send({ op: 'complete', offset: 1 });
        const items = (await f.take('complete')).items;
        assert.ok(items.some(x => x.label === '# Flags:'));
        assert.ok(!items.some(x => x.label === '# Query:'));
        f.send({ op: 'definition', offset: text.lastIndexOf('here') + 1 });
        const destination = await f.take('definition');
        assert.equal(destination.target, target);
        assert.equal(destination.line, 1);
        assert.equal(destination.column, 1);
    });
    test('upstream References View contributes a live native activity, title commands and contextual actions', async t => {
        const f = createFixture(t);
        install(f, 'references-view');
        f.extension(async v => {
            v.languages.registerReferenceProvider('abc', {
                provideReferences(doc) {
                    return [
                        new v.Location(doc.uri, new v.Range(0, 2, 0, 5)),
                        new v.Location(doc.uri, new v.Range(1, 0, 1, 3))
                    ];
                }
            });
        });
        f.start({ ...f.doc, anchor: 3, head: 3 }, [...features, 'treeViews']);
        await f.take('ready');
        f.send({ op: 'command', id: 'references-view.findReferences' });
        const id = 'references-view.tree';
        const focus = await f.take('treeView', m => m.action === 'focus');
        assert.equal(focus.id, id);
        const catalog = await f.take(
            'treeView',
            m => m.action === 'catalog' && m.containers.some(c => c.id === 'references-view')
        );
        assert.equal(catalog.containers[0].icon.glyph, 'references');
        f.send({ op: 'treeControl', action: 'watch', ids: [id] });
        let data = await f.take('treeView', m => m.action === 'snapshot' && m.rows.length > 0);
        if (!data.rows.some(r => r.label.includes('two'))) {
            const file = data.rows.find(r => r.branch);
            assert.ok(file, data.rows.map(r => r.label).join(', '));
            f.send({ op: 'treeControl', action: 'expand', seq: data.seq, id, key: file.key, expanded: true });
            data = await f.take('treeView', m => m.action === 'snapshot' && m.rows.length > 1);
        }
        const item = data.rows.find(r => r.label.includes('two'));
        assert.ok(item);
        assert.ok(item.actions.some(a => a.inline));
        assert.ok(data.actions.some(a => a.title.includes('Refresh')));
        f.send({ op: 'treeControl', id, action: 'invoke', seq: data.seq, key: item.key });
        const selection = await f.take('select');
        assert.equal(selection.anchor, 7);
    });
    test('upstream References View loads on demand and displays real language locations through the tree adapter', async t => {
        const f = createFixture(t);
        install(f, 'references-view');
        f.extension(async (v, assert) => {
            assert.equal(v.extensions.getExtension('vscode.references-view').isActive, false);
            v.languages.registerReferenceProvider('abc', {
                provideReferences(doc) {
                    return [
                        new v.Location(doc.uri, new v.Range(0, 2, 0, 5)),
                        new v.Location(doc.uri, new v.Range(1, 0, 1, 3))
                    ];
                }
            });
        });
        f.start({ ...f.doc, anchor: 3, head: 3 }, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'references-view.findReferences' });
        const view = await f.take('prompt');
        assert.match(view.title, /References/);
        const index = view.items.findIndex(it => it.label.includes('two'));
        assert.notEqual(index, -1, JSON.stringify(view));
        f.reply(view, index);
        const sel = await f.take('select');
        assert.equal(sel.anchor, 7);
    });
    test(
        'upstream PHP extension supplies completions, hover and signature help without launching a PHP process',
        { skip: !process.env.OXIDE_LANGUAGECLIENT_NODE },
        async t => {
            const f = createFixture(t);
            const dir = install(f, 'php-language-features');
            const modules = path.join(dir, 'node_modules');
            fs.mkdirSync(modules);
            const library = path.dirname(process.env.OXIDE_LANGUAGECLIENT_NODE);
            for (const name of ['which', 'isexe'])
                fs.cpSync(path.join(library, name), path.join(modules, name), { recursive: true });
            // Validation is deliberately disabled in this isolated workspace.
            const settings = path.join(f.root, '.vscode');
            fs.mkdirSync(settings);
            fs.writeFileSync(
                path.join(settings, 'settings.json'),
                JSON.stringify({
                    'php.validate.enable': false,
                    'php.validate.executablePath': path.join(f.root, 'disabled-php')
                })
            );
            const text = '<?php\nstrlen("title");\nstrle';
            f.start({ ...f.doc, language: 'php', text }, [...features, 'signatureHelp']);
            await f.take('ready');
            f.send({ op: 'complete', offset: text.length });
            assert.ok((await f.take('complete')).items.some(c => c.label === 'strlen'));
            f.send({ op: 'hover', offset: text.indexOf('strlen') + 2 });
            assert.match((await f.take('hover')).text, /strlen/);
            f.send({ op: 'signature', offset: text.indexOf('(') + 1 });
            const signature = await f.take('signature');
            assert.match(signature.signatures[0].label, /strlen/);
            assert.ok(signature.signatures[0].parameters.length > 0);
        }
    );
    test(
        'upstream Extension Editing resolves package localization keys and diagnoses erroneous when clauses',
        { skip: !process.env.OXIDE_LANGUAGECLIENT_NODE },
        async t => {
            const f = createFixture(t);
            const dir = install(f, 'extension-editing');
            const library = path.dirname(process.env.OXIDE_LANGUAGECLIENT_NODE);
            const modules = path.join(dir, 'node_modules');
            fs.mkdirSync(modules);
            fs.cpSync(path.join(library, 'jsonc-parser'), path.join(modules, 'jsonc-parser'), { recursive: true });
            const manifest = {
                name: 'sample',
                publisher: 'fixture',
                version: '1.0.0',
                engines: { vscode: '^1.151.0' },
                displayName: '%my.title%',
                contributes: {
                    commands: [{ command: 'example', title: 'Demo', enablement: 'editorTextFocus && )' }]
                }
            };
            const text = JSON.stringify(manifest, null, 2);
            const file = path.join(f.root, 'package.json'),
                nls = path.join(f.root, 'package.nls.json');
            fs.writeFileSync(file, text);
            fs.writeFileSync(nls, JSON.stringify({ 'my.title': 'Hello' }, null, 2));
            f.start({ ...f.doc, path: file, language: 'json', text }, features);
            await f.take('ready');
            f.send({ op: 'definition', offset: text.indexOf('my.title') + 1 });
            const result = await f.take('definition');
            assert.equal(result.target, nls);
            const diagnostic = await f.take('diagnostics', r =>
                r.items.some(d => d.message.includes('when-clause'))
            );
            assert.ok(diagnostic.items.some(d => d.start === text.indexOf(')')));
        }
    );
    test(
        'upstream IPYNB serializer reads, edits and saves a two-cell notebook without starting a kernel',
        { skip: !process.env.OXIDE_LANGUAGECLIENT_NODE },
        async t => {
            const f = createFixture(t);
            const dir = install(f, 'ipynb');
            const library = path.dirname(process.env.OXIDE_LANGUAGECLIENT_NODE);
            const modules = path.join(dir, 'node_modules');
            fs.mkdirSync(modules);
            for (const name of ['detect-indent', '@enonic/fnv-plus'])
                fs.cpSync(path.join(library, name), path.join(modules, name), { recursive: true });
            const settings = path.join(f.root, '.vscode');
            fs.mkdirSync(settings);
            fs.writeFileSync(
                path.join(settings, 'settings.json'),
                JSON.stringify({ 'ipynb.experimental.serialization': false })
            );
            const file = path.join(f.root, 'sample.ipynb');
            const initial = {
                cells: [
                    { cell_type: 'markdown', metadata: {}, source: ['hello'] },
                    { cell_type: 'code', metadata: {}, execution_count: null, outputs: [], source: ['print(1)'] }
                ],
                metadata: { language_info: { name: 'python' } },
                nbformat: 4,
                nbformat_minor: 4
            };
            fs.writeFileSync(file, JSON.stringify(initial));
            f.extension(async (v, assert) => {
                const providers = await v.commands.executeCommand('vscode.resolveNotebookContentProviders');
                assert.equal(providers[0].viewType, 'jupyter-notebook');
                const uri = v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, 'sample.ipynb');
                const notebook = await v.workspace.openNotebookDocument(uri);
                assert.equal(notebook.cellCount, 2);
                assert.equal(notebook.cellAt(0).kind, v.NotebookCellKind.Markup);
                const code = notebook.cellAt(1).document;
                assert.equal(code.getText(), 'print(1)');
                const extension = v.extensions.getExtension('vscode.ipynb');
                assert.ok(extension.isActive);
                await extension.exports.setNotebookMetadata(uri, { checked: true });
                const edit = new v.WorkspaceEdit();
                edit.replace(code.uri, new v.Range(0, 6, 0, 7), '2');
                assert.equal(await v.workspace.applyEdit(edit), true);
                assert.equal(await notebook.save(), true);
                const view = await v.window.showNotebookDocument(notebook);
                assert.equal(v.window.activeNotebookEditor, view);
            });
            f.start(f.doc, features);
            await f.take('ready');
            const cells = await f.take('prompt');
            assert.equal(cells.items.length, 2);
            assert.ok(cells.items[1].label.includes('print(2)'));
            f.reply(cells, null);
            const saved = JSON.parse(fs.readFileSync(file, 'utf8'));
            assert.equal(saved.metadata.checked, true);
            assert.deepEqual(saved.cells[1].source, ['print(2)']);
        }
    );
    test('upstream PDF Preview custom editor creates its HTML and transfers document bytes to a synthetic client', async t => {
        const f = createFixture(t);
        install(f, 'pdf-preview');
        const file = path.join(f.root, 'mock.pdf'),
            data = '%PDF-1.6\n%%EOF\n';
        fs.writeFileSync(file, data);
        f.start({ ...f.doc, path: file, language: 'plaintext', text: data }, [...features, 'webviewPreview']);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.customEditor.vscode.pdfPreview' });
        const request = await f.take('preview');
        assert.equal(request.extension, 'vscode.pdf-preview');
        const client = require('./extension-webview.cjs').client(request);
        f.reply(request, true);
        const initial = await client.read();
        assert.ok(initial.scripts);
        const html = await (await client.get(initial.src)).text();
        assert.ok(html.includes('viewerContainer'));
        assert.equal((await client.send('message', { type: 'ready' })).status, 204);
        let load;
        for (let i = 0; i < 5 && !load; i++) {
            const event = await client.read();
            if (event.op === 'message' && event.value.type === 'load') load = event.value;
        }
        assert.equal(Buffer.from(load.data.__oxideUint8, 'base64').toString('utf8'), data);
        await client.close().catch(() => {});
    });
};
