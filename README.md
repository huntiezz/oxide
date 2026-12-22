<p align="center">
  <img src="assets/oxide.png" width="82" height="82" alt="Oxide">
</p>

<h1 align="center">Oxide</h1>
<p align="center">A native Rust code editor with a familiar workbench, editable search results and a choice of coding agents.</p>
<p align="center">
  <a href="https://oxide-editor.vercel.app">Website</a> ·
  <a href="https://github.com/huntiezz/oxide/releases">Downloads</a> ·
  <a href="https://oxide-editor.vercel.app/docs">Docs</a> ·
  <a href="PORT.md">Compatibility</a> ·
  <a href="VERIFICATION.md">Tests</a> ·
  <a href="https://github.com/huntiezz/oxide/issues">Issues</a>
</p>

I started Oxide as a fun vibe coding project to see how far I could get building a code editor with AI. It’s an experiment, and I’m sharing the code as I go.

![Oxide editing the included Aurora TypeScript example in Dark 2026](site/assets/previews/editor.webp)

Open the [Aurora example](examples/aurora), put your cursor inside a method and follow its symbol in the breadcrumbs. Type `this.frames.` inside `Timeline.tick` for TypeScript completions. Search for `point` and choose **Open in Editor** to edit the matching lines across both files.

Oxide uses Rust for the window, editor, workspace, terminal, search, agent clients and workbench controls. The desktop packages include a Node.js runtime for JavaScript extensions and language tools. The optional [Oxide Workbench](compatibility/README.md) runs the upstream Code – OSS desktop application for extensions that need its full host. These are separate processes with separate profiles. See [what is implemented](PORT.md) before switching a project.

## Try these workflows

