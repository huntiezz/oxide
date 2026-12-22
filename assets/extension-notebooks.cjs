// Trusted visual notebooks keep one JS document and stable cell identities
// across native snapshots. Only explicit, scoped kernel run tickets admit
// executions; renderer data is bytes, never host-generated HTML.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { isDeepStrictEqual: same } = require('node:util');
const {
    Uri,
    NotebookCellData,
    NotebookCellOutput,
    NotebookCellOutputItem,
    NotebookRange
} = require('./extension-types.cjs');
const MAX_OUTPUT = 1024 * 1024;
const label = (s, n = 512) =>
    String(s ?? '')
        .slice(0, n)
        .replace(/[\p{Cc}]/gu, ' ')
        .replace(/[\ud800-\udfff]/gu, '\ufffd');
const mime = m => typeof m === 'string' && m.length <= 256 && /^[\w.+-]+\/[\w.+-]+$/.test(m);
const index = value => Number.isSafeInteger(value) && value >= 0;
function metadata(value) {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
    try {
        const json = JSON.stringify(value);
        return json && Buffer.byteLength(json) <= 65536 ? JSON.parse(json) : {};
    } catch {
        return {};
    }
}
function cellData(cell) {
    if (
        !cell ||
        typeof cell.id !== 'string' ||
        !cell.id.length ||
        cell.id.length > 512 ||
        ![1, 2].includes(cell.kind) ||
        typeof cell.language !== 'string' ||
        cell.language.length > 128 ||
        typeof cell.text !== 'string'
    )
        throw new Error('Invalid notebook cell');
    const data = new NotebookCellData(
        cell.kind,
        cell.text,
        cell.language || (cell.kind === 1 ? 'markdown' : 'plaintext')
    );
    data.metadata = metadata(cell.metadata);
    if (index(cell.executionOrder)) data.executionSummary = { executionOrder: cell.executionOrder };
    let remaining = MAX_OUTPUT;
    if (Array.isArray(cell.outputs))
        for (const output of cell.outputs.slice(0, 512)) {
            if (!Array.isArray(output?.items)) continue;
            const items = [];
            for (const item of output.items.slice(0, 256)) {
                if (!mime(item?.mime) || typeof item.data !== 'string') continue;
                const bytes = Buffer.from(item.data, 'base64');
                remaining -= bytes.length;
                if (remaining < 0 || bytes.toString('base64') !== item.data)
                    throw new Error('Invalid notebook output bytes');
                items.push(new NotebookCellOutputItem(bytes, item.mime));
            }
            if (items.length) data.outputs.push(new NotebookCellOutput(items, metadata(output.metadata)));
        }
    return data;
}
function outputData(cell) {
    let remaining = MAX_OUTPUT,
        encoded = 2500 * 1024;
    const outputs = [];
    for (const entry of cell.outputs.slice(0, 512)) {
        if (!Array.isArray(entry?.items)) continue;
        const items = [];
        for (const item of entry.items.slice(0, 256)) {
            if (!mime(item?.mime) || !(item.data instanceof Uint8Array)) continue;
            remaining -= item.data.byteLength;
            if (remaining < 0) throw new Error('Notebook output exceeded the 1 MiB cell limit.');
            items.push({ mime: item.mime, data: Buffer.from(item.data).toString('base64') });
        }
        if (!items.length) continue;
        const out = { items, metadata: metadata(entry.metadata) };
        encoded -= Buffer.byteLength(JSON.stringify(out));
        if (encoded < 0) throw new Error('Notebook output metadata exceeded its size limit.');
        outputs.push(out);
    }
    return outputs;
}
module.exports = function nativeNotebooks(host, api) {
    const records = new Map(),
        owned = new WeakMap(),
        ids = new WeakMap(),
        controllerKeys = new WeakMap();
    let next = 1,
        scheduled,
        closed = false;
    const managed = n => owned.has(n);
    const identity = r => ({ path: r.path, version: r.version });
    const send = (r, action, data = {}) => !closed && host.send('notebook', { ...identity(r), action, ...data });
    const keyOf = c => {
        if (!controllerKeys.has(c)) controllerKeys.set(c, next++);
        return controllerKeys.get(c);
    };
    function publish(r, force = false) {
        if (!r || r.notebook.isClosed) return;
        const items = api
            .matchingControllers(r.notebook)
            .filter(c => typeof c.value.executeHandler === 'function')
            .slice(0, 128)
            .map(c => ({
                key: keyOf(c),
                label: label(c.value.label || c.value.id),
                owner: label(c.owner),
                description: label(c.value.description),
                languages: Array.isArray(c.value.supportedLanguages)
                    ? c.value.supportedLanguages.slice(0, 128).map(v => label(v, 64))
                    : []
            }));
        const current = api.selected.get(r.notebook);
        const selected = current ? keyOf(current) : undefined;
        const data = { items, selected };
        const fingerprint = JSON.stringify(data);
        if (force || fingerprint !== r.previous) {
            send(r, 'controllers', data);
            r.previous = fingerprint;
        }
    }
    function changed() {
        if (closed || scheduled || !records.size) return;
        scheduled = setImmediate(() => {
            scheduled = undefined;
            for (const r of records.values()) publish(r);
        });
    }
    function selection(r, values, notify) {
        const ranges = values
            .slice(0, 128)
            .map(
                v =>
                    new NotebookRange(
                        Math.min(v.start, r.notebook.cellCount),
                        Math.min(v.end, r.notebook.cellCount)
                    )
            );
        if (!ranges.length) ranges.push(new NotebookRange(0, Math.min(1, r.notebook.cellCount)));
        if (!same(r.selections, ranges)) {
            r.selections = ranges;
            api.events.ChangeNotebookEditorSelection.fire({ notebookEditor: r.view, selections: ranges.slice() });
        }
        if (notify) send(r, 'reveal', { selected: ranges[0].start });
    }
    function view(r) {
        return {
            notebook: r.notebook,
            viewColumn: 1,
            get selection() {
                return r.selections[0];
            },
            set selection(v) {
                this.selections = [v];
            },
            get selections() {
                return r.selections.slice();
            },
            set selections(values) {
                selection(r, values, true);
            },
            get visibleRanges() {
                return [new NotebookRange(r.first, Math.min(r.first + 100, r.notebook.cellCount))];
            },
            revealRange(range) {
                r.first = Math.min(range.start, r.notebook.cellCount);
                api.events.ChangeNotebookEditorVisibleRanges.fire({
                    notebookEditor: this,
                    visibleRanges: this.visibleRanges
                });
                send(r, 'reveal', { selected: r.first });
            }
        };
    }
    function focus(r, req) {
        const total = r.notebook.cellCount;
        const i = Math.min(index(req.selected) ? req.selected : r.selections[0].start, Math.max(0, total - 1));
        selection(r, [new NotebookRange(i, Math.min(i + 1, total))], false);
        if (i < r.first || i >= r.first + 100) {
            r.first = i;
            api.events.ChangeNotebookEditorVisibleRanges.fire({
                notebookEditor: r.view,
                visibleRanges: r.view.visibleRanges
            });
        }
        if (req.active !== false) api.focusNotebook(r.view);
        else if (api.active() === r.view) api.focusNotebook(undefined);
    }
    function show(n, opts) {
        const r = owned.get(n);
        if (!r) return;
        if (!opts.preserveFocus) api.focusNotebook(r.view);
        selection(r, opts.selections || r.selections, true);
        return r.view;
    }
    function saved(r) {
        if (r.saved === r.version && !r.notebook.isDirty) return;
        r.saved = r.version;
        r.notebook.isDirty = false;
        for (const cell of r.notebook.getCells()) cell.document.isDirty = false;
        api.events.SaveNotebookDocument.fire(r.notebook);
    }
    async function save(n) {
        const r = owned.get(n);
        if (!r || r.job || !(await api.fireWill('SaveNotebookDocument', { notebook: n, reason: 1 }))) return false;
        const version = r.version;
        const ok = await host.request('notebook', { ...identity(r), action: 'saveRequest' });
        if (!ok || n.isClosed || version !== r.version) return false;
        saved(r);
        return true;
    }
    function update(r, req, cells) {
        const n = r.notebook;
        const old = n.getCells();
        const byId = new Map(old.map(c => [ids.get(c), c]));
        const cellChanges = [];
        const next = cells.map((data, i) => {
            const id = req.cells[i].id;
            let cell = byId.get(id);
            if (!cell || cell.kind !== data.kind || cell.document.languageId !== data.languageId) {
                cell = api.createCell(n, data);
            } else {
                const change = { cell };
                if (cell.document.getText() !== data.value) {
                    api.updateText(cell.document, { text: data.value, dirty: !!req.dirty });
                    change.document = cell.document;
                }
                if (!same(cell.outputs, data.outputs)) change.outputs = cell.outputs = data.outputs;
                if (!same(cell.metadata, data.metadata)) change.metadata = cell.metadata = data.metadata;
                if (cell.executionSummary?.executionOrder !== data.executionSummary?.executionOrder)
                    change.executionSummary = cell.executionSummary = data.executionSummary;
                if (Object.keys(change).length > 1) cellChanges.push(change);
            }
            cell.document.isDirty = !!req.dirty;
            cell.document._readOnly = true;
            ids.set(cell, id);
            return cell;
        });
        const retained = new Set(next);
        for (const cell of old) if (!retained.has(cell)) api.retire(cell.document);
        n._cells = next;
        const contentChanges = [];
        let start = 0,
            tail = 0;
        while (start < old.length && old[start] === next[start]) start++;
        while (
            tail < Math.min(old.length, next.length) - start &&
            old[old.length - 1 - tail] === next[next.length - 1 - tail]
        )
            tail++;
        if (start + tail !== old.length || start + tail !== next.length) {
            contentChanges.push({
                range: new NotebookRange(start, old.length - tail),
                addedCells: next.slice(start, next.length - tail),
                removedCells: old.slice(start, old.length - tail)
            });
        }
        const meta = metadata(req.metadata);
        const changes = { contentChanges, cellChanges };
        if (!same(n.metadata, meta)) changes.metadata = n.metadata = meta;
        n.isDirty = !!req.dirty;
        if (contentChanges.length || cellChanges.length || changes.metadata) api.notebookChange(n, changes, false);
    }
    async function sync(req, key, uri) {
        if (
            !Array.isArray(req.cells) ||
            req.cells.length > 512 ||
            new Set(req.cells.map(c => c?.id)).size !== req.cells.length ||
            Buffer.byteLength(JSON.stringify(req)) > 3 * 1024 * 1024
        )
            throw new Error('Notebook snapshot exceeds limits');
        const type = req.notebookType || 'jupyter-notebook';
        if (typeof type !== 'string' || !type.length || type.length > 256)
            throw new Error('Invalid notebook type');
        const cells = req.cells.map(cellData);
        let r = records.get(key);
        if (r && req.version < r.version) return;
        if (r?.job) {
            if (req.version === r.version) {
                focus(r, req);
                return;
            }
            cancel(r, 'Notebook changed during execution.');
        }
        if (r && r.notebook.notebookType !== type) {
            api.closeNotebook(r.notebook);
            r = undefined;
        }
        if (!r) {
            if (records.size >= 48) throw new Error('Too many visual notebooks');
            await host.activateFor('onNotebook:' + type, 'onNotebookSerializer:' + type);
            if (closed) return;
            const existing = api.notebooks.get(key);
            if (existing && (existing.isDirty || existing.notebookType !== type))
                throw new Error('An existing notebook has unsaved changes.');
            const n =
                existing ||
                (await api.openNotebookDocument(
                    uri,
                    { cells, metadata: metadata(req.metadata), dirty: !!req.dirty },
                    type
                ));
            r = {
                path: req.path,
                version: req.version,
                notebook: n,
                first: 0,
                selections: [new NotebookRange(0, Math.min(1, n.cellCount))]
            };
            records.set(key, r);
            owned.set(n, r);
            r.view = view(r);
            if (!existing)
                n.getCells().forEach((cell, i) => {
                    cell.document._readOnly = true;
                    cell.document.isDirty = !!req.dirty;
                    ids.set(cell, req.cells[i].id);
                });
            else update(r, req, cells);
        } else {
            r.version = req.version;
            update(r, req, cells);
        }
        focus(r, req);
        publish(r, true);
    }
    function finish(r, job, error) {
        if (!job || job !== r.job) return;
        r.job = undefined;
        clearTimeout(job.flushTimer);
        send(r, 'done', { ticket: job.ticket, error: error ? label(error.message || error, 2048) : undefined });
    }
    function failed(req, error) {
        host.send('notebook', {
            action: 'done',
            path: req.path,
            version: req.version,
            ticket: req.ticket,
            error: label(error.message || error, 2048)
        });
    }
    function cancel(r, message = 'Notebook execution canceled.') {
        const job = r.job;
        if (!job) return;
        job.canceling = true;
        api.interruptNotebook(r.notebook).catch(() => {});
        for (const cell of job.cells) {
            try {
                api.running.get(cell)?.cancel();
            } catch {
                /* The kernel may have ended it already. */
            }
        }
        finish(r, job, message);
    }
    function admit(record, cell) {
        const r = owned.get(cell.notebook);
        if (!r) return;
        if (!r.job || r.job.canceling || r.job.controller !== record || !r.job.cells.has(cell))
            throw new Error('No matching native notebook execution request');
    }
    function flush(r, job) {
        if (r.job !== job || job.canceling) return;
        clearTimeout(job.flushTimer);
        job.flushTimer = undefined;
        try {
            for (const [cell, state] of job.pending) {
                const summary = state === 'complete' ? cell.executionSummary : undefined;
                const current = api.running.get(cell)?.execution;
                const executionOrder = summary?.executionOrder ?? current?.executionOrder;
                let outputs;
                try {
                    outputs = outputData(cell);
                } catch (error) {
                    // Oversized output cannot poison every later start event.
                    // Restore the last output which the editor saw.
                    cell.outputs = job.accepted.get(cell) || [];
                    throw error;
                }
                job.accepted.set(
                    cell,
                    cell.outputs.map(o => new NotebookCellOutput(o.items.slice(), o.metadata))
                );
                send(r, 'cell', {
                    ticket: job.ticket,
                    id: ids.get(cell),
                    index: cell.index,
                    outputs,
                    executionOrder: index(executionOrder) ? executionOrder : undefined,
                    success: typeof summary?.success === 'boolean' ? summary.success : undefined,
                    state
                });
            }
            job.pending.clear();
        } catch (e) {
            cancel(r, e.message);
        }
    }
    function settle(r, job) {
        if (r.job !== job || job.canceling || !job.returned || [...job.cells].some(c => api.running.has(c)))
            return;
        flush(r, job);
        finish(r, job);
    }
    function cellEvent(cell, state) {
        const r = owned.get(cell.notebook),
            job = r?.job;
        if (!job || job.canceling || !job.cells.has(cell)) return;
        job.pending.set(cell, state === 'update' ? 'running' : state);
        if (state === 'running' || state === 'complete') {
            flush(r, job);
            if (state === 'complete') queueMicrotask(() => settle(r, job));
        } else if (!job.flushTimer) {
            job.flushTimer = setTimeout(() => flush(r, job), 40).unref();
        }
    }
    function choose(r, controller) {
        if (r.job) throw new Error('A notebook execution is already active.');
        const record = api.matchingControllers(r.notebook).find(record => keyOf(record) === controller);
        if (!record || typeof record.value.executeHandler !== 'function')
            throw new Error('The selected notebook controller is no longer available.');
        api.selectController(r.notebook, record);
        publish(r);
        return record;
    }
    function run(r, req) {
        if (
            !index(req.ticket) ||
            !Array.isArray(req.indices) ||
            !req.indices.length ||
            req.indices.length > 512 ||
            req.indices.some(i => !index(i) || i >= r.notebook.cellCount)
        )
            throw new Error('Invalid notebook execution request');
        const cells = new Set(req.indices.map(i => r.notebook.cellAt(i)).filter(c => c.kind === 2));
        if (!cells.size) throw new Error('Select at least one code cell.');
        const controller = choose(r, req.controller);
        const job = { controller, ticket: req.ticket, cells, pending: new Map(), accepted: new Map() };
        r.job = job;
        // Never block the control queue behind the kernel. Interrupt, close
        // and a newer document revision must remain responsive.
        api.runCells(r.notebook, [...cells]).then(
            () => {
                job.returned = true;
                settle(r, job);
            },
            e => {
                if (r.job === job) cancel(r, e?.message || 'Notebook controller failed.');
            }
        );
    }
    function removed(n) {
        const r = owned.get(n);
        if (!r) return;
        cancel(r, 'Notebook closed.');
        records.delete(api.uriKey(n.uri));
        owned.delete(n);
    }
    async function control(req) {
        if (!host.supports('notebooks') || closed) return;
        if (typeof req.path !== 'string' || !path.isAbsolute(req.path) || !index(req.version))
            throw new Error('Invalid notebook identity');
        const uri = Uri.file(req.path),
            key = api.uriKey(uri),
            r = records.get(key);
        if (req.action === 'close') {
            if (r && req.version >= r.version) api.closeNotebook(r.notebook);
            return;
        }
        if (req.action === 'sync') {
            const actual = fs.realpathSync(req.path);
            if (!host.roots.some(dir => api.within(fs.realpathSync(dir), actual)))
                throw new Error('Notebook outside trusted workspace');
            return sync(req, key, uri);
        }
        if (!r || r.version !== req.version || r.notebook.isClosed) {
            if (req.action === 'run' || req.action === 'cancel') failed(req, 'Notebook changed before execution.');
            return;
        }
        switch (req.action) {
            case 'focus':
                return focus(r, req);
            case 'save':
                return saved(r);
            case 'select':
                if (req.controller == null && !r.job) {
                    api.selectController(r.notebook);
                    publish(r);
                    return;
                }
                choose(r, req.controller);
                return;
            case 'run':
                return run(r, req);
            case 'cancel':
                if (r.job && r.job.ticket === req.ticket) cancel(r);
                else failed(req, 'No matching active execution.');
        }
    }
    let pending = Promise.resolve();
    function receive(req) {
        pending = pending
            .then(() => control(req))
            .catch(e => {
                if (req.action === 'run' || req.action === 'cancel') failed(req, e);
                else host.failure(e, 'Notebook');
            });
        return pending;
    }
    function dispose() {
        closed = true;
        if (scheduled) clearImmediate(scheduled);
        for (const r of records.values()) cancel(r, 'Notebook closed.');
        records.clear();
    }
    return { receive, managed, changed, show, save, removed, admit, cellEvent, dispose };
};
