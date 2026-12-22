# Native extension host protocol

The Rust workbench starts this child only for explicitly enabled packages in a trusted workspace. JavaScript runs with the local user's permissions. The bridge does not sandbox extension code. Extension output is separated from a local UTF-8 JSON Lines pipe. Each message contains an `op`. Rust limits received lines to 8 MiB. The optional browser preview uses an ephemeral IPv4 loopback server. The host has no built-in telemetry, account service or network model. Third-party packages can perform their own I/O.

## Core transport

The host runs alongside `extension-types.cjs`, `extension-workspace.cjs`, `extension-providers.cjs`, `extension-tasks.cjs`, `extension-testing.cjs`, `extension-debug.cjs`, `extension-webview.cjs` and `extension-chat.cjs`. Its `env.appRoot` is this runtime directory. A local `product.json` identifies Oxide, the compatible API version 1.151.1, the native Oxide version and disabled telemetry. The test harness supplies its own isolated runtime.

- Rust sends `start` once with absolute `root` and `storage` directories, an `extensions` array of `{id, dir}` values and `document` or null. Optional `prompts: true` enables interactive prompts. `features` is an optional array of supported protocol additions.
- Optional `portable`, `newInstall`, `language`, `shell`, `folders` and `workspaceFile` fields on `start` describe the local environment. A `configuration` event updates settings and optionally the shell path. A `save` event can include the saved document's `path`.
- The host publishes `commands` with `commands: [{id,title}]`. It sends `ready` after startup activation. Rust sends `command` with `id` and optional `args`.
- Rust sends `sync` with an active `document` or null. Each document includes `path`, `version`, `language`, `anchor`, `head`, `dirty`, `tabSize`, `insertSpaces` and `text`. Selection-only updates may omit text for the same path and version. `save` signals a completed save. Optional `uri`, `title` and `readOnly` describe virtual documents.
- Offsets count UTF-16 code units in the exact snapshot text. Line and column pairs are zero based. Workbench replies that depend on a specific document carry its original `path` and `version`. Rust validates both and rejects stale edits. Rust owns undo history and disk conflicts.
- The host sends `message` with `level` and `text`, `status` with `text`, and `diagnostics` with `items: [{start,end,severity,message}]`. Diagnostic severities and completion kinds follow one-based LSP values on the wire.
- Interactive host requests carry a numeric `key`. Rust replies with `{op:"reply",key,value}`, optionally with `error` for a rejected operation. A `prompt` carries a `kind` of `pick` or `input`, plus `title`, `placeholder`, `value` and `items`. Reply with a zero-based index, input string or null to cancel.
- The host emits `edit` with `edits: [{start,end,text}]`, `snippet` with `start,end,text`, or `select` with `anchor,head`. All ranges refer to the unchanged snapshot. `definition` supplies an absolute `target`, `line` and `column`.

## Negotiated features

The full flag list is `tabs`, `document`, `workspaceEdits`, `editAck`, `saveAs`, `dialogs`, `decorations`, `clipboard`, `terminals`, `taskApproval`, `windowState`, `fileDecorations`, `contexts`, `reveal`, `webviewPreview`, `external`, `chat` and `workspaceFolders`. Set `prompts: true` separately.

Without any flags the original single-document protocol remains available. For operations with an acknowledgement, Rust sends updated snapshots before the boolean reply. The host processes those snapshots while an extension is awaiting a result.

