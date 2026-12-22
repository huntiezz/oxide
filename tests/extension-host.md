# Native extension host verification

Run the built-in checks from the Oxide project directory with a recent Node.js release. These checks use a synthetic workspace, fresh storage and fixture packages. They do not load installed extensions. They launch a local child process for each fixture. Some checks use a local loopback client for browser-preview messaging, a mock stdio debug adapter or a short local Node.js task. None requires an external service.

~~~powershell
node tests/extension-host.cjs
~~~

Native view checks exercise activity and Explorer contributions, menus, selection, icons, lazy loading, checkbox propagation and cancellation on hide. Notebook checks cover identity through reordering, explicit saves, output bytes, kernel completion, cancellation and stale controller rejection. Language provider checks include code lenses, inlay hints, inline snippets, partial acceptance, rejection, reference navigation and one-shot acceptance commands.

The suite exercises interactive Quick Pick and Input Box updates, password handling, output backpressure, terminal activation and resizing, debug console requests, language changes and dependencies supplied by metadata-only packages. Terminal checks cover environment review, opt-out protection and scope-specific variables. Chat checks cover review, cancellation, stale versions and application to native buffers.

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

## Encrypted storage tests

The production code uses the [desktop vault for each platform](../assets/bridge.md#encrypted-extension-storage). Rust tests compile the selected platform store type but use an isolated in-memory test store for all operations. They generate synthetic data in disposable directories and never open a user keychain. The tests exercise consent, encryption, key and profile separation, damaged or missing data, deletion and revocation. A live local Node extension exercises the Rust approval and request path.

~~~powershell
cargo test --locked --offline secret -- --include-ignored
node --test --test-name-pattern='extension secrets' tests/extension-host.cjs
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

## Optional upstream language extensions

With the pinned checkout's extension dependencies installed, set `OXIDE_OSS_ESBUILD` to an esbuild 0.28.1 package directory. The browser setup below also enables these tests by supplying `OXIDE_WEBVIEW_ESBUILD`. The suite bundles CSS, HTML, JSON and TypeScript Language Features plus Emmet into fresh temporary workspaces. It starts the actual IPC servers and tsserver and checks editor requests, including completion from contribution schemas and expansion of an Emmet snippet.

The test processes use disposable home folders, empty telemetry keys and a Node connection guard. Each test fails on attempted Node socket connections. The temporary TypeScript entry skips upstream online experiment initialization. Its language services use the unmodified pinned TypeScript library, with automatic type acquisition off. No Microsoft extension, license key or compiled fixture enters the application bundle.

## Optional Git integration

Set `OXIDE_GIT_FIXTURE` to an absolute Git executable path and supply the same pinned checkout and esbuild as above. The checkout needs the Git and Git Base extension dependencies. macOS also needs the compiled Release binding of `@vscode/fs-copyfile` for the Node version under test.

~~~powershell
$env:OXIDE_GIT_FIXTURE = (Get-Command git).Source
node --test --test-name-pattern='upstream Git publishes' tests/extension-host.cjs
~~~

The test compiles both extensions into a disposable workspace. It initializes its own repository, creates one empty commit using a fixture-only identity and loads the Git source control provider. The test invokes the provider’s real Stage Changes and Unstage Changes actions, checks the index after each and refreshes the view after adding a file. Git uses a disposable home, an empty template, no system configuration and only local file transport. The fixture has no remotes. The host blocks Node socket connections and uses empty extension telemetry keys.

## Optional comment review

Set `OXIDE_COMMENT_SAMPLE` to an isolated copy of the [Microsoft Comment API sample](https://github.com/microsoft/vscode-extension-samples/tree/452daedea4c24b92962feeefc18834fd28dce196/comment-sample) at the linked revision. The test verifies its source and manifest against pinned digests, transpiles the extension into a disposable workspace and exercises create, reply, edit, cancel, save, delete and drafts.

~~~powershell
node --test --test-name-pattern='upstream Comment API|native comments' tests/extension-host.cjs
~~~

For a live Rust UI test, compile that trusted sample to `out/extension.js` with its normal TypeScript build and run the command below. With no sample variable set this test uses a small disposable provider. It drives keyboard and mouse controls in a real test workbench and checks gutter annotations, the panel’s 22-pixel row spacing, filtering and cleanup.

~~~powershell
cargo test --locked --offline native_comments_live_host -- --ignored
~~~

To capture the sample, set `OXIDE_COMMENT_CAPTURE` to a new JSON file path before running the Node test. The test writes the reply snapshot, gutter data and extension icons once. With that variable set and `OXIDE_VISUAL_LIVE=1`, the `visual-tests` screenshot suite can render `Aurora-Comments` and `Aurora-CommentThread` from the saved response. The renderer never executes the sample.

## Optional browser integration

The synthetic preview tests above need no browser. To run real rendering checks, install Playwright 1.61.1 and esbuild 0.28.1 into a disposable tool directory. The pinned checkout needs `extensions/markdown-language-features` and `extensions/pdf-preview` dependencies. These checks build only temporary copies. They use fresh browser profiles and limit test-page network requests to the fixture's approved loopback origin.

~~~powershell
$browserTools = Join-Path $scratch 'browser-tools'
npm.cmd install --prefix $browserTools --no-save --ignore-scripts --no-audit --no-fund playwright@1.61.1 esbuild@0.28.1
$env:OXIDE_WEBVIEW_PLAYWRIGHT = Join-Path $browserTools 'node_modules/playwright'
$env:OXIDE_WEBVIEW_ESBUILD = Join-Path $browserTools 'node_modules/esbuild'
$env:PLAYWRIGHT_BROWSERS_PATH = Join-Path $scratch 'browsers'
node (Join-Path $env:OXIDE_WEBVIEW_PLAYWRIGHT 'cli.js') install chromium --only-shell
node (Join-Path $env:OXIDE_WEBVIEW_PLAYWRIGHT 'cli.js') install firefox
node --test --test-name-pattern='browser webview' tests/extension-host.cjs
~~~

Chromium runs a sample ES module with pointer, link, binary message, theme change and state restoration checks. A second test bundles Code OSS Markdown Language Features, removes its optional telemetry key to select the built-in null reporter, launches the bundled Markdown language server, opens an actual preview and verifies a changed heading. Firefox renders and zooms a one-page document with PDF Preview and PDF.js. The Chromium build used here fails to load module workers from opaque frames. The [web-platform test](https://github.com/web-platform-tests/wpt/pull/64316) documents that browser difference. Oxide retains the sandbox origin boundary.

## Reading the inventory

[The checked-in report](extension-api-inventory.json) compares public runtime names and enum values with the pinned stable declaration file after enabling all [protocol features](../assets/bridge.md). The report includes a declaration digest after normalizing line endings to LF. To produce JSON use the --json argument. To measure a legacy single-document connection use --v1. The inventory excludes interfaces, overloads, proposed APIs and built-in commands. It checks class methods and static names by reflection, without instantiating each class. The counts measure discoverability only. They do not establish behavioral, visual or marketplace compatibility.

The native host runs local code with the current user's permissions. Its consent prompts cover requests routed through the bridge. They cannot isolate Node.js extensions from the operating system. Contributed trees use native sidebars. IPYNB controllers can run cells in the visual notebook. Source control providers contribute native groups, resource actions and validated inputs. Comments use a native panel with thread navigation, reaction buttons and provider-defined reply and edit actions. Editor gutter markers open an existing thread or let you add a comment to an eligible line or range. Detached notebooks retain a picker workflow. Browser previews require user approval and run separately. Use the independent [Workbench suite](../compatibility/test.mjs) to test the upstream desktop extension host.
