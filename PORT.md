# Implementation map

Oxide 0.4 uses a Rust workspace and editor. The optional [Oxide Workbench](compatibility/README.md) is a separate build of [Code – OSS 1.151.1](https://github.com/microsoft/vscode/tree/5333c1dd678257d8b3d71cbd683e0923ad2d3d0d). This document separates the native implementation from the upstream compatibility path.

## Native implementation

| Area | Source | Behavior |
| --- | --- | --- |
| Window and layout | [Shell](src/shell.rs), [widgets](src/widgets.rs), [panel](src/panel.rs), [Explorer](src/workspace_ui.rs) | Native OpenGL workbench with custom window chrome, activity bar, Explorer, split views, status pickers, Quick Open, terminal and panel tabs |
| Text model | [Buffer](src/buffer.rs), [document](src/document.rs), [snippets](src/snippet.rs) | Rope-based text, multiple cursors, Unicode selections, grouped undo, CRLF and LF, UTF-8 and BOM-marked UTF-16, conflict detection and atomic save |
| Rendering | [Editor](src/editor.rs), [syntax](src/syntax.rs), [folding](src/folding.rs), [frame pacing](src/pacing.rs) | Visible rows, minimap, indentation and bracket guides, sticky headers, folding, smooth scrolling, typing motion, configurable scheduling |
| Appearance | [Themes](src/theme.rs), [Material](src/material.rs), [style](src/style.rs) | Code – OSS color data, additional theme palettes, Windows font selection and gamma adjustment, Material file icons, Codicons |
| Navigation | [Breadcrumbs](src/breadcrumbs.rs), [providers](src/provider.rs), [diagnostics](src/diagnostic_nav.rs) | Scoped symbols, file navigation, next problem, rename, definitions, references and fixes when a language provider supports them |
| Project | [Workspace](src/workspace.rs), [project](src/project.rs), [tasks](src/tasks.rs) | Multi-root membership, per-root ignore rules, file search, Git operations, task configuration and trust checks |
| Changes | [Find](src/widgets_find.rs), [excerpts](src/multi.rs), [diff](src/diff.rs) | Regex search, selection ranges, preserve case, single-line edits across files, batch replacement and comparison with saved content |
| Input | [Commands](src/commands.rs), [keymap](src/keymap.rs), [recorder](src/key_capture.rs), [Vim](src/vim.rs) | Native commands, keyboard shortcut recording, supported VS Code keybinding contexts and chords, Vim motions and text objects |
| Language tools | [Intelligence](src/intelligence.rs), [LSP](src/lsp.rs), [TypeScript](src/typescript.rs), [provider protocol](src/language_providers.rs) | Automatic tool discovery, incremental synchronization, UTF-16 conversion, stale response rejection, completion edits, mouse hover and navigation |
| Extension support | [Manager](src/extensions.rs), [registry](src/marketplace.rs), [VSIX](src/packages.rs), [bridge](assets/bridge.md) | Open VSX and local packages, enablement, commands, language contributions, prompts, views, extension output, PTYs and host-level APIs |
| Agent tools | [Registry](src/registry.rs), [ACP](src/acp.rs), [MCP](src/mcp.rs), [chat](src/agent_chat.rs) | Agent sessions, model and mode selection, permission prompts, MCP tools, resources, prompts and skill discovery |
| Packaging | [Release](release/package.py), [runtime](release/runtime.py), [desktop](compatibility/README.md) | Native bundles and separately installable upstream desktop |

## Where behavior differs

- **Rendering.** Native widgets use egui and epaint. The upstream workbench uses Electron, Chromium, DOM widgets and Monaco. Font hinting, subpixel antialiasing, IME integration, high-DPI behavior and accessibility can differ. The app has its own logo, release notes, profiles, agent controls and command set.
- **Extensions.** The native extension process is Node.js. The [runtime name inventory](tests/extension-api-inventory.json) checks that properties can be resolved against pinned upstream declarations. An available name does not prove that every overload, event ordering, plugin or UI surface behaves like upstream. See the [extension tests](tests/extension-host.md). The optional desktop provides the upstream implementation of the extension API.
- **Services.** Product-specific Microsoft services, Settings Sync, Visual Studio Marketplace access and bundled proprietary agents are outside this distribution. [Microsoft's FAQ](https://code.visualstudio.com/docs/supporting/faq) describes the difference between Code – OSS and Microsoft's branded product. Oxide uses Open VSX and local VSIX files. Some extensions are unavailable or depend on separate services.
- **Editing.** Syntax data, Vim support, custom editor rendering, complex language-server edits, debugging, remote development and notebook interfaces differ across the two runtimes. Native multi-file excerpts currently edit individual lines. Git operations and external tools depend on local installations and the active workspace.
- **Network.** Neither editor requires an analytics account. Network access is part of registry searches, downloads and remote provider connections. Third-party extensions and executables can use the network independently.

## Distribution boundary

Only the optional desktop recipe checks out and builds the full upstream Electron source. Native release packages include executable JavaScript language services and a Node runtime. Source notices identify the original components. The project is an independent editor with a compatibility option, and makes no claim of pixel-perfect or complete functional equivalence.
