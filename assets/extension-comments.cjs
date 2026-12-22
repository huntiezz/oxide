'use strict';
const path = require('node:path');
const {
    CommentThreadCollapsibleState,
    CommentThreadState,
    CommentMode,
    MarkdownString
} = require('./extension-types.cjs');
// Preserve the controller's original comment and thread objects when dispatching
// menu actions. A hidden panel receives only aggregate counts, never comment text.
module.exports = function createComments(host, window, workspace, builtins) {
    const controllers = new Set();
    const native = () => !closed && host.supports('comments');
    let active,
        seq = 0,
        next = 1,
        watching = false,
        closed = false,
        timer,
        availability;
    const keys = new WeakMap(),
        busy = new Set(),
        provisional = new Set(),
        displayed = new Map(),
        commands = new Map();
    function keyOf(object) {
        if (!keys.has(object)) keys.set(object, next++);
        return keys.get(object);
    }
    function emit(action, data = {}) {
        if (native()) host.send('comments', { action, ...data });
    }
    function refreshMenus() {
        if (native() && !timer) timer = setTimeout(publish, 35).unref();
    }
    const gutters = require('./extension-comment-gutter.cjs')({
        host,
        workspace,
        window,
        controllers,
        native,
        emit,
        add,
        stateOf: thread => stateOf(thread)
    });
    function changed() {
        refreshMenus();
        gutters.changed();
    }
    function track(object, properties) {
        for (const [name, initial] of Object.entries(properties)) {
            let value = initial;
            Object.defineProperty(object, name, {
                enumerable: true,
                get: () => value,
                set(next) {
                    if (value === next && typeof next !== 'object') return;
                    value = next;
                    changed();
                }
            });
        }
    }
    function forget(thread) {
        provisional.delete(thread);
        if (active === thread) active = undefined;
        changed();
    }
    const body = c => String(c?.body?.value ?? c?.body ?? '');
    function createCommentController(id, label) {
        const owner = host.owner(),
            threads = new Set();
        if ([...controllers].some(c => c.owner === owner && c.controller.id === id))
            throw new Error('Duplicate comment controller: ' + id);
        const controller = {
            id,
            label,
            get activeCommentThread() {
                return threads.has(active) ? active : undefined;
            },
            createCommentThread(uri, range, comments) {
                if (!controllers.has(entry)) throw new Error('Comment controller disposed');
                if (!uri?.scheme || !Array.isArray(comments))
                    throw new TypeError('Expected URI and comment array');
                const thread = {
                    uri,
                    async reveal(comment, options) {
                        if (!threads.has(thread) || (comment && !thread.comments.includes(comment))) return;
                        if (!native()) return openThread(entry, thread);
                        active = thread;
                        emit('focus', {
                            thread: keyOf(thread),
                            comment: comment && keyOf(comment),
                            reply: options?.focus === 1
                        });
                        changed();
                    },
                    async hide() {
                        if (!threads.has(thread)) return;
                        if (active === thread) active = undefined;
                        emit('hide', { thread: keyOf(thread) });
                    },
                    dispose() {
                        if (threads.delete(thread)) forget(thread);
                    }
                };
                track(thread, {
                    range,
                    comments,
                    canReply: true,
                    collapsibleState: CommentThreadCollapsibleState.Collapsed,
                    contextValue: undefined,
                    label: undefined,
                    state: undefined
                });
                threads.add(thread);
                changed();
                return thread;
            },
            dispose() {
                if (!controllers.delete(entry)) return;
                for (const thread of threads) forget(thread);
                threads.clear();
                changed();
                host.changed();
            }
        };
        const entry = { controller, threads, owner };
        track(controller, { options: undefined, commentingRangeProvider: undefined, reactionHandler: undefined });
        controllers.add(entry);
        changed();
        host.changed();
        return controller;
    }
    function actions(entry, locations, thread, comment, text) {
        const manifest = host.registry.get(entry.owner)?.packageJSON.contributes;
        const commands = [].concat(manifest?.commands || []);
        const local = {
            commentController: entry.controller.id,
            commentThread: thread.contextValue,
            comment: comment?.contextValue,
            commentThreadIsEmpty: thread.comments.length === 0,
            commentIsEmpty: !text,
            commentFocused: true,
            commentWidgetVisible: true,
            commentingEnabled: true,
            resourceScheme: thread.uri.scheme,
            resource: thread.uri.toString()
        };
        const rows = [];
        for (const location of locations) {
            for (const menu of manifest?.menus?.[location] || []) {
                const command = commands.find(c => c.command === menu.command);
                if (
                    !command ||
                    rows.some(r => r.id === menu.command) ||
                    !host.visibleClause(menu.when, local) ||
                    !host.visibleClause(command.enablement, local)
                )
                    continue;
                rows.push({
                    label: command.title?.value || command.title || command.command,
                    id: menu.command,
                    icon: command.icon
                });
            }
        }
        return rows;
    }
    const submitMenus = ['comments/commentThread/context', 'comments/commentThread/additionalActions'];
    async function reply(entry, thread) {
        const { controller, threads } = entry;
        if (!thread.canReply || !threads.has(thread)) return;
        const text = await host.input({
            title: controller.options?.prompt || 'Add Comment',
            placeHolder: controller.options?.placeHolder || 'Write a reply'
        });
        if (!text?.trim() || !threads.has(thread)) return;
        const rows = actions(entry, submitMenus, thread, undefined, text);
        if (!rows.length) return host.message('warn', 'No comment submission command is available.');
        const chosen = await host.pick(rows, { title: 'Submit Comment' });
        if (chosen && threads.has(thread) && thread.canReply) return host.invoke(chosen.id, { thread, text });
    }
    async function add(gutter) {
        const editor = gutter?.editor || window.activeTextEditor;
        if (!editor) return;
        const { document } = editor;
        const selection = gutter?.range || editor.selection;
        const version = document.version;
        const token = new host.CancellationTokenSource();
        const rows = [];
        try {
            for (const entry of controllers) {
                const provider = entry.controller.commentingRangeProvider;
                if (!provider) continue;
                if (
                    provider.resourceHints?.schemes &&
                    !provider.resourceHints.schemes.includes(document.uri.scheme)
                )
                    continue;
                let result;
                try {
                    result = await host.runAs(entry.owner, () =>
                        provider.provideCommentingRanges(document, token.token)
                    );
                } catch {
                    continue;
                }
                const ranges = Array.isArray(result) ? result : result?.ranges;
                if (ranges?.some(r => r.start.line <= selection.start.line && r.end.line >= selection.end.line))
                    rows.push({
                        label: entry.controller.label,
                        description: 'Selection',
                        entry,
                        range: selection
                    });
                if (!gutter && result?.enableFileComments)
                    rows.push({ label: entry.controller.label, description: 'File', entry });
            }
        } finally {
            token.dispose();
        }
        if (!rows.length) return host.message('info', 'No comments are available at this selection.');
        const row = rows.length === 1 ? rows[0] : await host.pick(rows, { title: 'Add Comment' });
        if (
            !row ||
            !controllers.has(row.entry) ||
            (gutter ? !gutter.current() : window.activeTextEditor !== editor) ||
            document.isClosed ||
            document.version !== version
        )
            return;
        const thread = row.entry.controller.createCommentThread(document.uri, row.range, []);
        thread.collapsibleState = CommentThreadCollapsibleState.Expanded;
        if (native()) {
            if (!actions(row.entry, submitMenus, thread, undefined, 'reply').length) {
                thread.dispose();
                return host.message('warn', 'No comment submission command is available.');
            }
            provisional.add(thread);
            return thread.reveal(undefined, { focus: 1 });
        }
        try {
            return await reply(row.entry, thread);
        } finally {
            if (!thread.comments.length) thread.dispose();
        }
    }
    async function openThread(entry, thread) {
        const { controller, threads, owner } = entry;
        const rows = [{ label: 'Go to Source', go: true }];
        if (thread.canReply && actions(entry, submitMenus, thread, undefined, 'reply').length)
            rows.push({ label: 'Reply', reply: true });
        rows.push(
            ...actions(
                entry,
                [
                    'comments/commentThread/title',
                    'comments/commentThread/title/context',
                    'commentsView/commentThread/context'
                ],
                thread
            )
        );
        for (const comment of thread.comments)
            rows.push({
                label: comment.author?.name || 'Comment',
                description: comment.label,
                detail: body(comment),
                comment
            });
        const chosen = await host.pick(rows, { title: thread.label || controller.label });
        if (!chosen || !threads.has(thread)) return;
        if (chosen.go) return window.showTextDocument(thread.uri, { selection: thread.range });
        if (chosen.reply) return reply(entry, thread);
        if (chosen.id) return host.invoke(chosen.id, thread);
        const { comment } = chosen;
        if (!thread.comments.includes(comment)) return;
        const editing = comment.mode === CommentMode.Editing;
        const text = editing ? await host.input({ title: 'Edit Comment', value: body(comment) }) : body(comment);
        if (text === undefined) return;
        const menus = editing
            ? ['comments/comment/context']
            : ['comments/comment/title', 'comments/commentThread/comment/context'];
        const options = actions(entry, menus, thread, comment, text);
        if (controller.reactionHandler) {
            for (const reaction of comment.reactions || [])
                options.push({
                    label: reaction.label,
                    description:
                        (reaction.authorHasReacted ? 'Remove reaction' : 'React') + ' · ' + reaction.count,
                    reaction
                });
        }
        if (!options.length) return host.message('info', body(comment));
        const action = await host.pick(options, { title: comment.author?.name, placeHolder: text });
        if (!action || !threads.has(thread) || !thread.comments.includes(comment)) return;
        if (action.reaction)
            return host.runAs(owner, () => controller.reactionHandler?.(comment, action.reaction));
        if (editing) {
            if (typeof comment.body === 'string') comment.body = text;
            else comment.body = new MarkdownString(text);
        }
        return host.invoke(action.id, comment, thread);
    }
    async function show() {
        if (native()) return emit('focus');
        const rows = [];
        for (const entry of controllers)
            for (const thread of entry.threads) {
                const line = thread.range ? ':' + (thread.range.start.line + 1) : '';
                const status = thread.state === CommentThreadState.Resolved ? 'Resolved · ' : '';
                rows.push({
                    label: thread.label || entry.controller.label,
                    description: status + workspace.asRelativePath(thread.uri) + line,
                    detail: body(thread.comments[0]),
                    thread,
                    entry
                });
            }
        if (!rows.length) return host.message('info', 'There are no comment threads.');
        const chosen = await host.pick(rows, { title: 'Comments' });
        if (chosen?.entry.threads.has(chosen.thread)) return openThread(chosen.entry, chosen.thread);
    }
    const textOf = (value, max = 512) =>
        String(value ?? '')
            .slice(0, max)
            .replace(/[\ud800-\udfff]/gu, '\ufffd');
    const line = value => textOf(value).replace(/\p{Cc}/gu, ' ');
    const stateOf = thread => (typeof thread.state === 'object' ? thread.state?.resolved : thread.state);
    const titleMenus = [
        'comments/commentThread/title',
        'comments/commentThread/title/context',
        'commentsView/commentThread/context'
    ];
    const noteMenus = ['comments/comment/title', 'comments/commentThread/comment/context'];
    function buttons(entry, thread, mode, comment) {
        const menus =
            mode === 'reply'
                ? submitMenus
                : mode === 'thread'
                  ? titleMenus
                  : mode === 'edit'
                    ? ['comments/comment/context']
                    : noteMenus;
        const composer = mode === 'reply' || mode === 'edit';
        const list = actions(entry, menus, thread, comment, composer ? 'text' : comment ? body(comment) : '');
        const empty = composer ? actions(entry, menus, thread, comment, '') : [];
        const result = [];
        for (const row of [...list, ...empty]) {
            if (result.length >= 16 || result.some(r => r.id === row.id)) continue;
            const key = next++;
            const record = { thread, entry, mode, menus, id: row.id, comment };
            commands.set(key, record);
            result.push({
                key,
                id: row.id,
                title: line(row.label),
                enabled: list.some(e => e.id === row.id),
                empty: empty.some(e => e.id === row.id),
                icon: host.icon(entry.owner, row.icon)
            });
        }
        return result.map(({ id, ...button }) => button);
    }
    function note(entry, thread, comment) {
        const controller = entry.controller;
        const source = body(comment);
        const editing = comment.mode === CommentMode.Editing;
        const reactions = [];
        for (const reaction of Array.isArray(comment.reactions) ? comment.reactions.slice(0, 20) : []) {
            if (!reaction || typeof reaction !== 'object') continue;
            const key = next++;
            if (controller.reactionHandler)
                commands.set(key, { thread, entry, mode: 'reaction', comment, reaction });
            reactions.push({
                key,
                title: line(reaction.label),
                enabled: !!controller.reactionHandler,
                count:
                    Number.isSafeInteger(reaction.count) && reaction.count >= 0
                        ? Math.min(reaction.count, 99999999)
                        : 0,
                selected: !!reaction.authorHasReacted,
                icon: host.icon(entry.owner, reaction.iconPath),
                authors: Array.isArray(reaction.reactors)
                    ? reaction.reactors.slice(0, 8).map(person => line(person?.name))
                    : undefined
            });
        }
        const timestamp = comment.timestamp?.getTime?.();
        return {
            key: keyOf(comment),
            author: line(comment.author?.name || 'Comment'),
            authorIcon: host.icon(entry.owner, comment.author?.iconPath),
            body: textOf(source, 16384),
            truncated: source.length > 16384,
            markdown: typeof comment.body !== 'string',
            editing,
            draft: comment.state === 1,
            label: line(comment.label),
            timestamp: Number.isSafeInteger(timestamp) && timestamp > 0 ? timestamp : undefined,
            actions:
                editing && source.length > 16384
                    ? []
                    : buttons(entry, thread, editing ? 'edit' : 'comment', comment),
            reactions
        };
    }
    function describe(entry, thread, budget) {
        const { uri, range } = thread;
        const comments = [];
        let bytes = 0;
        for (const comment of thread.comments.slice(0, 128)) {
            if (!comment || typeof comment !== 'object') continue;
            const item = note(entry, thread, comment);
            const size = Buffer.byteLength(JSON.stringify(item));
            if (bytes + size > Math.min(budget, 512 * 1024)) break;
            comments.push(item);
            bytes += size;
        }
        const first = range?.start?.line,
            last = range?.end?.line;
        const location =
            Number.isSafeInteger(first) &&
            first >= 0 &&
            Number.isSafeInteger(last) &&
            last >= first &&
            last < 0x7fffffff;
        const state = stateOf(thread);
        const file = uri.scheme === 'file' ? workspace.asRelativePath(uri) : uri.path;
        const resource = textOf(file, 4096).replace(/\\/g, '/');
        return {
            key: keyOf(thread),
            owner: line(entry.owner),
            controller: line(entry.controller.label),
            label: line(thread.label),
            resource,
            filename: line(path.posix.basename(resource)),
            start: location ? first + 1 : undefined,
            end: location ? last + 1 : undefined,
            state: state === 0 || state === 1 ? state : undefined,
            outdated: thread.state?.applicability === 1,
            temporary: provisional.has(thread),
            actions: buttons(entry, thread, 'thread'),
            reply: thread.canReply ? buttons(entry, thread, 'reply') : [],
            placeholder: line(entry.controller.options?.placeHolder || entry.controller.options?.prompt),
            count: thread.comments.length,
            comments
        };
    }
    function publish() {
        clearTimeout(timer);
        timer = undefined;
        if (!native()) return;
        let count = 0,
            unresolved = 0,
            canAdd = false;
        const rows = [];
        for (const entry of controllers) {
            canAdd ||= !!entry.controller.commentingRangeProvider;
            for (const thread of entry.threads) {
                if (!Array.isArray(thread.comments)) continue;
                if (thread.comments.length) {
                    provisional.delete(thread);
                    count++;
                    if (stateOf(thread) === 0) unresolved++;
                }
                if (watching && (thread.comments.length || thread === active || provisional.has(thread)))
                    rows.push({ entry, thread });
            }
        }
        const stats = { count, unresolved, canAdd, available: !!controllers.size };
        const signature = JSON.stringify(stats);
        if (signature !== availability) {
            availability = signature;
            emit('availability', stats);
        }
        if (!watching) return;
        seq = next++;
        commands.clear();
        displayed.clear();
        let budget = 3 * 1024 * 1024;
        const threads = [];
        if (active) rows.sort((a, b) => Number(b.thread === active) - Number(a.thread === active));
        for (const { entry, thread } of rows) {
            if (threads.length >= 1024 || budget < 1024) break;
            const value = describe(entry, thread, budget);
            budget -= Buffer.byteLength(JSON.stringify(value));
            if (budget < 0) break;
            displayed.set(value.key, { thread, entry });
            threads.push(value);
        }
        emit('snapshot', { seq, threads, truncated: threads.length < rows.length });
    }
    async function receive(req) {
        if (!native()) return;
        if (req.action === 'line') return gutters.line(req);
        if (req.action === 'watch') {
            watching = req.visible === true;
            if (!watching) {
                active = undefined;
                commands.clear();
                displayed.clear();
                for (const thread of [...provisional])
                    if (!busy.has(thread) && !thread.comments.length) thread.dispose();
            }
            publish();
            return;
        }
        if (!watching) return;
        if (req.action === 'refresh') {
            publish();
            return;
        }
        if (req.action === 'add') return add();
        const rec = displayed.get(req.thread);
        if (!rec || req.seq !== seq) return;
        const { thread, entry } = rec;
        if (!entry.threads.has(thread) || busy.has(thread)) return;
        if (req.action === 'collapse') {
            if (active === thread) active = undefined;
            if (provisional.has(thread) && !thread.comments.length) thread.dispose();
            return;
        }
        active = thread;
        if (req.action === 'select') return;
        if (req.action === 'open') {
            if (thread.uri.scheme === 'file' && !(await workspace.isResourceTrusted(thread.uri))) return;
            if (entry.threads.has(thread) && watching && req.seq === seq)
                await host.runAs(entry.owner, () =>
                    window.showTextDocument(thread.uri, {
                        selection: thread.range,
                        preserveFocus: !!req.preserveFocus
                    })
                );
            return;
        }
        if (req.action !== 'command') return;
        const command = commands.get(req.key);
        if (!command || command.entry !== entry || command.thread !== thread) return;
        const { mode, id, comment, reaction, menus } = command;
        const editing = mode === 'edit',
            replying = mode === 'reply';
        const value = req.text;
        if (comment && !thread.comments.includes(comment)) return;
        if (editing || replying) {
            if (typeof value !== 'string' || value.length > 16384 || /[\0\ud800-\udfff]/u.test(value)) return;
            if (replying && !thread.canReply) return;
        }
        if (mode === 'reaction') {
            if (!entry.controller.reactionHandler || !comment.reactions?.includes(reaction)) return;
        } else {
            if (comment && editing !== (comment.mode === CommentMode.Editing)) return;
            const input = editing || replying ? value.trim() : comment ? body(comment) : '';
            if (!actions(entry, menus, thread, comment, input).some(r => r.id === id)) return;
        }
        busy.add(thread);
        emit('busy', { thread: req.thread, busy: true });
        let success = false;
        const original = comment?.body;
        try {
            await host.runAs(entry.owner, () => {
                if (mode === 'reaction') return entry.controller.reactionHandler(comment, reaction);
                if (replying) return host.invoke(id, { thread, text: value });
                if (editing) comment.body = typeof original === 'string' ? value : new MarkdownString(value);
                return comment ? host.invoke(id, comment, thread) : host.invoke(id, thread);
            });
            success = true;
        } catch (error) {
            if (editing && thread.comments.includes(comment)) comment.body = original;
            throw error;
        } finally {
            busy.delete(thread);
            if (watching)
                emit('busy', {
                    thread: req.thread,
                    busy: false,
                    clear: success && (editing || replying),
                    comment: comment && keyOf(comment)
                });
            if (!watching && provisional.has(thread) && !thread.comments.length) thread.dispose();
            changed();
        }
    }
    builtins.set('workbench.action.addComment', () => add());
    builtins.set('workbench.panel.comments.focus', show);
    return {
        comments: { createCommentController },
        receive,
        changed: refreshMenus,
        dispose() {
            closed = true;
            gutters.dispose();
            clearTimeout(timer);
            controllers.clear();
            displayed.clear();
            commands.clear();
            busy.clear();
            provisional.clear();
        },
        commands: () =>
            controllers.size
                ? [
                      ['workbench.panel.comments.focus', 'Comments: Show Threads'],
                      ['workbench.action.addComment', 'Comments: Add Comment']
                  ]
                : []
    };
};
