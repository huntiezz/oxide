'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { test } = require('node:test');
const features = ['tabs', 'document', 'workspaceEdits', 'editAck', 'dialogs'];
module.exports = createFixture => {
    test('trusted folder locations and canonical URIs stay scoped through identity-provider changes', async t => {
        const f = createFixture(t);
        const project = path.join(f.root, 'repo'),
            outside = path.join(f.root, 'outside');
        fs.mkdirSync(project);
        fs.mkdirSync(outside);
        fs.symlinkSync(outside, path.join(project, 'linked'), process.platform === 'win32' ? 'junction' : 'dir');
        f.extension(async (v, assert) => {
            const w = v.workspace,
                folder = w.workspaceFolders[0],
                local = folder.uri,
                inside = v.Uri.joinPath(local, 'dir', 'new.txt');
            assert.equal(folder.locations, undefined);
            const event = await new Promise(r => w.onDidChangeWorkspaceFolderLocations(r));
            assert.equal(event.workspaceFolders[0], folder);
            assert.deepEqual(folder.locations, [{ name: folder.name, uri: folder.uri }]);
            assert.equal(await w.isResourceTrusted(local), true);
            assert.equal(await w.requestResourceTrust({ uri: inside }), true);
            assert.equal(await w.isResourceTrusted(v.Uri.joinPath(local, 'linked', 'new.txt')), false);
            assert.equal(await w.requestResourceTrust({ uri: v.Uri.joinPath(local, '..', 'outside') }), false);
            assert.equal(await w.isResourceTrusted(v.Uri.parse('https://example.invalid')), false);
            assert.equal(v.env.isMeteredConnection, true);
            const changed = new Promise(r => v.env.onDidChangeMeteredConnection(r));
            await w
                .getConfiguration('network')
                .update('meteredConnection', 'off', v.ConfigurationTarget.Workspace);
            assert.equal(await changed, false);
            const token = new v.CancellationTokenSource();
            const canonical = w.registerCanonicalUriProvider('local', {
                provideCanonicalUri(uri, options, t) {
                    assert.equal(t, token.token);
                    return uri.with({ scheme: options.targetScheme });
                }
            });
            const options = { targetScheme: 'canonical' },
                alias = v.Uri.parse('local:/src');
            assert.equal((await w.getCanonicalUri(alias, options, token.token)).scheme, options.targetScheme);
            token.cancel();
            assert.equal(await w.getCanonicalUri(alias, options, token.token), undefined);
            canonical.dispose();
            assert.equal(await w.getCanonicalUri(alias, options), undefined);
            let created = false;
            const listener = w.onWillCreateEditSessionIdentity(e => {
                assert.equal(e.workspaceFolder, folder);
                e.waitUntil(
                    new Promise(r =>
                        setImmediate(() => {
                            created = true;
                            r();
                        })
                    )
                );
            });
            const provider = w.registerEditSessionIdentityProvider('file', {
                provideEditSessionIdentity(workspaceFolder, t) {
                    assert.equal(t.isCancellationRequested, false);
                    assert.equal(created, true);
                    assert.equal(workspaceFolder, folder);
                    return 'private sample id';
                },
                provideEditSessionIdentityMatch(a, b) {
                    return a === b ? v.EditSessionIdentityMatch.Complete : v.EditSessionIdentityMatch.Partial;
                }
            });
            const run = v.commands.executeCommand;
            assert.equal(await run('oxide.executeEditSessionIdentityProvider', inside), undefined);
            assert.equal(created, false);
            assert.equal(await run('oxide.executeEditSessionIdentityProvider', inside), 'private sample id');
            assert.equal(await run('oxide.executeEditSessionIdentityMatchProvider', 'file', 'a', 'b'), 50);
            provider.dispose();
            listener.dispose();
            assert.equal(await run('oxide.executeEditSessionIdentityProvider', inside), undefined);
        });
        const file = path.join(project, 'example.txt');
        fs.writeFileSync(file, 'example');
        f.start({ ...f.doc, path: file, text: 'example' }, [...features, 'workspaceFolders'], {
            root: project,
            folders: [{ path: project }],
            metered: true
        });
        f.reply(await f.take('prompt'), 1);
        f.reply(await f.take('prompt'), 0);
        await f.take('ready');
        assert.ok(!JSON.stringify(f.output).includes('private sample id'));
    });
    test('native file watches share a trusted root and include missing RelativePattern leaves', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert, ctx, path) => {
            const fs = require('node:fs');
            const root = v.workspace.workspaceFolders[0].uri.fsPath;
            const original = fs.watch;
            const listeners = [],
                events = [];
            let closed = 0;
            fs.watch = (folder, opts, notify) => {
                assert.equal(folder, root);
                assert.equal(opts.recursive, true);
                listeners.push(notify);
                return {
                    on() {},
                    close() {
                        closed++;
                    }
                };
            };
            const subscribe = (base, glob) => {
                const watcher = v.workspace.createFileSystemWatcher(new v.RelativePattern(v.Uri.file(base), glob));
                watcher.onDidCreate(uri => events.push('add ' + path.basename(uri.fsPath)));
                watcher.onDidChange(uri => events.push('change ' + path.basename(uri.fsPath)));
                watcher.onDidDelete(uri => events.push('remove ' + path.basename(uri.fsPath)));
                return watcher;
            };
            try {
                const testFile = path.join(root, 'new.abc');
                const leaf = subscribe(testFile, '*');
                const pattern = subscribe(root, '*.abc');
                const outside = subscribe(path.dirname(root), '*');
                assert.equal(listeners.length, 1);
                fs.writeFileSync(testFile, 'ok');
                listeners[0]('rename', 'new.abc');
                listeners[0]('change', 'new.abc');
                listeners[0]('change', '../outside');
                assert.deepEqual(events, ['add new.abc', 'add new.abc', 'change new.abc', 'change new.abc']);
                leaf.dispose();
                outside.dispose();
                assert.equal(closed, 0);
                fs.unlinkSync(testFile);
                listeners[0]('rename', 'new.abc');
                assert.equal(events.at(-1), 'remove new.abc');
                pattern.dispose();
                assert.equal(closed, 1);
            } finally {
                fs.watch = original;
            }
        });
        f.start(f.doc, features);
        await f.take('ready');
    });
    test('read-only workbench schema resources resolve enabled manifests without disclosing user values', async t => {
        const f = createFixture(t);
        fs.mkdirSync(path.join(f.root, '.vscode'));
        fs.writeFileSync(
            path.join(f.root, '.vscode', 'settings.json'),
            JSON.stringify({
                'sample.mode': 'local-user-setting',
                'telemetry.telemetryLevel': 'all'
            })
        );
        f.extension(
            async (v, assert) => {
                const api = v.workspace.fs;
                const uri = path => v.Uri.parse('vscode://' + path);
                const read = async path => JSON.parse(new TextDecoder().decode(await api.readFile(uri(path))));
                assert.equal(api.isWritableFileSystem('vscode'), false);
                const settings = uri('schemas/settings/folder');
                const stat = await api.stat(settings);
                assert.equal(stat.type, v.FileType.File);
                assert.equal(stat.permissions, v.FilePermission.Readonly);
                await assert.rejects(api.writeFile(settings, new Uint8Array()), e => e.code === 'NoPermissions');
                const registry = await read('schemas-associations/schemas-associations.json');
                assert.ok(registry.schemas.some(row => row.url === settings.toString()));
                const schema = await read('schemas/settings/folder');
                assert.equal(schema.properties['sample.mode'].default, 'enabled');
                const defaults = await read('defaultsettings/settings.json');
                assert.equal(defaults['sample.mode'], 'enabled');
                assert.equal(defaults['telemetry.telemetryLevel'], 'off');
                assert.equal(v.workspace.getConfiguration('sample').get('mode'), 'local-user-setting');
                assert.equal(
                    v.workspace.getConfiguration('telemetry').inspect('telemetryLevel').workspaceValue,
                    undefined
                );
                assert.deepEqual(await read('schemas/not-yet-registered'), {});
                assert.equal((await read('defaultsettings/keybindings.json'))[0].command, 'sample.run');
                assert.deepEqual(v.extensions.allAcrossExtensionHosts, v.extensions.all);
                assert.equal(v.extensions.getExtension('fixture.check', true).isFromDifferentExtensionHost, false);
            },
            {
                enabledApiProposals: ['extensionsAny'],
                contributes: {
                    configuration: { properties: { 'sample.mode': { type: 'string', default: 'enabled' } } },
                    configurationDefaults: { 'telemetry.telemetryLevel': 'all' },
                    keybindings: [{ command: 'sample.run', key: 'ctrl+f8' }]
                }
            }
        );
        f.start(f.doc, features);
        await f.take('ready');
    });
    test('filesystem: create, copy, rename, delete, provider errors, and managed-buffer protection', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const { fs, workspaceFolders } = v.workspace;
            const root = workspaceFolders[0].uri;
            const file = name => v.Uri.joinPath(root, 'generated', name);
            const source = file('α.txt'),
                target = file('copy.txt'),
                renamed = file('moved.txt');
            await fs.createDirectory(file('.'));
            await fs.writeFile(source, await v.workspace.encode('héllo 😀'));
            assert.equal(await v.workspace.decode(await fs.readFile(source)), 'héllo 😀');
            await fs.copy(source, target);
            assert.equal((await fs.stat(target)).type, v.FileType.File);
            await assert.rejects(fs.copy(source, target), { code: 'FileExists' });
            await fs.rename(target, renamed);
            await assert.rejects(fs.readFile(target), { code: 'FileNotFound' });
            assert.deepEqual((await fs.readDirectory(file('.'))).map(([name]) => name).sort(), [
                'moved.txt',
                'α.txt'
            ]);
            const active = v.window.activeTextEditor.document.uri;
            await assert.rejects(fs.writeFile(active, Buffer.from('bad')), { code: 'NoPermissions' });
            await assert.rejects(fs.rename(source, active), { code: 'NoPermissions' });
            await assert.rejects(fs.delete(root, { recursive: true }), { code: 'NoPermissions' });
            await fs.delete(renamed);
            await fs.delete(source);
            await fs.delete(file('.'));
            assert.equal(fs.isWritableFileSystem('file'), true);
            assert.equal(fs.isWritableFileSystem('unknown'), undefined);
        });
        start();
        await take('ready');
    });
    test('workspace resource edits fire ordered events, respect waitUntil, and stop on failure', async t => {
        const { root, extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const w = v.workspace,
                dir = w.workspaceFolders[0].uri;
            const a = v.Uri.joinPath(dir, 'a.tmp'),
                b = v.Uri.joinPath(dir, 'b.tmp');
            const events = [];
            w.onWillCreateFiles(e => {
                events.push('creating:' + e.files.length);
                e.waitUntil(
                    Promise.resolve().then(() => {
                        events.push('prepared');
                    })
                );
            });
            w.onDidCreateFiles(() => events.push('created'));
            w.onWillRenameFiles(e => events.push('renaming:' + e.files[0].newUri.path.split('/').pop()));
            w.onDidRenameFiles(() => events.push('renamed'));
            w.onWillDeleteFiles(() => events.push('deleting'));
            w.onDidDeleteFiles(() => events.push('deleted'));
            const steps = new v.WorkspaceEdit();
            steps.createFile(a, { contents: Buffer.from('abc') });
            steps.renameFile(a, b);
            assert.equal(await w.applyEdit(steps), true);
            assert.equal(Buffer.from(await w.fs.readFile(b)).toString(), 'abc');
            const remove = new v.WorkspaceEdit();
            remove.deleteFile(b);
            assert.equal(await w.applyEdit(remove), true);
            assert.deepEqual(events, [
                'creating:1',
                'prepared',
                'created',
                'renaming:b.tmp',
                'renamed',
                'deleting',
                'deleted'
            ]);
            const fail = new v.WorkspaceEdit();
            fail.deleteFile(b);
            fail.createFile(a);
            assert.equal(await w.applyEdit(fail), false);
        });
        start();
        await take('ready');
        assert.equal(fs.existsSync(path.join(root, 'a.tmp')), false);
        assert.equal(fs.existsSync(path.join(root, 'b.tmp')), false);
    });
    test('versioned edits acknowledge before save participants and preserve emoji positions', async t => {
        const { doc, extension, start, take, send, reply } = createFixture(t);
        extension(async (v, assert) => {
            const ed = v.window.activeTextEditor,
                d = ed.document,
                events = [];
            v.workspace.onDidChangeTextDocument(e => {
                for (const change of e.contentChanges)
                    events.push([change.rangeOffset, change.rangeLength, change.text]);
            });
            assert.ok(await ed.edit(b => b.replace(ed.selection, 'ONE')));
            assert.equal(d.getText(), '😀ONE\r\ntwo');
            assert.equal(d.version, 4);
            v.workspace.onWillSaveTextDocument(e => {
                events.push('saving');
                e.waitUntil(Promise.resolve([v.TextEdit.insert(new v.Position(1, 3), '!')]));
            });
            v.workspace.onDidSaveTextDocument(e => events.push('saved:' + e.version));
            assert.ok(await d.save());
            assert.equal(d.isDirty, false);
            assert.deepEqual(events, [[2, 3, 'ONE'], 'saving', [10, 0, '!'], 'saved:5']);
            assert.equal(await ed.edit(b => b.insert(new v.Position(0, 0), 'stale')), false);
            assert.equal(d.getText(), '😀ONE\r\ntwo!');
        });
        start(doc, features);
        const first = await take('edit');
        assert.deepEqual(first.edits, [{ start: 2, end: 5, text: 'ONE' }]);
        const v4 = { ...doc, version: 4, text: '😀ONE\r\ntwo' };
        send({ op: 'sync', document: v4 });
        reply(first);
        const second = await take('edit');
        assert.equal(second.version, 4);
        assert.deepEqual(second.edits, [{ start: 10, end: 10, text: '!' }]);
        const v5 = { ...v4, version: 5, text: '😀ONE\r\ntwo!' };
        send({ op: 'sync', document: v5 });
        reply(second);
        const save = await take('document', m => m.action === 'save');
        assert.equal(save.version, 5);
        send({ op: 'sync', document: { ...v5, text: undefined, dirty: false } });
        send({ op: 'save', path: doc.path });
        reply(save);
        reply(await take('edit'), false);
        await take('ready');
    });
    test('tab identity, inactive snapshots, multi-file edit preconditions and close lifecycle', async t => {
        const { root, doc, extension, start, take, send, reply } = createFixture(t);
        const other = { ...doc, path: path.join(root, 'b.abc'), version: 11, text: 'second', head: 1, anchor: 1 };
        const disk = path.join(root, 'c.abc');
        fs.writeFileSync(disk, 'original');
        extension(async (v, assert, ctx, path) => {
            const w = v.workspace,
                tabs = v.window.tabGroups,
                group = tabs.activeTabGroup;
            const transitions = [];
            tabs.onDidChangeTabs(e => transitions.push([e.opened.length, e.closed.length]));
            const previous = v.window.activeTextEditor.document;
            w.onDidCloseTextDocument(doc => transitions.push('closed ' + path.basename(doc.fileName)));
            v.commands.registerCommand('check', async () => {
                assert.equal(group.tabs.length, 2);
                const first = group.activeTab;
                assert.equal(first.input.uri.toString(), previous.uri.toString());
                const second = await w.openTextDocument(group.tabs[1].input.uri);
                assert.equal(second.getText(), 'second');
                const batch = new v.WorkspaceEdit();
                const file = v.Uri.joinPath(w.workspaceFolders[0].uri, 'c.abc');
                batch.insert(previous.uri, new v.Position(0, 2), '!');
                batch.replace(second.uri, second.lineAt(0).range, 'new');
                batch.insert(file, new v.Position(0, 0), 'prefix: ');
                assert.equal(batch.size, 3);
                assert.ok(await w.applyEdit(batch));
                assert.equal(previous.getText(), '😀!one\r\ntwo');
                assert.equal(second.getText(), 'new');
                assert.equal(group.activeTab, first);
                assert.equal(await tabs.close(group.tabs[1]), true);
                assert.equal(second.isClosed, true);
                assert.equal(group.tabs.length, 1);
                assert.equal(previous.isClosed, false);
                assert.ok(transitions.includes('closed b.abc'));
                assert.ok(transitions.some(x => x[0] === 2));
                await v.window.showInformationMessage('finished tabs');
            });
        });
        start(doc, features);
        await take('ready');
        send({ op: 'tabs', tabs: [doc, other], active: doc.path });
        send({ op: 'command', id: 'check' });
        const request = await take('workspaceEdits');
        assert.equal(request.documents.length, 3);
        assert.equal(request.documents[0].version, 3);
        assert.equal(request.documents[1].version, 11);
        assert.equal(request.documents[2].text, 'original');
        const changed = { ...doc, text: '😀!one\r\ntwo', version: 4 };
        send({ op: 'tabs', tabs: [changed, { ...other, text: 'new', version: 12 }], active: doc.path });
        send({ op: 'sync', document: changed });
        reply(request);
        const close = await take('document', m => m.action === 'close');
        assert.equal(close.path, other.path);
        send({ op: 'tabs', tabs: [changed], active: doc.path });
        reply(close);
        await take('message', m => m.text === 'finished tabs');
        assert.equal(fs.readFileSync(disk, 'utf8'), 'original');
    });
    test('split tabs share a document and preserve distinct view selections, identities and lifetimes', async t => {
        const { doc, extension, start, send, take, reply } = createFixture(t);
        extension(async (v, assert) => {
            const w = v.window,
                groups = w.tabGroups;
            const first = w.activeTextEditor;
            const document = first.document;
            const opened = [],
                closed = [],
                focus = [],
                visible = [],
                columns = [];
            const closedDocs = [];
            groups.onDidChangeTabGroups(e => {
                opened.push(...e.opened);
                closed.push(...e.closed);
            });
            w.onDidChangeActiveTextEditor(e => focus.push(e));
            w.onDidChangeVisibleTextEditors(e => visible.push(e.length));
            w.onDidChangeTextEditorViewColumn(e => columns.push(e.viewColumn));
            v.workspace.onDidCloseTextDocument(doc => closedDocs.push(doc));
            let second, firstTab, secondTab;
            v.commands.registerCommand('fixture.split', async () => {
                firstTab = groups.activeTabGroup.activeTab;
                second = await w.showTextDocument(document, v.ViewColumn.Beside, true);
                assert.equal(w.activeTextEditor, first);
                assert.equal(groups.all.length, 2);
                assert.equal(opened.length, 1);
                secondTab = opened[0].activeTab;
                assert.equal(secondTab.group, groups.all[1]);
                assert.equal(secondTab.group.isActive, false);
                assert.equal(firstTab.group.isActive, true);
                assert.equal(firstTab.isActive, true);
                assert.equal(secondTab.isActive, true);
                assert.equal(secondTab.isPreview, true);
                assert.notEqual(firstTab, secondTab);
                assert.equal(firstTab.input.uri.toString(), secondTab.input.uri.toString());
                assert.equal(second.document, document);
                assert.equal(v.workspace.textDocuments.length, 1);
                assert.equal(first.viewColumn, 1);
                assert.equal(second.viewColumn, 2);
                assert.equal(first.selection.active.character, 5);
                assert.equal(second.selection.active.line, 1);
                assert.equal(second.selection.active.character, 3);
                assert.equal(second.visibleRanges[0].start.line, 1);
                assert.equal(w.visibleTextEditors[0], first);
                assert.equal(w.visibleTextEditors[1], second);
                assert.deepEqual(visible, [2]);
                second.selection = new v.Selection(1, 0, 1, 1);
                await second.revealRange(second.selection);
                assert.equal(await second.edit(b => b.insert(new v.Position(1, 1), '!')), false);
                assert.equal(first.selection.active.character, 5);
                await w.showInformationMessage('split ready');
            });
            v.commands.registerCommand('fixture.focus', async () => {
                assert.equal(groups.activeTabGroup, secondTab.group);
                assert.equal(w.activeTextEditor, second);
                assert.equal(focus.length, 1);
                assert.equal(focus[0], second);
                assert.equal(firstTab.group.activeTab, firstTab);
                assert.deepEqual(visible, [2]);
                assert.equal(await groups.close(firstTab, true), true);
                assert.equal(groups.all.length, 1);
                assert.equal(closed[0], firstTab.group);
                assert.equal(w.activeTextEditor, second);
                assert.equal(second.viewColumn, 1);
                assert.deepEqual(columns, [1]);
                assert.deepEqual(visible, [2, 1]);
                assert.equal(closedDocs.length, 0);
                assert.equal(await groups.close(firstTab), false);
                assert.equal(await first.edit(b => b.insert(new v.Position(1, 1), '!')), false);
                assert.equal(await groups.close(secondTab.group), true);
                assert.equal(closedDocs.length, 1);
                assert.equal(closedDocs[0], document);
                assert.equal(document.isClosed, true);
                assert.equal(w.activeTextEditor, undefined);
                assert.equal(w.visibleTextEditors.length, 0);
                await w.showInformationMessage('split closed');
            });
        });
        start(doc, [...features, 'tabGroups', 'reveal']);
        await take('ready');
        const left = { id: 1, viewColumn: 1, active: doc.path, tabs: [{ path: doc.path, anchor: 2, head: 5 }] };
        const right = {
            id: 2,
            viewColumn: 2,
            active: doc.path,
            tabs: [{ path: doc.path, anchor: 7, head: 10, preview: true, visible: [{ start: 7, end: 10 }] }]
        };
        const layout = (groups, activeGroup) =>
            send({ op: 'tabs', tabs: [doc], active: doc.path, groups, activeGroup });
        layout([left], 1);
        send({ op: 'command', id: 'fixture.split' });
        const show = await take('document', e => e.action === 'open');
        assert.equal(show.viewColumn, -2);
        assert.equal(show.preserveFocus, true);
        layout([left, right], 1);
        reply(show);
        const selection = await take('select');
        assert.equal(selection.group, 2);
        assert.equal(selection.anchor, 7);
        assert.equal(selection.head, 8);
        const reveal = await take('reveal');
        assert.equal(reveal.group, 2);
        reply(reveal);
        const edit = await take('edit');
        assert.equal(edit.group, 2);
        reply(edit, false);
        await take('message', m => m.text === 'split ready');
        layout([left, right], 2);
        send({ op: 'sync', document: { ...doc, group: 2, anchor: 7, head: 8 } });
        send({ op: 'command', id: 'fixture.focus' });
        const closeFirst = await take('document');
        assert.equal(closeFirst.group, 1);
        assert.equal(closeFirst.action, 'close');
        assert.equal(closeFirst.preserveFocus, true);
        layout([{ ...right, viewColumn: 1 }], 2);
        reply(closeFirst);
        const closeSecond = await take('document');
        assert.equal(closeSecond.group, 2);
        assert.equal(closeSecond.preserveFocus, false);
        send({
            op: 'tabs',
            tabs: [],
            active: null,
            groups: [{ id: 2, viewColumn: 1, active: null, tabs: [] }],
            activeGroup: 2
        });
        send({ op: 'sync', document: null });
        reply(closeSecond);
        await take('message', m => m.text === 'split closed');
    });
    test('virtual document provider refreshes read-only tabs and tears down subscriptions', async t => {
        const { extension, start, take, send, reply } = createFixture(t);
        extension(async (v, assert) => {
            const changed = new v.EventEmitter();
            let data = 'first',
                loads = 0;
            const provider = v.workspace.registerTextDocumentContentProvider('view', {
                onDidChange: changed.event,
                provideTextDocumentContent() {
                    loads++;
                    return data;
                }
            });
            const uri = v.Uri.parse('view:/result.abc');
            const [a, b] = await Promise.all([
                v.workspace.openTextDocument(uri),
                v.workspace.openTextDocument(uri)
            ]);
            assert.equal(a, b);
            assert.equal(loads, 1);
            const ed = await v.window.showTextDocument(a);
            assert.equal(ed.document, a);
            assert.equal(await ed.edit(b => b.delete(a.lineAt(0).range)), false);
            const done = new Promise(resolve =>
                v.workspace.onDidChangeTextDocument(e => {
                    if (e.document === a && a.getText() === 'second') resolve();
                })
            );
            data = 'second';
            changed.fire(uri);
            await done;
            provider.dispose();
            changed.fire(uri);
            assert.equal(loads, 2);
        });
        start(null, features);
        const open = await take('document', m => m.action === 'virtual');
        assert.equal(open.readOnly, true);
        const tab = {
            uri: open.uri,
            path: open.path,
            text: open.text,
            language: open.language,
            head: 0,
            anchor: 0,
            version: 1,
            readOnly: true
        };
        send({ op: 'tabs', tabs: [tab], active: tab.path });
        send({ op: 'sync', document: tab });
        reply(open);
        const refresh = await take('document', m => m.action === 'refresh');
        assert.equal(refresh.text, 'second');
        send({ op: 'sync', document: { ...tab, text: refresh.text, version: 2 } });
        reply(refresh);
        await take('ready');
    });
    test('memory filesystem provider delegates writes, watches, searches and saves non-native documents', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const files = new Map(),
                changed = new v.EventEmitter();
            const provider = {
                onDidChangeFile: changed.event,
                watch(uri) {
                    assert.equal(uri.scheme, 'mem');
                    return new v.Disposable(() => {});
                },
                stat(uri) {
                    if (!files.has(uri.path)) throw v.FileSystemError.FileNotFound(uri);
                    return { type: v.FileType.File, size: files.get(uri.path).byteLength };
                },
                readDirectory() {
                    return [...files.keys()].map(k => [k.substring(1), v.FileType.File]);
                },
                readFile(uri) {
                    return files.get(uri.path);
                },
                writeFile(uri, bytes) {
                    const type = files.has(uri.path) ? v.FileChangeType.Changed : v.FileChangeType.Created;
                    files.set(uri.path, bytes);
                    changed.fire([{ uri, type }]);
                },
                delete(uri) {
                    files.delete(uri.path);
                    changed.fire([{ uri, type: v.FileChangeType.Deleted }]);
                }
            };
            const w = v.workspace,
                root = v.Uri.parse('mem:/'),
                file = v.Uri.joinPath(root, 'virtual.rs');
            const registration = w.registerFileSystemProvider('mem', provider);
            assert.equal(w.fs.isWritableFileSystem('mem'), true);
            const pattern = new v.RelativePattern(root, '**/*.rs');
            const watcher = w.createFileSystemWatcher(pattern);
            const log = [];
            watcher.onDidCreate(() => log.push('create'));
            watcher.onDidChange(() => log.push('change'));
            watcher.onDidDelete(() => log.push('delete'));
            await w.fs.writeFile(file, await w.encode('fn main() {}'));
            assert.equal((await w.findFiles(pattern))[0].path, file.path);
            const doc = await w.openTextDocument(file);
            assert.equal(doc.languageId, 'rust');
            const edit = new v.WorkspaceEdit();
            edit.replace(file, doc.lineAt(0).range, 'updated');
            assert.equal(await w.applyEdit(edit), true);
            assert.equal(doc.isDirty, true);
            assert.equal(await w.save(file), file);
            assert.equal(await w.decode(await w.fs.readFile(file)), 'updated');
            await w.fs.delete(file);
            assert.deepEqual(log, ['create', 'change', 'delete']);
            watcher.dispose();
            registration.dispose();
            assert.equal(w.fs.isWritableFileSystem('mem'), undefined);
            await assert.rejects(w.fs.readFile(file), { code: 'Unavailable' });
            const readOnly = w.registerFileSystemProvider('read', provider, { isReadonly: true });
            await assert.rejects(w.fs.writeFile(v.Uri.parse('read:/key'), Buffer.from('bad')), {
                code: 'NoPermissions'
            });
            readOnly.dispose();
        });
        start();
        await take('ready');
    });
    test('settings preserve JSONC strings, merge nested defaults, isolate language scopes and changes', async t => {
        const { root, extension, start, take } = createFixture(t);
        fs.mkdirSync(path.join(root, '.vscode'));
        const settings = path.join(root, '.vscode', 'settings.json');
        const source =
            '{\n// scoped overrides\n"example.url":"https://localhost/a/*b*/", "example.info":{"enabled":false},\n"[abc][xyz]":{"example.size":14,},\n}';
        fs.writeFileSync(settings, source);
        extension(
            async (v, assert) => {
                const w = v.workspace,
                    doc = v.window.activeTextEditor.document;
                const config = () => w.getConfiguration('example', doc);
                assert.equal(config().url, 'https://localhost/a/*b*/');
                assert.equal(config().get('size'), 14);
                assert.equal(config().get('info.enabled'), false);
                assert.equal(config().get('info.default'), true);
                assert.equal(config().inspect('size').defaultValue, 11);
                assert.equal(config().inspect('size').workspaceLanguageValue, 14);
                const hit = [];
                w.onDidChangeConfiguration(e =>
                    hit.push([
                        e.affectsConfiguration('example', doc),
                        e.affectsConfiguration('example', { languageId: 'rust' })
                    ])
                );
                await config().update('size', 19, v.ConfigurationTarget.Workspace, true);
                assert.equal(config().size, 19);
                assert.equal(w.getConfiguration('example', { languageId: 'rust' }).size, 11);
                assert.deepEqual(hit, [[true, false]]);
                assert.equal(w.getConfiguration('telemetry').get('telemetryLevel'), 'off');
            },
            {
                contributes: {
                    configuration: {
                        properties: {
                            'example.info': { type: 'object', default: { enabled: true, default: true } },
                            'example.size': { type: 'number', default: 11 }
                        }
                    }
                }
            }
        );
        start();
        await take('ready');
        assert.equal(fs.readFileSync(settings, 'utf8'), source);
    });
    test('notebook serializer round trip, cell edits, metadata and language-specific document events', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const w = v.workspace,
                exec = v.commands.executeCommand;
            const serializer = w.registerNotebookSerializer('demo', {
                deserializeNotebook(bytes) {
                    const cell = new v.NotebookCellData(
                        v.NotebookCellKind.Code,
                        Buffer.from(bytes).toString(),
                        'abc'
                    );
                    return new v.NotebookData([cell]);
                },
                serializeNotebook(data) {
                    return Buffer.from(data.cells.map(c => c.value).join('|'));
                }
            });
            const data = await exec('vscode.executeDataToNotebook', 'demo', Buffer.from('first'));
            assert.equal(
                Buffer.from(await exec('vscode.executeNotebookToData', 'demo', data)).toString(),
                'first'
            );
            const n = await w.openNotebookDocument('demo', data);
            assert.equal(v.languages.match({ notebookType: 'demo', language: 'abc' }, n.cellAt(0).document), 10);
            assert.equal(n.cellCount, 1);
            const edits = new v.WorkspaceEdit();
            edits.set(n.uri, [
                v.NotebookEdit.insertCells(1, [new v.NotebookCellData(2, 'second', 'abc')]),
                v.NotebookEdit.updateCellMetadata(1, { checked: true }),
                v.NotebookEdit.updateNotebookMetadata({ label: 'local' })
            ]);
            assert.equal(await w.applyEdit(edits), true);
            assert.equal(n.cellAt(1).metadata.checked, true);
            assert.equal(n.metadata.label, 'local');
            const cell = n.cellAt(1),
                change = new v.WorkspaceEdit();
            change.insert(cell.document.uri, new v.Position(0, 0), 'now ');
            await w.applyEdit(change);
            assert.equal(cell.document.getText(), 'now second');
            assert.equal(n.isDirty, true);
            serializer.dispose();
            assert.equal(n.isClosed, true);
            assert.equal(cell.document.isClosed, true);
        });
        start();
        await take('ready');
    });
    test('native language mode updates preserve a document URI and reject superseded versions', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const old = v.window.activeTextEditor.document;
            const events = [];
            v.workspace.onDidOpenTextDocument(d => events.push('open ' + d.languageId));
            v.workspace.onDidCloseTextDocument(d => events.push('close ' + d.languageId));
            const next = await v.languages.setTextDocumentLanguage(old, 'rust');
            assert.equal(next, v.window.activeTextEditor.document);
            assert.equal(next.languageId, 'rust');
            assert.equal(old.isClosed, true);
            assert.equal(next.uri.toString(), old.uri.toString());
            assert.equal(next.getText(), old.getText());
            assert.equal(next.version, old.version);
            assert.deepEqual(events, ['close abc', 'open rust']);
            await assert.rejects(() => v.languages.setTextDocumentLanguage(next, 'python'), /rejected/);
            assert.equal(next.isClosed, false);
            v.commands.registerCommand('checkLanguage', () => {
                assert.deepEqual(events, ['close abc', 'open rust', 'close rust', 'open go']);
                assert.equal(v.window.activeTextEditor.document.languageId, 'go');
                return v.window.showInformationMessage('Native language change received');
            });
        });
        f.start(f.doc, ['document', 'documentLanguage']);
        const req = await f.take('document');
        assert.equal(req.action, 'language');
        assert.equal(req.path, f.doc.path);
        assert.equal(req.version, f.doc.version);
        assert.equal(req.language, 'rust');
        f.send({ op: 'sync', document: { ...f.doc, language: req.language, text: undefined } });
        f.reply(req, true);
        f.reply(await f.take('document'), false);
        await f.take('ready');
        f.send({ op: 'sync', document: { ...f.doc, language: 'go' } });
        f.send({ op: 'command', id: 'checkLanguage' });
        assert.equal((await f.take('message')).text, 'Native language change received');
    });
    test('language transitions, UTF encodings, tab lifetime and stale snapshots', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const w = v.workspace,
                old = v.window.activeTextEditor.document,
                events = [];
            w.onDidOpenTextDocument(d => events.push('open ' + d.languageId));
            w.onDidCloseTextDocument(d => events.push('close ' + d.languageId));
            const rs = await v.languages.setTextDocumentLanguage(old, 'rust');
            assert.equal(rs, v.window.activeTextEditor.document);
            assert.equal(old.isClosed, true);
            assert.equal(rs.getText(), old.getText());
            assert.deepEqual(events, ['close abc', 'open rust']);
            for (const encoding of ['utf8', 'utf8bom', 'utf16le', 'utf16be']) {
                const bytes = await w.encode('Text 😀', { encoding });
                assert.equal(await w.decode(bytes), 'Text 😀');
            }
            const scratch = await w.openTextDocument({ language: 'javascript', content: 'var a=1;' });
            assert.ok(scratch.isUntitled);
            assert.ok(w.textDocuments.includes(scratch));
            const insert = new v.WorkspaceEdit();
            insert.insert(scratch.uri, scratch.lineAt(0).range.end, ' // edit');
            assert.equal(await w.applyEdit(insert), true);
            assert.equal(scratch.getText(), 'var a=1; // edit');
        });
        start();
        await take('ready');
    });
    test('unopened CRLF transactions preserve UTF-16 offsets and reject a stale text precondition', async t => {
        const { extension, start, take, reply, root } = createFixture(t);
        const file = path.join(root, 'unopened.txt');
        const text = '😀\r\nHello\r\n';
        fs.writeFileSync(file, '\uFEFF' + text);
        extension(async (v, assert) => {
            const uri = v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, 'unopened.txt');
            const change = new v.WorkspaceEdit();
            change.replace(uri, new v.Range(1, 0, 1, 5), 'World');
            assert.equal(await v.workspace.applyEdit(change), false);
        });
        start(undefined, features);
        const edit = await take('workspaceEdits');
        assert.deepEqual(edit.documents, [{ path: file, text, edits: [{ start: 4, end: 9, text: 'World' }] }]);
        reply(edit, false);
        await take('ready');
        assert.equal(fs.readFileSync(file, 'utf8'), '\uFEFF' + text);
    });
    test('native pickers and Save As follow replies and the new active tab', async t => {
        const { extension, start, take, reply, send, doc, root } = createFixture(t);
        const file = path.join(root, 'another.abc');
        extension(async (v, assert) => {
            const w = v.workspace,
                window = v.window;
            const target = v.Uri.joinPath(w.workspaceFolders[0].uri, 'another.abc');
            const opts = { defaultUri: target, filters: { ABC: ['abc'] }, canSelectMany: true };
            const paths = await window.showOpenDialog(opts);
            assert.equal(paths.length, 2);
            assert.deepEqual(paths[1], target);
            assert.equal(await window.showSaveDialog(opts), undefined);
            const saved = await w.saveAs(window.activeTextEditor.document.uri);
            assert.deepEqual(saved, target);
        });
        start(doc, [...features, 'saveAs']);
        const open = await take('dialog');
        assert.equal(open.kind, 'open');
        assert.equal(open.defaultPath, file);
        assert.deepEqual(open.filters, { ABC: ['abc'] });
        assert.equal(open.multiple, true);
        reply(open, [doc.path, file]);
        reply(await take('dialog', x => x.kind === 'save'), null);
        const save = await take('document', x => x.action === 'saveAs');
        const current = { ...doc, path: file, dirty: false };
        send({ op: 'tabs', tabs: [current], active: file });
        send({ op: 'sync', document: current });
        send({ op: 'save', path: file });
        reply(save);
        await take('ready');
    });
    test('clipboard requests require per-call approval and decoration disposal clears its layer', async t => {
        const { extension, start, take, reply, send, doc, output } = createFixture(t);
        extension(async (v, assert) => {
            const ed = v.window.activeTextEditor;
            const style = v.window.createTextEditorDecorationType({
                backgroundColor: new v.ThemeColor('editor.selectionBackground'),
                fontStyle: 'italic',
                isWholeLine: false
            });
            ed.setDecorations(style, [new v.Range(0, 2, 0, 5), { range: new v.Range(1, 0, 1, 3) }]);
            style.dispose();
            v.commands.registerCommand('clip', async () => {
                assert.equal(await v.env.clipboard.readText(), 'selected');
                await v.env.clipboard.writeText('next');
                await assert.rejects(v.env.clipboard.readText(), /denied/);
                await v.window.showInformationMessage('finished');
            });
        });
        start(doc, [...features, 'clipboard', 'decorations']);
        await take('ready');
        assert.equal(
            output.some(x => x.op === 'clipboard'),
            false
        );
        const layer = await take('decorations');
        assert.deepEqual(layer.ranges, [
            { start: 2, end: 5 },
            { start: 7, end: 10 }
        ]);
        assert.equal(layer.style.backgroundColor, 'editor.selectionBackground');
        assert.equal((await take('decorations', x => x.key === layer.key)).ranges.length, 0);
        send({ op: 'command', id: 'clip' });
        const read = await take('clipboard');
        assert.equal(read.extension, 'fixture.check');
        assert.equal(read.action, 'read');
        reply(read, 'selected');
        const write = await take('clipboard');
        assert.equal(write.text, 'next');
        assert.equal(write.action, 'write');
        reply(write);
        reply(await take('clipboard'), null);
        await take('message', x => x.text === 'finished');
    });
    test('tree activation, localized palette entries, expansion, checkboxes and lazy commands', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const events = [];
                const tree = v.window.createTreeView('example.view', {
                    treeDataProvider: {
                        getChildren(parent) {
                            return parent === undefined ? [0] : [1, 2];
                        },
                        getTreeItem(n) {
                            const item = new v.TreeItem(
                                ['Parent', 'toggle', 'open'][n],
                                n === 0 ? v.TreeItemCollapsibleState.Collapsed : 0
                            );
                            if (n === 1) item.checkboxState = v.TreeItemCheckboxState.Unchecked;
                            return item;
                        },
                        resolveTreeItem(item, n) {
                            assert.equal(n, 2);
                            item.command = { command: 'choose', arguments: [n] };
                            return item;
                        },
                        getParent(n) {
                            return n ? 0 : undefined;
                        }
                    }
                });
                tree.onDidChangeVisibility(e => events.push('visible:' + e.visible));
                tree.onDidExpandElement(e => events.push('expand:' + e.element));
                tree.onDidChangeCheckboxState(e => events.push('check:' + e.items[0].join(',')));
                v.commands.registerCommand('choose', n => {
                    assert.equal(n, 2);
                    assert.deepEqual(tree.selection, [2]);
                    assert.deepEqual(events, ['visible:true', 'expand:0', 'check:1,1', 'visible:false']);
                    tree.dispose();
                    v.window.showInformationMessage('tree complete');
                });
            },
            {
                activationEvents: [],
                contributes: { views: { explorer: [{ id: 'example.view', name: '%view.title%' }] } }
            }
        );
        fs.writeFileSync(
            path.join(f.root, 'check', 'package.nls.json'),
            JSON.stringify({ 'view.title': 'Localized' })
        );
        f.start();
        await f.take('ready');
        await f.take('commands', r =>
            r.commands.some(c => c.id === 'example.view.focus' && c.title === 'Open View: Localized')
        );
        f.send({ op: 'command', id: 'example.view.focus' });
        const root = await f.take('prompt');
        assert.equal(root.title, 'Localized');
        assert.ok(root.items[0].label.includes('Parent'));
        f.reply(root, 0);
        const expanded = await f.take('prompt');
        assert.equal(expanded.items.length, 3);
        f.reply(expanded, 1);
        const checked = await f.take('prompt');
        assert.ok(checked.items[1].label.includes('☑'));
        f.reply(checked, 2);
        await f.take('message', x => x.text === 'tree complete');
    });
    test('timeline pages, workspace timeline commands and visible file-decoration refresh', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const changed = new v.EventEmitter();
            let badge = 'A';
            const provider = v.window.registerFileDecorationProvider({
                onDidChangeFileDecorations: changed.event,
                provideFileDecoration(uri) {
                    assert.equal(uri.fsPath, v.window.activeTextEditor.document.uri.fsPath);
                    return new v.FileDecoration(
                        badge,
                        'Example',
                        new v.ThemeColor('gitDecoration.modifiedResourceForeground')
                    );
                }
            });
            v.commands.registerCommand('changeBadge', () => {
                badge = 'B';
                changed.fire();
            });
            v.commands.registerCommand('clearBadge', () => provider.dispose());
            const item = new v.TimelineItem('Open', 123);
            item.command = { command: 'choose', arguments: ['picked'] };
            v.commands.registerCommand('choose', msg => v.window.showInformationMessage(msg));
            v.workspace.registerTimelineProvider('fileHistory', 'History', ['file'], {
                provideTimeline(uri, opts, token) {
                    assert.equal(token.isCancellationRequested, false);
                    assert.equal(opts.triggerKind, v.TimelineTriggerKind.Invoke);
                    if (opts.cursor) {
                        assert.equal(opts.cursor, 'more');
                        return { items: [item] };
                    }
                    return { items: [new v.TimelineItem('First', 456)], cursor: 'more' };
                }
            });
            v.workspace.registerWorkspaceTimelineProvider('project', 'Workspace', {
                provideWorkspaceTimeline() {
                    return { items: [item] };
                }
            });
        });
        f.start(f.doc, [...features, 'fileDecorations']);
        await f.take('ready');
        f.send({ op: 'fileDecorations', paths: [f.doc.path, path.join(f.root, 'missing')] });
        const first = await f.take('fileDecorations');
        assert.equal(first.items.length, 1);
        assert.equal(first.items[0].badge, 'A');
        assert.equal(first.items[0].tooltip, 'Example');
        f.send({ op: 'command', id: 'changeBadge' });
        assert.equal((await f.take('fileDecorations')).items[0].badge, 'B');
        f.send({ op: 'command', id: 'clearBadge' });
        assert.equal((await f.take('fileDecorations')).items.length, 0);
        f.send({ op: 'command', id: 'oxide.showTimeline' });
        const page = await f.take('prompt');
        assert.equal(page.items[1].label, 'Load More');
        f.reply(page, 1);
        f.reply(await f.take('prompt'), 0);
        await f.take('message', x => x.text === 'picked');
        f.send({ op: 'command', id: 'oxide.showWorkspaceTimeline' });
        f.reply(await f.take('prompt'), 0);
        await f.take('message', x => x.text === 'picked');
    });
    test('keybinding context evaluation, native context changes, palette conditions, reveal and window events', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const go = (...args) => v.commands.executeCommand(...args);
                assert.equal(await go('getContextKeyValue', 'editorLangId'), 'abc');
                assert.equal(await go('getContextKeyValue', 'resourceExtname'), '.abc');
                assert.equal(
                    await go('oxide.contextMatchesRules', "editorHasSelection && resourceExtname == '.abc'"),
                    true
                );
                assert.equal(
                    await go('oxide.contextMatchesRules', 'editorLangId =~ /^ab[c]/ && !editorReadonly'),
                    true
                );
                assert.equal(
                    await go('oxide.contextMatchesRules', '(false || workspaceFolderCount >= 1) && editorFocus'),
                    true
                );
                assert.equal(await go('oxide.contextMatchesRules', 'editorLangId !'), false);
                const invalid = await go('_validateWhenClauses', [
                    'x',
                    'x ==',
                    'x && )',
                    'x =~ /bad[/',
                    "x == 'open"
                ]);
                assert.deepEqual(
                    invalid.map(e => e.length),
                    [0, 1, 1, 1, 1]
                );
                assert.equal(invalid[2][0].offset, 5);
                assert.equal(v.window.state.focused, true);
                v.window.onDidChangeWindowState(state => {
                    assert.equal(state.focused, false);
                    v.window.showInformationMessage('blur');
                });
                await go('setContext', 'fixture.options', ['abc', 'def']);
                assert.equal(await go('oxide.contextMatchesRules', 'editorLangId in fixture.options'), true);
                v.commands.registerCommand('enable', async () => {
                    await go('setContext', 'fixture.enabled', true);
                    const ed = v.window.activeTextEditor;
                    const r = new v.Range(0, 2, 1, 2);
                    await ed.revealRange(r, v.TextEditorRevealType.InCenter);
                    await go('revealInExplorer', ed.document.uri);
                });
                v.commands.registerCommand('visible', async () => go('setContext', 'fixture.enabled', undefined));
            },
            {
                contributes: {
                    commands: [
                        {
                            command: 'visible',
                            title: 'Conditional',
                            enablement: 'fixture.enabled && editorHasSelection'
                        }
                    ],
                    menus: { commandPalette: [{ command: 'visible', when: 'editorLangId == abc' }] }
                }
            }
        );
        f.start(f.doc, [...features, 'windowState', 'contexts', 'reveal']);
        await f.take('ready');
        assert.ok(!f.output.some(e => e.op === 'commands' && e.commands.some(c => c.id === 'visible')));
        f.send({ op: 'command', id: 'enable' });
        assert.equal((await f.take('context', e => e.key === 'fixture.enabled')).value, true);
        await f.take('commands', e => e.commands.some(c => c.id === 'visible'));
        const range = await f.take('reveal');
        assert.equal(range.mode, 1);
        assert.equal(range.start, 2);
        assert.equal(range.end, 9);
        f.reply(range);
        const explorer = await f.take('reveal');
        assert.equal(explorer.action, 'explorer');
        assert.equal(explorer.path, f.doc.path);
        f.reply(explorer);
        f.send({ op: 'command', id: 'visible' });
        assert.equal((await f.take('context', e => e.key === 'fixture.enabled')).value, null);
        f.send({ op: 'windowState', focused: false, active: true });
        await f.take('message', x => x.text === 'blur');
    });
    test('notebook picker selects a controller, applies output and summary updates and exposes cell status', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const notebook = await v.workspace.openNotebookDocument(
                'demo',
                new v.NotebookData([new v.NotebookCellData(v.NotebookCellKind.Code, '1+1', 'abc')])
            );
            const cell = notebook.cellAt(0),
                updates = [];
            v.workspace.onDidChangeNotebookDocument(e => updates.push(e.cellChanges[0]));
            const kernel = v.notebooks.createNotebookController('demo', 'demo', 'Fixture', async (cells, n, k) => {
                assert.equal(n, notebook);
                assert.equal(cells[0], cell);
                assert.equal(k, kernel);
                const exec = k.createNotebookCellExecution(cell);
                exec.executionOrder = 7;
                exec.start(100);
                const out = new v.NotebookCellOutput([v.NotebookCellOutputItem.text('1')]);
                await exec.replaceOutput(out);
                await exec.replaceOutputItems(v.NotebookCellOutputItem.text('2'), out);
                await exec.appendOutputItems(v.NotebookCellOutputItem.stdout(' done'), out);
                exec.end(true, 160);
                assert.equal(updates.length, 4);
                assert.equal(updates[3].executionSummary.executionOrder, 7);
                assert.deepEqual(cell.executionSummary.timing, { startTime: 100, endTime: 160 });
                await assert.rejects(exec.clearOutput(), /ended/);
            });
            kernel.supportedLanguages = ['abc'];
            kernel.updateNotebookAffinity(notebook, v.NotebookControllerAffinity.Preferred);
            v.notebooks.registerNotebookCellStatusBarItemProvider('demo', {
                provideCellStatusBarItems(c) {
                    assert.equal(c, cell);
                    const item = new v.NotebookCellStatusBarItem('Status', v.NotebookCellStatusBarAlignment.Left);
                    item.command = 'status';
                    return item;
                }
            });
            v.commands.registerCommand('status', () => v.window.showInformationMessage('cell status'));
            const view = await v.window.showNotebookDocument(notebook);
            assert.equal(v.window.visibleNotebookEditors[0], view);
            assert.equal(view.selection.start, 0);
        });
        f.start(f.doc, features);
        await f.take('ready');
        f.reply(await f.take('prompt'), 0);
        const actions = await f.take('prompt');
        f.reply(
            actions,
            actions.items.findIndex(r => r.label === 'Run Cell')
        );
        const kernel = await f.take('prompt');
        assert.equal(kernel.items[0].label, 'Fixture');
        f.reply(kernel, 0);
        const updated = await f.take('prompt');
        assert.equal(updated.items[0].detail, '2 done');
        f.reply(updated, 0);
        const cell = await f.take('prompt');
        f.reply(
            cell,
            cell.items.findIndex(r => r.label === 'Status')
        );
        await f.take('message', r => r.text === 'cell status');
        f.reply(await f.take('prompt'), null);
    });
    test('multi-root workspace identity, scoped settings, search and acknowledged folder membership', async t => {
        const f = createFixture(t);
        const second = fs.mkdtempSync(path.join(path.dirname(f.root), 'oxide-host-second-'));
        const third = fs.mkdtempSync(path.join(path.dirname(f.root), 'oxide-host-third-'));
        t.after(() => {
            for (const folder of [second, third])
                if (
                    path.dirname(folder) === path.dirname(f.root) &&
                    /^oxide-host-(second|third)-/.test(path.basename(folder))
                )
                    fs.rmSync(folder, { recursive: true, force: true });
        });
        const file = path.join(f.root, 'demo.code-workspace');
        const folders = [
            { path: f.root, name: 'Main' },
            { path: second, name: 'Library' }
        ];
        fs.writeFileSync(file, JSON.stringify({ folders, settings: { 'test.value': 'workspace' } }));
        fs.writeFileSync(path.join(second, 'other.abc'), 'hello');
        fs.writeFileSync(path.join(third, 'third.abc'), 'third');
        fs.mkdirSync(path.join(second, '.vscode'));
        fs.writeFileSync(
            path.join(second, '.vscode', 'settings.json'),
            JSON.stringify({ 'test.value': 'folder' })
        );
        f.extension(async (v, assert) => {
            const w = v.workspace,
                [main, library] = w.workspaceFolders;
            let trustUpdates = 0;
            w.onDidChangeWorkspaceTrustedFolders(() => trustUpdates++);
            assert.equal(main.index, 0);
            assert.equal(library.name, 'Library');
            assert.equal(w.name, 'demo');
            assert.equal(w.workspaceFile.scheme, 'file');
            const uri = v.Uri.joinPath(library.uri, 'other.abc');
            assert.equal(w.getWorkspaceFolder(uri), library);
            assert.equal(w.asRelativePath(uri), 'Library/other.abc');
            assert.equal((await w.findFiles('**/*.abc')).length, 2);
            assert.equal(w.getConfiguration('test').get('value'), 'workspace');
            const local = w.getConfiguration('test', uri);
            assert.equal(local.get('value'), 'folder');
            assert.equal(local.inspect('value').workspaceFolderValue, 'folder');
            await local.update('value', 'updated', v.ConfigurationTarget.WorkspaceFolder);
            assert.equal(w.getConfiguration('test', uri).get('value'), 'updated');
            assert.equal(w.getConfiguration('test', main.uri).get('value'), 'workspace');
            const doc = await w.openTextDocument(uri);
            assert.equal(doc.getText(), 'hello');
            assert.equal(w.updateWorkspaceFolders(2, 0, { uri: library.uri }), false);
            v.commands.registerCommand('add', async dir => {
                const next = { uri: v.Uri.file(dir), name: 'More' };
                const event = new Promise(r => w.onDidChangeWorkspaceFolders(r));
                assert.equal(w.updateWorkspaceFolders(2, 0, next), true);
                assert.equal(w.updateWorkspaceFolders(1, 1), false);
                const change = await event;
                assert.equal(trustUpdates, 1);
                assert.equal(change.added[0].name, 'More');
                assert.equal(w.workspaceFolders.length, 3);
                assert.equal((await w.findFiles('**/*.abc')).length, 3);
                await v.window.showInformationMessage('updated');
            });
        });
        f.start(f.doc, [...features, 'workspaceFolders'], { folders, workspaceFile: file });
        await f.take('ready');
        f.send({ op: 'command', id: 'add', args: [third] });
        const request = await f.take('workspaceFolders');
        assert.equal(request.extension, 'fixture.check');
        assert.equal(request.start, 2);
        assert.deepEqual(request.folders, [{ name: 'More', path: third }]);
        f.send({ op: 'folders', folders: [...folders, ...request.folders], workspaceFile: file });
        f.reply(request, true);
        await f.take('message', e => e.text === 'updated');
    });
};
