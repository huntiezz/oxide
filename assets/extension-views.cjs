// Contributed workbench views. Tree objects, command arguments, provider
// callbacks and menu enablement live in the host. A snapshot only hands
// transient row and action keys to the native renderer.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const text = (value, n = 512) => {
    const s = String(value?.value ?? value ?? '')
        .slice(0, n)
        .replace(/(?![\n\r\t])\p{Cc}/gu, '');
    return s.toWellFormed ? s.toWellFormed() : s.replace(/[\ud800-\udfff]/gu, '\ufffd');
};
const line = (value, n) => text(value, n).replace(/[\r\n\t]+/g, ' ');
const glyph = value => /^\$\(([\w-]+)(?:~\w+)?\)$/.exec(value)?.[1];
const validId = id => typeof id === 'string' && id.length > 0 && id.length <= 512 && !/\p{Cc}/u.test(id);

module.exports = function createViews(host, definitions, trees) {
    const live = new Map(),
        icons = new Map(),
        menus = new Map();
    const available = new Set(),
        waiting = new Map();
    let closed = false,
        previous = '',
        watching = new Set(),
        nextKey = 1,
        imageBudget = 4 * 1024 * 1024;
    const enabled = () => !closed && host.supports('treeViews');
    const emit = (action, data) => !closed && host.send('treeView', { action, ...data });
    const visible = (def, local) => host.visibleClause(def?.when, local);
    function fileImage(owner, value) {
        const ext = host.registry.get(owner);
        if (!ext || !value || !imageBudget) return;
        const name = typeof value === 'string' ? value : value.scheme === 'file' ? value.fsPath : undefined;
        if (!name || name.length > 4096 || !/\.(svg|png|jpg|jpeg|webp)$/i.test(name)) return;
        const file = path.resolve(ext.extensionPath, name),
            stamp = owner + '\0' + file;
        if (icons.has(stamp)) return icons.get(stamp);
        if (icons.size >= 256) return;
        icons.set(stamp, undefined);
        try {
            const actual = fs.realpathSync(file),
                relative = path.relative(ext.extensionPath, actual);
            if (path.isAbsolute(relative) || relative === '..' || relative.startsWith('..' + path.sep)) return;
            const stat = fs.statSync(actual);
            if (!stat.isFile() || stat.size > Math.min(imageBudget, 65536)) return;
            const bytes = fs.readFileSync(actual);
            if (bytes.length > Math.min(imageBudget, 65536)) return;
            imageBudget -= bytes.length;
            const key = nextKey++;
            icons.set(stamp, key);
            emit('icon', { key, data: bytes.toString('base64') });
            return key;
        } catch {
            return;
        }
    }
    function icon(owner, value) {
        if (!value) return;
        const id = typeof value === 'string' ? glyph(value) : value.id;
        if (id && /^[\w-]{1,128}$/.test(id)) return { glyph: id, color: line(value.color?.id, 128) };
        const dark = fileImage(owner, value.dark || value),
            light = fileImage(owner, value.light || value);
        if (dark || light) return { dark, light };
    }
    function menuData() {
        const all = new Map();
        for (const [owner, ext] of host.registry) {
            if (ext.manifestOnly) continue;
            const c = ext.packageJSON.contributes;
            for (const command of [].concat(c?.commands || []))
                if (validId(command?.command)) all.set(command.command, { command, owner });
        }
        for (const location of ['view/title', 'view/item/context']) {
            const rows = [];
            for (const ext of host.registry.values()) {
                if (ext.manifestOnly) continue;
                for (const menu of ext.packageJSON.contributes?.menus?.[location] || []) {
                    const entry = all.get(menu?.command);
                    if (!entry || rows.length === 512) continue;
                    const [group, order] = String(menu.group || '').split('@');
                    const inline = group === (location === 'view/title' ? 'navigation' : 'inline');
                    rows.push({ ...entry, menu, group, order: Number(order) || 0, inline });
                }
            }
            rows.sort(
                (a, b) =>
                    Number(b.inline) - Number(a.inline) || a.group.localeCompare(b.group) || a.order - b.order
            );
            menus.set(location, rows);
        }
    }
    function actions(view, row) {
        const item = row?.item,
            uri = item?.resourceUri;
        const local = { view, viewItem: item?.contextValue };
        if (uri)
            Object.assign(local, {
                resource: uri.toString(),
                resourceScheme: uri.scheme,
                resourceFilename: path.posix.basename(uri.path),
                resourceExtname: path.posix.extname(uri.path),
                resourceDirname: path.dirname(uri.fsPath),
                resourcePath: uri.fsPath
            });
        const seen = new Set(),
            result = [];
        for (const { command, owner, menu, inline } of menus.get(row ? 'view/item/context' : 'view/title') || []) {
            if (seen.has(command.command) || !visible(menu, local)) continue;
            seen.add(command.command);
            const enabled = host.visibleClause(command.enablement, local);
            const action = {
                key: nextKey++,
                title: line(command.title || command.command),
                icon: icon(owner, command.icon),
                inline,
                enabled
            };
            const invoke = async selected => {
                if (!visible(menu, local) || !host.visibleClause(command.enablement, local)) return;
                const args = row ? [row.node, selected.includes(row.node) ? selected : [row.node]] : [];
                await host.runAs(owner, () => host.invoke(command.command, ...args));
            };
            result.push({ action, invoke });
            if (result.length >= 24) break;
        }
        return result;
    }
    function welcome(id) {
        const entries = [],
            fallback = [];
        for (const [owner, ext] of host.registry) {
            if (ext.manifestOnly) continue;
            for (const entry of ext.packageJSON.contributes?.viewsWelcome || []) {
                if (entry?.view !== id || typeof entry.contents !== 'string') continue;
                if (entry.when === 'default') fallback.push({ entry, owner });
                else if (visible(entry, { view: id })) entries.push({ entry, owner });
            }
        }
        const lines = [],
            actions = [];
        for (const { entry, owner } of (entries.length ? entries : fallback).slice(0, 8)) {
            const contents = text(entry.contents, 2048)
                .replace(/\[([^\]\n]+)\]\(([^)\s]+)\)/g, (_, label, href) => {
                    if (actions.length === 12) return label;
                    const match = /^command:([\w.-]+)$/.exec(href);
                    if (!match) return label;
                    const command = match[1];
                    const action = {
                        key: nextKey++,
                        title: line(label),
                        enabled: host.visibleClause(entry.enablement, { view: id })
                    };
                    const invoke = async () => {
                        if (host.visibleClause(entry.enablement, { view: id }))
                            await host.runAs(owner, () => host.invoke(command));
                    };
                    actions.push({ action, invoke });
                    return '';
                })
                .trim();
            if (contents) lines.push(contents);
        }
        return { text: text(lines.join('\n\n'), 4096), actions };
    }
    function definition(id) {
        return definitions.get(id) || { id, owner: trees.get(id)?.owner, container: 'extension-views' };
    }
    function catalog() {
        if (!enabled()) return;
        const containers = new Map(),
            descriptions = new Map();
        for (const [owner, ext] of host.registry) {
            if (ext.manifestOnly) continue;
            for (const group of Object.values(ext.packageJSON.contributes?.viewsContainers || {})) {
                if (!Array.isArray(group)) continue;
                for (const item of group)
                    if (validId(item?.id))
                        descriptions.set(item.id, { owner, title: item.title, icon: item.icon });
            }
        }
        if (!menus.size) menuData();
        available.clear();
        let remaining = 768 * 1024;
        for (const id of new Set([...definitions.keys(), ...trees.keys()])) {
            if (!validId(id)) continue;
            const def = definition(id),
                tree = trees.get(id),
                view = tree?.view;
            if (!visible(def, { view: id }) || (def.type === 'webview' && !host.supports('webviewPreview')))
                continue;
            const name = validId(def.container) ? def.container : 'extension-views';
            if (!containers.has(name)) {
                if (containers.size >= 96) continue;
                const info = descriptions.get(name);
                const builtins = {
                    explorer: 'Explorer',
                    scm: 'Source Control',
                    debug: 'Run and Debug',
                    test: 'Testing',
                    remote: 'Remote Explorer',
                    'extension-views': 'Extension Views'
                };
                containers.set(name, {
                    id: name,
                    title: line(info?.title || builtins[name] || def.contextualTitle || name),
                    icon: icon(info?.owner || def.owner, info?.icon || def.icon),
                    views: []
                });
            }
            const group = containers.get(name);
            const badge =
                Number.isSafeInteger(view?.badge?.value) && view.badge.value > 0
                    ? Math.min(view.badge.value, 99999)
                    : undefined;
            const summary = {
                id,
                title: line(view?.title || def.name || id),
                description: line(view?.description),
                icon: icon(def.owner, def.icon),
                badge,
                badgeTooltip: line(view?.badge?.tooltip),
                webview: def.type === 'webview',
                hidden: def.visibility === 'hidden',
                collapsed: def.visibility === 'collapsed'
            };
            remaining -= Buffer.byteLength(JSON.stringify(summary)) + 512;
            if (remaining <= 0 || available.size >= 384) break;
            group.views.push(summary);
            available.add(id);
        }
        const list = [...containers.values()].filter(c => c.views.length);
        const snapshot = JSON.stringify(list);
        if (snapshot !== previous) {
            previous = snapshot;
            emit('catalog', { containers: list });
        }
        for (const [id, state] of live) {
            if (!available.has(id)) hide(id);
            else if (state.model) metadata(id);
        }
        for (const id of waiting.keys()) if (available.has(id)) focus(id);
    }
    function selectionFor(tree, rows) {
        const selected = new Set(tree?.view.selection);
        return rows.filter(r => selected.has(r.node)).map(r => r.handle);
    }
    function publish(id, state, tree, model, force = false) {
        if (closed || live.get(id) !== state || !watching.has(id) || tree !== trees.get(id)) return;
        const staged = [],
            entries = [],
            buttons = [],
            itemByKey = new Map();
        const header = actions(id);
        const empty = !model.length && !tree?.view.message && !state.error ? welcome(id) : { actions: [] };
        const message = text(state.error || tree?.view.message || empty.text, 4096);
        for (const action of [...header, ...empty.actions]) buttons.push({ ...action });
        let remaining = 1750 * 1024;
        for (const row of model) {
            const item = row.item,
                resource = item?.resourceUri;
            const menu = item ? actions(id, row) : [];
            const display = {
                key: row.handle,
                label: line(row.title ?? row.label, 1024),
                description: line(row.description, 1024),
                tooltip: text(row.detail, 2048),
                depth: row.depth || 0,
                branch: !!row.branch,
                expanded: !!row.open,
                checked: row.state == null ? undefined : !!row.state,
                icon: icon(tree?.owner, item?.iconPath),
                resource: resource ? line(path.posix.basename(resource.path), 256) : undefined,
                highlights: Array.isArray(item?.label?.highlights)
                    ? item.label.highlights
                          .slice(0, 20)
                          .filter(
                              pair => Array.isArray(pair) && pair.length === 2 && pair.every(Number.isSafeInteger)
                          )
                    : [],
                command: !!item?.command || !!row.move,
                actions: menu.map(m => m.action)
            };
            remaining -= Buffer.byteLength(JSON.stringify(display)) + 1;
            if (remaining < 0) break;
            entries.push(display);
            staged.push(row);
            itemByKey.set(row.handle, row);
            for (const action of menu) buttons.push({ ...action, row });
        }
        const target = waiting.get(id);
        const reveal =
            target &&
            staged.find(row => row.node === target.element || (target.key !== undefined && row.key === target.key))
                ?.handle;
        const payload = {
            id,
            rows: entries,
            message,
            actions: header.map(m => m.action),
            welcome: empty.actions.map(m => m.action),
            selection: selectionFor(tree, staged),
            multiple: !!tree?.multiple,
            collapse: !!tree?.collapse,
            reveal,
            focus: !!target?.focus
        };
        const fingerprint = JSON.stringify(payload, (k, v) => (k === 'key' ? undefined : v));
        if (!force && !target && state.fingerprint === fingerprint) return;
        if (target) waiting.delete(id);
        state.fingerprint = fingerprint;
        state.rows = staged;
        state.byKey = itemByKey;
        state.buttons = new Map(buttons.map(b => [b.action.key, b]));
        state.seq = nextKey++;
        emit('snapshot', { ...payload, seq: state.seq });
    }
    function metadata(id) {
        const state = live.get(id);
        if (!state?.model || state.refresh || state.metadata || state.pending) return;
        state.metadata = setTimeout(() => {
            state.metadata = undefined;
            if (live.get(id) !== state || state.refresh || state.pending) return;
            publish(id, state, trees.get(id), state.model);
        }, 24).unref();
    }
    function refresh(id) {
        const state = live.get(id);
        if (!state || !enabled()) return;
        state.seq = 0;
        state.stamp++;
        if (state.refresh) return;
        state.refresh = setTimeout(() => {
            state.refresh = undefined;
            build(id, state).catch(e => host.failure(e, id));
        }, 25).unref();
    }
    async function build(id, state) {
        if (closed || live.get(id) !== state || !available.has(id)) return;
        const stamp = state.stamp;
        state.pending = true;
        const current = () => !closed && state.stamp === stamp && live.get(id) === state;
        let model = [],
            error;
        try {
            if (!trees.has(id)) await host.activateFor('onView:' + id);
            if (!current()) return;
            const tree = trees.get(id);
            if (tree) {
                tree.visible(true);
                if (!current()) return;
                model = await tree.rows(true, current);
            }
        } catch (e) {
            error = 'Could not load view. ' + text(e?.message || e, 512);
        }
        if (!current()) return;
        const tree = trees.get(id),
            cache = new Map();
        for (const row of state.model || []) if (row.key !== undefined) cache.set(row.key, row.handle);
        for (const row of model) {
            row.handle = cache.get(row.key) || nextKey++;
            cache.delete(row.key);
        }
        state.pending = false;
        state.model = model;
        state.error = error;
        publish(id, state, tree, model, true);
    }
    function hide(id) {
        const state = live.get(id);
        if (!state) return;
        clearTimeout(state.refresh);
        clearTimeout(state.metadata);
        live.delete(id);
        trees.get(id)?.visible(false);
    }
    function watch(ids) {
        const next = new Set(
            ids.slice(0, 64).filter(id => available.has(id) && definition(id).type !== 'webview')
        );
        watching = next;
        for (const id of live.keys()) if (!next.has(id)) hide(id);
        for (const id of next)
            if (!live.has(id)) {
                live.set(id, { stamp: 0, seq: 0 });
                refresh(id);
            }
    }
    function focus(id) {
        const target = waiting.get(id);
        if (!target || target.sent) return;
        target.sent = true;
        emit('focus', { id, focus: target.focus });
        refresh(id);
    }
    function show(id, element, key, focus = true) {
        if (!enabled()) return false;
        waiting.set(id, { element, key, focus });
        catalog();
        return true;
    }
    function changed(id) {
        if (!enabled()) return;
        refresh(id);
    }
    function remove(id) {
        waiting.delete(id);
        refresh(id);
    }
    function first(container) {
        if (!enabled()) return;
        return [...available].find(id => definition(id).container === container);
    }
    async function receive(req) {
        if (!enabled()) return;
        if (req.action === 'watch' && Array.isArray(req.ids)) return watch(req.ids);
        const { id, action } = req;
        if (!available.has(id)) return;
        if (action === 'webview' && definition(id).type === 'webview') return host.invoke(id + '.focus');
        const state = live.get(id),
            tree = trees.get(id);
        if (!state) return;
        if (action === 'refresh') return refresh(id);
        if (!state.seq || state.seq !== req.seq) return;
        const row = state.byKey.get(req.key);
        const alive = () => live.get(id) === state && state.seq === req.seq && tree === trees.get(id);
        if (action === 'menu') {
            const button = state.buttons.get(req.actionKey);
            if (!button?.action.enabled || button.row !== row) return;
            return button.invoke(tree?.view.selection || []);
        }
        if (!tree || !tree.view.visible) return;
        if (action === 'collapse' && tree.collapse) return tree.collapseAll(state.rows);
        if (!row) return;
        if (action === 'tooltip') {
            if (row.hovered || row.detail || row.move) return;
            row.hovered = true;
            const item = await tree.resolve(row);
            if (!alive()) return;
            row.detail = text(item?.tooltip, 2048);
            if (row.detail) emit('tooltip', { id, seq: req.seq, key: req.key, tooltip: row.detail });
            return;
        }
        if (action === 'check' && row.state !== undefined) return tree.checkbox(row, state.rows);
        if (action === 'expand' && row.branch && typeof req.expanded === 'boolean')
            return tree.expand(row, req.expanded);
        if (!['invoke', 'selection'].includes(action)) return;
        const requested = tree.multiple && Array.isArray(req.selection) ? req.selection.slice(0, 450) : [req.key];
        const selected = [...new Set(requested)].map(k => state.byKey.get(k)).filter(r => r && !r.move);
        tree.select(selected.map(r => r.node));
        if (action === 'selection' || !alive()) return;
        if (row.move) return tree.move(row.move);
        if (row.branch && !row.item?.command) return tree.expand(row, !row.open);
        const item = await tree.resolve(row);
        if (alive() && item?.command)
            await host.runAs(tree.owner, () =>
                host.invoke(item.command.command, ...(item.command.arguments || []))
            );
    }
    function dispose() {
        closed = true;
        watch([]);
        waiting.clear();
    }
    return { catalog, receive, show, changed, remove, dispose, first, icon };
};
