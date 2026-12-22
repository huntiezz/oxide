// Resource states remain provider-owned objects. Each native snapshot stores
// its own short-lived command handles; only text, icons and keys cross IPC.
'use strict';
const path = require('node:path');
const { Uri, ProgressLocation } = require('./extension-types.cjs');
const single = (value, n = 512) =>
    String(value?.value ?? value ?? '')
        .slice(0, n)
        .replace(/\p{Cc}/gu, ' ')
        .replace(/[\ud800-\udfff]/gu, '\ufffd');
const inputText = value =>
    String(value ?? '')
        .slice(0, 65536)
        .replace(/\r\n/g, '\n')
        .replace(/[\ud800-\udfff]/gu, '\ufffd');
const resourcePage = 100;
function observe(object, values, changed) {
    for (const [key, initial] of Object.entries(values)) {
        let value = initial;
        Object.defineProperty(object, key, {
            enumerable: true,
            get: () => value,
            set(next) {
                if (next === value && typeof next !== 'object') return;
                value = next;
                changed(key);
            }
        });
    }
}
module.exports = function createScm(host, window, workspace, builtins) {
    const sources = new Set(),
        actions = new Map(),
        itemKeys = new WeakMap();
    let next = 1,
        selected,
        watching = false,
        timer,
        seq = 0,
        stopped = false,
        menus;
    const native = () => !stopped && host.supports('scm');
    const send = (action, body) => {
        if (native()) host.send('scm', { action, ...body });
    };
    const fallback = { value: '', placeholder: '', enabled: true, visible: true };
    const keyOf = o => {
        if (!itemKeys.has(o)) itemKeys.set(o, next++);
        return itemKeys.get(o);
    };
    const icon = (owner, value) => host.icon(owner, value);
    function changed() {
        if (!native() || !watching || timer) return;
        timer = setTimeout(() => {
            timer = undefined;
            publish();
        }, 35).unref();
    }
    function disposeStatus(entry) {
        for (const item of entry?.status || []) item.dispose();
        if (entry) entry.status = [];
    }
    function showStatus(entry) {
        if (!native() || !host.supports('statusBar') || !entry || selected !== entry) return;
        disposeStatus(entry);
        const commands = entry.source.statusBarCommands;
        if (!Array.isArray(commands)) return;
        for (const command of commands.slice(0, 8)) {
            if (!command?.title) continue;
            const item = host.runAs(entry.owner, () =>
                host.statusItem('scm-' + entry.key + '-' + entry.status.length, 1, 100 - entry.status.length)
            );
            item.text = single(command.title);
            item.name = single(entry.source.label);
            item.tooltip = single(command.tooltip || entry.source.label, 1024);
            item.command = command;
            item.show();
            entry.status.push(item);
        }
    }
    function select(entry) {
        if (entry === selected) return;
        const old = selected;
        disposeStatus(old);
        selected = entry;
        old?.selection.fire(false);
        showStatus(entry);
        entry?.selection.fire(true);
        if (watching) send('selection', { provider: entry?.key });
    }
    function packet(entry) {
        const { box, revision, ack, validation } = entry;
        return {
            revision,
            ack,
            visible: !!box.visible,
            enabled: !!box.enabled,
            value: box.value,
            placeholder: single(box.placeholder),
            validation
        };
    }
    function pushInput(entry) {
        if (native() && watching && sources.has(entry))
            send('input', { provider: entry.key, input: packet(entry) });
    }
    function renderValidation(result) {
        if (!result) return;
        const message = single(result.message, 2048);
        if (message) return { message, type: [0, 1, 2].includes(result.type) ? result.type : 2 };
    }
    async function validate(entry, at) {
        const nonce = ++entry.validationKey;
        const box = entry.box;
        clearTimeout(entry.validationTimer);
        if (typeof box.validateInput !== 'function') return entry.validation?.type !== 0;
        const result = await host.runAs(entry.owner, () =>
            box.validateInput(
                box.value,
                Math.max(0, Math.min(box.value.length, Number.isSafeInteger(at) ? at : box.value.length))
            )
        );
        if (nonce !== entry.validationKey || !sources.has(entry)) return false;
        entry.validation = renderValidation(result);
        pushInput(entry);
        return entry.validation?.type !== 0;
    }
    function input(entry, value, revision, serial, at) {
        const fromUI = serial !== undefined;
        if (
            fromUI &&
            (revision !== entry.revision ||
                !Number.isSafeInteger(serial) ||
                serial <= entry.ack ||
                !entry.box.visible ||
                !entry.box.enabled)
        ) {
            pushInput(entry);
            return false;
        }
        if (fromUI) entry.ack = serial;
        const next = inputText(value);
        if (next === entry.text) {
            if (fromUI) pushInput(entry);
            return true;
        }
        entry.validation = undefined;
        entry.validationKey++;
        clearTimeout(entry.validationTimer);
        if (!fromUI) entry.revision++;
        entry.text = next;
        entry.document?.update(next);
        entry.change.fire(next);
        pushInput(entry);
        if (fromUI && typeof entry.box.validateInput === 'function') {
            entry.validationTimer = setTimeout(
                () => validate(entry, at).catch(err => host.failure(err, 'Source Control')),
                115
            ).unref();
        }
        return true;
    }
    function createSourceControl(id, label, rootUri, iconPath, parent) {
        if (typeof id !== 'string' || !id || id.length > 512 || typeof label !== 'string')
            throw new Error('Invalid source control identifier or label');
        const owner = host.owner(),
            groups = new Map();
        const parentEntry = parent && [...sources].find(e => e.source === parent && e.owner === owner);
        if (parent && !parentEntry) throw new TypeError('Expected an active parent source control');
        const entry = {
            key: next++,
            owner,
            groups,
            revision: 1,
            ack: 0,
            text: '',
            validationKey: 0,
            status: [],
            disposeParent: new host.EventEmitter(),
            parent: parentEntry,
            selection: new host.EventEmitter(),
            change: new host.EventEmitter(),
            pending: false
        };
        const box = (entry.box = {
            get value() {
                return entry.text;
            },
            set value(value) {
                input(entry, value);
            },
            get document() {
                return entry.document?.doc;
            },
            onDidChange: entry.change.event,
            showValidationMessage(message, type) {
                entry.validationKey++;
                clearTimeout(entry.validationTimer);
                entry.validation = renderValidation({ message, type });
                pushInput(entry);
            }
        });
        observe(box, { placeholder: '', enabled: true, visible: true, validateInput: undefined }, () =>
            pushInput(entry)
        );
        const source = (entry.source = {
            id,
            label,
            rootUri,
            inputBox: box,
            get selected() {
                return selected === entry;
            },
            onDidChangeSelection: entry.selection.event,
            onDidDisposeParent: entry.disposeParent.event,
            createResourceGroup(id, label, options = {}) {
                if (!sources.has(entry)) throw new Error('Source control has been disposed');
                if (groups.has(id)) throw new Error('Duplicate resource group: ' + id);
                const group = {
                    id,
                    dispose() {
                        if (groups.get(id) !== group) return;
                        groups.delete(id);
                        changed();
                    }
                };
                observe(
                    group,
                    {
                        label,
                        resourceStates: [],
                        hideWhenEmpty: false,
                        contextValue: undefined,
                        multiDiffEditorEnableViewChanges: !!options.multiDiffEditorEnableViewChanges
                    },
                    changed
                );
                groups.set(id, group);
                changed();
                return group;
            },
            dispose() {
                if (!sources.delete(entry)) return;
                for (const child of [...sources]) {
                    if (child.parent !== entry) continue;
                    child.parent = undefined;
                    child.disposeParent.fire();
                }
                if (selected === entry) select([...sources][0]);
                groups.clear();
                clearTimeout(entry.validationTimer);
                entry.document?.dispose();
                entry.selection.dispose();
                entry.disposeParent.dispose();
                entry.change.dispose();
                disposeStatus(entry);
                changed();
                host.changed();
            }
        });
        observe(
            source,
            {
                count: undefined,
                commitTemplate: undefined,
                acceptInputCommand: undefined,
                statusBarCommands: undefined,
                actionButton: undefined,
                contextValue: undefined,
                activeRepositoryName: undefined,
                iconPath
            },
            key => {
                if (key === 'statusBarCommands') showStatus(entry);
                if (key === 'commitTemplate' && !box.value && typeof source.commitTemplate === 'string')
                    box.value = source.commitTemplate;
                changed();
            }
        );
        sources.add(entry);
        if (native()) {
            const uri = Uri.from({
                scheme: 'vscode-scm',
                path: id + '/scm' + entry.key + '/input',
                query: rootUri ? 'rootUri=' + encodeURIComponent(rootUri.toString()) : ''
            });
            entry.document = host.scmDocument(uri);
            if (!selected) select(entry);
            changed();
        }
        host.changed();
        return source;
    }
    function buildMenus() {
        const commands = new Map(),
            rules = new Map();
        for (const [owner, ext] of host.registry) {
            if (ext.manifestOnly) continue;
            for (const cmd of [].concat(ext.packageJSON.contributes?.commands || []))
                if (cmd?.command) commands.set(cmd.command, { owner, cmd });
        }
        for (const ext of host.registry.values()) {
            if (ext.manifestOnly) continue;
            for (const [location, items] of Object.entries(ext.packageJSON.contributes?.menus || {})) {
                if (!location.startsWith('scm/') || !Array.isArray(items)) continue;
                if (!rules.has(location)) rules.set(location, []);
                const list = rules.get(location);
                for (const row of items) {
                    const command = commands.get(row?.command);
                    if (!command || list.length >= 512) continue;
                    const [group, num] = String(row.group || '').split('@');
                    const inline = group === 'inline' || group === 'navigation';
                    list.push({ ...command, group, inline, order: Number(num) || 0, when: row.when });
                }
            }
        }
        for (const ruleset of rules.values())
            ruleset.sort(
                (a, b) =>
                    Number(b.inline) - Number(a.inline) || a.group.localeCompare(b.group) || a.order - b.order
            );
        return rules;
    }
    function offered(entry, locations, group, row) {
        const { source } = entry;
        const uri = row?.resourceUri || source.rootUri;
        const ctx = {
            scmProvider: source.id,
            scmProviderContext: source.contextValue,
            scmProviderRootUri: source.rootUri?.toString(),
            scmProviderHasRootUri: !!source.rootUri,
            scmResourceGroup: group?.id,
            scmResourceGroupState: group?.contextValue,
            scmResourceState: row?.contextValue,
            multiDiffEditorEnableViewChanges: !!group?.multiDiffEditorEnableViewChanges,
            resourceScheme: uri?.scheme,
            resource: uri?.toString(),
            resourceFilename: uri && path.posix.basename(uri.path),
            resourcePath: uri?.fsPath,
            resourceExtname: uri && path.posix.extname(uri.path),
            resourceDirname: uri && path.dirname(uri.fsPath)
        };
        const items = [],
            seen = new Set();
        for (const location of locations) {
            for (const rule of menus.get(location) || []) {
                const { cmd, owner, inline, when } = rule;
                if (seen.has(cmd.command) || !host.visibleClause(when, ctx)) continue;
                seen.add(cmd.command);
                const enabled = host.visibleClause(cmd.enablement, ctx);
                const call = async selection => {
                    if (!host.visibleClause(when, ctx) || !host.visibleClause(cmd.enablement, ctx)) return;
                    const args = row ? [row, ...selection.filter(r => r !== row)] : [group || source];
                    await host.runAs(owner, () => host.invoke(cmd.command, ...args));
                };
                const key = next++;
                actions.set(key, { entry, group, row, call, enabled });
                items.push({
                    key,
                    enabled,
                    inline,
                    title: single(cmd.title || cmd.command),
                    icon: icon(owner, cmd.icon)
                });
                if (items.length >= 24) return items;
            }
        }
        return items;
    }
    function direct(entry, cmd, enabled = true, accept = false, active = () => true) {
        if (!cmd || typeof cmd.command !== 'string' || !cmd.command) return;
        const key = next++;
        actions.set(key, {
            entry,
            enabled,
            accept,
            active,
            call: () => host.runAs(entry.owner, () => host.invoke(cmd.command, ...(cmd.arguments || [])))
        });
        return { key, title: single(cmd.title || cmd.command), enabled, icon: icon(entry.owner, cmd.icon) };
    }
    function resource(entry, group, row) {
        const uri = row?.resourceUri;
        if (!uri?.path) return;
        const pathName =
            entry.source.rootUri?.scheme === uri.scheme
                ? path.posix.relative(entry.source.rootUri.path, uri.path)
                : workspace.asRelativePath(uri);
        const description = path.posix.dirname(pathName.replace(/\\/g, '/'));
        const decoration = row.decorations;
        const value = decoration?.iconPath;
        const primary = icon(entry.owner, value);
        const dark = icon(entry.owner, decoration?.dark?.iconPath);
        const light = icon(entry.owner, decoration?.light?.iconPath);
        const key = keyOf(row);
        entry.rows.set(key, { row, group });
        return {
            key,
            label: single(path.posix.basename(uri.path)),
            description: description === '.' ? '' : single(description),
            tooltip: single(decoration?.tooltip, 1024),
            strike: !!decoration?.strikeThrough,
            faded: !!decoration?.faded,
            icon: primary,
            dark,
            light,
            actions: offered(entry, ['scm/resourceState/context'], group, row)
        };
    }
    function snapshot(entry, budget) {
        const { source } = entry;
        const action = source.actionButton;
        const acceptCommand = () =>
            source.actionButton?.command || (entry.box.visible ? source.acceptInputCommand : undefined);
        const cmd = acceptCommand();
        const active = () => cmd === acceptCommand();
        const accept = direct(entry, cmd, action?.enabled !== false, true, active);
        const extra = [];
        for (const candidate of (action?.secondaryCommands || []).flat().slice(0, 16)) {
            const button = direct(
                entry,
                candidate,
                action.enabled !== false,
                true,
                () => action === source.actionButton
            );
            if (button) extra.push(button);
        }
        const actions = offered(entry, ['scm/title', 'scm/sourceControl', 'scm/sourceControl/context']);
        for (const command of (source.statusBarCommands || []).slice(0, 8)) {
            const button = direct(entry, command, true, false, () => source.statusBarCommands?.includes(command));
            if (button) actions.push(button);
        }
        let total = 0;
        const groups = [];
        entry.rows = new Map();
        for (const group of entry.groups.values()) {
            const resources = Array.isArray(group.resourceStates) ? group.resourceStates : [];
            if (group.hideWhenEmpty && !resources.length) continue;
            total += resources.length;
            if (groups.length >= 64 || budget.bytes < 1024) {
                budget.truncated = true;
                continue;
            }
            const key = keyOf(group),
                labels = offered(entry, ['scm/resourceGroup/context'], group);
            const start = Math.min(entry.pages?.get(key) || 0, Math.max(0, resources.length - 1));
            const offset = start - (start % resourcePage);
            const section = {
                key,
                label: single(group.label),
                count: resources.length,
                start: offset,
                more: resources.length > offset + resourcePage,
                actions: labels,
                items: []
            };
            budget.bytes -= Buffer.byteLength(JSON.stringify(section));
            for (const item of resources.slice(offset, offset + resourcePage)) {
                if (budget.bytes <= 0) {
                    budget.truncated = true;
                    break;
                }
                const row = resource(entry, group, item);
                if (!row) continue;
                budget.bytes -= Buffer.byteLength(JSON.stringify(row));
                section.items.push(row);
            }
            groups.push(section);
        }
        const root = source.rootUri?.path;
        return {
            key: entry.key,
            label: single(source.label),
            id: single(source.id),
            owner: single(entry.owner),
            root: root ? single(path.posix.basename(root)) : '',
            selected: selected === entry,
            icon: icon(entry.owner, source.iconPath),
            count:
                Number.isSafeInteger(source.count) && source.count >= 0 ? Math.min(source.count, 99999999) : total,
            input: packet(entry),
            accept,
            extra,
            actions,
            groups
        };
    }
    function publish() {
        if (!watching || !native()) return;
        if (!menus) menus = buildMenus();
        clearTimeout(timer);
        timer = undefined;
        seq = next++;
        actions.clear();
        const budget = { bytes: 2500 * 1024, truncated: false };
        const providers = [];
        let remaining = 3500 * 1024;
        for (const entry of sources) {
            if (providers.length >= 48 || remaining < 1024) {
                budget.truncated = true;
                break;
            }
            const provider = snapshot(entry, budget);
            remaining -= Buffer.byteLength(JSON.stringify(provider));
            if (remaining < 0) {
                budget.truncated = true;
                break;
            }
            providers.push(provider);
        }
        send('snapshot', { seq, providers, truncated: budget.truncated });
    }
    async function receive(req) {
        if (!native()) return;
        if (req.action === 'watch') {
            watching = req.visible === true;
            if (!watching) {
                actions.clear();
                seq = 0;
                for (const entry of sources) entry.rows?.clear();
                return;
            }
            if (!sources.size) await host.activateFor('onView:workbench.scm', 'onView:scm');
            publish();
            return;
        }
        if (!watching) return;
        if (req.action === 'refresh') {
            publish();
            return;
        }
        const entry = [...sources].find(e => e.key === req.provider);
        if (!entry) return;
        if (req.action === 'select') {
            select(entry);
            return;
        }
        if (req.action === 'input') {
            if (
                typeof req.value !== 'string' ||
                req.value.length > 65536 ||
                !Number.isSafeInteger(req.serial) ||
                req.serial < 1
            )
                return;
            input(entry, req.value, req.revision, req.serial, req.cursor);
            return;
        }
        if (req.action === 'clearValidation') {
            entry.validation = undefined;
            entry.validationKey++;
            clearTimeout(entry.validationTimer);
            pushInput(entry);
            return;
        }
        if (!seq || req.seq !== seq || entry.pending) return;
        const valid = (group, row) =>
            sources.has(entry) &&
            watching &&
            seq === req.seq &&
            (!group || (entry.groups.get(group.id) === group && (!row || group.resourceStates.includes(row))));
        if (req.action === 'page') {
            const group = [...entry.groups.values()].find(g => keyOf(g) === req.group);
            if (
                !group ||
                !Number.isSafeInteger(req.start) ||
                req.start < 0 ||
                req.start > group.resourceStates.length
            )
                return;
            entry.pages ??= new Map();
            entry.pages.set(req.group, req.start);
            publish();
            return;
        }
        select(entry);
        let run;
        if (req.action === 'open') {
            const item = entry.rows?.get(req.key);
            if (!item || !valid(item.group, item.row)) return;
            const cmd = item.row.command;
            run = () =>
                host.runAs(entry.owner, () =>
                    cmd
                        ? host.invoke(cmd.command, ...(cmd.arguments || []))
                        : window.showTextDocument(item.row.resourceUri, { preserveFocus: !!req.preserveFocus })
                );
        } else if (req.action === 'command') {
            const handle = actions.get(req.key);
            if (
                !handle?.enabled ||
                handle.entry !== entry ||
                !valid(handle.group, handle.row) ||
                (handle.active && !handle.active())
            )
                return;
            const selection =
                Array.isArray(req.selection) && handle.row
                    ? req.selection
                          .slice(0, resourcePage)
                          .map(key => entry.rows?.get(key))
                          .filter(s => s && s.group === handle.group && valid(s.group, s.row))
                          .map(s => s.row)
                    : [];
            if (handle.accept) {
                const box = entry.box;
                if (
                    box.visible &&
                    (!box.enabled ||
                        req.revision !== entry.revision ||
                        req.serial !== entry.ack ||
                        req.value !== box.value)
                ) {
                    pushInput(entry);
                    return;
                }
                if (box.visible && !(await validate(entry, req.cursor))) return;
                if (!valid() || (handle.active && !handle.active()) || entry.pending) return;
            }
            run = () => handle.call(selection);
        }
        if (!run) return;
        entry.pending = true;
        send('busy', { provider: entry.key, busy: true });
        try {
            await run();
        } finally {
            entry.pending = false;
            if (watching) send('busy', { provider: entry.key, busy: false });
            changed();
        }
    }
    function dispose() {
        stopped = true;
        watching = false;
        clearTimeout(timer);
        actions.clear();
        for (const entry of sources) entry.source.dispose();
    }

    const invoke = command => host.invoke(command.command, ...(command.arguments || []));
    async function show() {
        if (native()) {
            send('focus', { provider: [...sources][0]?.key });
            return;
        }
        const choices = [...sources].map(entry => ({
            label: entry.source.label,
            description: entry.owner,
            entry
        }));
        const selected = choices.length === 1 ? choices[0] : await host.pick(choices, { title: 'Source Control' });
        if (!selected) return;
        const { source, groups } = selected.entry,
            box = source.inputBox;
        while (sources.has(selected.entry)) {
            const rows = [];
            if (box.visible && box.enabled)
                rows.push({ label: 'Edit Message', description: box.value || box.placeholder, input: true });
            if (source.acceptInputCommand && box.visible && box.enabled)
                rows.push({
                    label: source.acceptInputCommand.title,
                    description: box.value,
                    command: source.acceptInputCommand
                });
            for (const cmd of source.statusBarCommands || []) rows.push({ label: cmd.title, command: cmd });
            for (const group of groups.values()) {
                for (const resource of group.resourceStates)
                    rows.push({
                        label: workspace.asRelativePath(resource.resourceUri),
                        description: group.label,
                        detail: resource.decorations?.tooltip || '',
                        resource
                    });
            }
            if (!rows.length) return host.message('info', 'No source control changes.');
            const picked = await host.pick(rows, { title: source.label });
            if (!picked) return;
            if (picked.input) {
                const value = await host.input({
                    title: source.label,
                    placeHolder: box.placeholder,
                    value: box.value || source.commitTemplate || ''
                });
                if (value !== undefined) box.value = value;
            } else if (picked.command) return invoke(picked.command);
            else if (picked.resource?.command) return invoke(picked.resource.command);
            else if (picked.resource) return window.showTextDocument(picked.resource.resourceUri);
        }
    }
    builtins.set('oxide.scm.open', show);
    builtins.set('oxide.scm.originalResource', async uri => {
        const source = new host.CancellationTokenSource();
        try {
            for (const entry of sources) {
                const result = await entry.source.quickDiffProvider?.provideOriginalResource(uri, source.token);
                if (result) return result;
            }
        } finally {
            source.dispose();
        }
    });
    window.withScmProgress = task =>
        window.withProgress({ location: ProgressLocation.SourceControl, title: 'Source Control' }, task);
    const scm = {
        createSourceControl,
        get inputBox() {
            return selected?.source.inputBox ?? [...sources][0]?.source.inputBox ?? fallback;
        }
    };
    return {
        scm,
        receive,
        changed,
        dispose,
        commands: () => (sources.size ? [['oxide.scm.open', 'Source Control: Open Extension Changes']] : [])
    };
};