- Open an [EXE or ZIP](https://oxide-editor.vercel.app/docs/binary), select **Binary** and jump to a byte offset. Inspecting a file leaves it unchanged.
- Compare the Git index with the working tree in two synchronized panes. Check the [commit graph](https://oxide-editor.vercel.app/docs/source-control) before switching branches.
- Edit the same file from a search excerpt and a split editor. Both views use the same buffer.
- Choose an external coding agent, inspect its proposed edits and decide which MCP tools it can run.

## Install

Choose an installer or portable package from [Releases](https://github.com/huntiezz/oxide/releases). Compare its SHA-256 digest with `SHA256SUMS.txt`. Keep the included `runtime` directory with the editor.

| System | Start Oxide |
| --- | --- |
| Windows x64 | Run `Oxide-Windows-x64-Setup.exe` or extract the ZIP and open `Oxide\oxide.exe`. |
| Linux x64 or arm64 | Install the matching `.deb` with `sudo apt install ./Oxide-Linux-x64.deb` (use `arm64` for ARM), or extract the tarball and run `./Oxide/oxide`. An OpenGL-capable X11 or Wayland desktop is required. |
| macOS Apple silicon or Intel | Open the matching `.pkg` installer, or extract the ZIP and place `Oxide.app` in Applications. |

The Windows binaries are unsigned. The macOS application is ad hoc signed and has no Apple notarization. Build from source if your system requires a locally trusted build. Git actions require Git on the executable search path.

Choose **File → Open Folder** or pass a folder, a `.code-workspace` file or one or more files on the command line. In a checkout, run `cargo run --locked --release -- examples/aurora examples/aurora/src/animation.ts`. An empty window starts with the Explorer and local release notes or Welcome.

New folders start in Restricted Mode. Use **Manage** in the banner to review trust before starting a terminal, running tasks, enabling extension code, connecting agents or launching workspace tools. Only trust projects whose contents you know. Dismissing the banner keeps the restrictions.

## Workbench

- **Move an existing setup.** Run **Import VS Code Settings**, **Import VS Code Keyboard Shortcuts** or **Import Snippets** in the Command Palette. Select the corresponding JSON or JSONC file. Imports copy supported preferences, commands and snippets into the Oxide profile. Your original settings remain in place.
- **Pick a theme.** Press `Ctrl+K Ctrl+T` to preview 46 bundled themes, including Dark 2026, Light 2026, Catppuccin, Dracula and Tokyo Night. Material file and folder icons are enabled by default. Windows uses system Segoe UI and Consolas. Other platforms use available native fonts.
- **Edit across files.** Use `Ctrl+Shift+F`, then **Open in Editor**. Excerpts share their buffers with open tabs. A batch replacement can be undone together. Review dirty files first. Saving in this view writes all participating changes, including earlier edits in those files.
- **Check a change.** Run **File: Compare Active File with Saved** to inspect additions and removals. Git actions include staging, unstaging, diffs, file history and line blame. The Problems panel groups diagnostics and jumps to source.
- **Tune motion.** The default animation limit is 480 FPS. Choose a lower cap, Uncapped, VSync or reduced motion in Settings. Input can request the next frame immediately. The optional FPS meter counts application redraws during motion. Hardware, display refresh and compositor timing limit the frames you see.
- **Use the terminal and panels.** The native PTY runs tasks in fresh sessions. Output and Debug Console can display extension messages. Ports can map an explicit local service to a second loopback port until you close the route or the window.

| Action | Windows and Linux |
| --- | --- |
| Command Palette • Quick Open | `Ctrl+Shift+P` or `F1` • `Ctrl+P` |
| Open file • Open folder | `Ctrl+O` • `Ctrl+K Ctrl+O` |
| Go to a line • symbol • breadcrumbs | `Ctrl+G` • `Ctrl+Shift+O` • `Ctrl+Shift+.` |
| Change language • Keyboard Shortcuts | `Ctrl+K M` • `Ctrl+K Ctrl+S` |
| Go to definition • Rename • Quick Fix | `F12` • `F2` • `Ctrl+.` |
| Add cursor • select next occurrence | `Ctrl+Alt+Up/Down` • `Ctrl+D` |
| Move lines • duplicate lines | `Alt+Up/Down` • `Shift+Alt+Up/Down` |
| Find • replace • project search | `Ctrl+F` • `Ctrl+H` • `Ctrl+Shift+F` |
| Fold • unfold • fold all | `Ctrl+Shift+[` • `Ctrl+Shift+]` • `Ctrl+K Ctrl+0` |
| Next problem • previous problem | `F8` • `Shift+F8` |
| Problems • Output • Debug Console | `Ctrl+Shift+M` • `Ctrl+Shift+U` • `Ctrl+Shift+Y` |
| Toggle panel • run task | `Ctrl+J` • `Ctrl+Shift+B` |
| Extensions • Source Control | `Ctrl+Shift+X` • `Ctrl+Shift+G` |
| Chat • Ask about selection | `Ctrl+Alt+I` • `Ctrl+I` |

## Automatic IntelliSense

The packaged builds include [TypeScript](https://github.com/microsoft/TypeScript) and the CSS, HTML and JSON language servers from [Code – OSS 1.151.1](https://github.com/microsoft/vscode/tree/5333c1dd678257d8b3d71cbd683e0923ad2d3d0d). Open a supported file and type. Use `Ctrl+Space` to request suggestions and `Ctrl+Shift+Space` for parameter hints. Save a new file under the correct extension so the server can resolve its imports. Language services operate on unsaved edits after opening the file.

Install `rust-analyzer` for Rust or configure an installed language server in **Language Tools**. A local server and a trusted workspace are required for project-aware operations. Local word and snippet suggestions work without a running server. Server capabilities determine whether definitions, references, rename, symbols, signature help, formatting or edits are available. For large TypeScript workspaces the editor starts with partial analysis and can upgrade when indexing completes.

![A real TypeScript completion list in the native editor](site/assets/previews/completions.webp)

## Extensions

Open **Extensions** and type a query to search [Open VSX](https://open-vsx.org/). After a short pause the query goes to the registry. Press Enter to search immediately. Use `@installed`, `@enabled`, `@disabled`, `@oxide` or `@vscode` for local filtering. The package page shows the README, features, versions and publisher metadata. **Install from VSIX** accepts a local file, including the [sample extension](examples/hello-oxide-1.0.0.vsix).

Oxide installs native-host packages disabled. Inspect the publisher and code before enabling them. An extension executes under your account with access to local files and the network. The extension host is not a security sandbox. Oxide manages its own installation and enablement separately from your VS Code installation.

The [native bridge](assets/bridge.md) supports a growing subset of the VS Code API. For upstream webviews, notebooks, custom editors, advanced debugger extensions and other APIs, extract the matching [Workbench](compatibility/README.md) package beside the native executable and choose **Extensions: Open Oxide Workbench**. The optional runtime uses Electron and the upstream Node extension host. Some extensions depend on vendor services, accounts or distribution-specific licenses. Microsoft documents [marketplace access for Code – OSS derivatives](https://code.visualstudio.com/docs/supporting/faq#_can-i-use-extensions-from-the-visual-studio-marketplace-in-a-derivative-product-based-on-code-oss).

## Agents, MCP and skills

1. Open Chat with `Ctrl+Alt+I` or choose **Chat: Browse Agent Registry**. Pick an [ACP](https://agentclientprotocol.com/) agent or a local executable. Review the launch command and map required variables to environment variable names. Sign in with the selected provider if required.
2. Connect explicitly to start the process. Choose an available model or mode, follow streamed responses and inspect file and tool requests before approving. `Ctrl+I` opens a question with the current selection. Agent support for session history, tools, modes and resuming varies.
3. Choose **MCP: Browse Server Registry** to inspect [MCP servers](https://registry.modelcontextprotocol.io/). Review the executable or endpoint and inputs, then connect. **MCP: Show Tools, Prompts and Resources** lists capabilities advertised by the server.
4. Choose **Chat: Browse Skills** to search [skills.sh](https://skills.sh/). Read the instruction file before installing. The skills view also discovers local `SKILL.md` files under supported project and personal skill directories.

Running an agent or MCP server gives that program the permissions of your user account. Its own code can make requests or read files directly. The review dialog only covers operations the program asks Oxide to perform. A model provider may charge for use and receive your prompts, selected code or tool results.

![The native agent registry](site/assets/previews/agents.webp)

## Privacy

Oxide includes no built-in editor analytics or crash reporting. The product site serves its assets locally. The editor makes network requests for actions such as registry browsing, package installation and agent connections. Extensions, language tools, agents, package managers and servers control their own networking. See the [Workbench privacy notes](compatibility/README.md#extensions-and-privacy) for its separate configuration.

## Build and test

Use current stable Rust with Cargo, Git and a native linker. The release scripts also require Python 3.11 or newer. Windows needs Visual Studio C++ Build Tools and the Windows SDK. On Linux install a C/C++ toolchain, pkg-config, X11, Wayland, xkbcommon and OpenGL development headers. macOS needs Xcode Command Line Tools.

```sh
cargo test --locked
cargo build --locked --release
node --test tests/extension-host.cjs
```

The minimal binary can use system tools. On Windows run `.\build.ps1`. On Linux or macOS run `bash build.sh`. To bundle the pinned runtime and exercise its integration tests, follow the [native release workflow](.github/workflows/build.yml). The [verification guide](VERIFICATION.md) describes the covered cases and the remaining limits.

## Update the changelog

Edit [docs/changelog.mdx](https://github.com/huntiezz/oxide/edit/main/docs/changelog.mdx). The desktop editor embeds the first paragraph of the newest update at build time. The website and Mintlify display the full guide.

In a Python environment with `mistune==3.4.0`, run `python release/render_docs.py` from the repository root to regenerate the static pages and their search index. Review the changes in `site/` before deploying. Publish the contents of `docs/` separately to Mintlify.

## Source and credits

The source is available under the [MIT license](LICENSE.txt). See [third-party notices](THIRD-PARTY-NOTICES.txt), [theme credits](assets/themes/NOTICE.md), the [implementation map](PORT.md), and the [research behind the editing workflows](RESEARCH.md). The [website](site) is static HTML, CSS, JavaScript and SVG, with screenshots from Oxide’s real renderer.

Oxide is an independent project. VS Code, Visual Studio Code and Zed are names of their respective owners.
