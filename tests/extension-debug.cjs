'use strict';
const assert = require('node:assert/strict');
const { test } = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const features = ['tabs', 'document', 'workspaceEdits', 'editAck', 'taskApproval'];

module.exports = createFixture => {
    test('inline Debug Adapter Protocol initialization, breakpoints, stack, variable requests and disconnect', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const d = v.debug,
                w = v.workspace,
                go = (...args) => v.commands.executeCommand(...args);
            const doc = v.window.activeTextEditor.document;
            const source = new v.SourceBreakpoint(new v.Location(doc.uri, new v.Position(0, 2)), true, 'x>0');
            const fn = new v.FunctionBreakpoint('sample');
            const events = [],
                traffic = [];
            d.onDidChangeBreakpoints(e => events.push(e.added.length ? 'added' : 'removed'));
            d.onDidStartDebugSession(s => events.push('start:' + s.name));
            d.onDidChangeActiveDebugSession(s => events.push('active:' + (s?.name || 'none')));
            d.onDidReceiveDebugSessionCustomEvent(e => events.push('event:' + e.event));
            d.onDidTerminateDebugSession(s => events.push('end:' + s.name));
            d.addBreakpoints([source, fn]);
            assert.equal(d.breakpoints.length, 2);
            d.registerDebugConfigurationProvider('fixture', {
                resolveDebugConfiguration(folder, config) {
                    config.custom = 42;
                    return config;
                },
                resolveDebugConfigurationWithSubstitutedVariables(folder, config) {
                    assert.equal(config.program, doc.fileName);
                    return config;
                }
            });
            d.registerDebugAdapterTrackerFactory('*', {
                createDebugAdapterTracker(session) {
                    return {
                        onWillStartSession() {
                            traffic.push('start');
                        },
                        onWillReceiveMessage(msg) {
                            traffic.push(msg.command);
                        },
                        onWillStopSession() {
                            traffic.push('stop');
                        },
                        onExit() {
                            traffic.push('exit');
                        }
                    };
                }
            });
            const messages = new v.EventEmitter();
            let created = 0;
            d.registerDebugAdapterDescriptorFactory('fixture', {
                createDebugAdapterDescriptor(session, executable) {
                    assert.equal(executable, undefined);
                    assert.equal(session.configuration.custom, 42);
                    created++;
                    return new v.DebugAdapterInlineImplementation({
                        onDidSendMessage: messages.event,
                        handleMessage(msg) {
                            let body;
                            switch (msg.command) {
                                case 'initialize':
                                    assert.equal(msg.arguments.supportsRunInTerminalRequest, false);
                                    body = {
                                        supportsFunctionBreakpoints: true,
                                        supportsConfigurationDoneRequest: true
                                    };
                                    break;
                                case 'launch':
                                    messages.fire({ type: 'event', event: 'initialized' });
                                    break;
                                case 'setBreakpoints':
                                    if (msg.arguments.breakpoints.length) {
                                        assert.equal(msg.arguments.breakpoints[0].line, 1);
                                        assert.equal(msg.arguments.breakpoints[0].column, 3);
                                        assert.equal(msg.arguments.breakpoints[0].condition, 'x>0');
                                    }
                                    body = { breakpoints: [{ id: 2, verified: true }] };
                                    break;
                                case 'setFunctionBreakpoints':
                                    body = { breakpoints: [{ id: 3, verified: true }] };
                                    break;
                                case 'source':
                                    body = { content: 'virtual source' };
                                    break;
                                case 'stackTrace':
                                    body = {
                                        stackFrames: [
                                            {
                                                name: 'foo',
                                                id: 19,
                                                line: 1,
                                                column: 3,
                                                source: { name: 'abc', path: doc.fileName }
                                            }
                                        ]
                                    };
                                    break;
                                case 'scopes':
                                    body = { scopes: [{ name: 'Locals', variablesReference: 11 }] };
                                    break;
                                case 'variables':
                                    body = { variables: [{ name: 'x', value: '7', variablesReference: 0 }] };
                                    break;
                                case 'evaluate':
                                    assert.equal(msg.arguments.context, 'repl');
                                    assert.equal(msg.arguments.frameId, 19);
                                    assert.equal(msg.arguments.expression, 'x');
                                    body = { result: '7', variablesReference: 0 };
                                    break;
                                case 'check':
                                    body = { arg: msg.arguments.x };
                                    break;
                            }
                            messages.fire({
                                type: 'response',
                                request_seq: msg.seq,
                                command: msg.command,
                                success: true,
                                body
                            });
                        },
                        dispose() {
                            messages.dispose();
                        }
                    });
                }
            });
            const folder = w.workspaceFolders[0];
            assert.equal(await d.startDebugging(folder, 'Example'), false);
            assert.equal(created, 0);
            assert.equal(await d.startDebugging(folder, 'Example'), true);
            assert.equal(created, 1);
            const session = d.activeDebugSession;
            assert.deepEqual(traffic, [
                'start',
                'initialize',
                'launch',
                'setBreakpoints',
                'setFunctionBreakpoints',
                'configurationDone'
            ]);
            assert.equal((await session.getDebugProtocolBreakpoint(source)).id, 2);
            assert.deepEqual(await session.customRequest('check', { x: 42 }), { arg: 42 });
            const uri = d.asDebugSourceUri({ sourceReference: 1, name: 'code' });
            assert.equal((await w.openTextDocument(uri)).getText(), 'virtual source');
            messages.fire({ type: 'event', event: 'stopped', body: { threadId: 3 } });
            assert.equal(d.activeStackItem.threadId, 3);
            await go('oxide.debug.stack');
            assert.equal(d.activeStackItem.frameId, 19);
            await go('oxide.debug.variables');
            messages.fire({ type: 'event', event: 'continued' });
            assert.equal(d.activeStackItem, undefined);
            messages.fire({ type: 'event', event: 'fixture' });
            d.removeBreakpoints([source, fn]);
            await d.stopDebugging(session);
            assert.equal(d.activeDebugSession, undefined);
            assert.ok(traffic.includes('stop') && traffic.includes('exit'));
            assert.deepEqual(events, [
                'added',
                'active:Example',
                'start:Example',
                'event:fixture',
                'removed',
                'active:none',
                'end:Example'
            ]);
        });
        fs.mkdirSync(path.join(f.root, '.vscode'));
        const config = { name: 'Example', request: 'launch', type: 'fixture', program: '$' + '{file}' };
        fs.writeFileSync(
            path.join(f.root, '.vscode', 'launch.json'),
            '// fixture\n' + JSON.stringify({ configurations: [config] })
        );
        f.start(f.doc, [...features, 'output']);
        const deny = await f.take('taskApproval');
        assert.equal(deny.extension, 'fixture.check');
        assert.equal(deny.mode, 'custom');
        assert.equal(JSON.parse(deny.args[0]).program, f.doc.path);
        f.reply(deny, false);
        f.reply(await f.take('taskApproval'), true);
        f.reply(await f.take('prompt', e => e.title === 'Debug Call Stack'), 0);
        assert.equal((await f.take('select')).head, 2);
        const scopes = await f.take('prompt', e => e.title === 'Debug Variables');
        const { id } = await f.take('output', e => e.action === 'add' && e.debug);
        const { session } = await f.take('output', e => e.action === 'session');
        f.send({ op: 'outputControl', action: 'watch', id });
        await f.take('output', e => e.action === 'reset');
        f.send({ op: 'outputControl', action: 'evaluate', id, session: 'stale', expression: 'ignored' });
        f.send({ op: 'outputControl', action: 'evaluate', id, session, expression: 'x' });
        const line = await f.take('output', e => e.action === 'append');
        assert.equal(line.text, '> x\n7\n');
        f.reply(scopes, 0);
        f.reply(await f.take('prompt', e => e.title === 'Debug Variables'), 0);
        await f.take('message', e => e.text === '7');
        await f.take('ready');
    });
    // Executed by the isolated test only after validating both approval messages.
    // No shell, external program, network access, user project or real debuggee.
    function fixtureAdapter() {
        const fs = require('node:fs');
        fs.writeFileSync('adapter.started', 'yes');
        let input = Buffer.alloc(0);
        function write(value) {
            const bytes = Buffer.from(JSON.stringify(value));
            process.stdout.write('Content-Length: ' + bytes.length + '\r\n\r\n');
            process.stdout.write(bytes);
        }
        process.stdin.on('data', chunk => {
            input = Buffer.concat([input, chunk]);
            for (;;) {
                const header = input.indexOf('\r\n\r\n');
                if (header < 0) return;
                const size = +input.slice(0, header).toString().split(':')[1];
                if (input.length < header + 4 + size) return;
                const msg = JSON.parse(input.subarray(header + 4, header + 4 + size).toString('utf8'));
                input = input.subarray(header + 4 + size);
                if (msg.command === 'launch') write({ type: 'event', event: 'initialized' });
                const body = msg.command === 'echo' ? { text: msg.arguments.value } : {};
                write({ type: 'response', request_seq: msg.seq, success: true, body });
            }
        });
    }
    test('local stdio debug adapter never starts until its exact process and configuration are both approved', async t => {
        const f = createFixture(t);
        const program = path.join(f.root, 'mock.cjs'),
            started = path.join(f.root, 'adapter.started');
        fs.writeFileSync(program, '(' + fixtureAdapter.toString() + ')();');
        f.extension(async (v, assert, ctx, path) => {
            const d = v.debug,
                w = v.workspace;
            d.registerDebugAdapterDescriptorFactory('stdio', {
                createDebugAdapterDescriptor() {
                    return new v.DebugAdapterExecutable(process.execPath, [path.join(w.rootPath, 'mock.cjs')]);
                }
            });
            const config = { type: 'stdio', request: 'launch', name: 'Sample' };
            assert.equal(await d.startDebugging(undefined, config), false);
            assert.equal(await d.startDebugging(undefined, config), true);
            assert.deepEqual(await d.activeDebugSession.customRequest('echo', { value: 'test 🧪' }), {
                text: 'test 🧪'
            });
            await d.stopDebugging();
        });
        f.start(f.doc, features);
        for (const allow of [false, true]) {
            const configuration = await f.take('taskApproval');
            assert.equal(configuration.mode, 'custom');
            assert.equal(JSON.parse(configuration.args[0]).type, 'stdio');
            f.reply(configuration, true);
            const processRequest = await f.take('taskApproval');
            assert.equal(processRequest.mode, 'process');
            assert.equal(processRequest.program, process.execPath);
            assert.deepEqual(processRequest.args, [program]);
            assert.equal(processRequest.cwd, f.root);
            assert.equal(fs.existsSync(started), false);
            f.reply(processRequest, allow);
        }
        await f.take('ready');
        assert.equal(fs.readFileSync(started, 'utf8'), 'yes');
    });
    test('source control input, resource groups, quick-diff providers and explicit actions', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const source = v.scm.createSourceControl('fixture', 'Changes', v.workspace.workspaceFolders[0].uri);
            assert.equal(v.scm.inputBox, source.inputBox);
            const uri = v.window.activeTextEditor.document.uri;
            const group = source.createResourceGroup('changed', 'Modified');
            group.resourceStates = [
                {
                    resourceUri: uri,
                    decorations: { tooltip: 'Working copy' },
                    command: { command: 'show', title: 'Show', arguments: [uri] }
                }
            ];
            source.inputBox.placeholder = 'Message';
            source.acceptInputCommand = { title: 'Use Message', command: 'commit' };
            source.quickDiffProvider = { provideOriginalResource: u => u.with({ scheme: 'mock' }) };
            const original = await v.commands.executeCommand('oxide.scm.originalResource', uri);
            assert.equal(original.scheme, 'mock');
            v.commands.registerCommand('commit', () => v.window.showInformationMessage(source.inputBox.value));
            v.commands.registerCommand('show', async u => {
                assert.equal(u, uri);
                group.dispose();
                source.dispose();
                await v.window.showInformationMessage('resource');
            });
        });
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.scm.open' });
        f.reply(await f.take('prompt'), 0);
        f.reply(await f.take('prompt', x => x.kind === 'input'), 'message');
        f.reply(await f.take('prompt'), 1);
        await f.take('message', x => x.text === 'message');
        f.send({ op: 'command', id: 'oxide.scm.open' });
        const rows = await f.take('prompt');
        assert.equal(rows.items[2].detail, 'Working copy');
        f.reply(rows, 2);
        await f.take('message', x => x.text === 'resource');
    });
    test('comment controllers offer selection and file ranges, contextual replies, reactions and edits', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const controller = v.comments.createCommentController('review', 'Review');
                assert.throws(() => v.comments.createCommentController('review', 'Duplicate'));
                const range = new v.Range(0, 0, 1, 1);
                controller.options = { prompt: 'Review changes', placeHolder: 'Add feedback' };
                controller.commentingRangeProvider = {
                    provideCommentingRanges(doc, token) {
                        assert.equal(doc, v.window.activeTextEditor.document);
                        assert.equal(token.isCancellationRequested, false);
                        return { ranges: [range], enableFileComments: true };
                    }
                };
                const reaction = { label: 'Helpful', iconPath: 'heart', count: 1, authorHasReacted: false };
                const comment = {
                    author: { name: 'Reviewer' },
                    body: new v.MarkdownString('Check this'),
                    contextValue: 'note',
                    mode: v.CommentMode.Preview,
                    reactions: [reaction]
                };
                const thread = controller.createCommentThread(v.window.activeTextEditor.document.uri, range, [
                    comment
                ]);
                thread.contextValue = 'issue';
                thread.label = 'Review line';
                thread.state = v.CommentThreadState.Resolved;
                controller.reactionHandler = async (c, r) => {
                    assert.equal(c, comment);
                    assert.equal(r, reaction);
                    c.mode = v.CommentMode.Editing;
                    await v.window.showInformationMessage('reacted');
                };
                v.commands.registerCommand('review.edit', async (c, a) => {
                    assert.equal(c, comment);
                    assert.equal(a, thread);
                    assert.ok(c.body instanceof v.MarkdownString);
                    assert.equal(c.body.value, 'Edited note');
                    thread.dispose();
                    await v.window.showInformationMessage('updated');
                });
                v.commands.registerCommand('review.post', async ({ thread: created, text }) => {
                    assert.equal(text, 'Feedback');
                    assert.equal(created.comments.length, 0);
                    assert.equal(created.range, v.window.activeTextEditor.selection);
                    assert.equal(created.collapsibleState, v.CommentThreadCollapsibleState.Expanded);
                    created.comments = [{ author: { name: 'Me' }, body: text, mode: v.CommentMode.Preview }];
                    controller.dispose();
                    assert.throws(() => controller.createCommentThread(created.uri, range, []));
                    await v.window.showInformationMessage('posted');
                });
            },
            {
                contributes: {
                    commands: [
                        { command: 'review.post', title: 'Submit' },
                        { command: 'review.edit', title: 'Save' }
                    ],
                    menus: {
                        'comments/commentThread/context': [
                            {
                                command: 'review.post',
                                when: 'commentController == review && commentThreadIsEmpty && !commentIsEmpty'
                            }
                        ],
                        'comments/comment/context': [
                            { command: 'review.edit', when: 'comment == note && commentThread == issue' }
                        ]
                    }
                }
            }
        );
        f.start(f.doc, features);
        await f.take('ready');
        for (const edit of [false, true]) {
            f.send({ op: 'command', id: 'workbench.panel.comments.focus' });
            const threads = await f.take('prompt');
            assert.match(threads.items[0].description, /Resolved/);
            assert.equal(threads.items[0].detail, 'Check this');
            f.reply(threads, 0);
            const row = await f.take('prompt');
            const index = row.items.findIndex(r => r.label === 'Reviewer');
            assert.ok(index >= 0);
            f.reply(row, index);
            if (edit) f.reply(await f.take('prompt', x => x.kind === 'input'), 'Edited note');
            const opts = await f.take('prompt');
            assert.equal(opts.items[0].label, edit ? 'Save' : 'Helpful');
            f.reply(opts, 0);
            await f.take('message', x => x.text === (edit ? 'updated' : 'reacted'));
        }
        f.send({ op: 'command', id: 'workbench.action.addComment' });
        const choices = await f.take('prompt');
        assert.deepEqual(
            choices.items.map(i => i.description),
            ['Selection', 'File']
        );
        f.reply(choices, 0);
        f.reply(await f.take('prompt', x => x.kind === 'input' && x.title === 'Review changes'), 'Feedback');
        const approval = await f.take('prompt');
        assert.equal(approval.items[0].label, 'Submit');
        f.reply(approval, 0);
        await f.take('message', x => x.text === 'posted');
    });
};
