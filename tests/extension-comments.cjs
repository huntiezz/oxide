'use strict';
const assert = require('node:assert/strict');
const test = require('node:test');
module.exports = function (createFixture) {
    test('native comments hide text until the panel expands and discard old snapshots', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const controller = v.comments.createCommentController('review', 'Fixture Review');
            const uri = v.window.activeTextEditor.document.uri;
            const thread = controller.createCommentThread(uri, new v.Range(0, 2, 0, 5), [
                {
                    author: { name: 'Reviewer' },
                    body: 'Review this line',
                    mode: v.CommentMode.Preview
                }
            ]);
            thread.state = v.CommentThreadState.Unresolved;
            assert.equal(controller.activeCommentThread, undefined);
            v.commands.registerCommand('demo.dispose', () => thread.dispose());
        });
        f.start(f.doc, ['comments', 'document', 'tabs']);
        await f.take('ready');
        await f.take('comments', e => e.action === 'availability' && e.count === 1 && e.unresolved === 1);
        assert.equal(JSON.stringify(f.output).includes('Review this line'), false);
        f.send({ op: 'commentControl', action: 'watch', visible: true });
        const data = await f.take('comments', e => e.action === 'snapshot');
        assert.equal(data.threads[0].comments[0].body, 'Review this line');
        f.send({ op: 'command', id: 'demo.dispose' });
        await f.take('comments', e => e.action === 'snapshot' && !e.threads.length);
        f.send({ op: 'commentControl', action: 'open', seq: data.seq, thread: data.threads[0].key });
        f.send({ op: 'commentControl', action: 'refresh' });
        await f.take('comments', e => e.action === 'snapshot' && !e.threads.length);
        assert.ok(!f.output.some(e => e.op === 'document'));
    });
    test('native comments dispatch real reaction objects, draft state and reveal focus to the active controller', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const controller = v.comments.createCommentController('review', 'Fixture Review');
            const reaction = { label: 'Helpful', count: 1, authorHasReacted: false, reactors: [{ name: 'Ada' }] };
            const comment = {
                author: { name: 'Kai' },
                body: new v.MarkdownString('Review the \x60offset\x60.'),
                mode: v.CommentMode.Preview,
                reactions: [reaction],
                state: v.CommentState.Draft
            };
            const thread = controller.createCommentThread(v.window.activeTextEditor.document.uri, undefined, [
                comment
            ]);
            thread.state = {
                resolved: v.CommentThreadState.Unresolved,
                applicability: v.CommentThreadApplicability.Outdated
            };
            controller.reactionHandler = async (current, value) => {
                assert.equal(controller.activeCommentThread, thread);
                assert.equal(current, comment);
                assert.equal(value, reaction);
                value.authorHasReacted = true;
                value.count++;
                thread.state = v.CommentThreadState.Resolved;
            };
            await thread.reveal(comment, { focus: v.CommentThreadFocus.Comment });
            v.commands.registerCommand('demo.hide', () => thread.hide());
        });
        f.start(f.doc, ['comments', 'document', 'tabs']);
        await f.take('ready');
        const focus = await f.take('comments', e => e.action === 'focus');
        f.send({ op: 'commentControl', action: 'watch', visible: true });
        const data = await f.take('comments', e => e.action === 'snapshot');
        const thread = data.threads[0],
            note = thread.comments[0],
            reaction = note.reactions[0];
        assert.equal(thread.key, focus.thread);
        assert.equal(note.key, focus.comment);
        assert.equal(thread.state, 0);
        assert.ok(thread.outdated && note.markdown && note.draft);
        assert.deepEqual(reaction.authors, ['Ada']);
        f.send({ op: 'commentControl', action: 'command', thread: thread.key, key: reaction.key, seq: data.seq });
        const changed = await f.take('comments', e => e.action === 'snapshot' && e.threads[0]?.state === 1);
        const result = changed.threads[0].comments[0].reactions[0];
        assert.ok(result.selected);
        assert.equal(result.count, 2);
        f.send({ op: 'command', id: 'demo.hide' });
        await f.take('comments', e => e.action === 'hide' && e.thread === thread.key);
    });
    test('native comments expose bounded gutter ranges for visible files and reject stale edits', async t => {
        const f = createFixture(t);
        f.extension(
            async v => {
                const controller = v.comments.createCommentController('review', 'Fixture Review');
                controller.commentingRangeProvider = {
                    provideCommentingRanges(doc) {
                        return [new v.Range(0, 0, doc.lineCount - 1, 0)];
                    }
                };
                const thread = controller.createCommentThread(
                    v.window.activeTextEditor.document.uri,
                    new v.Range(0, 2, 1, 2),
                    [{ author: { name: 'Kai' }, body: 'Private review text', mode: v.CommentMode.Preview }]
                );
                thread.state = v.CommentThreadState.Unresolved;
                v.commands.registerCommand('demo.dispose', () => controller.dispose());
            },
            {
                contributes: {
                    commands: [{ command: 'demo.submit', title: 'Submit' }],
                    menus: { 'comments/commentThread/context': [{ command: 'demo.submit' }] }
                }
            }
        );
        f.start(f.doc, ['comments', 'commentGutter', 'document', 'tabs']);
        await f.take('ready');
        const first = await f.take('comments', e => e.action === 'gutter');
        assert.deepEqual(first.ranges, [[0, 1]]);
        assert.deepEqual(first.markers, [[0, 1]]);
        assert.deepEqual(first.spans, [[0, 2, 1, 2]]);
        assert.ok(!JSON.stringify([first, ...f.output]).includes('Private review text'));
        const line = (projection, start, end = start) =>
            f.send({
                op: 'commentControl',
                action: 'line',
                path: projection.path,
                language: projection.language,
                version: projection.version,
                seq: projection.seq,
                start,
                end
            });
        f.send({ op: 'sync', document: { ...f.doc, text: 'next\nline\nend', version: f.doc.version + 1 } });
        const next = await f.take('comments', e => e.action === 'gutter' && e.seq > first.seq);
        assert.deepEqual(next.ranges, [[0, 2]]);
        line(first, 0); // stale
        line(next, 1, 7); // out of bounds
        line(next, 1, 2);
        const focus = await f.take('comments', e => e.action === 'focus');
        assert.equal(focus.reply, true);
        f.send({ op: 'commentControl', action: 'watch', visible: true });
        const snapshot = await f.take('comments', e => e.action === 'snapshot');
        const added = snapshot.threads.find(t => t.key === focus.thread);
        assert.deepEqual([added.start, added.end], [2, 3]);
        const updated = await f.take('comments', e => e.action === 'gutter' && e.seq > next.seq);
        line(updated, 0);
        const shown = await f.take('comments', e => e.action === 'focus');
        assert.notEqual(shown.thread, focus.thread);
        assert.equal(shown.reply, false);
        f.send({ op: 'command', id: 'demo.dispose' });
        const empty = await f.take('comments', e => e.action === 'gutter' && !e.markers.length);
        assert.deepEqual(empty.ranges, []);
    });
    if (process.env.OXIDE_COMMENT_SAMPLE && process.env.OXIDE_OSS_SOURCE) {
        const sample = process.env.OXIDE_COMMENT_SAMPLE;
        test('upstream Comment API sample creates, replies, edits, saves, drafts and deletes through the native protocol', async t => {
            const fs = require('node:fs'),
                path = require('node:path');
            const { createHash } = require('node:crypto');
            const ts = require(path.join(process.env.OXIDE_OSS_SOURCE, 'node_modules', 'typescript'));
            const f = createFixture(t, false, { offline: true });
            const dir = path.join(f.root, 'upstream-comments');
            fs.mkdirSync(path.join(dir, 'out'), { recursive: true });
            function checked(filename, expected) {
                const text = fs.readFileSync(path.join(sample, filename), 'utf8').replace(/\r\n/g, '\n');
                assert.equal(
                    createHash('sha256').update(text).digest('hex'),
                    expected.toLowerCase(),
                    'Expected pinned ' + filename
                );
                return text;
            }
            const manifest = checked(
                'package.json',
                '16FEB4D986A068D1D64E3B0EA6846980801654E9BBFBA5C873E01BB40106C885'
            );
            const source = checked(
                'src/extension.ts',
                '6048ce2c592121595855d7ad4b9d5566da26bfa0fd47fc9e364257d7e6352614'
            );
            const program = ts.transpileModule(source, {
                compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }
            });
            fs.writeFileSync(path.join(dir, 'package.json'), manifest);
            fs.writeFileSync(path.join(dir, 'out', 'extension.js'), program.outputText);
            fs.mkdirSync(path.join(dir, 'resources'));
            for (const name of ['edit.svg', 'edit_inverse.svg', 'close.svg', 'close_inverse.svg'])
                fs.copyFileSync(path.join(sample, 'resources', name), path.join(dir, 'resources', name));
            f.addPackage(dir, 'vscode-samples.vscode-comment-api-example');
            const text = fs.readFileSync(path.resolve(__dirname, '../examples/aurora/src/animation.ts'), 'utf8');
            const anchor = text.indexOf('const progress');
            assert.ok(anchor > 0);
            const file = path.join(f.root, 'src', 'animation.ts');
            fs.mkdirSync(path.dirname(file));
            fs.writeFileSync(file, text);
            f.start(
                { path: file, text, language: 'typescript', version: 1, anchor, head: anchor + 14, dirty: false },
                ['comments', 'commentGutter', 'document', 'tabs', 'treeViews']
            );
            const send = (action, body = {}) => f.send({ op: 'commentControl', action, ...body });
            const next = (action, predicate = () => true) =>
                f.take('comments', e => e.action === action && predicate(e));
            await f.take('ready');
            await next('availability', e => e.available && e.canAdd && !e.count);
            f.send({ op: 'command', id: 'workbench.action.addComment' });
            const focus = await next('focus');
            assert.ok(focus.reply);
            send('watch', { visible: true });
            let current = await next('snapshot');
            const thread = () => current.threads[0];
            assert.equal(thread().key, focus.thread);
            assert.equal(thread().controller, 'Comment API Sample');
            assert.equal(thread().start, 7);
            assert.equal(thread().temporary, true);
            assert.deepEqual(
                thread().reply.map(a => a.title),
                ['Create Note', 'Start Draft']
            );
            async function invoke(actions, title, text) {
                const button = actions.find(a => a.title === title);
                assert.ok(button, JSON.stringify(actions));
                assert.ok(button.enabled || button.empty);
                send('command', { thread: thread().key, seq: current.seq, key: button.key, text });
                await next('busy', e => e.busy);
                await next('busy', e => !e.busy);
                current = await next('snapshot', e => e.seq > current.seq);
            }
            const question = 'Should we clamp the progress when the clock moves backwards?';
            const answer = 'Yes. I’ll add a test for timestamps before the start time.';
            await invoke(thread().reply, 'Create Note', question);
            assert.equal(thread().comments[0].body, question);
            assert.equal(thread().comments[0].author, 'vscode');
            assert.ok(thread().comments[0].actions.find(a => a.title === 'Edit').icon.dark);
            assert.equal(thread().temporary, false);
            await invoke(thread().reply, 'Reply', answer);
            assert.equal(thread().comments.length, 2);
            const gutter = await next('gutter', e => e.markers.length > 0);
            assert.deepEqual(gutter.markers, [[6, 0]]);
            assert.deepEqual(gutter.spans, [[6, 4, 6, 18]]);
            if (process.env.OXIDE_COMMENT_CAPTURE) {
                // A fixture for visual-tests. No extension is executed by the screenshot runner.
                const icons = f.output.filter(e => e.op === 'treeView' && e.action === 'icon');
                assert.equal(icons.length, 4);
                fs.writeFileSync(
                    process.env.OXIDE_COMMENT_CAPTURE,
                    JSON.stringify({ snapshot: current, icons, gutter: { ...gutter, path: 'src/animation.ts' } }),
                    {
                        flag: 'wx'
                    }
                );
            }
            await invoke(thread().comments[1].actions, 'Edit');
            assert.ok(thread().comments[1].editing);
            await invoke(thread().comments[1].actions, 'Cancel', 'cancelled');
            assert.equal(thread().comments[1].body, answer);
            await invoke(thread().comments[1].actions, 'Edit');
            await invoke(thread().comments[1].actions, 'Save', 'Test added');
            assert.equal(thread().comments[1].body, 'Test added');
            await invoke(thread().comments[1].actions, 'Delete');
            assert.equal(thread().comments.length, 1);
            await invoke(thread().actions, 'Delete');
            assert.equal(current.threads.length, 0);
            send('add');
            await next('focus');
            current = await next('snapshot', e => e.threads.length === 1);
            await invoke(thread().reply, 'Start Draft', 'A draft');
            assert.equal(thread().comments[0].label, 'pending');
            await invoke(thread().reply, 'Finish Draft', 'Ready');
            assert.equal(thread().comments.length, 2);
            assert.equal(thread().comments[0].label, '');
            f.send({ op: 'command', id: 'mywiki.dispose' });
            await next('availability', e => !e.available && !e.count);
            await next('snapshot', e => !e.threads.length);
        });
    }
};
