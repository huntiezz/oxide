'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const cp = require('node:child_process');
const test = require('node:test');
const esbuild = require(path.resolve(process.env.OXIDE_OSS_ESBUILD || process.env.OXIDE_WEBVIEW_ESBUILD));
module.exports = function (createFixture) {
    test('upstream Git publishes resource menus and stages, unstages and refreshes a disposable local repository', async t => {
        const f = createFixture(t, false, { offline: true });
        const git = process.env.OXIDE_GIT_FIXTURE;
        assert.ok(path.isAbsolute(git) && fs.statSync(git).isFile());
        // Neither the editor's repo nor any user configuration is reachable
        // through Git discovery. Use no remotes, hooks, external protocols,
        // credentials, telemetry key, home directory or existing index.
        const root = path.join(f.root, 'repo'),
            template = path.join(f.root, 'template');
        fs.mkdirSync(root);
        fs.mkdirSync(template);
        const env = {
            PATH: process.env.PATH,
            SystemRoot: process.env.SystemRoot,
            windir: process.env.windir,
            TEMP: f.root,
            TMP: f.root,
            HOME: f.root,
            USERPROFILE: f.root,
            XDG_CONFIG_HOME: f.root,
            GIT_CONFIG_NOSYSTEM: '1',
            GIT_CONFIG_GLOBAL: path.join(f.root, 'empty'),
            GIT_TERMINAL_PROMPT: '0',
            GIT_ALLOW_PROTOCOL: 'file',
            GIT_CEILING_DIRECTORIES: f.root
        };
        cp.execFileSync(git, ['init', '-b', 'main', '-q', '--template=' + template], {
            env,
            cwd: root,
            windowsHide: true
        });
        cp.execFileSync(
            git,
            [
                '-c',
                'user.name=Fixture',
                '-c',
                'user.email=fixture@example.invalid',
                '-c',
                'commit.gpgSign=false',
                'commit',
                '--allow-empty',
                '-qm',
                'Initial fixture'
            ],
            { env, cwd: root, windowsHide: true }
        );
        const file = path.join(root, 'demo.txt');
        fs.writeFileSync(file, 'example');
        fs.mkdirSync(path.join(root, '.vscode'));
        fs.writeFileSync(
            path.join(root, '.vscode', 'settings.json'),
            JSON.stringify({
                'git.path': git,
                'git.autofetch': false,
                'git.openRepositoryInParentFolders': 'never',
                'git.autoRepositoryDetection': true,
                'git.terminalAuthentication': false,
                'git.useIntegratedAskPass': false,
                'git.terminalGitEditor': false,
                'git.untrackedChanges': 'mixed',
                'git.confirmSync': true,
                'git.autorefresh': false,
                'git.enabled': true,
                'git.blame.editorDecoration.enabled': false,
                'git.blame.statusBarItem.enabled': false,
                'workbench.enableExperiments': false,
                'git.useCommitInputAsStashMessage': false,
                'git.fetchOnPull': false,
                'git.showProgress': false
            })
        );
        for (const name of ['git-base', 'git']) {
            const src = path.join(process.env.OXIDE_OSS_SOURCE, 'extensions', name);
            const dir = path.join(f.root, 'upstream', name);
            fs.mkdirSync(dir, { recursive: true });
            const manifest = JSON.parse(fs.readFileSync(path.join(src, 'package.json'), 'utf8'));
            assert.equal(manifest.publisher, 'vscode');
            assert.equal(manifest.name, name);
            manifest.aiKey = '';
            fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify(manifest));
            if (fs.existsSync(path.join(src, 'package.nls.json')))
                fs.copyFileSync(path.join(src, 'package.nls.json'), path.join(dir, 'package.nls.json'));
            const base = path.basename(manifest.main, '.js');
            esbuild.buildSync({
                entryPoints: [path.join(src, 'src', base + '.ts')],
                outfile: path.join(dir, 'out', base + '.js'),
                bundle: true,
                external: ['vscode', '../package.json', '@vscode/fs-copyfile', 'supports-color'],
                platform: 'node',
                target: 'node22',
                logLevel: 'silent',
                tsconfigRaw: { compilerOptions: { useDefineForClassFields: false, experimentalDecorators: true } }
            });
            if (name === 'git') {
                const source = path.join(src, 'node_modules', '@vscode', 'fs-copyfile'),
                    dest = path.join(dir, 'node_modules', '@vscode', 'fs-copyfile');
                fs.mkdirSync(dest, { recursive: true });
                fs.cpSync(path.join(source, 'lib'), path.join(dest, 'lib'), {
                    recursive: true,
                    dereference: true
                });
                fs.copyFileSync(path.join(source, 'package.json'), path.join(dest, 'package.json'));
                if (process.platform === 'darwin') {
                    const relative = 'build/Release/vscode_fs.node';
                    fs.mkdirSync(path.dirname(path.join(dest, relative)), { recursive: true });
                    fs.copyFileSync(path.join(source, relative), path.join(dest, relative));
                }
            }
            f.addPackage(dir, 'vscode.' + name);
        }
        const features = [
            'terminals',
            'terminalState',
            'taskApproval',
            'terminalEnv',
            'document',
            'output',
            'statusBar',
            'fileDecorations',
            'windowState',
            'treeViews',
            'scm',
            'workspaceFolders',
            'messageActions',
            'contexts'
        ];
        f.start({ ...f.doc, path: file, text: 'example', dirty: false }, features, {
            root,
            folders: [{ path: root }]
        });
        await f.take('ready');
        const gitOutput = await f.take('output', x => x.action === 'add' && x.name === 'Git');
        f.send({ op: 'outputControl', id: gitOutput.id, action: 'watch' });
        f.send({ op: 'outputControl', id: gitOutput.id, action: 'level', level: 1 });
        f.send({ op: 'scmControl', action: 'watch', visible: true });
        await f.take('context', e => e.key === 'git.state' && e.value === 'initialized');
        const sample = event => event.providers[0]?.groups.flatMap(g => g.items).find(r => r.label === 'demo.txt');
        async function current(after, title) {
            const valid = e =>
                e.op === 'scm' &&
                e.action === 'snapshot' &&
                e.seq > after &&
                sample(e)?.actions.some(a => a.title === title && a.enabled);
            let latest = await f.take('scm', valid);
            // The extension updates input, resources, status, and history asynchronously.
            // Wait for a settled UI snapshot so each click uses a current command handle.
            for (let attempt = 0; attempt < 24; ++attempt) {
                await new Promise(resolve => setTimeout(resolve, 125));
                const next = f.output.filter(valid).at(-1);
                if (!next || next.seq <= latest.seq) break;
                latest = next;
            }
            return latest;
        }
        let state = await current(0, 'Stage Changes');
        const gitProvider = state.providers[0];
        assert.equal(state.providers.length, 1);
        assert.equal(gitProvider.id, 'git');
        assert.equal(gitProvider.owner, 'vscode.git');
        assert.equal(gitProvider.root, 'repo');
        assert.ok(gitProvider.input.visible && gitProvider.input.placeholder.includes('Message'));
        assert.equal(gitProvider.icon.glyph, 'repo');
        assert.equal(gitProvider.count, 2);
        const index = () =>
            cp
                .execFileSync(git, ['diff', '--cached', '--name-only'], {
                    env,
                    cwd: root,
                    windowsHide: true,
                    encoding: 'utf8'
                })
                .trim();
        async function invoke(cmd, next) {
            assert.ok(cmd?.enabled, JSON.stringify(sample(state)?.actions));
            const seq = state.seq;
            f.send({ op: 'scmControl', action: 'command', seq, provider: gitProvider.key, key: cmd.key });
            await f.take('scm', m => m.action === 'busy' && m.busy === true);
            await f.take('scm', m => m.action === 'busy' && m.busy === false);
            state = await current(seq, next);
        }
        assert.equal(index(), '');
        await invoke(
            sample(state).actions.find(a => a.title === 'Stage Changes'),
            'Unstage Changes'
        );
        assert.equal(index(), 'demo.txt');
        assert.equal(
            state.providers[0].groups.find(g => g.items.some(r => r.label === 'demo.txt')).label,
            'Staged Changes'
        );
        await invoke(
            sample(state).actions.find(a => a.title === 'Unstage Changes'),
            'Stage Changes'
        );
        assert.equal(index(), '');
        fs.writeFileSync(path.join(root, 'second.txt'), 'untracked');
        await invoke(
            state.providers[0].actions.find(a => a.title === 'Refresh'),
            'Stage Changes'
        );
        assert.equal(state.providers[0].count, 3);
        assert.ok(state.providers[0].groups.some(g => g.items.some(i => i.label === 'second.txt')));
        assert.equal(fs.readFileSync(file, 'utf8'), 'example');
        const errors = f.output
            .filter(e => e.op === 'output' && e.id === gitOutput.id && e.text)
            .map(e => e.text)
            .join('')
            .split('\n')
            .filter(line => /\[error\]|not a function|TypeError/.test(line));
        assert.deepEqual(errors, []);
    });
};
