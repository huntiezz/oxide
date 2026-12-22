'use strict';
const { Range } = require('./extension-types.cjs');

// Keep extension objects and menu arguments inside the host. A gutter only
// receives a bounded list of lines and marker kinds for visible local files.
module.exports = function createGutters({ host, workspace, window, controllers, native, emit, add, stateOf }) {
    const supported = () => native() && host.supports('commentGutter');
    let timer,
        pending,
        sequence = 0;
    const entries = new Map();
    const current = (editor, version) =>
        !editor.document.isClosed &&
        editor.document.version === version &&
        window.visibleTextEditors.includes(editor);
    function changed() {
        if (!supported() || (!controllers.size && !entries.size && !pending)) return;
        clearTimeout(timer);
        pending?.cancel();
        timer = setTimeout(refresh, 85).unref();
    }
    const listeners = [
        window.onDidChangeVisibleTextEditors(changed),
        window.onDidChangeTextEditorViewColumn(changed),
        workspace.onDidChangeTextDocument(({ document }) => {
            if (window.visibleTextEditors.some(e => e.document === document)) changed();
        })
    ];
    function collect(document) {
        const rows = new Map();
        const location = document.uri.toString();
        for (const entry of controllers) {
            for (const thread of entry.threads) {
                if (!thread.comments?.length || thread.uri.toString() !== location) continue;
                const row = thread.range?.start?.line;
                if (!Number.isSafeInteger(row) || row < 0 || row >= document.lineCount) continue;
                const state = stateOf(thread);
                const kind = thread.comments.some(c => c?.state === 1) ? 3 : state === 0 ? 1 : state === 1 ? 2 : 0;
                let record = rows.get(row);
                if (!record) {
                    if (rows.size >= 4096) continue;
                    rows.set(row, (record = { kind, choices: [], range: thread.range }));
                }
                if ((kind === 3 && record.kind !== 3) || (kind === 1 && record.kind !== 1 && record.kind !== 3)) {
                    record.kind = kind;
                    record.range = thread.range;
                }
                if (record.choices.length < 32) record.choices.push({ entry, thread });
            }
        }
        return rows;
    }
    async function project(editor, token) {
        const { document } = editor;
        const { version, languageId: language, _path: path } = document;
        if (!path || document.uri.scheme !== 'file' || !(await workspace.isResourceTrusted(document.uri))) return;
        const ranges = [];
        for (const entry of controllers) {
            if (token.isCancellationRequested) return;
            const provider = entry.controller.commentingRangeProvider;
            if (
                !provider ||
                (provider.resourceHints?.schemes && !provider.resourceHints.schemes.includes(document.uri.scheme))
            )
                continue;
            try {
                const result = await host.runAs(entry.owner, () =>
                    provider.provideCommentingRanges(document, token)
                );
                const values = Array.isArray(result) ? result : result?.ranges;
                if (!Array.isArray(values) || !controllers.has(entry)) continue;
                for (const range of values) {
                    if (ranges.length >= 4096) break;
                    const a = range?.start?.line,
                        z = range?.end?.line;
                    if (
                        Number.isSafeInteger(a) &&
                        Number.isSafeInteger(z) &&
                        a >= 0 &&
                        a < document.lineCount &&
                        z >= a
                    )
                        ranges.push([a, Math.min(z, document.lineCount - 1)]);
                }
            } catch {
                // A failed range provider must not suppress existing threads.
            }
        }
        if (token.isCancellationRequested || !current(editor, version) || !supported()) return;
        const rows = collect(document);
        const markers = [...rows].map(([row, record]) => [row, record.kind]);
        const spans = [...rows].map(([row, { range }]) => {
            try {
                const { start, end } = document.validateRange(range);
                return [start.line, start.character, end.line, end.character];
            } catch {
                return [row, 0, row, 0];
            }
        });
        const seq = ++sequence;
        if (rows.size || ranges.length) entries.set(path, { editor, rows, ranges, seq, version, language });
        else entries.delete(path);
        emit('gutter', { seq, path, version, language, group: editor._group?.id ?? 1, ranges, markers, spans });
    }
    async function refresh() {
        if (!supported()) return;
        const editors = window.visibleTextEditors.slice(0, 2);
        for (const [path, { editor }] of entries) if (!editors.includes(editor)) entries.delete(path);
        const batch = (pending = new host.CancellationTokenSource());
        try {
            const unique = new Map(editors.map(e => [e.document, e]));
            await Promise.allSettled([...unique.values()].map(e => project(e, batch.token)));
        } finally {
            batch.dispose();
            if (batch === pending) pending = undefined;
        }
    }
    async function line(req) {
        if (!supported()) return;
        const entry = entries.get(req.path);
        if (!entry || entry.seq !== req.seq || entry.version !== req.version || entry.language !== req.language)
            return;
        const { editor, version, rows, ranges } = entry,
            { start, end } = req;
        const valid = () => supported() && entries.get(req.path) === entry && current(editor, version);
        if (
            !valid() ||
            !Number.isSafeInteger(start) ||
            !Number.isSafeInteger(end) ||
            start < 0 ||
            start > end ||
            end >= editor.document.lineCount
        )
            return;
        const choices = rows.get(start)?.choices;
        if (start === end && choices?.length) {
            const chosen =
                choices.length === 1
                    ? choices[0]
                    : await host.pick(
                          choices.map(c => ({
                              label: c.entry.controller.label,
                              description: c.thread.label || c.thread.comments[0]?.author?.name,
                              ...c
                          })),
                          { title: 'Show Conversation' }
                      );
            if (
                chosen &&
                valid() &&
                chosen.entry.threads.has(chosen.thread) &&
                chosen.thread.range?.start?.line === start &&
                chosen.thread.comments.length
            )
                await chosen.thread.reveal();
            return;
        }
        if (!ranges.some(([a, z]) => a <= start && end <= z)) return;
        const range = new Range(start, 0, end, editor.document.lineAt(end).text.length);
        await add({ editor, range, current: valid });
    }
    return {
        line,
        changed,
        dispose() {
            clearTimeout(timer);
            pending?.cancel();
            entries.clear();
            for (const l of listeners) l.dispose();
        }
    };
};
