// Oxide extension host. Launched by the Rust workbench only for explicitly
// enabled extensions in a trusted workspace. A Node process isolates extension
// stalls from the editor, but it does not sandbox third-party JavaScript.
// Stdin and stdout are JSON lines. Document offsets count UTF-16 code units.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { createHash, randomUUID } = require('node:crypto');
const { AsyncLocalStorage } = require('node:async_hooks');
const Module = require('node:module');
const readline = require('node:readline');
const wire = process.stdout.write.bind(process.stdout);
// Console output from extensions must never be confused with protocol messages.
process.stdout.write = process.stderr.write.bind(process.stderr);
const send = (op, data = {}) => {
    const line = JSON.stringify({ op, ...data });
    if (Buffer.byteLength(line) >= 8 * 1024 * 1024)
        throw new Error('Extension result exceeds the workbench message limit');
    return wire(line + '\n');
};
const message = (level, text) => send('message', { level, text: String(text).slice(0, 4096) });
function failure(err, where = 'Extension host') {
    message('error', where + ': ' + (err?.message || String(err)));
}
process.on('unhandledRejection', error => failure(error));
process.stdout.on('error', () => process.exit(1));

const registry = new Map(),
    commandTable = new Map();
// This label helps identify the caller in an interactive consent prompt.
// The Node process and its extensions share permissions. It is not a security boundary.
const caller = new AsyncLocalStorage();
function callback(fn, self) {
    const owner = caller.getStore();
    return (...args) => caller.run(owner, () => fn.apply(self, args));
}
function ownedProvider(provider) {
    const owner = caller.getStore();
    const wrapped = new Map();
    return new Proxy(Object.create(null), {
        get(_, key) {
            const method = provider[key];
            if (typeof method !== 'function') return method;
            if (!wrapped.has(method))
                wrapped.set(method, (...args) => caller.run(owner, () => method.apply(provider, args)));
            return wrapped.get(method);
        }
    });
}
let root,
    storage,
    folder,
    supportsPrompt,
    stopping = false;
const within = (base, file) => {
    const relative = path.relative(base, file);
    return !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith('..' + path.sep);
};

class Disposable {
    constructor(fn) {
        this._fn = fn;
    }
    dispose() {
        const fn = this._fn;
        this._fn = undefined;
        fn?.();
    }
    static from(...items) {
        return new Disposable(() => {
            for (const item of items) {
                try {
                    item?.dispose();
                } catch (error) {
                    failure(error);
                }
            }
        });
    }
}
class EventEmitter {
    constructor() {
        this.listeners = new Set();
        this.event = (fn, self, disposables) => {
            const listener = callback(fn, self);
            this.listeners.add(listener);
            const d = new Disposable(() => this.listeners.delete(listener));
            disposables?.push(d);
            return d;
        };
    }
    fire(data) {
        for (const fn of [...this.listeners]) {
            try {
                Promise.resolve(fn(data)).catch(error => failure(error));
            } catch (error) {
                failure(error);
            }
        }
    }
    dispose() {
        this.listeners.clear();
    }
}
class CancellationTokenSource {
    constructor() {
        this._emitter = new EventEmitter();
        this.token = { isCancellationRequested: false, onCancellationRequested: this._emitter.event };
    }
    cancel() {
        if (this.token.isCancellationRequested) return;
        this.token.isCancellationRequested = true;
        this._emitter.fire();
    }
    dispose() {
        this._emitter.dispose();
    }
}
const never = new EventEmitter().event;

const defaults = new Map([
    ['telemetry.telemetryLevel', 'off'],
    ['telemetry.enableTelemetry', false],
    ['telemetry.enableCrashReporter', false]
]);

function state(file) {
    let values = Object.create(null);
    try {
        Object.assign(values, JSON.parse(fs.readFileSync(file, 'utf8')));
    } catch (err) {
        if (err.code !== 'ENOENT') failure(err, 'Could not load extension state');
    }
    return {
        get: (name, fallback) => (Object.hasOwn(values, name) ? values[name] : fallback),
        keys: () => Object.keys(values),
        async update(name, value) {
            const updated = Object.assign(Object.create(null), values);
            if (value === undefined) delete updated[name];
            else updated[name] = value;
            const data = JSON.stringify(updated);
            fs.mkdirSync(path.dirname(file), { recursive: true });
            const tmp = file + '.' + randomUUID() + '.tmp';
            fs.writeFileSync(tmp, data);
            fs.renameSync(tmp, file);
            values = updated;
        },
        setKeysForSync() {} // Oxide has no cloud sync.
    };
}
const types = require('./extension-types.cjs');
const { Uri, Position, Selection, SnippetString } = types;
const features = new Set(),
    requests = new Map(),
    contexts = new Map();
let windowState = Object.freeze({ focused: true, active: true });
const supports = feature => features.has(feature);
let promptKey = 0;
async function request(op, body) {
    if (stopping) return false;
    const key = ++promptKey;
    return new Promise((resolve, reject) => {
        const deadline = setTimeout(
            () => {
                requests.delete(key);
                reject(new Error('The workbench did not acknowledge ' + op));
            },
            [
                'dialog',
                'document',
                'clipboard',
                'terminal',
                'taskApproval',
                'secretApproval',
                'secretStorage',
                'messageAction',
                'preview',
                'external',
                'workspaceFolders',
                'notebook'
            ].includes(op)
                ? 120000
                : 15000
        ).unref();
        requests.set(key, ({ value, error }) => {
            clearTimeout(deadline);
            requests.delete(key);
            if (error) reject(new Error(error));
            else resolve(value);
        });
        try {
            send(op, { ...body, key });
        } catch (e) {
            clearTimeout(deadline);
            requests.delete(key);
            reject(e);
        }
    });
}
let folders = [],
    workspaceFile,
    folderUpdate = false;
