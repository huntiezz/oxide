'use strict';
// A test id is only unique among siblings. Give controller, profile and item
// objects opaque keys for this host process and reject stale identities.
const { randomInt } = require('node:crypto');
const { stripVTControlCharacters } = require('node:util');
const clean = (value, limit = 512) =>
    typeof value === 'string'
        ? stripVTControlCharacters(value.slice(0, limit)).replace(/\p{Cc}/gu, ch =>
              '\r\n\t'.includes(ch) ? ch : ''
          )
        : undefined;
const textOf = value => (typeof value === 'string' ? value : value?.value);
const failureText = result =>
    result?.messages
        ?.slice(0, 8)
        .map(message => {
            if (!message) return '';
            const text = clean(textOf(message.message ?? message), 2048);
            if (message.expectedOutput === undefined && message.actualOutput === undefined) return text;
            return [
                text,
                'Expected ' + clean(message.expectedOutput, 512),
                'Actual ' + clean(message.actualOutput, 512)
            ]
                .filter(Boolean)
                .join('\n');
        })
        .filter(Boolean)
        .join('\n')
        .slice(0, 3072) || undefined;

module.exports = function createTestBridge(host, { controllers, jobs, records, discover, launch }) {
    let watching = false,
        timer,
        dead = false,
        step = randomInt(1, 2 ** 44);
    const keys = new WeakMap(),
        resolved = new WeakSet(),
        resolving = new Map(),
        output = new Map();
    const shown = new Map();
    function key(object) {
        if (!keys.has(object)) keys.set(object, ++step);
        return keys.get(object);
    }
    function send(action, fields) {
        if (!dead && watching) host.send('testing', { action, ...fields });
    }
    function error(reason, controller) {
        if (dead) return;
        const text = clean(reason?.message ?? String(reason), 2048);
        if (watching) send('error', { controller: controller && key(controller), text });
        else if (controller) host.message('error', text);
    }
    function mark() {
        if (!watching || dead || timer) return;
        // A single provider can enqueue thousands of tests in one tick.
        timer = setTimeout(() => {
            timer = undefined;
            if (watching && !dead)
                try {
                    snapshot();
                } catch (e) {
                    error(e);
                }
        }, 70).unref();
    }
    function observe(object, ...names) {
        if (!host.supports('testing')) return;
        for (const name of names) {
            let value = object[name];
            Object.defineProperty(object, name, {
                enumerable: true,
                configurable: true,
                get() {
                    return value;
                },
                set(next) {
                    if (value === next) return;
                    value = next;
                    mark();
                    if (name === 'resolveHandler' && watching && next)
                        setImmediate(() => initRoot(controllers.get(object.id)));
                }
            });
        }
    }
    function append(controller, text) {
        if (!watching || dead || !text) return;
        const previous = output.get(controller) || '';
        output.set(controller, (previous + text.slice(-65536)).slice(-65536));
        mark();
    }
    function describe(item, parent, record) {
        const result = record.results.get(item);
        const description = clean(item.description);
        const message = failureText(result) ?? clean(textOf(item.error), 2048);
        const position = item.range?.start;
        const file = item.uri?.scheme === 'file' && host.folderFor(item.uri.fsPath) ? item.uri.fsPath : undefined;
        return {
            key: key(item),
            parent,
            label: clean(item.label) || clean(item.id),
            description,
            tags: Array.isArray(item.tags)
                ? item.tags
                      .slice(0, 32)
                      .map(t => clean(t?.id, 128))
                      .filter(Boolean)
                : [],
            path: file,
            line: file && Number.isSafeInteger(position?.line) && position.line >= 0 ? position.line : undefined,
            column:
                file && Number.isSafeInteger(position?.character) && position.character >= 0
                    ? position.character
                    : undefined,
            busy: !!item.busy || resolving.has(item),
            canResolve: !!item.canResolveChildren && !!record.controller.resolveHandler,
            status: result?.status ?? (item.error ? 'Errored' : undefined),
            duration: Number.isFinite(result?.duration) && result.duration >= 0 ? result.duration : undefined,
            message
        };
    }
    function snapshot() {
        for (const [controller, text] of output) {
            if (controllers.get(controller.id)?.controller === controller)
                send('output', { controller: key(controller), text: clean(text, 65536) });
        }
        output.clear();
        let budget = 3 * 1024 * 1024,
            remaining = 8192,
            truncated = false;
        const rows = [];
        const active = new Set([...jobs].map(j => j.controller));
        const refreshing = new Set([...resolving.values()].map(j => j.controller));
        shown.clear();
        for (const record of controllers.values()) {
            const { controller, profiles, owner } = record;
            if (rows.length >= 64 || budget < 2048) {
                truncated = true;
                break;
            }
            const row = {
                key: key(controller),
                id: clean(controller.id),
                label: clean(controller.label) || clean(controller.id),
                extension: clean(owner),
                busy: refreshing.has(controller),
                running: active.has(controller),
                canRefresh: !!(controller.refreshHandler || controller.resolveHandler),
                profiles: [],
                items: []
            };
            for (const profile of profiles) {
                if (row.profiles.length >= 128) {
                    truncated = true;
                    break;
                }
                row.profiles.push({
                    key: key(profile),
                    label: clean(profile.label),
                    kind: profile.kind,
                    isDefault: !!profile.isDefault,
                    tag: clean(profile.tag?.id, 128),
                    continuous: !!profile.supportsContinuousRun
                });
            }
            budget -= Buffer.byteLength(JSON.stringify(row));
            if (budget < 0) {
                truncated = true;
                break;
            }
            rows.push(row);
            shown.set(row.key, record);
            for (const profile of profiles)
                if (row.profiles.some(p => p.key === key(profile))) shown.set(key(profile), profile);
            // Bound traversal without allocating an array of all descendants.
            const stack = [{ iterator: controller.items[Symbol.iterator]() }];
            while (stack.length) {
                const { iterator, parent } = stack.at(-1),
                    next = iterator.next();
                if (next.done) {
                    stack.pop();
                    continue;
                }
                if (remaining-- <= 0) {
                    truncated = true;
                    break;
                }
                const item = next.value[1];
                const entry = describe(item, parent, record);
                budget -= Buffer.byteLength(JSON.stringify(entry)) + 1;
                if (budget < 0) {
                    truncated = true;
                    break;
                }
                row.items.push(entry);
                shown.set(entry.key, item);
                if (item.children.size) {
                    if (stack.length >= 96) truncated = true;
                    else stack.push({ iterator: item.children[Symbol.iterator](), parent: entry.key });
                }
            }
        }
        send('snapshot', { controllers: rows, truncated });
    }
    async function resolve(record, item, refresh = false) {
        const { controller, owner } = record;
        const target = item ?? controller;
        if (resolving.has(target)) return;
        const token = new host.CancellationTokenSource();
        resolving.set(target, { controller, token });
        mark();
        try {
            await host.runAs(owner, () =>
                refresh && controller.refreshHandler
                    ? controller.refreshHandler(token.token)
                    : controller.resolveHandler?.(item)
            );
            if (!item && !token.token.isCancellationRequested) resolved.add(controller);
        } catch (e) {
            if (!token.token.isCancellationRequested) error(e, controller);
        } finally {
            resolving.delete(target);
            token.dispose();
            mark();
        }
    }
    function initRoot(record) {
        if (!record || !watching || dead) return;
        const controller = record.controller;
        if (controller.resolveHandler && !resolved.has(controller)) return resolve(record);
    }
    function requireController(id) {
        const record = shown.get(id);
        if (!record?.controller || controllers.get(record.controller.id) !== record)
            throw new Error('The selected test controller is no longer available.');
        return record;
    }
    function requireItem(record, id) {
        const item = shown.get(id);
        if (!item || records.get(item)?.controller !== record.controller) throw new Error('Unknown test item.');
        for (let child = item; child; child = child.parent) {
            const owner = child.parent?.children ?? record.controller.items;
            if (owner.get(child.id) !== child)
                throw new Error('The test selection has changed. Select the test again.');
        }
        return item;
    }
    async function control(request) {
        const { action } = request;
        if (dead || !host.supports('testing')) return;
        if (action === 'watch') {
            watching = request.visible === true;
            if (!watching) {
                shown.clear();
                output.clear();
                return;
            }
            const list = await discover();
            if (watching && !dead) {
                await Promise.all(list.map(initRoot));
                mark();
            }
            return;
        }
        if (!watching && action !== 'cancel') return;
        const record = request.controller === undefined ? undefined : requireController(request.controller);
        if (action === 'cancel') {
            for (const job of jobs) if (!record || job.controller === record.controller) job.source.cancel();
            for (const job of resolving.values())
                if (!record || job.controller === record.controller) job.token.cancel();
            mark();
            return;
        }
        if (action === 'refresh' || action === 'clear') {
            const list = record ? [record] : [...controllers.values()];
            if (action === 'refresh') await Promise.all(list.map(row => resolve(row, undefined, true)));
            else for (const row of list) row.controller.invalidateTestResults();
            mark();
            return;
        }
        if (!record) throw new Error('Select a test controller first.');
        if (action === 'resolve') {
            const item = requireItem(record, request.item);
            if (item.canResolveChildren) await resolve(record, item);
            return;
        }
        if (action !== 'run') throw new Error('Unknown testing action.');
        const profile = shown.get(request.profile);
        if (!profile || !record.profiles.has(profile))
            throw new Error('The selected test profile is no longer available.');
        const selection = request.items ?? (request.item === undefined ? undefined : [request.item]);
        if (selection !== undefined && (!Array.isArray(selection) || !selection.length || selection.length > 8192))
            throw new Error('Invalid test selection.');
        const items = selection && [...new Set(selection)].map(id => requireItem(record, id));
        if (profile.tag && items?.some(item => !item.tags?.some(tag => tag.id === profile.tag.id)))
            throw new Error('This profile does not apply to all selected tests.');
        if (request.continuous && !profile.supportsContinuousRun)
            throw new Error('Continuous testing is unavailable for this profile.');
        launch(record, items, profile, !!request.continuous, true);
    }
    function remove(controller) {
        output.delete(controller);
        for (const entry of resolving.values()) if (entry.controller === controller) entry.token.cancel();
        mark();
    }
    function dispose() {
        dead = true;
        clearTimeout(timer);
        for (const entry of resolving.values()) entry.token.cancel();
        output.clear();
        shown.clear();
    }
    return {
        mark,
        observe,
        append,
        remove,
        dispose,
        error,
        receive: request => control(request).catch(e => error(e))
    };
};
