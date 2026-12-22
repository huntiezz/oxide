// Document snapshots, tabs, storage and local and provider-backed filesystems.
// Native edits go through the Rust workbench. Only an explicit filesystem
// operation is allowed to bypass editor buffers.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const {
    Uri,
    Position,
    Range,
    Selection,
    TextEdit,
    WorkspaceEdit,
    FileSystemError,
    FileType,
    RelativePattern,
    TabInputText,
    NotebookData,
    NotebookCellData,
    NotebookRange,
    TextDocumentSaveReason
} = require('./extension-types.cjs');

const slash = p => p.replace(/\\/g, '/');
const clamp = (n, max) => Math.max(0, Math.min(Number.isFinite(n) ? Math.trunc(n) : 0, max));
const within = (base, file) => {
    const relative = path.relative(base, file);
    return !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith('..' + path.sep);
};
const uriKey = uri =>
    uri.scheme === 'file' && process.platform === 'win32' ? uri.toString().toLowerCase() : uri.toString();
const nativePath = uri => (uri.scheme === 'file' ? uri.fsPath : uri.toString());
const snapshotUri = snapshot => (snapshot.uri ? Uri.parse(snapshot.uri, true) : Uri.file(snapshot.path));
const fileType = info =>
    info.isSymbolicLink()
        ? FileType.SymbolicLink
        : info.isFile()
          ? FileType.File
          : info.isDirectory()
            ? FileType.Directory
            : FileType.Unknown;
const identity = d => ({ path: d._path, version: d.version });
const fileErrors = {
    ENOENT: 'FileNotFound',
    EEXIST: 'FileExists',
    EISDIR: 'FileIsADirectory',
    ENOTDIR: 'FileNotADirectory',
    EACCES: 'NoPermissions',
    EPERM: 'NoPermissions',
    EBUSY: 'Unavailable'
};

function localFileSystem(host, protect) {
    // Limit host-originated writes to the trusted project and extension storage.
    // Extension code itself runs in Node, so this is not a security sandbox.
    async function writable(uri) {
        const file = path.resolve(uri.fsPath);
        const base = [host.storage, ...host.roots]
            .filter(dir => within(dir, file))
            .sort((a, b) => b.length - a.length)[0];
        if (!base || !path.relative(base, file) || host.roots.some(dir => within(file, dir)) || protect(file))
            throw FileSystemError.NoPermissions(uri);
        if (base === host.storage) await fs.promises.mkdir(base, { recursive: true });
        const canonical = await fs.promises.realpath(base);
        let ancestor = file;
        for (;;) {
            try {
                const stat = await fs.promises.lstat(ancestor);
                if (stat.isSymbolicLink() || (stat.isFile() && stat.nlink > 1))
                    throw FileSystemError.NoPermissions(uri);
                break;
            } catch (e) {
                if (e.code !== 'ENOENT' || path.dirname(ancestor) === ancestor) throw e;
                ancestor = path.dirname(ancestor);
            }
        }
        const resolved = path.resolve(await fs.promises.realpath(ancestor), path.relative(ancestor, file));
        if (!within(canonical, resolved) || !path.relative(canonical, resolved) || protect(resolved))
            throw FileSystemError.NoPermissions(uri);
        return resolved;
    }
    return {
        async stat(uri) {
            const s = await fs.promises.stat(uri.fsPath);
            return { type: fileType(s), ctime: s.ctimeMs, mtime: s.mtimeMs, size: s.size };
        },
        async readDirectory(uri) {
            const entries = await fs.promises.readdir(uri.fsPath, { withFileTypes: true });
            return entries.map(item => [item.name, fileType(item)]);
        },
        readFile: uri => fs.promises.readFile(uri.fsPath),
        async createDirectory(uri) {
            const file = await writable(uri);
            await fs.promises.mkdir(file, { recursive: true });
        },
        async writeFile(uri, bytes, options = {}) {
            const file = await writable(uri);
            if (options.create !== false) await fs.promises.mkdir(path.dirname(file), { recursive: true });
            const flag = options.overwrite === false ? 'wx' : 'w';
            if (options.create === false) await fs.promises.stat(file);
            await fs.promises.writeFile(file, bytes, { flag });
        },
        async delete(uri, options = {}) {
            if (options.useTrash) throw FileSystemError.Unavailable('The native host has no recycle bin API.');
            const file = await writable(uri);
            if ((await fs.promises.lstat(file)).isDirectory() && !options.recursive) await fs.promises.rmdir(file);
            else await fs.promises.rm(file, { recursive: !!options.recursive });
        },
        async rename(from, to, options = {}) {
            const source = await writable(from),
                target = await writable(to);
            if (!options.overwrite && fs.existsSync(target)) throw FileSystemError.FileExists(to);
            await fs.promises.rename(source, target);
        },
        async copy(from, to, options = {}) {
            const target = await writable(to);
            if (!options.overwrite && fs.existsSync(target)) throw FileSystemError.FileExists(to);
            await fs.promises.cp(from.fsPath, target, {
                recursive: true,
                force: !!options.overwrite,
                errorOnExist: !options.overwrite,
                async filter(source, destination) {
                    if ((await fs.promises.lstat(source)).isSymbolicLink())
                        throw FileSystemError.NoPermissions('Cannot copy links through the native host');
                    await writable(Uri.file(destination));
                    return true;
                }
            });
        }
    };
}

function fileSystems(host, protect) {
    const { Disposable, EventEmitter } = host;
    const providers = new Map(),
        changed = new EventEmitter();
    providers.set('file', { provider: localFileSystem(host, protect), writable: true });
    providers.set('vscode', { provider: require('./extension-schemas.cjs')(host), writable: false });
    function registerFileSystemProvider(scheme, provider, options = {}) {
        if (!/^[\w+.-]+$/.test(scheme) || providers.has(scheme) || scheme === 'untitled')
            throw new Error('Unavailable file system scheme: ' + scheme);
        const subscription = provider.onDidChangeFile?.(events => changed.fire(events));
        const entry = { provider, writable: !options.isReadonly };
        providers.set(scheme, entry);
        return new Disposable(() => {
            subscription?.dispose();
            if (providers.get(scheme) === entry) providers.delete(scheme);
        });
    }
    async function call(method, uri, ...args) {
        if (!providers.has(uri.scheme)) await host.activateFor('onFileSystem:' + uri.scheme);
        const entry = providers.get(uri.scheme);
        if (!entry) throw FileSystemError.Unavailable(uri);
        if (!entry.writable && !['readFile', 'readDirectory', 'stat'].includes(method))
            throw FileSystemError.NoPermissions(uri);
        if (typeof entry.provider[method] !== 'function') throw FileSystemError.Unavailable(uri);
        try {
            return await entry.provider[method](uri, ...args);
        } catch (e) {
            const code = fileErrors[e.code];
            if (!code) throw e;
            throw new FileSystemError(e.message, code);
        }
    }
    const api = {
        stat: uri => call('stat', uri),
        readDirectory: uri => call('readDirectory', uri),
        readFile: uri => call('readFile', uri),
        createDirectory: uri => call('createDirectory', uri),
        writeFile: (uri, bytes) => call('writeFile', uri, bytes, { create: true, overwrite: true }),
        delete: (uri, opts = {}) => call('delete', uri, { recursive: false, ...opts }),
        async rename(from, to, opts = {}) {
            if (from.scheme !== to.scheme) throw FileSystemError.Unavailable('Cannot rename across schemes');
            await call('rename', from, to, { overwrite: false, ...opts });
        },
        async copy(from, to, opts = {}) {
            if (from.scheme === to.scheme && providers.get(from.scheme)?.provider.copy)
                return call('copy', from, to, { overwrite: false, ...opts });
            const content = await api.readFile(from);
            await call('writeFile', to, content, { create: true, overwrite: !!opts.overwrite });
        },
        isWritableFileSystem: scheme => providers.get(scheme)?.writable
    };
    return { api, call, registerFileSystemProvider, providers, changed };
}

function normalizeEdits(doc, changes) {
    const edits = [];
    let lineEnding;
    for (const { range, newText, newEol } of changes) {
        if (newEol) {
            lineEnding = newEol;
            continue;
        }
        if (typeof newText !== 'string') throw new TypeError('Expected text for an edit');
        const start = doc.offsetAt(range.start),
            end = doc.offsetAt(range.end);
        if (end < start) throw new RangeError('Reversed edit');
        edits.push({ start, end, text: newText });
    }
    edits.sort((a, b) => a.start - b.start || a.end - b.end);
    if (edits.some((e, i) => i && e.start < edits[i - 1].end)) throw new Error('Overlapping edits');
    if (!lineEnding) return edits;
    const original = doc.getText();
    const text = replace(original, edits).replace(/\r\n|\r|\n/g, lineEnding === 1 ? '\n' : '\r\n');
    return text === original ? [] : [{ start: 0, end: original.length, text }];
}
function replace(source, edits) {
    let at = 0;
    const parts = [];
    for (const { start, end, text } of edits) {
        parts.push(source.slice(at, start), text);
        at = end;
    }
    parts.push(source.slice(at));
    return parts.join('');
}
function changeFor(doc, next) {
    // Keep an edit boundary out of surrogate pairs and CRLF sequences.
    const prev = doc.getText();
    let offset = 0,
        a = prev.length,
        b = next.length;
    while (offset < a && offset < b && prev[offset] === next[offset]) offset++;
    if (offset > 0 && /[\r\uD800-\uDBFF]/.test(prev[offset - 1])) offset--;
    while (a > offset && b > offset && prev[a - 1] === next[b - 1]) {
        a--;
        b--;
    }
    if (a < prev.length && /[\n\uDC00-\uDFFF]/.test(prev[a])) {
        a++;
        b++;
    }
    return {
        rangeOffset: offset,
        rangeLength: a - offset,
        text: next.slice(offset, b),
        range: new Range(doc.positionAt(offset), doc.positionAt(a))
    };
}