const canonicalFolder = dir => {
    const value = fs.realpathSync(dir);
    return process.platform === 'win32' ? value.toLowerCase() : value;
};
function folderFor(file) {
    return folders
        .filter(f => within(f.uri.fsPath, file))
        .sort((a, b) => b.uri.fsPath.length - a.uri.fsPath.length)[0];
}
function setFolders(req, initial = false) {
    const input = supports('workspaceFolders') && req.folders ? req.folders : [{ path: root }];
    if (!Array.isArray(input) || !input.length) throw new Error('A trusted local folder is required');
    const seen = new Set(),
        before = new Map(folders.map(f => [canonicalFolder(f.uri.fsPath), f]));
    const previousRoots = new Set(before.keys());
    const added = [];
    const next = input.map((item, index) => {
        if (!path.isAbsolute(item.path) || !fs.statSync(item.path).isDirectory())
            throw new Error('Expected an absolute workspace folder');
        const key = canonicalFolder(item.path);
        if (seen.has(key)) throw new Error('Duplicate workspace folder');
        seen.add(key);
        const name = item.name || path.basename(item.path);
        const old = before.get(key);
        if (old && old.name === name) {
            before.delete(key);
            return old.index === index ? old : { uri: old.uri, name, index };
        }
        const value = { uri: Uri.file(item.path), name, index };
        added.push(value);
        return value;
    });
    if (supports('workspaceFolders') && req.workspaceFile !== undefined)
        workspaceFile =
            req.workspaceFile && path.isAbsolute(req.workspaceFile) ? Uri.file(req.workspaceFile) : undefined;
    folders = next;
    folder = next[0];
    if (!initial) {
        documents.reloadSettings();
        documents.events.ChangeWorkspaceFolders.fire({ added, removed: [...before.values()] });
        if (previousRoots.size !== seen.size || [...seen].some(key => !previousRoots.has(key)))
            documents.events.ChangeWorkspaceTrustedFolders.fire(undefined);
        scheduledCommands();
        workspaceContains().catch(error => failure(error));
    }
}
function updateWorkspaceFolders(start, deleteCount = 0, ...newFolders) {
    if (folderUpdate || !Number.isInteger(start) || start < 0 || start > folders.length) return false;
    deleteCount ??= 0;
    if (!Number.isInteger(deleteCount) || deleteCount < 0 || start + deleteCount > folders.length) return false;
    if ((!newFolders.length && !deleteCount) || folders.length - deleteCount + newFolders.length < 1) return false;
    if (newFolders.some(f => f?.uri?.scheme !== 'file' || (f.name !== undefined && typeof f.name !== 'string')))
        return false;
    const entries = newFolders.map(f => ({ path: f.uri.fsPath, name: f.name }));
    try {
        const dirs = folders.map(f => f.uri.fsPath);
        dirs.splice(start, deleteCount, ...entries.map(e => e.path));
        if (
            dirs.some(dir => !path.isAbsolute(dir) || !fs.statSync(dir).isDirectory()) ||
            new Set(dirs.map(canonicalFolder)).size !== dirs.length
        )
            return false;
    } catch {
        return false;
    }
    folderUpdate = true;
    // VS Code returns whether the change was submitted. Only the subsequent
    // trusted snapshot may change access, even if a command caller is waiting.
    request('workspaceFolders', { start, deleteCount, folders: entries, extension: bridge.owner() })
        .catch(() => message('warn', 'The workspace folder request could not be completed.'))
        .finally(() => {
            folderUpdate = false;
        });
    return true;
}
const bridge = {
    Disposable,
    EventEmitter,
    CancellationTokenSource,
    never,
    registry,
    defaults,
    state,
    send,
    message,
    failure,
    request,
    supports,
    activateFor,
    ownedProvider,
    visibleClause,
    owner: () => caller.getStore() ?? 'unknown',
    runAs: (id, fn) => caller.run(id, fn),
    changed: () => {
        if (!stopping) scheduledCommands();
    },
    get root() {
        return folder?.uri.fsPath || root;
    },
    get folder() {
        return folder;
    },
    get folders() {
        return folders.slice();
    },
    get roots() {
        return folders.map(f => f.uri.fsPath);
    },
    get workspaceFile() {
        return workspaceFile;
    },
    folderFor,
    updateWorkspaceFolders,
    folderStorage: folder =>
        path.join(
            workspaceStorage,
            'folders',
            createHash('sha256').update(canonicalFolder(folder.uri.fsPath)).digest('hex').slice(0, 24)
        ),
    get storage() {
        return storage;
    },
    get workspaceStorage() {
        return workspaceStorage;
    },
    wordPattern: lang => providers.wordPattern(lang),
    statusItem: (...args) => createStatusBarItem(...args),
    scmDocument: uri => documents.scmInput(uri),
    icon: (owner, value) => nativeViews.icon(owner, value),
    input: (opts, token) => prompt('input', opts, [], token),
    renderActions: (editor, cell) => previews.cellActions(editor, cell),
    pick: (items, opts, token) => prompt('pick', opts, items, token),
    confirm: async title => (await prompt('pick', { title }, ['Apply', 'Cancel'])) === 'Apply',
    invoke: (...args) => commands.executeCommand(...args)
};
const documents = require('./extension-workspace.cjs')(bridge);
const providers = require('./extension-providers.cjs')(bridge, documents);
const { workspace } = documents;
const { languages, query, cancelQueries, builtins } = providers;
const quick = require('./extension-quick-input.cjs')(
    bridge,
    () => ++promptKey,
    () => supportsPrompt && !stopping
);
const prompts = new Map();
async function prompt(kind, options, items = [], token) {
    if (supports('quickInput')) return quick.prompt(kind, options, items, token);
    items = await items;
    if (!supportsPrompt || stopping || token?.isCancellationRequested) return;
    if (options.password) throw new Error('Password prompts are unavailable in this host');
    const key = ++promptKey;
    const value = await new Promise(resolve => {
        const choices = items.slice(0, 1000).map(item =>
            typeof item === 'string'
                ? { label: item, description: '', detail: '' }
                : {
                      label: item.label ?? item.title ?? '',
                      description: item.description ?? '',
                      detail: item.detail ?? ''
                  }
        );
        const cancel = token?.onCancellationRequested?.(() => reply({ key, value: null }));
        prompts.set(key, v => {
            cancel?.dispose();
            resolve(v);
        });
        send('prompt', {
            key,
            kind,
            title: options.title || options.prompt || '',
            placeholder: options.placeHolder || '',
            value: options.value || '',
            items: choices
        });
    });
    if (value == null) return;
    if (kind === 'pick') return options.canPickMany ? [items[value]] : items[value];
    if (options.validateInput) {
        const validation = await options.validateInput(value);
        if (typeof validation === 'string' || validation?.severity === 3) {
            message('warn', validation.message ?? validation);
            return prompt(kind, { ...options, value }, items, token);
        }
    }
    return value;
}
function reply({ key, value }) {
    const resolve = prompts.get(key);
    prompts.delete(key);
    resolve?.(value);
}
const showMessage =
    level =>
    async (text, ...items) => {
        const options = items[0] && typeof items[0] === 'object' && !items[0].title ? items.shift() : {};
        if (supportsPrompt && supports('messageActions') && (items.length || options.modal)) {
            const actions = items.map(item => {
                const title = typeof item === 'string' ? item : item?.title;
                if (typeof title !== 'string' || !title.trim() || title.length > 2048)
                    throw new TypeError('Expected a message action title');
                return { title, close: !!item?.isCloseAffordance };
            });
            if (actions.length > 128) throw new RangeError('Too many message actions');
            const selected = await request('messageAction', {
                level,
                text: String(text).slice(0, 8192),
                extension: bridge.owner(),
                modal: !!options.modal,
                detail:
                    options.modal && typeof options.detail === 'string'
                        ? options.detail.slice(0, 32768)
                        : undefined,
                actions
            });
            return Number.isInteger(selected) ? items[selected] : undefined;
        }
        if (items.length && supportsPrompt) return prompt('pick', { title: text }, items);
        message(level, text);
    };
// Visible status entries keep their commands and arguments in the host. A
// replacement command, a hidden entry or a disposed button invalidates old clicks.
const status = new Map(),
    statusActions = new Map();
let nextStatusKey = 1,
    statusPending = false;
function displayStatus() {
    const rich = supports('statusBar');
    const entries = [...status]
        .filter(([item]) => item.text)
        .sort(([a], [b]) => (b.priority || 0) - (a.priority || 0))
        .slice(0, 100);
    const text = entries
        .map(([item]) => item.text.replace(/\$\([^)]+\)/g, '').trim())
        .filter(Boolean)
        .join('   ')
        .slice(0, 512);
    if (!rich) return send('status', { text });
    statusActions.clear();
    const string = (x, limit = 128) => (typeof x === 'string' ? x.slice(0, limit) : undefined);
    const items = entries.map(([item, state]) => {
        const command = typeof item.command === 'string' ? item.command : item.command?.command;
        const enabled = typeof command === 'string' && command.length > 0;
        if (enabled) statusActions.set(state.key, state);
        return {
            key: state.key,
            enabled,
            text: string(item.text, 256),
            right: item.alignment === 2,
            color: string(item.color?.id ?? item.color),
            background: string(item.backgroundColor?.id),
            name: string(item.name ?? item.accessibilityInformation?.label),
            extension: state.owner,
            tooltip: string(item.tooltip?.value ?? item.tooltip, 2048)
        };
    });
    send('status', { text, items });
}
function changedStatus() {
    if (!supports('statusBar')) return displayStatus();
    if (statusPending) return;
    statusPending = true;
    queueMicrotask(() => {
        statusPending = false;
        if (!stopping) displayStatus();
    });
}
async function runStatusCommand(key) {
    const state = statusActions.get(key);
    if (!state || key !== state.key) return;
    const command = state.command;
    return caller.run(state.owner, () =>
        typeof command === 'string'
            ? commands.executeCommand(command)
            : commands.executeCommand(command.command, ...(command.arguments || []))
    );
}
function createStatusBarItem(...args) {
    const id = typeof args[0] === 'string' ? args.shift() : randomUUID();
    let disposed = false;
    const state = { owner: bridge.owner(), key: 0, text: '' };
    const item = {
        id,
        alignment: args[0] ?? 1,
        priority: args[1],
        show() {
            if (disposed || status.has(item)) return;
            state.key = nextStatusKey++;
            status.set(item, state);
            changedStatus();
        },
        hide() {
            if (!status.delete(item)) return;
            statusActions.delete(state.key);
            changedStatus();
        },
        dispose() {
            disposed = true;
            item.hide();
        }
    };
    for (const prop of [
        'text',
        'command',
        'name',
        'color',
        'backgroundColor',
        'accessibilityInformation',
        'tooltip'
    ]) {
        Object.defineProperty(item, prop, {
            enumerable: true,
            get: () => state[prop],
            set(value) {
                if (disposed) return;
                if (prop === 'text') value = String(value ?? '');
                if (typeof value !== 'object' && state[prop] === value) return;
                state[prop] = value;
                if (!status.has(item)) return;
                if (prop === 'command' || !state.text) {
                    statusActions.delete(state.key);
                    state.key = nextStatusKey++;
                }
                if (prop === 'text' || supports('statusBar')) changedStatus();
            }
        });
    }
    return item;
}
function setStatusBarMessage(text, timeout) {
    const item = createStatusBarItem();
    item.text = text;
    item.show();
    if (typeof timeout === 'number') setTimeout(() => item.dispose(), timeout).unref();
    else if (timeout)
        Promise.resolve(timeout).then(
            () => item.dispose(),
            () => item.dispose()
        );
    return new Disposable(() => item.dispose());
}
const output = require('./extension-output.cjs')(bridge, builtins);
bridge.output = output;
const createOutputChannel = output.create;
// Adapt the one-shot native input dialog to VS Code's event-oriented picker.
// Item actions get their own selectable row in hosts without icon buttons.
function quickInput(kind) {
    if (supports('quickInput')) return quick.create(kind);
    const accept = new EventEmitter(),
        hide = new EventEmitter(),
        text = new EventEmitter();
    const focus = new EventEmitter(),
        choice = new EventEmitter(),
        action = new EventEmitter();
    let open = false,
        revision = 0,
        disposed = false;
    const control = {
        items: [],
        activeItems: [],
        selectedItems: [],
        value: '',
        buttons: [],
        enabled: true,
        onDidAccept: accept.event,
        onDidHide: hide.event,
        onDidChangeValue: text.event,
        onDidChangeActive: focus.event,
        onDidChangeSelection: choice.event,
        onDidTriggerItemButton: action.event,
        onDidTriggerButton: never,
        show() {
            if (disposed || open) return;
            open = true;
            const generation = ++revision;
            setImmediate(async () => {
                if (!open || generation !== revision) return;
                const items = [];
                for (const item of control.items) {
                    if (item.kind === -1) continue;
                    items.push(item);
                    for (const button of item.buttons || []) {
                        items.push({
                            label: item.label + ' — ' + (button.tooltip || button.iconPath?.id || 'Action'),
                            action: { item, button }
                        });
                    }
                }
                try {
                    const selected = await prompt(kind, { ...control, canPickMany: false }, items);
                    if (!open || generation !== revision) return;
                    if (selected === undefined) {
                        control.hide();
                        return;
                    }
                    if (kind === 'input') {
                        control.value = selected;
                        text.fire(selected);
                    } else if (selected.action) {
                        action.fire(selected.action);
                        if (open && generation === revision) control.hide();
                        return;
                    } else {
                        control.activeItems = control.selectedItems = [selected];
                        focus.fire(control.activeItems);
                        choice.fire(control.selectedItems);
                    }
                    if (open && generation === revision) accept.fire();
                    if (open && generation === revision) control.hide();
                } catch (e) {
                    control.hide();
                    failure(e);
                }
            });
        },
        hide() {
            if (!open) return;
            open = false;
            revision++;
            hide.fire();
        },
        dispose() {
            disposed = true;
            control.hide();
            Disposable.from(accept, hide, text, focus, choice, action).dispose();
        }
    };
    return control;
}
const colorThemeChanged = new EventEmitter();
let activeColorTheme = Object.freeze({ kind: 2 });
function setColorTheme(theme, notify) {
    if (!supports('colorTheme') || ![1, 2, 3, 4].includes(theme?.kind)) return;
    if (!previews.setTheme(theme)) return;
    activeColorTheme = Object.freeze({ kind: theme.kind });
    if (notify) colorThemeChanged.fire(activeColorTheme);
}
const window = {
    get activeColorTheme() {
        return activeColorTheme;
    },
    onDidChangeActiveColorTheme: colorThemeChanged.event,
    createOutputChannel,
    setStatusBarMessage,
    createStatusBarItem,
    createQuickPick: () => quickInput('pick'),
    createInputBox: () => quickInput('input'),
    showInformationMessage: showMessage('info'),
    showWarningMessage: showMessage('warn'),
    showErrorMessage: showMessage('error'),
    showInputBox: (opts = {}, token) => prompt('input', opts, [], token),
    showQuickPick: (items, opts = {}, token) => prompt('pick', opts, items, token),
    async withProgress(opts, task) {
        const token = new CancellationTokenSource();
        const item = createStatusBarItem();
        const report = value => {
            item.text = [opts.title, value?.message].filter(Boolean).join(' ');
            item.show();
        };
        report();
        try {
            return await task({ report }, token.token);
        } finally {
            token.dispose();
            item.dispose();
        }
    }
};
Object.defineProperties(window, Object.getOwnPropertyDescriptors(documents.window));
const taskService = require('./extension-tasks.cjs')(bridge, window, workspace, builtins);
const links = require('./extension-links.cjs')(bridge, window);
const previews = require('./extension-webview.cjs')(bridge, window, workspace, builtins, documents.notebookApi);
const debugging = require('./extension-debug.cjs')(bridge, window, workspace, builtins, documents.parseSettings);
const chatService = require('./extension-chat.cjs')(bridge, window, builtins, documents);
// Older workbenches receive the same provider through a Quick Pick.
const viewDefinitions = new Map(),
    trees = new Map();
