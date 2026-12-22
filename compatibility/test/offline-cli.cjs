// Launch the packaged CLI in a test-only Node process with HTTP and TCP
// disabled. Even a local VSIX normally triggers optional gallery metadata.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const { pathToFileURL } = require('node:url');
const { syncBuiltinESMExports } = require('node:module');

const dir = fs.realpathSync(process.cwd());
assert.match(path.basename(dir), /^oxide-api-[a-zA-Z0-9]+$/);
assert.equal(fs.realpathSync(process.env.VSCODE_PORTABLE), dir);
const [cli, ...flags] = process.argv.slice(2);
const product = JSON.parse(fs.readFileSync(path.resolve(path.dirname(cli), '../product.json'), 'utf8'));
assert.equal(product.applicationName, 'oxide-workbench');
assert.equal(product.enableTelemetry, false);
assert.equal(flags[0], '--user-data-dir=' + path.join(process.env.VSCODE_PORTABLE, 'user-data'));
assert.equal(flags[1], '--extensions-dir=' + path.join(process.env.VSCODE_PORTABLE, 'extensions'));
const operations = [
    ['--list-extensions', '--show-versions'],
    ['--install-extension', path.join(process.env.VSCODE_PORTABLE,'fixture.vsix'), '--do-not-sync', '--do-not-include-pack-dependencies'],
    ['--uninstall-extension', 'oxide-examples.hello-oxide']
];
assert.ok(operations.some(op => JSON.stringify(flags.slice(2))===JSON.stringify(op)));

function offline() {
    throw new Error('Offline CLI test');
}
for (const name of ['node:http','node:https']) {
    const module = require(name);
    module.get = module.request = offline;
}
const net = require('node:net');
net.createConnection = net.connect = net.Socket.prototype.connect = offline;
require('node:tls').connect = offline;
globalThis.fetch = async () => offline();
syncBuiltinESMExports();

process.argv.splice(1,1);
import(pathToFileURL(cli).href).catch(error => {
    console.error(error);
    process.exitCode = 1;
});
