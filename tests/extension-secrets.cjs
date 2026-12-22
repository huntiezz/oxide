'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');

module.exports = function (createFixture) {
    test('extension secrets use explicit approval, serialized access, change keys and workspace revocation', async t => {
        const f = createFixture(t, false, { offline: true });
        f.extension(async (v, assert, ctx) => {
            const s = ctx.secrets;
            const events = [];
            const listener = s.onDidChange(event => events.push(event));
            const key = 'integration 🧪';
            await assert.rejects(s.store(key, 1), TypeError);
            await assert.rejects(s.store(key, 'x'.repeat(65537)), TypeError);
            await assert.rejects(s.get('x'.repeat(513)), TypeError);
            await assert.rejects(s.get('\ud800'), TypeError);
            const [, read, keys] = await Promise.all([s.store(key, 'fixture-only'), s.get(key), s.keys()]);
            assert.equal(read, 'fixture-only');
            assert.deepEqual(keys, [key]);
            assert.deepEqual(events, [{ key }]);
            await s.delete(key);
            assert.deepEqual(events, [{ key }, { key }]);
            listener.dispose();
            await s.delete(key);
            assert.deepEqual(events, [{ key }, { key }]);
            assert.equal(await s.get(key), undefined);
            v.commands.registerCommand('demo.after', async () => {
                assert.deepEqual(await ctx.secrets.keys(), []);
                await assert.rejects(ctx.secrets.store(key, 'not-approved'), /not approved/);
                v.window.showInformationMessage('No renewed access');
            });
        });
        f.start(f.doc, ['secretStorage']);
        const grant = await f.take('secretApproval');
        assert.deepEqual(grant, { op: 'secretApproval', extension: 'fixture.check', key: grant.key });
        assert.deepEqual(
            f.output.filter(e => e.op === 'secretStorage'),
            []
        );
        f.reply(grant, true);
        const key = 'integration 🧪';
        for (const [action, result] of [
            ['store', { changed: true }],
            ['get', { value: 'fixture-only' }],
            ['keys', { value: [key] }],
            ['delete', { changed: true }],
            ['delete', { changed: false }],
            ['get', { value: null }]
        ]) {
            const msg = await f.take('secretStorage');
            assert.equal(msg.extension, 'fixture.check');
            assert.equal(msg.action, action);
            assert.equal(msg.name, action === 'keys' ? undefined : key);
            assert.equal(msg.data, action === 'store' ? 'fixture-only' : undefined);
            f.reply(msg, { ok: true, ...result });
        }
        await f.take('ready');
        f.send({ op: 'secretStorage', action: 'revoke' });
        f.send({ op: 'command', id: 'demo.after' });
        const again = await f.take('secretApproval');
        assert.equal(again.extension, 'fixture.check');
        f.reply(again, false);
        await f.take('message', e => e.text === 'No renewed access');
        assert.ok(!JSON.stringify(f.output).includes('not-approved'));
        assert.deepEqual(
            f.output.filter(e => e.op === 'secretStorage' || e.op === 'secretApproval'),
            []
        );
    });

    test('extension secrets cannot substitute another extension identity or fall back to plaintext', async t => {
        const f = createFixture(t, false, { offline: true });
        f.fixture(
            'alpha',
            { activationEvents: ['*'] },
            String.raw`
            exports.activate=async ctx=>{
                const store=ctx.secrets.store;
                await store.call({extension:'fixture.beta'},'test','own-sample');
            };
        `
        );
        f.fixture(
            'beta',
            { activationEvents: ['*'] },
            String.raw`
            exports.activate=async ctx=>{
                const assert=require('node:assert/strict');
                assert.equal(await ctx.secrets.get('test'),undefined);
                await assert.rejects(ctx.secrets.delete('test'),/not approved/);
            };
        `
        );
        f.start(f.doc, ['secretStorage']);
        const a = await f.take('secretApproval');
        assert.equal(a.extension, 'fixture.alpha');
        f.reply(a, true);
        const write = await f.take('secretStorage');
        assert.equal(write.extension, 'fixture.alpha');
        f.reply(write, { ok: true, changed: true });
        const b = await f.take('secretApproval');
        assert.equal(b.extension, 'fixture.beta');
        f.reply(b, false);
        await f.take('ready');
        assert.deepEqual(
            f.output.filter(e => e.op === 'secretStorage' || e.op === 'secretApproval'),
            []
        );
        assert.equal(require('node:fs').existsSync(f.storage), false);
    });
};
