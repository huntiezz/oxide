'use strict';
// A provider is activated on the first matching URI. Watchers mirror immutable
// presentation snapshots and release their provider subscriptions on disposal.
const { Uri } = require('./extension-types.cjs');
const kinds = new Set([
    'resource',
    'issue',
    'pullRequest',
    'commit',
    'file',
    'folder',
    'session',
    'chat',
    'repository',
    'branch'
]);
module.exports = function links(host, window) {
    const changed = new host.EventEmitter();
    const handlers = new Map(),
        active = new Set(),
        definitions = new Map(),
        cache = new Map();
    let rules = [],
        ruleIds = '';
    function refresh() {
        const latest = [...definitions.values()].filter(r => host.visibleClause(r.enablement));
        const ids = JSON.stringify(latest.map(r => r.id));
        if (ids === ruleIds) return;
        ruleIds = ids;
        rules = Object.freeze(
            latest.map(({ id, kind, uriPattern }) =>
                Object.freeze({ id, kind, uriPattern: new RegExp(uriPattern.source, 'i') })
            )
        );
        changed.fire();
    }
    function register(id, provider) {
        const owner = host.owner();
        if (typeof id !== 'string' || !id.trim() || typeof provider?.provideLinkPresentationWatcher !== 'function')
            throw new TypeError('Expected link provider id and watcher factory');
        if (handlers.has(id)) throw new Error('Duplicate link provider ' + id);
        if (definitions.get(id)?.extension.id !== owner)
            throw new Error('Missing link presentation contribution ' + id);
        const handler = { id, owner, provider: host.ownedProvider(provider) };
        handlers.set(id, handler);
        return new host.Disposable(() => {
            if (handlers.get(id) !== handler) return;
            handlers.delete(id);
            for (const item of active) if (item.handler === handler) item.dispose();
        });
    }
    function watch(id, resource) {
        const entry = definitions.get(id);
        const value = resource instanceof Uri ? resource.toString(true) : '';
        if (
            !entry ||
            !rules.some(rule => rule.id === id) ||
            !value ||
            value.length > 16384 ||
            !entry.uriPattern.test(value)
        )
            throw new Error('The requested URI does not match the provider');
        const key = id + '\0' + value;
        const emitter = new host.EventEmitter();
        const token = new host.CancellationTokenSource();
        let data = Object.freeze({ ...cache.get(key), kind: entry.kind, isLoading: true });
        let subscription, actual;
        const handle = {
            handler: undefined,
            dispose() {
                if (!active.delete(handle)) return;
                token.cancel();
                host.Disposable.from(subscription, actual, token, emitter).dispose();
            }
        };
        active.add(handle);
        const publish = () => {
            if (!active.has(handle)) return;
            const source = actual?.presentation;
            if (source?.kind !== entry.kind) return;
            data = Object.freeze({ ...source });
            if (!data.isLoading) {
                cache.delete(key);
                cache.set(key, data);
                if (cache.size > 256) cache.delete(cache.keys().next().value);
            }
            emitter.fire();
        };
        async function connect() {
            if (!active.has(handle)) return;
            if (!handlers.has(id)) await entry.extension.activate();
            if (!active.has(handle)) return;
            const handler = handlers.get(id);
            if (!handler) throw new Error('Unavailable link presentation provider');
            handle.handler = handler;
            actual = handler.provider.provideLinkPresentationWatcher(resource, token.token);
            subscription = actual.onDidChangePresentation(publish);
            publish();
        }
        queueMicrotask(() =>
            connect().catch(() => {
                if (!active.has(handle)) return;
                data = Object.freeze({ ...data, isLoading: false });
                emitter.fire();
            })
        );
        return Object.freeze({
            get presentation() {
                return data;
            },
            onDidChangePresentation: emitter.event,
            dispose: handle.dispose
        });
    }
    function enable() {
        for (const extension of host.registry.values()) {
            if (extension.manifestOnly) continue;
            const rows = extension.packageJSON.contributes?.linkPresentationProviders;
            if (!Array.isArray(rows)) continue;
            for (const row of rows.slice(0, 128)) {
                if (
                    !row ||
                    typeof row.id !== 'string' ||
                    !row.id.trim() ||
                    row.id.length > 256 ||
                    definitions.has(row.id) ||
                    !kinds.has(row.kind)
                )
                    continue;
                const source = row.uriPattern;
                if (
                    typeof source !== 'string' ||
                    source.length > 1024 ||
                    !source.startsWith('^') ||
                    !source.endsWith('$')
                )
                    continue;
                try {
                    definitions.set(row.id, {
                        id: row.id,
                        kind: row.kind,
                        uriPattern: new RegExp(source, 'i'),
                        extension,
                        enablement: row.enablement
                    });
                } catch {
                    /* An invalid pattern cannot claim a URI. */
                }
            }
        }
        refresh();
        Object.defineProperty(window, 'linkPresentationRules', { enumerable: true, get: () => rules });
        Object.assign(window, {
            onDidChangeLinkPresentationRules: changed.event,
            registerLinkPresentationProvider: register,
            createLinkPresentationWatcher: watch
        });
    }
    function dispose() {
        for (const item of active) item.dispose();
        handlers.clear();
        cache.clear();
        changed.dispose();
    }
    return { enable, refresh, dispose };
};