const nativeViews = require('./extension-views.cjs')(bridge, viewDefinitions, trees);
function contributeViews(contributes, events, owner) {
    for (const [container, views] of Object.entries(contributes?.views || {})) {
        const ids = [];
        for (const view of views) {
            if (!view?.id || typeof view.id !== 'string') continue;
            const id = view.id;
            viewDefinitions.set(id, { ...view, container, owner });
            if (view.type === 'webview') continue;
            ids.push(id);
            events.add('onView:' + id);
            builtins.set(id + '.focus', async () => {
                if (!trees.has(id)) await activateFor('onView:' + id);
                if (!trees.has(id) && nativeViews.show(id)) return;
                if (!trees.has(id)) throw new Error('No tree data provider for ' + id);
                trees.get(id).show();
            });
        }
        if (ids.length && !['explorer', 'debug', 'scm', 'test', 'remote'].includes(container)) {
            builtins.set('workbench.view.extension.' + container, async () => {
                const first = nativeViews.first(container);
                if (first && nativeViews.show(first)) return;
                const id =
                    ids.length === 1
                        ? ids[0]
                        : (
                              await prompt(
                                  'pick',
                                  { title: 'Open View' },
                                  ids.map(id => ({
                                      label: viewDefinitions.get(id).name || id,
                                      id
                                  }))
                              )
                          )?.id;
                if (id) await commands.executeCommand(id + '.focus');
            });
        }
    }
}
function createTreeView(id, options) {
    if (trees.has(id)) throw new Error('Tree view already registered: ' + id);
    if (!options?.treeDataProvider?.getChildren || !options.treeDataProvider.getTreeItem)
        throw new TypeError('Expected a tree data provider');
    const provider = ownedProvider(options.treeDataProvider),
        owner = bridge.owner();
    const expanded = new Map(),
        checked = new Map();
    const events = {},
        source = new CancellationTokenSource();
    let visible = false,
        disposed = false,
        selection = [],
        generation = 0,
        page = 0;
    const changeVisibility = value => {
        if (visible === value) return;
        visible = value;
        events.Visibility.fire({ visible: value });
    };
    const setSelection = elements => {
        if (elements.length === selection.length && elements.every((v, i) => selection[i] === v)) return;
        selection = elements.slice();
        events.Selection.fire({ selection: selection.slice() });
    };
    const select = element => setSelection([element]);
    const keyOf = (element, item) => item.id ?? item.resourceUri?.toString() ?? element;
    function setExpanded(element, item, value) {
        const key = keyOf(element, item);
        if ((expanded.get(key) ?? item.collapsibleState === 2) === value) return;
        expanded.set(key, value);
        events[value ? 'ExpandElement' : 'CollapseElement'].fire({ element });
    }
    const view = {
        title: viewDefinitions.get(id)?.name ?? id,
        get visible() {
            return visible;
        },
        get selection() {
            return selection.slice();
        },
        async reveal(element, opts = {}) {
            if (disposed) throw new Error('Tree view has been disposed');
            const visited = new Set([element]);
            if (provider.getParent) {
                let parent = await provider.getParent(element);
                while (parent != null) {
                    if (visited.has(parent) || visited.size > 100) throw new Error('Invalid tree parent chain');
                    visited.add(parent);
                    setExpanded(parent, await provider.getTreeItem(parent), true);
                    parent = await provider.getParent(parent);
                }
            }
            async function expand(node, depth) {
                const item = await provider.getTreeItem(node);
                if (!item.collapsibleState || depth <= 0) return;
                setExpanded(node, item, true);
                if (depth > 1)
                    for (const child of (await provider.getChildren(node)) || []) await expand(child, depth - 1);
            }
            if (opts.expand) await expand(element, Math.min(3, Number(opts.expand)));
            if (opts.select !== false) select(element);
            generation++;
            if (supports('treeViews')) {
                page = 0;
                const item = await provider.getTreeItem(element);
                if (!disposed) nativeViews.show(id, element, keyOf(element, item), !!opts.focus);
            } else show();
        },
        dispose() {
            if (disposed) return;
            disposed = true;
            source.cancel();
            source.dispose();
            changeVisibility(false);
            listener?.dispose();
            for (const event of Object.values(events)) event.dispose();
            trees.delete(id);
            nativeViews.remove(id);
            if (!viewDefinitions.has(id)) builtins.delete(id + '.focus');
            if (!stopping) scheduledCommands();
        }
    };
    for (const name of ['ExpandElement', 'CollapseElement', 'Selection', 'Visibility', 'CheckboxState']) {
        const emitter = (events[name] = new EventEmitter());
        view['onDid' + (name.endsWith('Element') ? name : 'Change' + name)] = emitter.event;
    }
    if (supports('treeViews')) {
        for (const name of ['title', 'description', 'message', 'badge']) {
            let current = view[name];
            Object.defineProperty(view, name, {
                enumerable: true,
                get: () => current,
                set(value) {
                    if (current === value || disposed) return;
                    current = value;
                    scheduledCommands();
                }
            });
        }
    }
    const listener = provider.onDidChangeTreeData?.(() => {
        generation++;
        checked.clear();
        nativeViews.changed(id);
    });
    async function rows(native = false, current = () => true) {
        const rows = [],
            parents = new Set();
        const limit = 450,
            offset = page * limit;
        let count = 0;
        async function append(parent, depth) {
            if (depth > 40 || disposed || !current()) return;
            const children = await provider.getChildren(parent);
            for (const node of children || []) {
                if (disposed || rows.length >= limit + 1 || !current()) return;
                if (node == null || parents.has(node)) continue;
                const item = await provider.getTreeItem(node);
                if (!item || !current()) continue;
                const key = keyOf(node, item),
                    branch = !!item.collapsibleState;
                const open = expanded.get(key) ?? item.collapsibleState === 2;
                if (count++ >= offset) {
                    const state = checked.get(key) ?? item.checkboxState?.state ?? item.checkboxState;
                    const checkbox = state == null ? '' : state ? '☑ ' : '☐ ';
                    const marker = branch ? (open ? '▾ ' : '▸ ') : '';
                    const icon = item.iconPath?.id ? '$(' + item.iconPath.id + ') ' : '';
                    const title =
                        item.label?.label ??
                        item.label ??
                        (item.resourceUri && path.basename(item.resourceUri.path)) ??
                        '';
                    const description =
                        typeof item.description === 'string'
                            ? item.description
                            : item.description && item.resourceUri
                              ? workspace.asRelativePath(item.resourceUri)
                              : '';
                    rows.push({
                        depth,
                        title,
                        label: '  '.repeat(depth) + marker + checkbox + icon + title,
                        description,
                        detail: item.tooltip?.value ?? item.tooltip ?? '',
                        node,
                        item,
                        key,
                        open,
                        branch,
                        state
                    });
                }
                if (branch && open) {
                    parents.add(node);
                    await append(node, depth + 1);
                    parents.delete(node);
                }
            }
        }
        await append(undefined, 0);
        if (rows.length > limit) rows.splice(limit, 1, { label: 'Next page', move: 1 });
        if (page) rows.unshift({ label: 'Previous page', move: -1 });
        if (!native && options.showCollapseAll && rows.some(r => r.branch && r.open))
            rows.push({ label: 'Collapse All', collapse: true });
        return rows;
    }
    async function run() {
        while (!disposed && !stopping) {
            const rev = generation,
                items = await rows();
            if (disposed || stopping) return;
            if (rev !== generation) continue;
            const title = [view.title, view.description, view.badge?.value].filter(Boolean).join(' · ');
            if (!items.length) return message('info', view.message || title + ' is empty.');
            const picked = await prompt(
                'pick',
                { title, placeHolder: view.message || 'Select an item' },
                items,
                source.token
            );
            if (!picked || disposed) return;
            if (rev !== generation) continue;
            if (picked.move) {
                page += picked.move;
                continue;
            }
            if (picked.collapse) {
                for (const row of items) if (row.branch && row.open) setExpanded(row.node, row.item, false);
                page = 0;
                continue;
            }
            const { item, node, key, open, branch, state } = picked;
            select(node);
            if (state !== undefined) {
                const next = state ? 0 : 1;
                checked.set(key, next);
                events.CheckboxState.fire({ items: [[node, next]] });
                continue;
            }
            if (branch) {
                setExpanded(node, item, !open);
                continue;
            }
            const resolved =
                !item.command && provider.resolveTreeItem
                    ? (await provider.resolveTreeItem(item, node, source.token)) || item
                    : item;
            if (disposed) return;
            if (resolved.command) {
                changeVisibility(false);
                await commands.executeCommand(resolved.command.command, ...(resolved.command.arguments || []));
            }
            return;
        }
    }
    function show() {
        if (disposed || nativeViews.show(id) || visible) return;
        changeVisibility(true);
        // Give the caller a turn to populate a newly focused view.
        setImmediate(() =>
            run()
                .catch(error => failure(error, id))
                .finally(() => changeVisibility(false))
        );
    }
    const update = () => nativeViews.changed(id);
    trees.set(id, {
        show,
        view,
        owner,
        rows,
        visible: changeVisibility,
        select: setSelection,
        multiple: !!options.canSelectMany,
        collapse: !!options.showCollapseAll,
        expand(row, value) {
            setExpanded(row.node, row.item, value);
            update();
        },
        collapseAll(items) {
            for (const row of items) if (row.branch && row.open) setExpanded(row.node, row.item, false);
            page = 0;
            update();
        },
        move(delta) {
            page = Math.max(0, page + delta);
            update();
        },
        checkbox(row, items) {
            const next = row.state ? 0 : 1,
                changes = [];
            const change = (item, state) => {
                const previous = checked.get(item.key) ?? item.state;
                if (previous === undefined || previous === state) return;
                checked.set(item.key, state);
                changes.push([item.node, state]);
            };
            change(row, next);
            if (!options.manageCheckboxStateManually) {
                const index = items.indexOf(row);
                for (let i = index + 1; i < items.length && items[i].depth > row.depth; i++)
                    change(items[i], next);
                let depth = row.depth;
                for (let i = index - 1; i >= 0 && depth > 0; i--) {
                    const parent = items[i];
                    if (parent.depth !== depth - 1) continue;
                    let all = true;
                    for (let j = i + 1; j < items.length && items[j].depth > parent.depth; j++) {
                        const item = items[j];
                        if (item.depth === depth && (checked.get(item.key) ?? item.state) === 0) all = false;
                    }
                    change(parent, all ? 1 : 0);
                    depth--;
                }
            }
            if (changes.length) events.CheckboxState.fire({ items: changes });
            update();
        },
        async resolve(row) {
            if (row.resolved) return row.resolved;
            if ((row.item?.command && row.item.tooltip) || !provider.resolveTreeItem) return row.item;
            row.resolved = Promise.resolve(provider.resolveTreeItem(row.item, row.node, source.token)).then(
                value => value || row.item
            );
            return row.resolved;
        }
    });
    nativeViews.changed(id);
    if (!viewDefinitions.has(id)) builtins.set(id + '.focus', show);
    scheduledCommands();
    return view;
}
window.createTreeView = createTreeView;
window.registerTreeDataProvider = (id, provider) => createTreeView(id, { treeDataProvider: provider });
let commandBatch,
    lastCommands = '';
