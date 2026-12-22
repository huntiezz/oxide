// Native terminal requests and extension tasks. No terminal output is read from
// the Rust process. Task execution requires a fresh confirmation for each run.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const cp = require('node:child_process');
const { randomUUID } = require('node:crypto');
const {
    Uri,
    TerminalExitReason,
    TaskRevealKind,
    ShellQuoting,
    CancellationError
} = require('./extension-types.cjs');

const taskName = value => {
    if (typeof value !== 'string' || !value || value.includes('\0'))
        throw new TypeError('Expected a non-empty task name');
    return value;
};
class TaskGroup {
    constructor(id) {
        this.id = id;
        this.isDefault = undefined;
    }
    static Build = new TaskGroup('build');
    static Test = new TaskGroup('test');
    static Clean = new TaskGroup('clean');
    static Rebuild = new TaskGroup('rebuild');
}
class ProcessExecution {
    constructor(process, args, options) {
        this.process = taskName(process);
        this.args = Array.isArray(args) ? args : [];
        this.options = Array.isArray(args) ? options : args;
    }
}
class ShellExecution {
    constructor(command, args, options) {
        if (Array.isArray(args)) {
            this.command = command;
            this.args = args;
            this.options = options;
        } else {
            this.commandLine = taskName(command);
            this.options = args;
        }
    }
}
class CustomExecution {
    constructor(callback) {
        if (typeof callback !== 'function') throw new TypeError('Expected a pseudoterminal factory');
        this.callback = callback;
    }
}
class Task {
    constructor(definition, scope, name, source, execution, problemMatchers) {
        if (typeof scope === 'string') {
            problemMatchers = execution;
            execution = source;
            source = name;
            name = scope;
            scope = undefined;
        }
        if (!definition || typeof definition.type !== 'string') throw new TypeError('Expected a task definition');
        this.definition = definition;
        this.scope = scope;
        this.name = taskName(name);
        this.source = taskName(source);
        this.execution = execution;
        this.problemMatchers = problemMatchers == null ? [] : [].concat(problemMatchers);
        this.isBackground = false;
        this.presentationOptions = {};
        this.runOptions = {};
    }
}
const defaultShell =
    process.platform === 'win32' ? process.env.ComSpec || 'cmd.exe' : process.env.SHELL || '/bin/sh';
