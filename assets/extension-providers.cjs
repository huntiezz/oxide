// Language registrations are shared by native editor requests and the
// vscode.execute* commands available to other extensions. Values remain
// JavaScript objects until the last step of a native request.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { randomInt, randomUUID } = require('node:crypto');
const {
    Uri,
    Range,
    Selection,
    Location,
    CompletionList,
    SnippetString,
    SymbolInformation,
    CodeActionKind,
    CodeActionTriggerKind,
    SignatureHelpTriggerKind,
    CompletionTriggerKind,
    InlineCompletionTriggerKind
} = require('./extension-types.cjs');

// The native hover renders text directly. Language clients escape whitespace
// and Markdown punctuation for HTML-based editors.
const textOf = value =>
    Array.isArray(value)
        ? value.map(textOf).join('\n\n')
        : typeof value === 'string'
          ? value
          : String(value?.value ?? '')
                .replace(/&nbsp;|&#160;/g, ' ')
                .replace(/&lt;/g, '<')
                .replace(/&gt;/g, '>')
                .replace(/&amp;/g, '&')
                .replace(/\\([*_{}[\]()#+.!-])/g, '$1');
const asList = result => (result == null ? [] : Array.isArray(result) ? result : [result]);
const idOf = uri => uri.toString();

// Preserve LSP's UTF-16 label offsets instead of guessing which occurrence
// of an argument name the provider meant. Cap the entire response as well as
// individual fields so a large overload list cannot stall the workbench.
function signatureReply(result) {
    const small = (value, limit) => {
        const s = textOf(value).slice(0, limit);
        return s.toWellFormed ? s.toWellFormed() : s.replace(/[\ud800-\udfff]/gu, '\ufffd');
    };
    const index = n => (Number.isSafeInteger(n) && n >= 0 ? n : undefined);
    const signatures = [];
    let remaining = 2 * 1024 * 1024;
    for (const sig of asList(result?.signatures).slice(0, 64)) {
        if (typeof sig?.label !== 'string') continue;
        const label = small(sig.label, 8192);
        const parameters = asList(sig.parameters)
            .slice(0, 128)
            .map(p => {
                const pair = p?.label;
                const offsets =
                    Array.isArray(pair) &&
                    pair.length === 2 &&
                    pair.every(n => index(n) !== undefined) &&
                    pair[0] <= pair[1] &&
                    pair[1] <= label.length;
                return {
                    label: offsets ? pair : typeof pair === 'string' ? small(pair, 1024) : '',
                    documentation: small(p?.documentation, 2048)
                };
            });
        const entry = {
            label,
            documentation: small(sig.documentation, 8192),
            parameters,
            activeParameter: index(sig.activeParameter)
        };
        remaining -= Buffer.byteLength(JSON.stringify(entry));
        if (remaining < 0) break;
        signatures.push(entry);
    }
    const selected = index(result?.activeSignature) ?? 0;
    return {
        signatures,
        activeSignature: selected < signatures.length ? selected : 0,
        activeParameter: index(result?.activeParameter) ?? 0
    };
}

// A legend belongs to one provider. Mixing a fallback provider's data with
// the first registration's legend silently assigns the wrong styles.
function tokenReply(legend, value) {
    const names = (items, max) =>
        Array.isArray(items) &&
        items.length <= max &&
        items.every(item => typeof item === 'string' && item.length > 0 && item.length <= 256);
    if (!names(legend?.tokenTypes, 256) || !names(legend?.tokenModifiers, 32)) return;
    const data = value?.data;
    if (!(data instanceof Uint32Array || Array.isArray(data)) || data.length > 250000 || data.length % 5) return;
    for (let i = 0; i < data.length; i++) {
        if (!Number.isInteger(data[i]) || data[i] < 0 || data[i] > 0xffffffff) return;
        if (i % 5 === 2 && !data[i]) return;
        if (i % 5 === 3 && data[i] >= legend.tokenTypes.length) return;
    }
    return {
        legend: { tokenTypes: legend.tokenTypes, tokenModifiers: legend.tokenModifiers },
        data: Array.from(data)
    };
}

function createProviders(host, documents) {
    const { Disposable, EventEmitter, CancellationTokenSource, failure, send, message } = host;
    const { workspace, events, identity } = documents;
    const registered = new Map(),
        pending = new Map(),
        collections = new Set(),
        configurations = new Map();
    const diagnosticChanges = new EventEmitter(),
        owners = new WeakMap();
    const providerIds = new WeakMap(),
        acceptances = new Map();
    const builtins = new Map();

    function match(selector, doc) {
        if (Array.isArray(selector)) return Math.max(0, ...selector.map(s => match(s, doc)));
        if (!selector || !doc) return 0;
        if (typeof selector === 'string') return selector === '*' ? 5 : Number(selector === doc.languageId) * 10;
        let score = 0;
        for (const [needle, actual] of [
            [selector.scheme, doc.uri.scheme],
            [selector.language, doc.languageId],
            [selector.notebookType, doc._notebook?.notebookType]
        ]) {
            if (needle === undefined) continue;
            if (actual === undefined) return 0;
            if (needle === '*') score = Math.max(score, 5);
            else if (needle === actual) score = 10;
            else return 0;
        }
        if (selector.pattern) {
            if (!documents.patternMatch(doc.uri, selector.pattern)) return 0;
            score = 10;
        }
        return score;
    }
    function getDiagnostics(uri) {
        if (uri) return [...collections].flatMap(c => c.get(uri) || []);
        const uris = new Map();
        for (const collection of collections) for (const [file] of collection) uris.set(idOf(file), file);
        return [...uris.values()].map(file => [file, getDiagnostics(file)]);
    }
    function publish(doc) {
        const items = getDiagnostics(doc.uri)
            .slice(0, 1000)
            .map(d => ({
                start: doc.offsetAt(d.range.start),
                end: doc.offsetAt(d.range.end),
                message: String(d.message).slice(0, 4096),
                severity: Math.max(1, Math.min(4, (d.severity ?? 0) + 1)),
                ...(d.source ? { source: d.source } : {})
            }));
        send('diagnostics', { ...identity(doc), items });
    }
    function changed(uris) {
        if (!uris.length) return;
        diagnosticChanges.fire({ uris });
        const doc = documents.editor?.document;
        if (doc && uris.some(u => idOf(u) === idOf(doc.uri))) publish(doc);
    }
    events.ChangeActiveTextEditor.event(editor => {
        if (editor && collections.size) publish(editor.document);
    });
    class Diagnostics {
        constructor(name) {
            this.name = name;
            this._items = new Map();
            collections.add(this);
        }
        set(uri, items) {
            const entries = Array.isArray(uri) ? uri : [[uri, items]];
            const batch = new Map();
            for (const [file, values] of entries) {
                const key = idOf(file);
                if (!batch.has(key) || !values) batch.set(key, [file, []]);
                if (values) batch.get(key)[1].push(...values);
            }
            for (const [key, pair] of batch) {
                if (pair[1].length) this._items.set(key, pair);
                else this._items.delete(key);
            }
            changed([...batch.values()].map(([file]) => file));
        }
        get(uri) {
            return this._items.get(idOf(uri))?.[1]?.slice();
        }
        has(uri) {
            return this._items.has(idOf(uri));
        }
        delete(uri) {
            this.set(uri, undefined);
        }
        clear() {
            const files = [...this].map(([file]) => file);
            this._items.clear();
            changed(files);
        }
        forEach(callback, self) {
            for (const [uri, entries] of this) callback.call(self, uri, entries, this);
        }
        [Symbol.iterator]() {
            return this._items.values();
        }
        dispose() {
            this.clear();
            collections.delete(this);
        }
    }

    function register(method) {
        return (selector, provider, ...options) => {
            if (typeof provider?.[method] !== 'function') throw new TypeError('Expected ' + method);
            if (!registered.has(method)) registered.set(method, new Set());
            const set = registered.get(method),
                entry = { selector, provider: host.ownedProvider(provider), options };
            providerIds.set(entry.provider, host.owner());
            set.add(entry);
            return new Disposable(() => set.delete(entry));
        };
    }
    const refreshing = new Map(),
        lensCommands = new Map();
    function observe(method, feature, event, op) {
        return (selector, provider, ...options) => {
            const registration = register(method)(selector, provider, ...options);
            if (!host.supports(feature)) return registration;
            const refresh = () => {
                const doc = documents.editor?.document;
                if (!doc || !match(selector, doc)) return;
                // Discard stale callbacks as soon as the provider announces a
                // change. Coalesce repeated notifications per active document.
                if (feature === 'codeLenses') lensCommands.clear();
                const scheduled = refreshing.get(op);
                if (scheduled?.doc === doc) return;
                if (scheduled) clearTimeout(scheduled.timer);
                const timer = setTimeout(() => {
                    refreshing.delete(op);
                    if (doc === documents.editor?.document)
                        send(op, { ...identity(doc), language: doc.languageId });
                }, 70).unref();
                refreshing.set(op, { doc, timer });
            };
            const changes = provider[event]?.(refresh);
            refresh();
            return new Disposable(() => {
                changes?.dispose();
                registration.dispose();
                refresh();
            });
        };
    }
    const registerTokens = method =>
        observe(method, 'semanticTokens', 'onDidChangeSemanticTokens', 'refreshSemanticTokens');

    async function semanticTokens(doc, request, token) {
        const size = doc.getText().length;
        const rangeOnly = request.start !== undefined || request.end !== undefined;
        const start = request.start ?? 0;
        const end = request.end ?? size;
        if (
            !Number.isSafeInteger(start) ||
            !Number.isSafeInteger(end) ||
            start < 0 ||
            start >= end ||
            end > size ||
            end - start > 100000
        )
            return;
        const range = new Range(doc.positionAt(start), doc.positionAt(end));
        const methods = ['provideDocumentRangeSemanticTokens'];
        if (!rangeOnly) methods.unshift('provideDocumentSemanticTokens');
        for (const method of methods) {
            const args = method === 'provideDocumentSemanticTokens' ? [doc, token] : [doc, range, token];
            for (const { provider, options } of entries(method, doc)) {
                if (token.isCancellationRequested) return;
                try {
                    const value = await provider[method](...args);
                    if (token.isCancellationRequested) return;
                    const result = tokenReply(options[0], value);
                    if (result) return result;
                } catch (error) {
                    if (token.isCancellationRequested) return;
                    if (!['Canceled', 'CancellationError'].includes(error?.name)) failure(error, method);
                }
            }
        }
    }

    function languageStatus(id, selector) {
        const status = host.statusItem(id);
        const update = () => {
            if (documents.editor && match(selector, documents.editor.document)) status.show();
            else status.hide();
        };
        const listener = events.ChangeActiveTextEditor.event(update);
        const dispose = status.dispose.bind(status);
        status.dispose = () => {
            listener.dispose();
            dispose();
        };
        status.selector = selector;
        status.severity = 0;
        update();
        return status;
    }
    function configuration(language, config) {
        if (!configurations.has(language)) configurations.set(language, new Set());
        const set = configurations.get(language);
        set.add(config);
        return new Disposable(() => set.delete(config));
    }
    const wordPattern = language =>
        [...(configurations.get(language) || [])].reverse().find(config => config.wordPattern)?.wordPattern;
    const languages = {
        match,
        getDiagnostics,
        async getLanguages() {
            const ids = [...host.registry.values()].flatMap(e =>
                asList(e.packageJSON.contributes?.languages).map(l => l.id)
            );
            return [
                ...new Set(
                    [
                        ...workspace.textDocuments.map(d => d.languageId),
                        ...configurations.keys(),
                        'plaintext',
                        'javascript',
                        'typescript',
                        'javascriptreact',
                        'typescriptreact',
                        'rust',
                        'html',
                        'css',
                        'scss',
                        'less',
                        'json',
                        'jsonc',
                        'python',
                        'markdown',
                        ...ids
                    ].filter(Boolean)
                )
            ];
        },
        setLanguageConfiguration: configuration,
        setTextDocumentLanguage: documents.setTextDocumentLanguage,
        createLanguageStatusItem: languageStatus,
        onDidChangeDiagnostics: diagnosticChanges.event,
        createDiagnosticCollection: name => new Diagnostics(name),
        registerWorkspaceSymbolProvider: provider => register('provideWorkspaceSymbols')('*', provider),
        registerCompletionItemProvider: register('provideCompletionItems'),
        registerInlineCompletionItemProvider(selector, provider, metadata) {
            const registration = register('provideInlineCompletionItems')(selector, provider, metadata);
            if (!inlineProposal(host.owner())) return registration;
            let timer;
            const event = provider.onDidChange?.(() => {
                const editor = documents.editor;
                if (!editor || !match(selector, editor.document)) return;
                clearTimeout(timer);
                timer = setTimeout(() => {
                    if (editor !== documents.editor) return;
                    const doc = editor.document;
                    send('requestInlineCompletions', {
                        ...identity(doc),
                        language: doc.languageId,
                        offset: doc.offsetAt(editor.selection.active),
                        automatic: true
                    });
                }, 60).unref();
            });
            return new Disposable(() => {
                clearTimeout(timer);
                event?.dispose();
                registration.dispose();
            });
        },
        registerHoverProvider: register('provideHover'),
        registerSignatureHelpProvider: register('provideSignatureHelp'),
        registerDefinitionProvider: register('provideDefinition'),
        registerTypeDefinitionProvider: register('provideTypeDefinition'),
        registerDeclarationProvider: register('provideDeclaration'),
        registerImplementationProvider: register('provideImplementation'),
        registerReferenceProvider: register('provideReferences'),
        registerDocumentHighlightProvider: register('provideDocumentHighlights'),
        registerMultiDocumentHighlightProvider(selector, provider) {
            const proposals = host.registry.get(host.owner())?.packageJSON.enabledApiProposals;
            if (!Array.isArray(proposals) || !proposals.includes('multiDocumentHighlightProvider'))
                throw new Error('Declare the multiDocumentHighlightProvider proposal before registering.');
            return register('provideMultiDocumentHighlights')(selector, provider);
        },
        registerDocumentSymbolProvider: register('provideDocumentSymbols'),
        registerDocumentFormattingEditProvider: register('provideDocumentFormattingEdits'),
        registerDocumentRangeFormattingEditProvider: register('provideDocumentRangeFormattingEdits'),
        registerOnTypeFormattingEditProvider: register('provideOnTypeFormattingEdits'),
        registerRenameProvider: register('provideRenameEdits'),
        registerCodeActionsProvider: register('provideCodeActions'),
        registerCodeLensProvider: observe(
            'provideCodeLenses',
            'codeLenses',
            'onDidChangeCodeLenses',
            'refreshCodeLenses'
        ),
        registerColorProvider: register('provideDocumentColors'),
        registerDocumentLinkProvider: register('provideDocumentLinks'),
        registerFoldingRangeProvider: register('provideFoldingRanges'),
        registerSelectionRangeProvider: register('provideSelectionRanges'),
        registerInlayHintsProvider: observe(
            'provideInlayHints',
            'inlayHints',
            'onDidChangeInlayHints',
            'refreshInlayHints'
        ),
        registerInlineValuesProvider: register('provideInlineValues'),
        registerEvaluatableExpressionProvider: register('provideEvaluatableExpression'),
        registerLinkedEditingRangeProvider: register('provideLinkedEditingRanges'),
        registerCallHierarchyProvider: register('prepareCallHierarchy'),
        registerTypeHierarchyProvider: register('prepareTypeHierarchy'),
        registerDocumentSemanticTokensProvider: registerTokens('provideDocumentSemanticTokens'),
        registerDocumentRangeSemanticTokensProvider: registerTokens('provideDocumentRangeSemanticTokens'),
        registerDocumentDropEditProvider: register('provideDocumentDropEdits'),
        registerDocumentPasteEditProvider: register('provideDocumentPasteEdits')
    };
    function entries(method, doc) {
        return [...(registered.get(method) || [])]
            .map(entry => ({ ...entry, score: doc ? match(entry.selector, doc) : 1 }))
            .filter(e => e.score)
            .sort((a, b) => b.score - a.score);
    }
    function remember(value, provider) {
        if (value && typeof value === 'object') owners.set(value, provider);
        return value;
    }
    async function resolve(item, method, token) {
        const provider = owners.get(item);
        if (!provider?.[method] || token.isCancellationRequested) return item;
        try {
            return remember((await provider[method](item, token)) || item, provider);
        } catch (e) {
            if (!token.isCancellationRequested) failure(e, method);
            return item;
        }
    }

    async function collect(method, doc, args, token, options = {}) {
        const result = [];
        for (const entry of entries(options.registeredAs || method, doc)) {
            if (token.isCancellationRequested) break;
            const p = entry.provider;
            if (typeof p[method] !== 'function' || (options.accept && !options.accept(entry))) continue;
            try {
                const value = await p[method](...args, token);
                if (value == null || token.isCancellationRequested) continue;
                if (options.first) return remember(value, p);
                for (const item of asList(value)) if (item != null) result.push(remember(item, p));
            } catch (e) {
                if (options.propagate) throw e;
                if (!token.isCancellationRequested && e.name !== 'Canceled') failure(e, method);
            }
        }
        return options.first ? undefined : result;
    }
    async function resolveTop(items, count, method, token) {
        for (let i = 0; i < Math.min(count || 0, items.length) && !token.isCancellationRequested; i++)
            items[i] = await resolve(items[i], method, token);
        return items;
    }
    async function suggestions(doc, position, trigger, count, token) {
        const result = new CompletionList();
        let best = 0;
        for (const { provider, options, score } of entries('provideCompletionItems', doc)) {
            if (token.isCancellationRequested || score < best) break;
            if (trigger && !options.includes(trigger)) continue;
            try {
                const context = trigger
                    ? { triggerKind: CompletionTriggerKind.TriggerCharacter, triggerCharacter: trigger }
                    : { triggerKind: CompletionTriggerKind.Invoke };
                const value = await provider.provideCompletionItems(doc, position, token, context);
                if (!value || token.isCancellationRequested) continue;
                for (const item of Array.isArray(value) ? value : value.items || [])
                    result.items.push(remember(item, provider));
                if (result.items.length) best = score;
                if (value.isIncomplete) result.isIncomplete = true;
            } catch (e) {
                if (!token.isCancellationRequested) failure(e, 'provideCompletionItems');
            }
        }
        result.items.sort((a, b) =>
            String(a.sortText ?? a.label?.label ?? a.label).localeCompare(
                String(b.sortText ?? b.label?.label ?? b.label)
            )
        );
        await resolveTop(result.items, count, 'resolveCompletionItem', token);
        return result;
    }
    async function signature(doc, position, trigger, token) {
        for (const { provider, options } of entries('provideSignatureHelp', doc)) {
            if (token.isCancellationRequested) return;
            if (trigger && !options.includes(trigger) && !options[0]?.triggerCharacters?.includes(trigger))
                continue;
            const context = {
                triggerKind: trigger ? SignatureHelpTriggerKind.TriggerCharacter : SignatureHelpTriggerKind.Invoke,
                triggerCharacter: trigger,
                isRetrigger: false
            };
            const value = await provider.provideSignatureHelp(doc, position, token, context);
            if (value) return value;
        }
    }
    function formatOptions(doc, opts) {
        const editor = documents.editor?.document === doc ? documents.editor : null;
        return {
            tabSize: editor?.options.tabSize ?? 4,
            insertSpaces: editor?.options.insertSpaces ?? true,
            ...opts
        };
    }
    async function format(doc, range, opts, token) {
        const options = formatOptions(doc, opts);
        if (!range) {
            const whole = await collect('provideDocumentFormattingEdits', doc, [doc, options], token, {
                first: true
            });
            if (whole) return whole;
        }
        range ??= new Range(doc.positionAt(0), doc.positionAt(doc.getText().length));
        return collect('provideDocumentRangeFormattingEdits', doc, [doc, range, options], token, { first: true });
    }
    function documentSymbol(doc, symbol) {
        const range = symbol.range ?? symbol.location?.range;
        if (!range) return symbol;
        const merged = new SymbolInformation(
            symbol.name,
            symbol.kind,
            symbol.containerName ?? '',
            symbol.location ?? new Location(doc.uri, range)
        );
        Object.assign(merged, {
            detail: symbol.detail || '',
            range,
            selectionRange: symbol.selectionRange ?? range,
            children: (symbol.children || []).map(s => documentSymbol(doc, s))
        });
        if (symbol.tags) merged.tags = symbol.tags;
        return merged;
    }
    async function prepareRename(doc, pos, token) {
        const providers = entries('provideRenameEdits', doc);
        for (const { provider } of providers) {
            if (token.isCancellationRequested) return;
            if (!provider.prepareRename) {
                const range = doc.getWordRangeAtPosition(pos) ?? new Range(pos, pos);
                return { range, placeholder: doc.getText(range) };
            }
            const result = await provider.prepareRename(doc, pos, token);
            if (!result) continue;
            const range = result.range ?? result;
            return { range, placeholder: result.placeholder ?? doc.getText(range) };
        }
    }
    async function actions(doc, range, kind, count, token) {
        const diagnostics = getDiagnostics(doc.uri).filter(d => d.range.intersection(range));
        const only = typeof kind === 'string' ? new CodeActionKind(kind) : kind;
        const context = { diagnostics, only, triggerKind: CodeActionTriggerKind.Invoke };
        const results = await collect('provideCodeActions', doc, [doc, range, context], token, {
            accept: entry =>
                !only ||
                !entry.options[0]?.providedCodeActionKinds ||
                entry.options[0].providedCodeActionKinds.some(k => k.intersects(only))
        });
        const filtered = results.filter(r => !only || (r.kind && only.contains(r.kind)));
        return resolveTop(filtered, count, 'resolveCodeAction', token);
    }

    const single = { first: true };
    const commands = {
        executeCompletionItemProvider: (d, t, p, c, n) => suggestions(d, p, c, n, t),
        executeSignatureHelpProvider: (d, t, p, c) => signature(d, p, c, t),
        executeCodeActionProvider: (d, t, r, k, n) => actions(d, r, k, n, t),
        executeCodeLensProvider: async (d, t, n) =>
            resolveTop(await collect('provideCodeLenses', d, [d], t), n, 'resolveCodeLens', t),
        executeLinkProvider: async (d, t, n) =>
            resolveTop(await collect('provideDocumentLinks', d, [d], t), n, 'resolveDocumentLink', t),
        executeDocumentSymbolProvider: async (d, t) =>
            (await collect('provideDocumentSymbols', d, [d], t)).map(s => documentSymbol(d, s)),
        executeFormatDocumentProvider: (d, t, opts) => format(d, undefined, opts, t),
        executeFormatRangeProvider: (d, t, r, opts) => format(d, r, opts, t),
        executeFormatOnTypeProvider: (d, t, p, c, opts) =>
            collect('provideOnTypeFormattingEdits', d, [d, p, c, formatOptions(d, opts)], t, {
                first: true,
                accept: entry => entry.options.includes(c)
            }),
        executeReferenceProvider: (d, t, p) =>
            collect('provideReferences', d, [d, p, { includeDeclaration: true }], t),
        executeSelectionRangeProvider: (d, t, p) =>
            collect('provideSelectionRanges', d, [d, asList(p)], t, single),
        executeFoldingRangeProvider: (d, t) => collect('provideFoldingRanges', d, [d, {}], t),
        executeInlineValueProvider: (d, t, r, context) => collect('provideInlineValues', d, [d, r, context], t),
        executeInlayHintProvider: (d, t, r) => collect('provideInlayHints', d, [d, r], t),
        executeDocumentColorProvider: (d, t) => collect('provideDocumentColors', d, [d], t),
        prepareCallHierarchy: (d, t, p) => collect('prepareCallHierarchy', d, [d, p], t),
        prepareTypeHierarchy: (d, t, p) => collect('prepareTypeHierarchy', d, [d, p], t),
        prepareRename: (d, t, p) => prepareRename(d, p, t),
        executeDocumentRenameProvider: (d, t, p, name) =>
            collect('provideRenameEdits', d, [d, p, name], t, { first: true, propagate: true }),
        provideDocumentSemanticTokensLegend: d => entries('provideDocumentSemanticTokens', d)[0]?.options[0],
        provideDocumentRangeSemanticTokensLegend: d =>
            entries('provideDocumentRangeSemanticTokens', d)[0]?.options[0],
        provideDocumentSemanticTokens: (d, t) => collect('provideDocumentSemanticTokens', d, [d], t, single),
        provideDocumentRangeSemanticTokens: (d, t, r) =>
            collect('provideDocumentRangeSemanticTokens', d, [d, r], t, single),
        executeDocumentHighlights: (d, t, p) => collect('provideDocumentHighlights', d, [d, p], t)
    };
    for (const kind of ['Definition', 'Declaration', 'Implementation', 'TypeDefinition', 'Hover'])
        commands['execute' + kind + 'Provider'] = (d, t, p) => collect('provide' + kind, d, [d, p], t);
    function withToken(fn) {
        return async (...args) => {
            const source = new CancellationTokenSource();
            try {
                return await fn(source.token, ...args);
            } finally {
                source.dispose();
            }
        };
    }
    function documentCommand(id, fn) {
        builtins.set(
            id,
            withToken(async (token, uri, ...args) => {
                const doc = await workspace.openTextDocument(uri);
                return fn(doc, token, ...args);
            })
        );
    }
    for (const [name, fn] of Object.entries(commands)) documentCommand('vscode.' + name, fn);
    builtins.set(
        'vscode.executeColorPresentationProvider',
        withToken(async (t, color, ctx) => {
            const d = await workspace.openTextDocument(ctx.uri);
            return collect('provideColorPresentations', d, [color, { document: d, range: ctx.range }], t, {
                registeredAs: 'provideDocumentColors'
            });
        })
    );
    builtins.set(
        'vscode.executeWorkspaceSymbolProvider',
        withToken((t, query) => collect('provideWorkspaceSymbols', null, [query], t))
    );
    for (const [id, method] of Object.entries({
        provideIncomingCalls: 'provideCallHierarchyIncomingCalls',
        provideOutgoingCalls: 'provideCallHierarchyOutgoingCalls',
        provideSupertypes: 'provideTypeHierarchySupertypes',
        provideSubtypes: 'provideTypeHierarchySubtypes'
    }))
        builtins.set(
            'vscode.' + id,
            withToken(async (t, item) => {
                const provider = owners.get(item);
                if (!provider?.[method])
                    throw new Error('Use an item returned by the matching hierarchy provider');
                const result = await provider[method](item, t);
                for (const value of asList(result)) remember(value.from || value.to || value, provider);
                return result;
            })
        );
    // Additional native commands expose useful registrations without claiming
    // they are part of the upstream built-in command namespace.
    documentCommand('oxide.executeLinkedEditingRangeProvider', (d, t, p) =>
        collect('provideLinkedEditingRanges', d, [d, p], t, single)
    );
    documentCommand('oxide.executeEvaluatableExpressionProvider', (d, t, p) =>
        collect('provideEvaluatableExpression', d, [d, p], t, single)
    );
    documentCommand(
        'oxide.executeInlineCompletionProvider',
        async (d, t, p, context = { triggerKind: InlineCompletionTriggerKind.Invoke }) =>
            (await collect('provideInlineCompletionItems', d, [d, p, context], t)).flatMap(v => v.items ?? [v])
    );
    documentCommand('oxide.executeDocumentPasteProvider', async (d, t, ranges, transfer, context) => {
        const result = await collect('provideDocumentPasteEdits', d, [d, ranges, transfer, context], t);
        return result.flatMap(v => v.edits ?? [v]);
    });
    documentCommand('oxide.executeDocumentDropProvider', async (d, t, p, transfer) =>
        (await collect('provideDocumentDropEdits', d, [d, p, transfer], t)).flatMap(v => v.edits ?? [v])
    );

    function completion(doc, c, offset, batch) {
        const label = typeof c.label === 'string' ? c.label : c.label?.label;
        const insert = c.textEdit?.newText ?? c.insertText ?? label;
        const snippet = insert instanceof SnippetString;
        const replacement = snippet ? insert.value : insert;
        if (!label || typeof replacement !== 'string' || replacement.length > 65536) return;
        const item = {
            label: String(label).slice(0, 512),
            detail: String(c.detail ?? c.label?.detail ?? c.label?.description ?? '').slice(0, 1024),
            insert: replacement,
            documentation: textOf(c.documentation).slice(0, 4096),
            snippet,
            kind: c.kind === undefined ? (snippet ? 15 : 1) : c.kind > 24 ? 1 : c.kind + 1
        };
        if (typeof c.filterText === 'string') item.filterText = c.filterText.slice(0, 512);
        if (typeof c.sortText === 'string') item.sortText = c.sortText.slice(0, 512);
        if (c.preselect) item.preselect = true;
        const range = c.textEdit?.range ?? c.range;
        if (range) {
            const replacing = range.replacing ?? range;
            if (!replacing.start || !replacing.end) return;
            item.start = doc.offsetAt(replacing.start);
            item.end = doc.offsetAt(replacing.end);
            if (item.start > offset || item.end < offset) return;
            if (range.inserting) {
                if (doc.offsetAt(range.inserting.start) !== item.start) return;
                item.insertEnd = doc.offsetAt(range.inserting.end);
                if (item.insertEnd < offset || item.insertEnd > item.end) return;
            }
        }
        if (c.additionalTextEdits?.length) {
            if (c.additionalTextEdits.length > 128) return;
            try {
                item.additionalEdits = documents.normalizeEdits(doc, c.additionalTextEdits);
            } catch {
                return;
            }
            if (
                item.additionalEdits.some(
                    edit =>
                        edit.text.length > 65536 ||
                        (edit.start < (item.end ?? offset) && edit.end > (item.start ?? offset))
                )
            )
                return;
        }
        if (typeof c.command?.command === 'string' && c.command.command) {
            // Opaque keys keep original arguments and their object identity in
            // Node. A sync may be queued immediately before acceptance.
            const key = randomInt(1, 2 ** 46);
            acceptances.set(key, {
                doc,
                batch,
                owner: providerIds.get(owners.get(c)),
                command: c.command,
                expires: Date.now() + 90000
            });
            item.acceptKey = key;
        }
        return item;
    }
    function inlineProposal(owner) {
        const flags = host.registry.get(owner)?.packageJSON.enabledApiProposals;
        return (
            host.supports('inlineFeedback') && Array.isArray(flags) && flags.includes('inlineCompletionsAdditions')
        );
    }
    function callback(record, method, ...args) {
        if (!record?.notify) return;
        try {
            const result = record.provider[method]?.(...args);
            if (result?.then) Promise.resolve(result).catch(error => failure(error, method));
        } catch (error) {
            failure(error, method);
        }
    }
    function retireInline(batch, primary, kind = 2) {
        const lists = new Map();
        for (const [key, r] of acceptances) {
            if (!r.inline || (batch && r.batch !== batch)) continue;
            acceptances.delete(key);
            if (!r.notify) continue;
            const reason = primary === r ? kind : 2;
            if (reason === 1) callback(r, 'handleDidRejectCompletionItem', r.item);
            callback(
                r,
                'handleEndOfLifetime',
                r.item,
                reason === 2 ? { kind: 2, userTypingDisagreed: false } : { kind: reason }
            );
            if (r.list) lists.set(r.list, r);
        }
        for (const [list, r] of lists) callback(r, 'handleListEndOfLifetime', list, { kind: 0 });
    }
    function inlineFeedback(req) {
        const r = acceptances.get(req.key);
        if (!r?.inline || r.doc !== documents.editor?.document || r.expires < Date.now()) return;
        if (req.op === 'inlineRejected') {
            retireInline(r.batch, r, 1);
            return;
        }
        if (!r.notify) return;
        if (req.op === 'inlineShown' && !r.shown) {
            r.shown = true;
            callback(r, 'handleDidShowCompletionItem', r.item, r.text);
        }
        if (
            req.op === 'inlinePartial' &&
            Number.isSafeInteger(req.acceptedLength) &&
            req.acceptedLength > (r.accepted || 0) &&
            req.acceptedLength <= r.text.length
        ) {
            const acceptedLength = (r.accepted = req.acceptedLength);
            const kind = [1, 2, 3].includes(req.kind) ? req.kind : 0;
            // Code OSS delivers the deprecated numeric overload first, then
            // the current structured event, to the same registered handler.
            callback(r, 'handleDidPartiallyAcceptCompletionItem', r.item, acceptedLength);
            callback(r, 'handleDidPartiallyAcceptCompletionItem', r.item, { acceptedLength, kind });
        }
    }
    async function completionAccepted(key) {
        const record = acceptances.get(key);
        if (!record) return;
        const valid = record.expires >= Date.now() && record.doc === documents.editor?.document;
        if (record.inline) retireInline(record.batch, record, valid ? 0 : 2);
        else for (const [k, v] of acceptances) if (v.batch === record.batch) acceptances.delete(k);
        const { command, owner } = record;
        if (!valid || !command?.command) return;
        await host.runAs(owner, () => host.invoke(command.command, ...(command.arguments || [])));
    }
    function subsequence(value, prefix) {
        let next = 0;
        for (const letter of prefix) {
            const at = value.indexOf(letter, next);
            if (at < 0) return false;
            next = at + letter.length;
        }
        return true;
    }
    async function completionItems(list, doc, offset, prefix, token) {
        const starts = [],
            initials = [],
            contains = [],
            fuzzy = [];
        for (const item of list) {
            const label = typeof item.label === 'string' ? item.label : item.label?.label;
            if (!label) continue;
            const value = String(item.filterText || label).slice(0, 512);
            const lower = value.toLowerCase();
            if (!prefix || lower.startsWith(prefix)) {
                starts.push(item);
                if (starts.length === 100) break;
                continue;
            }
            if (starts.length + initials.length >= 100 || !subsequence(lower, prefix)) continue;
            // Preserve word-boundary matches (gcp -> getComputedProperty)
            // when a large provider emits hundreds of weak matches first.
            const caps = value
                .match(/(?:^|[^\p{L}\d])[\p{L}\d]|\p{Lu}/gu)
                ?.join('')
                .toLowerCase();
            if (caps && subsequence(caps, prefix)) initials.push(item);
            else if (lower.includes(prefix)) {
                if (contains.length < 100) contains.push(item);
            } else if (fuzzy.length < 100) fuzzy.push(item);
        }
        const candidates = starts.concat(initials, contains, fuzzy).slice(0, 100);
        // Resolve only the first visible candidates and bound the wait so a
        // slow documentation provider cannot stall the suggestions list.
        const initial = candidates.slice(0, 8).filter(c => owners.get(c)?.resolveCompletionItem);
        if (initial.length) {
            let timer;
            const resolutions = Promise.all(initial.map(c => resolve(c, 'resolveCompletionItem', token)));
            const resolved = await Promise.race([
                resolutions,
                new Promise(done => {
                    timer = setTimeout(done, 75);
                })
            ]);
            clearTimeout(timer);
            if (resolved)
                initial.forEach((c, i) => {
                    candidates[candidates.indexOf(c)] = resolved[i];
                });
        }
        if (token.isCancellationRequested) return [];
        for (const [k, v] of acceptances) if (v.expires < Date.now() || v.doc.isClosed) acceptances.delete(k);
        const items = [],
            batch = {};
        let bytes = 0;
        for (const c of candidates) {
            const item = completion(doc, c, offset, batch);
            if (!item) continue;
            bytes += Buffer.byteLength(JSON.stringify(item));
            if (bytes > 6 * 1024 * 1024) break;
            items.push(item);
        }
        while (acceptances.size > 300) acceptances.delete(acceptances.keys().next().value);
        return items;
    }
    function navigationTarget(item) {
        const uri = item.uri ?? item.targetUri ?? item.location?.uri;
        const range =
            item.targetSelectionRange ??
            item.targetRange ??
            item.selectionRange ??
            item.range ??
            item.location?.range;
        return uri && range?.start ? { uri, range } : undefined;
    }
    function trustedTarget(uri) {
        if (uri.scheme !== 'file') return false;
        try {
            const target = fs.realpathSync(uri.fsPath);
            return (
                host.roots.some(root => {
                    const rel = path.relative(fs.realpathSync(root), target);
                    return !!rel && !path.isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + path.sep);
                }) && fs.statSync(target).isFile()
            );
        } catch {
            return false;
        }
    }
    function localReferences(targets, info, mode) {
        let size = 0;
        const items = [];
        for (const target of targets) {
            if (target.uri.scheme !== 'file') return false;
            const { start, end } = target.range;
            if (
                ![start?.line, start?.character, end?.line, end?.character].every(
                    v => Number.isSafeInteger(v) && v >= 0
                )
            )
                continue;
            if (end.line < start.line || (end.line === start.line && end.character < start.character)) continue;
            const item = {
                path: target.uri.fsPath,
                line: start.line,
                column: start.character,
                endLine: end.line,
                endColumn: end.character
            };
            size += Buffer.byteLength(JSON.stringify(item)) + 1;
            if (size > 2 * 1024 * 1024 - 8192) break;
            items.push(item);
            if (items.length >= 2048) break;
        }
        if (!items.length) return false;
        send('showReferences', { ...info, items, mode });
        return true;
    }
    function targetsFor(results) {
        const valid = new Map(),
            targets = [];
        for (const value of results) {
            if (!value) continue;
            const target = navigationTarget(value);
            if (!target) continue;
            const { uri } = target;
            if (uri.scheme !== 'file') {
                if (host.supports('document')) targets.push(target);
            } else {
                if (!valid.has(uri.fsPath)) valid.set(uri.fsPath, trustedTarget(uri));
                if (valid.get(uri.fsPath)) targets.push(target);
            }
            if (targets.length >= 2048 || valid.size >= 4096) break;
        }
        return targets;
    }
    async function locations(uri, position, references, multiple, noResults, peek = false) {
        if (!uri?.scheme || !position) throw new TypeError('Expected a URI and position');
        if (uri.scheme === 'file' && !trustedTarget(uri)) return;
        if (!documents.editor || idOf(documents.editor.document.uri) !== idOf(uri)) {
            await documents.window.showTextDocument(uri, { selection: new Selection(position, position) });
        }
        const doc = documents.editor?.document;
        if (!doc || idOf(doc.uri) !== idOf(uri)) return;
        const offset = exactOffset(doc, position);
        if (offset === undefined) return;
        const info = { ...identity(doc), offset, language: doc.languageId };
        const source = new CancellationTokenSource();
        try {
            const values = references ?? (await commands.executeReferenceProvider(doc, source.token, position));
            if (!Array.isArray(values)) throw new TypeError('Expected a list of locations');
            if (doc !== documents.editor?.document || doc.version !== info.version) return;
            if (!values.length) {
                if (noResults) message('info', smallLabel(noResults));
                return;
            }
            const mode = !peek && (values.length === 1 || multiple === 'goto') ? 'goto' : 'peek';
            await jump(mode === 'goto' ? values.slice(0, 1) : values, info, source.token, 'references', mode);
        } finally {
            source.dispose();
        }
    }
    builtins.set('editor.action.goToLocations', locations);
    builtins.set('editor.action.peekLocations', (uri, p, refs, multiple) =>
        locations(uri, p, refs, multiple, undefined, true)
    );
    builtins.set('editor.action.showReferences', builtins.get('editor.action.peekLocations'));
    builtins.set('editor.action.findReferences', (uri, p) =>
        locations(uri, p, undefined, undefined, undefined, true)
    );
    async function jump(results, info, token, op, mode = 'peek') {
        const targets = targetsFor(results);
        if (!targets.length || token.isCancellationRequested) return false;
        if (
            host.supports('showReferences') &&
            (targets.length > 1 || op === 'references') &&
            localReferences(targets, info, mode)
        )
            return true;
        let target = targets[0];
        if (targets.length > 1 || op === 'references') {
            const candidates = targets.map(t => {
                const doc = documents.docFor(t.uri),
                    { line, character } = t.range.start;
                return {
                    label: workspace.asRelativePath(t.uri),
                    description: line + 1 + ':' + (character + 1),
                    detail:
                        doc && line >= 0 && line < doc.lineCount ? doc.lineAt(line).text.trim().slice(0, 160) : '',
                    value: t
                };
            });
            target = (
                await host.pick(
                    candidates,
                    { title: op === 'references' ? 'References' : 'Go to Location' },
                    token
                )
            )?.value;
        }
        if (!target || token.isCancellationRequested) return false;
        const { uri, range } = target;
        if (uri.scheme === 'file') {
            send('definition', {
                ...info,
                target: uri.fsPath,
                line: range.start.line,
                column: range.start.character
            });
        } else await documents.window.showTextDocument(uri, { selection: range });
        return true;
    }
    function cancelQueries() {
        for (const source of pending.values()) source.cancel();
        pending.clear();
    }
    function highlightItems(doc, result, limit = 4096) {
        const items = [];
        if (!Array.isArray(result)) return items;
        for (const item of result.slice(0, limit)) {
            const range = item?.range;
            if (!range?.start || !range?.end) continue;
            const start = doc.offsetAt(range.start),
                end = doc.offsetAt(range.end);
            if (
                !(start < end) ||
                !doc.positionAt(start).isEqual(range.start) ||
                !doc.positionAt(end).isEqual(range.end)
            )
                continue;
            items.push({ start, end, kind: item.kind === 1 || item.kind === 2 ? item.kind : 0 });
        }
        return items;
    }
    async function splitHighlights(doc, pos, token) {
        const visible = new Set(documents.window.visibleTextEditors.map(editor => editor.document));
        visible.delete(doc);
        if (!visible.size) return;
        for (const entry of entries('provideMultiDocumentHighlights', doc)) {
            const others = [...visible].filter(d => !d.isClosed && match(entry.selector, d)).slice(0, 8);
            if (!others.length || token.isCancellationRequested) continue;
            const versions = new Map(others.map(d => [d, d.version]));
            try {
                const result = await entry.provider.provideMultiDocumentHighlights(doc, pos, others, token);
                if (token.isCancellationRequested) return;
                if (!Array.isArray(result)) continue;
                const items = [],
                    otherDocuments = [];
                let remaining = 4096;
                for (const row of result.slice(0, 9)) {
                    const target = row?.uri && documents.docFor(row.uri);
                    if (!target || target.isClosed) continue;
                    if (target === doc) {
                        items.push(...highlightItems(doc, row.highlights, 4096 - items.length));
                    } else if (
                        versions.get(target) === target.version &&
                        remaining &&
                        documents.window.visibleTextEditors.some(view => view.document === target)
                    ) {
                        versions.delete(target);
                        const extra = highlightItems(target, row.highlights, remaining);
                        remaining -= extra.length;
                        otherDocuments.push({ ...identity(target), language: target.languageId, items: extra });
                    }
                }
                return { handled: true, items, otherDocuments };
            } catch (e) {
                if (!token.isCancellationRequested && e?.name !== 'Canceled')
                    failure(e, 'provideMultiDocumentHighlights');
            }
        }
    }
    const previousHovers = new WeakMap();
    async function editorHover(doc, pos, token, requestedLevel) {
        const level = Number.isInteger(requestedLevel) ? Math.max(0, Math.min(32, requestedLevel)) : 0;
        const hovers = [];
        const version = doc.version;
        const offset = doc.offsetAt(pos);
        let more = false,
            less = false,
            verbose = false;
        let cache = previousHovers.get(doc);
        if (!cache) previousHovers.set(doc, (cache = new WeakMap()));
        for (const { provider } of entries('provideHover', doc)) {
            if (token.isCancellationRequested) break;
            const previous = cache.get(provider);
            const matches = previous?.version === version && previous.offset === offset;
            const context = {
                previousHover: matches ? previous.hover : undefined,
                verbosityDelta: level - (matches ? previous.level : 0)
            };
            try {
                const hover = await provider.provideHover(doc, pos, token, context);
                if (token.isCancellationRequested || version !== doc.version) break;
                if (!hover) {
                    cache.delete(provider);
                    continue;
                }
                hovers.push(hover);
                if (
                    typeof hover.canIncreaseVerbosity === 'boolean' ||
                    typeof hover.canDecreaseVerbosity === 'boolean'
                ) {
                    verbose = true;
                    more ||= level < 32 && !!hover.canIncreaseVerbosity;
                    less ||= level > 0 && !!hover.canDecreaseVerbosity;
                    cache.set(provider, { version, offset, level, hover });
                } else cache.delete(provider);
            } catch (e) {
                if (!token.isCancellationRequested && !['Canceled', 'CancellationError'].includes(e?.name))
                    failure(e, 'provideHover');
            }
        }
        const text = hovers
            .map(h => textOf(h.contents))
            .filter(Boolean)
            .join('\n\n')
            .slice(0, 8192);
        return { text, verbosity: verbose ? { level, more, less } : undefined };
    }
    const decorationsForEditor = {
        inlayHints: ['provideInlayHints', 2048],
        codeLenses: ['provideCodeLenses', 512],
        inlineCompletions: ['provideInlineCompletionItems', 20]
    };
    function smallLabel(value) {
        const bytes = Buffer.from(textOf(value).slice(0, 4096));
        let n = 4096;
        while (n < bytes.length && (bytes[n] & 0xc0) === 0x80) n--;
        return bytes.subarray(0, n).toString('utf8');
    }
    function exactOffset(doc, p) {
        if (!p || !Number.isSafeInteger(p.line) || !Number.isSafeInteger(p.character)) return;
        const offset = doc.offsetAt(p);
        if (doc.positionAt(offset).isEqual(p)) return offset;
    }
    function isText(value) {
        return (
            typeof value === 'string' &&
            value.length <= 65536 &&
            Buffer.byteLength(value) <= 65536 &&
            (value.isWellFormed ? value.isWellFormed() : !/[\ud800-\udfff]/u.test(value))
        );
    }
    function hintData(doc, offset, hint) {
        const parts = Array.isArray(hint.label) ? hint.label.slice(0, 256) : [];
        const label = smallLabel(
            parts.length
                ? parts.map(p => (typeof p.value === 'string' ? p.value.slice(0, 4096) : '')).join('')
                : hint.label
        );
        if (!label) return;
        const tooltip = smallLabel(hint.tooltip || parts.find(p => p.tooltip)?.tooltip) || undefined;
        const data = {
            offset,
            label,
            tooltip,
            paddingLeft: !!hint.paddingLeft,
            paddingRight: !!hint.paddingRight
        };
        if (hint.kind === 1 || hint.kind === 2) data.kind = hint.kind;
        // A malformed edit invalidates the batch, never the displayed hint.
        const edits = hint.textEdits;
        if (
            Array.isArray(edits) &&
            edits.length &&
            edits.length <= 128 &&
            edits.every(
                e =>
                    isText(e?.newText) &&
                    !e.newEol &&
                    exactOffset(doc, e.range?.start) !== undefined &&
                    exactOffset(doc, e.range?.end) !== undefined
            )
        ) {
            try {
                const normalized = documents.normalizeEdits(doc, edits);
                if (Buffer.byteLength(JSON.stringify(normalized)) <= 131072) data.edits = normalized;
            } catch {
                /* Invalid/overlapping ranges. */
            }
        }
        return data;
    }
    function inlineData(doc, pos, item) {
        const range = item.range;
        const begin = range?.start ?? doc.getWordRangeAtPosition(pos)?.start ?? pos;
        const finish = range?.end ?? doc.lineAt(pos).range.end;
        if (
            begin.line !== pos.line ||
            finish.line !== pos.line ||
            begin.character > pos.character ||
            finish.character < pos.character
        )
            return;
        const start = exactOffset(doc, begin),
            end = exactOffset(doc, finish);
        if (start === undefined || end === undefined) return;
        const snippet = item.insertText instanceof SnippetString;
        const text = snippet ? item.insertText.value : item.insertText;
        if (!isText(text) || !text) return;
        return { start, end, text, snippet, filter: (isText(item.filterText) && item.filterText) || undefined };
    }
    async function invokeLens(req) {
        const record = lensCommands.get(req.key);
        const doc = documents.editor?.document;
        if (
            !record ||
            record.doc !== doc ||
            record.version !== doc.version ||
            req.path !== identity(doc).path ||
            req.version !== doc.version ||
            !record.command.command
        )
            return;
        const { command, owner } = record;
        await host.runAs(owner, () => host.invoke(command.command, ...(command.arguments || [])));
    }
    async function editorDecorations(doc, req, info, token, valid) {
        const { op } = req,
            [method, limit] = decorationsForEditor[op];
        const inline = op === 'inlineCompletions',
            lens = op === 'codeLenses';
        const start = info.offset,
            end = inline ? start : (req.end ?? doc.getText().length);
        if (!inline) info.end = end;
        const items = [],
            result = { handled: false, items };
        if (
            !Number.isSafeInteger(start) ||
            !Number.isSafeInteger(end) ||
            start < 0 ||
            start > end ||
            end > doc.getText().length
        )
            return result;
        const p = doc.positionAt(start),
            range = new Range(p, doc.positionAt(end));
        const args = inline
            ? [
                  doc,
                  p,
                  {
                      triggerKind:
                          req.triggerKind === 0
                              ? InlineCompletionTriggerKind.Invoke
                              : InlineCompletionTriggerKind.Automatic
                  }
              ]
            : lens
              ? [doc]
              : [doc, range];
        const rows = [];
        for (const { provider } of entries(method, doc)) {
            if (!valid()) return result;
            try {
                const callargs =
                    inline && inlineProposal(providerIds.get(provider))
                        ? [
                              doc,
                              p,
                              {
                                  ...args[2],
                                  requestUuid: randomUUID(),
                                  requestIssuedDateTime: Date.now(),
                                  earliestShownDateTime: Date.now()
                              }
                          ]
                        : args;
                const value = await provider[method](...callargs, token);
                const values = inline ? (value?.items ?? value) : value;
                if (!Array.isArray(values)) continue;
                result.handled = true;
                for (const item of values) {
                    if (!item) continue;
                    const offset = inline ? start : exactOffset(doc, lens ? item.range?.start : item.position);
                    if (offset === undefined || offset < start || offset > end) continue;
                    const prepared = inline ? inlineData(doc, p, item) : undefined;
                    if (inline && !prepared) continue;
                    rows.push({
                        offset,
                        item: remember(item, provider),
                        provider,
                        prepared,
                        list: inline ? value : undefined
                    });
                    if (rows.length >= limit) break;
                }
            } catch (e) {
                if (valid() && e.name !== 'Canceled' && e.name !== 'CancellationError') failure(e, method);
            }
            if (rows.length >= limit) break;
        }
        if (!valid()) return result;
        if (!inline) {
            rows.sort((a, b) => a.offset - b.offset);
            // Resolve lazy commands for visible lenses only. Bound concurrent
            // language-server requests and resolve the first visible hint
            // tooltips opportunistically before sending a single snapshot.
            let index = 0;
            const resolveRows = async () => {
                while (index < rows.length && valid()) {
                    const i = index++,
                        row = rows[i];
                    if (lens && !row.item.command) row.item = await resolve(row.item, 'resolveCodeLens', token);
                    if (!lens && i < 32 && !row.item.tooltip && !row.item.textEdits)
                        row.item = await resolve(row.item, 'resolveInlayHint', token);
                }
            };
            await Promise.all(Array.from({ length: Math.min(8, rows.length) }, resolveRows));
        }
        if (!valid()) return result;
        if (lens) lensCommands.clear();
        if (inline) retireInline();
        if (inline)
            for (const [k, v] of acceptances)
                if (v.inline || v.expires < Date.now() || v.doc.isClosed) acceptances.delete(k);
        const batch = {},
            current = new Set([...(registered.get(method) || [])].map(entry => entry.provider));
        let remaining = 2 * 1024 * 1024 - 8192;
        for (const { offset, item, provider, prepared, list } of rows) {
            if (!current.has(provider)) continue;
            const command = item.command;
            const entry = inline
                ? prepared
                : lens
                  ? {
                        offset,
                        title: smallLabel(command?.title),
                        tooltip: smallLabel(command?.tooltip) || undefined
                    }
                  : hintData(doc, offset, item);
            if (!entry || (lens && !entry.title)) continue;
            remaining -= Buffer.byteLength(JSON.stringify(entry)) + 48;
            if (remaining < 0) break;
            const notify =
                inline &&
                inlineProposal(providerIds.get(provider)) &&
                [
                    'handleDidShowCompletionItem',
                    'handleDidPartiallyAcceptCompletionItem',
                    'handleEndOfLifetime',
                    'handleListEndOfLifetime',
                    'handleDidRejectCompletionItem'
                ].some(key => typeof provider[key] === 'function');
            if (notify || ((inline || lens) && typeof command?.command === 'string' && command.command)) {
                const key = randomInt(1, 2 ** 46);
                const record = { doc, version: doc.version, command, owner: providerIds.get(provider) };
                if (lens) {
                    entry.key = key;
                    lensCommands.set(key, record);
                } else {
                    entry.acceptKey = key;
                    acceptances.set(key, {
                        ...record,
                        batch,
                        inline: true,
                        notify,
                        provider,
                        item,
                        list,
                        text: entry.text,
                        expires: Date.now() + 90000
                    });
                }
            }
            items.push(entry);
        }
        return result;
    }
    async function query(req) {
        const editor = documents.editor;
        if (!editor) return;
        const doc = editor.document,
            version = doc.version,
            op = req.op;
        const info = {
            ...identity(doc),
            language: doc.languageId,
            offset: req.offset ?? doc.offsetAt(editor.selection.active),
            ...((Object.hasOwn(decorationsForEditor, op) ||
                ['signature', 'semanticTokens', 'documentHighlights', 'hover'].includes(op)) &&
            Number.isSafeInteger(req.ticket)
                ? { ticket: req.ticket }
                : {})
        };
        const pos = doc.positionAt(info.offset);
        const source = new CancellationTokenSource(),
            t = source.token;
        pending.get(op)?.cancel();
        pending.set(op, source);
        const valid = () =>
            !t.isCancellationRequested && doc.version === version && doc === documents.editor?.document;
        const trigger = doc.getText().charAt(info.offset - 1);
        try {
            if (op === 'complete') {
                const triggered = entries('provideCompletionItems', doc).some(e => e.options.includes(trigger));
                const result = await suggestions(doc, pos, triggered ? trigger : undefined, 0, t);
                if (!valid()) return;
                const prefix = doc
                    .lineAt(pos)
                    .text.slice(0, pos.character)
                    .match(/[\p{L}\d_$]*$/u)[0]
                    .toLowerCase();
                const items = await completionItems(result.items, doc, info.offset, prefix, t);
                if (items.length && valid()) send('complete', { ...info, items });
                return;
            }
            if (Object.hasOwn(decorationsForEditor, op) && host.supports(op)) {
                const result = await editorDecorations(doc, req, info, t, valid);
                if (valid()) send(op, { ...info, ...result });
                return;
            }
            if (op === 'documentHighlights' && host.supports('documentHighlights')) {
                const multiple = req.multiFile !== false && (await splitHighlights(doc, pos, t));
                if (!valid()) return;
                if (multiple) {
                    send(op, { ...info, ...multiple });
                    return;
                }
                // A provider returning [] explicitly requests no highlights.
                // Fall through to the next provider only on a missing result.
                const result = await collect('provideDocumentHighlights', doc, [doc, pos], t, single);
                if (valid())
                    send(op, {
                        ...info,
                        handled: Array.isArray(result),
                        items: highlightItems(doc, result),
                        otherDocuments: []
                    });
                return;
            }
            if (op === 'semanticTokens' && host.supports('semanticTokens')) {
                const result = await semanticTokens(doc, req, t);
                if (valid())
                    send(op, {
                        ...info,
                        handled: !!result,
                        ...(result ?? { legend: { tokenTypes: [], tokenModifiers: [] }, data: [] })
                    });
                return;
            }
            if (op === 'signature') {
                const triggered = entries('provideSignatureHelp', doc).some(
                    e => e.options.includes(trigger) || e.options[0]?.triggerCharacters?.includes(trigger)
                );
                const result = await signature(doc, pos, triggered ? trigger : undefined, t);
                if (host.supports('signatureHelp')) {
                    if (valid()) send('signature', { ...info, ...signatureReply(result) });
                    return;
                }
                const sig = result?.signatures?.[result.activeSignature ?? 0];
                if (!sig || !valid()) return;
                const param = sig.parameters?.[sig.activeParameter ?? result.activeParameter ?? 0];
                const text = [sig.label, textOf(sig.documentation), textOf(param?.documentation)]
                    .filter(Boolean)
                    .join('\n\n');
                if (text) send('hover', { ...info, text: text.slice(0, 8192) });
                return;
            }
            if (op === 'hover') {
                const result = await editorHover(doc, pos, t, req.verbosityLevel);
                if (valid() && (result.text || info.ticket !== undefined))
                    send('hover', {
                        ...info,
                        ...result,
                        ...(info.ticket !== undefined ? { handled: !!result.text } : {})
                    });
                return;
            }
            if (op === 'format' || op === 'formatSelection') {
                const opts = {
                    tabSize: req.tabSize ?? editor.options.tabSize,
                    insertSpaces: req.insertSpaces ?? editor.options.insertSpaces
                };
                const changes = await format(
                    doc,
                    op === 'formatSelection' ? editor.selection : undefined,
                    opts,
                    t
                );
                if (changes?.length && valid()) return documents.applyEdits(doc, changes);
                return;
            }
            if (op === 'rename') {
                const prepared = await prepareRename(doc, pos, t);
                if (!valid()) return;
                if (!prepared) return message('info', 'No rename provider found for this symbol.');
                const name = await host.input({ title: 'Rename Symbol', value: prepared.placeholder }, t);
                if (!name || !valid() || name === prepared.placeholder) return;
                const edit = await commands.executeDocumentRenameProvider(doc, t, pos, name);
                if (valid() && (!edit || !(await workspace.applyEdit(edit))))
                    message('warn', 'Could not apply the rename.');
                return;
            }
            if (op === 'codeActions') {
                const range = editor.selection.isEmpty ? new Range(pos, pos) : editor.selection;
                const list = (await actions(doc, range, req.kind, 0, t)).filter(
                    action => action && !action.disabled
                );
                if (!valid()) return;
                if (!list.length) return message('info', 'No code actions available here.');
                const picked = await host.pick(
                    list.map(item => ({
                        label: item.title,
                        description: item.kind?.value || '',
                        value: item
                    })),
                    { title: 'Code Actions' },
                    t
                );
                if (!picked || !valid()) return;
                const action = await resolve(picked.value, 'resolveCodeAction', t);
                if (!valid()) return;
                if (action.edit && !(await workspace.applyEdit(action.edit)))
                    return message('warn', 'Could not apply the code action.');
                const command = typeof action.command === 'string' ? action : action.command;
                if (command) await host.invoke(command.command, ...(command.arguments || []));
                return;
            }
            if (op === 'symbols') {
                const symbols = await commands.executeDocumentSymbolProvider(doc, t);
                const items = [];
                function visit(list, parent = '') {
                    for (const symbol of list) {
                        items.push({
                            label: symbol.name,
                            description: symbol.detail || parent,
                            range: symbol.selectionRange
                        });
                        if (symbol.children?.length) visit(symbol.children, symbol.name);
                    }
                }
                visit(symbols);
                if (!valid()) return;
                if (!items.length) return message('info', 'No symbols found in this document.');
                const picked = await host.pick(items, { title: 'Go to Symbol in Editor' }, t);
                if (valid() && picked) editor.selection = new Selection(picked.range.start, picked.range.end);
                return;
            }
            const method = {
                definition: 'executeDefinitionProvider',
                typeDefinition: 'executeTypeDefinitionProvider',
                declaration: 'executeDeclarationProvider',
                implementation: 'executeImplementationProvider',
                references: 'executeReferenceProvider'
            }[op];
            if (method) {
                const targets = await commands[method](doc, t, pos);
                if (!valid()) return;
                if (op !== 'definition' && !targets.length) return message('info', 'No matching locations found.');
                await jump(targets, info, t, op);
            }
        } catch (error) {
            if (Object.hasOwn(decorationsForEditor, op) && host.supports(op)) {
                if (!valid()) return;
                send(op, { ...info, handled: false, items: [] });
                if (error?.name === 'Canceled' || error?.name === 'CancellationError') return;
            }
            if ((op === 'documentHighlights' || op === 'semanticTokens') && host.supports(op)) {
                if (!valid()) return;
                const empty =
                    op === 'documentHighlights'
                        ? { items: [], otherDocuments: [] }
                        : { legend: { tokenTypes: [], tokenModifiers: [] }, data: [] };
                send(op, { ...info, handled: false, ...empty });
                if (error?.name === 'Canceled' || error?.name === 'CancellationError') return;
            }
            if (op === 'signature' && host.supports('signatureHelp')) {
                if (!valid()) return;
                send('signature', { ...info, ...signatureReply() });
                if (error?.name === 'Canceled' || error?.name === 'CancellationError') return;
            }
            throw error;
        } finally {
            if (pending.get(op) === source) pending.delete(op);
            source.dispose();
        }
    }
    for (const [command, op] of Object.entries({
        'editor.action.triggerSuggest': 'complete',
        'editor.action.inlineSuggest.trigger': 'inlineCompletions',
        'editor.action.showHover': 'hover',
        'editor.action.triggerParameterHints': 'signature',
        'editor.action.formatDocument': 'format',
        'editor.action.formatSelection': 'formatSelection',
        'editor.action.revealDefinition': 'definition',
        'editor.action.goToDeclaration': 'declaration',
        'editor.action.goToTypeDefinition': 'typeDefinition',
        'editor.action.goToImplementation': 'implementation',
        'editor.action.goToReferences': 'references',
        'editor.action.rename': 'rename',
        'editor.action.quickFix': 'codeActions',
        'workbench.action.gotoSymbol': 'symbols'
    }))
        builtins.set(command, () => {
            if (
                (op === 'signature' && host.supports('signatureHelp')) ||
                (op === 'inlineCompletions' && host.supports(op))
            ) {
                const editor = documents.editor;
                if (editor) {
                    const doc = editor.document;
                    send(op === 'inlineCompletions' ? 'requestInlineCompletions' : 'requestSignature', {
                        ...identity(doc),
                        language: doc.languageId,
                        offset: doc.offsetAt(editor.selection.active)
                    });
                }
                return;
            }
            return query({ op });
        });
    const decorations = new Set(),
        timelines = new Map(),
        workspaceTimelines = new Map();
    const palette = () => {
        const entries = [];
        if (timelines.size) entries.push(['oxide.showTimeline', 'Timeline: Show File History']);
        if (workspaceTimelines.size)
            entries.push(['oxide.showWorkspaceTimeline', 'Timeline: Show Workspace History']);
        return entries;
    };
    let requested = [],
        scheduled,
        explorerSource;
    async function fileDecorations(uri, token) {
        const items = [];
        for (const provider of decorations) {
            if (token.isCancellationRequested) break;
            const item = await provider.provideFileDecoration(uri, token);
            if (item) items.push(item);
        }
        return items;
    }
    function refreshExplorer(paths) {
        if (!host.supports('fileDecorations')) return;
        if (paths)
            requested = [...new Set(paths.filter(p => typeof p === 'string' && path.isAbsolute(p)))].slice(0, 512);
        explorerSource?.cancel();
        if (scheduled) clearTimeout(scheduled);
        scheduled = setTimeout(async () => {
            scheduled = undefined;
            const source = (explorerSource = new CancellationTokenSource());
            const token = source.token;
            try {
                const results = [];
                const canonical = await Promise.all(host.roots.map(p => fs.promises.realpath(p)));
                const queue = requested.slice();
                async function worker() {
                    while (queue.length && !token.isCancellationRequested) {
                        const file = queue.shift();
                        let resolved;
                        try {
                            resolved = await fs.promises.realpath(file);
                        } catch {
                            continue;
                        }
                        if (
                            !canonical.some(root => {
                                const rel = path.relative(root, resolved);
                                return !path.isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + path.sep);
                            })
                        )
                            continue;
                        const items = await fileDecorations(Uri.file(file), token);
                        if (!items.length) continue;
                        const badge = items.find(item => typeof item.badge === 'string')?.badge;
                        const color = items.find(item => item.color?.id)?.color.id;
                        const tooltip = items
                            .map(i => i.tooltip)
                            .filter(Boolean)
                            .join('\n');
                        results.push({
                            path: file,
                            badge: badge?.slice(0, 8),
                            color: color?.slice(0, 128),
                            tooltip: tooltip.slice(0, 1024)
                        });
                    }
                }
                if (decorations.size) await Promise.all(Array.from({ length: Math.min(8, queue.length) }, worker));
                if (!token.isCancellationRequested) send('fileDecorations', { items: results });
            } catch (e) {
                if (!token.isCancellationRequested) failure(e, 'File Decorations');
            } finally {
                source.dispose();
                if (explorerSource === source) explorerSource = undefined;
            }
        }, 30).unref();
    }
    function registerFileDecorationProvider(value) {
        if (!value?.provideFileDecoration) throw new TypeError('Expected a file decoration provider');
        const provider = host.ownedProvider(value);
        decorations.add(provider);
        const listener = provider.onDidChangeFileDecorations?.(() => refreshExplorer());
        if (requested.length) refreshExplorer();
        return new Disposable(() => {
            listener?.dispose();
            decorations.delete(provider);
            if (requested.length) refreshExplorer();
        });
    }
    const canonicalProviders = new Map(),
        sessionProviders = new Map(),
        creatingIdentity = new EventEmitter();
    function registerIdentity(table, scheme, value, methods) {
        if (typeof scheme !== 'string' || !/^[a-z][a-z0-9+.-]*$/.test(scheme))
            throw new TypeError('Expected a URI scheme');
        if (methods.some(method => typeof value?.[method] !== 'function'))
            throw new TypeError('Invalid identity provider');
        if (table.has(scheme)) throw new Error('Duplicate identity provider for ' + scheme);
        const provider = host.ownedProvider(value);
        table.set(scheme, provider);
        return new Disposable(() => {
            if (table.get(scheme) === provider) table.delete(scheme);
        });
    }
    workspace.registerCanonicalUriProvider = (scheme, provider) =>
        registerIdentity(canonicalProviders, scheme, provider, ['provideCanonicalUri']);
    workspace.getCanonicalUri = async (uri, options, token) => {
        if (!(uri instanceof Uri) || typeof options?.targetScheme !== 'string' || token?.isCancellationRequested)
            return;
        if (!canonicalProviders.has(uri.scheme)) await host.activateFor('onCanonicalUri:' + uri.scheme);
        const provider = canonicalProviders.get(uri.scheme);
        if (!provider || token?.isCancellationRequested) return;
        const resolved = await provider.provideCanonicalUri(uri, options, token);
        if (
            !token?.isCancellationRequested &&
            canonicalProviders.get(uri.scheme) === provider &&
            resolved instanceof Uri &&
            resolved.scheme === options.targetScheme
        )
            return resolved;
    };
    workspace.onWillCreateEditSessionIdentity = creatingIdentity.event;
    workspace.registerEditSessionIdentityProvider = (scheme, provider) =>
        registerIdentity(sessionProviders, scheme, provider, [
            'provideEditSessionIdentity',
            'provideEditSessionIdentityMatch'
        ]);
    // Session identities can include private remotes. Keep results in the
    // initiating host, and do not call a provider on document open or save.
    builtins.set(
        'oxide.executeEditSessionIdentityProvider',
        withToken(async (token, uri) => {
            const folder = workspace.getWorkspaceFolder(uri);
            if (!folder || !(await workspace.isResourceTrusted(uri))) return;
            const provider = sessionProviders.get(folder.uri.scheme);
            if (!provider || !(await host.confirm('Request an edit session identity for ' + folder.name + '?')))
                return;
            const pending = [];
            let open = true;
            creatingIdentity.fire({
                workspaceFolder: folder,
                token,
                waitUntil(promise) {
                    if (!open) throw new Error('waitUntil must be called during the event');
                    pending.push(Promise.resolve(promise));
                }
            });
            open = false;
            await Promise.all(pending);
            const valid = () =>
                workspace.workspaceFolders.includes(folder) &&
                sessionProviders.get(folder.uri.scheme) === provider &&
                !token.isCancellationRequested;
            if (!valid()) return;
            const result = await provider.provideEditSessionIdentity(folder, token);
            if (typeof result === 'string' && valid()) return result;
        })
    );
    builtins.set(
        'oxide.executeEditSessionIdentityMatchProvider',
        withToken(async (token, scheme, a, b) => {
            const provider = sessionProviders.get(scheme);
            if (!provider || typeof a !== 'string' || typeof b !== 'string') return;
            const result = await provider.provideEditSessionIdentityMatch(a, b, token);
            if (
                [0, 50, 100].includes(result) &&
                sessionProviders.get(scheme) === provider &&
                !token.isCancellationRequested
            )
                return result;
        })
    );
    function registerTimeline(table, id, label, scheme, value) {
        const method = table === timelines ? 'provideTimeline' : 'provideWorkspaceTimeline';
        if (typeof value?.[method] !== 'function') throw new TypeError('Expected ' + method);
        if (!id || table.has(id)) throw new Error('Duplicate timeline provider: ' + id);
        const provider = host.ownedProvider(value);
        table.set(id, { label, scheme: [].concat(scheme), provider });
        host.changed();
        return new Disposable(() => {
            table.delete(id);
            host.changed();
        });
    }
    function applicable(uri) {
        return [...(uri ? timelines : workspaceTimelines)].filter(
            ([, e]) => !uri || e.scheme.includes('*') || e.scheme.includes(uri.scheme)
        );
    }
    async function timeline(id, uri, options, token) {
        const entry = (uri ? timelines : workspaceTimelines).get(id);
        if (!entry || (uri && !entry.scheme.includes('*') && !entry.scheme.includes(uri.scheme))) return;
        const opts = { triggerKind: 1, ...options };
        return uri
            ? entry.provider.provideTimeline(uri, opts, token)
            : entry.provider.provideWorkspaceTimeline(opts, token);
    }
    async function showTimeline(uri) {
        const choices = applicable(uri).map(([id, e]) => ({ label: e.label, id }));
        if (!choices.length) return message('info', 'No timeline provider matches this file.');
        const selected =
            choices.length === 1 ? choices[0] : await host.pick(choices, { title: 'Select Timeline' });
        if (!selected) return;
        const source = new CancellationTokenSource();
        let cursor,
            revision = 0;
        const entry = (uri ? timelines : workspaceTimelines).get(selected.id);
        const listener = (
            uri ? entry?.provider.onDidChangeTimeline : entry?.provider.onDidChangeWorkspaceTimeline
        )?.(() => {
            revision++;
        });
        try {
            for (;;) {
                const rev = revision;
                const current = await timeline(selected.id, uri, { cursor, limit: 200 }, source.token);
                const rows =
                    current?.items?.map(item => ({
                        label:
                            item.label ?? (item.resourceUri && workspace.asRelativePath(item.resourceUri)) ?? '',
                        description: item.description ?? new Date(item.timestamp).toLocaleString(),
                        detail: item.tooltip?.value ?? item.tooltip ?? '',
                        item
                    })) || [];
                if (current?.cursor) rows.push({ label: 'Load More', cursor: current.cursor });
                if (!rows.length) return message('info', 'No timeline items found.');
                const picked = await host.pick(rows, { title: selected.label }, source.token);
                if (!picked) return;
                if (rev !== revision) {
                    cursor = undefined;
                    continue;
                }
                if (picked.cursor) {
                    cursor = picked.cursor;
                    continue;
                }
                const { command, resourceUri } = picked.item;
                if (command) return host.invoke(command.command, ...(command.arguments || []));
                if (resourceUri) return documents.window.showTextDocument(resourceUri);
                return;
            }
        } finally {
            listener?.dispose();
            source.dispose();
        }
    }
    workspace.registerTimelineProvider = (id, label, scheme, provider) =>
        registerTimeline(timelines, id, label, scheme, provider);
    workspace.registerWorkspaceTimelineProvider = (id, label, provider) =>
        registerTimeline(workspaceTimelines, id, label, '*', provider);
    builtins.set('oxide.showTimeline', uri => {
        uri ??= documents.editor?.document.uri;
        if (!uri) throw new Error('Open a document to view its timeline.');
        return showTimeline(uri);
    });
    builtins.set('oxide.showWorkspaceTimeline', () => showTimeline());
    builtins.set(
        'oxide.executeTimelineProvider',
        withToken((t, id, uri, opts) => timeline(id, uri, opts, t))
    );
    builtins.set(
        'oxide.executeFileDecorationProvider',
        withToken((t, uri) => fileDecorations(uri, t))
    );
    function enable(window) {
        if (host.supports('fileDecorations'))
            window.registerFileDecorationProvider = registerFileDecorationProvider;
    }
    function dispose() {
        if (scheduled) clearTimeout(scheduled);
        for (const { timer } of refreshing.values()) clearTimeout(timer);
        lensCommands.clear();
        retireInline();
        explorerSource?.cancel();
    }
    return {
        languages,
        query,
        cancelQueries,
        completionAccepted,
        inlineFeedback,
        invokeLens,
        builtins,
        wordPattern,
        enable,
        palette,
        refreshExplorer,
        dispose
    };
}
module.exports = createProviders;