function scheduledCommands() {
    if (!commandBatch) commandBatch = setImmediate(advertisedCommands);
}
function advertisedCommands() {
    if (commandBatch) clearImmediate(commandBatch);
    commandBatch = undefined;
    const all = new Map(providers.palette()),
        hidden = new Set();
    for (const ext of registry.values()) {
        if (ext.manifestOnly) continue;
        const palette = ext.packageJSON.contributes?.menus?.commandPalette || [];
        for (const c of [].concat(ext.packageJSON.contributes?.commands || [])) {
            const rules = palette.filter(row => row.command === c.command);
            if (!visibleClause(c.enablement) || (rules.length && !rules.some(row => visibleClause(row.when)))) {
                hidden.add(c.command);
                continue;
            }
            const title = c.title?.value || c.title;
            if (c.command && typeof title === 'string') all.set(c.command, title);
        }
    }
    for (const id of commandTable.keys())
        if (!id.startsWith('_') && !all.has(id) && !hidden.has(id)) all.set(id, id);
    for (const [id, title] of taskService.commands()) all.set(id, title);
    for (const [id, title] of previews.palette()) all.set(id, title);
    for (const [id, title] of debugging.commands()) all.set(id, title);
    for (const [id, title] of output.commands()) all.set(id, title);
    for (const [id, title] of chatService.commands()) all.set(id, title);
    for (const id of new Set([...viewDefinitions.keys(), ...trees.keys()])) {
        const title = viewDefinitions.get(id)?.name || trees.get(id)?.view.title || id;
        all.set(id + '.focus', 'Open View: ' + title);
    }
    const commands = [...all].slice(0, 4000).map(([id, title]) => ({ id, title }));
    const serialized = JSON.stringify(commands);
    if (lastCommands !== serialized) send('commands', { commands });
    lastCommands = serialized;
    nativeViews.catalog();
    debugging.refreshScm();
    debugging.refreshComments();
}
function registerCommand(id, handler, self) {
    if (commandTable.has(id)) throw new Error('Command already registered: ' + id);
    commandTable.set(id, callback(handler, self));
    scheduledCommands();
    return new Disposable(() => {
        if (commandTable.delete(id) && !stopping) scheduledCommands();
    });
}
const commands = {
    registerCommand,
    registerTextEditorCommand(id, callback, self) {
        return registerCommand(id, (...args) => {
            const editor = documents.editor;
            if (!editor) throw new Error('Open an editable file to run this command.');
            return editor.edit(edit => callback.call(self, editor, edit, ...args));
        });
    },
    async getCommands(filterInternal) {
        const names = new Set([...commandTable.keys(), ...builtins.keys()]);
        for (const ext of registry.values()) {
            for (const c of [].concat(ext.packageJSON.contributes?.commands || []))
                if (c.command) names.add(c.command);
        }
        return [...names].filter(k => !filterInternal || !k.startsWith('_'));
    },
    async executeCommand(id, ...args) {
        if (typeof id !== 'string' || !id) throw new TypeError('Expected a command identifier');
        if (builtins.has(id)) return builtins.get(id)(...args);
        if (!commandTable.has(id)) await activateFor('onCommand:' + id);
        if (!commandTable.has(id)) throw new Error('Command is unavailable: ' + id);
        return commandTable.get(id)(...args);
    }
};
function activeEditor() {
    if (!documents.editor) throw new Error('Open an editable file to run this command.');
    return documents.editor;
}
builtins.set('editor.action.insertSnippet', opts => {
    if (typeof opts?.snippet !== 'string') throw new TypeError('Supply a snippet string');
    return activeEditor().insertSnippet(new SnippetString(opts.snippet));
});
builtins.set('type', ({ text }) => {
    if (typeof text !== 'string') throw new TypeError('Expected text');
    const ed = activeEditor();
    return ed.edit(b => b.replace(ed.selection, text));
});
builtins.set('editor.action.selectAll', () => {
    const ed = activeEditor();
    ed.selection = new Selection(new Position(0, 0), ed.document.positionAt(ed.document.getText().length));
});
builtins.set('vscode.open', (uri, opts) => {
    if (['https', 'oxide'].includes(uri?.scheme)) return api.env.openExternal(uri);
    return window.showTextDocument(uri, opts);
});
builtins.set('workbench.action.files.save', () => activeEditor().document.save());
builtins.set('workbench.action.files.saveAll', () => workspace.saveAll(true));
// Evaluate contributed enablement and palette visibility without evaluating
// JavaScript expressions from manifests. Context keys are read at invocation.
function contextValue(key) {
    const editor = documents.editor,
        doc = editor?.document;
    const uri = doc?.uri;
    switch (key) {
        case 'true':
            return true;
        case 'false':
            return false;
        case 'isWindows':
            return process.platform === 'win32';
        case 'isLinux':
            return process.platform === 'linux';
        case 'isMac':
            return process.platform === 'darwin';
        case 'isWeb':
            return false;
        case 'isWorkspaceTrusted':
            return workspace.isTrusted;
        case 'workbenchState':
            return workspaceFile || folders.length > 1 ? 'workspace' : 'folder';
        case 'workspaceFolderCount':
            return workspace.workspaceFolders.length;
        case 'editorTextFocus':
        case 'textInputFocus':
        case 'editorFocus':
            return !!doc && windowState.focused;
        case 'editorIsOpen':
            return !!doc;
        case 'editorHasSelection':
            return !!editor && !editor.selection?.isEmpty;
        case 'editorHasMultipleSelections':
            return (editor?.selections.length || 0) > 1;
        case 'editorReadonly':
            return !!doc?._readOnly;
        case 'editorLangId':
        case 'resourceLangId':
            return doc?.languageId;
        case 'resourceScheme':
            return uri?.scheme;
        case 'resource':
            return uri?.toString();
        case 'resourceFilename':
            return uri && path.posix.basename(uri.path);
        case 'resourceExtname':
            return uri && path.posix.extname(uri.path);
        case 'resourceDirname':
            return uri && path.dirname(uri.fsPath);
        case 'resourcePath':
            return uri?.fsPath;
        case 'activeEditorIsDirty':
            return !!doc?.isDirty;
        case 'windowFocused':
            return windowState.focused;
        default:
            return key.startsWith('config.') ? workspace.getConfiguration().get(key.slice(7)) : contexts.get(key);
    }
}
function whenClause(input, validate = false, local) {
    const lookup = key => (local && Object.hasOwn(local, key) ? local[key] : contextValue(key));
    const source = String(input ?? '');
    let offset = 0;
    function error(message, at = offset) {
        throw { errorMessage: message, offset: Math.max(0, Math.min(at, source.length - 1)), length: 1 };
    }
    function skip() {
        while (offset < source.length && /\s/u.test(source[offset])) offset++;
    }
    function eat(word) {
        skip();
        if (!source.startsWith(word, offset)) return false;
        if (/^\w/.test(word) && /\w/.test(source[offset + word.length] ?? '')) return false;
        offset += word.length;
        return true;
    }
    function word() {
        skip();
        const start = offset;
        if (source[offset] === "'" || source[offset] === '"') {
            const quote = source[offset++];
            let value = '';
            while (offset < source.length) {
                const c = source[offset++];
                if (c === quote) return value;
                if (c === '\\' && source[offset] === quote) value += source[offset++];
                else value += c;
            }
            error('Unclosed quote', start);
        }
        while (offset < source.length && !/[\s()|&=!<>]/u.test(source[offset])) offset++;
        if (offset === start) error('Expected a context key or value');
        return source.slice(start, offset);
    }
    function regex() {
        skip();
        const start = offset;
        if (!eat('/')) error('Expected a regular expression');
        let inClass = false;
        while (offset < source.length) {
            const c = source[offset++];
            if (c === '\\') {
                offset++;
                continue;
            }
            if (c === '[') inClass = true;
            if (c === ']') inClass = false;
            if (c !== '/' || inClass) continue;
            const pattern = source.slice(start + 1, offset - 1);
            const flags = source.slice(offset).match(/^[a-z]*/)[0];
            offset += flags.length;
            try {
                return new RegExp(pattern, flags);
            } catch {
                error('Invalid regular expression', start);
            }
        }
        error('Unclosed regular expression', start);
    }
    function term(depth) {
        if (depth > 50) error('Too many nested expressions');
        if (eat('!')) return !term(depth + 1);
        if (eat('(')) {
            const value = or(depth + 1);
            if (!eat(')')) error('Expected ")"');
            return value;
        }
        const key = word();
        const left = validate ? undefined : lookup(key);
        if (eat('=~')) {
            const re = regex();
            return !validate && left !== undefined && re.test(String(left));
        }
        const negative = eat('not');
        if (eat('in')) {
            const value = word(),
                collection = validate ? undefined : lookup(value);
            const has = Array.isArray(collection)
                ? collection.includes(left)
                : collection != null && typeof collection === 'object' && Object.hasOwn(collection, left);
            return negative ? !has : has;
        }
        if (negative) error('Expected "in"');
        const op = ['===', '!==', '==', '!=', '>=', '<=', '>', '<'].find(eat);
        if (!op) return !!left;
        const right = word();
        switch (op) {
            case '===':
            case '==':
                return String(left) === right;
            case '!==':
            case '!=':
                return String(left) !== right;
            case '>':
                return Number(left) > Number(right);
            case '>=':
                return Number(left) >= Number(right);
            case '<':
                return Number(left) < Number(right);
            case '<=':
                return Number(left) <= Number(right);
        }
    }
    function and(depth) {
        let value = term(depth);
        while (eat('&&')) value = term(depth) && value;
        return value;
    }
    function or(depth) {
        let value = and(depth);
        while (eat('||')) value = and(depth) || value;
        return value;
    }
    if (source.length > 4096) error('Context expression is too long');
    if (!source.trim()) return true;
    const value = or(0);
    if (offset < source.length) error('Unexpected token');
    return value;
}
function visibleClause(source, local) {
    try {
        return whenClause(source, false, local);
    } catch {
        return false;
    }
}
builtins.set('oxide.contextMatchesRules', source => visibleClause(source));
builtins.set('_validateWhenClauses', expressions =>
    expressions.map(source => {
        try {
            whenClause(source, true);
            return [];
        } catch (e) {
            return [e];
        }
    })
);
builtins.set('setContext', (key, value) => {
    if (typeof key !== 'string' || !key || key.length > 256) throw new TypeError('Expected a context key');
    if (value == null) contexts.delete(key);
    else contexts.set(key, value);
    links.refresh();
    if (supports('contexts')) {
        const primitive =
            (typeof value === 'string' && value.length <= 4096) ||
            typeof value === 'boolean' ||
            Number.isFinite(value);
        send('context', { key, value: primitive ? value : null });
    }
    scheduledCommands();
});
builtins.set('getContextKeyValue', contextValue);
documents.events.ChangeConfiguration.event(scheduledCommands);
documents.events.ChangeActiveTextEditor.event(scheduledCommands);
let previousSelection = false;
documents.events.ChangeTextEditorSelection.event(({ selections }) => {
    const current = selections.some(s => !s.isEmpty);
    if (current !== previousSelection) {
        previousSelection = current;
        scheduledCommands();
    }
});
builtins.set('vscode.executeDataToNotebook', (type, data) =>
    documents.serializerCall(type, 'deserializeNotebook', data)
);
builtins.set('vscode.executeNotebookToData', (type, data) =>
    documents.serializerCall(type, 'serializeNotebook', data)
);
builtins.set('vscode.resolveNotebookContentProviders', documents.notebookProviders);
builtins.set('oxide.executeNotebookCellStatusProvider', documents.cellStatus);
builtins.set('notebook.selectKernel', () => {
    const view = window.activeNotebookEditor;
    if (!view) throw new Error('Open a notebook first');
    return documents.chooseController(view.notebook);
});
builtins.set('notebook.interruptExecution', () => {
    if (window.activeNotebookEditor) return documents.interruptNotebook(window.activeNotebookEditor.notebook);
});
builtins.set('vscode.openWith', async (uri, viewId, opts) => {
    if (viewId === 'default') return window.showTextDocument(uri, opts);
    if (documents.notebookProviders().some(p => p.viewType === viewId))
        return window.showNotebookDocument(uri, opts);
    throw new Error('No enabled editor for ' + viewId);
});
const uriHandlers = new Map(),
    logLevelChanges = new EventEmitter(),
    shellChanges = new EventEmitter(),
    meterChanges = new EventEmitter();
