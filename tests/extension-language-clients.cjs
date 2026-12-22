'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { test } = require('node:test');
// Execute the upstream desktop client and language server together. Only the
// temporary package receives an empty telemetry key, and the fixture reports
// any attempted Node network connection as a test failure.
const esbuild = require(path.resolve(process.env.OXIDE_OSS_ESBUILD || process.env.OXIDE_WEBVIEW_ESBUILD));
const features = [
    'tabs',
    'tabGroups',
    'document',
    'workspaceEdits',
    'editAck',
    'dialogs',
    'saveAs',
    'decorations',
    'clipboard',
    'output',
    'statusBar',
    'windowState',
    'colorTheme',
    'quickInput',
    'signatureHelp',
    'documentHighlights',
    'semanticTokens',
    'testing'
];
function entryPoint(src, name, main) {
    const file = path.join(src, main.replace('out/', 'src/') + '.ts');
    if (name !== 'typescript-language-features') return { entryPoints: [file] };
    // The pinned TS extension unconditionally initializes an online experiment
    // service when package metadata is available. In this disposable build
    // skip that block only. Keep the actual client, providers and tsserver.
    const original = fs.readFileSync(file, 'utf8');
    const lookup = 'const packageInfo = getPackageInfo(context);';
    assert.ok(original.includes(lookup), 'Recheck upstream experimentation initialization');
    const contents = original.replace(lookup, 'const packageInfo = undefined;');
    return { stdin: { contents, resolveDir: path.dirname(file), sourcefile: path.basename(file), loader: 'ts' } };
}
function bundle(f, name) {
    const src = path.join(process.env.OXIDE_OSS_SOURCE, 'extensions', name);
    const dir = path.join(f.root, 'upstream', name);
    fs.mkdirSync(dir, { recursive: true });
    const manifest = JSON.parse(fs.readFileSync(path.join(src, 'package.json'), 'utf8'));
    assert.equal(manifest.publisher, 'vscode');
    assert.equal(manifest.name, name);
    if (manifest.aiKey) manifest.aiKey = '';
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify(manifest));
    if (fs.existsSync(path.join(src, 'package.nls.json')))
        fs.copyFileSync(path.join(src, 'package.nls.json'), path.join(dir, 'package.nls.json'));
    const build = (main, client) =>
        esbuild.buildSync({
            ...entryPoint(src, name, main),
            outfile: path.join(dir, main + '.js'),
            bundle: true,
            mainFields: ['module', 'main'],
            external: client ? ['vscode'] : [],
            platform: 'node',
            target: 'node22',
            logLevel: 'silent',
            tsconfigRaw: { compilerOptions: { useDefineForClassFields: false, experimentalDecorators: true } }
        });
    build(manifest.main, true);
    if (manifest.main.includes('ClientMain'))
        build(manifest.main.replace('/client/', '/server/').replace('ClientMain', 'ServerMain'), false);
    if (name === 'typescript-language-features') {
        const ts = fs.realpathSync(path.join(src, '..', 'node_modules', 'typescript'));
        const destination = path.join(f.root, 'upstream', 'node_modules', 'typescript');
        fs.mkdirSync(destination, { recursive: true });
        fs.copyFileSync(path.join(ts, 'package.json'), path.join(destination, 'package.json'));
        fs.cpSync(path.join(ts, 'lib'), path.join(destination, 'lib'), { recursive: true, dereference: true });
        fs.mkdirSync(path.join(f.root, '.vscode'));
        fs.writeFileSync(
            path.join(f.root, '.vscode', 'settings.json'),
            JSON.stringify({
                'typescript.disableAutomaticTypeAcquisition': true,
                'js/ts.disableAutomaticTypeAcquisition': true,
                'typescript.tsserver.useSyntaxServer': 'never',
                'js/ts.tsserver.useSyntaxServer': 'never',
                'workbench.enableExperiments': false
            })
        );
        fs.writeFileSync(
            path.join(f.root, 'tsconfig.json'),
            JSON.stringify({
                compilerOptions: { strict: true, types: [], noEmit: true },
                typeAcquisition: { enable: false },
                files: ['example.ts']
            })
        );
    }
    f.addPackage(dir, 'vscode.' + name);
}
function start(createFixture, t, name, language, text, basename = 'example.' + language) {
    const f = createFixture(t, false, { offline: true });
    bundle(f, name);
    const doc = {
        ...f.doc,
        path: path.join(f.root, basename),
        language,
        text,
        head: text.length,
        anchor: text.length
    };
    fs.mkdirSync(path.dirname(doc.path), { recursive: true });
    fs.writeFileSync(doc.path, text);
    f.start(doc, features);
    return { f, doc };
}
module.exports = createFixture => {
    test('upstream TypeScript Language Features starts tsserver and provides completions, hover, highlights, tokens and overloads', async t => {
        const text = 'const value = { name: "oxide", count: 1 };\nvalue.na';
        const { f, doc } = start(
            createFixture,
            t,
            'typescript-language-features',
            'typescript',
            text,
            'example.ts'
        );
        await f.take('ready');
        await f.take('refreshSemanticTokens');
        f.send({ op: 'complete', offset: text.length });
        assert.ok((await f.take('complete')).items.some(c => c.label === 'name'));
        const offset = text.indexOf('value') + 2;
        f.send({ op: 'hover', offset, ticket: 11 });
        const hover = await f.take('hover');
        assert.equal(hover.ticket, 11);
        assert.match(hover.text, /value/);
        f.send({ op: 'documentHighlights', offset, ticket: 12 });
        const spans = await f.take('documentHighlights');
        assert.equal(spans.handled, true);
        assert.equal(spans.items.length, 2);
        f.send({ op: 'semanticTokens', ticket: 13 });
        const tokens = await f.take('semanticTokens');
        assert.ok(tokens.handled && tokens.data.length > 0);
        const changed = 'function add(a: number, b:number) { return a+b; }\nadd(1, ';
        f.send({
            op: 'sync',
            document: { ...doc, version: 4, text: changed, head: changed.length, anchor: changed.length }
        });
        f.send({ op: 'signature', offset: changed.length, ticket: 14 });
        const signature = await f.take('signature');
        assert.equal(signature.activeParameter, 1);
        assert.match(signature.signatures[0].label, /add/);
    });
    test('upstream CSS Language Features provides completions, hover and document highlights', async t => {
        const text = 'a{display:block;color:#ff0000;posit}';
        const { f } = start(createFixture, t, 'css-language-features', 'css', text);
        await f.take('ready');
        f.send({ op: 'complete', offset: text.indexOf('posit') + 5 });
        const suggestions = await f.take('complete');
        assert.ok(suggestions.items.some(c => c.label === 'position'));
        f.send({ op: 'hover', offset: text.indexOf('display') + 2 });
        const hover = await f.take('hover');
        assert.match(hover.text, /display/i);
        f.send({ op: 'documentHighlights', offset: 1, ticket: 10 });
        const spans = await f.take('documentHighlights');
        assert.equal(spans.handled, true);
        assert.equal(spans.ticket, 10);
        assert.ok(spans.items.length > 0, JSON.stringify(spans));
    });
    test('upstream HTML Language Features provides tag completion and hover', async t => {
        const text = '<div><butt</div>';
        const { f } = start(createFixture, t, 'html-language-features', 'html', text);
        await f.take('ready');
        f.send({ op: 'complete', offset: text.indexOf('butt') + 4 });
        const suggestions = await f.take('complete');
        assert.ok(suggestions.items.some(c => c.label === 'button'));
        f.send({ op: 'hover', offset: 2 });
        const hover = await f.take('hover');
        assert.match(hover.text, /div/i);
    });
    test('upstream JSON Language Features formats the editor document', async t => {
        const text = '{"ok":1,"key":[1,2]}';
        const { f } = start(createFixture, t, 'json-language-features', 'json', text);
        await f.take('ready');
        f.send({ op: 'format', tabSize: 2, insertSpaces: true });
        const format = await f.take('edit');
        assert.ok(format.edits.some(edit => edit.text.includes('\n')));
        f.reply(format, true);
    });
    test('upstream JSON Language Features completes contributed settings through the native schema registry', async t => {
        const text = '{"json.form":true}';
        const { f } = start(createFixture, t, 'json-language-features', 'jsonc', text, '.vscode/settings.json');
        await f.take('ready');
        f.send({ op: 'complete', offset: text.indexOf('form') + 4 });
        const suggestions = await f.take('complete');
        assert.ok(
            suggestions.items.some(c => c.label === 'json.format.enable'),
            JSON.stringify(suggestions.items.map(i => i.label))
        );
    });
    test('upstream Emmet expands a repeated HTML abbreviation with the correct replacement range', async t => {
        const text = 'ul>li*3';
        const { f } = start(createFixture, t, 'emmet', 'html', text);
        await f.take('ready');
        f.send({ op: 'command', id: 'emmet.expandAbbreviation' });
        const snippet = await f.take('snippet');
        assert.match(snippet.text, /<ul>/);
        assert.equal(snippet.text.match(/<li>/g)?.length, 3);
        assert.equal(snippet.start, 0);
        assert.equal(snippet.end, text.length);
        f.reply(snippet, true);
    });
};
