'use strict';
const assert = require('node:assert/strict');
const { test } = require('node:test');
module.exports = createFixture => {
    test('interactive extension terminal forwards user input and resize only for the watched channel', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const write = new v.EventEmitter(), name = new v.EventEmitter();
            const changes = [], lines = [];
            let finish;
            const done = new Promise(resolve => { finish = resolve; });
            const terminal = v.window.createTerminal({name:'Initial',pty:{
                onDidWrite: write.event, onDidChangeName: name.event,
                open() { write.fire('First line\n'); name.fire('Tool session'); },
                close() {},
                setDimensions(value) { changes.push(value); },
                handleInput(text) { lines.push(text); write.fire('Received\n'); finish(); }
            }});
            terminal.show();
            await done;
            assert.deepEqual(lines, ['input\r']);
            assert.deepEqual(changes, [{rows:12,columns:82}]);
            assert.equal(terminal.name, 'Tool session');
            assert.deepEqual(terminal.dimensions,changes[0]);
        });
        f.start(f.doc, ['output','terminals','terminalState']);
        const {id,writable} = await f.take('output', e => e.action === 'add' && e.terminal);
        assert.equal(writable,true);
        assert.equal((await f.take('output', e => e.action === 'rename')).name,'Tool session');
        await f.take('output', e => e.action === 'show');
        const input=(action,body={})=>f.send({op:'outputControl',id,action,...body});
        input('terminalInput',{text:'unwatched'});
        input('watch');
        const reset=await f.take('output', e=>e.action==='reset');
        assert.equal(reset.text,'First line\n');
        input('terminalSize',{rows:12,columns:82});
        input('terminalSize',{rows:12,columns:82});
        input('terminalInput',{text:'multiple\nlines'});
        input('terminalInput',{text:'input'});
        assert.equal((await f.take('output',e=>e.action==='append')).text,'Received\n');
        await f.take('ready');
    });
    test('output channels stream only while watched, retain bounded text, clear, switch and dispose', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert, ctx) => {
            const a = v.window.createOutputChannel('Build', 'rust');
            const b = v.window.createOutputChannel('Build');
            a.appendLine('Start');
            b.append('x'.repeat(200000));
            b.appendLine('hidden 🧪');
            a.show(2, true);
            ctx.subscriptions.push(a, b);
            v.commands.registerCommand('change', () => {
                a.append('one');
                a.appendLine('two');
                b.appendLine('still hidden');
            });
            v.commands.registerCommand('replace', () => {
                a.replace('before');
                a.clear();
                a.replace('after');
            });
            v.commands.registerCommand('close', () => {
                a.hide();
                a.dispose();
                a.appendLine('ignored');
            });
        });
        f.start(f.doc, ['output']);
        await f.take('ready');
        const a = await f.take('output', e => e.name === 'Build' && e.language === 'rust');
        const b = await f.take('output', e => e.name === 'Build');
        assert.equal(a.extension, 'fixture.check');
        assert.notEqual(a.id, b.id);
        const show = await f.take('output', e => e.action === 'show');
        assert.equal(show.id, a.id);
        assert.equal(show.preserveFocus, true);
        assert.ok(!f.output.some(e => e.op === 'output' && e.text));
        const control = (action, id = a.id) => f.send({ op: 'outputControl', id, action });
        const read = action => f.take('output', e => e.action === action);
        control('watch');
        assert.equal((await read('reset')).text, 'Start\n');
        f.send({ op: 'command', id: 'change' });
        assert.equal((await read('append')).text, 'onetwo\n');
        f.send({ op: 'command', id: 'replace' });
        assert.equal((await read('reset')).text, 'after');
        control('clear');
        assert.equal((await read('reset')).text, '');
        control('watch', b.id);
        const text = (await read('reset')).text;
        assert.ok(text.endsWith('hidden 🧪\nstill hidden\n'));
        assert.equal(text.length, 131072);
        control('watch', null);
        f.send({ op: 'command', id: 'close' });
        assert.equal((await read('hide')).id, a.id);
        assert.equal((await read('remove')).id, a.id);
        assert.ok(!f.output.some(e => e.op === 'output' && e.text));
    });
    test('output log level follows settings, explicit level overrides and reset events', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert, ctx) => {
            const log = v.window.createOutputChannel('Server', { log: true });
            ctx.subscriptions.push(log);
            assert.equal(log.logLevel, v.LogLevel.Info);
            log.trace('hidden');
            log.info('%s %d', 'visible', 3);
            log.onDidChangeLogLevel(value => {
                assert.equal(value, log.logLevel);
                if (value === v.LogLevel.Debug) log.debug('debug now');
                else log.warn('changed to %d', value);
            });
            v.commands.registerCommand('settings', async () => {
                await v.workspace.getConfiguration('oxide').update('logLevel', 'error');
                assert.equal(log.logLevel, v.LogLevel.Debug);
                await v.window.showInformationMessage('updated');
            });
        });
        f.start(f.doc, ['output']);
        await f.take('ready');
        const { id, log } = await f.take('output', e => e.name === 'Server');
        assert.equal(log, true);
        f.send({ op: 'outputControl', action: 'watch', id });
        const line = await f.take('output', e => e.action === 'reset');
        assert.match(line.text, /\[info\] visible 3/);
        assert.ok(!line.text.includes('hidden'));
        f.send({ op: 'outputControl', action: 'level', id, level: 2 });
        assert.equal((await f.take('output', e => e.action === 'level')).level, 2);
        assert.match((await f.take('output', e => e.action === 'append')).text, /debug now/);
        f.send({ op: 'command', id: 'settings' });
        await f.take('message', e => e.text === 'updated');
        f.send({ op: 'outputControl', action: 'level', id, level: null });
        assert.equal((await f.take('output', e => e.action === 'level')).level, 5);
    });
};

