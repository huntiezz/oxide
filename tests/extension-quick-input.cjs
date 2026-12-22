'use strict';
const assert = require('node:assert/strict');
const { test } = require('node:test');
const features = ['quickInput'];
const send = (f, { key, revision }, event, data = {}) =>
    f.send({ op: 'quickInput', key, revision, event, ...data });

module.exports = createFixture => {
    test('quick input selects multiple original objects and omits private payloads', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const seen = [];
            const a = { label: 'One', detail: 'Details', picked: true, extra: 'private metadata' };
            const b = {
                label: 'Two',
                alwaysShow: true,
                description: 'Subtitle',
                iconPath: new v.ThemeIcon('file')
            };
            const selected = await v.window.showQuickPick(
                [{ label: 'Group', kind: v.QuickPickItemKind.Separator }, a, b],
                {
                    title: 'Choose files',
                    canPickMany: true,
                    matchOnDescription: true,
                    matchOnDetail: true,
                    onDidSelectItem: item => seen.push(item)
                }
            );
            assert.equal(seen.length, 1);
            assert.equal(seen[0], b);
            assert.equal(selected.length, 2);
            assert.equal(selected[0], a);
            assert.equal(selected[1], b);
            assert.deepEqual(await v.window.showQuickPick(['A', 'B'], { canPickMany: true }), []);
        });
        f.start(f.doc, features);
        const first = await f.take('prompt');
        assert.equal(first.extension, 'fixture.check');
        assert.equal(first.kind, 'pick');
        assert.equal(first.items[0].separator, true);
        assert.equal(first.items[1].detail, 'Details');
        assert.equal(first.items[2].alwaysShow, true);
        assert.equal(first.items[2].icon, 'file');
        assert.equal(first.matchOnDescription, true);
        assert.equal(first.matchOnDetail, true);
        assert.equal(first.canSelectMany, true);
        assert.deepEqual(first.selectedItems, [1]);
        assert.equal(JSON.stringify(first).includes('private metadata'), false);
        send(f, first, 'active', { value: [2] });
        send(f, first, 'accept', { value: [0] }); // separators are not selectable
        send(f, first, 'accept', { value: [99] });
        send(f, first, 'accept', { value: [1, 2, 1] });
        assert.equal((await f.take('cancelPrompt')).key, first.key);
        const second = await f.take('prompt');
        send(f, first, 'cancel');
        send(f, second, 'accept', { value: [] });
        await f.take('ready');
    });

    test('quick input validates asynchronously, ignores superseded results and accepts warnings', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const result = await v.window.showInputBox({
                title: 'Name',
                value: '😀one',
                valueSelection: [2, 5],
                validateInput: async value => {
                    if (value === '😀one') await new Promise(resolve => setTimeout(resolve, 220));
                    if (value === 'two')
                        return { message: 'Short', severity: v.InputBoxValidationSeverity.Warning };
                    return 'Try again ' + value;
                }
            });
            assert.equal(result, 'two');
            const value = await v.window.showInputBox({ password: true, value: 'not sent' });
            assert.equal(value, 'submitted');
        });
        f.start(f.doc, features);
        const first = await f.take('prompt');
        assert.deepEqual(first.valueSelection, [2, 5]);
        send(f, first, 'change', { value: 'draft' });
        assert.equal((await f.take('promptUpdate')).validationMessage.message, 'Try again draft');
        send(f, first, 'accept', { value: 'bad' });
        assert.equal((await f.take('promptUpdate')).validationMessage.severity, 3);
        send(f, first, 'change', { value: 'two' });
        assert.deepEqual((await f.take('promptUpdate')).validationMessage, { severity: 2, message: 'Short' });
        send(f, first, 'accept', { value: 'two' });
        const second = await f.take('prompt');
        assert.equal(second.password, true);
        assert.equal(second.value, undefined);
        assert.ok(!JSON.stringify(second).includes('not sent'));
        send(f, second, 'accept', { value: 'submitted' });
        await f.take('ready');
        assert.ok(!JSON.stringify(f.output).includes('submitted'));
    });

    test('quick input supports live item changes, active and selected items and action buttons', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const pick = v.window.createQuickPick();
            const one = { label: 'One' };
            const itemButton = { iconPath: new v.ThemeIcon('gear'), tooltip: 'Configure' };
            const two = { label: 'Two', buttons: [itemButton] };
            pick.items = [one];
            pick.canSelectMany = true;
            pick.step = 2;
            pick.totalSteps = 3;
            pick.placeholder = 'Filter';
            const toggle = { iconPath: new v.ThemeIcon('check'), toggle: { checked: false }, location: 3 };
            pick.buttons = [v.QuickInputButtons.Back, toggle];
            const events = [];
            pick.onDidChangeValue(value => {
                events.push('value ' + value);
                pick.items = [two];
                pick.placeholder = 'Next';
            });
            pick.onDidChangeActive(items => {
                assert.equal(items[0], two);
                events.push('active');
            });
            pick.onDidChangeSelection(items => {
                assert.equal(items[0], two);
                events.push('selection');
            });
            pick.onDidTriggerItemButton(e => {
                assert.equal(e.item, two);
                assert.equal(e.button, itemButton);
                events.push('item');
            });
            pick.onDidTriggerButton(button => {
                assert.equal(button, toggle);
                assert.equal(button.toggle.checked, true);
                events.push('header');
            });
            const hidden = new Promise(resolve => pick.onDidHide(resolve));
            pick.onDidAccept(() => {
                events.push('accept');
                assert.equal(pick.value, 'next');
                assert.equal(pick.selectedItems[0], two);
                pick.hide();
            });
            pick.show();
            await hidden;
            assert.deepEqual(events, ['value next', 'active', 'selection', 'item', 'header', 'accept']);
            pick.dispose();
        });
        f.start(f.doc, features);
        const first = await f.take('prompt');
        assert.equal(first.buttons[0].icon, 'arrow-left');
        assert.equal(first.step, 2);
        assert.equal(first.totalSteps, 3);
        send(f, first, 'change', { value: 'next' });
        const updated = await f.take('promptUpdate');
        assert.equal(updated.key, first.key);
        assert.notEqual(updated.revision, first.revision);
        assert.equal(updated.items[0].buttons[0].tooltip, 'Configure');
        assert.equal(updated.placeholder, 'Next');
        assert.equal(updated.value, undefined);
        send(f, first, 'accept', { value: [0] }); // stale result must never accept a different row
        send(f, updated, 'active', { value: [0] });
        send(f, updated, 'selection', { value: [0] });
        send(f, updated, 'button', { item: 0, button: 0 });
        send(f, updated, 'button', { button: 1, checked: true });
        assert.equal((await f.take('promptUpdate')).buttons[1].checked, true);
        send(f, updated, 'accept', { value: [0] });
        await f.take('ready');
    });

    test('quick input cancels a pending item promise, replaces sessions and preserves explicit hide', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const token = new v.CancellationTokenSource();
            const first = v.window.showQuickPick(new Promise(() => {}), {}, token.token);
            token.cancel();
            assert.equal(await first, undefined);
            token.dispose();
            const box = v.window.createInputBox();
            box.show();
            const hidden = new Promise(resolve => box.onDidHide(resolve));
            const input = v.window.createInputBox();
            input.validationMessage = 'Required';
            input.onDidChangeValue(value => {
                if (value === 'ok') input.validationMessage = undefined;
            });
            let accepts = 0;
            input.onDidAccept(() => {
                assert.equal(input.value, 'ok');
                input.prompt = 'Still open';
                accepts++;
            });
            const done = new Promise(resolve => input.onDidHide(resolve));
            input.show();
            await hidden;
            box.dispose();
            await done;
            input.dispose();
            assert.equal(accepts, 1);
        });
        f.start(f.doc, features);
        const first = await f.take('prompt');
        assert.equal(first.busy, true);
        assert.equal((await f.take('cancelPrompt')).key, first.key);
        const box = await f.take('prompt');
        assert.equal((await f.take('cancelPrompt')).key, box.key);
        const input = await f.take('prompt');
        send(f, input, 'accept', { value: 'bad' });
        send(f, input, 'change', { value: 'ok' });
        await f.take('promptUpdate', p => p.validationMessage === null);
        send(f, input, 'accept', { value: 'ok' });
        await f.take('promptUpdate', p => p.prompt === 'Still open');
        send(f, input, 'cancel');
        await f.take('ready');
    });
};
