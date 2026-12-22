#!/usr/bin/env node
// Compare observable runtime symbols against the pinned VS Code declarations.
// This measures name availability only. It never counts TypeScript-only interfaces,
// signatures or function overloads as features. Behavior is tested separately.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const cp = require('node:child_process');
const os = require('node:os');
const { createHash } = require('node:crypto');

const checkout = path.resolve(process.env.OXIDE_OSS_SOURCE || path.join(__dirname, '../../../work/oss151'));
const features = process.argv.includes('--v1')
    ? []
    : [
          'tabs',
          'tabGroups',
          'document',
          'workspaceEdits',
          'editAck',
          'saveAs',
          'dialogs',
          'decorations',
          'clipboard',
          'terminals',
          'terminalState',
          'terminalEnv',
          'statusBar',
          'colorTheme',
          'signatureHelp',
          'semanticTokens',
          'documentHighlights',
          'inlayHints',
          'codeLenses',
          'inlineCompletions',
          'inlineFeedback',
          'showReferences',
          'scm',
          'comments',
          'commentGutter',
          'secretStorage',
          'treeViews',
          'notebooks',
          'testing',
          'messageActions',
          'taskApproval',
          'windowState',
          'fileDecorations',
          'contexts',
          'reveal',
          'webviewPreview',
          'external',
          'chat',
          'quickInput',
          'documentLanguage',
          'output',
          'workspaceFolders'
      ];
const declaration =
    process.argv.find(arg => arg.endsWith('vscode.d.ts')) || path.join(checkout, 'src/vscode-dts/vscode.d.ts');
const ts = require(process.env.OXIDE_TYPESCRIPT || path.join(checkout, 'node_modules/typescript'));
const source = fs.readFileSync(declaration, 'utf8').replace(/\r\n/g, '\n');
const ast = ts.createSourceFile('vscode.d.ts', source, ts.ScriptTarget.Latest, true);
const statements = ast.statements.find(s => ts.isModuleDeclaration(s) && s.name.text === 'vscode').body.statements;
const classes = {},
    enums = {},
    namespaces = {};
const exported = node => node.modifiers?.some(m => m.kind === ts.SyntaxKind.ExportKeyword);
const named = s => (ts.isVariableStatement(s) ? s.declarationList.declarations[0].name.text : s.name.text);
// Members of the ambient module can omit the export modifier, e.g. comments.
for (const node of statements) {
    if (!node.name) continue;
    const name = named(node);
    if (ts.isClassDeclaration(node)) {
        const members = new Set();
        for (const member of node.members) {
            if (!member.name || member.modifiers?.some(m => m.kind === ts.SyntaxKind.PrivateKeyword)) continue;
            const key = member.name.text;
            if (!key) continue;
            if (member.modifiers?.some(m => m.kind === ts.SyntaxKind.StaticKeyword)) members.add('static.' + key);
            else if (ts.isMethodDeclaration(member)) members.add(key);
        }
        classes[name] = [...members].sort();
    } else if (ts.isEnumDeclaration(node)) {
        let n = 0;
        enums[name] = Object.fromEntries(
            node.members.map(member => {
                if (member.initializer) {
                    const value = member.initializer;
                    if (ts.isStringLiteral(value)) return [member.name.text, value.text];
                    const numeric = Number(value.getText(ast));
                    if (!Number.isFinite(numeric)) throw new Error('Review enum constant ' + value.getText(ast));
                    n = numeric;
                }
                return [member.name.text, n++];
            })
        );
    } else if (ts.isModuleDeclaration(node)) {
        const keys = node.body.statements
            .filter(s => exported(s) && (ts.isVariableStatement(s) || ts.isFunctionDeclaration(s)))
            .map(named);
        namespaces[name] = [...new Set(keys)].sort();
    }
}

function inspect(api) {
    const runtime = {};
    for (const [name, obj] of Object.entries(api)) {
        const entry = (runtime[name] = {
            kind: typeof obj,
            keys: Object.getOwnPropertyNames(obj ?? {}),
            prototype: [],
            values: {}
        });
        for (let p = obj?.prototype; p && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
            entry.prototype.push(...Object.getOwnPropertyNames(p));
        }
        if (typeof obj === 'object' && obj) {
            for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(obj))) {
                if (typeof d.value === 'number' || typeof d.value === 'string') entry.values[k] = d.value;
            }
        }
    }
    return runtime;
}