let metered = false;
function registerUriHandler(handler) {
    const owner = bridge.owner();
    if (!registry.has(owner) || typeof handler?.handleUri !== 'function')
        throw new TypeError('Expected an extension URI handler');
    if (uriHandlers.has(owner)) throw new Error('A URI handler already exists for ' + owner);
    uriHandlers.set(owner, ownedProvider(handler));
    return new Disposable(() => uriHandlers.delete(owner));
}
async function openExternal(uri) {
    if (!(uri instanceof Uri)) throw new TypeError('Expected a URI');
    if (uri.scheme === 'oxide') {
        const owner = uri.authority.toLowerCase(),
            extension = registry.get(owner);
        if (!extension) return false;
        if (!extension.isActive && extension.events.has('onUri')) await activate(extension);
        const handler = uriHandlers.get(owner);
        if (!handler) return false;
        const choices = ['Cancel', 'Open in ' + owner];
        if ((await prompt('pick', { title: 'Send this app link to ' + owner + '?' }, choices)) !== choices[1])
            return false;
        await handler.handleUri(uri);
        return true;
    }
    if (uri.scheme !== 'https' || !supports('external')) return false;
    const value = uri.toString(true);
    if (/[\p{Cc}\\]/u.test(value)) return false;
    let url;
    try {
        url = new URL(value);
    } catch {
        return false;
    }
    if (url.protocol !== 'https:' || !url.hostname || url.username || url.password) return false;
    return (await request('external', { extension: bridge.owner(), url: url.href })) === true;
}
window.registerUriHandler = registerUriHandler;
function enableWorkbenchFeatures(req) {
    if (typeof req.portable === 'boolean') api.env.isAppPortable = req.portable;
    if (typeof req.newInstall === 'boolean') api.env.isNewAppInstall = req.newInstall;
    if (typeof req.shell === 'string' && req.shell) api.env.shell = req.shell;
    const configureLog = () => {
        const level = workspace.getConfiguration('oxide').get('logLevel', 'info');
        const next = Object.entries(types.LogLevel).find(
            ([name]) => name.toLowerCase() === String(level).toLowerCase()
        )?.[1];
        if (next !== undefined && next !== api.env.logLevel) {
            api.env.logLevel = next;
            logLevelChanges.fire(next);
        }
    };
    workspace.onDidChangeConfiguration(configureLog);
    configureLog();
    const detectedMetered = req.metered === true;
    function configureMetered() {
        const setting = workspace.getConfiguration('network').get('meteredConnection', 'auto');
        const next = setting === 'on' || (setting !== 'off' && detectedMetered);
        if (next !== metered) {
            metered = next;
            meterChanges.fire(next);
        }
    }
    workspace.onDidChangeConfiguration(configureMetered);
    configureMetered();
    output.enable(api.env, debugging.debug);
    taskService.enable();
    links.enable();
    previews.enable();
    debugging.enable();
    providers.enable(window);
    if (supports('windowState')) {
        Object.defineProperty(window, 'state', { get: () => windowState, enumerable: true });
        window.onDidChangeWindowState = documents.events.ChangeWindowState.event;
    }
    if (supports('reveal')) {
        builtins.set('revealInExplorer', uri => {
            uri ??= activeEditor().document.uri;
            if (uri.scheme !== 'file' || !folderFor(uri.fsPath)) throw new Error('Expected a local project file');
            return request('reveal', { action: 'explorer', path: uri.fsPath });
        });
        builtins.set('revealLine', ({ lineNumber, at = 'top' }) => {
            const ed = activeEditor();
            const line = ed.document.lineAt(ed.document.validatePosition(new Position(lineNumber, 0)));
            return ed.revealRange(line.range, at === 'center' ? 1 : at === 'top' ? 3 : 0);
        });
        builtins.set('editor.action.revealLine', (...args) => builtins.get('revealLine')(...args));
    }
    if (supports('decorations')) window.createTextEditorDecorationType = documents.createTextEditorDecorationType;
    if (supports('clipboard')) {
        api.env.clipboard = {
            async readText() {
                const text = await request('clipboard', {
                    action: 'read',
                    extension: caller.getStore() ?? 'unknown'
                });
                if (typeof text !== 'string') throw new Error('Clipboard access denied');
                return text;
            },
            async writeText(text) {
                if (typeof text !== 'string') throw new TypeError('Expected text for the clipboard');
                if (
                    !(await request('clipboard', {
                        action: 'write',
                        extension: caller.getStore() ?? 'unknown',
                        text
                    }))
                )
                    throw new Error('Clipboard access denied');
            }
        };
    }
    if (supports('document')) {
        builtins.set('workbench.action.closeActiveEditor', () =>
            window.tabGroups.close(window.tabGroups.activeTabGroup.activeTab)
        );
        builtins.set('workbench.action.closeAllEditors', () => window.tabGroups.close(window.tabGroups.all));
        builtins.set('workbench.action.closeEditorsInGroup', () =>
            window.tabGroups.close(window.tabGroups.activeTabGroup)
        );
        for (const [command, step] of [
            ['nextEditor', 1],
            ['previousEditor', -1]
        ]) {
            builtins.set('workbench.action.' + command, () => {
                const group = window.tabGroups.activeTabGroup;
                const tabs = group.tabs;
                if (!tabs.length) return;
                const index = tabs.indexOf(group.activeTab);
                return window.showTextDocument(tabs[(index + step + tabs.length) % tabs.length].input.uri);
            });
        }
    }
    if (supports('saveAs'))
        builtins.set('workbench.action.files.saveAs', () => workspace.saveAs(activeEditor().document.uri));
    if (supports('dialogs')) {
        async function dialog(kind, opts) {
            const selected = await request('dialog', {
                kind,
                title: opts.title || '',
                defaultPath: opts.defaultUri?.fsPath,
                files: opts.canSelectFiles ?? !opts.canSelectFolders,
                folders: !!opts.canSelectFolders,
                multiple: !!opts.canSelectMany,
                filters: opts.filters || {}
            });
            if (!selected) return;
            const paths = [].concat(selected).filter(v => typeof v === 'string' && path.isAbsolute(v));
            return paths.length ? paths.map(p => Uri.file(p)) : undefined;
        }
        window.showOpenDialog = (opts = {}) => dialog('open', opts);
        window.showSaveDialog = async (opts = {}) => (await dialog('save', opts))?.[0];
    }
}
// Account objects are provided by explicitly enabled extensions. Approvals
// are per use. The host never persists or serializes returned sessions.
function authenticationApi() {
    const providers = new Map(),
        changed = new EventEmitter();
    function registerAuthenticationProvider(id, label, value, options = {}) {
        if (!id || providers.has(id)) throw new Error('Duplicate authentication provider: ' + id);
        const provider = ownedProvider(value),
            info = { id, label };
        const listener = provider.onDidChangeSessions(() => changed.fire({ provider: info }));
        providers.set(id, { info, provider, owner: bridge.owner(), options });
        return new Disposable(() => {
            listener.dispose();
            providers.delete(id);
        });
    }
    async function approved(id, kind, scopes) {
        const requester = bridge.owner();
        if (!providers.has(id)) await activateFor('onAuthenticationRequest:' + id);
        const entry = providers.get(id);
        if (!entry || !registry.has(requester)) return;
        const choices = [
            { label: 'Cancel' },
            {
                label: 'Allow once',
                description: entry.owner,
                detail: scopes.length ? 'Scopes: ' + scopes.join(', ') : entry.info.label
            }
        ];
        const selected = await prompt(
            'pick',
            { title: 'Allow ' + requester + ' to use ' + kind + ' from ' + entry.info.label + '?' },
            choices
        );
        if (selected === choices[1] && providers.get(id) === entry) return entry;
    }
    async function getAccounts(id) {
        const entry = await approved(id, 'account names', []);
        if (!entry) return [];
        const sessions = await entry.provider.getSessions(undefined, {});
        return [...new Map(sessions.map(s => [s.account.id, s.account])).values()];
    }
    async function getSession(id, scopes, options = {}) {
        if (!Array.isArray(scopes) || scopes.some(s => typeof s !== 'string'))
            throw new TypeError('Expected scopes');
        const create = !!(options.createIfNone || options.forceNewSession);
        if (options.silent) {
            if (create) throw new Error('Cannot create an account session silently');
            return;
        }
        const entry = await approved(id, create ? 'a session or a new sign-in' : 'a session', scopes);
        if (!entry) {
            if (create) throw new Error('No approved authentication provider is available.');
            return;
        }
        const opts = { account: options.account };
        if (!options.forceNewSession) {
            const sessions = (await entry.provider.getSessions(scopes, opts)).filter(
                s =>
                    (!options.account || options.account.id === s.account.id) &&
                    scopes.every(scope => s.scopes.includes(scope))
            );
            if (sessions.length === 1) return sessions[0];
            if (sessions.length > 1) {
                const rows = sessions.map(s => ({ label: s.account.label, session: s }));
                return (await prompt('pick', { title: 'Select an account' }, rows))?.session;
            }
        }
        if (create) return entry.provider.createSession(scopes, opts);
    }
    return { getSession, getAccounts, registerAuthenticationProvider, onDidChangeSessions: changed.event };
}
const api = {
    version: '1.151.1',
    commands,
    workspace,
    languages,
    window,
    notebooks: documents.notebookApi,
    tasks: taskService.tasks,
    tests: taskService.tests,
    debug: debugging.debug,
    scm: debugging.scm,
    comments: debugging.comments,
    ...debugging.types,
    lm: chatService.lm,
    chat: chatService.chat,
    ...chatService.types,
    ...taskService.types,
    authentication: authenticationApi(),
    extensions: {
        get all() {
            return [...registry.values()];
        },
        get allAcrossExtensionHosts() {
            const proposals = registry.get(bridge.owner())?.packageJSON.enabledApiProposals;
            if (!Array.isArray(proposals) || !proposals.includes('extensionsAny'))
                throw new Error('Declare the extensionsAny proposal to inspect all extension hosts.');
            // This process owns the enabled desktop and manifest-only entries.
            // Never scan or enable other installed packages to satisfy a query.
            return [...registry.values()];
        },
        getExtension: id => registry.get(id.toLowerCase()),
        onDidChange: never
    },
    env: {
        appName: 'Oxide',
        appHost: 'desktop',
        uiKind: 1,
        language: 'en',
        uriScheme: 'oxide',
        appRoot: __dirname,
        shell: taskService.shell,
        logLevel: types.LogLevel.Info,
        remoteName: undefined,
        onDidChangeLogLevel: logLevelChanges.event,
        onDidChangeShell: shellChanges.event,
        get isMeteredConnection() {
            return metered;
        },
        onDidChangeMeteredConnection: meterChanges.event,
        openExternal,
        async asExternalUri(uri) {
            if (['https', 'http', 'oxide'].includes(uri?.scheme)) return uri;
            throw new Error('Unsupported external URI scheme');
        },
        onDidChangeTelemetryEnabled: never,
        createTelemetryLogger: () => ({
            isUsageEnabled: false,
            isErrorsEnabled: false,
            onDidChangeEnableStates: never,
            logUsage() {},
            logError() {},
            dispose() {}
        })
    },
    l10n: {
        get bundle() {
            return registry.get(bridge.owner())?.locale?.bundle;
        },
        get uri() {
            return registry.get(bridge.owner())?.locale?.uri;
        },
        t(input, ...args) {
            const raw = typeof input === 'string' ? input : input.message;
            const comment = Array.isArray(input.comment) ? input.comment.join('') : input.comment;
            const key = comment ? raw + '/' + comment : raw;
            const translation = registry.get(bridge.owner())?.locale?.bundle?.[key];
            const text = typeof translation === 'string' ? translation : raw;
            const values = input.args || (typeof args[0] === 'object' ? args[0] : args);
            return text.replace(/\{([^{}]+)\}/g, (original, name) => values?.[name] ?? original);
        }
    },
    ...types,
    Disposable,
    EventEmitter,
    CancellationTokenSource
};