function createWorkspace(host) {
    const { EventEmitter, Disposable, CancellationTokenSource, failure, request, send, supports } = host;
    let editor,
        nextUntitled = 1,
        navigating = 0;
    const docs = new Map(),
        tabs = new Map(),
        content = new Map(),
        languageOverrides = new Map();
    const openTasks = new Map(),
        refreshTasks = new Map(),
        notebookTypes = new Map(),
        notebooks = new Map();
    const decorations = new Map();
    let decorationId = 0;
    function createTextEditorDecorationType(options) {
        const key = 'ext-style-' + ++decorationId;
        const style = {};
        for (const name of [
            'color',
            'backgroundColor',
            'fontStyle',
            'fontWeight',
            'opacity',
            'textDecoration',
            'isWholeLine'
        ]) {
            const value = options[name];
            if (typeof value === 'string' || typeof value === 'boolean') style[name] = value;
            else if (typeof value?.id === 'string') style[name] = value.id;
        }
        decorations.set(key, style);
        return {
            key,
            dispose() {
                if (decorations.delete(key) && editor)
                    send('decorations', { ...identity(editor.document), key, ranges: [], style: {} });
            }
        };
    }
    function setDecorations(type, ranges) {
        if (this !== editor) return;
        const style = decorations.get(type.key);
        if (!style) throw new Error('Unknown or disposed text decoration');
        const doc = this.document;
        send('decorations', {
            ...identity(doc),
            key: type.key,
            style,
            ranges: ranges.slice(0, 20000).map(value => {
                const range = value.range ?? value;
                return { start: doc.offsetAt(range.start), end: doc.offsetAt(range.end) };
            })
        });
    }
    function revealRange(range, mode = 0) {
        if (!isVisible(this)) return;
        const doc = this.document;
        return request('reveal', {
            action: 'range',
            ...viewIdentity(this),
            start: doc.offsetAt(range.start),
            end: doc.offsetAt(range.end),
            mode
        }).catch(error => failure(error, 'Reveal Range'));
    }
    const events = {};
    for (const name of [
        'OpenTextDocument',
        'CloseTextDocument',
        'ChangeTextDocument',
        'SaveTextDocument',
        'ChangeActiveTextEditor',
        'ChangeVisibleTextEditors',
        'ChangeTextEditorSelection',
        'ChangeTextEditorOptions',
        'ChangeTextEditorVisibleRanges',
        'ChangeTextEditorViewColumn',
        'ChangeWindowState',
        'ChangeConfiguration',
        'CreateFiles',
        'RenameFiles',
        'DeleteFiles',
        'ChangeTabs',
        'ChangeTabGroups',
        'OpenNotebookDocument',
        'ChangeNotebookDocument',
        'SaveNotebookDocument',
        'CloseNotebookDocument',
        'ChangeWorkspaceFolders',
        'ChangeWorkspaceFolderLocations',
        'ChangeWorkspaceTrustedFolders',
        'ChangeActiveNotebookEditor',
        'ChangeVisibleNotebookEditors',
        'ChangeNotebookEditorSelection',
        'ChangeNotebookEditorVisibleRanges'
    ])
        events[name] = new EventEmitter();
    const expose = (...names) => Object.fromEntries(names.map(name => ['onDid' + name, events[name].event]));
    const lifecycle = {};
    for (const name of ['SaveTextDocument', 'CreateFiles', 'DeleteFiles', 'RenameFiles', 'SaveNotebookDocument'])
        lifecycle[name] = new EventEmitter();
    const fileSystem = fileSystems(host, file => {
        for (const d of docs.values())
            if ((d._native || d.isDirty) && d.uri.scheme === 'file' && within(file, d.uri.fsPath)) return true;
        for (const tab of tabs.values())
            if (tab.input.uri.scheme === 'file' && within(file, tab.input.uri.fsPath)) return true;
        return false;
    });
    const workspaceFs = fileSystem.api;
    const docFor = uri => docs.get(uriKey(uri));
    function preferredLanguage(uri) {
        const key = uriKey(uri);
        if (languageOverrides.has(key)) return languageOverrides.get(key);
        const basename = path.posix.basename(uri.path).toLowerCase();
        let best = '',
            id;
        for (const e of host.registry.values()) {
            for (const language of [].concat(e.packageJSON.contributes?.languages || [])) {
                if (language.filenames?.some(n => n.toLowerCase() === basename)) return language.id;
                for (const ext of language.extensions || []) {
                    if (basename.endsWith(ext.toLowerCase()) && ext.length > best.length) {
                        best = ext;
                        id = language.id;
                    }
                }
            }
        }
        const ext = path.posix.extname(basename).slice(1);
        return (
            id ||
            {
                ts: 'typescript',
                tsx: 'typescriptreact',
                js: 'javascript',
                jsx: 'javascriptreact',
                rs: 'rust',
                py: 'python',
                cs: 'csharp',
                json: 'json',
                jsonc: 'jsonc',
                md: 'markdown',
                txt: 'plaintext',
                html: 'html',
                css: 'css',
                yml: 'yaml',
                yaml: 'yaml',
                cpp: 'cpp',
                h: 'c',
                c: 'c',
                sh: 'shellscript',
                lua: 'lua',
                luau: 'luau',
                toml: 'toml',
                go: 'go'
            }[ext] ||
            'plaintext'
        );
    }

    class Document {
        constructor(uri, text, language = preferredLanguage(uri), version = 1, dirty = false) {
            this.uri = uri;
            this._path = nativePath(uri);
            this.fileName = uri.fsPath;
            this._native = false;
            this._readOnly = false;
            this.languageId = language;
            this.isUntitled = uri.scheme === 'untitled';
            this.isClosed = false;
            this.encoding = 'utf8';
            this._update(text, version, dirty);
        }
        _update(text, version, dirty) {
            this._text = text;
            this.version = version;
            this.isDirty = dirty;
            this.eol = text.includes('\r\n') ? 2 : 1;
            this._starts = [0];
            const eol = /\r\n|\r|\n/g;
            while (eol.exec(text)) this._starts.push(eol.lastIndex);
            this.lineCount = this._starts.length;
        }
        _lineEnd(line) {
            if (line + 1 === this.lineCount) return this._text.length;
            const end = this._starts[line + 1] - 1;
            return end > 0 && this._text[end] === '\n' && this._text[end - 1] === '\r' ? end - 1 : end;
        }
        lineAt(input) {
            const n = typeof input === 'number' ? input : input.line;
            if (!Number.isInteger(n) || n < 0 || n >= this.lineCount) throw new RangeError('Line out of range');
            const text = this._text.slice(this._starts[n], this._lineEnd(n));
            const range = new Range(n, 0, n, text.length);
            const first = text.match(/^\s*/)[0].length;
            return {
                lineNumber: n,
                text,
                range,
                firstNonWhitespaceCharacterIndex: first,
                isEmptyOrWhitespace: first === text.length,
                rangeIncludingLineBreak: n + 1 < this.lineCount ? new Range(n, 0, n + 1, 0) : range
            };
        }
        offsetAt(position) {
            if (position.line >= this.lineCount) return this._text.length;
            const n = Math.max(0, position.line);
            return this._starts[n] + clamp(position.character, this._lineEnd(n) - this._starts[n]);
        }
        positionAt(value) {
            const offset = clamp(value, this._text.length);
            let lo = 0,
                hi = this.lineCount;
            while (lo + 1 < hi) {
                const m = (lo + hi) >>> 1;
                if (this._starts[m] <= offset) lo = m;
                else hi = m;
            }
            return new Position(lo, Math.min(offset, this._lineEnd(lo)) - this._starts[lo]);
        }
        getText(range) {
            return range ? this._text.slice(this.offsetAt(range.start), this.offsetAt(range.end)) : this._text;
        }
        getWordRangeAtPosition(p, re = host.wordPattern(this.languageId) || /[\p{L}\d_$]+/u) {
            const line = this.lineAt(p);
            const pattern = new RegExp(re.source, re.flags.replace(/[gy]/g, '') + 'g');
            for (const match of line.text.matchAll(pattern)) {
                const end = match.index + match[0].length;
                if (match[0] && match.index <= p.character && end >= p.character)
                    return new Range(p.line, match.index, p.line, end);
            }
        }
        validatePosition(p) {
            return this.positionAt(this.offsetAt(p));
        }
        validateRange(range) {
            return new Range(this.validatePosition(range.start), this.validatePosition(range.end));
        }
        async save() {
            return saveDocument(this);
        }
    }

    function viewIdentity(view) {
        return { ...identity(view.document), ...(supports('tabGroups') ? { group: view._group.id } : {}) };
    }
    function isVisible(view) {
        return !view.document.isClosed && views.get(view._group.id) === view;
    }
    class Editor {
        constructor(doc, group) {
            this.document = doc;
            this._group = group;
            this.viewColumn = group.viewColumn;
            this.visibleRanges = [];
        }
        get selection() {
            return this._selection;
        }
        set selection(s) {
            if (!isVisible(this)) return;
            this._selection = s;
            const doc = this.document;
            send('select', {
                ...viewIdentity(this),
                anchor: doc.offsetAt(s.anchor),
                head: doc.offsetAt(s.active)
            });
            events.ChangeTextEditorSelection.fire({ textEditor: this, selections: [s], kind: 3 });
        }
        get selections() {
            return [this.selection];
        }
        set selections(list) {
            if (list.length !== 1) throw new Error('Extension selections require one cursor');
            this.selection = list[0];
        }
        async edit(callback) {
            if (!isVisible(this) || this.document._readOnly) return false;
            const edits = [];
            const builder = {
                insert: (pos, text) => edits.push(TextEdit.insert(pos, text)),
                replace: (target, text) =>
                    edits.push(target.start ? TextEdit.replace(target, text) : TextEdit.insert(target, text)),
                delete: range => edits.push(TextEdit.delete(range)),
                setEndOfLine: eol => edits.push(TextEdit.setEndOfLine(eol))
            };
            callback(builder);
            return applyEdits(this.document, edits, this);
        }
        async insertSnippet(snippet, at = this.selection) {
            if (!isVisible(this) || this.document._readOnly) return false;
            if (Array.isArray(at)) {
                if (at.length !== 1) throw new Error('Extension snippets require one cursor');
                at = at[0];
            }
            const doc = this.document;
            return dispatchEdit('snippet', {
                ...viewIdentity(this),
                text: snippet.value,
                start: doc.offsetAt(at.start || at),
                end: doc.offsetAt(at.end || at)
            });
        }
    }

    function register(doc) {
        const key = uriKey(doc.uri);
        const old = docs.get(key);
        if (old === doc) return;
        if (old) retire(old);
        docs.set(key, doc);
        events.OpenTextDocument.fire(doc);
    }
    function retire(doc) {
        if (doc.isClosed) return;
        doc.isClosed = true;
        const key = uriKey(doc.uri);
        if (docs.get(key) === doc) docs.delete(key);
        refreshTasks.get(key)?.cancel();
        refreshTasks.delete(key);
        events.CloseTextDocument.fire(doc);
    }
    function updateText(doc, snapshot) {
        const version = snapshot.version ?? doc.version + 1;
        const dirty = snapshot.dirty ?? doc.isDirty;
        const contentChanges = [];
        if (typeof snapshot.text === 'string' && snapshot.text !== doc.getText()) {
            contentChanges.push(changeFor(doc, snapshot.text));
            doc._update(snapshot.text, version, dirty);
        } else {
            if (version === doc.version && dirty === doc.isDirty) return;
            doc.version = version;
            doc.isDirty = dirty;
        }
        events.ChangeTextDocument.fire({ document: doc, contentChanges, reason: snapshot.reason });
    }
    function fromSnapshot(snapshot, active) {
        const uri = snapshotUri(snapshot),
            key = uriKey(uri);
        let doc = docs.get(key);
        if (
            doc &&
            snapshot.text === undefined &&
            snapshot.version !== undefined &&
            snapshot.version !== doc.version
        ) {
            // Metadata alone cannot update a document. Retire a former active
            // document during the adjacent sync, without serving stale bytes.
            if (!active && doc !== editor?.document) retire(doc);
            return;
        }
        if (supports('documentLanguage') && typeof snapshot.language === 'string') languageOverrides.delete(key);
        const language =
            languageOverrides.get(key) ?? snapshot.language ?? doc?.languageId ?? preferredLanguage(uri);
        if (doc && doc.languageId !== language) {
            snapshot = { text: doc.getText(), ...snapshot };
            retire(doc);
            doc = undefined;
        }
        if (!doc) {
            if (snapshot.text === undefined) return;
            doc = new Document(uri, snapshot.text, language, snapshot.version, snapshot.dirty);
            doc._path = snapshot.path;
            doc._native = true;
            doc._readOnly = snapshot.readOnly ?? content.has(uri.scheme);
            register(doc);
        } else {
            doc._path = snapshot.path;
            doc._native = true;
            doc._readOnly = snapshot.readOnly ?? doc._readOnly;
            updateText(doc, snapshot);
        }
        return doc;
    }

    // Text documents are shared by URI. Tab and editor identity additionally
    // includes the stable group id so moving focus never aliases two selections.
    class Group {
        constructor(id, column) {
            this.id = id;
            this.viewColumn = column;
            this._tabs = new Map();
        }
        get isActive() {
            return this === activeGroup;
        }
        get tabs() {
            return [...this._tabs.values()];
        }
        get activeTab() {
            return this.tabs.find(t => t.isActive);
        }
    }
    let activeGroup = new Group(1, 1);
    let groups = new Map([[activeGroup.id, activeGroup]]);
    let views = new Map();
    function syncTabs({ tabs: entries = [], active, groups: layout, activeGroup: focused }) {
        const split = supports('tabGroups') && Array.isArray(layout) && layout.length > 0;
        const rows = split ? layout : [{ id: 1, viewColumn: 1, active, tabs: entries }];
        const snapshots = new Map(entries.map(d => [d.path, d]));
        const old = groups;
        const previousFocus = activeGroup;
        const before = new Map(tabs);
        const tabChange = { opened: [], changed: [], closed: [] };
        const groupChange = { opened: [], changed: [], closed: [] };
        const changedGroups = new Set();
        groups = new Map();
        tabs.clear();
        for (const row of rows) {
            const id = row.id;
            const group = old.get(id) ?? new Group(id, row.viewColumn);
            groups.set(id, group);
            if (!old.has(id)) groupChange.opened.push(group);
            if (group.viewColumn !== row.viewColumn) {
                group.viewColumn = row.viewColumn;
                changedGroups.add(group);
            }
            const previous = group._tabs;
            const positions = [...previous.keys()];
            group._tabs = new Map();
            for (const item of row.tabs ?? []) {
                const view = typeof item === 'string' ? { path: item } : item;
                const d = snapshots.get(view.path);
                if (!d) continue;
                const uri = snapshotUri(d),
                    key = uriKey(uri);
                if (group._tabs.has(key)) continue;
                const existing = previous.get(key);
                const tab = existing ?? { input: new TabInputText(uri), group };
                const state = {
                    label: view.title ?? d.title ?? path.posix.basename(uri.path),
                    isActive: d.path === row.active,
                    isDirty: !!d.dirty,
                    isPinned: !!(view.pinned ?? d.pinned),
                    isPreview: !!(view.preview ?? d.preview)
                };
                if (!existing) {
                    tabChange.opened.push(tab);
                    if (old.has(id)) changedGroups.add(group);
                } else if (
                    positions[group._tabs.size] !== key ||
                    Object.entries(state).some(([k, v]) => tab[k] !== v)
                ) {
                    tabChange.changed.push(tab);
                    changedGroups.add(group);
                }
                Object.assign(tab, state, {
                    _path: d.path,
                    _version: d.version,
                    _key: key,
                    // Discard the source text here. Only the shared document keeps it.
                    _view: {
                        anchor: view.anchor ?? d.anchor,
                        head: view.head ?? d.head,
                        visible: view.visible ?? d.visible,
                        tabSize: d.tabSize,
                        insertSpaces: d.insertSpaces
                    }
                });
                group._tabs.set(key, tab);
                if (!tabs.has(key)) tabs.set(key, tab);
                previous.delete(key);
            }
            if (previous.size) {
                changedGroups.add(group);
                tabChange.closed.push(...previous.values());
            }
        }
        activeGroup = groups.get(focused) ?? groups.values().next().value;
        for (const [id, group] of old)
            if (!groups.has(id)) {
                groupChange.closed.push(group);
                tabChange.closed.push(...group.tabs);
            }
        if (previousFocus !== activeGroup) {
            if (groups.has(previousFocus.id)) changedGroups.add(previousFocus);
            if (old.has(activeGroup.id)) changedGroups.add(activeGroup);
        }
        groupChange.changed = [...changedGroups];
        for (const d of entries) {
            if (d.path === active) continue;
            const key = uriKey(snapshotUri(d));
            if (tabs.has(key) && (d.text !== undefined || docs.has(key))) fromSnapshot(d, false);
        }
        for (const key of before.keys()) {
            if (tabs.has(key)) continue;
            const doc = docs.get(key);
            if (doc && doc !== editor?.document) retire(doc);
            languageOverrides.delete(key);
        }
        // A focus change is paired with an adjacent sync containing the active
        // text. A split appearing beside an unchanged editor has no such sync.
        if (
            split &&
            (active ?? undefined) === editor?.document._path &&
            (!editor || editor._group === activeGroup)
        )
            refreshViews(editor?.document);
        if (Object.values(tabChange).some(items => items.length)) events.ChangeTabs.fire(tabChange);
        if (Object.values(groupChange).some(items => items.length)) events.ChangeTabGroups.fire(groupChange);
    }
    function refreshViews(activeDoc, snapshot) {
        const previous = views,
            last = editor,
            changes = [];
        views = new Map();
        editor = undefined;
        for (const group of groups.values()) {
            const tab = group.activeTab;
            const doc = group.isActive ? activeDoc : tab && docs.get(tab._key);
            if (!doc || doc.isClosed) continue;
            const reuse = previous.get(group.id);
            const view = reuse?.document === doc ? reuse : new Editor(doc, group);
            views.set(group.id, view);
            if (group.isActive) editor = view;
            const data = group.isActive ? snapshot : tab?._view;
            const oldOptions = view.options,
                oldSelection = view.selection;
            if (view.viewColumn !== group.viewColumn) {
                view.viewColumn = group.viewColumn;
                changes.push(['ChangeTextEditorViewColumn', { textEditor: view, viewColumn: view.viewColumn }]);
            }
            const previousOptions = group.isActive && snapshot ? undefined : oldOptions;
            view.options = {
                tabSize: data?.tabSize ?? previousOptions?.tabSize ?? 4,
                insertSpaces: data?.insertSpaces ?? previousOptions?.insertSpaces ?? true,
                indentSize: data?.tabSize ?? previousOptions?.indentSize ?? 4,
                cursorStyle: 1,
                lineNumbers: 1
            };
            if (
                oldOptions &&
                (oldOptions.tabSize !== view.options.tabSize ||
                    oldOptions.insertSpaces !== view.options.insertSpaces)
            )
                changes.push(['ChangeTextEditorOptions', { textEditor: view, options: view.options }]);
            const selection = new Selection(
                data?.anchor === undefined
                    ? (oldSelection?.anchor ?? doc.positionAt(0))
                    : doc.positionAt(data.anchor),
                data?.head === undefined ? (oldSelection?.active ?? doc.positionAt(0)) : doc.positionAt(data.head)
            );
            if (
                !oldSelection ||
                !oldSelection.anchor.isEqual(selection.anchor) ||
                !oldSelection.active.isEqual(selection.active)
            ) {
                view._selection = selection;
                changes.push(['ChangeTextEditorSelection', { textEditor: view, selections: [selection] }]);
            }
            if (Array.isArray(data?.visible)) {
                const ranges = data.visible.map(r => new Range(doc.positionAt(r.start), doc.positionAt(r.end)));
                if (
                    ranges.length !== view.visibleRanges.length ||
                    ranges.some((r, i) => !r.isEqual(view.visibleRanges[i]))
                ) {
                    view.visibleRanges = ranges;
                    changes.push(['ChangeTextEditorVisibleRanges', { textEditor: view, visibleRanges: ranges }]);
                }
            }
        }
        if (previous.size !== views.size || [...views].some(([key, v]) => previous.get(key) !== v))
            events.ChangeVisibleTextEditors.fire([...views.values()]);
        if (last !== editor) events.ChangeActiveTextEditor.fire(editor);
        for (const [event, value] of changes) events[event].fire(value);
    }
    function sync(next) {
        const previous = editor?.document;
        if (previous && (!next || previous._path !== next.path)) {
            const tab = tabs.get(uriKey(previous.uri));
            if (!supports('tabs') || !tab || (tab._version !== undefined && tab._version !== previous.version))
                retire(previous);
        }
        if (!supports('tabs')) syncTabs({ tabs: next ? [next] : [], active: next?.path ?? null });
        if (supports('tabGroups') && groups.has(next?.group)) activeGroup = groups.get(next.group);
        const doc = next && fromSnapshot(next, true);
        refreshViews(doc, next);
        if (!doc) return;
        const changed = [];
        for (const group of groups.values()) {
            const tab = group._tabs.get(uriKey(doc.uri));
            if (tab && tab.isDirty !== doc.isDirty) {
                tab.isDirty = doc.isDirty;
                changed.push(tab);
            }
        }
        if (changed.length) events.ChangeTabs.fire({ opened: [], closed: [], changed });
    }

    async function setTextDocumentLanguage(doc, language) {
        if (doc.isClosed || doc !== docFor(doc.uri)) throw new Error('Document has been closed');
        if (typeof language !== 'string' || !language) throw new TypeError('Expected a language identifier');
        if (doc.languageId === language) return doc;
        if (nativeNotebooks.managed(doc._notebook))
            throw new Error('Change this cell language in the notebook editor.');
        if (doc._native && supports('documentLanguage')) {
            const ok = await request('document', { action: 'language', ...identity(doc), language });
            const next = docFor(doc.uri);
            if (!ok || next?.languageId !== language) throw new Error('The language mode change was rejected');
            await host.activateFor('onLanguage', 'onLanguage:' + language);
            return next;
        }
        languageOverrides.set(uriKey(doc.uri), language);
        const next = new Document(doc.uri, doc.getText(), language, doc.version, doc.isDirty);
        next._path = doc._path;
        next._native = doc._native;
        next._readOnly = doc._readOnly;
        for (const view of views.values()) if (view.document === doc) view.document = next;
        register(next);
        await host.activateFor('onLanguage', 'onLanguage:' + language);
        return next;
    }

    function markSaved(savedPath) {
        const doc = savedPath ? [...docs.values()].find(d => d._path === savedPath) : editor?.document;
        if (!doc) return;
        doc._saveCount = (doc._saveCount || 0) + 1;
        updateText(doc, { dirty: false, version: doc.version });
        events.SaveTextDocument.fire(doc);
        if (
            doc.uri.scheme === 'file' &&
            (host.workspaceFile?.fsPath === doc.fileName ||
                host.roots.some(dir => path.join(dir, '.vscode', 'settings.json') === doc.fileName))
        )
            reloadSettings();
    }

    async function dispatchEdit(op, data) {
        if (supports('editAck')) return !!(await request(op, data));
        send(op, data);
        return true;
    }
    async function applyEdits(doc, changes, target) {
        if (!doc || doc.isClosed || doc._readOnly) return false;
        const edits = normalizeEdits(doc, changes);
        if (!edits.length) return true;
        if (target || doc === editor?.document)
            return dispatchEdit('edit', { ...viewIdentity(target ?? editor), edits });
        if (!doc._native && doc.uri.scheme !== 'file') {
            updateText(doc, { text: replace(doc.getText(), edits), dirty: true });
            return true;
        }
        return applyTextBatch([{ doc, edits }]);
    }
    async function applyTextBatch(plans) {
        if (plans.some(({ doc }) => doc.isClosed || doc._readOnly)) return false;
        if (plans.length === 0) return true;
        if (plans.length === 1 && plans[0].doc === editor?.document)
            return dispatchEdit('edit', { ...viewIdentity(editor), edits: plans[0].edits });
        if (!supports('workspaceEdits')) throw new Error('This workbench only accepts edits to the active editor');
        const documents = plans.map(({ doc, edits }) => ({
            path: doc._path,
            ...(doc._native ? { version: doc.version } : { text: doc.getText() }),
            edits
        }));
        return !!(await request('workspaceEdits', { documents }));
    }

    // WaitUntil listeners must contribute their promises synchronously. Apply
    // their text edits before running the save or file operation.
    async function fireWill(name, data) {
        const results = [];
        let accepting = true;
        lifecycle[name].fire({
            ...data,
            waitUntil(promise) {
                if (!accepting) throw new Error('waitUntil must be called during the event');
                results.push(Promise.resolve(promise));
            }
        });
        accepting = false;
        for (const value of await Promise.all(results)) {
            if (value instanceof WorkspaceEdit && !(await applyWorkspaceEdit(value))) return false;
            if (Array.isArray(value) && data.document && !(await applyEdits(data.document, value))) return false;
        }
        return true;
    }
    async function saveDocument(doc, saveAs = false) {
        if (doc.isClosed || doc._readOnly) return false;
        if (!doc.isDirty && !saveAs) return true;
        if (saveAs && !supports('saveAs')) throw new Error('Save As is unavailable in this workbench');
        if (!(await fireWill('SaveTextDocument', { document: doc, reason: TextDocumentSaveReason.Manual })))
            return false;
        const before = doc._saveCount || 0;
        if (doc._native || doc.isUntitled) {
            if (!supports('document')) return false;
            const ok = await request('document', { action: saveAs ? 'saveAs' : 'save', ...identity(doc) });
            if (!ok) return false;
        } else if (doc.uri.scheme !== 'file' && workspaceFs.isWritableFileSystem(doc.uri.scheme)) {
            await workspaceFs.writeFile(doc.uri, encode(doc.getText(), { encoding: doc.encoding }));
        } else return false;
        if (!doc.isClosed && before === (doc._saveCount || 0)) markSaved(doc._path);
        return true;
    }
    const tabGroups = {
        get all() {
            return [...groups.values()];
        },
        get activeTabGroup() {
            return activeGroup;
        },
        ...expose('ChangeTabs', 'ChangeTabGroups'),
        async close(target, preserveFocus = false) {
            const requested = [].concat(target);
            if (requested.some(t => t instanceof Group && groups.get(t.id) !== t)) return false;
            const list = [...new Set(requested.flatMap(t => (t instanceof Group ? t.tabs : [t])))];
            if (!supports('document')) return false;
            for (const tab of list) {
                if (
                    !tab?.input ||
                    !tab.group ||
                    groups.get(tab.group.id) !== tab.group ||
                    tab.group._tabs.get(tab._key) !== tab
                )
                    return false;
                const doc = docFor(tab.input.uri);
                if (
                    !(await request('document', {
                        action: 'close',
                        path: tab._path,
                        ...(supports('tabGroups') ? { group: tab.group.id, preserveFocus: !!preserveFocus } : {}),
                        version: doc?.version ?? tab._version
                    }))
                )
                    return false;
            }
            return true;
        }
    };

    function encodingName(encoding = 'utf8') {
        return encoding.toLowerCase().replace(/[-_]/g, '');
    }
    function detectEncoding(bytes) {
        if (bytes[0] === 0xff && bytes[1] === 0xfe) return 'utf16le';
        if (bytes[0] === 0xfe && bytes[1] === 0xff) return 'utf16be';
        if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) return 'utf8bom';
        return 'utf8';
    }
    function decode(bytes, opts = {}) {
        const name = encodingName(opts.encoding ?? detectEncoding(bytes));
        return new TextDecoder(
            name === 'utf8bom'
                ? 'utf8'
                : name === 'utf16be'
                  ? 'utf-16be'
                  : name === 'utf16le'
                    ? 'utf-16le'
                    : name === 'utf8'
                      ? 'utf-8'
                      : opts.encoding,
            { fatal: true }
        ).decode(bytes);
    }
    function encode(text, opts = {}) {
        const name = encodingName(opts.encoding);
        if (name === 'utf8' || name === 'utf8bom')
            return new TextEncoder().encode((name === 'utf8bom' ? '\uFEFF' : '') + text);
        if (name === 'utf16be' || name === 'utf16le') {
            const bytes = Buffer.from('\uFEFF' + text, 'utf16le');
            return name === 'utf16le' ? bytes : bytes.swap16();
        }
        if (name === 'latin1' || name === 'ascii') return Buffer.from(text, name);
        throw new Error('Unsupported output encoding: ' + name);
    }
    async function refreshVirtual(uri) {
        const key = uriKey(uri),
            doc = docs.get(key),
            provider = content.get(uri.scheme);
        if (!doc || !provider) return;
        const source = new CancellationTokenSource();
        refreshTasks.get(key)?.cancel();
        refreshTasks.set(key, source);
        try {
            const text = await provider.provideTextDocumentContent(uri, source.token);
            if (
                source.token.isCancellationRequested ||
                typeof text !== 'string' ||
                docs.get(key) !== doc ||
                doc.getText() === text
            )
                return;
            if (doc._native && supports('document')) {
                await request('document', {
                    action: 'refresh',
                    ...identity(doc),
                    text,
                    uri: uri.toString(),
                    language: doc.languageId,
                    readOnly: true
                });
            } else updateText(doc, { text, dirty: false });
        } finally {
            source.dispose();
            if (refreshTasks.get(key) === source) refreshTasks.delete(key);
        }
    }
    function registerTextDocumentContentProvider(scheme, provider) {
        if (['file', 'untitled'].includes(scheme) || content.has(scheme) || !/^[a-z][\w+.-]*$/i.test(scheme))
            throw new Error('Unavailable text document scheme: ' + scheme);
        const listener = provider.onDidChange?.(uri => refreshVirtual(uri));
        content.set(scheme, provider);
        return new Disposable(() => {
            listener?.dispose();
            if (content.get(scheme) === provider) content.delete(scheme);
            for (const [key, doc] of docs) {
                if (doc.uri.scheme !== scheme) continue;
                refreshTasks.get(key)?.cancel();
                if (!doc._native) retire(doc);
            }
        });
    }
    async function openTextDocument(input, opts = {}) {
        if (typeof input === 'string') {
            if (!path.isAbsolute(input)) throw new TypeError('Expected an absolute local path');
            input = Uri.file(input);
        }
        if (!input?.scheme) {
            opts = input ?? {};
            input = Uri.from({ scheme: 'untitled', path: 'Untitled-' + nextUntitled++ });
        }
        const uri = input,
            key = uriKey(uri),
            existing = docs.get(key);
        if (existing && (!opts.encoding || opts.encoding === existing.encoding)) return existing;
        if (existing?.isDirty) throw new Error('Cannot reopen a modified file with a different encoding');
        if (openTasks.has(key)) return openTasks.get(key);
        const opening = (async () => {
            let text,
                readOnly = false,
                encoding = 'utf8';
            if (uri.scheme === 'untitled') text = opts.content ?? '';
            else if (content.has(uri.scheme)) {
                const source = new CancellationTokenSource();
                try {
                    text = await content.get(uri.scheme).provideTextDocumentContent(uri, source.token);
                } finally {
                    source.dispose();
                }
                readOnly = true;
            } else {
                if (tabs.get(key)?.isDirty)
                    throw FileSystemError.Unavailable('The modified buffer has not been synchronized');
                const bytes = await workspaceFs.readFile(uri);
                encoding = opts.encoding ?? detectEncoding(bytes);
                text = decode(bytes, { encoding });
                readOnly = !workspaceFs.isWritableFileSystem(uri.scheme);
            }
            if (typeof text !== 'string') throw FileSystemError.Unavailable(uri);
            if (docs.get(key) !== existing && docs.has(key)) return docs.get(key);
            const doc = new Document(uri, text, opts.language, 1, uri.scheme === 'untitled' && !!text);
            doc.encoding = encoding;
            doc._readOnly = readOnly;
            if (existing?._native)
                throw new Error('Reopening a live native buffer in a different encoding is unavailable');
            register(doc);
            return doc;
        })();
        openTasks.set(key, opening);
        try {
            const doc = await opening;
            openTasks.delete(key);
            await host.activateFor('onLanguage', 'onLanguage:' + doc.languageId);
            return docFor(uri) || doc;
        } finally {
            openTasks.delete(key);
        }
    }

    async function showTextDocument(input, opts = {}, preserveFocus = false) {
        if (typeof opts === 'number') opts = { viewColumn: opts, preserveFocus };
        const doc = input instanceof Document ? input : await openTextDocument(input);
        if (doc.isClosed) throw new Error('Cannot reveal a closed document');
        const uri = doc.uri,
            start = opts.selection?.start || new Position(0, 0);
        const select = next => {
            if (opts.selection) next.selection = new Selection(opts.selection.start, opts.selection.end);
            return next;
        };
        const column = supports('tabGroups') && Number.isInteger(opts.viewColumn) ? opts.viewColumn : -1;
        const before = activeGroup;
        const activeTarget = column === -1 || column === before.viewColumn;
        if (editor?.document === doc && activeTarget && (!supports('tabGroups') || opts.preview === undefined))
            return select(editor);
        if (uri.scheme === 'file') {
            const target = await fs.promises.realpath(uri.fsPath);
            if (
                !host.roots.some(root => within(fs.realpathSync(root), target)) ||
                !(await fs.promises.stat(target)).isFile()
            )
                throw FileSystemError.NoPermissions(uri);
        }
        if (supports('document')) {
            const virtual = uri.scheme !== 'file';
            const payload = {
                path: doc._path,
                uri: uri.toString(),
                line: start.line,
                column: start.character,
                action: virtual ? 'virtual' : 'open',
                language: doc.languageId,
                ...(supports('tabGroups')
                    ? { viewColumn: column, preserveFocus: !!opts.preserveFocus, preview: opts.preview }
                    : {}),
                readOnly: doc._readOnly
            };
            if (virtual) {
                payload.title = path.posix.basename(uri.path) || uri.authority || uri.scheme;
                payload.text = doc.getText();
            }
            if (!(await request('document', payload))) throw FileSystemError.Unavailable(uri);
            const candidates = [...views.values()].filter(view => uriKey(view.document.uri) === uriKey(uri));
            const shown = candidates.find(view =>
                column === -2
                    ? view._group !== before
                    : activeTarget
                      ? view._group === before
                      : view.viewColumn === column
            );
            if (!shown) throw FileSystemError.Unavailable(uri);
            return select(shown);
        }
        if (uri.scheme !== 'file' || !editor)
            throw new Error('This workbench cannot display the requested document');
        navigating++;
        return new Promise((resolve, reject) => {
            const timeout = setTimeout(() => {
                listener.dispose();
                reject(new Error('The editor could not open ' + uri.fsPath));
            }, 5000);
            const listener = events.ChangeActiveTextEditor.event(next => {
                if (!next || uriKey(next.document.uri) !== uriKey(uri)) return;
                clearTimeout(timeout);
                listener.dispose();
                resolve(select(next));
            });
            send('definition', {
                ...identity(editor.document),
                offset: editor.document.offsetAt(editor.selection.active),
                target: uri.fsPath,
                line: start.line,
                column: start.character
            });
        }).finally(() => {
            navigating--;
        });
    }

    async function exists(uri) {
        try {
            await workspaceFs.stat(uri);
            return true;
        } catch (e) {
            if (e.code === 'FileNotFound') return false;
            throw e;
        }
    }
    async function fileOperation(entry) {
        const { uri, newUri, options: opts = {}, kind } = entry;
        const destination = newUri || uri;
        const operation = { create: 'CreateFiles', rename: 'RenameFiles', delete: 'DeleteFiles' }[kind];
        const files = kind === 'rename' ? [{ oldUri: uri, newUri }] : [uri];
        if (kind === 'delete' && opts.ignoreIfNotExists && !(await exists(uri))) return true;
        if (kind !== 'delete' && !opts.overwrite && opts.ignoreIfExists && (await exists(destination)))
            return true;
        if (!(await fireWill(operation, { files }))) return false;
        if (kind === 'create') {
            const payload = opts.contents;
            const bytes = payload?.data instanceof Function ? await payload.data() : (payload ?? new Uint8Array());
            await fileSystem.call('writeFile', uri, bytes, { create: true, overwrite: !!opts.overwrite });
        } else if (kind === 'rename') await workspaceFs.rename(uri, newUri, opts);
        else if (kind === 'delete') await workspaceFs.delete(uri, opts);
        else throw new Error('Unsupported resource edit');
        const old = docFor(uri);
        if (old && !old._native) retire(old);
        events[operation].fire({ files });
        return true;
    }
    async function applyWorkspaceEdit(edit) {
        if (!(edit instanceof WorkspaceEdit)) throw new TypeError('Expected WorkspaceEdit');
        // One contiguous run of text edits is validated as a unit. File edits
        // run in insertion order, and stop on the first failure.
        let batch = new Map();
        async function flush() {
            if (!batch.size) return true;
            const plans = [];
            for (const { uri, edits } of batch.values()) {
                const doc = await openTextDocument(uri);
                const normalized = normalizeEdits(doc, edits);
                if (normalized.length) plans.push({ doc, edits: normalized, version: doc.version });
            }
            batch = new Map();
            if (plans.some(p => p.doc._readOnly || p.doc.isClosed || p.doc.version !== p.version)) return false;
            const virtual = plans.filter(p => !p.doc._native && p.doc.uri.scheme !== 'file');
            const local = plans.filter(p => !virtual.includes(p));
            if (!(await applyTextBatch(local))) return false;
            for (const { doc, edits } of virtual)
                updateText(doc, { text: replace(doc.getText(), edits), dirty: true });
            return true;
        }
        try {
            for (const entry of edit._entries) {
                if (entry.metadata?.needsConfirmation) {
                    const allow = await host.confirm(entry.metadata.label || 'Apply workspace edit?');
                    if (!allow) return false;
                }
                if (entry.kind === 'text') {
                    const key = uriKey(entry.uri);
                    if (!batch.has(key)) batch.set(key, { uri: entry.uri, edits: [] });
                    batch.get(key).edits.push(entry.edit);
                    continue;
                }
                if (!(await flush())) return false;
                if (entry.kind === 'snippet') {
                    if (
                        !editor ||
                        editor.document !== docFor(entry.uri) ||
                        !(await editor.insertSnippet(entry.edit.snippet, entry.edit.range))
                    )
                        return false;
                } else if (entry.kind === 'notebook') {
                    if (!applyNotebookEdit(entry.uri, entry.edit)) return false;
                } else if (!(await fileOperation(entry))) return false;
            }
            return await flush();
        } catch (e) {
            if (e instanceof FileSystemError || e instanceof RangeError || e.message === 'Overlapping edits')
                return false;
            throw e;
        }
    }

    let globalSettings,
        projectSettings,
        diskSettings = Object.create(null);
    let folderSettings = new Map();
    const parseSettings = source => {
        const noComments = source
            .replace(/^\uFEFF/, '')
            .replace(/"(?:\\.|[^"\\])*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g, item =>
                item.startsWith('"') ? item : ' '
            );
        return JSON.parse(
            noComments.replace(/"(?:\\.|[^"\\])*"|,(?=\s*[}\]])/g, item => (item === ',' ? '' : item))
        );
    };
    const object = v => !!v && typeof v === 'object' && !Array.isArray(v);
    function merge(left, right) {
        if (right === undefined) return left;
        if (!object(right)) return structuredClone(right);
        const result = Object.assign(Object.create(null), object(left) ? left : {});
        for (const [k, v] of Object.entries(right)) result[k] = merge(result[k], v);
        return result;
    }
    function assign(target, name, value) {
        const parts = name.split('.');
        const last = parts.pop();
        for (const p of parts) {
            if (!object(target[p])) target[p] = Object.create(null);
            target = target[p];
        }
        target[last] = merge(target[last], value);
    }
    function getValue(target, key, fallback) {
        if (key)
            for (const part of key.split('.')) {
                if (!object(target) || !Object.hasOwn(target, part)) return fallback;
                target = target[part];
            }
        return target === undefined ? fallback : target;
    }
    function scopeLanguage(scope) {
        if (scope?.languageId) return scope.languageId;
        const uri = scope instanceof Uri ? scope : scope?.uri;
        return uri ? (docFor(uri)?.languageId ?? preferredLanguage(uri)) : undefined;
    }
    function settingEvent(keys, language) {
        const affectsConfiguration = (section, scope) => {
            if (language && scope && scopeLanguage(scope) !== language) return false;
            return (
                !section ||
                keys.some(k => k === section || k.startsWith(section + '.') || section.startsWith(k + '.'))
            );
        };
        events.ChangeConfiguration.fire({ affectsConfiguration });
    }
    function reloadSettings() {
        function read(file, base, previous = {}) {
            try {
                file = fs.realpathSync(file);
                if (!within(fs.realpathSync(base), file) || fs.statSync(file).size > 1024 * 1024) return previous;
                const parsed = parseSettings(fs.readFileSync(file, 'utf8'));
                return object(parsed) ? parsed : {};
            } catch (e) {
                return e.code === 'ENOENT' ? {} : previous;
            }
        }
        const multi = host.workspaceFile || host.folders.length > 1;
        const next = host.workspaceFile
            ? read(host.workspaceFile.fsPath, path.dirname(host.workspaceFile.fsPath), { settings: diskSettings })
                  .settings || {}
            : multi
              ? {}
              : read(path.join(host.root, '.vscode', 'settings.json'), host.root, diskSettings);
        const scopes = new Map(),
            changedFolderKeys = new Set();
        if (multi)
            for (const folder of host.folders) {
                const dir = folder.uri.fsPath,
                    old = folderSettings.get(dir);
                const settings = read(path.join(dir, '.vscode', 'settings.json'), dir, old?.disk);
                const state = old?.state ?? host.state(path.join(host.folderStorage(folder), 'settings.json'));
                scopes.set(dir, { state, disk: settings });
                for (const key of new Set([...Object.keys(settings), ...Object.keys(old?.disk || {})]))
                    if (JSON.stringify(old?.disk[key]) !== JSON.stringify(settings[key]))
                        changedFolderKeys.add(key);
            }
        folderSettings = scopes;
        const keys = [...new Set([...Object.keys(next), ...Object.keys(diskSettings)])].filter(
            k => JSON.stringify(next[k]) !== JSON.stringify(diskSettings[k])
        );
        diskSettings = next;
        if (keys.length || changedFolderKeys.size) settingEvent([...keys, ...changedFolderKeys]);
    }
    function configuration(section = '', scope) {
        const language = scopeLanguage(scope);
        const global = Object.fromEntries(globalSettings.keys().map(k => [k, globalSettings.get(k)]));
        const project = Object.fromEntries(projectSettings.keys().map(k => [k, projectSettings.get(k)]));
        const resource = scope instanceof Uri ? scope : scope?.uri;
        const folder = resource?.scheme === 'file' ? host.folderFor(resource.fsPath) : undefined;
        const local = folder && folderSettings.get(folder.uri.fsPath);
        const levels = [Object.fromEntries(host.defaults), global, merge(diskSettings, project)];
        if (local)
            levels.push(
                merge(local.disk, Object.fromEntries(local.state.keys().map(k => [k, local.state.get(k)])))
            );
        const general = [],
            overrides = [],
            ids = new Set();
        for (const level of levels) {
            const standard = Object.create(null),
                layer = Object.create(null);
            for (const [key, value] of Object.entries(level)) {
                if (/^(\[[^\]]+\])+$/.test(key) && object(value)) {
                    const languages = [...key.matchAll(/\[([^\]]+)\]/g)].map(m => m[1]);
                    for (const id of languages) ids.add(id);
                    if (language && languages.includes(language)) {
                        for (const [name, val] of Object.entries(value)) assign(layer, name, val);
                    }
                } else assign(standard, key, value);
            }
            general.push(standard);
            overrides.push(layer);
        }
        const tree = [...general, ...overrides].reduce(merge, Object.create(null));
        // Extensions should never infer enabled telemetry from imported settings.
        assign(tree, 'telemetry.telemetryLevel', 'off');
        assign(tree, 'telemetry.enableTelemetry', false);
        assign(tree, 'telemetry.enableCrashReporter', false);
        const result = merge(undefined, getValue(tree, section, Object.create(null)));
        const get = (name, fallback) => getValue(result, name, fallback);
        const full = name => [section, name].filter(Boolean).join('.');
        const methods = {
            get,
            has: name => get(name) !== undefined,
            inspect(name) {
                const key = full(name);
                if (getValue(tree, key) === undefined) return;
                if (key === 'telemetry' || key.startsWith('telemetry.'))
                    return { key, defaultValue: getValue(tree, key), languageIds: [] };
                const [defaultValue, globalValue, workspaceValue, workspaceFolderValue] = general.map(obj =>
                    getValue(obj, key)
                );
                const [
                    defaultLanguageValue,
                    globalLanguageValue,
                    workspaceLanguageValue,
                    workspaceFolderLanguageValue
                ] = overrides.map(obj => getValue(obj, key));
                return {
                    key,
                    defaultValue,
                    globalValue,
                    workspaceValue,
                    workspaceFolderValue,
                    defaultLanguageValue,
                    globalLanguageValue,
                    workspaceLanguageValue,
                    workspaceFolderLanguageValue,
                    languageIds: [...ids]
                };
            },
            async update(name, value, target, overrideInLanguage = false) {
                const key = full(name);
                if (key === 'telemetry' || key.startsWith('telemetry.'))
                    throw new Error('Telemetry is disabled in this host.');
                if (target === 3 && folderSettings.size && !local)
                    throw new Error('Choose a workspace folder for this setting');
                const state =
                    target === true || target === 1
                        ? globalSettings
                        : local && (target === 3 || target == null)
                          ? local.state
                          : projectSettings;
                if (overrideInLanguage && language) {
                    const keyForLanguage = '[' + language + ']';
                    const patch = Object.assign(Object.create(null), state.get(keyForLanguage, {}));
                    if (value === undefined) delete patch[key];
                    else patch[key] = value;
                    await state.update(keyForLanguage, patch);
                } else await state.update(key, value);
                settingEvent([key], overrideInLanguage ? language : undefined);
            }
        };
        const target = object(result) ? result : Object.create(null);
        for (const [k, v] of Object.entries(methods))
            Object.defineProperty(target, k, { value: v, enumerable: false });
        return target;
    }

    function patternMatch(uri, pattern) {
        if (!pattern) return true;
        const value = typeof pattern === 'string' ? pattern : pattern.pattern;
        const base =
            pattern.baseUri ||
            (pattern.base
                ? Uri.file(pattern.base)
                : uri.scheme === 'file'
                  ? (host.folderFor(uri.fsPath)?.uri ?? host.folder.uri)
                  : host.folder.uri);
        if (
            pattern.baseUri &&
            (base.scheme !== uri.scheme ||
                base.authority !== uri.authority ||
                !(uri.scheme === 'file' ? within(base.fsPath, uri.fsPath) : within(base.path, uri.path)))
        )
            return false;
        const rel =
            uri.scheme === 'file'
                ? slash(path.relative(base.fsPath, uri.fsPath))
                : path.posix.relative(base.path, uri.path);
        if (path.matchesGlob) return path.matchesGlob(rel, value) || path.matchesGlob(uri.path, value);
        return value === rel || value === '**/*' || (value.startsWith('**/*.') && rel.endsWith(value.slice(4)));
    }
    async function findFiles(include, exclude, maxResults = 10000, token) {
        const pending = include.baseUri ? [include.baseUri] : host.folders.map(f => f.uri).reverse();
        const paths = [],
            visited = new Set();
        const roots = await Promise.all(host.roots.map(p => fs.promises.realpath(p)));
        for (const base of pending) {
            if (base.scheme !== 'file') continue;
            const canonical = await fs.promises.realpath(base.fsPath);
            if (!roots.some(root => within(root, canonical))) throw FileSystemError.NoPermissions(base);
        }
        while (pending.length && !token?.isCancellationRequested && paths.length < maxResults) {
            const dir = pending.pop();
            if (visited.has(uriKey(dir))) continue;
            visited.add(uriKey(dir));
            let entries;
            try {
                entries = await workspaceFs.readDirectory(dir);
            } catch {
                continue;
            }
            for (const [name, type] of entries) {
                if (token?.isCancellationRequested || paths.length >= maxResults) break;
                if (name === '.' || name === '..' || /[\\/]/.test(name)) continue;
                const uri = Uri.joinPath(dir, name);
                if (type & FileType.SymbolicLink || (exclude && patternMatch(uri, exclude))) continue;
                if (type & FileType.Directory) {
                    if (exclude !== null && ['.git', 'node_modules', 'target'].includes(name)) continue;
                    pending.push(uri);
                } else if (type & FileType.File && patternMatch(uri, include)) paths.push(uri);
            }
        }
        return paths;
    }
    // A language server may ask to watch hundreds of individual files, some
    // of which do not exist yet. Fan out one OS subscription per trusted root.
    // Observing a missing leaf does not require opening its parent outside the
    // workspace, and removing a root immediately invalidates all its listeners.
    const localWatchers = new Map();
    const watchKey = file => (process.platform === 'win32' ? file.toLowerCase() : file);
    function resolvesInside(root, realRoot, file) {
        while (within(root, file)) {
            try {
                const stat = fs.lstatSync(file);
                if (stat.isSymbolicLink()) return false;
                return within(realRoot, fs.realpathSync(file));
            } catch (error) {
                if (!['ENOENT', 'ENOTDIR'].includes(error?.code) || file === root) return false;
                const parent = path.dirname(file);
                if (parent === file) return false;
                file = parent;
            }
        }
        return false;
    }
    function watchLocal(base, notify) {
        const requested = path.resolve(base.fsPath);
        const folder = host.folderFor(requested);
        if (!folder) return new Disposable(() => {});
        const root = path.resolve(folder.uri.fsPath);
        const realRoot = fs.realpathSync(root);
        if (!resolvesInside(root, realRoot, requested)) return new Disposable(() => {});
        let entry = localWatchers.get(root);
        if (!entry) {
            const buckets = new Map();
            const watcher = fs.watch(root, { recursive: true, persistent: false }, (event, name) => {
                if (!name) return;
                const file = path.resolve(root, name);
                if (!within(root, file)) return;
                let update;
                for (let current = file; ; current = path.dirname(current)) {
                    const callbacks = buckets.get(watchKey(current));
                    if (callbacks) {
                        if (!update) {
                            if (!resolvesInside(root, realRoot, file)) return;
                            update = {
                                uri: Uri.file(file),
                                type: !fs.existsSync(file) ? 3 : event === 'change' ? 1 : 2
                            };
                        }
                        for (const listener of [...callbacks]) listener(update);
                    }
                    if (current === root || path.dirname(current) === current) break;
                }
            });
            watcher.on('error', e => {
                if (e.code !== 'ENOENT') failure(e, 'File watcher');
            });
            const changed = events.ChangeWorkspaceFolders.event(() => {
                if (!host.roots.some(dir => path.resolve(dir) === root)) entry.close();
            });
            entry = {
                buckets,
                close() {
                    if (localWatchers.get(root) !== entry) return;
                    localWatchers.delete(root);
                    changed.dispose();
                    buckets.clear();
                    watcher.close();
                }
            };
            localWatchers.set(root, entry);
        }
        const key = watchKey(requested);
        if (!entry.buckets.has(key)) entry.buckets.set(key, new Set());
        const listeners = entry.buckets.get(key);
        listeners.add(notify);
        return new Disposable(() => {
            listeners.delete(notify);
            if (!listeners.size) entry.buckets.delete(key);
            if (!entry.buckets.size) entry.close();
        });
    }

    function createFileSystemWatcher(
        pattern,
        ignoreCreateEvents = false,
        ignoreChangeEvents = false,
        ignoreDeleteEvents = false
    ) {
        if (!pattern.baseUri) {
            const create = new EventEmitter(),
                update = new EventEmitter(),
                remove = new EventEmitter();
            let current;
            function watch() {
                current?.dispose();
                const resources = [];
                for (const folder of host.folders) {
                    const watcher = createFileSystemWatcher(
                        new RelativePattern(folder, pattern),
                        ignoreCreateEvents,
                        ignoreChangeEvents,
                        ignoreDeleteEvents
                    );
                    resources.push(
                        watcher,
                        watcher.onDidCreate(uri => create.fire(uri)),
                        watcher.onDidChange(uri => update.fire(uri)),
                        watcher.onDidDelete(uri => remove.fire(uri))
                    );
                }
                current = Disposable.from(...resources);
            }
            watch();
            const listener = events.ChangeWorkspaceFolders.event(watch);
            return {
                ignoreCreateEvents,
                ignoreChangeEvents,
                ignoreDeleteEvents,
                onDidCreate: create.event,
                onDidChange: update.event,
                onDidDelete: remove.event,
                dispose() {
                    Disposable.from(current, listener, create, update, remove).dispose();
                }
            };
        }
        const base = pattern.baseUri || host.folder.uri;
        const create = new EventEmitter(),
            update = new EventEmitter(),
            remove = new EventEmitter();
        const forward = ({ uri, type }) => {
            const exactFile = pattern.pattern === '*' && base.scheme === 'file' && uriKey(uri) === uriKey(base);
            if (base.scheme !== uri.scheme || (!exactFile && !patternMatch(uri, pattern))) return;
            if (type === 1 && !ignoreChangeEvents) update.fire(uri);
            if (type === 2 && !ignoreCreateEvents) create.fire(uri);
            if (type === 3 && !ignoreDeleteEvents) remove.fire(uri);
        };
        let watches;
        if (base.scheme === 'file') {
            watches = watchLocal(base, forward);
        } else {
            const provider = fileSystem.providers.get(base.scheme)?.provider;
            if (!provider) throw FileSystemError.Unavailable(base);
            const watcher = provider.watch(base, { recursive: true, excludes: [] });
            const changes = fileSystem.changed.event(items => {
                for (const item of items) {
                    if (item.uri.authority === base.authority && within(base.path, item.uri.path)) forward(item);
                }
            });
            watches = Disposable.from(watcher, changes);
        }
        return {
            ignoreCreateEvents,
            ignoreChangeEvents,
            ignoreDeleteEvents,
            onDidCreate: create.event,
            onDidChange: update.event,
            onDidDelete: remove.event,
            dispose() {
                Disposable.from(watches, create, update, remove).dispose();
            }
        };
    }

    function registerNotebookSerializer(type, serializer, options = {}) {
        if (notebookTypes.has(type)) throw new Error('Duplicate notebook serializer: ' + type);
        notebookTypes.set(type, { serializer, options });
        return new Disposable(() => {
            notebookTypes.delete(type);
            for (const notebook of notebooks.values())
                if (notebook.notebookType === type && !nativeNotebooks.managed(notebook)) closeNotebook(notebook);
        });
    }
    function closeNotebook(notebook) {
        if (notebook.isClosed) return;
        nativeNotebooks.removed(notebook);
        if (notebookEditor?.notebook === notebook) focusNotebook(undefined);
        for (const [cell, job] of running) if (cell.notebook === notebook) job.cancel();
        selectController(notebook);
        notebooks.delete(uriKey(notebook.uri));
        notebook.isClosed = true;
        for (const cell of notebook.getCells()) retire(cell.document);
        events.CloseNotebookDocument.fire(notebook);
    }
    function notebookData(notebook) {
        const cells = notebook.getCells().map(cell => {
            const data = new NotebookCellData(cell.kind, cell.document.getText(), cell.document.languageId);
            data.outputs = cell.outputs;
            data.metadata = cell.metadata;
            data.executionSummary = cell.executionSummary;
            return data;
        });
        return Object.assign(new NotebookData(cells), { metadata: notebook.metadata });
    }
    async function serializerCall(type, method, argument) {
        if (!notebookTypes.has(type)) await host.activateFor('onNotebook:' + type, 'onNotebookSerializer:' + type);
        const entry = notebookTypes.get(type);
        if (!entry) throw new Error('No enabled serializer for ' + type);
        const source = new CancellationTokenSource();
        try {
            return await entry.serializer[method](argument, source.token);
        } finally {
            source.dispose();
        }
    }
    function notebookType(uri) {
        for (const e of host.registry.values())
            for (const spec of e.packageJSON.contributes?.notebooks || []) {
                for (const selector of spec.selector || []) {
                    if (
                        selector.filenamePattern &&
                        patternMatch(uri, selector.filenamePattern) &&
                        (!selector.excludeFileNamePattern || !patternMatch(uri, selector.excludeFileNamePattern))
                    )
                        return spec.type;
                }
            }
        throw new Error('No notebook type for ' + uri);
    }
    let nextCell = 0;
    function createCell(notebook, value) {
        const uri = notebook.uri.with({ scheme: 'vscode-notebook-cell', fragment: 'cell-' + ++nextCell });
        const doc = new Document(uri, value.value, value.languageId);
        doc._notebook = notebook;
        const cell = {
            document: doc,
            notebook,
            kind: value.kind,
            metadata: value.metadata ?? {},
            outputs: value.outputs ?? [],
            executionSummary: value.executionSummary,
            get index() {
                return notebook._cells.indexOf(this);
            }
        };
        register(doc);
        return cell;
    }
    async function openNotebookDocument(input, data, nativeType) {
        const isUntitled = typeof input === 'string';
        const uri = isUntitled ? Uri.from({ scheme: 'untitled', path: 'Notebook-' + nextUntitled++ }) : input;
        if (notebooks.has(uriKey(uri))) return notebooks.get(uriKey(uri));
        const type = nativeType || (isUntitled ? input : notebookType(uri));
        if (!isUntitled && !nativeType)
            data = await serializerCall(type, 'deserializeNotebook', await workspaceFs.readFile(uri));
        const notebook = {
            uri,
            isUntitled,
            notebookType: type,
            version: 1,
            isDirty: nativeType ? !!data.dirty : isUntitled,
            isClosed: false,
            metadata: data?.metadata ?? {},
            _cells: [],
            get cellCount() {
                return this._cells.length;
            },
            cellAt(i) {
                if (i < 0 || i >= this._cells.length) throw new RangeError('Cell out of range');
                return this._cells[i];
            },
            getCells(range) {
                return this._cells.slice(range?.start, range?.end);
            },
            async save() {
                if (this.isClosed || this.isUntitled) return false;
                if (nativeType || nativeNotebooks.managed(this)) return nativeNotebooks.save(this);
                if (!(await fireWill('SaveNotebookDocument', { notebook: this, reason: 1 }))) return false;
                const bytes = await serializerCall(type, 'serializeNotebook', notebookData(this));
                await workspaceFs.writeFile(uri, bytes);
                this.isDirty = false;
                for (const cell of this._cells) cell.document.isDirty = false;
                events.SaveNotebookDocument.fire(this);
                return true;
            }
        };
        notebooks.set(uriKey(uri), notebook);
        for (const cell of data?.cells || []) notebook._cells.push(createCell(notebook, cell));
        events.OpenNotebookDocument.fire(notebook);
        return notebook;
    }
    function notebookChange(notebook, change, markDirty = true) {
        if (markDirty) notebook.isDirty = true;
        notebook.version++;
        events.ChangeNotebookDocument.fire({ notebook, cellChanges: [], contentChanges: [], ...change });
    }
    events.ChangeTextDocument.event(({ document }) => {
        if (!document._notebook || nativeNotebooks.managed(document._notebook)) return;
        const notebook = document._notebook,
            cell = notebook._cells.find(c => c.document === document);
        if (cell) notebookChange(notebook, { cellChanges: [{ cell, document }] });
    });
    function applyNotebookEdit(uri, edit) {
        const notebook = notebooks.get(uriKey(uri));
        if (
            !notebook ||
            notebook.isClosed ||
            nativeNotebooks.managed(notebook) ||
            edit.range.end > notebook.cellCount
        )
            return false;
        if (edit.newNotebookMetadata) {
            notebook.metadata = edit.newNotebookMetadata;
            notebookChange(notebook, { metadata: notebook.metadata });
        } else if (edit.newCellMetadata) {
            const cell = notebook.cellAt(edit.range.start);
            cell.metadata = edit.newCellMetadata;
            notebookChange(notebook, { cellChanges: [{ cell, metadata: cell.metadata }] });
        } else {
            const { start, end } = edit.range;
            const addedCells = edit.newCells.map(value => createCell(notebook, value));
            const removedCells = notebook._cells.splice(start, end - start, ...addedCells);
            for (const cell of removedCells) {
                running.get(cell)?.cancel();
                retire(cell.document);
            }
            notebookChange(notebook, { contentChanges: [{ range: edit.range, addedCells, removedCells }] });
        }
        return true;
    }

    // Controllers are shared by native notebooks and the fallback cell picker.
    const controllers = new Map(),
        selected = new Map(),
        running = new Map(),
        statusProviders = new Set();
    let notebookEditor;
    function matchingControllers(notebook) {
        return [...controllers.values()]
            .filter(c => c.value.notebookType === notebook.notebookType)
            .sort((a, b) => (b.affinity.get(notebook) || 1) - (a.affinity.get(notebook) || 1));
    }
    function selectController(notebook, record) {
        const old = selected.get(notebook);
        if (old === record) return;
        old?.changed.fire({ notebook, selected: false });
        if (record) {
            selected.set(notebook, record);
            record.changed.fire({ notebook, selected: true });
        } else selected.delete(notebook);
        nativeNotebooks.changed();
    }
    function updateOutput(cell, outputs) {
        cell.outputs = outputs;
        nativeNotebooks.cellEvent(cell, 'update');
        notebookChange(
            cell.notebook,
            { cellChanges: [{ cell, outputs }] },
            !notebookTypes.get(cell.notebook.notebookType)?.options.transientOutputs
        );
    }
    function createExecution(record, cell) {
        const notebook = cell.notebook;
        if (
            !notebook ||
            notebook.isClosed ||
            cell.index < 0 ||
            notebook.notebookType !== record.value.notebookType
        )
            throw new Error('Invalid notebook cell');
        nativeNotebooks.admit(record, cell);
        if (running.has(cell)) throw new Error('The cell already has a running execution');
        if (selected.get(notebook) !== record) throw new Error('Select this notebook controller first');
        const source = new CancellationTokenSource();
        let started = false,
            ended = false,
            startTime;
        function check(target) {
            if (ended || cell.index < 0 || notebook.isClosed) throw new Error('The cell execution has ended');
            if (target && (target.notebook !== notebook || target.index < 0))
                throw new Error('Invalid output cell');
            if (target) nativeNotebooks.admit(record, target);
        }
        function changeItems(items, output, replace) {
            check();
            const target = notebook.getCells().find(c => c.outputs.includes(output));
            if (!target) throw new Error('Unknown cell output');
            nativeNotebooks.admit(record, target);
            output.items = (replace ? [] : output.items).concat(items);
            updateOutput(target, target.outputs.slice());
        }
        const execution = {
            cell,
            token: source.token,
            executionOrder: undefined,
            start(time) {
                check();
                if (started) throw new Error('The cell execution already started');
                started = true;
                startTime = time;
                nativeNotebooks.cellEvent(cell, 'running');
            },
            end(success, endTime) {
                check();
                if (!started) throw new Error('The cell execution has not started');
                ended = true;
                running.delete(cell);
                source.dispose();
                const executionSummary = { success, executionOrder: this.executionOrder };
                if (startTime !== undefined && endTime !== undefined)
                    executionSummary.timing = { startTime, endTime };
                cell.executionSummary = executionSummary;
                nativeNotebooks.cellEvent(cell, 'complete');
                notebookChange(
                    notebook,
                    { cellChanges: [{ cell, executionSummary }] },
                    !notebookTypes.get(notebook.notebookType)?.options.transientOutputs
                );
            },
            async clearOutput(target = cell) {
                check(target);
                updateOutput(target, []);
            },
            async replaceOutput(value, target = cell) {
                check(target);
                updateOutput(target, [].concat(value));
            },
            async appendOutput(value, target = cell) {
                check(target);
                updateOutput(target, target.outputs.concat(value));
            },
            async replaceOutputItems(items, output) {
                changeItems(items, output, true);
            },
            async appendOutputItems(items, output) {
                changeItems(items, output, false);
            }
        };
        running.set(cell, {
            execution,
            record,
            source,
            cancel() {
                source.cancel();
                if (!ended) {
                    if (!started) execution.start();
                    if (cell.index >= 0 && !notebook.isClosed) execution.end(undefined);
                    else {
                        ended = true;
                        source.dispose();
                        running.delete(cell);
                    }
                }
            }
        });
        return execution;
    }
    function createNotebookController(id, notebookType, label, executeHandler) {
        const key = host.owner() + ':' + id;
        if (controllers.has(key)) throw new Error('Notebook controller already registered');
        const record = { changed: new EventEmitter(), affinity: new WeakMap(), owner: host.owner() };
        const value = (record.value = {
            id,
            notebookType,
            label,
            executeHandler,
            onDidChangeSelectedNotebooks: record.changed.event,
            updateNotebookAffinity(notebook, affinity) {
                record.affinity.set(notebook, affinity);
                nativeNotebooks.changed();
            },
            createNotebookCellExecution(cell) {
                return createExecution(record, cell);
            },
            dispose() {
                if (controllers.get(key) !== record) return;
                controllers.delete(key);
                nativeNotebooks.changed();
                for (const job of running.values()) if (job.record === record) job.cancel();
                for (const [notebook, entry] of selected) if (entry === record) selectController(notebook);
                record.changed.dispose();
            }
        });
        controllers.set(key, record);
        if (supports('notebooks'))
            for (const prop of ['label', 'description', 'supportedLanguages', 'executeHandler']) {
                let current = value[prop];
                Object.defineProperty(value, prop, {
                    enumerable: true,
                    get: () => current,
                    set(next) {
                        current = next;
                        nativeNotebooks.changed();
                    }
                });
            }
        nativeNotebooks.changed();
        return value;
    }
    async function chooseController(notebook) {
        const choices = matchingControllers(notebook).map(record => ({
            label: record.value.label,
            description: record.value.description || record.owner,
            detail: record.value.detail || '',
            record
        }));
        if (!choices.length) throw new Error('No matching notebook controller is enabled');
        const row = await host.pick(choices, { title: 'Select Notebook Kernel' });
        if (row) selectController(notebook, row.record);
        return row?.record;
    }
    async function runCells(notebook, cells) {
        const record = selected.get(notebook) ?? (await chooseController(notebook));
        if (!record) return;
        const controller = record.value;
        if (!controller.executeHandler)
            throw new Error('The selected notebook controller has no execution handler');
        const code = cells.filter(cell => cell.kind === 2);
        if (!code.length) return;
        if (
            controller.supportedLanguages &&
            code.some(c => !controller.supportedLanguages.includes(c.document.languageId))
        )
            throw new Error('The selected notebook controller does not support this cell language');
        await host.runAs(record.owner, () => controller.executeHandler(code, notebook, controller));
    }
    async function interruptNotebook(notebook) {
        const record = selected.get(notebook);
        if (record?.value.interruptHandler)
            await host.runAs(record.owner, () => record.value.interruptHandler(notebook));
        else for (const [cell, job] of running) if (cell.notebook === notebook) job.source.cancel();
    }
    function registerNotebookCellStatusBarItemProvider(type, value) {
        const entry = { type, provider: host.ownedProvider(value) };
        statusProviders.add(entry);
        return new Disposable(() => statusProviders.delete(entry));
    }
    async function cellStatus(cell) {
        const source = new CancellationTokenSource(),
            result = [];
        try {
            for (const { type, provider } of statusProviders) {
                if (type !== cell.notebook.notebookType && type !== '*') continue;
                const provided = await provider.provideCellStatusBarItems(cell, source.token);
                if (provided) result.push(...[].concat(provided));
            }
            return result.sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0));
        } finally {
            source.dispose();
        }
    }
    function focusNotebook(view) {
        if (view === notebookEditor) return;
        notebookEditor = view;
        events.ChangeActiveNotebookEditor.fire(view);
        events.ChangeVisibleNotebookEditors.fire(view ? [view] : []);
    }
    function notebookPreview(cell) {
        const output = cell.outputs
            .flatMap(o => o.items)
            .map(i =>
                /(^text\/|stdout|stderr|json|error)/.test(i.mime)
                    ? new TextDecoder().decode(i.data.slice(0, 2000))
                    : '[' + i.mime + ']'
            );
        return output.join('').slice(0, 2000);
    }
    async function notebookPicker(view) {
        const { notebook } = view;
        while (view === notebookEditor && !notebook.isClosed) {
            const range = view.visibleRanges[0];
            const rows = notebook.getCells(range).map(cell => ({
                label: cell.index + 1 + '. ' + (cell.document.lineAt(0).text.slice(0, 160) || 'Empty cell'),
                description: cell.document.languageId,
                detail: notebookPreview(cell),
                cell
            }));
            if (range.start > 0) rows.push({ label: 'Previous Cells', offset: Math.max(range.start - 100, 0) });
            if (range.end < notebook.cellCount) rows.push({ label: 'Next Cells', offset: range.end });
            if (matchingControllers(notebook).length) rows.push({ label: 'Select Notebook Kernel', kernel: true });
            if (!notebook.isUntitled && notebook.isDirty) rows.push({ label: 'Save Notebook', save: true });
            if (!rows.length) return host.message('info', 'This notebook is empty.');
            const picked = await host.pick(rows, { title: path.basename(notebook.uri.path) });
            if (!picked || view !== notebookEditor) return;
            if (picked.offset !== undefined) {
                view.revealRange(new NotebookRange(picked.offset, picked.offset + 1));
                continue;
            }
            if (picked.kernel) {
                await chooseController(notebook);
                continue;
            }
            if (picked.save) {
                await notebook.save();
                continue;
            }
            const cell = picked.cell;
            if (cell.index < 0) continue;
            view.selection = new NotebookRange(cell.index, cell.index + 1);
            const actions = [
                { label: 'Show Cell Contents', action: () => host.message('info', cell.document.getText()) }
            ];
            if (cell.outputs.length)
                actions.push({
                    label: 'Show Cell Output',
                    action: () => host.message('info', notebookPreview(cell))
                });
            actions.push(...host.renderActions(view, cell));
            if (running.has(cell))
                actions.push({ label: 'Interrupt Execution', action: () => interruptNotebook(notebook) });
            else if (cell.kind === 2 && matchingControllers(notebook).length)
                actions.push({ label: 'Run Cell', action: () => runCells(notebook, [cell]) });
            for (const status of await cellStatus(cell)) {
                if (!status.command) continue;
                const command = typeof status.command === 'string' ? { command: status.command } : status.command;
                actions.push({
                    label: status.text,
                    action: () => host.invoke(command.command, ...(command.arguments || []))
                });
            }
            const action = await host.pick(actions, { title: 'Cell ' + (cell.index + 1) });
            if (action && view === notebookEditor) await action.action();
        }
    }
    async function showNotebookDocument(input, opts = {}) {
        const notebook = input instanceof Uri ? await openNotebookDocument(input) : input;
        if (notebook.isClosed || !notebooks.has(uriKey(notebook.uri))) throw new Error('Unknown notebook');
        if (nativeNotebooks.managed(notebook)) return nativeNotebooks.show(notebook, opts);
        const valid = r => new NotebookRange(clamp(r.start, notebook.cellCount), clamp(r.end, notebook.cellCount));
        let selections = (opts.selections || [new NotebookRange(0, 1)]).map(valid);
        let start = selections[0]?.start || 0;
        const view = {
            notebook,
            viewColumn: 1,
            get selection() {
                return selections[0] ?? new NotebookRange(0, 0);
            },
            set selection(value) {
                this.selections = [value];
            },
            get selections() {
                return selections.slice();
            },
            set selections(value) {
                selections = value.map(valid);
                events.ChangeNotebookEditorSelection.fire({ notebookEditor: this, selections: this.selections });
            },
            get visibleRanges() {
                return [valid(new NotebookRange(start, start + 100))];
            },
            revealRange(range) {
                start = valid(range).start;
                events.ChangeNotebookEditorVisibleRanges.fire({
                    notebookEditor: this,
                    visibleRanges: this.visibleRanges
                });
            }
        };
        focusNotebook(view);
        setImmediate(() =>
            notebookPicker(view)
                .catch(error => failure(error, 'Notebook'))
                .finally(() => {
                    if (view === notebookEditor) focusNotebook(undefined);
                })
        );
        return view;
    }
    function notebookProviders() {
        const result = [];
        for (const extension of host.registry.values())
            for (const spec of extension.packageJSON.contributes?.notebooks || []) {
                const options = notebookTypes.get(spec.type)?.options;
                result.push({
                    viewType: spec.type,
                    displayName: spec.displayName,
                    filenamePattern: (spec.selector || []).map(s =>
                        s.excludeFileNamePattern
                            ? { include: s.filenamePattern, exclude: s.excludeFileNamePattern }
                            : s.filenamePattern
                    ),
                    options: {
                        transientOutputs: false,
                        transientCellMetadata: {},
                        transientDocumentMetadata: {},
                        ...options
                    }
                });
            }
        return result;
    }
    const notebookApi = { createNotebookController, registerNotebookCellStatusBarItemProvider };
    const nativeNotebooks = require('./extension-notebooks.cjs')(host, {
        within,
        uriKey,
        openNotebookDocument,
        closeNotebook,
        notebooks,
        events,
        fireWill,
        focusNotebook,
        active: () => notebookEditor,
        createCell,
        updateText,
        retire,
        notebookChange,
        matchingControllers,
        selected,
        selectController,
        running,
        runCells,
        interruptNotebook
    });

    async function save(uri, saveAs) {
        const notebook = notebooks.get(uriKey(uri));
        if (notebook && !saveAs) return (await notebook.save()) ? notebook.uri : undefined;
        const doc = docFor(uri);
        if (!doc || !(await saveDocument(doc, saveAs))) return;
        return doc.isClosed ? editor?.document.uri : doc.uri;
    }
    async function saveAll(includeUntitled = false) {
        const pending = [...docs.values(), ...notebooks.values()].filter(
            doc => doc.isDirty && !doc._notebook && (!doc.isUntitled || includeUntitled)
        );
        for (const doc of pending) if (!(await doc.save())) return false;
        return true;
    }
    // This host exists only while the native workspace is trusted. A resource
    // request cannot expand that trust to a repository outside those roots.
    async function isResourceTrusted(resource) {
        if (resource?.scheme !== 'file' || !path.isAbsolute(resource.fsPath)) return false;
        const file = path.resolve(resource.fsPath);
        const folder = host.folderFor(file);
        if (!folder) return false;
        try {
            const canonical = await fs.promises.realpath(folder.uri.fsPath);
            let ancestor = file;
            for (;;) {
                try {
                    await fs.promises.lstat(ancestor);
                    break;
                } catch (error) {
                    if (error.code !== 'ENOENT' || path.dirname(ancestor) === ancestor) return false;
                    ancestor = path.dirname(ancestor);
                }
            }
            const resolved = path.resolve(await fs.promises.realpath(ancestor), path.relative(ancestor, file));
            return host.folders.includes(folder) && within(canonical, resolved);
        } catch {
            return false;
        }
    }
    let resolvingLocations = false;
    function resolveLocations() {
        const event = events.ChangeWorkspaceFolderLocations;
        if (resolvingLocations || !event.listeners.size) return;
        resolvingLocations = true;
        queueMicrotask(() => {
            resolvingLocations = false;
            const changed = host.folders.filter(folder => !folder.locations);
            for (const folder of changed) {
                Object.defineProperty(folder, 'locations', {
                    value: Object.freeze([Object.freeze({ uri: folder.uri, name: folder.name })]),
                    enumerable: true
                });
            }
            if (changed.length) event.fire({ workspaceFolders: changed });
        });
    }
    events.ChangeWorkspaceFolders.event(resolveLocations);
    const workspace = {
        isTrusted: true,
        isAgentManaged: false,
        get rootPath() {
            return host.root;
        },
        get workspaceFolders() {
            return host.folders;
        },
        get name() {
            return host.workspaceFile
                ? path.basename(host.workspaceFile.fsPath, '.code-workspace')
                : host.folders.length > 1
                  ? host.folders.map(f => f.name).join(', ')
                  : host.folder.name;
        },
        get workspaceFile() {
            return host.workspaceFile;
        },
        get textDocuments() {
            return [...docs.values()];
        },
        get notebookDocuments() {
            return [...notebooks.values()];
        },
        getWorkspaceFolder: uri => (uri.scheme === 'file' ? host.folderFor(uri.fsPath) : undefined),
        asRelativePath(uri, includeWorkspaceFolder = host.folders.length > 1) {
            const file = typeof uri === 'string' ? uri : uri.fsPath;
            const folder = host.folderFor(file);
            if (!folder) return file;
            const result = slash(path.relative(folder.uri.fsPath, file));
            return includeWorkspaceFolder ? folder.name + '/' + result : result;
        },
        onDidGrantWorkspaceTrust: host.never,
        isResourceTrusted,
        requestResourceTrust: ({ uri }) => isResourceTrusted(uri),
        requestWorkspaceTrust: async () => true,
        onDidChangeWorkspaceTrustedFolders: events.ChangeWorkspaceTrustedFolders.event,
        onDidChangeWorkspaceFolderLocations(...args) {
            const listener = events.ChangeWorkspaceFolderLocations.event(...args);
            resolveLocations();
            return listener;
        },
        onDidChangeWorkspaceFolders: events.ChangeWorkspaceFolders.event,
        ...expose(
            'OpenTextDocument',
            'CloseTextDocument',
            'ChangeTextDocument',
            'SaveTextDocument',
            'ChangeConfiguration',
            'CreateFiles',
            'RenameFiles',
            'DeleteFiles',
            'OpenNotebookDocument',
            'CloseNotebookDocument',
            'ChangeNotebookDocument',
            'SaveNotebookDocument'
        ),
        ...Object.fromEntries(Object.entries(lifecycle).map(([name, value]) => ['onWill' + name, value.event])),
        fs: workspaceFs,
        registerFileSystemProvider: fileSystem.registerFileSystemProvider,
        createFileSystemWatcher,
        findFiles,
        openTextDocument,
        registerTextDocumentContentProvider,
        openNotebookDocument,
        registerNotebookSerializer,
        getConfiguration: configuration,
        applyEdit: applyWorkspaceEdit,
        save: uri => save(uri, false),
        saveAll,
        async decode(bytes, opts) {
            return decode(bytes, opts);
        },
        async encode(text, opts) {
            return encode(text, opts);
        }
    };
    const window = {
        get activeTextEditor() {
            return editor;
        },
        get visibleTextEditors() {
            return [...views.values()];
        },
        ...expose(
            'ChangeActiveTextEditor',
            'ChangeVisibleTextEditors',
            'ChangeTextEditorSelection',
            'ChangeTextEditorOptions',
            'ChangeTextEditorVisibleRanges',
            'ChangeTextEditorViewColumn'
        ),
        get activeNotebookEditor() {
            return notebookEditor;
        },
        get visibleNotebookEditors() {
            return notebookEditor ? [notebookEditor] : [];
        },
        ...expose(
            'ChangeActiveNotebookEditor',
            'ChangeVisibleNotebookEditors',
            'ChangeNotebookEditorSelection',
            'ChangeNotebookEditorVisibleRanges'
        ),
        tabGroups,
        showTextDocument,
        showNotebookDocument,
        async showWorkspaceFolderPick(opts = {}) {
            const entries = host.folders.map(folder => ({
                label: folder.name,
                description: folder.uri.fsPath,
                folder
            }));
            return (await host.pick(entries, opts))?.folder;
        }
    };
    function init() {
        globalSettings = host.state(path.join(host.storage, 'settings.json'));
        projectSettings = host.state(path.join(host.workspaceStorage, 'settings.json'));
        if (supports('saveAs')) workspace.saveAs = uri => save(uri, true);
        if (supports('workspaceFolders')) workspace.updateWorkspaceFolders = host.updateWorkspaceFolders;
        if (supports('decorations')) Editor.prototype.setDecorations = setDecorations;
        if (supports('reveal')) Editor.prototype.revealRange = revealRange;
        reloadSettings();
    }
    function dispose() {
        nativeNotebooks.dispose();
        for (const entry of localWatchers.values()) entry.close();
        for (const notebook of [...notebooks.values()]) closeNotebook(notebook);
        for (const doc of [...docs.values()]) retire(doc);
    }
    return {
        init,
        dispose,
        workspace,
        window,
        events,
        markSaved,
        sync,
        syncTabs,
        patternMatch,
        scmInput(uri) {
            const doc = new Document(uri, '', 'scminput');
            doc._readOnly = true;
            register(doc);
            return {
                doc,
                update(text) {
                    if (!doc.isClosed) updateText(doc, { text, dirty: false });
                },
                dispose() {
                    retire(doc);
                }
            };
        },
        notebookApi,
        notebookControl: nativeNotebooks.receive,
        notebookProviders,
        interruptNotebook,
        cellStatus,
        chooseController,
        parseSettings,
        setTextDocumentLanguage,
        identity,
        applyEdits,
        applyTextBatch,
        docFor,
        serializerCall,
        reloadSettings,
        normalizeEdits,
        get editor() {
            return editor;
        },
        createTextEditorDecorationType,
        get navigating() {
            return navigating;
        },
        get notebookTypes() {
            return [...notebookTypes.keys()];
        }
    };
}
module.exports = createWorkspace;
