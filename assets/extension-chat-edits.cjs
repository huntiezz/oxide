// An extension may propose text changes during an explicitly approved turn.
// A second, independent user decision applies the exact reviewed snapshot to
// open native buffers. Nothing in this module creates, saves or removes files.
'use strict';
const { Uri, Range } = require('./extension-types.cjs');

class ChatResponseTextEditPart {
    constructor(uri, edits) {
        this.uri = uri;
        this.edits = edits === true ? [] : Array.isArray(edits) ? edits : [edits];
        if (edits === true) this.isDone = true;
    }
}
const title = 'Chat: Review Extension Edits';
const maxDetail = 30000;
const outdated = 'The document changed. Ask the extension for a new edit.';
const unavailable = 'Only open, editable local files support extension chat edits.';
const oversized = 'Ask the extension to split this change into smaller edits.';
const invalid = 'The extension returned an invalid edit range.';
const safePreview = text =>
    JSON.stringify(text).replace(
        /[\u061c\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g,
        c => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0')
    );
module.exports = function (host, window, documents, builtins) {
    const { workspace } = documents;
    let pending;
    const reviewed = new Map();
    const eligible = doc => doc?._native && !doc._readOnly && !doc.isClosed && doc.uri.scheme === 'file';
    function current(plan) {
        return (
            eligible(plan.doc) && documents.docFor(plan.doc.uri) === plan.doc && plan.doc.version === plan.version
        );
    }
    function collect(owner) {
        const originals = new Map(workspace.textDocuments.filter(eligible).map(doc => [doc, doc.version]));
        const work = new Map();
        let problem,
            count = 0,
            length = 0;
        function add(part) {
            if (problem) return;
            if (
                !host.supports('messageActions') ||
                !host.supports('editAck') ||
                !host.supports('workspaceEdits')
            ) {
                problem = 'This workbench cannot review extension chat edits.';
                return;
            }
            const doc = part.uri instanceof Uri ? documents.docFor(part.uri) : undefined;
            if (!originals.has(doc)) {
                problem = unavailable;
                return;
            }
            if (!work.has(doc)) work.set(doc, { doc, version: originals.get(doc), changes: [], done: false });
            const plan = work.get(doc);
            if (!current(plan)) {
                problem = outdated;
                return;
            }
            if (plan.done || !Array.isArray(part.edits)) {
                problem = invalid;
                return;
            }
            plan.done = part.isDone === true;
            for (const edit of part.edits) {
                if (
                    !edit ||
                    edit.newEol ||
                    typeof edit.newText !== 'string' ||
                    edit.newText.includes('\0') ||
                    !edit.newText.isWellFormed()
                ) {
                    problem = invalid;
                    return;
                }
                const { start, end } = edit.range || {};
                if (
                    ![start?.line, start?.character, end?.line, end?.character].every(
                        n => Number.isSafeInteger(n) && n >= 0
                    )
                ) {
                    problem = invalid;
                    return;
                }
                const range = new Range(start.line, start.character, end.line, end.character);
                if (!range.start.isEqual(start) || !doc.validateRange(range).isEqual(range)) {
                    problem = invalid;
                    return;
                }
                const before = doc.getText(range);
                const split = p => {
                    const offset = doc.offsetAt(p);
                    return /[\ud800-\udbff]/.test(doc.getText()[offset - 1] ?? '');
                };
                if (!before.isWellFormed() || split(start) || split(end)) {
                    problem = invalid;
                    return;
                }
                length += before.length + edit.newText.length;
                if (++count > 128 || length > maxDetail || work.size > 16) {
                    problem = oversized;
                    return;
                }
                plan.changes.push({ range, newText: edit.newText });
            }
        }
        function finish() {
            if (problem) return problem;
            if (!count) return;
            const plans = [],
                preview = [];
            for (const plan of work.values()) {
                if (!plan.changes.length) continue;
                if (!current(plan)) return outdated;
                const { doc, version } = plan;
                let edits;
                try {
                    edits = documents.normalizeEdits(doc, plan.changes);
                } catch {
                    return invalid;
                }
                const group = [safePreview(doc.fileName)];
                for (const edit of edits) {
                    const start = doc.positionAt(edit.start),
                        end = doc.positionAt(edit.end);
                    group.push(
                        'Line ' +
                            (start.line + 1) +
                            ', column ' +
                            (start.character + 1) +
                            ' to line ' +
                            (end.line + 1) +
                            ', column ' +
                            (end.character + 1),
                        '− ' + safePreview(doc.getText().slice(edit.start, edit.end)),
                        '+ ' + safePreview(edit.text)
                    );
                }
                plans.push({ doc, version, edits });
                preview.push(group.join('\n'));
            }
            const detail = preview.join('\n\n');
            if (detail.length > maxDetail) return oversized;
            pending = { owner, plans, detail, count };
            host.changed();
            return (
                count +
                (count === 1 ? ' edit is' : ' edits are') +
                ' ready. Run “' +
                title +
                '” to compare and apply.'
            );
        }
        return { add, finish };
    }
    async function review() {
        const item = pending;
        if (!item || item.busy) return false;
        item.busy = true;
        const valid = async () => {
            const trusted = await Promise.all(item.plans.map(p => workspace.isResourceTrusted(p.doc.uri)));
            return trusted.every(Boolean) && pending === item && item.plans.every(current);
        };
        try {
            if (!(await valid())) {
                host.message('warn', outdated);
                if (pending === item) pending = undefined;
                return false;
            }
            const choice = await host.runAs(item.owner, () =>
                window.showInformationMessage(
                    'Apply ' +
                        item.count +
                        (item.count === 1 ? ' proposed edit' : ' proposed edits') +
                        ' to open files?',
                    { modal: true, detail: item.detail },
                    'Apply Edits',
                    'Discard',
                    { title: 'Cancel', isCloseAffordance: true }
                )
            );
            if (pending !== item) return false;
            if (choice === 'Discard') {
                pending = undefined;
                return false;
            }
            if (choice !== 'Apply Edits') return false;
            if (!(await valid())) {
                host.message('warn', outdated);
                if (pending === item) pending = undefined;
                return false;
            }
            // Consume before dispatch. A double-click cannot submit this plan twice.
            pending = undefined;
            const applied = await documents.applyTextBatch(item.plans);
            if (!applied) {
                host.message('warn', 'The editor declined these edits.');
                return false;
            }
            for (const { doc } of item.plans) {
                if (reviewed.size >= 128) reviewed.delete(reviewed.keys().next().value);
                reviewed.set(doc.uri.toString(), doc.uri);
            }
            return true;
        } finally {
            item.busy = false;
            host.changed();
        }
    }
    const listener = workspace.onDidCloseTextDocument(doc => {
        if (reviewed.delete(doc.uri.toString())) host.changed();
        if (pending?.plans.some(plan => plan.doc === doc)) {
            pending = undefined;
            host.changed();
        }
    });
    function commands() {
        const result = [];
        if (pending) result.push(['oxide.chat.review', title]);
        if (reviewed.size) result.push(['oxide.chat.editedFiles', 'Chat: Open Edited File']);
        return result;
    }
    builtins.set('oxide.chat.review', review);
    builtins.set('oxide.chat.editedFiles', async () => {
        const rows = [...reviewed.values()].map(uri => ({
            uri,
            label: workspace.asRelativePath(uri),
            description: uri.fsPath
        }));
        const chosen =
            rows.length === 1 ? rows[0] : rows.length && (await host.pick(rows, { title: 'Open Edited File' }));
        if (!chosen || !reviewed.has(chosen.uri.toString())) return;
        const doc = documents.docFor(chosen.uri);
        if (eligible(doc)) await window.showTextDocument(doc);
    });
    // Git stages and commits seal already reviewed files. This command never
    // confirms a pending proposal and never applies an editor transaction.
    builtins.set('_chat.editSessions.accept', resources => {
        if (!Array.isArray(resources)) return;
        let changed = false;
        for (const uri of resources)
            if (uri?.scheme === 'file' && reviewed.delete(Uri.from(uri).toString())) changed = true;
        if (changed) host.changed();
    });
    const clear = () => {
        pending = undefined;
        reviewed.clear();
    };
    return {
        collect,
        commands,
        clear,
        dispose() {
            clear();
            listener.dispose();
        },
        ChatResponseTextEditPart
    };
};
