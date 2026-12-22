// Runtime-only, bounded output channels. Channel registration sends names,
// never content. Log text is transmitted only while its native view watches it.
'use strict';
const { formatWithOptions } = require('node:util');
const LIMIT = 131072;
const LEVELS = ['', 'trace', 'debug', 'info', 'warn', 'error'];
const wellFormed = value =>
    value.toWellFormed ? value.toWellFormed() : value.replace(/[\uD800-\uDFFF]/gu, '\uFFFD');
const clean = value =>
    wellFormed(
        String(value ?? '')
            .replace(/\p{Cc}/gu, ' ')
            .trim()
            .slice(0, 180)
    );

module.exports = ({ send, supports, owner, EventEmitter, message, changed, pick }, builtins) => {
    const channels = new Map(),
        handles = new WeakMap(),
        history = [];
    let next = 0,
        watching,
        started = false,
        logLevel = 3,
        listener,
        debug,
        consoleLog;
    const native = () => started && supports('output');
    function register(entry) {
        if (native())
            send('output', {
                id: entry.id,
                action: 'add',
                name: entry.name,
                extension: entry.extension,
                debug: entry.role === 'debug',
                log: entry.log,
                language: entry.language,
                level: entry.level,
                terminal: entry.role === 'terminal',
                writable: !!entry.terminal?.input
            });
    }
    // Avoid re-copying the entire history for every short append. A large
    // channel retains only a few dozen chunks between native snapshots.
    function retain(entry, text, replace) {
        if (replace) {
            entry.chunks.length = 0;
            entry.length = 0;
        }
        const tail = entry.chunks.length - 1;
        if (tail >= 0 && entry.chunks[tail].length + text.length <= 4096) entry.chunks[tail] += text;
        else if (text) entry.chunks.push(text);
        entry.length += text.length;
        while (entry.length > LIMIT) {
            const count = Math.min(entry.length - LIMIT, entry.chunks[0].length);
            if (count === entry.chunks[0].length) entry.chunks.shift();
            else entry.chunks[0] = entry.chunks[0].slice(count);
            entry.length -= count;
        }
    }
    const snapshot = entry => wellFormed(entry.chunks.join(''));
    function write(entry, replace, value) {
        if (!channels.has(entry.id)) return;
        const text = wellFormed(String(value).slice(-LIMIT));
        retain(entry, text, replace);
        if (entry !== watching) return;
        if (replace || text.length + entry.pending.length >= LIMIT) {
            entry.reset = true;
            entry.pending = '';
        } else if (!entry.reset) entry.pending += text;
        if (!entry.timer) entry.timer = setTimeout(() => flush(entry), 42).unref();
    }
    function dropPending(entry) {
        if (!entry) return;
        clearTimeout(entry.timer);
        entry.timer = undefined;
        entry.pending = '';
        entry.reset = false;
    }
    function flush(entry) {
        if (entry === watching) {
            send('output', {
                id: entry.id,
                action: entry.reset ? 'reset' : 'append',
                text: entry.reset ? snapshot(entry) : entry.pending
            });
        }
        dropPending(entry);
    }
    function watch(entry) {
        dropPending(watching);
        watching = entry;
        if (entry) {
            entry.reset = true;
            flush(entry);
        }
    }
    function level(entry, value) {
        if (entry.level === value) return;
        entry.level = value;
        entry.levelChanged.fire(value);
        if (native()) send('output', { action: 'level', id: entry.id, level: value });
    }
    function createChannel(name, options, role, terminal) {
        const label = clean(name);
        if (!label || typeof name !== 'string') throw new TypeError('Expected an output channel name');
        if (channels.size >= 256) throw new RangeError('Too many open output channels');
        const entry = {
            id: ++next,
            name: label,
            extension: clean(owner()),
            role,
            language: typeof options === 'string' ? clean(options) : 'log',
            log: options?.log === true,
            level: logLevel,
            levelChanged: new EventEmitter(),
            chunks: [],
            length: 0,
            pending: '',
            reset: false,
            timer: undefined,
            override: false,
            terminal
        };
        channels.set(entry.id, entry);
        const append = value => write(entry, false, value);
        const appendLine = value => append(String(value) + '\n');
        const channel = {
            name: label,
            append,
            appendLine,
            clear: () => write(entry, true, ''),
            replace: value => write(entry, true, value),
            get logLevel() {
                return entry.level;
            },
            onDidChangeLogLevel: entry.levelChanged.event,
            show(columnOrPreserveFocus, preserveFocus) {
                if (!channels.has(entry.id)) return;
                if (native())
                    send('output', {
                        action: 'show',
                        id: entry.id,
                        preserveFocus:
                            typeof columnOrPreserveFocus === 'boolean' ? columnOrPreserveFocus : !!preserveFocus
                    });
                else message('info', entry.name + '\n' + snapshot(entry).slice(-3500));
            },
            hide() {
                if (native() && channels.has(entry.id)) send('output', { action: 'hide', id: entry.id });
            },
            dispose() {
                if (!channels.delete(entry.id)) return;
                if (watching === entry) watch(undefined);
                if (native()) send('output', { action: 'remove', id: entry.id });
                entry.chunks.length = 0;
                entry.terminal = undefined;
                entry.levelChanged.dispose();
                changed();
            }
        };
        for (const [index, method] of LEVELS.entries()) {
            if (!index) continue;
            channel[method] = (...args) => {
                if (!entry.level || index < entry.level) return;
                const line = formatWithOptions(
                    { colors: false, depth: 3, maxStringLength: LIMIT, maxArrayLength: 100 },
                    ...args
                );
                appendLine(new Date().toISOString() + ' [' + method + '] ' + line);
            };
        }
        entry.channel = channel;
        handles.set(channel, entry);
        if (role === 'debug') consoleLog = channel;
        register(entry);
        if (started) changed();
        return channel;
    }
    function archive(channel) {
        if (!native()) return channel.dispose();
        const entry = handles.get(channel);
        if (!entry || !channels.has(entry.id) || history.includes(entry)) return;
        history.push(entry);
        while (history.length > 8) history.shift().channel.dispose();
    }
    async function choose() {
        const choices = [...channels.values()]
            .filter(entry => entry.role !== 'debug')
            .map(entry => ({ label: entry.name, description: entry.extension, entry }));
        if (choices.length === 0) return message('info', 'No extension output channels are open.');
        (await pick(choices, { title: 'Show Output Channel' }))?.entry.channel.show();
    }
    builtins.set('workbench.action.output.show', choose);
    builtins.set('workbench.action.output.clearOutput', () => watching?.channel.clear());
    async function evaluate(req) {
        const session = debug?.activeDebugSession;
        if (
            !session ||
            session.id !== req.session ||
            watching?.role !== 'debug' ||
            typeof req.expression !== 'string' ||
            req.expression.length > 65536 ||
            !req.expression.trim()
        )
            return;
        const frameId = debug.activeStackItem?.frameId;
        consoleLog.appendLine('> ' + req.expression);
        try {
            const response = await session.customRequest('evaluate', {
                context: 'repl',
                expression: req.expression,
                frameId
            });
            if (response?.result !== undefined) consoleLog.appendLine(response.result);
        } catch (error) {
            consoleLog.appendLine('Evaluation failed: ' + (error?.message || String(error)));
        }
    }
    async function receive(req) {
        if (!native()) return;
        const entry = channels.get(req.id);
        if (req.action === 'watch') return watch(entry);
        if (!entry || entry !== watching) return;
        if (req.action === 'clear') entry.channel.clear();
        if (
            req.action === 'level' &&
            entry.log &&
            (req.level === null || (Number.isInteger(req.level) && req.level >= 0 && req.level < LEVELS.length))
        ) {
            entry.override = req.level !== null;
            level(entry, req.level ?? logLevel);
        }
        if (req.action === 'evaluate') return evaluate(req);
        if (entry.role === 'terminal' && entry.terminal) {
            if (
                req.action === 'terminalInput' &&
                typeof req.text === 'string' &&
                req.text.length <= 65536 &&
                !/[\p{Cc}]/u.test(req.text)
            ) {
                return entry.terminal.input?.(req.text);
            }
            if (
                req.action === 'terminalSize' &&
                [req.rows, req.columns].every(n => Number.isInteger(n) && n > 0 && n < 65536)
            ) {
                return entry.terminal.resize?.(Object.freeze({ columns: req.columns, rows: req.rows }));
            }
        }
    }
    return {
        create: (name, options) => createChannel(name, options),
        internal: (name, role, terminal) => createChannel(name, undefined, role, terminal),
        rename(channel, name) {
            const entry = handles.get(channel);
            if (!entry || !channels.has(entry.id) || !clean(name)) return;
            entry.name = clean(name);
            if (native()) send('output', { action: 'rename', id: entry.id, name: entry.name });
        },
        archive,
        receive,
        commands() {
            if (!native() || ![...channels.values()].some(e => e.role !== 'debug')) return [];
            return [['workbench.action.output.show', 'Output: Show Extension Output Channel']];
        },
        enable(env, service) {
            debug = service;
            logLevel = env.logLevel;
            for (const entry of channels.values()) level(entry, logLevel);
            started = true;
            for (const entry of channels.values()) register(entry);
            listener = env.onDidChangeLogLevel(value => {
                logLevel = value;
                for (const entry of channels.values()) if (!entry.override) level(entry, value);
            });
            if (native())
                service.onDidChangeActiveDebugSession(session => {
                    send('output', {
                        action: 'session',
                        session: session?.id || null,
                        name: clean(session?.name)
                    });
                });
        },
        dispose() {
            listener?.dispose();
            started = false;
            for (const entry of channels.values()) entry.channel.dispose();
            history.length = 0;
        }
    };
};
