'use strict';
// A synthetic client speaks only to the fixture's loopback listener. No
// system browser is opened and no extension HTML is executed in these tests.
const assert = require('node:assert/strict');
const { test } = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const features = ['tabs', 'document', 'workspaceEdits', 'editAck', 'webviewPreview'];
function client(request) {
    const url = new URL(request.url);
    assert.equal(url.protocol, 'http:');
    assert.equal(url.hostname, '127.0.0.1');
    assert.ok(url.port && /^#[a-f0-9]{64}$/.test(url.hash));
    const { origin } = url;
    const headers = { authorization: 'Bearer ' + url.hash.slice(1), origin };
    const get = (route, opts = {}) => fetch(origin + route, { signal: AbortSignal.timeout(4000), ...opts });
    const post = (route, body) => get(route, { headers, method: 'POST', body: JSON.stringify(body) });
    const send = (kind, value) => post('/message', { kind, value });
    let reader,
        buffer = '';
    async function read() {
        if (!reader) {
            const response = await get('/events', { headers });
            assert.equal(response.status, 200);
            reader = response.body.getReader();
        }
        while (!buffer.includes('\n')) {
            const { value, done } = await reader.read();
            assert.ok(!done, 'Unexpected end of fixture preview');
            buffer += Buffer.from(value).toString('utf8');
        }
        const idx = buffer.indexOf('\n');
        const result = JSON.parse(buffer.slice(0, idx));
        buffer = buffer.slice(idx + 1);
        return result;
    }
    const close = () => post('/close');
    return { get, post, send, read, close, headers, origin };
}
module.exports = createFixture => {
    test('link presentations follow manifest enablement, activate providers lazily and dispose subscriptions', async t => {
        const f = createFixture(t);
        f.fixture(
            'links',
            {
                contributes: {
                    linkPresentationProviders: [
                        {
                            id: 'sample.file',
                            kind: 'file',
                            uriPattern: '^file:.*[.]abc$',
                            enablement: 'sample.links'
                        },
                        { id: 'sample.invalid', kind: 'file', uriPattern: '^file:[$' }
                    ]
                }
            },
            [
                "const v=require('vscode');",
                'exports.activate=ctx=>{',
                " const emitter=new v.EventEmitter();let title='First',disposed=false;",
                " ctx.subscriptions.push(v.window.registerLinkPresentationProvider('sample.file',{",
                '    provideLinkPresentationWatcher(uri,token){',
                "      return {get presentation(){return {kind:'file',title};},onDidChangePresentation:emitter.event,dispose(){disposed=token.isCancellationRequested;emitter.dispose();}};",
                '    }',
                ' }));',
                " return {rename(){title='Changed';emitter.fire();},disposed:()=>disposed};",
                '};'
            ].join('\n')
        );
        f.extension(async (v, assert) => {
            const extension = v.extensions.getExtension('fixture.links');
            assert.equal(extension.isActive, false);
            let changes = 0;
            const sub = v.window.onDidChangeLinkPresentationRules(() => changes++);
            assert.equal(v.window.linkPresentationRules.length, 0);
            await v.commands.executeCommand('setContext', 'sample.links', true);
            assert.equal(changes, 1);
            const [rule] = v.window.linkPresentationRules;
            assert.equal(rule?.kind, 'file');
            const uri = v.window.activeTextEditor.document.uri;
            assert.ok(rule.uriPattern.test(uri.toString(true)));
            assert.throws(
                () => v.window.createLinkPresentationWatcher(rule.id, uri.with({ path: '/wrong.txt' })),
                /does not match/
            );
            const watcher = v.window.createLinkPresentationWatcher(rule.id, uri);
            assert.equal(watcher.presentation.isLoading, true);
            await new Promise(resolve => watcher.onDidChangePresentation(resolve));
            assert.equal(watcher.presentation.title, 'First');
            assert.equal(extension.isActive, true);
            extension.exports.rename();
            assert.equal(watcher.presentation.title, 'Changed');
            watcher.dispose();
            assert.equal(extension.exports.disposed(), true);
            await v.commands.executeCommand('setContext', 'sample.links', false);
            assert.equal(v.window.linkPresentationRules.length, 0);
            sub.dispose();
        });
        f.start(f.doc, features);
        await f.take('ready');
    });

    test('webview asset identities are stable when roots change and revoked roots stop serving files', async t => {
        const f = createFixture(t);
        for (const leaf of ['first', 'second']) {
            fs.mkdirSync(path.join(f.root, leaf));
            fs.writeFileSync(path.join(f.root, leaf, 'file.txt'), leaf);
        }
        f.extension(async v => {
            const [first, second] = ['first', 'second'].map(name =>
                v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, name)
            );
            const panel = v.window.createWebviewPanel('local', 'Assets', 1, {
                enableScripts: true,
                localResourceRoots: [first, second]
            });
            const w = panel.webview;
            const urls = [first, second].map(root => w.asWebviewUri(v.Uri.joinPath(root, 'file.txt')).toString());
            w.options = { enableScripts: true, localResourceRoots: [second, first] };
            w.html = '<html><body></body></html>';
            w.onDidReceiveMessage(() => {
                w.options = { enableScripts: true, localResourceRoots: [second] };
            });
            await w.postMessage({ urls });
        });
        f.start(f.doc, features);
        await f.take('ready');
        const req = await f.take('preview');
        f.reply(req, true);
        const c = client(req);
        assert.equal((await c.read()).op, 'load');
        const { urls } = (await c.read()).value;
        const paths = urls.map(value => {
            const url = new URL(value);
            assert.equal(url.origin, c.origin);
            return url.pathname;
        });
        assert.equal(await (await c.get(paths[0])).text(), 'first');
        assert.equal(await (await c.get(paths[1])).text(), 'second');
        await c.send('message', 'revoke');
        assert.equal((await c.read()).op, 'load');
        assert.equal((await c.get(paths[0])).status, 404);
        assert.equal(await (await c.get(paths[1])).text(), 'second');
        await c.close().catch(() => {});
    });
    test('webview feature negotiation, explicit denial and no pre-approval HTML or script access', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const panel = v.window.createWebviewPanel('sample', 'Deny', v.ViewColumn.One, { enableScripts: true });
            panel.onDidDispose(() => v.window.showInformationMessage('disposed'));
            panel.webview.html = '<body>private preview</body>';
            assert.equal(panel.visible, false);
        });
        f.start(f.doc, features);
        await f.take('ready');
        const req = await f.take('preview');
        assert.equal(req.extension, 'fixture.check');
        const browser = client(req);
        const shell = await browser.get('/');
        assert.ok(!(await shell.text()).includes('private preview'));
        assert.equal((await browser.get('/events', { headers: browser.headers })).status, 425);
        assert.equal((await browser.get('/events')).status, 403);
        f.reply(req, false);
        await f.take('message', x => x.text === 'disposed');
        await assert.rejects(browser.get('/'));
    });
    test('webview loopback origin restrictions, isolated resources, bidirectional messages, dynamic HTML and session restore', async t => {
        const f = createFixture(t);
        const assets = path.join(f.root, 'view-assets');
        fs.mkdirSync(assets);
        fs.writeFileSync(path.join(assets, 'local.txt'), 'asset');
        f.extension(async (v, assert) => {
            const folder = v.workspace.workspaceFolders[0].uri;
            const assets = v.Uri.joinPath(folder, 'view-assets');
            v.window.registerWebviewPanelSerializer('sample', {
                async deserializeWebviewPanel(panel, state) {
                    assert.deepEqual(state, { count: 3 });
                    panel.webview.html = '<h1>Restored</h1>';
                }
            });
            const panel = v.window.createWebviewPanel('sample', 'Local', 1, {
                enableScripts: true,
                localResourceRoots: [assets]
            });
            const w = panel.webview;
            assert.throws(() => w.asWebviewUri(v.Uri.joinPath(folder, 'outside')), /localResourceRoots/);
            const file = w.asWebviewUri(v.Uri.joinPath(assets, 'local.txt'));
            w.html = '<html><head><title>Test</title></head><body><a href="' + file + '">Asset</a></body></html>';
            panel.onDidDispose(() => v.window.showInformationMessage('disposed'));
            w.onDidReceiveMessage(async value => {
                if (value.action === 'reload') {
                    panel.title = 'Updated';
                    w.html = '<h1>Updated</h1>';
                    return;
                }
                assert.equal(value.index, 42);
                assert.equal(panel.visible, true);
                assert.equal(await w.postMessage({ reply: 'ok', data: Uint8Array.of(1, 2, 3) }), true);
            });
        });
        f.start(f.doc, features);
        await f.take('ready');
        const req = await f.take('preview');
        const b = client(req);
        f.reply(req);
        const shell = await b.get('/');
        assert.equal(shell.headers.get('referrer-policy'), 'no-referrer');
        assert.ok(!(await shell.text()).includes(new URL(req.url).hash.slice(1)));
        const wrongOrigin = await b.get('/events', {
            headers: { ...b.headers, origin: 'https://example.invalid' }
        });
        assert.equal(wrongOrigin.status, 403);
        const event = await b.read();
        assert.equal(event.op, 'load');
        assert.ok(event.scripts);
        const frame = await b.get(event.src);
        assert.equal(frame.status, 200);
        const csp = frame.headers.get('content-security-policy');
        assert.match(csp, /default-src 'none'/);
        assert.match(csp, /sandbox allow-scripts/);
        assert.ok(!csp.includes('allow-same-origin'));
        const html = await frame.text();
        assert.ok(!html.includes(new URL(req.url).hash.slice(1)));
        assert.ok(!html.includes('oxide-webview://'));
        const asset = new URL(html.match(/<a href="([^"]+)"/)[1]);
        assert.equal(asset.origin, b.origin);
        assert.equal(await (await b.get(asset.pathname, { headers: { origin: 'null' } })).text(), 'asset');
        assert.equal(
            (await b.get(asset.pathname, { headers: { origin: 'https://example.invalid' } })).status,
            403
        );
        assert.equal((await b.get(asset.pathname.replace(/local\.txt$/, '..%2fother.txt'))).status, 404);
        // Evaluate the bridge's own shim, never the extension's script.
        const shim = html.match(/<script>([\s\S]*?)<\/script>/)[1];
        const sent = [];
        const context = {
            addEventListener() {},
            document: { addEventListener() {} },
            parent: { postMessage: v => sent.push(v) }
        };
        vm.runInNewContext(shim, context, { timeout: 100 });
        const api = context.acquireVsCodeApi();
        assert.throws(() => context.acquireVsCodeApi(), /already/);
        api.setState({ count: 3 });
        api.postMessage({ index: 42 });
        assert.equal(api.getState().count, 3);
        for (const packet of sent) assert.equal((await b.post('/message', packet)).status, 204);
        const response = await b.read();
        assert.equal(response.value.reply, 'ok');
        assert.equal(response.value.data.__oxideUint8, 'AQID');
        await b.send('message', { action: 'reload' });
        assert.equal((await b.read()).title, 'Updated');
        const updated = await b.read();
        assert.ok((await (await b.get(updated.src)).text()).includes('<h1>Updated</h1>'));
        assert.equal((await b.get(event.src)).status, 403);
        await b.close().catch(() => {});
        await f.take('message', x => x.text === 'disposed');
        await f.take('commands', x => x.commands.some(c => c.id === 'oxide.restoreWebview.sample'));
        f.send({ op: 'command', id: 'oxide.restoreWebview.sample' });
        const restored = await f.take('preview');
        assert.equal(restored.title, 'Updated');
        f.reply(restored, false);
        await assert.rejects(b.get('/'));
    });
    test('custom text editor and contributed webview view activate lazily and disable scripts by default', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                v.window.registerCustomEditorProvider('sample.text', {
                    resolveCustomTextEditor(doc, panel) {
                        assert.equal(doc, v.window.activeTextEditor.document);
                        panel.webview.html = '<p>' + doc.getText() + '</p><script>window.x=true</script>';
                    }
                });
                v.window.registerWebviewViewProvider('sample.view', {
                    resolveWebviewView(view) {
                        view.webview.html = '<p>Sidebar</p>';
                    }
                });
            },
            {
                activationEvents: [],
                contributes: {
                    customEditors: [
                        {
                            viewType: 'sample.text',
                            displayName: 'Text fixture',
                            selector: [{ filenamePattern: '*.abc' }]
                        }
                    ],
                    views: { explorer: [{ type: 'webview', id: 'sample.view', name: 'Sidebar' }] }
                }
            }
        );
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.customEditor.sample.text' });
        const req = await f.take('preview'),
            b = client(req);
        f.reply(req, true);
        const event = await b.read();
        assert.ok(!event.scripts);
        const frame = await b.get(event.src);
        assert.match(frame.headers.get('content-security-policy'), /script-src 'none'/);
        assert.match(await frame.text(), /😀one/);
        assert.equal((await b.send('message', { action: 'noop' })).status, 400);
        await b.close().catch(() => {});
        f.send({ op: 'command', id: 'sample.view.focus' });
        const view = await f.take('preview');
        assert.equal(view.title, 'Sidebar');
        f.reply(view, false);
    });
    test('notebook renderer preview only receives one selected output and routes messages to its notebook editor', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const channel = v.notebooks.createRendererMessaging('fixture.renderer');
                const cell = new v.NotebookCellData(2, 'private notebook cell', 'abc');
                cell.outputs = [
                    new v.NotebookCellOutput([v.NotebookCellOutputItem.text('only this data', 'text/sample')])
                ];
                const notebook = await v.workspace.openNotebookDocument('unit', new v.NotebookData([cell]));
                const editor = await v.window.showNotebookDocument(notebook);
                channel.onDidReceiveMessage(async event => {
                    assert.equal(event.editor, editor);
                    await channel.postMessage('received ' + event.message, editor);
                });
            },
            {
                contributes: {
                    notebookRenderer: [
                        {
                            id: 'fixture.renderer',
                            displayName: 'Fixture Renderer',
                            mimeTypes: ['text/sample'],
                            entrypoint: './renderer.js'
                        }
                    ]
                }
            }
        );
        fs.writeFileSync(path.join(f.root, 'check', 'renderer.js'), 'export function activate(){}');
        f.start(f.doc, features);
        await f.take('ready');
        f.reply(await f.take('prompt'), 0);
        const actions = await f.take('prompt');
        f.reply(
            actions,
            actions.items.findIndex(r => r.label.includes('Fixture Renderer'))
        );
        const pane = await f.take('preview');
        f.reply(pane, true);
        const browser = client(pane);
        const event = await browser.read();
        const page = await (await browser.get(event.src)).text();
        assert.ok(page.includes(Buffer.from('only this data').toString('base64')));
        assert.ok(!page.includes('private notebook cell'));
        await browser.send('message', 'ready');
        assert.equal((await browser.read()).value, 'received ready');
        await browser.close().catch(() => {});
        f.reply(await f.take('prompt'), null);
    });
};
module.exports.client = client;
