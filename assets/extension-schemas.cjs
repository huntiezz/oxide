'use strict';
// A host is restarted when its enabled packages change. This immutable,
// read-only filesystem exposes their schemas and defaults for that lifetime.
// Never include user settings, secrets, or file contents in these resources.
const { FileType, FilePermission, FileSystemError } = require('./extension-types.cjs');
const list = value => (value == null ? [] : [].concat(value));
const associations = [
    ['settings/folder', ['**/.vscode/settings.json']],
    ['extensions', ['**/.vscode/extensions.json']],
    ['tasks', ['**/.vscode/tasks.json']],
    ['launch', ['**/.vscode/launch.json']],
    ['keybindings', ['**/User/keybindings.json']],
    ['workspaceConfig', ['*.code-workspace']]
].map(([id, fileMatch]) => ({ url: 'vscode://schemas/' + id, fileMatch }));

function build(host) {
    const properties = Object.create(null),
        keybindings = [],
        commands = new Set(),
        debuggers = new Set(),
        tasks = new Set(['shell', 'process']);
    for (const extension of host.registry.values()) {
        const c = extension.packageJSON.contributes;
        if (!c) continue;
        for (const section of list(c.configuration))
            for (const [name, value] of Object.entries(section?.properties || {})) {
                if (value && typeof value === 'object' && !name.startsWith('telemetry.')) properties[name] = value;
            }
        for (const row of list(c.commands)) if (typeof row?.command === 'string') commands.add(row.command);
        for (const row of list(c.keybindings))
            if (typeof row?.command === 'string' && typeof row.key === 'string') {
                const platform =
                    process.platform === 'win32' ? 'win' : process.platform === 'darwin' ? 'mac' : 'linux';
                keybindings.push({
                    key: row[platform] ?? row.key,
                    command: row.command,
                    when: row.when,
                    args: row.args
                });
            }
        for (const row of list(c.debuggers)) if (typeof row?.type === 'string') debuggers.add(row.type);
        for (const row of list(c.taskDefinitions)) if (typeof row?.type === 'string') tasks.add(row.type);
    }
    const defaults = Object.fromEntries(host.defaults);
    defaults['telemetry.telemetryLevel'] = 'off';
    defaults['telemetry.enableTelemetry'] = false;
    defaults['telemetry.enableCrashReporter'] = false;
    for (const [name, value] of Object.entries(defaults)) {
        if (value === undefined) continue;
        const config = properties[name] ?? {};
        properties[name] = { ...config, default: value };
        if (name.startsWith('telemetry.')) properties[name] = { default: value, const: value };
    }
    const settings = { type: 'object', properties, allowComments: true, allowTrailingCommas: true };
    const strings = { type: 'array', items: { type: 'string' }, uniqueItems: true };
    const recommendations = {
        type: 'object',
        properties: { recommendations: strings, unwantedRecommendations: strings }
    };
    const suggested = values =>
        values.size ? { anyOf: [{ enum: [...values] }, { type: 'string' }] } : { type: 'string' };
    const configs = (name, fields, version) => ({
        type: 'object',
        properties: {
            version: { type: 'string', default: version },
            [name]: { type: 'array', items: { type: 'object', properties: fields } }
        }
    });
    const launch = configs(
        'configurations',
        {
            name: { type: 'string' },
            type: suggested(debuggers),
            request: { enum: ['launch', 'attach'] },
            preLaunchTask: { type: 'string' }
        },
        '0.2.0'
    );
    const task = configs(
        'tasks',
        {
            label: { type: 'string' },
            type: suggested(tasks),
            command: { type: 'string' },
            args: { type: 'array' },
            dependsOn: { oneOf: [strings, { type: 'string' }] }
        },
        '2.0.0'
    );
    const schemas = {
        '/launch': launch,
        '/tasks': task,
        '/extensions': recommendations,
        '/keybindings': {
            type: 'array',
            items: {
                type: 'object',
                properties: {
                    key: { type: 'string' },
                    command: suggested(commands),
                    when: { type: 'string' },
                    args: {}
                }
            }
        },
        '/workspaceConfig': {
            type: 'object',
            properties: {
                settings,
                extensions: recommendations,
                launch,
                tasks: task,
                folders: {
                    type: 'array',
                    items: {
                        type: 'object',
                        properties: { path: { type: 'string' }, uri: { type: 'string' }, name: { type: 'string' } }
                    }
                }
            }
        }
    };
    return { defaults, keybindings, settings, schemas };
}

module.exports = function settingsFileSystem(host) {
    const started = Date.now();
    let data;
    function resource(uri) {
        if (uri.authority === 'schemas-associations' && uri.path === '/schemas-associations.json')
            return { schemas: associations };
        data ??= build(host);
        if (uri.authority === 'schemas') {
            if (/^\/settings\/(?:default|user|profile|machine|workspace|folder|layout)$/.test(uri.path))
                return data.settings;
            // Match the workbench fallback for schema ids not yet registered.
            return Object.hasOwn(data.schemas, uri.path) ? data.schemas[uri.path] : {};
        }
        if (uri.authority === 'defaultsettings') {
            if (uri.path === '/keybindings.json') return data.keybindings;
            if (
                /^\/(?:\d+\/)?(?:settings|workspaceSettings|resourceSettings)\.json$/.test(uri.path) ||
                uri.path === '/defaultSettings.jsonc'
            )
                return data.defaults;
        }
        throw FileSystemError.FileNotFound(uri);
    }
    function readFile(uri) {
        const result = Buffer.from(
            JSON.stringify(resource(uri), null, uri.authority === 'defaultsettings' ? 2 : undefined)
        );
        if (result.length > 8 * 1024 * 1024) throw FileSystemError.Unavailable(uri);
        return result;
    }
    return {
        readFile,
        stat(uri) {
            return {
                type: FileType.File,
                permissions: FilePermission.Readonly,
                mtime: started,
                ctime: started,
                size: readFile(uri).length
            };
        },
        watch() {
            return new host.Disposable(() => {});
        }
    };
};