function readRuntime() {
    // Load through the same module hook as an extension. No installed extensions
    // are enabled, no getter is evaluated, and the child receives no user files.
    const base = fs.realpathSync(os.tmpdir());
    const dir = fs.mkdtempSync(path.join(base, 'oxide-api-audit-'));
    try {
        fs.writeFileSync(
            path.join(dir, 'package.json'),
            JSON.stringify({
                publisher: 'fixture',
                name: 'inspect',
                version: '1.0.0',
                main: './index.cjs',
                activationEvents: ['*']
            })
        );
        fs.writeFileSync(
            path.join(dir, 'index.cjs'),
            inspect.toString() +
                '\n' +
                "exports.activate = () => require('node:fs').writeFileSync('api.json', JSON.stringify(inspect(require('vscode'))));"
        );
        const message = {
            op: 'start',
            root: dir,
            storage: path.join(dir, 'state'),
            features,
            ...(features.length
                ? { portable: false, newInstall: true, language: 'en', folders: [{ path: dir }] }
                : {}),
            prompts: true,
            extensions: [{ dir, id: 'fixture.inspect' }]
        };
        const child = cp.spawnSync(process.execPath, [path.join(__dirname, '../assets/extension-host.cjs')], {
            cwd: dir,
            input: JSON.stringify(message) + '\n',
            encoding: 'utf8',
            windowsHide: true,
            timeout: 10000
        });
        if (child.status !== 0 || !fs.existsSync(path.join(dir, 'api.json')))
            throw new Error(child.error?.message || child.stderr || child.stdout);
        return JSON.parse(fs.readFileSync(path.join(dir, 'api.json'), 'utf8'));
    } finally {
        if (path.dirname(dir) === base && path.basename(dir).startsWith('oxide-api-audit-'))
            fs.rmSync(dir, { recursive: true, force: true });
    }
}
function compare(list, has) {
    const missing = list.filter(name => !has(name));
    return { available: list.length - missing.length, declared: list.length, missing };
}
function inventory(runtime) {
    const classCoverage = compare(Object.keys(classes), name => runtime[name]?.kind === 'function');
    const enumCoverage = compare(Object.keys(enums), name =>
        Object.entries(enums[name]).every(([key, value]) => runtime[name]?.values[key] === value)
    );
    const groups = {},
        methodsMissing = {};
    for (const [name, keys] of Object.entries(namespaces))
        groups[name] = compare(keys, key => runtime[name]?.keys.includes(key));
    for (const [name, members] of Object.entries(classes)) {
        if (classCoverage.missing.includes(name)) continue;
        const methods = compare(members, key =>
            key.startsWith('static.')
                ? runtime[name].keys.includes(key.slice(7))
                : runtime[name].prototype.includes(key)
        );
        if (methods.missing.length) methodsMissing[name] = methods.missing;
    }
    return {
        version: JSON.parse(fs.readFileSync(path.resolve(path.dirname(declaration), '../../package.json'), 'utf8'))
            .version,
        declarationSha256LF: createHash('sha256').update(source).digest('hex'),
        criterion: 'Runtime names only. A present name does not imply behavior or UI parity.',
        features,
        notes: [
            'Counts describe the native Node bridge, independent of the upstream compatibility workbench.',
            'env.machineId and env.sessionId are independent, per-process random UUIDs. The host persists neither.',
            'Telemetry is disabled. Authentication, tools and models require enabled providers and consent.',
            'Tree providers use native activity and Explorer panes. Comments and timeline commands use pickers. Some editor decoration styles remain unsupported.',
            'Local tasks require approval. Shell events use OSC 633 markers on extension-owned pseudoterminals only.',
            'Debugging uses inline or approved local stdio adapters. Webview content uses a separately approved browser preview.',
            'Native IPYNB cells support controller execution. Detached notebooks use a text picker. Renderers can opt into a preview. Test history stays in memory.',
            'MCP supports provider definition discovery only. No MCP clients or server processes are started.'
        ],
        classes: classCoverage,
        enums: enumCoverage,
        methodsMissing,
        namespaceMembers: compare(
            Object.entries(namespaces).flatMap(([name, members]) => members.map(key => name + '.' + key)),
            member => {
                const [name, key] = member.split('.');
                return runtime[name]?.keys.includes(key);
            }
        ),
        namespaces: groups
    };
}
if (process.argv.includes('--declarations')) console.log(JSON.stringify({ classes, enums, namespaces }));
else {
    const report = inventory(readRuntime());
    if (process.argv.includes('--json')) console.log(JSON.stringify(report, null, 2));
    else {
        console.log('VS Code ' + report.version + ' | ' + report.criterion);
        for (const [name, stats] of Object.entries({
            classes: report.classes,
            enums: report.enums,
            namespaceMembers: report.namespaceMembers,
            ...report.namespaces
        })) {
            console.log(name.padEnd(16), stats.available + '/' + stats.declared);
            if (process.argv.includes('--missing') && stats.missing.length)
                console.log('  ' + stats.missing.join(', '));
        }
    }
}