| Feature | Behavior |
|---|---|
| `tabs` | Rust sends `{op:"tabs",active:path-or-null,tabs:[{path,title,dirty,version,language?,text?,uri?,readOnly?}]}`. The active document still comes from sync. Include inactive text on change up to a 4 MiB aggregate budget. Omit unchanged text. Stale inactive text is discarded on version change. |
| `document` | The host sends `{op:"document",key,action,path,version?,uri?,title?,text?,language?,readOnly?,line?,column?}`. Actions are `open`, `save`, `close`, `virtual` or `refresh`. File paths are absolute. Untitled and virtual documents use their URI string as a stable path. Opening or closing must respect dirty buffers. Refresh is for read-only provider content. |
| `workspaceEdits` | The host sends `{op:"workspaceEdits",key,documents:[{path,version?,text?,edits}]}`. For an open file, version must match. For an unopened file, compare the raw decoded text including CRLF but excluding any leading encoding BOM. Validate all changes before updating any buffers. |
| `saveAs` | Enables the `saveAs` action of `document`. Send the updated tab list, active document and a save event with the resulting path before acknowledging success. |
| `dialogs` | `{op:"dialog",key,kind:"open" or "save",title,defaultPath?,files,folders,multiple,filters}` requests a local file or folder picker. Reply with an absolute path, an array of absolute paths or null to cancel. |
| `decorations` | `{op:"decorations",path,version,key,style,ranges:[{start,end}]}` replaces one decoration layer on the current document. An empty array clears the layer. The string key is scoped to the host process. Styles may include color, backgroundColor, fontStyle, fontWeight, opacity, textDecoration and isWholeLine. Discard stale layers after a text change or editor switch. |
| `clipboard` | `{op:"clipboard",key,extension,action:"read" or "write",text?}` requests a user-approved clipboard operation. The extension name is an advisory label. Reply with the string for an approved read or true for an approved write. Return null or false for denial. No clipboard access is performed on startup by the host. |
| `editAck` | Host `edit` and `snippet` requests include a key. Resolve the extension promise with true only if Rust applied the change. |
| `contexts` | The host sends `{op:"context",key,value}` for custom extension shortcut contexts. Values are booleans, strings, numbers or null for removal. Keep built-in editor context precedence. This string key does not require an acknowledgement. |
| `reveal` | The host sends `{op:"reveal",key,action:"explorer",path}` or `{op:"reveal",key,action:"range",path,version,start,end,mode}`. Check the workspace and document version. Reply with a boolean. Modes 0–3 mean default, center, center if outside and top. |
| `terminals` | `{op:"terminal",key,id,action,extension,name?,cwd?,shellPath?,shellArgs?,preserveFocus?,text?,addNewLine?}` requests an operation on a host-created terminal. Actions are `create`, `show`, `hide`, `send` or `dispose`. Prompt before creation and sending text. Reply with true on success, optionally `{pid}` on creation. Rust sends `{op:"terminalClosed",id,exitCode?,reason?}`. Terminal output is not forwarded to the host. |
| `taskApproval` | `{op:"taskApproval",key,extension,mode,name,program,args,cwd}` requests permission for one task. Show the complete program, arguments and working directory. Only an explicit true reply launches a process, shell or custom task. Task processes are managed in Node. Environment overrides are rejected. |
| `windowState` | Rust sends `{op:"windowState",focused,active}` on focus and activity changes. |
| `fileDecorations` | Rust sends `{op:"fileDecorations",paths}` for visible local Explorer entries. The host replies with `{op:"fileDecorations",items:[{path,badge?,tooltip?,color?}]}` after a change. Treat this as a replacement set. |
| `workspaceFolders` | Rust supplies trusted `folders:[{path,name}]` and an optional `workspaceFile` on start. The host submits `{op:"workspaceFolders",key,extension,start,deleteCount,folders:[{path,name?}]}`. Rust checks trust and obtains confirmation. On success send a full `{op:"folders",folders,workspaceFile}` snapshot before acknowledging. Rejection leaves membership unchanged. |
| `webviewPreview` | `{op:"preview",key,title,extension,url}` requests an approved browser preview. Only accept `http://127.0.0.1:<ephemeral port>/#<64 hex characters>`. Never display or log the fragment. Rust opens the URL only after approval. Reply true after opening, false on denial. |
| `external` | `{op:"external",key,extension,url}` requests explicit approval to open HTTPS without embedded credentials. Reply with a boolean. Internal Oxide URI handlers use the host picker. |
| `chat` | `{op:"chatResult",turn,extension,role,text,done}` replaces the current text for this turn and role. A user message is complete in one event. The assistant message can have multiple snapshots. To start, send `{op:"command",id:"oxide.chat.ask",args:[prompt]}`. Model requests and tool invocations require approval. |

## Trust and lifetime

The host provides two independent random UUID strings for `env.machineId` and `env.sessionId`. Each changes on every host restart. The host neither saves them nor includes them in outgoing messages. Extensions that expect a permanent device ID may treat a new process as a new installation. Packages can read these values and can independently store or transmit them. Telemetry and crash reporting remain disabled in the host.

Only the native workbench may approve new folders. Publishing an updated folder list changes search roots, folder settings and file access. If the primary folder changes, restart with the approved root. Keep the existing storage anchor until restart. The per-project storage directory uses the first 24 hex digits of SHA-256 over the launch identity. A single folder uses its original absolute path. A saved workspace uses its canonical file URI. Unsaved multi-root workspaces use `multi:` followed by a JSON array of canonical folder URIs in order.

The host stores global extension state at `global/<extension-id>/state.json` and workspace extension state at `workspace/<project-key>/<extension-id>/state.json` under the supplied storage directory. Folder-specific settings use `workspace/<project-key>/folders/<folder-key>/settings.json`. IDs are lowercase. The host keeps account sessions, test results, chat context and webview state out of these files.

Debug sessions require approval of the resolved launch configuration. A local stdio adapter requires a second approval of its exact process and arguments. Debug server and named-pipe connections are unsupported. Browser previews use a sandboxed frame with local resource roots. The loopback listener closes on denial, timeout, disposal or host shutdown. The host provides no OS sandbox for installed code.

## Language features

Rust sends a provider operation and an `offset` in the active document. Core operations are `complete`, `hover`, `signature`, `definition` and `format`. Responses use `complete` with an `items` array, `hover` with `text`, `definition` or `edit`. Additional operations are `references`, `implementation`, `typeDefinition`, `declaration`, `symbols`, `rename`, `codeActions` and `formatSelection`. The latter operations can use existing prompt, edit, selection and navigation messages. Native support differs from the JavaScript extension APIs that call language providers programmatically.

Completion items can include `start`, `end`, `insertEnd`, `additionalEdits: [{start,end,text}]`, `filterText`, `sortText`, `preselect` and `acceptKey`. Insert mode uses the range from start through insertEnd when present, with end reserved for replace mode. All ends are exclusive UTF-16 offsets. Apply additional edits and the selected completion as one operation against the original snapshot. A successful acceptance with an opaque acceptKey requires a sync of the changed document followed by `{op:"completionAccepted",key:acceptKey}` to the same host process. Keys expire after 90 seconds and can run at most once. Command objects and their original arguments remain in the host.