// Some clients require two string IDs. Both are scoped to this process, never
// derived from a device, profile or workspace and never written by the host.
Object.defineProperties(api.env, {
    machineId: { enumerable: true, value: randomUUID() },
    sessionId: { enumerable: true, value: randomUUID() },
    isTelemetryEnabled: { enumerable: true, value: false }
});

// An in-memory module makes the same objects available to both require('vscode')
// and import { window } from 'vscode'. Older Node installations only support CJS.
if (Module.registerHooks) {
    const source =
        'const api = globalThis[Symbol.for("oxide.vscode")]; export default api;' +
        Object.keys(api)
            .map(k => 'export const ' + k + '=api.' + k + ';')
            .join('\n');
    globalThis[Symbol.for('oxide.vscode')] = api;
    Module.registerHooks({
        resolve(name, ctx, next) {
            if (name === 'vscode') return { url: 'oxide:vscode', shortCircuit: true };
            return next(name, ctx);
        },
        load(url, ctx, next) {
            if (url === 'oxide:vscode') return { format: 'module', source, shortCircuit: true };
            return next(url, ctx);
        }
    });
}
const originalLoad = Module._load;
Module._load = function (specifier, ...args) {
    if (specifier === 'vscode') return api;
    return originalLoad.call(this, specifier, ...args);
};

