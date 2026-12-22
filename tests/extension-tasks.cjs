'use strict';
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const { test } = require('node:test');
const features = ['tabs', 'document', 'workspaceEdits', 'editAck', 'terminals', 'taskApproval'];

module.exports = createFixture => {
    test('terminal environment collections apply immutable scoped plans only after consent', async t => {
        const f = createFixture(t, false, { offline: true });
        const second = path.join(f.root, 'second');
        fs.mkdirSync(second);
        const marker = path.join(second, 'approved.txt');
        f.extension(async (v, assert, ctx) => {
            const global = ctx.environmentVariableCollection;
            const workspaceFolder = v.workspace.workspaceFolders[1];
            const scoped = global.getScoped({ workspaceFolder });
            assert.equal(global.getScoped({}), global);
            assert.equal(global.getScoped({ workspaceFolder }), scoped);
            assert.equal(global.persistent, true);
            global.persistent = false;
            assert.equal(scoped.persistent, false);
            global.description = 'For fixture commands';
            global.replace('OXIDE_EXAMPLE', 'old');
            global.prepend('OXIDE_EXAMPLE', 'before-');
            global.replace('AT_SHELL_ONLY', 'skip', { applyAtShellIntegration: true });
            scoped.append('OXIDE_EXAMPLE', '-after');
            const values = [];
            global.forEach(function (name, mutator, collection) {
                assert.equal(collection, global);
                this.push([name, mutator]);
            }, values);
            assert.deepEqual(values, [...global]);
            assert.equal(values[0][1].type, v.EnvironmentVariableMutatorType.Prepend);
            assert.equal(values[0][1].options.applyAtProcessCreation, true);
            assert.equal(scoped.get('OXIDE_EXAMPLE').type, v.EnvironmentVariableMutatorType.Append);
            assert.throws(() => global.replace('NO_TELEMETRY', '0'), /opt-out/);
            assert.throws(() => global.replace('no=key', 'x'), /variable/);
            assert.throws(() => v.window.createTerminal({ env: { SAMPLE: 'bad\0' } }), /variable/);
            const first = v.window.createTerminal({ name: 'one', env: { OXIDE_EXAMPLE: 'mine' } });
            assert.equal(await first.processId, undefined);
            const terminal = v.window.createTerminal({
                cwd: workspaceFolder.uri,
                name: 'two',
                strictEnv: true,
                env: { TERM_MODE: 'example' }
            });
            assert.equal(await terminal.processId, undefined);
            const options = { env: { OXIDE_EXAMPLE: 'core', REMOVE_ME: null } };
            const code =
                "require('node:fs').writeFileSync('approved.txt',[process.env.OXIDE_EXAMPLE,process.env.DO_NOT_TRACK,process.env.REMOVE_ME??'-'].join('|'))";
            const task = new v.Task(
                { type: 'fixture' },
                workspaceFolder,
                'fixture',
                'demo',
                new v.ProcessExecution(process.execPath, ['-e', code], options)
            );
            task.presentationOptions.reveal = v.TaskRevealKind.Never;
            await assert.rejects(v.tasks.executeTask(task), v.CancellationError);
            function mutate() {
                scoped.clear();
                global.delete('OXIDE_EXAMPLE');
                options.env.OXIDE_EXAMPLE = 'changed-after-prompt';
                v.window.showInformationMessage('changed');
            }
            v.commands.registerCommand('fixture.run', async () => {
                const done = new Promise(resolve => v.tasks.onDidEndTask(resolve));
                const pending = v.tasks.executeTask(task);
                setImmediate(mutate);
                const run = await pending;
                assert.equal((await done).execution, run);
                assert.equal(process.env.OXIDE_EXAMPLE, undefined);
                v.window.showInformationMessage('finished');
            });
        });
        f.start(f.doc, [...features, 'terminalEnv', 'workspaceFolders'], {
            folders: [{ path: f.root }, { path: second }]
        });
        const first = await f.take('terminal');
        assert.deepEqual(first.environment, [
            { name: 'OXIDE_EXAMPLE', action: 'replace', value: 'mine' },
            { name: 'OXIDE_EXAMPLE', action: 'prepend', value: 'before-' }
        ]);
        assert.equal(first.strictEnv, false);
        f.reply(first, false);
        const secondTerm = await f.take('terminal');
        assert.equal(secondTerm.strictEnv, true);
        assert.deepEqual(secondTerm.environment, [{ name: 'TERM_MODE', action: 'replace', value: 'example' }]);
        f.reply(secondTerm, false);
        const deny = await f.take('taskApproval');
        assert.equal(deny.cwd, second);
        assert.deepEqual(deny.environment, [
            { name: 'OXIDE_EXAMPLE', action: 'replace', value: 'core' },
            { name: 'REMOVE_ME', action: 'remove' },
            { name: 'OXIDE_EXAMPLE', action: 'prepend', value: 'before-' },
            { name: 'OXIDE_EXAMPLE', action: 'append', value: '-after' }
        ]);
        f.reply(deny, false);
        await f.take('ready');
        f.send({ op: 'command', id: 'fixture.run' });
        const approval = await f.take('taskApproval');
        assert.equal(fs.existsSync(marker), false);
        assert.deepEqual(approval.environment, deny.environment);
        await f.take('message', m => m.text === 'changed');
        f.reply(approval, true);
        await f.take('message', m => m.text === 'finished');
        assert.equal(fs.readFileSync(marker, 'utf8'), 'before-core-after|1|-');
    });
    test('task provider activation, rejection, resolution and approved isolated process lifecycle', async t => {
        const f = createFixture(t);
        const marker = path.join(f.root, 'task-out.txt');
        f.extension(
            async (v, assert) => {
                const types = [];
                const s = v.tasks;
                const task = new v.Task(
                    { type: 'sample' },
                    v.TaskScope.Workspace,
                    'demo',
                    'fixture',
                    undefined,
                    '$sample'
                );
                assert.equal(task.problemMatchers[0], '$sample');
                task.group = v.TaskGroup.Test;
                const provider = v.workspace.registerTaskProvider('sample', {
                    provideTasks() {
                        return [task];
                    },
                    resolveTask(t) {
                        types.push(t.definition.type);
                        const code = "require('node:fs').writeFileSync('task-out.txt',process.argv[1])";
                        const execution = new v.ProcessExecution(process.execPath, [
                            '-e',
                            code,
                            'value 💎 with spaces'
                        ]);
                        const result = new v.Task(t.definition, t.scope, t.name, t.source, execution);
                        result.presentationOptions.reveal = v.TaskRevealKind.Never;
                        return result;
                    }
                });
                v.commands.registerCommand('runTask', async () => {
                    const tasks = await s.fetchTasks({ type: 'sample' });
                    assert.equal(tasks.length, 1);
                    assert.equal(tasks[0].group.id, 'test');
                    assert.deepEqual(await s.fetchTasks({ type: 'other' }), []);
                    assert.deepEqual(s.taskExecutions, []);
                    await assert.rejects(s.executeTask(tasks[0]), v.CancellationError);
                    assert.deepEqual(s.taskExecutions, []);
                    const order = [];
                    s.onDidStartTask(e => order.push('start:' + e.execution.task.name));
                    s.onDidStartTaskProcess(e => {
                        assert.ok(e.processId > 0);
                        order.push('process');
                    });
                    s.onDidEndTaskProcess(e => order.push('exit:' + e.exitCode));
                    const done = new Promise(resolve => s.onDidEndTask(resolve));
                    const run = await s.executeTask(tasks[0]);
                    assert.equal(s.taskExecutions[0], run);
                    assert.equal((await done).execution, run);
                    assert.deepEqual(order, ['start:demo', 'process', 'exit:0']);
                    assert.deepEqual(types, ['sample', 'sample']);
                    assert.deepEqual(s.taskExecutions, []);
                    provider.dispose();
                    assert.deepEqual(await s.fetchTasks(), []);
                    await v.window.showInformationMessage('done');
                });
            },
            { activationEvents: [], contributes: { taskDefinitions: [{ type: 'sample' }] } }
        );
        f.start(f.doc, [...features, 'output']);
        await f.take('ready');
        f.send({ op: 'command', id: 'workbench.action.tasks.runTask' });
        const choices = await f.take('prompt');
        assert.equal(choices.items[0].label, 'demo');
        f.reply(choices, null);
        f.send({ op: 'command', id: 'runTask' });
        const deny = await f.take('taskApproval');
        assert.equal(deny.extension, 'fixture.check');
        assert.equal(deny.mode, 'process');
        assert.equal(deny.cwd, f.root);
        assert.equal(deny.program, process.execPath);
        assert.equal(deny.args[2], 'value 💎 with spaces');
        f.reply(deny, false);
        const approve = await f.take('taskApproval');
        assert.equal(fs.existsSync(marker), false);
        assert.deepEqual(approve.args, deny.args);
        assert.equal(approve.program, process.execPath);
        assert.equal(approve.args[1], "require('node:fs').writeFileSync('task-out.txt',process.argv[1])");
        f.reply(approve, true);
        await f.take('message', x => x.text === 'done');
        assert.equal(fs.readFileSync(marker, 'utf8'), 'value 💎 with spaces');
        const stream = await f.take('output', e => e.action === 'add' && e.name === 'Task · demo');
        assert.ok(!f.output.some(e => e.op === 'output' && e.action === 'show'), 'Never reveal must be honored');
        f.send({ op: 'outputControl', action: 'watch', id: stream.id });
        const log = await f.take('output', e => e.action === 'reset');
        assert.match(log.text, /exit code 0/);
    });
    test('custom tasks expose event lifecycle, cancellation, and preview shell commands without executing them', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const s = v.tasks;
            const shell = new v.Task(
                { type: 'shell' },
                'deny',
                'demo',
                new v.ShellExecution('echo', ['hello world'])
            );
            await assert.rejects(s.executeTask(shell), v.CancellationError);
            const invalid = new v.Task(
                { type: 'shell' },
                'env',
                'demo',
                new v.ShellExecution('echo', { env: { SAMPLE: '1' } })
            );
            await assert.rejects(s.executeTask(invalid), /Environment/);
            const events = [];
            const close = new v.EventEmitter(),
                write = new v.EventEmitter();
            const execution = new v.CustomExecution(async def => {
                assert.equal(def.type, 'custom');
                return {
                    onDidClose: close.event,
                    onDidWrite: write.event,
                    open() {
                        events.push('open');
                        write.fire('fixture output');
                    },
                    close() {
                        events.push('close');
                        close.fire(7);
                    }
                };
            });
            s.onDidStartTask(() => events.push('start'));
            s.onDidStartTaskProcess(() => events.push('unexpected child'));
            s.onDidEndTask(() => events.push('end'));
            const task = new v.Task({ type: 'custom' }, v.TaskScope.Global, 'pseudo', 'demo', execution);
            const running = await s.executeTask(task);
            assert.equal(s.taskExecutions.length, 1);
            running.terminate();
            assert.deepEqual(events, ['start', 'open', 'close', 'end']);
            assert.deepEqual(s.taskExecutions, []);
        });
        f.start(f.doc, features);
        const shell = await f.take('taskApproval');
        assert.equal(shell.mode, 'shell');
        assert.ok(shell.args.at(-1).includes('hello world'));
        f.reply(shell, false);
        const pseudo = await f.take('taskApproval');
        assert.equal(pseudo.mode, 'custom');
        f.reply(pseudo, true);
        await f.take('message', x => x.text.includes('fixture output') && x.text.includes('exit code 7'));
        await f.take('ready');
    });
    test('native terminal lifecycle serializes operations and waits for close without reading output', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const w = v.window,
                states = [],
                dimensions = [];
            w.onDidChangeTerminalDimensions(e => {
                assert.equal(e.terminal, term);
                assert.deepEqual(e.terminal.dimensions, e.dimensions);
                dimensions.push(e.dimensions);
            });
            w.onDidOpenTerminal(t => states.push('open:' + t.name));
            w.onDidChangeTerminalState(t => states.push('interact:' + t.state.isInteractedWith));
            w.onDidChangeActiveTerminal(t => states.push('active:' + (t?.name || 'none')));
            w.onDidCloseTerminal(t => states.push('close:' + t.exitStatus.code));
            const closing = new Promise(r => w.onDidCloseTerminal(r));
            assert.throws(() => w.createTerminal({ env: { X: 'a' } }), /Environment/);
            assert.throws(() => w.createTerminal({ hideFromUser: true }), /Hidden/);
            const term = w.createTerminal({
                name: 'demo',
                cwd: v.workspace.workspaceFolders[0].uri,
                shellPath: 'fixture',
                shellArgs: ['-l']
            });
            term.show(true);
            term.sendText('hello', false);
            term.hide();
            assert.equal(await term.processId, 567);
            assert.equal(w.activeTerminal, term);
            assert.deepEqual(w.terminals, [term]);
            assert.equal(await closing, term);
            assert.deepEqual(dimensions, [
                { columns: 96, rows: 24 },
                { columns: 114, rows: 31 }
            ]);
            assert.equal(term.exitStatus.code, 9);
            assert.equal(term.exitStatus.reason, v.TerminalExitReason.Process);
            assert.deepEqual(w.terminals, []);
            assert.deepEqual(states, ['open:demo', 'active:demo', 'interact:true', 'active:none', 'close:9']);
            term.dispose();
        });
        f.start(f.doc, [...features, 'terminalState']);
        const open = await f.take('terminal');
        assert.equal(open.action, 'create');
        assert.equal(open.cwd, f.root);
        assert.equal(open.extension, 'fixture.check');
        assert.equal(open.shellPath, 'fixture');
        assert.deepEqual(open.shellArgs, ['-l']);
        f.reply(open, { pid: 567 });
        const show = await f.take('terminal');
        assert.equal(show.action, 'show');
        assert.equal(show.preserveFocus, true);
        f.reply(show, true);
        f.send({ op: 'terminalState', id: open.id, columns: 96, rows: 24 });
        f.send({ op: 'terminalState', id: open.id, columns: 96, rows: 24 });
        f.send({ op: 'terminalState', id: open.id, columns: 114, rows: 31 });
        const write = await f.take('terminal');
        assert.equal(write.action, 'send');
        assert.equal(write.text, 'hello');
        assert.equal(write.addNewLine, false);
        f.reply(write, true);
        const hide = await f.take('terminal');
        assert.equal(hide.action, 'hide');
        assert.equal(hide.id, open.id);
        f.reply(hide, true);
        f.send({ op: 'terminalClosed', id: open.id, exitCode: 9 });
        await f.take('ready');
        assert.equal(
            f.output.some(x => x.op === 'terminal'),
            false
        );
    });
    test('terminal events keep start and exit order even when a short-lived child stops at launch', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const trace = [];
            v.window.onDidOpenTerminal(t => trace.push('open ' + t.name));
            const closed = new Promise(resolve =>
                v.window.onDidCloseTerminal(t => {
                    trace.push('exit ' + t.exitStatus.code);
                    resolve();
                })
            );
            const terminal = v.window.createTerminal({ name: 'short' });
            await closed;
            assert.equal(await terminal.processId, 321);
            assert.deepEqual(trace, ['open short', 'exit 0']);
        });
        f.start(f.doc, features);
        const { id, key } = await f.take('terminal');
        f.send({ op: 'terminalClosed', id, exitCode: 0 });
        f.send({ op: 'reply', key, value: { pid: 321 } });
        await f.take('ready');
    });
    test('relative process tasks use the selected workspace folder before consent', async t => {
        const f = createFixture(t);
        const remote = path.join(f.root, 'second');
        const tools = path.join(remote, 'tools');
        fs.mkdirSync(tools, { recursive: true });
        f.extension(async (v, assert) => {
            const second = v.workspace.workspaceFolders[1];
            const task = new v.Task(
                { type: 'sample' },
                second,
                'dry run',
                'fixture',
                new v.ProcessExecution('fixture-tool', [], { cwd: 'tools' })
            );
            await assert.rejects(v.tasks.executeTask(task), v.CancellationError);
        });
        f.start(f.doc, [...features, 'workspaceFolders'], { folders: [{ path: f.root }, { path: remote }] });
        const request = await f.take('taskApproval');
        assert.equal(request.cwd, fs.realpathSync(tools));
        f.reply(request, false);
        await f.take('ready');
    });
    test('terminal profile activation, link dispatch and disposal, denied create does not queue input', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const w = v.window;
                w.registerTerminalProfileProvider('demo.profile', {
                    provideTerminalProfile() {
                        return new v.TerminalProfile({ name: 'custom-profile' });
                    }
                });
                const link = w.registerTerminalLinkProvider({
                    provideTerminalLinks(ctx) {
                        return [new v.TerminalLink(0, ctx.line.length, 'open')];
                    },
                    handleTerminalLink(link) {
                        return link.length;
                    }
                });
                const context = { line: 'test' };
                const [item] = await v.commands.executeCommand('oxide.executeTerminalLinkProvider', context);
                assert.equal(await v.commands.executeCommand('oxide.openTerminalLink', item), 4);
                link.dispose();
                assert.deepEqual(
                    await v.commands.executeCommand('oxide.executeTerminalLinkProvider', context),
                    []
                );
                v.commands.registerCommand('dispose-terminal', async () => {
                    const closed = new Promise(r => w.onDidCloseTerminal(r));
                    w.activeTerminal.dispose();
                    assert.equal((await closed).exitStatus.reason, v.TerminalExitReason.Extension);
                    const term = w.createTerminal('denied');
                    term.sendText('never');
                    assert.equal(await term.processId, undefined);
                    assert.equal(term.exitStatus.reason, v.TerminalExitReason.User);
                    await w.showInformationMessage('closed');
                });
            },
            {
                activationEvents: [],
                contributes: { terminal: { profiles: [{ id: 'demo.profile', title: 'custom profile' }] } }
            }
        );
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.terminal.profile.demo.profile' });
        const open = await f.take('terminal');
        assert.equal(open.name, 'custom-profile');
        f.reply(open, true);
        f.reply(await f.take('terminal', x => x.action === 'show'), true);
        f.send({ op: 'command', id: 'dispose-terminal' });
        f.reply(await f.take('terminal', x => x.action === 'dispose'), true);
        f.reply(await f.take('terminal', x => x.name === 'denied'), false);
        await f.take('message', x => x.text === 'closed');
        assert.equal(
            f.output.some(x => x.op === 'terminal'),
            false
        );
    });
    test('native Test Explorer discovers lazy groups, runs selections, clears output and rejects stale keys', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const controller = v.tests.createTestController('native', 'Native suite');
                const uri = v.window.activeTextEditor.document.uri;
                const suite = controller.createTestItem('group', 'Group', uri);
                suite.range = new v.Range(0, 2, 0, 5);
                suite.canResolveChildren = true;
                const fast = new v.TestTag('fast');
                const one = controller.createTestItem('one', 'First', uri);
                const two = controller.createTestItem('two', 'Second', uri);
                one.tags = [fast];
                one.description = 'Quick';
                controller.resolveHandler = item => {
                    if (!item) controller.items.add(suite);
                    else {
                        assert.equal(item, suite);
                        item.children.replace([one, two]);
                        item.canResolveChildren = false;
                    }
                };
                controller.refreshHandler = token => {
                    assert.equal(token.isCancellationRequested, false);
                    suite.label = 'After refresh';
                    suite.children.replace([controller.createTestItem('one', 'Replaced', uri)]);
                };
                const profile = controller.createRunProfile(
                    'Local tests',
                    v.TestRunProfileKind.Run,
                    request => {
                        assert.equal(request.profile, profile);
                        assert.deepEqual(request.include, [one, two]);
                        const run = controller.createTestRun(request, 'Native');
                        run.enqueued(one);
                        run.started(one);
                        run.passed(one, 2.5);
                        run.failed(two, v.TestMessage.diff('Mismatch', 'expected', 'received'), 14);
                        run.appendOutput('\x1b[32mchecked\x1b[0m\n', undefined, one);
                        run.end();
                    },
                    true
                );
                controller.createRunProfile(
                    'Fast tests',
                    v.TestRunProfileKind.Run,
                    () => {
                        throw new Error('ineligible');
                    },
                    false,
                    fast
                );
                v.commands.registerCommand('fixture.disposeTests', () => controller.dispose());
            },
            { activationEvents: ['onTest'] }
        );
        f.start(f.doc, ['testing']);
        await f.take('ready');
        assert.equal(
            f.output.some(x => x.op === 'testing'),
            false
        );
        const control = (action, params = {}) => f.send({ op: 'testControl', action, ...params });
        const take = (action, when = () => true) => f.take('testing', e => e.action === action && when(e));
        const first = async when =>
            (await take('snapshot', e => e.controllers[0] && when(e.controllers[0]))).controllers[0];
        control('watch', { visible: true });
        const suite = await first(c => c.items.length === 1 && !c.busy);
        assert.equal(suite.id, 'native');
        assert.equal(suite.extension, 'fixture.check');
        assert.equal(suite.canRefresh, true);
        assert.equal(suite.profiles[0].kind, 1);
        assert.equal(suite.profiles[0].isDefault, true);
        assert.equal(suite.profiles[1].tag, 'fast');
        const root = suite.items[0];
        assert.equal(root.canResolve, true);
        assert.equal(root.path, f.doc.path);
        assert.equal(root.line, 0);
        assert.equal(root.column, 2);
        assert.equal('parent' in root, false);
        const controller = suite.key;
        control('resolve', { controller, item: root.key });
        const ready = await first(c => c.items.length === 3 && !c.busy);
        const [, one, two] = ready.items;
        assert.equal(one.parent, root.key);
        assert.equal(two.parent, root.key);
        assert.equal(one.description, 'Quick');
        assert.deepEqual(one.tags, ['fast']);
        assert.deepEqual(two.tags, []);
        control('run', { controller, item: two.key, profile: suite.profiles[1].key });
        assert.match((await take('error')).text, /does not apply/);
        const profile = suite.profiles[0].key;
        control('run', { controller, items: [one.key, two.key, one.key], profile });
        const output = await take('output');
        assert.equal(output.controller, controller);
        assert.equal(output.text, 'First: checked\n');
        const done = await first(c => !c.running && c.items[2]?.status === 'Failed');
        assert.equal(done.items[1].status, 'Passed');
        assert.equal(done.items[1].duration, 2.5);
        assert.equal(done.items[2].duration, 14);
        assert.match(done.items[2].message, /Mismatch\nExpected expected\nActual received/);
        control('clear', { controller });
        await first(c => c.items.length === 3 && c.items.every(row => !('status' in row)));
        control('refresh', { controller });
        const after = await first(c => c.items[0]?.label === 'After refresh');
        assert.equal(after.items.length, 2);
        assert.notEqual(after.items[1].key, one.key);
        control('run', { controller, profile, item: one.key });
        assert.match((await take('error')).text, /Unknown test item/);
        f.send({ op: 'command', id: 'fixture.disposeTests' });
        await take('snapshot', e => e.controllers.length === 0);
        control('run', { controller, profile });
        assert.match((await take('error')).text, /no longer available/);
        control('watch', { visible: false });
    });
    test('native Test Explorer cancels a background run after the profile handler has returned', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const controller = v.tests.createTestController('slow', 'Asynchronous suite');
            const item = controller.createTestItem('a', 'Slow case');
            controller.items.add(item);
            controller.createRunProfile('Run', v.TestRunProfileKind.Run, (request, token) => {
                assert.equal(request.include[0], item);
                const run = controller.createTestRun(request);
                run.started(item);
                token.onCancellationRequested(() => {
                    run.appendOutput('stopped\n');
                    run.skipped(item);
                    run.end();
                });
            });
            v.commands.registerCommand('fixture.hidden', () => {
                item.label = 'Updated when hidden';
                v.window.showInformationMessage('changed');
            });
        });
        f.start(f.doc, ['testing']);
        await f.take('ready');
        const send = (action, fields) => f.send({ op: 'testControl', action, ...fields });
        const row = async check =>
            (await f.take('testing', e => e.action === 'snapshot' && e.controllers[0] && check(e.controllers[0])))
                .controllers[0];
        send('watch', { visible: true });
        const c = await row(c => c.items.length);
        send('run', { controller: c.key, profile: c.profiles[0].key, item: c.items[0].key });
        await row(c => c.running && c.items[0].status === 'Running');
        send('cancel', { controller: c.key });
        assert.equal((await f.take('testing', e => e.action === 'output')).text, 'stopped\n');
        await row(c => !c.running && c.items[0].status === 'Skipped');
        send('watch', { visible: false });
        f.send({ op: 'command', id: 'fixture.hidden' });
        await f.take('message', e => e.text === 'changed');
        await new Promise(resolve => setTimeout(resolve, 130));
        assert.equal(
            f.output.some(e => e.op === 'testing' && e.action === 'snapshot'),
            false
        );
        send('watch', { visible: true });
        const restored = await row(c => c.items[0].label === 'Updated when hidden');
        assert.equal(restored.items[0].key, c.items[0].key);
    });
    test('native Test Explorer bounds large provider snapshots without dropping the truncation signal', async t => {
        const f = createFixture(t);
        f.extension(
            async v => {
                const c = v.tests.createTestController('large', 'Large suite');
                for (let i = 0; i < 8500; i++) c.items.add(c.createTestItem(String(i), 'row ' + i));
            },
            { activationEvents: ['onTest'] }
        );
        f.start(f.doc, ['testing']);
        await f.take('ready');
        f.send({ op: 'testControl', action: 'watch', visible: true });
        const result = await f.take('testing', e => e.action === 'snapshot' && e.truncated);
        assert.equal(result.controllers[0].items.length, 8192);
        assert.ok(Buffer.byteLength(JSON.stringify(result)) < 3 * 1024 * 1024);
    });
    test('test discovery, ownership and execution profiles report structured failures, output and coverage details', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const c = v.tests.createTestController('spec', 'Suite'),
                    other = v.tests.createTestController('other', 'Other');
                const group = c.createTestItem('group', 'Group');
                const test = c.createTestItem('sample', 'Sample');
                const tag = new v.TestTag('fast');
                test.tags = [tag];
                assert.throws(() => other.items.add(test), /another controller/);
                other.dispose();
                group.canResolveChildren = true;
                c.resolveHandler = item => {
                    if (!item) c.items.replace([group]);
                    else {
                        item.children.add(test);
                        assert.equal(test.parent, item);
                        assert.throws(() => test.children.add(group), /inside itself/);
                        assert.deepEqual(
                            [...item.children].map(([id]) => id),
                            ['sample']
                        );
                    }
                };
                const position = new v.Position(0, 2);
                const uri = v.window.activeTextEditor.document.uri;
                const details = [
                    new v.StatementCoverage(true, position, [new v.BranchCoverage(false, position)]),
                    new v.StatementCoverage(0, new v.Range(1, 0, 1, 3)),
                    new v.DeclarationCoverage('declaration', true, position)
                ];
                const profile = c.createRunProfile(
                    'Local fixture',
                    v.TestRunProfileKind.Coverage,
                    async (request, token) => {
                        assert.equal(request.include[0], test);
                        assert.equal(request.profile, profile);
                        const run = c.createTestRun(request, 'Example');
                        assert.equal(run.token, token);
                        run.enqueued(test);
                        run.started(test);
                        const failure = v.TestMessage.diff('Mismatch', 'expected', 'received');
                        failure.stackTrace = [new v.TestMessageStackFrame('sample', uri, position)];
                        run.failed(test, failure, 8);
                        run.appendOutput('details');
                        const coverage = v.FileCoverage.fromDetails(uri, details);
                        assert.equal(coverage.statementCoverage.covered, 1);
                        assert.equal(coverage.statementCoverage.total, 2);
                        assert.equal(coverage.branchCoverage.covered, 0);
                        assert.equal(coverage.declarationCoverage.covered, 1);
                        run.addCoverage(coverage);
                        run.end();
                        assert.throws(() => run.passed(test), /ended/);
                    },
                    false,
                    tag
                );
                let change;
                profile.onDidChangeDefault(v => {
                    change = v;
                });
                profile.isDefault = true;
                assert.equal(change, true);
                profile.loadDetailedCoverage = async () => details;
            },
            { activationEvents: ['onTest'] }
        );
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.testing.open' });
        f.reply(await f.take('prompt', r => r.title === 'Suite'), 0);
        f.reply(await f.take('prompt', r => r.title === 'Group'), 0);
        const choose = await f.take('prompt');
        assert.equal(choose.items[1].label, 'Local fixture');
        f.reply(choose, 1);
        await f.take('message', r => r.text.includes('1 failed'));
        f.send({ op: 'command', id: 'testing.showMostRecentOutput' });
        const results = await f.take('prompt');
        assert.equal(results.items[0].detail, 'Mismatch');
        assert.equal(results.items[1].description, '1/2 statements');
        assert.equal(results.items[2].label, 'Test Output');
        f.reply(results, 0);
        await f.take('message', r => r.text.includes('Actual received'));
        f.send({ op: 'command', id: 'testing.showMostRecentOutput' });
        f.reply(await f.take('prompt'), 1);
        const details = await f.take('prompt');
        assert.equal(details.items[1].description, 'Not covered');
        f.reply(details, 1);
        assert.equal((await f.take('select')).anchor, 7);
    });
    test('test profile cancellation delivers a real token while work is pending', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const c = v.tests.createTestController('slow', 'Long-running tests');
            const test = c.createTestItem('id', 'Check');
            c.items.add(test);
            c.createRunProfile(
                'Run',
                v.TestRunProfileKind.Run,
                async (request, token) => {
                    const run = c.createTestRun(request, 'Slow');
                    run.started(test);
                    const pending = new Promise(resolve => token.onCancellationRequested(resolve));
                    await v.window.showInformationMessage('started');
                    await pending;
                    assert.equal(run.token.isCancellationRequested, true);
                    run.skipped(test);
                    run.end();
                },
                true
            );
        });
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'testing.runAll' });
        f.reply(await f.take('prompt'), 1);
        await f.take('message', r => r.text === 'started');
        f.send({ op: 'command', id: 'testing.cancelRun' });
        await f.take('message', r => r.text.includes('1 skipped'));
    });
    test('extension pseudoterminal shell events parse split OSC markers and gate command input', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const w = v.window,
                write = new v.EventEmitter(),
                close = new v.EventEmitter();
            const observed = [];
            const ready = new Promise(r => w.onDidChangeTerminalShellIntegration(r));
            w.onDidStartTerminalShellExecution(e => observed.push(e.execution));
            const finished = new Promise(r => w.onDidEndTerminalShellExecution(r));
            const terminal = w.createTerminal({
                name: 'Owned PTY',
                pty: {
                    onDidWrite: write.event,
                    onDidClose: close.event,
                    open() {
                        write.fire('\x1b]6');
                        write.fire('33;A\x07');
                    },
                    handleInput(text) {
                        assert.equal(text, 'test\r');
                        write.fire('\x1b]633;E;test\x07\x1b]633;C\x07out');
                        write.fire('put\n\x1b]');
                        write.fire('633;D;0\x1b\\');
                    },
                    close() {
                        close.fire(0);
                    }
                }
            });
            const start = await ready;
            assert.equal(start.terminal, terminal);
            assert.equal(terminal.shellIntegration, start.shellIntegration);
            const execution = terminal.shellIntegration.executeCommand('test');
            assert.equal(execution.commandLine.value, 'test');
            let output = '';
            for await (const text of execution.read()) output += text;
            const end = await finished;
            assert.equal(end.exitCode, 0);
            assert.equal(output, 'output\n');
            assert.equal(observed[0], execution);
            terminal.dispose();
        });
        f.start(f.doc, features);
        const approval = await f.take('taskApproval');
        assert.equal(approval.mode, 'custom');
        assert.deepEqual(approval.args, ['test']);
        f.reply(approval, true);
        await f.take('ready');
    });
};
