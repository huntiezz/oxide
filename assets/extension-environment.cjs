// Process-environment changes are scoped to one extension and a single approved
// terminal or task. No inherited values are sent over the approval channel.
'use strict';
const { Uri, EnvironmentVariableMutatorType: Type } = require('./extension-types.cjs');
const normalize = process.platform === 'win32' ? key => key.toUpperCase() : key => key;
const optOuts = {
    DO_NOT_TRACK: '1',
    VSCODE_TELEMETRY_LEVEL: 'off',
    OTEL_SDK_DISABLED: 'true',
    NO_TELEMETRY: '1',
    DISABLE_TELEMETRY: '1',
    POWERSHELL_TELEMETRY_OPTOUT: '1',
    NPM_CONFIG_FUND: 'false',
    NPM_CONFIG_AUDIT: 'false'
};
const operations = { [Type.Replace]: 'replace', [Type.Append]: 'append', [Type.Prepend]: 'prepend' };
function validName(name) {
    if (typeof name !== 'string' || !/^[A-Za-z_][A-Za-z_0-9]{0,255}$/.test(name))
        throw new TypeError('Expected an environment variable name');
    if (Object.hasOwn(optOuts, name.toUpperCase())) throw new TypeError('Cannot change a telemetry opt-out');
    return normalize(name);
}
function validValue(value) {
    if (
        typeof value !== 'string' ||
        value.includes('\0') ||
        Buffer.byteLength(value) > 32768 ||
        !value.isWellFormed()
    )
        throw new TypeError('Invalid environment variable value');
    return value;
}
function makeCollection(state) {
    const changes = new Map();
    function mutate(type, name, value, options = { applyAtProcessCreation: true }) {
        const key = validName(name);
        if (!changes.has(key) && changes.size >= 128) throw new RangeError('Too many environment variables');
        const applyAtProcessCreation = options.applyAtProcessCreation === true;
        const applyAtShellIntegration = options.applyAtShellIntegration === true;
        if (!applyAtProcessCreation && !applyAtShellIntegration)
            throw new TypeError('Select when to apply the environment variable');
        const mutator = Object.freeze({
            type,
            value: validValue(value),
            options: Object.freeze({ applyAtProcessCreation, applyAtShellIntegration })
        });
        changes.set(key, { name, mutator });
    }
    const collection = {
        get persistent() {
            return state.persistent;
        },
        set persistent(value) {
            state.persistent = !!value;
        },
        description: undefined,
        replace: (...args) => mutate(Type.Replace, ...args),
        append: (...args) => mutate(Type.Append, ...args),
        prepend: (...args) => mutate(Type.Prepend, ...args),
        clear() {
            changes.clear();
        },
        delete(name) {
            changes.delete(normalize(name));
        },
        get(name) {
            return changes.get(normalize(name))?.mutator;
        },
        forEach(callback, thisArg) {
            for (const { name, mutator } of changes.values()) callback.call(thisArg, name, mutator, collection);
        },
        *[Symbol.iterator]() {
            for (const { name, mutator } of changes.values()) yield [name, mutator];
        }
    };
    return collection;
}
module.exports = function (host, workspace) {
    const records = new Map();
    function collection(owner) {
        if (!records.has(owner)) {
            const state = { persistent: true };
            const global = makeCollection(state);
            const scoped = new Map();
            global.getScoped = ({ workspaceFolder } = {}) => {
                if (!workspaceFolder) return global;
                const uri = workspaceFolder.uri;
                if (
                    uri?.scheme !== 'file' ||
                    !workspace.workspaceFolders?.some(
                        folder => normalize(folder.uri.fsPath) === normalize(uri.fsPath)
                    )
                )
                    throw new Error('Expected an open local workspace folder');
                const key = normalize(uri.fsPath);
                if (!scoped.has(key)) scoped.set(key, makeCollection(state));
                return scoped.get(key);
            };
            records.set(owner, { global, scoped });
        }
        return records.get(owner).global;
    }
    function plan(owner, options, cwd) {
        const strictEnv = options.strictEnv === true;
        if (options.strictEnv !== undefined && typeof options.strictEnv !== 'boolean')
            throw new TypeError('Expected a boolean strictEnv');
        if (options.env != null && (typeof options.env !== 'object' || Array.isArray(options.env)))
            throw new TypeError('Expected a record of environment values');
        const environment = [];
        if (!host.supports('terminalEnv')) {
            if (strictEnv || Object.keys(options.env ?? {}).length)
                throw new Error('Environment overrides are not supported by this workbench');
            return {};
        }
        for (const [name, value] of Object.entries(options.env ?? {})) {
            if (value === undefined) continue;
            validName(name);
            environment.push(
                value === null ? { name, action: 'remove' } : { name, action: 'replace', value: validValue(value) }
            );
        }
        const state = records.get(owner);
        if (!strictEnv && state) {
            const folder = workspace.getWorkspaceFolder(Uri.file(cwd));
            for (const group of [state.global, folder && state.scoped.get(normalize(folder.uri.fsPath))]) {
                for (const [name, mutator] of group ?? []) {
                    if (!mutator.options.applyAtProcessCreation) continue;
                    environment.push({ name, action: operations[mutator.type], value: mutator.value });
                }
            }
        }
        if (environment.length > 128 || Buffer.byteLength(JSON.stringify(environment)) > 60000)
            throw new RangeError('Too many environment changes');
        return strictEnv || environment.length ? { environment, strictEnv } : {};
    }
    // Materialize the approved plan into a private copy only after consent.
    // The Rust PTY uses an equivalent transform on its own CommandBuilder.
    function taskEnv(plan) {
        const env = Object.assign(Object.create(null), plan.strictEnv ? {} : process.env);
        const names = new Map(Object.keys(env).map(key => [normalize(key), key]));
        const keyFor = name => {
            const key = normalize(name);
            if (!names.has(key)) names.set(key, name);
            return names.get(key);
        };
        for (const { name, action, value } of plan.environment ?? []) {
            const key = keyFor(name);
            switch (action) {
                case 'remove':
                    delete env[key];
                    break;
                case 'append':
                    env[key] = (env[key] ?? '') + value;
                    break;
                case 'prepend':
                    env[key] = value + (env[key] ?? '');
                    break;
                case 'replace':
                    env[key] = value;
                    break;
                default:
                    throw new Error('Invalid environment action');
            }
        }
        for (const [name, value] of Object.entries(optOuts)) env[keyFor(name)] = value;
        return env;
    }
    return { collection, plan, taskEnv };
};