function cwdFor(input, root) {
    if (input instanceof Uri) {
        if (input.scheme !== 'file') throw new Error('A local working directory is required');
        input = input.fsPath;
    }
    const cwd = fs.realpathSync(path.resolve(root, input ?? '.'));
    if (!fs.statSync(cwd).isDirectory()) throw new Error('Expected a working directory');
    return cwd;
}
const strings = values => {
    if (!Array.isArray(values) || values.some(v => typeof v !== 'string' || v.includes('\0')))
        throw new TypeError('Expected a string array without NUL characters');
    return values.slice();
};
function shellLine(execution, executable) {
    if (execution.commandLine) return execution.commandLine;
    const shell = path.basename(executable).toLowerCase();
    const cmd = /^cmd(?:\.exe)?$/.test(shell);
    const powershell = /^(pwsh|powershell)(?:\.exe)?$/.test(shell);
    function quoted(argument) {
        const value = typeof argument === 'string' ? argument : argument?.value;
        if (typeof value !== 'string' || value.includes('\0') || /[\r\n]/.test(value))
            throw new TypeError('Invalid shell argument');
        if (/^[\w.\\:/-]+$/.test(value) && !argument?.quoting) return value;
        if (cmd) {
            if (/["%!\r\n]/.test(value)) throw new Error('Use ProcessExecution for complex Windows arguments');
            return '"' + value + '"';
        }
        if (powershell) return "'" + value.replaceAll("'", "''") + "'";
        if (argument?.quoting === ShellQuoting.Escape && value) return value.replace(/[^\w./-]/g, '\\$&');
        if (argument?.quoting === ShellQuoting.Weak) return '"' + value.replace(/["\\]/g, '\\$&') + '"';
        return "'" + value.replaceAll("'", "'\\''") + "'";
    }
    return (powershell ? '& ' : '') + [execution.command, ...execution.args].map(quoted).join(' ');
}
function planFor(task, root) {
    const execution = task.execution;
    const opts = execution.options || {};
    const base = task.scope?.uri ? cwdFor(task.scope.uri, root) : root;
    const cwd = cwdFor(opts.cwd, base);
    if (execution instanceof CustomExecution) return { mode: 'custom', program: 'CustomExecution', cwd, args: [] };
    if (execution instanceof ProcessExecution)
        return { mode: 'process', program: taskName(execution.process), cwd, args: strings(execution.args) };
    if (!(execution instanceof ShellExecution)) throw new TypeError('Invalid task execution');
    const program = taskName(opts.executable ?? defaultShell);
    const command = taskName(shellLine(execution, program));
    const args = strings(
        opts.shellArgs ??
            (/^cmd(?:\.exe)?$/i.test(path.basename(program))
                ? ['/d', '/s', '/c']
                : /^(pwsh|powershell)(?:\.exe)?$/i.test(path.basename(program))
                  ? ['-NoProfile', '-Command']
                  : ['-c'])
    );
    args.push(command);
    return { mode: 'shell', program, cwd, args };
}

// Only extension-created pseudoterminals can supply shell integration here.
// Native PTYs never send output to this host. Recognize explicit OSC 633
// markers, including markers split across output events.
function pseudoShell(host, terminal, owner, cwd, events, write) {
    let enabled = false,
        closed = false,
        directory = Uri.file(cwd),
        pending = '',
        nextLine,
        active;
    const queued = [];
    function change() {
        enabled = true;
        events.ChangeTerminalShellIntegration.fire({ terminal, shellIntegration: integration });
    }
    function newJob(commandLine) {
        const chunks = [],
            listeners = new Set();
        let finished = false,
            size = 0;
        function notify() {
            for (const next of listeners) next();
            listeners.clear();
        }
        const execution = {
            commandLine,
            cwd: directory,
            async *read() {
                if (host.owner() !== owner) throw new Error('Shell output belongs to the terminal provider');
                let i = 0;
                for (;;) {
                    if (i < chunks.length) yield chunks[i++];
                    else if (finished) return;
                    else await new Promise(resolve => listeners.add(resolve));
                }
            }
        };
        return {
            execution,
            append(value) {
                if (size >= 1024 * 1024 || finished || !value) return;
                chunks.push(value.slice(0, 1024 * 1024 - size));
                size += value.length;
                notify();
            },
            finish() {
                finished = true;
                notify();
            }
        };
    }
    function finish(exitCode) {
        if (!active) return;
        const current = active;
        active = undefined;
        current.finish();
        events.EndTerminalShellExecution.fire({
            terminal,
            shellIntegration: integration,
            execution: current.execution,
            exitCode
        });
    }
    const integration = {
        get cwd() {
            return directory;
        },
        executeCommand(command, args) {
            if (closed) throw new Error('Terminal is closed');
            const value =
                args === undefined
                    ? taskName(command)
                    : shellLine(new ShellExecution(command, strings(args)), defaultShell);
            const job = newJob({ value, isTrusted: true, confidence: 2 });
            queued.push(job);
            write(value, true)
                .then(success => {
                    if (success) return;
                    const index = queued.indexOf(job);
                    if (index >= 0) queued.splice(index, 1);
                    job.finish();
                })
                .catch(error => {
                    job.finish();
                    host.failure(error, 'Pseudoterminal');
                });
            return job.execution;
        }
    };
    const unescape = value =>
        value.replace(/\\x([a-fA-F0-9]{2})|\\\\/g, (_, hex) =>
            hex ? String.fromCharCode(parseInt(hex, 16)) : '\\'
        );
    function osc(data) {
        const [type, raw = ''] = data.split(';');
        if (!enabled) change();
        if (type === 'P' && raw.startsWith('Cwd=')) {
            const file = unescape(raw.slice(4));
            if (path.isAbsolute(file) && directory.fsPath !== file) {
                directory = Uri.file(file);
                change();
            }
        } else if (type === 'E') nextLine = unescape(raw);
        else if (type === 'C') {
            finish();
            active =
                queued.shift() ??
                newJob({ value: nextLine ?? '', isTrusted: false, confidence: nextLine === undefined ? 0 : 2 });
            nextLine = undefined;
            events.StartTerminalShellExecution.fire({
                terminal,
                shellIntegration: integration,
                execution: active.execution
            });
        } else if (type === 'D') finish(/^\d+$/.test(raw) ? Number(raw) : undefined);
    }
    function feed(data) {
        if (closed) return;
        pending += data;
        const prefix = '\x1b]633;';
        while (pending) {
            const index = pending.indexOf(prefix);
            if (index < 0) {
                let tail = Math.min(prefix.length - 1, pending.length);
                while (tail && !pending.endsWith(prefix.slice(0, tail))) tail--;
                const text = pending.slice(0, pending.length - tail);
                active?.append(text);
                pending = pending.slice(text.length);
                return;
            }
            if (index) {
                active?.append(pending.slice(0, index));
                pending = pending.slice(index);
            }
            const bell = pending.indexOf('\x07'),
                terminator = pending.indexOf('\x1b\\');
            const end = bell < 0 ? terminator : terminator < 0 ? bell : Math.min(bell, terminator);
            if (end < 0) {
                if (pending.length > 8192) pending = '';
                return;
            }
            const directive = pending.slice(prefix.length, end);
            pending = pending.slice(end + (end === bell ? 1 : 2));
            osc(directive);
        }
    }
    return {
        get value() {
            return enabled ? integration : undefined;
        },
        feed,
        dispose() {
            closed = true;
            finish();
            for (const job of queued) job.finish();
            queued.length = 0;
        }
    };
}

module.exports = function createTaskService(host, window, workspace, builtins) {
    const testing = require('./extension-testing.cjs')(host, window, builtins);
    const environment = require('./extension-environment.cjs')(host, workspace);
    const { EventEmitter, Disposable, CancellationTokenSource, supports, request, failure } = host;
    const events = {},
        executions = new Set(),
        owners = new WeakMap(),
        providers = new Map();
    const terminals = new Map(),
        profiles = new Map(),
        links = new Set();
    const actions = new Map();
    let active;
    const expose = (target, names) => {
        for (const name of names) {
            events[name] = new EventEmitter();
            target['onDid' + name] = events[name].event;
        }
    };
    const tasks = {
        registerTaskProvider,
        executeTask,
        fetchTasks,
        get taskExecutions() {
            return [...executions];
        }
    };
    expose(tasks, ['StartTask', 'EndTask', 'StartTaskProcess', 'EndTaskProcess']);
    function registerTaskProvider(type, provider) {
        if (!type || typeof provider?.provideTasks !== 'function') throw new TypeError('Expected a task provider');
        const record = { owner: host.owner(), provider: host.ownedProvider(provider) };
        if (!providers.has(type)) providers.set(type, new Set());
        const set = providers.get(type);
        set.add(record);
        host.changed();
        return new Disposable(() => {
            set.delete(record);
            if (!set.size) providers.delete(type);
            host.changed();
        });
    }
    workspace.registerTaskProvider = registerTaskProvider;
    async function fetchTasks(filter) {
        if (filter?.version && filter.version !== '2.0.0') return [];
        const requested = filter?.type;
        const types = new Set();
        for (const ext of host.registry.values())
            for (const d of ext.packageJSON.contributes?.taskDefinitions || [])
                if (!requested || d.type === requested) types.add('onTaskType:' + d.type);
        if (requested) types.add('onTaskType:' + requested);
        await host.activateFor('onTaskType', ...types);
        const source = new CancellationTokenSource(),
            result = [];
        try {
            for (const [type, set] of providers) {
                if (requested && requested !== type) continue;
                for (const { owner, provider } of set) {
                    const tasks = await provider.provideTasks(source.token);
                    for (const task of tasks || []) {
                        if (requested && task.definition?.type !== requested) continue;
                        owners.set(task, owner);
                        result.push(task);
                    }
                }
            }
        } finally {
            source.dispose();
        }
        return result;
    }
    async function resolveTask(task) {
        if (task.execution) return task;
        const type = task.definition.type;
        await host.activateFor('onTaskType', 'onTaskType:' + type);
        const source = new CancellationTokenSource();
        try {
            for (const { owner, provider } of providers.get(type) || []) {
                const result = await provider.resolveTask?.(task, source.token);
                if (result?.execution) {
                    owners.set(result, owner);
                    return result;
                }
            }
        } finally {
            source.dispose();
        }
        throw new Error('No implementation found for task ' + task.name);
    }
    async function confirm(task, plan) {
        const extension = owners.get(task) ?? host.owner();
        const name = task.name;
        if (!supports('taskApproval')) throw new Error('This workbench cannot confirm extension tasks');
        return (await request('taskApproval', { extension, name, ...plan })) === true;
    }
    async function executeTask(input) {
        const task = await resolveTask(input),
            plan = planFor(task, host.root);
        // Keep the command and arguments immutable across interactive consent.
        const execution = task.execution,
            definition = structuredClone(task.definition);
        const custom = execution instanceof CustomExecution ? execution.callback : undefined;
        if (!custom)
            Object.assign(
                plan,
                environment.plan(owners.get(task) ?? host.owner(), execution.options ?? {}, plan.cwd)
            );
        if (!(await confirm(task, plan))) throw new CancellationError();
        const output = host.output.internal('Task · ' + task.name, 'task');
        const reveal = task.presentationOptions?.reveal;
        let child,
            pty,
            started = false,
            closed = false,
            exit;
        const resources = [];
        const run = {
            task,
            terminate() {
                if (closed) return;
                if (pty) {
                    try {
                        pty.close();
                    } finally {
                        finish();
                    }
                } else if (child) child.kill();
            }
        };
        function start() {
            if (started || closed) return;
            started = true;
            if (supports('output') && reveal !== TaskRevealKind.Never && reveal !== TaskRevealKind.Silent)
                output.show(!task.presentationOptions?.focus);
            executions.add(run);
            host.changed();
            events.StartTask.fire({ execution: run });
            if (child) events.StartTaskProcess.fire({ execution: run, processId: child.pid });
        }
        function finish(code) {
            if (closed) return;
            closed = true;
            exit = code;
            Disposable.from(...resources).dispose();
            if (executions.delete(run)) {
                host.changed();
                if (child) events.EndTaskProcess.fire({ execution: run, exitCode: code });
                events.EndTask.fire({ execution: run });
            }
            output.appendLine(
                '\n' + (exit === undefined ? 'Task terminated.' : 'Task finished with exit code ' + exit + '.')
            );
            if (
                reveal !== TaskRevealKind.Never &&
                (reveal !== TaskRevealKind.Silent || exit !== 0) &&
                (!supports('output') || reveal === TaskRevealKind.Silent || !started)
            )
                output.show(!task.presentationOptions?.focus);
            host.output.archive(output);
        }
        if (custom) {
            pty = await custom(definition);
            if (typeof pty?.open !== 'function' || typeof pty?.close !== 'function' || !pty.onDidWrite)
                throw new TypeError('Expected a pseudoterminal for the task');
            resources.push(pty.onDidWrite(output.append), pty.onDidClose?.(finish));
            start();
            try {
                if (!closed) await pty.open(undefined);
            } catch (e) {
                finish(1);
                throw e;
            }
        } else {
            child = cp.spawn(plan.program, plan.args, {
                cwd: plan.cwd,
                env: environment.taskEnv(plan),
                windowsHide: true,
                shell: false,
                stdio: ['ignore', 'pipe', 'pipe']
            });
            child.stdout.setEncoding('utf8').on('data', output.append);
            child.stderr.setEncoding('utf8').on('data', output.append);
            await new Promise((resolve, reject) => {
                child.once('spawn', () => {
                    start();
                    resolve();
                });
                child.once('error', error => {
                    if (!started) reject(error);
                    else failure(error, task.name);
                });
                child.once('close', code => finish(code ?? undefined));
            });
        }
        return run;
    }
    async function chooseTask(filter) {
        const candidates = (await fetchTasks()).filter(task => !filter || task.name === filter);
        if (!candidates.length) return host.message('info', 'No enabled extension tasks were found.');
        const rows = candidates.map(task => ({
            label: task.name,
            description: task.source,
            detail: task.detail,
            task
        }));
        const row = rows.length === 1 && filter ? rows[0] : await host.pick(rows, { title: 'Run Extension Task' });
        if (row) return executeTask(row.task);
    }
    builtins.set('workbench.action.tasks.runTask', chooseTask);
    builtins.set('workbench.action.tasks.terminate', async () => {
        const rows = [...executions].map(run => ({ label: run.task.name, description: run.task.source, run }));
        if (rows.length) (await host.pick(rows, { title: 'Terminate Task' }))?.run.terminate();
    });
    function commands() {
        const result = new Map([...actions, ...testing.commands()]);
        if (
            providers.size ||
            [...host.registry.values()].some(e => e.packageJSON.contributes?.taskDefinitions?.length)
        )
            result.set('workbench.action.tasks.runTask', 'Tasks: Run Extension Task');
        if (executions.size) result.set('workbench.action.tasks.terminate', 'Tasks: Terminate Extension Task');
        return result;
    }

    function makeActive(terminal) {
        if (active === terminal) return;
        active = terminal;
        events.ChangeActiveTerminal.fire(terminal);
    }
    function terminalClosed({ id, exitCode, reason }) {
        const terminal = terminals.get(id);
        if (!terminal) return;
        // A short-lived child can exit before the create acknowledgement's
        // promise microtask has fired, even with ordered transport.
        if (!terminal._opened && reason === undefined) {
            terminal._pendingClose = { id, exitCode };
            return;
        }
        terminals.delete(id);
        terminal._close(exitCode, reason ?? TerminalExitReason.Process);
        if (active === terminal) makeActive([...terminals.values()].find(t => t._opened));
        events.CloseTerminal.fire(terminal);
    }
    function terminalState({ id, rows, columns }) {
        if (!id) {
            makeActive(undefined);
            return;
        }
        const terminal = terminals.get(id);
        if (!terminal || !Number.isInteger(rows) || !Number.isInteger(columns) || rows < 1 || columns < 1) return;
        const dimensions = Object.freeze({ rows, columns });
        if (!terminal._opened) terminal._pendingDimensions = dimensions;
        else {
            terminal._resize(dimensions);
            makeActive(terminal);
        }
    }
    function createTerminal(input, shellPath, shellArgs) {
        const options = typeof input === 'object' && input ? { ...input } : { name: input, shellPath, shellArgs };
        if (options.hideFromUser) throw new Error('Hidden terminals are unavailable.');
        if (options.shellArgs && typeof options.shellArgs === 'string')
            throw new Error('Pass terminal arguments as separate strings');
        const cwd = cwdFor(options.cwd, host.root);
        const id = randomUUID(),
            extension = host.owner();
        const pty = options.pty && host.ownedProvider(options.pty);
        const changes = pty ? {} : environment.plan(extension, options, cwd);
        if (options.env) options.env = Object.freeze({ ...options.env });
        if (options.shellArgs) options.shellArgs = Object.freeze(strings(options.shellArgs));
        let output;
        const resources = [];
        const send = (action, body) => request('terminal', { id, extension, action, ...body });
        let exit,
            dimensions,
            interacted = false,
            disposed = false,
            opened = false,
            name = options.name || 'Terminal';
        let resolveId;
        const processId = new Promise(resolve => {
            resolveId = resolve;
        });
        const terminal = {
            get name() {
                return name;
            },
            get shellIntegration() {
                return shell?.value;
            },
            processId,
            get dimensions() {
                return dimensions;
            },
            _resize(next) {
                if (dimensions?.columns === next.columns && dimensions?.rows === next.rows) return;
                dimensions = next;
                events.ChangeTerminalDimensions?.fire({ terminal, dimensions });
                if (pty?.setDimensions) pty.setDimensions(next);
            },
            creationOptions: Object.freeze(options),
            get exitStatus() {
                return exit;
            },
            get state() {
                return { isInteractedWith: interacted, shell: options.shellPath };
            },
            get _opened() {
                return opened;
            },
            _close(code, reason) {
                exit = { code, reason };
                resolveId(undefined);
                Disposable.from(...resources).dispose();
                if (pty) output.dispose();
            },
            sendText(text, shouldExecute = true) {
                if (typeof text !== 'string') throw new TypeError('Expected terminal input');
                queue(async () => {
                    if (pty) {
                        if (!pty.handleInput) throw new Error('This terminal does not accept input');
                        if (
                            !supports('taskApproval') ||
                            (await request('taskApproval', {
                                extension: host.owner(),
                                mode: 'custom',
                                name,
                                program: 'Pseudoterminal input',
                                args: [text],
                                cwd
                            })) !== true ||
                            exit
                        )
                            return false;
                        await pty.handleInput(text + (shouldExecute ? '\r' : ''));
                    } else if (!(await send('send', { text, addNewLine: !!shouldExecute }))) return;
                    if (!interacted) {
                        interacted = true;
                        events.ChangeTerminalState.fire(terminal);
                    }
                    return true;
                });
            },
            show(preserveFocus = false) {
                queue(async () => {
                    if (pty) output.show(preserveFocus);
                    else if (!(await send('show', { preserveFocus: !!preserveFocus }))) return;
                    if (!exit) makeActive(terminal);
                });
            },
            hide() {
                queue(async () => {
                    if (pty) output.hide();
                    else if (!(await send('hide'))) return;
                    if (active === terminal) makeActive(undefined);
                });
            },
            dispose() {
                if (disposed || exit) return;
                queue(async () => {
                    if (pty) await pty.close();
                    else if (!(await send('dispose'))) {
                        disposed = false;
                        return;
                    }
                    terminalClosed({ id, reason: TerminalExitReason.Extension });
                });
                disposed = true;
            }
        };
        if (pty)
            output = host.output.internal(options.name || 'Extension Terminal', 'terminal', {
                input: pty.handleInput
                    ? text =>
                          queue(async () => {
                              await pty.handleInput(text + '\r');
                              if (!interacted) {
                                  interacted = true;
                                  events.ChangeTerminalState.fire(terminal);
                              }
                          })
                    : undefined,
                resize: dimensions => {
                    if (opened && !exit) terminal._resize(dimensions);
                }
            });
        const shell =
            pty &&
            pseudoShell(host, terminal, extension, cwd, events, (text, execute) => {
                terminal.sendText(text, execute);
                return pending;
            });
        const open = async () => {
            if (pty) {
                resources.push(
                    shell,
                    pty.onDidWrite(text => {
                        output.append(text);
                        shell.feed(text);
                    }),
                    pty.onDidClose?.(exitCode => terminalClosed({ id, exitCode })),
                    pty.onDidChangeName?.(value => {
                        name = value;
                        host.output.rename(output, name);
                    })
                );
                resolveId(undefined);
            } else {
                const result = await send('create', {
                    ...changes,
                    cwd,
                    name,
                    shellPath: options.shellPath,
                    shellArgs: options.shellArgs ? strings(options.shellArgs) : undefined
                });
                if (!result) {
                    terminalClosed({ id, reason: TerminalExitReason.User });
                    return;
                }
                if (exit) return;
                resolveId(typeof result.pid === 'number' ? result.pid : undefined);
            }
            opened = true;
            events.OpenTerminal.fire(terminal);
            if (!active) makeActive(terminal);
            if (terminal._pendingDimensions) terminalState({ id, ...terminal._pendingDimensions });
            if (terminal._pendingClose) terminalClosed(terminal._pendingClose);
            if (pty) await pty.open(undefined);
        };
        terminals.set(id, terminal);
        let pending = Promise.resolve()
            .then(open)
            .catch(error => {
                terminalClosed({ id, reason: TerminalExitReason.Unknown });
                failure(error, 'Create Terminal');
            });
        function queue(fn) {
            if (exit || disposed) return;
            pending = pending
                .then(() => {
                    if (!exit) return fn();
                })
                .catch(error => failure(error, 'Terminal'));
        }
        return terminal;
    }
    function enable() {
        if (!supports('terminals')) return;
        Object.defineProperties(window, {
            activeTerminal: { enumerable: true, get: () => active },
            terminals: { enumerable: true, get: () => [...terminals.values()].filter(t => t._opened) }
        });
        expose(window, [
            'OpenTerminal',
            'CloseTerminal',
            'ChangeActiveTerminal',
            'ChangeTerminalState',
            'ChangeTerminalShellIntegration',
            'StartTerminalShellExecution',
            'EndTerminalShellExecution'
        ]);
        if (supports('terminalState')) expose(window, ['ChangeTerminalDimensions']);
        window.createTerminal = createTerminal;
        window.registerTerminalProfileProvider = (id, provider) => {
            if (profiles.has(id)) throw new Error('Duplicate terminal profile: ' + id);
            profiles.set(id, host.ownedProvider(provider));
            return new Disposable(() => profiles.delete(id));
        };
        const owners = new WeakMap();
        window.registerTerminalLinkProvider = provider => {
            const value = host.ownedProvider(provider);
            links.add(value);
            return new Disposable(() => links.delete(value));
        };
        builtins.set('oxide.executeTerminalLinkProvider', async context => {
            const source = new CancellationTokenSource(),
                result = [];
            try {
                for (const provider of links) {
                    const found = await provider.provideTerminalLinks(context, source.token);
                    for (const link of found || []) {
                        owners.set(link, provider);
                        result.push(link);
                    }
                }
                return result;
            } finally {
                source.dispose();
            }
        });
        builtins.set('oxide.openTerminalLink', link => {
            const provider = owners.get(link);
            if (!links.has(provider)) throw new Error('Unknown terminal link');
            return provider.handleTerminalLink(link);
        });
        for (const extension of host.registry.values()) {
            for (const profile of extension.packageJSON.contributes?.terminal?.profiles || []) {
                if (!profile.id) continue;
                const command = 'oxide.terminal.profile.' + profile.id;
                actions.set(command, 'Terminal: ' + (profile.title || profile.id));
                builtins.set(command, () =>
                    host.runAs(extension.id, async () => {
                        await host.activateFor('onTerminalProfile:' + profile.id);
                        const provider = profiles.get(profile.id);
                        if (!provider) throw new Error('Missing terminal profile: ' + profile.id);
                        const source = new CancellationTokenSource();
                        try {
                            const result = await provider.provideTerminalProfile(source.token);
                            if (result) createTerminal(result.options).show();
                        } finally {
                            source.dispose();
                        }
                    })
                );
            }
        }
        builtins.set('workbench.action.terminal.new', () => createTerminal().show());
        builtins.set('workbench.action.terminal.kill', () => active?.dispose());
        builtins.set('workbench.action.terminal.focus', () => active?.show());
    }
    function dispose() {
        testing.dispose();
        for (const execution of executions) execution.terminate();
        for (const [id] of terminals) terminalClosed({ id, reason: TerminalExitReason.Shutdown });
    }
    return {
        tasks,
        tests: testing.api,
        testControl: testing.receive,
        environment: environment.collection,
        types: { Task, TaskGroup, ShellExecution, CustomExecution, ProcessExecution },
        enable,
        terminalClosed,
        terminalState,
        commands,
        dispose,
        shell: defaultShell
    };
};
