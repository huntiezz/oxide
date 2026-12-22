// Debug Adapter Protocol support for approved in-process and local stdio
// adapters. The extension host never connects to a debug socket or named pipe.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const cp = require('node:child_process');
const { randomUUID } = require('node:crypto');
const {
    Uri,
    Position,
    Location,
    ProgressLocation,
    CommentThreadCollapsibleState,
    CommentThreadState,
    CommentMode,
    MarkdownString
} = require('./extension-types.cjs');

class Breakpoint {
    constructor(enabled = true, condition, hitCondition, logMessage) {
        Object.assign(this, { id: randomUUID(), enabled, condition, hitCondition, logMessage });
    }
}
class SourceBreakpoint extends Breakpoint {
    constructor(location, ...options) {
        super(...options);
        this.location = location;
    }
}
class FunctionBreakpoint extends Breakpoint {
    constructor(functionName, ...options) {
        super(...options);
        this.functionName = functionName;
    }
}
class DebugAdapterExecutable {
    constructor(command, args = [], options) {
        Object.assign(this, { command, args, options });
    }
}
class DebugAdapterServer {
    constructor(port, host) {
        Object.assign(this, { port, host });
    }
}
class DebugAdapterNamedPipeServer {
    constructor(path) {
        this.path = path;
    }
}
class DebugAdapterInlineImplementation {
    constructor(implementation) {
        this.implementation = implementation;
    }
}
class DebugThread {
    constructor(session, threadId) {
        Object.assign(this, { session, threadId });
    }
}
class DebugStackFrame extends DebugThread {
    constructor(session, threadId, frameId) {
        super(session, threadId);
        this.frameId = frameId;
    }
}
const types = {
    Breakpoint,
    SourceBreakpoint,
    FunctionBreakpoint,
    DebugAdapterExecutable,
    DebugAdapterServer,
    DebugAdapterNamedPipeServer,
    DebugAdapterInlineImplementation,
    DebugThread,
    DebugStackFrame
};
const isInside = (base, target) => {
    const rel = path.relative(base, target);
    return !path.isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + path.sep);
};
const maxBody = 16 * 1024 * 1024;
function stdioAdapter(host, command, args, cwd, onExit) {
    // All process parameters are immutable copies of the approved values.
    const emitter = new host.EventEmitter();
    const child = cp.spawn(command, args, {
        cwd,
        windowsHide: true,
        shell: false,
        stdio: ['pipe', 'pipe', 'pipe']
    });
    child.stderr.resume(); // Adapter stderr can contain secrets. Never forward it.
    let closed = false,
        buffer = Buffer.alloc(0),
        expected;
    function close(code, signal, error) {
        if (closed) return;
        closed = true;
        emitter.dispose();
        child.stdin.destroy();
        if (child.exitCode == null && child.signalCode == null) child.kill();
        onExit(code ?? undefined, signal ?? undefined, error);
    }
    child.on('error', () => close(undefined, undefined, new Error('Debug adapter failed to start')));
    child.once('close', (code, signal) => close(code, signal));
    child.stdin.on('error', () => close());
    child.stdout.on('data', data => {
        if (closed) return;
        try {
            buffer = Buffer.concat([buffer, data]);
            while (!closed) {
                if (expected === undefined) {
                    const end = buffer.indexOf('\r\n\r\n');
                    if (end === -1 && buffer.length < 8192) break;
                    if (end < 0 || end > 8192) throw new Error();
                    const headers = buffer.subarray(0, end).toString('ascii');
                    const length = /^Content-Length:\s*(\d+)\s*$/im.exec(headers);
                    if (!length || +length[1] > maxBody) throw new Error();
                    expected = +length[1];
                    buffer = buffer.subarray(end + 4);
                }
                if (buffer.length < expected) break;
                const body = JSON.parse(buffer.subarray(0, expected).toString('utf8'));
                buffer = buffer.subarray(expected);
                expected = undefined;
                emitter.fire(body);
            }
        } catch {
            close(undefined, undefined, new Error('Invalid debug adapter message'));
        }
    });
    return {
        onDidSendMessage: emitter.event,
        handleMessage(message) {
            if (closed) throw new Error('Debug adapter is closed');
            const body = Buffer.from(JSON.stringify(message));
            if (body.length > maxBody || child.stdin.writableLength > maxBody)
                throw new Error('Debug message is too large');
            child.stdin.write('Content-Length: ' + body.length + '\r\n\r\n');
            child.stdin.write(body);
        },
        dispose() {
            close();
        }
    };
}
function createDebug(host, window, workspace, builtins, parseSettings) {
    const { EventEmitter, CancellationTokenSource, Disposable } = host;
    const providers = new Map(),
        descriptors = new Map(),
        trackers = new Map(),
        sessions = new Map(),
        starting = new Set();
    const breakpoints = new Map(),
        events = {},
        palette = new Map();
    let active, stack;
    const consoleOutput = host.output.internal('Debug Console', 'debug');
    const debug = {
        get activeDebugSession() {
            return active?.session;
        },
        get activeStackItem() {
            return stack;
        },
        get breakpoints() {
            return [...breakpoints.values()];
        },
        activeDebugConsole: { append: consoleOutput.append, appendLine: consoleOutput.appendLine },
        registerDebugConfigurationProvider: (type, p, triggerKind = 1) =>
            register(providers, type, p, triggerKind),
        registerDebugAdapterDescriptorFactory: (type, p) => register(descriptors, type, p),
        registerDebugAdapterTrackerFactory: (type, p) => register(trackers, type, p),
        startDebugging,
        stopDebugging,
        addBreakpoints,
        removeBreakpoints,
        asDebugSourceUri
    };
    for (const name of [
        'ChangeActiveDebugSession',
        'StartDebugSession',
        'ReceiveDebugSessionCustomEvent',
        'TerminateDebugSession',
        'ChangeBreakpoints',
        'ChangeActiveStackItem'
    ]) {
        const emitter = (events[name] = new EventEmitter());
        debug['onDid' + name] = emitter.event;
    }
    function register(table, type, provider, kind) {
        if (!type || !provider) throw new TypeError('Expected a debug provider');
        if (table === descriptors && table.has(type)) throw new Error('Duplicate debug adapter: ' + type);
        const record = { owner: host.owner(), provider: host.ownedProvider(provider), kind };
        if (!table.has(type)) table.set(type, new Set());
        table.get(type).add(record);
        host.changed();
        return new Disposable(() => {
            const records = table.get(type);
            records.delete(record);
            if (!records.size) table.delete(type);
            host.changed();
        });
    }
    function matching(table, type) {
        return [...(table.get(type) || []), ...(table.get('*') || [])];
    }
    function setActive(record) {
        if (active === record) return;
        active = record;
        events.ChangeActiveDebugSession.fire(active?.session);
        setStack(undefined);
        host.changed();
    }
    function setStack(value) {
        if (stack === value) return;
        stack = value;
        events.ChangeActiveStackItem.fire(stack);
        host.changed();
    }
    function asDebugSourceUri(source, session = active?.session) {
        if (source.sourceReference > 0) {
            if (!session) throw new Error('No matching debug session');
            return Uri.from({
                scheme: 'debug',
                path: '/' + (source.name || path.basename(source.path || 'source')),
                query: 'session=' + session.id + '&ref=' + source.sourceReference
            });
        }
        if (!source.path) throw new Error('The debug source has no local path or source reference');
        return Uri.file(source.path);
    }
    function changeBreakpoints(added, removed) {
        if (!added.length && !removed.length) return;
        events.ChangeBreakpoints.fire({ added, removed, changed: [] });
        for (const record of sessions.values()) {
            if (record.initialized) syncBreakpoints(record).catch(e => host.failure(e, 'Update Breakpoints'));
        }
    }
    function addBreakpoints(list) {
        const added = [];
        for (const item of list) {
            if (!(item instanceof SourceBreakpoint || item instanceof FunctionBreakpoint))
                throw new TypeError('Invalid breakpoint');
            if (!breakpoints.has(item.id)) {
                breakpoints.set(item.id, item);
                added.push(item);
            }
        }
        changeBreakpoints(added, []);
    }
    function removeBreakpoints(list) {
        const removed = [];
        for (const item of list) if (breakpoints.delete(item.id)) removed.push(item);
        changeBreakpoints([], removed);
    }
    async function syncBreakpoints(record) {
        const groups = new Map(),
            functions = [];
        const attrs = b => ({ condition: b.condition, hitCondition: b.hitCondition, logMessage: b.logMessage });
        for (const b of breakpoints.values()) {
            if (!b.enabled) continue;
            if (b instanceof FunctionBreakpoint) {
                functions.push(b);
                continue;
            }
            const file = b.location.uri.fsPath;
            if (!groups.has(file)) groups.set(file, []);
            groups.get(file).push(b);
        }
        const updated = new Map();
        const apply = (items, body) =>
            items.forEach((b, i) => {
                if (body?.breakpoints?.[i]) updated.set(b.id, body.breakpoints[i]);
            });
        for (const file of new Set([...groups.keys(), ...record.files])) {
            const items = groups.get(file) || [];
            const body = await record.rpc('setBreakpoints', {
                source: { path: file, name: path.basename(file) },
                breakpoints: items.map(b => ({
                    ...attrs(b),
                    line: b.location.range.start.line + 1,
                    column: b.location.range.start.character + 1
                }))
            });
            apply(items, body);
        }
        record.files = [...groups.keys()];
        if (record.capabilities?.supportsFunctionBreakpoints && (functions.length || record.functions)) {
            const body = await record.rpc('setFunctionBreakpoints', {
                breakpoints: functions.map(b => ({ ...attrs(b), name: b.functionName }))
            });
            record.functions = functions.length;
            apply(functions, body);
        }
        record.protocolBreakpoints = updated;
    }
    function createSession(folder, config, parent) {
        const record = {
            pending: new Map(),
            protocolBreakpoints: new Map(),
            files: [],
            trackers: [],
            sequence: 0
        };
        const session = (record.session = {
            id: randomUUID(),
            type: config.type,
            name: config.name,
            configuration: config,
            workspaceFolder: folder,
            parentSession: parent,
            customRequest: (command, args) => record.rpc(command, args),
            async getDebugProtocolBreakpoint(b) {
                return record.protocolBreakpoints.get(b.id);
            }
        });
        record.track = (method, ...args) => {
            for (const tracker of record.trackers) {
                try {
                    tracker?.[method]?.(...args);
                } catch (e) {
                    host.failure(e, 'Debug Tracker');
                }
            }
        };
        record.rpc = (command, args = {}, timeout = 15000) =>
            new Promise((resolve, reject) => {
                if (record.closed || !record.adapter) return reject(new Error('Debug adapter unavailable'));
                const seq = ++record.sequence,
                    msg = { type: 'request', command, arguments: args, seq };
                const complete = (error, value) => {
                    clearTimeout(timer);
                    record.pending.delete(seq);
                    if (error) reject(error);
                    else resolve(value);
                };
                const timer = setTimeout(
                    () => complete(new Error('Debug request timed out: ' + command)),
                    timeout
                ).unref();
                record.pending.set(seq, complete);
                record.track('onWillReceiveMessage', msg);
                try {
                    Promise.resolve(record.adapter.handleMessage(msg)).catch(complete);
                } catch (e) {
                    complete(e);
                }
            });
        record.receive = message => {
            if (record.closed) return;
            record.track('onDidSendMessage', message);
            if (message.type === 'response') {
                const complete = record.pending.get(message.request_seq);
                if (complete)
                    complete(
                        message.success ? undefined : new Error(message.message || 'Debug request failed'),
                        message.body
                    );
            } else if (message.type === 'request') {
                // In particular, never honor a reverse runInTerminal request.
                const error = {
                    type: 'response',
                    request_seq: message.seq,
                    seq: ++record.sequence,
                    command: message.command,
                    success: false,
                    message: 'Unsupported reverse request'
                };
                record.adapter.handleMessage(error);
            } else if (message.type === 'event') {
                const body = message.body || {};
                switch (message.event) {
                    case 'initialized':
                        record.canConfigure = true;
                        if (record.initializationComplete) record.configure();
                        break;
                    case 'output':
                        if (body.output) consoleOutput.append(body.output);
                        break;
                    case 'terminated':
                    case 'exited':
                        finish(record, body.exitCode);
                        break;
                    case 'stopped':
                        setActive(record);
                        setStack(new DebugThread(session, body.threadId));
                        break;
                    case 'continued':
                        if (record === active) setStack(undefined);
                        break;
                    case 'breakpoint': {
                        const changed = [];
                        for (const [id, b] of record.protocolBreakpoints)
                            if (b.id === body.breakpoint?.id) {
                                record.protocolBreakpoints.set(id, body.breakpoint);
                                if (breakpoints.has(id)) changed.push(breakpoints.get(id));
                            }
                        if (changed.length) events.ChangeBreakpoints.fire({ added: [], removed: [], changed });
                        break;
                    }
                    default:
                        events.ReceiveDebugSessionCustomEvent.fire({ session, event: message.event, body });
                }
            }
        };
        record.configure = () => {
            if (!record.configuration)
                record.configuration = (async () => {
                    await syncBreakpoints(record);
                    if (record.capabilities?.supportsConfigurationDoneRequest)
                        await record.rpc('configurationDone');
                    record.initialized = true;
                })();
            record.configuration.catch(e => {
                if (!record.closed) host.failure(e, 'Configure Debug Adapter');
            });
            return record.configuration;
        };
        return record;
    }
    function finish(record, code, signal, error) {
        if (record.closed) return;
        record.closed = true;
        const live = sessions.delete(record.session.id);
        if (error) record.track('onError', error);
        if (!record.stopping) record.track('onWillStopSession');
        record.listener?.dispose();
        for (const complete of record.pending.values()) complete(new Error('Debug adapter exited'));
        record.adapter?.dispose();
        record.track('onExit', code, signal);
        if (record === active) setActive([...sessions.values()].at(-1));
        if (live) events.TerminateDebugSession.fire(record.session);
    }
    function declarations() {
        const entries = [];
        for (const ext of host.registry.values())
            for (const d of ext.packageJSON.contributes?.debuggers || [])
                if (d.type) entries.push({ extension: ext, debugger: d });
        return entries;
    }
    function executableFor(declaration) {
        if (!declaration) return;
        const { extension, debugger: value } = declaration;
        const platform = { win32: 'windows', linux: 'linux', darwin: 'osx' }[process.platform];
        const d = { ...value, ...value[platform] };
        if (!d.program) return;
        const program = path.resolve(extension.extensionPath, d.program);
        if (!isInside(extension.extensionPath, program))
            throw new Error('Debugger entry point is outside its extension');
        if (!d.runtime) return new DebugAdapterExecutable(program, d.args);
        const command = d.runtime === 'node' ? process.execPath : d.runtime;
        return new DebugAdapterExecutable(command, [...(d.runtimeArgs || []), program, ...(d.args || [])]);
    }
    function launchConfigurations(root = host.root) {
        try {
            const file = fs.realpathSync(path.join(root, '.vscode', 'launch.json'));
            if (!isInside(fs.realpathSync(root), file) || fs.statSync(file).size > 1024 * 1024) return [];
            const data = parseSettings(fs.readFileSync(file, 'utf8'));
            return Array.isArray(data.configurations) ? data.configurations : [];
        } catch (e) {
            if (e.code === 'ENOENT') return [];
            throw e;
        }
    }
    function substitute(value, root) {
        const doc = window.activeTextEditor?.document;
        const file = doc?.uri.scheme === 'file' ? doc.fileName : undefined;
        const vars = {
            workspaceFolder: root,
            workspaceFolderBasename: path.basename(root),
            file,
            fileBasename: file && path.basename(file),
            fileDirname: file && path.dirname(file),
            relativeFile: file && path.relative(root, file),
            pathSeparator: path.sep
        };
        if (typeof value === 'string')
            return value.replace(/\$\{([^}]+)\}/g, (original, name) =>
                Object.hasOwn(vars, name) && vars[name] ? vars[name] : original
            );
        if (Array.isArray(value)) return value.map(v => substitute(v, root));
        if (value && typeof value === 'object')
            return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, substitute(v, root)]));
        return value;
    }
    async function startDebugging(folder, nameOrConfig, options = {}) {
        if (!host.supports('taskApproval')) throw new Error('This workbench cannot confirm debug sessions');
        if (folder && !host.folders.some(f => f.uri.toString() === folder.uri?.toString()))
            throw new Error('Unknown workspace folder');
        const root = folder?.uri.fsPath ?? host.root;
        let config =
            typeof nameOrConfig === 'string'
                ? launchConfigurations(root).find(item => item.name === nameOrConfig)
                : nameOrConfig;
        if (!config?.type) throw new Error('No matching launch configuration');
        config = structuredClone(config);
        if (options.noDebug) config.noDebug = true;
        await host.activateFor(
            'onDebug',
            'onDebugResolve:' + config.type,
            'onDebugAdapterProtocolTracker:' + config.type
        );
        const source = new CancellationTokenSource();
        try {
            for (const method of [
                'resolveDebugConfiguration',
                'resolveDebugConfigurationWithSubstitutedVariables'
            ]) {
                if (method.endsWith('Variables')) config = substitute(config, root);
                for (const { provider } of matching(providers, config.type)) {
                    if (!provider[method]) continue;
                    config = await provider[method](folder, config, source.token);
                    if (!config) return false;
                }
            }
        } finally {
            source.dispose();
        }
        if (!['launch', 'attach'].includes(config.request)) throw new Error('Expected launch or attach');
        if (config.preLaunchTask || config.postDebugTask)
            throw new Error('Debug tasks must be run independently in the native workbench');
        const def = declarations().find(d => d.debugger.type === config.type);
        const factory = matching(descriptors, config.type)[0];
        const owner = factory?.owner || def?.extension.id;
        if (!owner) throw new Error('No enabled debug adapter for ' + config.type);
        // Review the resolved launch configuration before calling a factory.
        const configuration = JSON.stringify(config);
        if (
            !(await host.request('taskApproval', {
                extension: owner,
                name: 'Review Debug Configuration',
                mode: 'custom',
                program: config.type + ' · ' + config.request,
                args: [configuration],
                cwd: root
            }))
        )
            return false;
        const record = createSession(
            folder,
            JSON.parse(configuration),
            options.parentSession ?? (options.id ? options : undefined)
        );
        starting.add(record);
        const session = record.session;
        try {
            const executable = executableFor(def);
            const adapter = factory
                ? await factory.provider.createDebugAdapterDescriptor(session, executable)
                : executable;
            if (record.closed) {
                adapter?.implementation?.dispose?.();
                return false;
            }
            if (adapter instanceof DebugAdapterInlineImplementation) {
                record.adapter = adapter.implementation;
            } else if (adapter instanceof DebugAdapterExecutable) {
                if (adapter.options?.env && Object.keys(adapter.options.env).length)
                    throw new Error('Debug adapter environment overrides are unavailable');
                const program = adapter.command,
                    args = adapter.args.slice();
                if (typeof program !== 'string' || !program || !args.every(v => typeof v === 'string'))
                    throw new Error('Invalid debug adapter arguments');
                const cwd = fs.realpathSync(path.resolve(root, adapter.options?.cwd ?? '.'));
                if (
                    !(await host.request('taskApproval', {
                        extension: owner,
                        name: 'Start Local Debug Adapter',
                        mode: 'process',
                        program,
                        args,
                        cwd
                    }))
                )
                    return false;
                if (record.closed) return false;
                record.adapter = stdioAdapter(host, program, args, cwd, (...args) => finish(record, ...args));
            } else throw new Error('Only inline and approved local stdio debug adapters are supported');
            for (const { provider } of matching(trackers, session.type)) {
                const tracker = await provider.createDebugAdapterTracker(session);
                if (tracker) record.trackers.push(tracker);
            }
            record.listener = record.adapter.onDidSendMessage(record.receive);
            record.track('onWillStartSession');
            record.capabilities = await record.rpc('initialize', {
                clientID: 'oxide',
                clientName: 'Oxide',
                adapterID: session.type,
                locale: 'en',
                pathFormat: 'path',
                linesStartAt1: true,
                columnsStartAt1: true,
                supportsVariableType: true,
                supportsVariablePaging: true,
                supportsRunInTerminalRequest: false,
                supportsStartDebuggingRequest: false
            });
            record.initializationComplete = true;
            const launched = record.rpc(config.request, JSON.parse(configuration));
            if (record.canConfigure) record.configure();
            await launched;
            if (record.configuration) await record.configuration;
            if (record.closed) return false;
            sessions.set(session.id, record);
            setActive(record);
            events.StartDebugSession.fire(session);
            return true;
        } catch (e) {
            finish(record, undefined, undefined, e);
            throw e;
        } finally {
            starting.delete(record);
        }
    }
    async function stopDebugging(session) {
        const records = session ? [sessions.get(session.id)] : [...sessions.values()];
        for (const record of records) {
            if (!record || record.closed || record.stopping) continue;
            record.stopping = true;
            record.track('onWillStopSession');
            try {
                await record.rpc('disconnect', { restart: false }, 2000);
            } catch (e) {
                if (!record.closed) host.failure(e, 'Disconnect Debug Adapter');
            } finally {
                finish(record);
            }
        }
    }

    async function chooseLaunch() {
        await host.activateFor('onDebug', 'onDebugInitialConfigurations', 'onDebugDynamicConfigurations');
        const choices = launchConfigurations(),
            source = new CancellationTokenSource();
        try {
            for (const set of providers.values())
                for (const { provider } of set) {
                    const dynamic = await provider.provideDebugConfigurations?.(host.folder, source.token);
                    if (dynamic) choices.push(...dynamic);
                }
        } finally {
            source.dispose();
        }
        if (!choices.length) return host.message('info', 'No launch configurations found.');
        const rows = choices.map(config => ({
            label: config.name || config.type,
            description: config.type,
            config
        }));
        const row = await host.pick(rows, { title: 'Select Debug Configuration' });
        if (row) return startDebugging(host.folder, row.config);
    }
    function toggleBreakpoint() {
        const editor = window.activeTextEditor;
        if (!editor) throw new Error('No active document');
        const uri = editor.document.uri,
            line = editor.selection.active.line;
        const matching = debug.breakpoints.filter(
            b => b.location?.uri.toString() === uri.toString() && b.location.range.start.line === line
        );
        if (matching.length) removeBreakpoints(matching);
        else addBreakpoints([new SourceBreakpoint(new Location(uri, new Position(line, 0)))]);
        host.message('info', 'Breakpoint ' + (matching.length ? 'removed' : 'set') + ' on line ' + (line + 1));
    }
    async function frames() {
        const record = active;
        if (!record) return;
        const id = stack?.threadId ?? (await record.rpc('threads'))?.threads?.[0]?.id;
        if (id === undefined) return;
        const result = await record.rpc('stackTrace', { threadId: id, startFrame: 0, levels: 100 });
        const rows = result.stackFrames.map(frame => ({
            label: frame.name,
            description: frame.source?.name ?? '',
            detail: 'Line ' + frame.line,
            frame
        }));
        const choice = await host.pick(rows, { title: 'Debug Call Stack' });
        if (!choice || active !== record) return;
        const frame = choice.frame;
        setStack(new DebugStackFrame(record.session, id, frame.id));
        if (frame.source) {
            const uri = asDebugSourceUri(frame.source);
            const location = new Location(
                uri,
                new Position(Math.max(0, frame.line - 1), Math.max(0, frame.column - 1))
            );
            await window.showTextDocument(uri, { selection: location.range });
        }
    }
    async function variables() {
        const record = active;
        if (!record || stack?.frameId === undefined)
            return host.message('info', 'Select a debug stack frame first.');
        let rows = (await record.rpc('scopes', { frameId: stack.frameId })).scopes;
        while (active === record && rows?.length) {
            const values = rows.map(item => ({
                label: item.name,
                description: item.type || '',
                detail: String(item.value ?? '').slice(0, 2048),
                item
            }));
            const choice = await host.pick(values, { title: 'Debug Variables' });
            if (!choice || active !== record) return;
            if (!choice.item.variablesReference) return host.message('info', choice.detail);
            const result = await record.rpc('variables', {
                variablesReference: choice.item.variablesReference,
                start: 0,
                count: 200
            });
            rows = result.variables;
        }
    }
    for (const [command, method] of Object.entries({
        continue: 'continue',
        pause: 'pause',
        stepOver: 'next',
        stepInto: 'stepIn',
        stepOut: 'stepOut'
    }))
        builtins.set('workbench.action.debug.' + command, async () => {
            const record = active;
            if (!record) return;
            const threadId = stack?.threadId ?? (await record.rpc('threads'))?.threads?.[0]?.id;
            if (threadId !== undefined) await record.rpc(method, { threadId });
        });
    builtins.set('workbench.action.debug.start', chooseLaunch);
    builtins.set('workbench.action.debug.stop', () => stopDebugging(active?.session));
    builtins.set('workbench.action.debug.toggleRepl', () => consoleOutput.show());
    builtins.set('editor.debug.action.toggleBreakpoint', toggleBreakpoint);
    builtins.set('oxide.debug.stack', frames);
    builtins.set('oxide.debug.variables', variables);
    function enable() {
        for (const { extension, debugger: d } of declarations()) {
            extension.events.add('onDebugResolve:' + d.type);
            extension.events.add('onDebugInitialConfigurations');
        }
        workspace.registerTextDocumentContentProvider('debug', {
            async provideTextDocumentContent(uri) {
                const params = new URLSearchParams(uri.query);
                const record = sessions.get(params.get('session'));
                if (!record) throw new Error('Debug session has ended');
                const result = await record.rpc('source', { sourceReference: Number(params.get('ref')) });
                return result.content;
            }
        });
    }
    function commands() {
        palette.clear();
        if (descriptors.size || providers.size || declarations().length) {
            palette.set('workbench.action.debug.start', 'Debug: Start Extension Adapter');
            palette.set('editor.debug.action.toggleBreakpoint', 'Debug: Toggle Extension Breakpoint');
        }
        if (active) {
            palette.set('workbench.action.debug.stop', 'Debug: Stop Extension Adapter');
            palette.set('workbench.action.debug.toggleRepl', 'Debug: Show Adapter Output');
            palette.set('oxide.debug.stack', 'Debug: Show Call Stack');
            palette.set('oxide.debug.variables', 'Debug: Show Variables');
            for (const [id, label] of Object.entries({
                continue: 'Continue',
                pause: 'Pause',
                stepOver: 'Step Over',
                stepInto: 'Step Into',
                stepOut: 'Step Out'
            }))
                palette.set('workbench.action.debug.' + id, 'Debug: ' + label);
        }
        return palette;
    }
    function dispose() {
        for (const record of [...sessions.values(), ...starting]) finish(record);
        consoleOutput.dispose();
    }
    return { debug, commands, enable, dispose };
}

