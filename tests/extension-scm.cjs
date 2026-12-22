'use strict';
const assert = require('node:assert/strict');
const test = require('node:test');
module.exports = function (createFixture) {
    test('native SCM reports decorated changes and validates input and contributed commands against original objects', async t => {
        const f = createFixture(t);
        const take = (action, match = () => true) => f.take('scm', m => m.action === action && match(m));
        const send = (action, data = {}) => f.send({ op: 'scmControl', action, ...data });
        const say = text => f.take('message', m => m.text === text);
        f.extension(
            async (v, assert) => {
                const report = text => v.window.showInformationMessage(text);
                const root = v.workspace.workspaceFolders[0].uri;
                const source = v.scm.createSourceControl(
                    'fixture',
                    'Package Changes',
                    root,
                    new v.ThemeIcon('package')
                );
                assert.equal(source.selected, true);
                assert.equal(source.inputBox.document.languageId, 'scminput');
                assert.equal(source.inputBox.document.uri.scheme, 'vscode-scm');
                const other = v.scm.createSourceControl('second', 'Second', root, undefined, source);
                let disposedParents = 0;
                other.onDidDisposeParent(() => disposedParents++);
                other.inputBox.visible = false;
                other.acceptInputCommand = { title: 'Hidden commit', command: 'test.apply' };
                other.onDidChangeSelection(value => report('second ' + value));
                const input = source.inputBox;
                input.placeholder = 'Describe';
                source.commitTemplate = 'Template';
                input.validateInput = async (value, at) => {
                    assert.ok(at <= value.length);
                    if (value === 'short')
                        return { message: 'Too short', type: v.SourceControlInputBoxValidationType.Error };
                    if (value === 'slow') {
                        await new Promise(r => setTimeout(r, 200));
                        return { message: 'Obsolete', type: 0 };
                    }
                    return undefined;
                };
                const argument = { private: 'identity' };
                let submitted = 0;
                source.acceptInputCommand = { title: 'Apply', command: 'test.apply', arguments: [argument] };
                source.statusBarCommands = [
                    { title: '$(git-branch) main', command: 'test.branch', arguments: [argument] }
                ];
                const group = source.createResourceGroup('changed', 'Changes');
                group.contextValue = 'pending';
                const empty = source.createResourceGroup('empty', 'Hidden');
                empty.hideWhenEmpty = true;
                const first = {
                    resourceUri: v.Uri.joinPath(root, 'src', 'first.js'),
                    contextValue: 'modified',
                    decorations: {
                        tooltip: 'Edited',
                        strikeThrough: true,
                        faded: true,
                        iconPath: new v.ThemeIcon('edit')
                    },
                    command: { command: 'test.open', arguments: [argument] }
                };
                const second = { resourceUri: v.Uri.joinPath(root, 'src', 'second.js'), contextValue: 'added' };
                group.resourceStates = [first, second];
                v.commands.registerCommand('test.branch', arg => {
                    assert.equal(arg, argument);
                    report('branch');
                });
                v.commands.registerCommand('test.open', arg => {
                    assert.equal(arg, argument);
                    report('open');
                });
                v.commands.registerCommand('test.apply', arg => {
                    assert.equal(arg, argument);
                    assert.equal(++submitted, 1);
                    assert.equal(input.value, 'approved 🚀');
                    assert.equal(input.document.getText(), input.value);
                    input.value = '';
                    report('accepted');
                });
                v.commands.registerCommand('test.refresh', provider => {
                    assert.equal(provider, source);
                    report('refresh');
                });
                v.commands.registerCommand('test.all', candidate => {
                    assert.equal(candidate, group);
                    report('all');
                });
                v.commands.registerCommand('test.mark', (a, b) => {
                    assert.equal(a, first);
                    assert.equal(b, second);
                    group.resourceStates = [second];
                    report('marked');
                });
                v.commands.registerCommand('test.finish', () => {
                    assert.equal(submitted, 1);
                    source.dispose();
                    source.dispose();
                    assert.equal(disposedParents, 1);
                    other.dispose();
                    report('finished');
                });
            },
            {
                contributes: {
                    commands: [
                        { command: 'test.refresh', title: 'Refresh', icon: '$(refresh)' },
                        { command: 'test.all', title: 'Mark all' },
                        { command: 'test.mark', title: 'Mark selected', icon: '$(add)' }
                    ],
                    menus: {
                        'scm/title': [
                            { command: 'test.refresh', when: 'scmProvider == fixture', group: 'navigation' }
                        ],
                        'scm/resourceGroup/context': [
                            {
                                command: 'test.all',
                                when: 'scmProvider == fixture && scmResourceGroup == changed && scmResourceGroupState == pending'
                            }
                        ],
                        'scm/resourceState/context': [
                            {
                                command: 'test.mark',
                                when: 'scmProvider == fixture && scmResourceState == modified && resourceExtname == .js',
                                group: 'inline'
                            }
                        ]
                    }
                }
            }
        );
        f.start(f.doc, ['scm', 'statusBar', 'treeViews']);
        await f.take('ready');
        assert.equal(
            f.output.some(x => x.op === 'scm'),
            false
        );
        f.send({ op: 'command', id: 'oxide.scm.open' });
        await take('focus');
        send('watch', { visible: true });
        let data = await take('snapshot');
        assert.equal(data.providers.length, 2);
        assert.equal(data.providers[1].accept, undefined);
        const source = data.providers[0],
            provider = source.key,
            second = data.providers[1].key;
        assert.ok(!JSON.stringify(data).includes('identity'));
        assert.equal(source.selected, true);
        assert.equal(source.count, 2);
        assert.equal(source.icon.glyph, 'package');
        assert.equal(source.input.value, 'Template');
        assert.equal(source.groups.length, 1);
        assert.equal(source.groups[0].actions[0].title, 'Mark all');
        const [item, other] = source.groups[0].items;
        assert.equal(item.label, 'first.js');
        assert.equal(item.description, 'src');
        assert.equal(item.icon.glyph, 'edit');
        assert.ok(item.faded && item.strike && item.actions[0].inline);
        assert.equal(other.actions.length, 0);
        const revision = source.input.revision;
        const input = (value, serial) =>
            send('input', { provider, serial, revision, value, cursor: value.length });
        input('missing serial', undefined);
        input('zero serial', 0);
        input('short', 1);
        input('stale duplicate', 1);
        const invalid = await take('input', m => !!m.input.validation);
        assert.equal(invalid.input.validation.message, 'Too short');
        assert.equal(invalid.input.value, 'short');
        send('command', { provider, key: source.accept.key, seq: data.seq, revision, serial: 1, value: 'short' });
        await take('input', m => !!m.input.validation);
        input('slow', 2);
        input('approved 🚀', 3);
        await take('input', m => m.input.value === 'approved 🚀');
        send('command', {
            provider,
            key: source.accept.key,
            seq: data.seq,
            revision,
            serial: 3,
            value: 'approved 🚀'
        });
        await say('accepted');
        const cleared = await take('input', m => m.input.value === '');
        assert.ok(cleared.input.revision > revision);
        input('stale message', 4);
        await take('input', m => m.input.value === '' && m.input.revision > revision);
        const fresh = async () => {
            data = await take('snapshot');
            return data.providers[0];
        };
        let latest = await fresh();
        send('select', { provider: second });
        await say('second true');
        send('command', { provider, key: latest.actions[0].key, seq: data.seq });
        await say('refresh');
        await say('second false');
        latest = await fresh();
        send('command', { provider, key: latest.groups[0].actions[0].key, seq: data.seq });
        await say('all');
        latest = await fresh();
        send('open', { provider, key: item.key, seq: data.seq });
        await say('open');
        latest = await fresh();
        const stale = data.seq;
        send('command', {
            provider,
            key: latest.groups[0].items[0].actions[0].key,
            seq: stale,
            selection: [item.key, other.key]
        });
        await say('marked');
        latest = await fresh();
        assert.equal(latest.groups[0].items.length, 1);
        send('open', { provider, key: item.key, seq: stale });
        send('watch', { visible: false });
        f.send({ op: 'command', id: 'test.finish' });
        await say('finished');
        assert.ok(!f.output.some(m => m.text === 'open' || m.input?.validation?.message === 'Obsolete'));
    });
    test('native SCM pages large providers without losing command identity and rejects hidden input', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const source = v.scm.createSourceControl('many', 'Many');
            source.inputBox.visible = false;
            source.actionButton = { command: { title: 'Run', command: 'test.run' }, enabled: true };
            const root = v.workspace.workspaceFolders[0].uri;
            const group = source.createResourceGroup('large', 'Large');
            group.resourceStates = Array.from({ length: 123 }, (_, i) => ({
                resourceUri: v.Uri.joinPath(root, 'file-' + i)
            }));
            v.commands.registerCommand('test.run', () => {
                assert.equal(source.inputBox.value, '');
                v.window.showInformationMessage('ran');
            });
        });
        f.start(f.doc, ['scm']);
        await f.take('ready');
        f.send({ op: 'scmControl', action: 'watch', visible: true });
        const page = await f.take('scm', e => e.action === 'snapshot');
        const [source] = page.providers,
            [group] = source.groups;
        assert.equal(group.items.length, 100);
        assert.equal(group.more, true);
        f.send({
            op: 'scmControl',
            action: 'page',
            seq: page.seq,
            provider: source.key,
            group: group.key,
            start: 100
        });
        const next = await f.take('scm', e => e.action === 'snapshot');
        const last = next.providers[0].groups[0];
        assert.equal(last.items.length, 23);
        assert.equal(last.items[0].label, 'file-100');
        f.send({
            op: 'scmControl',
            action: 'input',
            provider: source.key,
            revision: source.input.revision,
            serial: 1,
            value: 'hidden'
        });
        f.send({
            op: 'scmControl',
            action: 'command',
            provider: source.key,
            seq: next.seq,
            key: next.providers[0].accept.key
        });
        await f.take('message', m => m.text === 'ran');
    });
};
