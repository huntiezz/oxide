# Native extension host verification

Run the built-in checks from the Oxide project directory with a recent Node.js release. These checks use a synthetic workspace, fresh storage and fixture packages. They do not load installed extensions. They launch a local child process for each fixture. Some checks use a local loopback client for browser-preview messaging, a mock stdio debug adapter or a short local Node.js task. None requires an external service.

~~~powershell
node tests/extension-host.cjs
~~~

The suite exercises interactive Quick Pick and Input Box updates, password handling, output backpressure, terminal activation and resizing, debug console requests, language changes and dependencies supplied by metadata-only packages.

## Rust bridge and registry checks

Use a disposable build environment with the pinned Rust dependencies downloaded. The ignored `extensions::` tests start temporary Node hosts. One test creates a short-lived terminal under a disposable workspace. None reads a personal extension profile.

~~~powershell
cargo test --locked --offline extensions:: -- --include-ignored
cargo test --locked --offline extension_ui::
cargo test --locked --offline packages::
cargo test --locked --offline marketplace::
~~~

An optional integration test checks an existing signed archive offline. Set `OXIDE_OPENVSX_FIXTURE` to a directory containing a production Open VSX One Dark 2.3.0 archive named `theme.vsix` and the matching `theme.sigzip`. The two live registry tests contact Open VSX and install into temporary storage with execution disabled.

~~~powershell
cargo test --locked --offline production_signature_checks -- --ignored
cargo test --locked --offline marketplace::tests::live_ -- --ignored
~~~

## Optional integration tests

The extended suite uses a trusted checkout of [Code OSS 1.151.1](https://github.com/microsoft/vscode/tree/5333c1dd678257d8b3d71cbd683e0923ad2d3d0d) with its TypeScript dependency installed. Point OXIDE_OSS_SOURCE at the checkout root. Install the two test dependency sets in disposable directories outside the project. The npm install commands require network access. The tests themselves work offline.

~~~powershell
$env:OXIDE_OSS_SOURCE = (Resolve-Path ../../work/oss151).Path
$scratch = New-Item -ItemType Directory -Path (Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid()))
$v9 = Join-Path $scratch 'v9'
$v11 = Join-Path $scratch 'v11'
npm.cmd install --prefix $v9 --no-save --ignore-scripts --no-audit --no-fund vscode-languageclient@9.0.1 which@2.0.2 jsonc-parser@3.3.1 detect-indent@6.1.0 '@enonic/fnv-plus@1.3.0'
npm.cmd install --prefix $v11 --no-save --ignore-scripts --no-audit --no-fund vscode-languageclient@11.0.0 vscode-languageserver@11.0.0 vscode-languageserver-textdocument@1.0.12 vscode-json-languageservice@5.6.4
$env:OXIDE_LANGUAGECLIENT_NODE = Join-Path $v9 'node_modules/vscode-languageclient'
$env:OXIDE_LANGUAGECLIENT_NEXT = Join-Path $v11 'node_modules/vscode-languageclient'
node tests/extension-host.cjs
node tests/extension-api-inventory.cjs --missing
~~~

The two language clients connect to in-memory protocol servers. A separate test uses the real Microsoft JSON language service for validation, completions, hover and formatting. The optional upstream suite transpiles seven built-in extensions into temporary workspaces and exercises Git Base, Search Result, References View, PHP Language Features, Extension Editing, IPYNB and PDF Preview. The PDF test checks HTML generation and document transport to a synthetic client. It does not evaluate browser rendering. PHP validation and notebook kernel execution remain disabled.

## Reading the inventory

[The checked-in report](extension-api-inventory.json) compares public runtime names and enum values with the pinned stable declaration file after enabling all [protocol features](../assets/bridge.md). The report includes a declaration digest after normalizing line endings to LF. To produce JSON use the --json argument. To measure a legacy single-document connection use --v1. The inventory excludes interfaces, overloads, proposed APIs and built-in commands. It checks class methods and static names by reflection, without instantiating each class. The counts measure discoverability only. They do not establish behavioral, visual or marketplace compatibility.

The native host runs local code with the current user's permissions. Its consent prompts cover requests routed through the bridge. They cannot isolate Node.js extensions from the operating system. Tree, review, source control and notebook actions use pickers. Browser previews require user approval and run separately. Use the independent [Workbench suite](../compatibility/test.mjs) to test the upstream desktop extension host.