// Source control resource groups share the same picker and commands as other
// extension views. A commit action is dispatched only after an explicit pick.
function createScm(host, window, workspace, builtins) {
    const sources = new Set();
    function inputBox() {
        return { value: '', placeholder: '', enabled: true, visible: true };
    }
    const fallback = inputBox();
    function createSourceControl(id, label, rootUri) {
        const groups = new Map();
        const source = {
            id,
            label,
            rootUri,
            inputBox: inputBox(),
            createResourceGroup(id, label) {
                if (groups.has(id)) throw new Error('Duplicate resource group: ' + id);
                const group = {
                    id,
                    label,
                    resourceStates: [],
                    dispose() {
                        if (groups.get(id) === group) groups.delete(id);
                    }
                };
                groups.set(id, group);
                return group;
            },
            dispose() {
                sources.delete(entry);
                groups.clear();
                host.changed();
            }
        };
        const entry = { source, groups, owner: host.owner() };
        sources.add(entry);
        host.changed();
        return source;
    }
    const invoke = command => host.invoke(command.command, ...(command.arguments || []));
    async function show() {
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
            return [...sources][0]?.source.inputBox ?? fallback;
        }
    };
    return {
        scm,
        commands: () => (sources.size ? [['oxide.scm.open', 'Source Control: Open Extension Changes']] : [])
    };
}
// Preserve the controller's original comment and thread objects when dispatching
// menu actions. Only labels, descriptions and plain text cross the picker pipe.
function createComments(host, window, workspace, builtins) {
    const controllers = new Set();
    const body = c => String(c?.body?.value ?? c?.body ?? '');
    function createCommentController(id, label) {
        const owner = host.owner(),
            threads = new Set();
        if ([...controllers].some(c => c.owner === owner && c.controller.id === id))
            throw new Error('Duplicate comment controller: ' + id);
        const controller = {
            id,
            label,
            createCommentThread(uri, range, comments) {
                if (!controllers.has(entry)) throw new Error('Comment controller disposed');
                if (!uri?.scheme || !Array.isArray(comments))
                    throw new TypeError('Expected URI and comment array');
                const thread = {
                    uri,
                    range,
                    comments,
                    canReply: true,
                    collapsibleState: CommentThreadCollapsibleState.Collapsed,
                    dispose() {
                        threads.delete(thread);
                    }
                };
                threads.add(thread);
                return thread;
            },
            dispose() {
                threads.clear();
                controllers.delete(entry);
                host.changed();
            }
        };
        const entry = { controller, threads, owner };
        controllers.add(entry);
        host.changed();
        return controller;
    }
    function actions(entry, locations, thread, comment, text) {
        const manifest = host.registry.get(entry.owner)?.packageJSON.contributes;
        const commands = [].concat(manifest?.commands || []);
        const local = {
            commentController: entry.controller.id,
            commentThread: thread.contextValue,
            comment: comment?.contextValue,
            commentThreadIsEmpty: thread.comments.length === 0,
            commentIsEmpty: !text,
            commentFocused: true,
            commentWidgetVisible: true,
            commentingEnabled: true,
            resourceScheme: thread.uri.scheme,
            resource: thread.uri.toString()
        };
        const rows = [];
        for (const location of locations) {
            for (const menu of manifest?.menus?.[location] || []) {
                const command = commands.find(c => c.command === menu.command);
                if (
                    !command ||
                    rows.some(r => r.id === menu.command) ||
                    !host.visibleClause(menu.when, local) ||
                    !host.visibleClause(command.enablement, local)
                )
                    continue;
                rows.push({ label: command.title?.value || command.title || command.command, id: menu.command });
            }
        }
        return rows;
    }
    const submitMenus = ['comments/commentThread/context', 'comments/commentThread/additionalActions'];
    async function reply(entry, thread) {
        const { controller, threads } = entry;
        if (!thread.canReply || !threads.has(thread)) return;
        const text = await host.input({
            title: controller.options?.prompt || 'Add Comment',
            placeHolder: controller.options?.placeHolder || 'Write a reply'
        });
        if (!text?.trim() || !threads.has(thread)) return;
        const rows = actions(entry, submitMenus, thread, undefined, text);
        if (!rows.length) return host.message('warn', 'No comment submission command is available.');
        const chosen = await host.pick(rows, { title: 'Submit Comment' });
        if (chosen && threads.has(thread) && thread.canReply) return host.invoke(chosen.id, { thread, text });
    }
    async function add() {
        const editor = window.activeTextEditor;
        if (!editor) return;
        const { document, selection } = editor;
        const token = new host.CancellationTokenSource();
        const rows = [];
        try {
            for (const entry of controllers) {
                const provider = entry.controller.commentingRangeProvider;
                if (!provider) continue;
                const result = await host.runAs(entry.owner, () =>
                    provider.provideCommentingRanges(document, token.token)
                );
                const ranges = Array.isArray(result) ? result : result?.ranges;
                if (ranges?.some(r => r.start.line <= selection.start.line && r.end.line >= selection.end.line))
                    rows.push({
                        label: entry.controller.label,
                        description: 'Selection',
                        entry,
                        range: selection
                    });
                if (result?.enableFileComments)
                    rows.push({ label: entry.controller.label, description: 'File', entry });
            }
        } finally {
            token.dispose();
        }
        if (!rows.length) return host.message('info', 'No comments are available at this selection.');
        const row = rows.length === 1 ? rows[0] : await host.pick(rows, { title: 'Add Comment' });
        if (!row || !controllers.has(row.entry) || window.activeTextEditor !== editor) return;
        const thread = row.entry.controller.createCommentThread(document.uri, row.range, []);
        thread.collapsibleState = CommentThreadCollapsibleState.Expanded;
        try {
            return await reply(row.entry, thread);
        } finally {
            if (!thread.comments.length) thread.dispose();
        }
    }
    async function openThread(entry, thread) {
        const { controller, threads, owner } = entry;
        const rows = [{ label: 'Go to Source', go: true }];
        if (thread.canReply && actions(entry, submitMenus, thread, undefined, 'reply').length)
            rows.push({ label: 'Reply', reply: true });
        rows.push(
            ...actions(
                entry,
                [
                    'comments/commentThread/title',
                    'comments/commentThread/title/context',
                    'commentsView/commentThread/context'
                ],
                thread
            )
        );
        for (const comment of thread.comments)
            rows.push({
                label: comment.author?.name || 'Comment',
                description: comment.label,
                detail: body(comment),
                comment
            });
        const chosen = await host.pick(rows, { title: thread.label || controller.label });
        if (!chosen || !threads.has(thread)) return;
        if (chosen.go) return window.showTextDocument(thread.uri, { selection: thread.range });
        if (chosen.reply) return reply(entry, thread);
        if (chosen.id) return host.invoke(chosen.id, thread);
        const { comment } = chosen;
        if (!thread.comments.includes(comment)) return;
        const editing = comment.mode === CommentMode.Editing;
        const text = editing ? await host.input({ title: 'Edit Comment', value: body(comment) }) : body(comment);
        if (text === undefined) return;
        const menus = editing
            ? ['comments/comment/context']
            : ['comments/comment/title', 'comments/commentThread/comment/context'];
        const options = actions(entry, menus, thread, comment, text);
        if (controller.reactionHandler) {
            for (const reaction of comment.reactions || [])
                options.push({
                    label: reaction.label,
                    description:
                        (reaction.authorHasReacted ? 'Remove reaction' : 'React') + ' · ' + reaction.count,
                    reaction
                });
        }
        if (!options.length) return host.message('info', body(comment));
        const action = await host.pick(options, { title: comment.author?.name, placeHolder: text });
        if (!action || !threads.has(thread) || !thread.comments.includes(comment)) return;
        if (action.reaction)
            return host.runAs(owner, () => controller.reactionHandler?.(comment, action.reaction));
        if (editing) {
            if (typeof comment.body === 'string') comment.body = text;
            else comment.body = new MarkdownString(text);
        }
        return host.invoke(action.id, comment, thread);
    }
    async function show() {
        const rows = [];
        for (const entry of controllers)
            for (const thread of entry.threads) {
                const line = thread.range ? ':' + (thread.range.start.line + 1) : '';
                const status = thread.state === CommentThreadState.Resolved ? 'Resolved · ' : '';
                rows.push({
                    label: thread.label || entry.controller.label,
                    description: status + workspace.asRelativePath(thread.uri) + line,
                    detail: body(thread.comments[0]),
                    thread,
                    entry
                });
            }
        if (!rows.length) return host.message('info', 'There are no comment threads.');
        const chosen = await host.pick(rows, { title: 'Comments' });
        if (chosen?.entry.threads.has(chosen.thread)) return openThread(chosen.entry, chosen.thread);
    }
    builtins.set('workbench.action.addComment', add);
    builtins.set('workbench.panel.comments.focus', show);
    return {
        comments: { createCommentController },
        commands: () =>
            controllers.size
                ? [
                      ['workbench.panel.comments.focus', 'Comments: Show Threads'],
                      ['workbench.action.addComment', 'Comments: Add Comment']
                  ]
                : []
    };
}

module.exports = function createDebugService(host, window, workspace, builtins, parseSettings) {
    const debug = createDebug(host, window, workspace, builtins, parseSettings);
    const scm = createScm(host, window, workspace, builtins);
    const review = createComments(host, window, workspace, builtins);
    return {
        debug: debug.debug,
        scm: scm.scm,
        comments: review.comments,
        types,
        enable: debug.enable,
        dispose: debug.dispose,
        commands: () => [...debug.commands(), ...scm.commands(), ...review.commands()]
    };
};
