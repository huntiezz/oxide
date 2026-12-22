'use strict';
const path = require('node:path');
// Test discovery, per-item state, run profiles and detailed results are kept
// in the host session. This adapter does not persist test logs to disk.
function createTesting(host, window, builtins) {
    const { EventEmitter, CancellationTokenSource, changed } = host;
    const { TestRunRequest } = require('./extension-types.cjs');
    const controllers = new Map(),
        jobs = new Set(),
        sources = new WeakMap(),
        records = new WeakMap();
    const history = [];
    const native = require('./extension-test-bridge.cjs')(host, { controllers, jobs, records, discover, launch });
    function releaseJob(job) {
        if (!jobs.delete(job)) return;
        // A run handler can return before its background task ends. Keep the
        // cancellation token live until the last run using it has ended.
        if (![...jobs].some(next => next.source === job.source)) job.source.dispose();
        native.mark();
    }
    function itemCollection(controller, parent) {
        const items = new Map();
        function check(item) {
            if (records.get(item)?.controller !== controller)
                throw new Error('Cannot add a test from another controller');
            for (let ancestor = parent; ancestor; ancestor = ancestor.parent)
                if (ancestor === item) throw new Error('Cannot add a test inside itself');
        }
        const result = {
            get size() {
                return items.size;
            },
            forEach(callback, self) {
                for (const item of items.values()) callback.call(self, item, result);
            },
            get(id) {
                return items.get(id);
            },
            add(item) {
                check(item);
                const record = records.get(item);
                if (record.container === result) return;
                record.container?.delete(item.id);
                result.delete(item.id);
                items.set(item.id, item);
                record.container = result;
                record.parent = parent;
                native.mark();
            },
            replace(next) {
                for (const item of next) check(item);
                for (const id of items.keys()) result.delete(id);
                for (const item of next) result.add(item);
            },
            delete(id) {
                const item = items.get(id);
                if (!item) return;
                items.delete(id);
                const record = records.get(item);
                record.parent = record.container = undefined;
                native.mark();
            },
            [Symbol.iterator]() {
                return items.entries();
            }
        };
        return result;
    }
    function createTestController(id, label) {
        if (typeof id !== 'string' || !id || controllers.has(id))
            throw new TypeError('Expected a unique test controller identifier');
        const owner = host.owner(),
            profiles = new Set(),
            results = new Map();
        const controller = {
            id,
            label,
            createTestItem(id, label, uri) {
                if (typeof id !== 'string' || !id || id.includes('\0')) throw new TypeError('Invalid test id');
                const state = { controller };
                const item = {
                    id,
                    label,
                    uri,
                    tags: [],
                    busy: false,
                    canResolveChildren: false,
                    get parent() {
                        return state.parent;
                    }
                };
                item.children = itemCollection(controller, item);
                records.set(item, state);
                native.observe(
                    item,
                    'label',
                    'description',
                    'sortText',
                    'range',
                    'tags',
                    'busy',
                    'canResolveChildren',
                    'error'
                );
                return item;
            },
            createRunProfile(label, kind, runHandler, isDefault = false, tag, supportsContinuousRun = false) {
                if (typeof runHandler !== 'function') throw new TypeError('Expected a test run handler');
                const event = new EventEmitter();
                const profile = {
                    label,
                    kind,
                    runHandler,
                    tag,
                    supportsContinuousRun,
                    get isDefault() {
                        return isDefault;
                    },
                    set isDefault(value) {
                        if (value !== isDefault) {
                            isDefault = value;
                            event.fire(value);
                            native.mark();
                        }
                    },
                    onDidChangeDefault: event.event,
                    dispose() {
                        profiles.delete(profile);
                        event.dispose();
                        native.mark();
                    }
                };
                profiles.add(profile);
                native.observe(profile, 'label', 'tag', 'supportsContinuousRun');
                native.mark();
                return profile;
            },
            createTestRun(request, name, persist = true) {
                if (!controllers.has(id)) throw new Error('Test controller has been disposed');
                const source = sources.get(request) ?? new CancellationTokenSource();
                const dispose = new EventEmitter(),
                    states = new Map(),
                    coverage = [];
                let ended = false,
                    output = '';
                function state(item, status, messages = [], duration) {
                    if (ended) throw new Error('This test run has already ended');
                    if (records.get(item)?.controller !== controller)
                        throw new Error('Unexpected test controller');
                    const result = { status, messages: [].concat(messages), duration };
                    states.set(item, result);
                    results.set(item, result);
                    native.mark();
                }
                function release() {
                    releaseJob(job);
                    dispose.fire();
                    dispose.dispose();
                }
                const run = {
                    name,
                    token: source.token,
                    isPersisted: false,
                    onDidDispose: dispose.event,
                    enqueued: item => state(item, 'Queued'),
                    started: item => state(item, 'Running'),
                    passed: (item, duration) => state(item, 'Passed', [], duration),
                    skipped: item => state(item, 'Skipped'),
                    failed: (item, msg, duration) => state(item, 'Failed', msg, duration),
                    errored: (item, msg, duration) => state(item, 'Errored', msg, duration),
                    appendOutput(text, location, item) {
                        if (ended) throw new Error('This test run has already ended');
                        const label = item?.label ?? location?.uri?.path;
                        const line = (label ? label + ': ' : '') + text;
                        output = (output + line).slice(-65536);
                        native.append(controller, line);
                    },
                    addCoverage(file) {
                        if (ended) throw new Error('This test run has already ended');
                        coverage.push(file);
                    },
                    end() {
                        if (ended) return;
                        ended = true;
                        releaseJob(job);
                        for (const [item, result] of states) {
                            if (result.status === 'Queued' || result.status === 'Running') {
                                const next = { status: 'Skipped', messages: [] };
                                states.set(item, next);
                                if (results.get(item) === result) results.set(item, next);
                            }
                        }
                        const counts = new Map();
                        for (const r of states.values()) counts.set(r.status, (counts.get(r.status) || 0) + 1);
                        const summary = [...counts].map(([label, n]) => n + ' ' + label.toLowerCase()).join(', ');
                        host.message(
                            'info',
                            (name || controller.label) + ' · ' + (summary || 'No tests reported')
                        );
                        if (persist) {
                            history.unshift({
                                controller,
                                owner,
                                request,
                                run,
                                states,
                                coverage,
                                output,
                                release
                            });
                            if (history.length > 20) history.pop().release();
                        } else release();
                        changed();
                    }
                };
                const job = { controller, source, run };
                jobs.add(job);
                native.mark();
                changed();
                return run;
            },
            invalidateTestResults(items) {
                if (!items) results.clear();
                else {
                    function clear(item) {
                        results.delete(item);
                        item.children.forEach(clear);
                    }
                    for (const item of [].concat(items)) clear(item);
                }
                native.mark();
            },
            dispose() {
                if (controllers.get(id)?.controller !== controller) return;
                controllers.delete(id);
                native.remove(controller);
                for (const profile of profiles) profile.dispose();
                for (const job of jobs)
                    if (job.controller === controller) {
                        job.source.cancel();
                        job.run?.end();
                        jobs.delete(job);
                    }
                for (let i = history.length - 1; i >= 0; i--)
                    if (history[i].controller === controller) history.splice(i, 1)[0].release();
                changed();
            }
        };
        controller.items = itemCollection(controller);
        controllers.set(id, { controller, owner, profiles, results });
        native.observe(controller, 'label', 'resolveHandler', 'refreshHandler');
        native.mark();
        changed();
        return controller;
    }
    async function discover() {
        await host.activateFor('onTest');
        return [...controllers.values()];
    }
    async function chooseController() {
        const records = await discover();
        if (!records.length) return host.message('info', 'No enabled test controllers were found.');
        if (records.length === 1) return records[0];
        const rows = records.map(record => ({
            label: record.controller.label,
            description: record.owner,
            record
        }));
        return (await host.pick(rows, { title: 'Select Test Controller' }))?.record;
    }
    async function refresh() {
        for (const { controller: c, owner } of await discover()) {
            const source = new CancellationTokenSource();
            try {
                await host.runAs(owner, () =>
                    c.refreshHandler ? c.refreshHandler(source.token) : c.resolveHandler?.()
                );
            } finally {
                source.dispose();
            }
        }
    }
    async function runProfile(record, item) {
        const { controller, owner, profiles } = record;
        const rows = [...profiles]
            .filter(profile => !item || !profile.tag || item.tags.some(t => t.id === profile.tag.id))
            .sort((a, b) => Number(b.isDefault) - Number(a.isDefault))
            .map(profile => ({ label: profile.label, description: owner, profile }));
        if (!rows.length) return host.message('info', 'No matching test run profile.');
        rows.unshift({ label: 'Cancel' });
        const choice = await host.pick(rows, { title: 'Run ' + (item?.label || controller.label) + '?' });
        const profile = choice?.profile;
        if (!profile || !profiles.has(profile)) return;
        launch(record, item ? [item] : undefined, profile, false, false);
    }
    function launch(record, items, profile, continuous, fromPanel) {
        const { controller, owner } = record;
        const request = new TestRunRequest(items, undefined, profile, continuous);
        const source = new CancellationTokenSource(),
            job = { source, controller };
        sources.set(request, source);
        jobs.add(job);
        native.mark();
        changed();
        // Keep the command pipe available for a cancellation while the run is active.
        setImmediate(async () => {
            try {
                if (
                    !source.token.isCancellationRequested &&
                    record.profiles.has(profile) &&
                    controllers.get(controller.id) === record
                )
                    await host.runAs(owner, () => profile.runHandler(request, source.token));
            } catch (e) {
                if (!source.token.isCancellationRequested) {
                    if (fromPanel) native.error(e, controller);
                    else host.failure(e, 'Run Tests');
                }
            } finally {
                releaseJob(job);
                changed();
            }
        });
    }
    async function showTests() {
        const record = await chooseController();
        if (!record) return;
        const { owner, controller, results } = record;
        let parent;
        while (controllers.has(controller.id)) {
            const collection = parent?.children ?? controller.items;
            if (!collection.size && (!parent || parent.canResolveChildren))
                await host.runAs(owner, () => controller.resolveHandler?.(parent));
            const rows = [...collection].map(([, item]) => ({
                label: item.label,
                description: results.get(item)?.status ?? item.description ?? '',
                detail: item.error?.value ?? item.error ?? '',
                item
            }));
            rows.push({ label: parent ? 'Run Selected Tests' : 'Run All Tests', run: true });
            if (parent) rows.push({ label: 'Back', back: true });
            const chosen = await host.pick(rows, { title: parent?.label || controller.label });
            if (!chosen) return;
            if (chosen.back) {
                parent = parent.parent;
                continue;
            }
            if (chosen.run) return runProfile(record, parent);
            const item = chosen.item;
            if (item.children.size || item.canResolveChildren) {
                parent = item;
                continue;
            }
            if (item.uri) {
                const action = await host.pick(['Run Test', 'Go to Test'], { title: item.label });
                if (!action) return;
                if (action === 'Go to Test') return window.showTextDocument(item.uri, { selection: item.range });
            }
            return runProfile(record, item);
        }
    }
    async function showResults() {
        const last = history[0];
        if (!last) return host.message('info', 'No test results available.');
        const rows = [...last.states].map(([item, result]) => ({
            label: item.label,
            description: result.status + (result.duration === undefined ? '' : ' · ' + result.duration + ' ms'),
            detail: result.messages.map(m => m.message?.value ?? m.message).join('\n'),
            result,
            item
        }));
        for (const file of last.coverage) {
            const { covered, total } = file.statementCoverage;
            rows.push({
                label: path.basename(file.uri.path),
                description: covered + '/' + total + ' statements',
                file
            });
        }
        if (last.output)
            rows.push({
                label: 'Test Output',
                description: last.output.length + ' characters',
                output: last.output
            });
        const row = await host.pick(rows, { title: last.run.name || last.controller.label });
        if (!row) return;
        if (row.output) return host.message('info', row.output);
        if (row.file) {
            const profile = last.request.profile;
            if (!profile?.loadDetailedCoverage) return host.message('info', row.description);
            const source = new CancellationTokenSource();
            try {
                const entries = await host.runAs(last.owner, () =>
                    profile.loadDetailedCoverage(last.run, row.file, source.token)
                );
                const details = entries.map(d => ({
                    label: d.name || 'Line ' + ((d.location.start || d.location).line + 1),
                    description: d.executed ? 'Covered' : 'Not covered',
                    location: d.location
                }));
                const item = await host.pick(details, { title: row.label });
                if (item) {
                    const { Range } = require('./extension-types.cjs');
                    const selection = item.location.start
                        ? item.location
                        : new Range(item.location, item.location);
                    await window.showTextDocument(row.file.uri, { selection });
                }
            } finally {
                source.dispose();
            }
            return;
        }
        const text = row.result.messages
            .map(m => {
                const message = m.message?.value ?? m.message;
                return m.expectedOutput === undefined
                    ? message
                    : message + '\nExpected ' + m.expectedOutput + '\nActual ' + m.actualOutput;
            })
            .join('\n');
        return host.message('info', text || row.label + ' · ' + row.description);
    }
    builtins.set('oxide.testing.open', showTests);
    builtins.set('testing.refreshTests', refresh);
    builtins.set('testing.runAll', async () => {
        const record = await chooseController();
        if (record) await runProfile(record);
    });
    builtins.set('testing.cancelRun', () => {
        for (const job of jobs) job.source.cancel();
    });
    builtins.set('testing.showMostRecentOutput', showResults);
    function commands() {
        const result = [];
        if (controllers.size || [...host.registry.values()].some(e => e.events.has('onTest'))) {
            result.push(
                ['oxide.testing.open', 'Testing: Show Extension Tests'],
                ['testing.refreshTests', 'Testing: Refresh Extension Tests'],
                ['testing.runAll', 'Testing: Run Extension Tests']
            );
        }
        if (jobs.size) result.push(['testing.cancelRun', 'Testing: Cancel Extension Tests']);
        if (history.length)
            result.push(['testing.showMostRecentOutput', 'Testing: Show Latest Extension Results']);
        return result;
    }
    function dispose() {
        native.dispose();
        for (const { controller } of controllers.values()) controller.dispose();
    }
    return { api: { createTestController }, commands, dispose, receive: native.receive };
}
module.exports = createTesting;
