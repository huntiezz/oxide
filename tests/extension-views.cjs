'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const test = require('node:test');
module.exports = function (createFixture) {
    test('native tree views lazily load providers and keep selection, actions, custom icons and node identity', async t => {
        const f = createFixture(t);
        const id = 'fixture.tree';
        const take = (action, match = () => true) => f.take('treeView', e => e.action === action && match(e));
        const send = (action, extra = {}) => f.send({ op: 'treeControl', action, id, ...extra });
        const say = text => f.take('message', e => e.text === text);
        f.extension(
            async (v, assert, ctx) => {
                const report = text => v.window.showInformationMessage(text);
                const id = 'fixture.tree';
                const root = { private: 'root' },
                    leaf = { private: 'leaf' },
                    second = { private: 'second' };
                const changes = new v.EventEmitter();
                const check = new Map();
                let clicks = 0;
                const tree = v.window.createTreeView(id, {
                    showCollapseAll: true,
                    canSelectMany: true,
                    treeDataProvider: {
                        onDidChangeTreeData: changes.event,
                        getParent(node) {
                            return node === root ? null : root;
                        },
                        getChildren(parent) {
                            assert.equal(tree.visible, true);
                            if (!parent) return [root];
                            assert.equal(parent, root);
                            return [leaf, second];
                        },
                        getTreeItem(node) {
                            const parent = node === root;
                            const item = new v.TreeItem(
                                parent
                                    ? 'Packages'
                                    : { label: node === leaf ? 'Source' : 'Tests', highlights: [[0, 2]] },
                                parent ? 1 : 0
                            );
                            item.id = node.private;
                            item.description = parent ? '2 entries' : 'JS';
                            item.contextValue = parent ? 'folder' : 'source';
                            item.checkboxState = check.get(node) || 0;
                            if (!parent) item.resourceUri = v.Uri.file('index.js');
                            item.iconPath = parent
                                ? new v.ThemeIcon('package')
                                : v.Uri.joinPath(ctx.extensionUri, 'box.svg');
                            return item;
                        },
                        resolveTreeItem(item, node) {
                            item.tooltip = new v.MarkdownString('Lazy details');
                            item.command = { command: 'fixture.clicked', arguments: [node] };
                            return item;
                        }
                    }
                });
                tree.title = 'Local Packages';
                tree.badge = { value: 2, tooltip: 'Two results' };
                tree.onDidChangeVisibility(e => report('visible ' + e.visible));
                tree.onDidExpandElement(e => {
                    assert.equal(e.element, root);
                    report('expanded');
                });
                tree.onDidCollapseElement(e => {
                    assert.equal(e.element, root);
                    report('collapsed');
                });
                tree.onDidChangeSelection(e => report('selection ' + e.selection.length));
                tree.onDidChangeCheckboxState(e => {
                    for (const [item, state] of e.items) check.set(item, state);
                    report('check ' + e.items.length);
                });
                v.commands.registerCommand('fixture.clicked', node => {
                    assert.equal(node, leaf);
                    report('click ' + ++clicks);
                });
                v.commands.registerCommand('fixture.examine', (node, selected) => {
                    assert.equal(node, leaf);
                    assert.deepEqual(selected, [leaf, second]);
                    report('examine');
                });
                v.commands.registerCommand('fixture.title', () => {
                    tree.description = 'Refreshed';
                    tree.message = 'Live view';
                    changes.fire();
                });
                v.commands.registerCommand('fixture.show', () => tree.reveal(second, { focus: true }));
                v.commands.registerCommand('fixture.dispose', () => {
                    assert.equal(clicks, 1);
                    tree.dispose();
                    report('disposed');
                });
                report('activated');
            },
            {
                activationEvents: [],
                contributes: {
                    viewsContainers: {
                        activitybar: [{ id: 'packages', title: 'Package Explorer', icon: 'box.svg' }]
                    },
                    views: {
                        packages: [
                            { id, name: 'Packages' },
                            { id: 'missing', name: 'Missing', when: 'fixture.missing' }
                        ]
                    },
                    commands: [
                        { command: 'fixture.title', title: 'Refresh', icon: '$(refresh)' },
                        { command: 'fixture.examine', title: 'Examine', icon: '$(eye)' }
                    ],
                    menus: {
                        'view/title': [
                            { command: 'fixture.title', when: 'view == fixture.tree', group: 'navigation' }
                        ],
                        'view/item/context': [
                            {
                                command: 'fixture.examine',
                                when: 'view == fixture.tree && viewItem == source && resourceExtname == .js',
                                group: 'inline'
                            }
                        ]
                    }
                }
            }
        );
        const bytes =
            '<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18"><path d="M0 0H18V18H0Z"/></svg>';
        fs.writeFileSync(path.join(f.root, 'check', 'box.svg'), bytes);
        f.start(f.doc, ['treeViews']);
        await f.take('ready');
        const catalog = (await take('catalog')).containers;
        assert.equal(catalog.length, 1);
        assert.equal(catalog[0].views.length, 1);
        assert.equal(catalog[0].title, 'Package Explorer');
        assert.equal(catalog[0].views[0].title, 'Packages');
        const image = await take('icon');
        assert.equal(Buffer.from(image.data, 'base64').toString(), bytes);
        assert.equal(catalog[0].icon.dark, image.key);
        assert.equal(
            f.output.some(x => x.text === 'activated'),
            false
        );
        send('watch', { ids: [id] });
        await say('activated');
        await say('visible true');
        const title = (await take('catalog', c => c.containers[0]?.views[0].badge === 2)).containers[0].views[0];
        assert.equal(title.title, 'Local Packages');
        const snap = await take('snapshot');
        assert.equal(snap.rows.length, 1);
        assert.equal(snap.rows[0].label, 'Packages');
        assert.equal(snap.rows[0].icon.glyph, 'package');
        assert.equal(snap.rows[0].actions.length, 0);
        assert.equal(snap.actions[0].icon.glyph, 'refresh');
        assert.ok(snap.multiple && snap.collapse);
        send('expand', { seq: snap.seq, key: snap.rows[0].key, expanded: true });
        await say('expanded');
        const expanded = await take('snapshot', s => s.rows.length === 3);
        assert.ok(!JSON.stringify(expanded).includes('private'));
        const { seq, rows } = expanded,
            key = rows[1].key;
        assert.equal(rows[0].key, snap.rows[0].key);
        assert.equal(rows[1].depth, 1);
        assert.equal(rows[1].icon.dark, image.key);
        assert.equal(rows[1].resource, 'index.js');
        assert.equal(rows[1].actions[0].title, 'Examine');
        assert.deepEqual(rows[1].highlights, [[0, 2]]);
        send('tooltip', { seq, key });
        assert.equal((await take('tooltip')).tooltip, 'Lazy details');
        send('selection', { seq, key, selection: [key, rows[2].key] });
        await say('selection 2');
        send('menu', { seq, key, actionKey: rows[1].actions[0].key });
        await say('examine');
        send('invoke', { seq, key });
        await say('click 1');
        send('check', { seq, key: rows[0].key });
        await say('check 3');
        const checked = await take('snapshot', s => s.rows.length === 3 && s.rows.every(r => r.checked));
        send('invoke', { seq, key });
        send('menu', { seq: checked.seq, actionKey: checked.actions[0].key });
        const refreshed = await take('snapshot', s => s.message === 'Live view');
        send('collapse', { seq: refreshed.seq });
        await say('collapsed');
        await take('snapshot', s => s.rows.length === 1);
        send('watch', { ids: [] });
        await say('visible false');
        f.send({ op: 'command', id: 'fixture.show' });
        const focus = await take('focus');
        assert.ok(focus.focus && focus.id === id);
        send('watch', { ids: [id] });
        await say('visible true');
        const reveal = await take('snapshot', s => s.reveal);
        assert.equal(reveal.reveal, reveal.rows[2].key);
        assert.deepEqual(reveal.selection, [reveal.reveal]);
        f.send({ op: 'command', id: 'fixture.dispose' });
        await say('disposed');
    });
    test('native tree views recheck when clauses, honour view welcome actions and cancel hidden reads', async t => {
        const f = createFixture(t);
        f.extension(
            async v => {
                const report = value => v.window.showInformationMessage(value);
                let resolve;
                const tree = v.window.createTreeView('slow', {
                    treeDataProvider: {
                        getTreeItem: n => new v.TreeItem(n),
                        getChildren() {
                            report('reading');
                            return new Promise(done => {
                                resolve = done;
                            });
                        }
                    }
                });
                v.commands.registerCommand('welcome.run', () => report('welcome clicked'));
                v.commands.registerCommand('reveal', () =>
                    v.commands.executeCommand('setContext', 'showSlow', true)
                );
                v.commands.registerCommand('finish', () => {
                    resolve(['late']);
                    report('hidden ' + !tree.visible);
                });
            },
            {
                contributes: {
                    views: {
                        explorer: [
                            { id: 'slow', name: 'Pending', when: 'showSlow' },
                            { id: 'welcome', name: 'Welcome' }
                        ]
                    },
                    viewsWelcome: [
                        { view: 'welcome', contents: 'An empty view.\n[Get started](command:welcome.run)' }
                    ],
                    commands: [{ command: 'welcome.run', title: 'Get started' }]
                }
            }
        );
        f.start(f.doc, ['treeViews']);
        await f.take('ready');
        const initial = (await f.take('treeView', m => m.action === 'catalog')).containers;
        assert.deepEqual(
            initial[0].views.map(x => x.id),
            ['welcome']
        );
        f.send({ op: 'treeControl', action: 'watch', ids: ['welcome'] });
        const empty = await f.take('treeView', m => m.action === 'snapshot');
        assert.equal(empty.message, 'An empty view.');
        assert.equal(empty.welcome[0].title, 'Get started');
        f.send({
            op: 'treeControl',
            id: 'welcome',
            action: 'menu',
            seq: empty.seq,
            actionKey: empty.welcome[0].key
        });
        await f.take('message', m => m.text === 'welcome clicked');
        f.send({ op: 'command', id: 'reveal' });
        const active = await f.take(
            'treeView',
            m => m.action === 'catalog' && m.containers[0]?.views.length === 2
        );
        assert.equal(active.containers[0].views[0].id, 'slow');
        f.send({ op: 'treeControl', action: 'watch', ids: ['slow'] });
        await f.take('message', m => m.text === 'reading');
        f.send({ op: 'treeControl', action: 'watch', ids: [] });
        f.send({ op: 'command', id: 'finish' });
        await f.take('message', m => m.text === 'hidden true');
        assert.ok(!f.output.some(e => e.action === 'snapshot' && e.id === 'slow'));
    });
};
