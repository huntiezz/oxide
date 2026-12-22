# What developers wanted when they moved to Zed

Developers tend to describe the parts of an editor they feel every few seconds. How long does opening a second project take? Does the caret keep up with the keyboard? Is there a way to change the same line in five files without jumping between tabs?

The accounts below are individual experiences. They helped choose features. For measurements of Oxide itself, see [Verification](VERIFICATION.md).

| Reported experience | What to try in Oxide |
| --- | --- |
| [Tim Ritter](https://tim.cv/writing/why-i-switched-from-vscode-to-zed) wanted a lighter tool that opened quickly and stayed responsive. | Open a source file without a folder. The Rust [renderer](src/editor.rs) draws visible rows, caches text geometry and sends changed portions of the minimap to the GPU. [Frame pacing](src/pacing.rs) limits animation work. Keyboard input can request a frame immediately. |
| [Santiago Molina](https://medium.com/%40santi020k/why-i-moved-from-vs-code-based-editors-to-zed-da3acbf0ee66) describes switching among projects and choosing how to work with AI agents. | Use a multi-root workspace or separate windows. Choose a provider in [Chat](src/agent_chat.rs), inspect the launch details, and review requests before letting an agent use the editor's file operations. |
| [A macOS developer](https://dev.to/yash37158/why-i-shifted-from-vs-code-to-zed-on-mac-a-developers-story-38jp) describes memory pressure and battery drain. | Leave unnecessary tools disabled, enable the open-files-only TypeScript option in large workspaces, select a lower frame cap on battery and leave the editor idle between changes. No comparative battery result is available. |
| [Debba](https://dev.to/debba/from-vs-code-to-zed-building-a-freemarker-extension-because-i-needed-one-4hm9) found the speed attractive but needed an extension for a specific file format. | Browse real [Open VSX](https://open-vsx.org/) packages and inspect language associations and snippets. Use the optional [upstream workbench](compatibility/README.md) for APIs outside the native bridge. |
| [Zed's VS Code migration guide](https://zed.dev/docs/migrate/vs-code) emphasizes preserving habits and settings. | Import selected VS Code preferences, JSONC shortcuts and snippets. Open Keyboard Shortcuts to configure a command, or enable the native Vim mode. |

## Source and design references

- [VS Code 1.151](https://code.visualstudio.com/updates/v1_151) and the [pinned 1.151.1 source](https://github.com/microsoft/vscode/tree/5333c1dd678257d8b3d71cbd683e0923ad2d3d0d) informed the window layout, menus, theme data, editor interactions and language-service protocols. The visual comparison uses the same [Aurora](examples/aurora) project in the native renderer and the upstream workbench.
- [Zed multibuffers](https://zed.dev/docs/multibuffers) inspired [editable search excerpts](src/multi.rs). The example workflow is a single batch change with shared buffers and grouped undo. [Zed's diagnostics](https://zed.dev/docs/diagnostics) informed the inline messages and next-problem navigation.
- The [Agent Client Protocol](https://agentclientprotocol.com/), [Zed external agent guide](https://zed.dev/docs/ai/external-agents), [Zed's ACP transport](https://github.com/zed-industries/zed/blob/424843ec7fd80495be12ed3d7daaa4f4dbc4dacf/crates/agent_servers/src/acp/transport.rs), [registry store](https://github.com/zed-industries/zed/blob/424843ec7fd80495be12ed3d7daaa4f4dbc4dacf/crates/project/src/agent_registry_store.rs) and [skill discovery](https://github.com/zed-industries/zed/blob/424843ec7fd80495be12ed3d7daaa4f4dbc4dacf/crates/agent_skills/README.md) informed the design. Oxide has its own [Rust protocol client](src/acp.rs), [permission handling](src/agent_permissions.rs), [catalog readers](src/registry.rs) and [MCP client](src/mcp.rs).
- The site draws on the strong typography, restrained navigation, accent buttons and dark colors of [Vanta](https://vantaboosts.com/). Its dotted map is built from public-domain Natural Earth data. The [site credits](site/credits.txt) identify the assets. The views show the actual application running a small example project.

## How to compare the editors

For a useful performance comparison, keep the same machine, power mode, display, font size, project, extensions and language tools. Record cold and warm starts separately. Distinguish application redraws, presented frames and input-to-display latency. A high update rate alone does not establish lower latency, memory use or power consumption.