const secretStorage = require('./extension-secrets.cjs')({ EventEmitter, supports, request });
let workspaceStorage;
function contextFor(ext) {
    const global = path.join(storage, 'global', ext.id);
    const local = path.join(workspaceStorage, ext.id);
    const logs = path.join(storage, 'logs', ext.id);
    return {
        subscriptions: [],
        extension: ext,
        extensionPath: ext.extensionPath,
        extensionUri: ext.extensionUri,
        extensionMode: 1,
        secrets: secretStorage.context(ext.id),
        environmentVariableCollection: taskService.environment(ext.id),
        asAbsolutePath: rel => path.resolve(ext.extensionPath, rel),
        storageUri: Uri.file(local),
        storagePath: local,
        globalStorageUri: Uri.file(global),
        globalStoragePath: global,
        workspaceState: state(path.join(local, 'state.json')),
        globalState: state(path.join(global, 'state.json')),
        logUri: Uri.file(logs),
        logPath: logs,
        languageModelAccessInformation: chatService.accessFor(ext.id)
    };
}
function loadManifest({ id, dir, version, manifestOnly = false }) {
    if (!path.isAbsolute(dir) || !/^[\w-]+\.[\w.-]+$/.test(id)) throw new Error('Invalid enabled extension');
    dir = fs.realpathSync(dir);
    id = id.toLowerCase();
    const readJSON = name => {
        const file = fs.realpathSync(path.join(dir, name));
        if (!within(dir, file) || fs.statSync(file).size > 4 * 1024 * 1024)
            throw new Error('Invalid extension manifest location or size');
        return fs.readFileSync(file, 'utf8').replace(/^\uFEFF/, '');
    };
    let strings;
    try {
        strings = JSON.parse(readJSON('package.nls.json'));
    } catch (e) {
        if (e.code !== 'ENOENT') failure(e, id);
    }
    const manifest = JSON.parse(readJSON('package.json'), (_, value) => {
        if (typeof value !== 'string' || !strings || !/^%[^%]+%$/.test(value)) return value;
        const key = value.slice(1, -1);
        const translation = Object.hasOwn(strings, key) ? strings[key] : undefined;
        return translation?.message ?? translation ?? value;
    });
    if (
        (manifest.publisher + '.' + manifest.name).toLowerCase() !== id ||
        (version && manifest.version !== version)
    )
        throw new Error('The enabled extension no longer matches its manifest.');
    const events = new Set(manifest.activationEvents || []);
    if (!manifestOnly) contributeViews(manifest.contributes, events, id);
    for (const { type } of manifest.contributes?.taskDefinitions || []) events.add('onTaskType:' + type);
    for (const { type } of manifest.contributes?.notebooks || []) events.add('onNotebook:' + type);
    for (const { id } of manifest.contributes?.authentication || []) events.add('onAuthenticationRequest:' + id);
    for (const { id } of manifest.contributes?.terminal?.profiles || []) events.add('onTerminalProfile:' + id);
    for (const command of [].concat(manifest.contributes?.commands || []))
        events.add('onCommand:' + command.command);
    for (const language of manifest.contributes?.languages || []) events.add('onLanguage:' + language.id);
    for (const cfg of [].concat(manifest.contributes?.configuration || []))
        for (const [name, def] of Object.entries(cfg.properties || {}))
            if (!defaults.has(name)) defaults.set(name, def.default);
    for (const [name, value] of Object.entries(manifest.contributes?.configurationDefaults || {})) {
        if (name === 'telemetry' || name.startsWith('telemetry.')) continue;
        const old = defaults.get(name);
        defaults.set(
            name,
            old && value && typeof old === 'object' && typeof value === 'object' && !Array.isArray(value)
                ? { ...old, ...value }
                : value
        );
    }
    const ext = {
        id,
        packageJSON: manifest,
        extensionPath: dir,
        extensionUri: Uri.file(dir),
        extensionKind: 2,
        isFromDifferentExtensionHost: false,
        manifestOnly,
        isActive: !!manifestOnly,
        exports: undefined,
        events,
        activate: () => activate(ext)
    };
    if (typeof manifest.l10n === 'string') {
        for (const locale of [api.env.language, '']) {
            const file = path.resolve(dir, manifest.l10n, 'bundle.l10n' + (locale ? '.' + locale : '') + '.json');
            if (!within(dir, file) || !fs.existsSync(file) || !within(dir, fs.realpathSync(file))) continue;
            try {
                ext.locale = {
                    uri: Uri.file(file),
                    bundle: JSON.parse(fs.readFileSync(file, 'utf8').replace(/^\uFEFF/, ''))
                };
            } catch {
                failure(new Error('Invalid localization bundle'), id);
            }
            break;
        }
    }
    registry.set(id, ext);
    if (!manifestOnly) chatService.contribute(ext);
}
async function activate(ext, chain = []) {
    if (ext.isActive) return ext.exports;
    if (chain.includes(ext.id)) throw new Error('Cyclic extension dependency: ' + ext.id);
    if (ext.activation) return ext.activation;
    ext.activation = caller.run(ext.id, async () => {
        for (const id of ext.packageJSON.extensionDependencies || []) {
            const dep = registry.get(id.toLowerCase());
            if (!dep) throw new Error('Missing enabled dependency: ' + id);
            await activate(dep, [...chain, ext.id]);
        }
        const main = ext.packageJSON.main;
        if (!main) {
            ext.isActive = true;
            return;
        }
        const file = fs.realpathSync(require.resolve(path.resolve(ext.extensionPath, main)));
        if (!within(ext.extensionPath, file)) throw new Error('The extension entry point is outside its package.');
        const mod = await import(pathToFileURL(file).href);
        const exports = typeof mod.activate === 'function' ? mod : mod.default;
        if (typeof exports?.activate !== 'function') throw new Error('The package does not export activate().');
        ext.context = contextFor(ext);
        ext.module = exports;
        try {
            ext.exports = await exports.activate(ext.context);
            ext.isActive = true;
            return ext.exports;
        } catch (e) {
            Disposable.from(...ext.context.subscriptions).dispose();
            throw e;
        }
    });
    return ext.activation;
}
async function activateFor(...events) {
    for (const ext of registry.values()) {
        if (ext.activation || !events.some(event => ext.events.has(event))) continue;
        try {
            await activate(ext);
        } catch (err) {
            failure(err, ext.id);
        }
    }
}
async function activateLanguage() {
    const id = documents.editor?.document.languageId;
    if (id) await activateFor('onLanguage', 'onLanguage:' + id);
}
async function workspaceContains() {
    for (const ext of registry.values()) {
        if (ext.activation) continue;
        for (const event of ext.events) {
            if (typeof event !== 'string' || !event.startsWith('workspaceContains:')) continue;
            const pattern = event.substring('workspaceContains:'.length);
            if ((await workspace.findFiles(pattern, undefined, 1)).length && !stopping) {
                try {
                    await activate(ext);
                } catch (err) {
                    failure(err, ext.id);
                }
                break;
            }
        }
    }
}
async function start(req) {
    if (root) throw new Error('Host is already initialized');
    if (!path.isAbsolute(req.root) || !path.isAbsolute(req.storage)) throw new Error('Expected absolute folders');
    root = req.root;
    storage = req.storage;
    for (const flag of req.features || []) features.add(flag);
    setColorTheme(req.theme, false);
    setFolders(req, true);
    const identity = workspaceFile
        ? Uri.file(canonicalFolder(workspaceFile.fsPath)).toString()
        : folders.length > 1
          ? 'multi:' + JSON.stringify(folders.map(f => Uri.file(canonicalFolder(f.uri.fsPath)).toString()))
          : root;
    const project = createHash('sha256').update(identity).digest('hex').slice(0, 24);
    workspaceStorage = path.join(storage, 'workspace', project);
    supportsPrompt = req.prompts === true;
    if (/^[A-Za-z]{2,3}(?:-[a-zA-Z0-9]+)*$/.test(req.language || ''))
        api.env.language = req.language.toLowerCase();
    for (const ext of req.extensions) {
        try {
            loadManifest(ext);
        } catch (err) {
            failure(err, ext.id);
        }
    }
    documents.init();
    enableWorkbenchFeatures(req);
    documents.sync(req.document);
    advertisedCommands();
    await activateFor('*');
    await activateLanguage();
    await activateFor('onStartupFinished');
    advertisedCommands();
    send('ready');
    workspaceContains().catch(error => failure(error));
}
const queries = new Set([
    'complete',
    'signature',
    'semanticTokens',
    'inlayHints',
    'inlineCompletions',
    'codeLenses',
    'documentHighlights',
    'hover',
    'definition',
    'format',
    'references',
    'declaration',
    'implementation',
    'typeDefinition',
    'symbols',
    'codeActions',
    'rename',
    'formatSelection'
]);
const lifecycle = new Set([
    'sync',
    'tabs',
    'save',
    'configuration',
    'windowState',
    'fileDecorations',
    'folders',
    'colorTheme'
]);
function update(req) {
    switch (req.op) {
        case 'colorTheme':
            setColorTheme(req.theme, true);
            break;
        case 'folders':
            if (supports('workspaceFolders')) setFolders(req);
            break;
        case 'windowState': {
            if (!supports('windowState')) break;
            const next = Object.freeze({ focused: !!req.focused, active: !!req.active });
            if (next.focused !== windowState.focused || next.active !== windowState.active) {
                windowState = next;
                documents.events.ChangeWindowState.fire(next);
                scheduledCommands();
            }
            break;
        }
        case 'fileDecorations':
            if (supports('fileDecorations')) providers.refreshExplorer(req.paths);
            break;
        case 'sync':
            cancelQueries();
            documents.sync(req.document);
            break;
        case 'tabs':
            if (supports('tabs')) documents.syncTabs(req);
            break;
        case 'save':
            documents.markSaved(req.path);
            break;
        case 'configuration':
            if (typeof req.shell === 'string' && req.shell && req.shell !== api.env.shell) {
                api.env.shell = req.shell;
                shellChanges.fire(req.shell);
            }
            documents.reloadSettings();
            break;
    }
}
async function dispatch(req) {
    if (req.op === 'start') return start(req);
    if (!root) throw new Error('Expected a start request');
    if (lifecycle.has(req.op)) {
        update(req);
        if (req.op === 'sync') await activateLanguage();
    } else if (req.op === 'invokeLens' && supports('codeLenses')) {
        await providers.invokeLens(req);
    } else if (['inlineShown', 'inlinePartial', 'inlineRejected'].includes(req.op) && supports('inlineFeedback')) {
        providers.inlineFeedback(req);
    } else if (req.op === 'completionAccepted') {
        await providers.completionAccepted(req.key);
    } else if (req.op === 'statusCommand' && supports('statusBar')) {
        await runStatusCommand(req.key);
    } else if (req.op === 'command') {
        await commands.executeCommand(req.id, ...(req.args || []));
    } else if (queries.has(req.op)) {
        query(req).catch(error => failure(error, req.op));
    } else throw new Error('Unknown extension host request: ' + req.op);
}
function cancelRequests() {
    quick.dispose();
    for (const key of prompts.keys()) reply({ key, value: null });
    for (const resolve of requests.values()) resolve({ value: false });
}
async function stop() {
    stopping = true;
    nativeViews.dispose();
    links.dispose();
    previews.dispose();
    debugging.dispose();
    chatService.dispose();
    cancelQueries();
    cancelRequests();
    for (const tree of trees.values()) tree.view.dispose();
    for (const ext of [...registry.values()].reverse()) {
        if (!ext.isActive || !ext.context) continue;
        try {
            await ext.module.deactivate?.();
        } catch (e) {
            failure(e, ext.id);
        }
        Disposable.from(...ext.context.subscriptions).dispose();
    }
    taskService.dispose();
    output.dispose();
    providers.dispose();
    documents.dispose();
}

