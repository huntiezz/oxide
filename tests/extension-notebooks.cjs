'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const test = require('node:test');
module.exports = function (createFixture) {
    function notebook(f) {
        const file = path.join(f.root, 'computation.ipynb');
        fs.writeFileSync(file, 'no implicit writes');
        const cells = [
            { id: 'md', kind: 1, language: 'markdown', text: '# Overview' },
            {
                id: 'code',
                kind: 2,
                language: 'python',
                text: '6 * 7',
                metadata: { str: 'initial' },
                outputs: [{ items: [{ mime: 'text/plain', data: Buffer.from('first').toString('base64') }] }]
            }
        ];
        const send = (action, body = {}) =>
            f.send({ op: 'notebookControl', action, path: file, version: 10, ...body });
        const sync = (body = {}) =>
            send('sync', {
                notebookType: 'jupyter-notebook',
                active: true,
                selected: 1,
                cells,
                metadata: { a: 1 },
                ...body
            });
        const take = (action, match = () => true) =>
            f.take('notebook', m => m.path === file && m.action === action && match(m));
        return { file, cells, send, take, sync };
    }
    test('native notebook snapshots preserve cells across insertions and route save, selection, focus and close', async t => {
        const f = createFixture(t);
        const { file, cells, send, take, sync } = notebook(f);
        f.extension(
            async (v, assert) => {
                const report = text => v.window.showInformationMessage(text);
                let opened,
                    code,
                    md,
                    changes = 0,
                    saved = 0;
                v.workspace.onDidOpenNotebookDocument(n => {
                    opened = n;
                    assert.equal(n.notebookType, 'jupyter-notebook');
                    assert.equal(n.isDirty, false);
                    assert.equal(n.cellCount, 2);
                    code = n.cellAt(1);
                    md = n.cellAt(0);
                    assert.equal(code.document.getText(), '6 * 7');
                    assert.equal(code.document.uri.scheme, 'vscode-notebook-cell');
                    assert.equal(code.kind, v.NotebookCellKind.Code);
                    assert.equal(Buffer.from(code.outputs[0].items[0].data).toString(), 'first');
                    report('opened');
                });
                v.workspace.onDidChangeNotebookDocument(e => {
                    assert.equal(opened, e.notebook);
                    assert.equal(e.notebook.cellAt(2), code);
                    assert.equal(e.notebook.cellAt(0), md);
                    assert.equal(code.index, 2);
                    assert.equal(e.cellChanges[0].document, code.document);
                    assert.equal(e.contentChanges.length, 1);
                    assert.equal(e.contentChanges[0].range.start, 1);
                    assert.equal(e.contentChanges[0].addedCells.length, 1);
                    assert.equal(code.metadata.str, 'updated');
                    assert.equal(++changes, 1);
                    report('changed');
                });
                v.window.onDidChangeActiveNotebookEditor(view => report(view ? 'visible' : 'hidden'));
                v.workspace.onDidSaveNotebookDocument(n => {
                    assert.equal(opened, n);
                    assert.equal(n.isDirty, false);
                    report('saved ' + ++saved);
                });
                v.workspace.onDidCloseNotebookDocument(n => {
                    assert.equal(opened, n);
                    assert.equal(n.isClosed, true);
                    assert.equal(code.document.isClosed, true);
                    assert.equal(saved, 1);
                    report('closed');
                });
                v.commands.registerCommand('inspect', async () => {
                    assert.equal(await v.workspace.openNotebookDocument(opened.uri), opened);
                    const active = v.window.activeNotebookEditor;
                    assert.equal(active.selection.start, 2);
                    assert.equal(opened.isDirty, true);
                    assert.equal(code.document.getText(), '7 * 7');
                    const edit = new v.WorkspaceEdit();
                    edit.insert(code.document.uri, new v.Position(0, 0), 'silent');
                    assert.equal(await v.workspace.applyEdit(edit), false);
                    assert.equal(code.document.getText(), '7 * 7');
                    active.revealRange(new v.NotebookRange(1, 2));
                    assert.equal(await opened.save(), true);
                    report('save acknowledged');
                });
            },
            { activationEvents: ['onNotebook:jupyter-notebook'] }
        );
        f.start(null, ['notebooks']);
        await f.take('ready');
        sync();
        await f.take('message', m => m.text === 'opened');
        await f.take('message', m => m.text === 'visible');
        await take('controllers');
        sync({
            version: 11,
            dirty: true,
            selected: 2,
            cells: [
                cells[0],
                { id: 'extra', kind: 1, text: 'More', language: 'markdown' },
                { ...cells[1], text: '7 * 7', metadata: { str: 'updated' } }
            ]
        });
        await f.take('message', m => m.text === 'changed');
        f.send({ op: 'command', id: 'inspect' });
        assert.equal((await take('reveal')).selected, 1);
        const save = await take('saveRequest');
        assert.equal(save.version, 11);
        f.reply(save, true);
        await f.take('message', m => m.text === 'save acknowledged');
        await f.take('message', m => m.text === 'saved 1');
        send('save', { version: 11 });
        send('focus', { version: 11, active: false });
        await f.take('message', m => m.text === 'hidden');
        send('close', { version: 11 });
        await f.take('message', m => m.text === 'closed');
        assert.equal(fs.readFileSync(file, 'utf8'), 'no implicit writes');
    });
    test('native notebook kernel actions verify tickets, preserve MIME bytes and support cancellation after handler return', async t => {
        const f = createFixture(t);
        const { send, take, sync } = notebook(f);
        f.extension(async (v, assert) => {
            const report = text => v.window.showInformationMessage(text);
            let calls = 0;
            const kernel = v.notebooks.createNotebookController(
                'native',
                'jupyter-notebook',
                'Scratch',
                async (cells, n, controller) => {
                    assert.equal(n, v.window.activeNotebookEditor.notebook);
                    assert.equal(cells.length, 1);
                    assert.equal(cells[0], n.cellAt(1));
                    assert.equal(controller, kernel);
                    const exec = kernel.createNotebookCellExecution(cells[0]);
                    exec.executionOrder = ++calls;
                    exec.start(Date.now());
                    await exec.clearOutput();
                    if (calls === 1) {
                        const item = v.NotebookCellOutputItem.stdout('42 🚀\n');
                        await exec.appendOutput(new v.NotebookCellOutput([item], { display: true }));
                        exec.end(true, Date.now());
                    } else if (calls === 2) {
                        exec.token.onCancellationRequested(() => report('canceled'));
                        report('waiting');
                    } else if (calls === 3) {
                        await exec.appendOutput(
                            new v.NotebookCellOutput([
                                new v.NotebookCellOutputItem(Buffer.alloc(1024 * 1024 + 1), 'text/plain')
                            ])
                        );
                        exec.end(false);
                    } else {
                        exec.end(true);
                    }
                }
            );
            kernel.supportedLanguages = ['python'];
            kernel.description = 'Local tests';
            kernel.onDidChangeSelectedNotebooks(e => {
                if (e.selected) report('selected');
            });
            v.commands.registerCommand('tryRun', () => {
                const cell = v.window.activeNotebookEditor.notebook.cellAt(1);
                assert.throws(() => kernel.createNotebookCellExecution(cell), /No matching native/);
                report('rejected');
            });
            v.commands.registerCommand('dispose', () => kernel.dispose());
        });
        f.start(null, ['notebooks']);
        await f.take('ready');
        sync();
        const list = await take('controllers');
        const controller = list.items[0].key;
        assert.equal(list.items[0].description, 'Local tests');
        assert.equal(list.items[0].owner, 'fixture.check');
        assert.deepEqual(list.items[0].languages, ['python']);
        send('select', { controller });
        await f.take('message', m => m.text === 'selected');
        await take('controllers', m => m.selected === controller);
        f.send({ op: 'command', id: 'tryRun' });
        await f.take('message', m => m.text === 'rejected');
        send('run', { controller, indices: [1], ticket: 1, version: 9 });
        assert.match((await take('done')).error, /changed/);
        send('run', { controller, indices: [0, 1, 1], ticket: 2 });
        const started = await take('cell', m => m.state === 'running');
        assert.equal(started.ticket, 2);
        const done = await take('cell', m => m.state === 'complete');
        assert.equal(done.ticket, 2);
        assert.equal(done.id, 'code');
        assert.equal(done.index, 1);
        assert.equal(done.executionOrder, 1);
        assert.equal(done.success, true);
        assert.equal(done.outputs[0].items[0].mime, 'application/vnd.code.notebook.stdout');
        assert.equal(Buffer.from(done.outputs[0].items[0].data, 'base64').toString(), '42 🚀\n');
        assert.equal(done.outputs[0].metadata.display, true);
        assert.equal((await take('done', m => m.ticket === 2)).error, undefined);
        send('run', { controller, indices: [1], ticket: 3 });
        await f.take('message', m => m.text === 'waiting');
        send('cancel', { ticket: 3 });
        await f.take('message', m => m.text === 'canceled');
        assert.match((await take('done', m => m.ticket === 3)).error, /canceled/);
        send('run', { controller, indices: [1], ticket: 4 });
        assert.match((await take('done', m => m.ticket === 4)).error, /1 MiB/);
        send('run', { controller, indices: [1], ticket: 6 });
        assert.equal((await take('done', m => m.ticket === 6)).error, undefined);
        f.send({ op: 'command', id: 'dispose' });
        await take('controllers', m => m.items.length === 0);
        send('run', { controller, indices: [1], ticket: 5 });
        assert.match((await take('done', m => m.ticket === 5)).error, /no longer available/);
    });
};
