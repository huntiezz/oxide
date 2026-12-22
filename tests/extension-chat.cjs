'use strict';
const assert = require('node:assert/strict');
const { test } = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const features = ['tabs', 'document', 'workspaceEdits', 'editAck', 'external', 'chat'];

module.exports = createFixture => {
    test('reviewed extension text changes require consent, keep UTF-16 identity and reject stale edits', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const doc = v.window.activeTextEditor.document;
            v.chat.createChatParticipant('fixture.edit', async (req, context, stream) => {
                assert.equal(typeof stream.textEdit, 'function');
                const range = new v.Range(0, req.prompt === 'split' ? 1 : 2, 0, 5);
                const change = v.TextEdit.replace(range, 'ONE');
                stream.textEdit(doc.uri, change);
                change.newText = 'changed after sending';
                stream.push(new v.ChatResponseTextEditPart(doc.uri, true));
            });
            v.commands.registerCommand('fixture.seal', async () => {
                await v.commands.executeCommand('_chat.editSessions.accept', [doc.uri]);
                assert.equal(await v.commands.executeCommand('_aiEdits.hasAiContributions', [doc.uri]), false);
                v.window.showInformationMessage('sealed');
            });
        });
        f.start(f.doc, [...features, 'messageActions']);
        await f.take('ready');
        const command = (id, ...args) => f.send({ op: 'command', id, args });
        async function ask(input) {
            command('oxide.chat.ask', input, 'fixture.edit');
            f.reply(await f.take('prompt'), 1);
            return (await f.take('chatResult', x => x.done && x.role === 'assistant')).text;
        }
        async function review() {
            command('oxide.chat.review');
            const request = await f.take('messageAction');
            assert.equal(request.modal, true);
            assert.equal(request.extension, 'fixture.check');
            assert.match(request.detail, /Line 1, column 3/);
            assert.match(request.detail, /− "one"\n\+ "ONE"/);
            assert.ok(!request.detail.includes('changed after sending'));
            return request;
        }
        assert.match(await ask('split'), /invalid edit range/);
        assert.match(await ask('review'), /ready/);
        command('fixture.seal');
        await f.take('message', x => x.text === 'sealed');
        f.reply(await review(), 2);
        const stale = await review();
        f.send({ op: 'sync', document: { ...f.doc, text: f.doc.text + '!', version: 4 } });
        f.reply(stale, 0);
        await f.take('message', x => x.text.includes('document changed'));
        assert.ok(!f.output.some(m => m.op === 'edit' || m.op === 'workspaceEdits'));
        assert.match(await ask('discard'), /ready/);
        f.reply(await review(), 1);
        assert.match(await ask('approve'), /ready/);
        f.reply(await review(), 0);
        const edit = await f.take('edit');
        assert.equal(edit.version, 4);
        assert.deepEqual(edit.edits, [{ start: 2, end: 5, text: 'ONE' }]);
        f.send({ op: 'sync', document: { ...f.doc, text: f.doc.text.replace('one', 'ONE') + '!', version: 5 } });
        f.reply(edit, true);
        await f.take('commands', m => m.commands.some(c => c.id === 'oxide.chat.editedFiles'));
        for (let i = f.output.length - 1; i >= 0; i--) if (f.output[i].op === 'commands') f.output.splice(i, 1);
        command('fixture.seal');
        await f.take('message', x => x.text === 'sealed');
        const changed = await f.take(
            'commands',
            m =>
                m.commands.some(c => c.id === 'oxide.chat.actions') &&
                !m.commands.some(c => c.id === 'oxide.chat.editedFiles')
        );
        assert.ok(changed);
        assert.ok(!f.output.some(m => ['edit', 'workspaceEdits', 'save', 'file'].includes(m.op)));
    });
    test('model enumeration, explicit approval, dual response streams and provider lifecycle', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert, ctx) => {
            const lm = v.lm,
                changes = new v.EventEmitter();
            let updates = 0,
                requestCount = 0,
                permissions = [];
            lm.onDidChangeChatModels(() => updates++);
            const provider = lm.registerLanguageModelChatProvider('demo', {
                onDidChangeLanguageModelChatInformation: changes.event,
                provideLanguageModelChatInformation(options) {
                    assert.ok(options.silent);
                    return [
                        {
                            id: 'unit',
                            name: 'Unit Test Model',
                            family: 'local',
                            version: '1',
                            maxInputTokens: 100,
                            maxOutputTokens: 50
                        }
                    ];
                },
                async provideTokenCount(_, text) {
                    return text.length;
                },
                async provideLanguageModelChatResponse(info, messages, options, progress, token) {
                    assert.equal(info.id, 'unit');
                    assert.equal(token.isCancellationRequested, false);
                    assert.equal(options.toolMode, v.LanguageModelChatToolMode.Auto);
                    assert.equal(messages[0].role, v.LanguageModelChatMessageRole.User);
                    requestCount++;
                    progress.report(new v.LanguageModelTextPart('Hello'));
                    progress.report(new v.LanguageModelToolCallPart('id', 'noop', {}));
                    await new Promise(resolve => setTimeout(resolve, 10));
                    progress.report(new v.LanguageModelTextPart(' world'));
                    progress.report(v.LanguageModelDataPart.json({ foo: 'bar' }));
                }
            });
            changes.fire();
            assert.equal(updates, 2);
            const [model] = await lm.selectChatModels({ vendor: 'demo', family: 'local' });
            assert.deepEqual(await lm.selectChatModels({ vendor: 'other' }), []);
            const access = ctx.languageModelAccessInformation;
            access.onDidChange(() => permissions.push(access.canSendRequest(model)));
            const messages = [v.LanguageModelChatMessage.User('input')];
            await assert.rejects(model.sendRequest(messages), { code: 'NoPermissions' });
            assert.equal(requestCount, 0);
            const result = await model.sendRequest(messages);
            const text = [],
                parts = [];
            await Promise.all([
                (async () => {
                    for await (const chunk of result.text) text.push(chunk);
                })(),
                (async () => {
                    for await (const part of result.stream) parts.push(part);
                })()
            ]);
            assert.deepEqual(text, ['Hello', ' world']);
            assert.deepEqual(permissions, [true, undefined]);
            assert.equal(parts[1].name, 'noop');
            assert.equal(JSON.parse(new TextDecoder().decode(parts[3].data)).foo, 'bar');
            assert.equal(await model.countTokens('hello'), 5);
            provider.dispose();
            await assert.rejects(model.sendRequest(messages), { code: 'NotFound' });
            assert.equal(updates, 3);
        });
        f.start(f.doc, features);
        const deny = await f.take('prompt');
        assert.match(deny.title, /Unit Test Model/);
        assert.equal(deny.items[1].description, 'fixture.check');
        f.reply(deny, 0);
        f.reply(await f.take('prompt'), 1);
        f.reply(await f.take('prompt'), 1);
        await f.take('ready');
    });
    test('chat participants stream native messages, remember local turns, handle feedback and cancel work', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                const p = v.chat.createChatParticipant('fixture.ask', async (request, context, stream, token) => {
                    if (request.prompt === 'wait') {
                        assert.equal(context.history.length, 2);
                        assert.ok(context.history[0] instanceof v.ChatRequestTurn);
                        assert.ok(context.history[1] instanceof v.ChatResponseTurn);
                        stream.markdown('pending');
                        await new Promise(resolve => token.onCancellationRequested(resolve));
                        return {};
                    }
                    assert.equal(request.prompt, 'test');
                    stream.markdown('first');
                    await new Promise(resolve => setTimeout(resolve, 100));
                    stream.push(new v.ChatResponseMarkdownPart(' second'));
                    stream.button({ command: 'action', title: 'Example' });
                    return { metadata: { ok: true } };
                });
                p.onDidReceiveFeedback(event => {
                    assert.equal(event.kind, v.ChatResultFeedbackKind.Helpful);
                    assert.equal(event.result.metadata.ok, true);
                    v.window.showInformationMessage('feedback');
                });
            },
            { activationEvents: [], contributes: { chatParticipants: [{ id: 'fixture.ask', name: 'Fixture' }] } }
        );
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.chat.ask', args: ['test'] });
        f.reply(await f.take('prompt'), 1);
        const user = await f.take('chatResult');
        assert.equal(user.role, 'user');
        assert.equal(user.text, 'test');
        const first = await f.take('chatResult', x => !x.done);
        assert.equal(first.text, 'first');
        const done = await f.take('chatResult', x => x.done);
        assert.equal(done.turn, user.turn);
        assert.equal(done.text, 'first second');
        assert.equal(done.extension, 'fixture.check');
        f.send({ op: 'command', id: 'oxide.chat.actions' });
        const actions = await f.take('prompt');
        f.reply(
            actions,
            actions.items.findIndex(r => r.label === 'Helpful')
        );
        await f.take('message', x => x.text === 'feedback');
        f.send({ op: 'command', id: 'oxide.chat.ask', args: ['wait'] });
        f.reply(await f.take('prompt'), 1);
        await f.take('chatResult', x => x.text === 'pending' && !x.done);
        f.send({ op: 'command', id: 'oxide.chat.cancel' });
        await f.take('chatResult', x => x.text === 'pending' && x.done);
    });
    test('language model tool invocation needs per-use approval, MCP catalog omits arguments and credentials', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                let calls = 0;
                v.lm.registerTool('echo', {
                    prepareInvocation() {
                        return { confirmationMessages: { title: 'Repeat input?', message: 'Local fixture' } };
                    },
                    invoke(options) {
                        calls++;
                        return new v.LanguageModelToolResult([new v.LanguageModelTextPart(options.input.text)]);
                    }
                });
                const tool = v.lm.tools.find(t => t.name === 'echo');
                assert.equal(tool.description, 'Echo Text');
                const options = { input: { text: 'sample' } };
                await assert.rejects(v.lm.invokeTool('echo', options), { code: 'NoPermissions' });
                assert.equal(calls, 0);
                assert.equal((await v.lm.invokeTool('echo', options)).content[0].value, 'sample');
                assert.equal(calls, 1);
                v.lm.registerMcpServerDefinitionProvider('catalog', {
                    provideMcpServerDefinitions() {
                        return [
                            new v.McpStdioServerDefinition('Local', 'never-run', [], { PRIVATE: 'example' }),
                            new v.McpHttpServerDefinition('Remote', v.Uri.parse('https://example.invalid'), {
                                PRIVATE: 'example'
                            })
                        ];
                    }
                });
            },
            { contributes: { languageModelTools: [{ name: 'echo', modelDescription: 'Echo Text' }] } }
        );
        f.start(f.doc, features);
        f.reply(await f.take('prompt'), 0);
        f.reply(await f.take('prompt'), 1);
        f.reply(await f.take('prompt', e => e.title === 'Repeat input?'), 1);
        await f.take('ready');
        f.send({ op: 'command', id: 'oxide.mcp.catalog' });
        const list = await f.take('prompt');
        assert.deepEqual(
            list.items.map(x => x.label),
            ['Local', 'Remote']
        );
        assert.ok(!JSON.stringify(list).includes('PRIVATE'));
        f.reply(list, null);
    });
    test('in-app URI handling, optional HTTPS approval and per-extension localization', async t => {
        const f = createFixture(t);
        f.extension(
            async (v, assert) => {
                assert.equal(v.l10n.t('Hello {0}', 'there'), 'Welcome there');
                assert.equal(v.l10n.t({ message: 'Word', comment: ['context'] }), 'Translated');
                assert.equal(v.l10n.uri.scheme, 'file');
                assert.equal(v.l10n.bundle['Word/context'], 'Translated');
                const seen = [];
                v.window.registerUriHandler({
                    handleUri(uri) {
                        seen.push(uri.path);
                    }
                });
                const internal = v.Uri.parse('oxide://fixture.check/hello');
                assert.equal(await v.env.asExternalUri(internal), internal);
                assert.equal(await v.env.openExternal(internal), true);
                assert.deepEqual(seen, ['/hello']);
                assert.equal(await v.env.openExternal(v.Uri.parse('http://example.invalid')), false);
                assert.equal(await v.env.openExternal(v.Uri.parse('https://name:secret@example.invalid')), false);
                assert.equal(await v.env.openExternal(v.Uri.parse('https://example.invalid/path')), false);
                const levels = [];
                v.env.onDidChangeLogLevel(value => levels.push(value));
                await v.workspace.getConfiguration('oxide').update('logLevel', 'error');
                assert.deepEqual(levels, [v.LogLevel.Error]);
            },
            { l10n: './l10n' }
        );
        fs.mkdirSync(path.join(f.root, 'check', 'l10n'));
        fs.writeFileSync(
            path.join(f.root, 'check', 'l10n', 'bundle.l10n.en.json'),
            JSON.stringify({ 'Hello {0}': 'Welcome {0}', 'Word/context': 'Translated' })
        );
        f.start(f.doc, features);
        f.reply(await f.take('prompt'), 1);
        const external = await f.take('external');
        assert.equal(external.url, 'https://example.invalid/path');
        assert.equal(external.extension, 'fixture.check');
        f.reply(external, false);
        await f.take('ready');
    });
    test('provider account and session objects stay in the host, require consent and are never requested silently', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const auth = v.authentication,
                events = new v.EventEmitter();
            let calls = 0;
            const session = {
                id: 'fixture',
                accessToken: 'fake-unit-token',
                account: { id: 'local', label: 'Local' },
                scopes: ['view']
            };
            const provider = auth.registerAuthenticationProvider('unit', 'Test Account', {
                onDidChangeSessions: events.event,
                async getSessions() {
                    calls++;
                    return [session];
                },
                async createSession() {
                    calls++;
                    return session;
                },
                async removeSession() {}
            });
            let changed;
            auth.onDidChangeSessions(e => {
                changed = e.provider.id;
            });
            events.fire({ added: [session], changed: [], removed: [] });
            assert.equal(changed, 'unit');
            assert.equal(await auth.getSession('unit', ['view'], { silent: true }), undefined);
            assert.equal(await auth.getSession('unit', ['view']), undefined);
            assert.equal(calls, 0);
            assert.deepEqual(await auth.getAccounts('unit'), [session.account]);
            assert.equal(await auth.getSession('unit', ['view']), session);
            assert.equal(await auth.getSession('unit', ['view'], { forceNewSession: true }), session);
            assert.equal(calls, 3);
            provider.dispose();
            assert.equal(await auth.getSession('unit', ['view']), undefined);
        });
        f.start(f.doc, features);
        for (const choice of [0, 1, 1, 1]) {
            const prompt = await f.take('prompt');
            assert.ok(!JSON.stringify(prompt).includes('fake-unit-token'));
            assert.ok(prompt.title.includes('fixture.check'));
            f.reply(prompt, choice);
        }
        await f.take('ready');
        assert.ok(!JSON.stringify(f.output).includes('fake-unit-token'));
    });
};