const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
let pending = Promise.resolve();
lines.on('line', line => {
    let req;
    try {
        req = JSON.parse(line);
    } catch (err) {
        return failure(err, 'Invalid host message');
    }
    if (req.op === 'terminalClosed' && supports('terminals')) {
        taskService.terminalClosed(req);
        return;
    }
    if (req.op === 'secretStorage' && req.action === 'revoke' && supports('secretStorage')) {
        secretStorage.revoke();
        return;
    }
    if (req.op === 'terminalState' && supports('terminalState')) {
        taskService.terminalState(req);
        return;
    }
    if (req.op === 'outputControl' && supports('output')) {
        output.receive(req).catch(err => failure(err, 'Output'));
        return;
    }
    if (req.op === 'commentControl' && supports('comments')) {
        debugging.commentControl(req).catch(err => failure(err, 'Comments'));
        return;
    }
    if (req.op === 'scmControl' && supports('scm')) {
        debugging.scmControl(req).catch(err => failure(err, 'Source Control'));
        return;
    }
    if (req.op === 'notebookControl' && supports('notebooks')) {
        documents.notebookControl(req);
        return;
    }
    if (req.op === 'treeControl' && supports('treeViews')) {
        nativeViews.receive(req).catch(err => failure(err, 'Extension view'));
        return;
    }
    if (req.op === 'testControl' && supports('testing')) {
        taskService.testControl(req);
        return;
    }
    // A provider or command may await an editor operation. Its resulting sync
    // and subsequent acknowledgement must not wait behind that same command.
    if (req.op === 'reply') {
        if (requests.has(req.key)) requests.get(req.key)(req);
        else if (!quick.receive(req)) reply(req);
        return;
    }
    if (req.op === 'quickInput' && supports('quickInput')) {
        try {
            quick.receive(req);
        } catch (err) {
            failure(err, 'Quick input');
        }
        return;
    }
    if (root && lifecycle.has(req.op) && (requests.size || quick.visible || documents.navigating)) {
        try {
            update(req);
        } catch (err) {
            failure(err);
        }
        if (req.op === 'sync') pending = pending.then(activateLanguage).catch(error => failure(error));
        return;
    }
    pending = pending.then(() => dispatch(req)).catch(error => failure(error, req.id || req.op));
});
lines.on('close', () => {
    setTimeout(() => process.exit(0), 1200).unref();
    // Close active listeners and child processes even if an extension leaves
    // its activation promise unresolved.
    previews.dispose();
    debugging.dispose();
    taskService.dispose();
    cancelRequests();
    pending.finally(stop).finally(() => process.exit(0));
});
