//! Stdio Language Server Protocol client. The UI speaks zero-based
//! Unicode scalar offsets, the protocol uses UTF-16 code units.

use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use url::Url;

#[path = "completion.rs"]
pub(crate) mod completion;
#[path = "language_providers.rs"]
pub(crate) mod providers;
pub use providers::{EditAction, FileEdit, Provider, ProviderRequest, ProviderResult, Target};

/// Conventional software installations only. In restricted mode we must not
/// search the working directory, PATH, workspace packages or project shims.
pub(crate) fn installed_file(base: &Path, relative: &str) -> Option<PathBuf> {
    let candidate = base.join(relative);
    (base.is_absolute()
        && candidate.is_file()
        && candidate
            .canonicalize()
            .ok()?
            .starts_with(base.canonicalize().ok()?))
    .then_some(candidate)
}

#[cfg(windows)]
fn system_programs() -> Vec<PathBuf> {
    let mut system: Vec<_> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect();
    system.dedup();
    system
}

/// Only the runtime shipped with this binary. Never discover an executable
/// by searching a user's open folder or a workspace's node_modules.
pub(crate) fn runtime_file(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    #[cfg(target_os = "macos")]
    let dir = if dir.ends_with("Contents/MacOS") {
        dir.parent()?.join("Resources")
    } else {
        dir.to_path_buf()
    };
    let runtime = dir.join("runtime");
    if !runtime
        .canonicalize()
        .ok()?
        .starts_with(dir.canonicalize().ok()?)
    {
        return None;
    }
    installed_file(&runtime, "provenance.json")?;
    installed_file(&runtime, name)
}
pub(crate) fn node() -> Option<PathBuf> {
    runtime_file(if cfg!(windows) {
        "node.exe"
    } else {
        "bin/node"
    })
    .or_else(system_node)
}

#[cfg(windows)]
fn system_node() -> Option<PathBuf> {
    system_programs()
        .iter()
        .find_map(|p| installed_file(p, "nodejs/node.exe"))
}

#[cfg(not(windows))]
fn system_node() -> Option<PathBuf> {
    let home = std::env::home_dir();
    // Honor an active nvm runtime only under its normal installation root.
    if let Some(home) = &home
        && let Some(bin) = std::env::var_os("NVM_BIN").map(PathBuf::from)
    {
        let nvm = home.join(".nvm/versions/node");
        if let Ok(rel) = bin.strip_prefix(&nvm)
            && let Some(node) = installed_file(&nvm, rel.join("node").to_str()?)
        {
            return Some(node);
        }
    }
    ["/opt/homebrew", "/usr/local", "/usr", "/opt/node"]
        .into_iter()
        .map(PathBuf::from)
        .chain(home.map(|p| p.join(".local")))
        .find_map(|p| installed_file(&p, "bin/node"))
}

#[cfg(windows)]
fn code_directories() -> Vec<PathBuf> {
    let user = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Programs"));
    let mut directories = Vec::new();
    for base in user.into_iter().chain(system_programs()) {
        for (folder, exe) in [
            ("Microsoft VS Code", "Code.exe"),
            ("Microsoft VS Code Insiders", "Code - Insiders.exe"),
        ] {
            let dir = base.join(folder);
            if !dir.join(exe).is_file() {
                continue;
            }
            directories.push(dir.join("resources/app"));
            // Newer VS Code packages keep resources under a build hash.
            directories.extend(
                std::fs::read_dir(&dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .take(128)
                    .filter(|entry| {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        (7..=40).contains(&name.len())
                            && name.bytes().all(|b| b.is_ascii_hexdigit())
                            && entry.file_type().is_ok_and(|t| t.is_dir())
                    })
                    .map(|entry| entry.path().join("resources/app")),
            );
        }
    }
    directories
}

#[cfg(target_os = "macos")]
fn code_directories() -> Vec<PathBuf> {
    std::iter::once(PathBuf::from("/Applications"))
        .chain(std::env::home_dir().map(|home| home.join("Applications")))
        .flat_map(|base| {
            [
                "Visual Studio Code.app",
                "Visual Studio Code - Insiders.app",
                "VSCodium.app",
                "Code - OSS.app",
            ]
            .into_iter()
            .map(move |name| base.join(name).join("Contents/Resources/app"))
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn code_directories() -> Vec<PathBuf> {
    let flatpak = "flatpak/app/com.visualstudio.code/current/active/files/extra/vscode";
    [
        "/usr/share/code",
        "/usr/share/code-insiders",
        "/usr/share/code-oss",
        "/usr/lib/code",
        "/usr/lib/code-oss",
        "/usr/share/codium",
        "/opt/visual-studio-code",
        "/opt/visual-studio-code-insiders",
        "/opt/vscodium",
        "/snap/code/current/usr/share/code",
        "/snap/code-insiders/current/usr/share/code-insiders",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain([Path::new("/var/lib").join(flatpak)])
    .chain(std::env::home_dir().map(|home| home.join(".local/share").join(flatpak)))
    .map(|dir| dir.join("resources/app"))
    .collect()
}

pub(crate) fn code_script(names: &[&str]) -> Option<PathBuf> {
    code_directories()
        .into_iter()
        .flat_map(|base| {
            names
                .iter()
                .filter_map(move |relative| installed_file(&base, relative))
        })
        .max_by_key(|file| file.metadata().and_then(|m| m.modified()).ok())
}

pub fn bundled(ext: &str) -> Option<(PathBuf, Vec<String>)> {
    let language = match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "css" | "less" | "scss" => "css",
        "htm" | "html" => "html",
        "json" | "jsonc" => "json",
        _ => return None,
    };
    let relative =
        format!("extensions/{language}-language-features/server/dist/node/{language}ServerMain.js");
    let script = runtime_file(&relative).or_else(|| code_script(&[&relative]))?;
    Some((node()?, vec![script.to_str()?.to_owned(), "--stdio".into()]))
}

fn rust_options() -> Value {
    json!({
        "checkOnSave": false,
        "procMacro": {"enable":false},
        "cargo": {
            "buildScripts":{"enable":false,"rebuildOnSave":false},
            "metadataExtraArgs":["--offline"],
            "extraEnv":{"CARGO_NET_OFFLINE":"true"}
        }
    })
}

fn initialization_options(rust: bool, args: &[String]) -> Value {
    if rust {
        return rust_options();
    }
    let script = args
        .first()
        .and_then(|s| Path::new(s).file_name()?.to_str());
    if matches!(
        script,
        Some("htmlServerMain.js" | "cssServerMain.js" | "jsonServerMain.js")
    ) {
        // VS Code's JSON service otherwise handles HTTP(S) schema URLs itself.
        // Only allow worker-owned file requests. Unhandled requests are declined.
        return json!({"provideFormatter":true, "handledSchemas":["file"], "handledSchemaProtocols":["file"]});
    }
    Value::Null
}

fn configure_rust(cmd: &mut Command, exe: &Path) {
    cmd.env("CARGO_NET_OFFLINE", "true");
    let Some(bin) = exe.parent().filter(|p| p.is_absolute()) else {
        return;
    };
    let cargo = bin.join(format!("cargo{}", std::env::consts::EXE_SUFFIX));
    let rustc = bin.join(format!("rustc{}", std::env::consts::EXE_SUFFIX));
    if cargo.is_file() || rustc.is_file() {
        let current = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) = std::env::join_paths(
            std::iter::once(bin.to_owned()).chain(std::env::split_paths(&current)),
        ) {
            cmd.env("PATH", path);
        }
        if cargo.is_file() {
            cmd.env("CARGO", cargo);
        }
        if rustc.is_file() {
            cmd.env("RUSTC", rustc);
        }
    }
    // Keep an isolated, unpacked toolchain on its own cached dependencies.
    // Standard user toolchains use .rustup and .cargo, which remain untouched.
    if let Some(toolchains) = bin.ancestors().nth(2)
        && toolchains.ends_with("rustup/toolchains")
        && let Some(rustup) = toolchains.parent()
        && let Some(work) = rustup.parent()
        && work.join("cargo/registry").is_dir()
    {
        cmd.env("RUSTUP_HOME", rustup)
            .env("CARGO_HOME", work.join("cargo"));
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub source: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub severity: u8,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Completion {
    pub label: String,
    pub detail: String,
    pub insert: String,
    /// One-based LSP CompletionItemKind.
    pub kind: u32,
    pub documentation: String,
    /// If true, pass the insert text to the snippet parser before editing.
    pub snippet: bool,
    pub(crate) edit: Option<Box<completion::Plan>>,
}

/// The UI needs real argument offsets, not a split on commas. Generic
/// types, destructuring and function literals all contain nested commas.
#[derive(Clone, Debug)]
pub struct Signature {
    pub label: String,
    pub argument: Option<std::ops::Range<usize>>,
    pub parameter: String,
    pub documentation: String,
}
#[derive(Clone, Debug)]
pub struct SignatureHelp {
    pub items: Vec<Signature>,
    pub selected: usize,
}
impl SignatureHelp {
    pub fn active(&self) -> &Signature {
        &self.items[self.selected]
    }
    pub fn text(&self) -> String {
        let item = self.active();
        let mut text = if self.items.len() > 1 {
            format!("{}/{}  {}", self.selected + 1, self.items.len(), item.label)
        } else {
            item.label.clone()
        };
        for extra in [&item.parameter, &item.documentation] {
            if !extra.is_empty() {
                text.push_str("\n\n");
                text.push_str(extra);
            }
        }
        text
    }
    pub fn cycle(&mut self, delta: isize) {
        self.selected =
            (self.selected as isize + delta).rem_euclid(self.items.len() as isize) as usize;
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Verbosity {
    pub level: u8,
    pub more: bool,
    pub less: bool,
    pub extension: bool,
}

#[derive(Debug)]
pub enum Event {
    Status(String),
    Diagnostics(PathBuf, Vec<Diagnostic>),
    Semantic(
        PathBuf,
        crate::semantic::Request,
        Option<crate::semantic::Data>,
    ),
    RefreshTokens,
    RefreshAnnotations(bool),
    InlineReady,
    Inline(PathBuf, crate::inline::Request, Vec<Completion>),
    Annotations(
        PathBuf,
        crate::annotations::Request,
        crate::annotations::Data,
    ),
    Highlights(
        PathBuf,
        crate::document_highlights::Request,
        Option<Vec<crate::document_highlights::Mark>>,
        Option<Vec<crate::document_highlights::Mark>>,
    ),
    Completions(Vec<Completion>),
    Resolved(PathBuf, u64, Option<completion::Detail>),
    Definition(PathBuf, usize, usize),
    Provider(PathBuf, u64, ProviderResult),
    Formatted(PathBuf, String),
    Hover(PathBuf, usize, usize, String, Option<Verbosity>),
    Signature(PathBuf, u64, Option<SignatureHelp>),
    Stopped(String),
}

enum Action {
    Sync(PathBuf, String, String),
    Close(PathBuf),
    Query(Query, PathBuf),
    LensReferences(PathBuf, ProviderRequest, Value),
    Message(Value),
    Failed(String),
    Stop,
}

enum Query {
    Inline(crate::inline::Request),
    Inlays(crate::annotations::Request),
    Lenses(crate::annotations::Request),
    LensDetail(Box<crate::annotations::Batch>),
    Provider(ProviderRequest),
    Complete(usize, usize, u64),
    Resolve(completion::Resolver),
    Tokens(crate::semantic::Request),
    Highlights(crate::document_highlights::Request),
    Accepted(Value),
    Definition(usize, usize),
    Hover(usize, usize),
    Signature(usize, usize, u64),
    Format {
        tab_size: usize,
        insert_spaces: bool,
    },
}

pub struct Client {
    tx: Sender<Action>,
    events: Receiver<Event>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServiceKind {
    Local,
    Web,
    Luau,
}

impl Client {
    pub fn start(executable: &Path, args: &[String], root: &Path, ctx: &egui::Context) -> Self {
        Self::spawn(executable, args, root, ctx, ServiceKind::Local)
    }

    pub fn start_web(node: &Path, args: &[String], root: &Path, ctx: &egui::Context) -> Self {
        Self::spawn(node, args, root, ctx, ServiceKind::Web)
    }

    pub fn start_luau(
        executable: &Path,
        args: &[String],
        root: &Path,
        ctx: &egui::Context,
    ) -> Self {
        Self::spawn(executable, args, root, ctx, ServiceKind::Luau)
    }

    fn spawn(
        executable: &Path,
        args: &[String],
        root: &Path,
        ctx: &egui::Context,
        kind: ServiceKind,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::channel();
        let (exe, args, dir) = (executable.to_owned(), args.to_vec(), root.to_owned());
        let rpc = tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let emit = |event| {
                let _ = out.send(event);
                ctx.request_repaint();
            };
            let result = serve(&exe, &args, &dir, rpc, rx, &emit, kind);
            emit(Event::Stopped(match result {
                Ok(()) => "Language server stopped".into(),
                Err(e) => format!("Language server: {e}"),
            }));
        });
        Self { tx, events }
    }

    pub fn sync(&mut self, path: &Path, language: &str, text: &str) {
        let _ = self
            .tx
            .send(Action::Sync(path.into(), language.into(), text.into()));
    }

    pub fn close(&mut self, path: &Path) {
        let _ = self.tx.send(Action::Close(path.into()));
    }

    pub fn lens_references(&mut self, path: &Path, request: ProviderRequest, params: Value) {
        let _ = self
            .tx
            .send(Action::LensReferences(path.into(), request, params));
    }

    pub fn execute_completion(&mut self, path: &Path, params: Value) {
        let _ = self
            .tx
            .send(Action::Query(Query::Accepted(params), path.into()));
    }

    pub fn complete(&mut self, path: &Path, line: usize, column: usize, revision: u64) {
        let _ = self.tx.send(Action::Query(
            Query::Complete(line, column, revision),
            path.into(),
        ));
    }

    pub fn definition(&mut self, path: &Path, line: usize, column: usize) {
        let _ = self
            .tx
            .send(Action::Query(Query::Definition(line, column), path.into()));
    }

    pub fn hover(&mut self, path: &Path, line: usize, column: usize) {
        let _ = self
            .tx
            .send(Action::Query(Query::Hover(line, column), path.into()));
    }

    pub fn inline(&mut self, path: &Path, request: crate::inline::Request) {
        let _ = self
            .tx
            .send(Action::Query(Query::Inline(request), path.into()));
    }
    pub fn annotations(&mut self, path: &Path, request: crate::annotations::Request) {
        use crate::annotations::Kind;
        let query = match request.kind {
            Kind::Hints(_) => Query::Inlays(request),
            Kind::Lenses(_) => Query::Lenses(request),
        };
        let _ = self.tx.send(Action::Query(query, path.into()));
    }
    pub fn resolve(&mut self, path: &Path, request: completion::Resolver) {
        let _ = self
            .tx
            .send(Action::Query(Query::Resolve(request), path.into()));
    }
    pub fn highlights(&mut self, path: &Path, request: crate::document_highlights::Request) {
        let _ = self
            .tx
            .send(Action::Query(Query::Highlights(request), path.into()));
    }
    pub fn semantic(&mut self, path: &Path, request: crate::semantic::Request) {
        let _ = self
            .tx
            .send(Action::Query(Query::Tokens(request), path.into()));
    }
    pub fn signature(&mut self, path: &Path, line: usize, column: usize, ticket: u64) {
        let _ = self.tx.send(Action::Query(
            Query::Signature(line, column, ticket),
            path.into(),
        ));
    }

    pub fn provider(&mut self, path: &Path, request: ProviderRequest) {
        let _ = self
            .tx
            .send(Action::Query(Query::Provider(request), path.to_path_buf()));
    }

    pub fn format(&mut self, path: &Path, tab_size: usize, insert_spaces: bool) {
        let _ = self.tx.send(Action::Query(
            Query::Format {
                tab_size,
                insert_spaces,
            },
            path.into(),
        ));
    }

    pub fn poll(&mut self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(Action::Stop);
    }
}

fn read_message(input: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    let mut remaining = 8192;
    loop {
        let mut line = String::new();
        let n = input.by_ref().take(remaining).read_line(&mut line)?;
        remaining -= n as u64;
        if n == 0 {
            return Err(io::Error::other("Incomplete header or closed pipe"));
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let size = length
        .filter(|n| *n <= 32 * 1024 * 1024)
        .ok_or_else(|| io::Error::other("Invalid Content-Length"))?;
    let mut buf = vec![0; size];
    input.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

fn write_message(out: &mut impl Write, msg: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(msg)?;
    write!(out, "Content-Length: {}\r\n\r\n", bytes.len())?;
    out.write_all(&bytes)?;
    out.flush()
}

fn serve(
    exe: &Path,
    args: &[String],
    root: &Path,
    tx: Sender<Action>,
    rx: Receiver<Action>,
    emit: &dyn Fn(Event),
    kind: ServiceKind,
) -> io::Result<()> {
    let root = std::path::absolute(root)?;
    let uri = file_uri(&root)?;
    let mut cmd = Command::new(exe);
    let rust = exe
        .file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("rust-analyzer"));
    if rust {
        configure_rust(&mut cmd, exe);
    }
    let mut options = initialization_options(rust, args);
    let luau = (kind == ServiceKind::Luau).then(|| crate::luau::configuration(&root, args));
    if kind == ServiceKind::Web {
        // Never start Node in an untrusted workspace or inherit preloads.
        // Decline all external schema requests, including network file URLs.
        let dir = args
            .first()
            .and_then(|s| Path::new(s).parent())
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("Invalid installed language service path"))?;
        cmd.current_dir(dir)
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .env_remove("NODE_COMPILE_CACHE")
            .env_remove("NODE_V8_COVERAGE");
        options["handledSchemaProtocols"] = json!([]);
        options["handledSchemas"] = json!([]);
    } else {
        cmd.current_dir(&root);
        if kind == ServiceKind::Luau {
            options = json!({"fflags":{}});
        }
    }
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let (writer, writes) = mpsc::channel();
    let fail = tx.clone();
    thread::spawn(move || {
        for msg in writes {
            if let Err(e) = write_message(&mut stdin, &msg) {
                let _ = fail.send(Action::Failed(e.to_string()));
                break;
            }
        }
    });
    thread::spawn(move || {
        loop {
            match read_message(&mut stdout) {
                Ok(value) => {
                    if tx.send(Action::Message(value)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Action::Failed(e.to_string()));
                    break;
                }
            }
        }
    });
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let folders = json!([{"name": name, "uri": uri}]);
    let send = |value| {
        let _ = writer.send(value);
    };
    send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "processId":std::process::id(), "rootUri":uri, "workspaceFolders":folders,
            "clientInfo":{"name":"Oxide"},
            "initializationOptions": options,
            "capabilities":{
                "general":{"positionEncodings":["utf-16"]},
                "experimental":if rust {
                    json!({"commands":{"commands":["rust-analyzer.showReferences"]}})
                } else {json!({})},
                "workspace":{"codeLens":{"refreshSupport":true},"inlayHint":{"refreshSupport":true},
                    "semanticTokens":{"refreshSupport":true},"workspaceFolders":true,"configuration":true,"executeCommand":{"dynamicRegistration":false},
                    "workspaceEdit":{"documentChanges":true}},
                "textDocument":{
                    "semanticTokens":crate::semantic::capabilities(),
                    "documentHighlight":{"dynamicRegistration":false},
                    "inlayHint":{"dynamicRegistration":false},
                    "inlineCompletion":{"dynamicRegistration":false},
                    "codeLens":{"dynamicRegistration":false},
                    "completion":{
                        "completionItem":{
                            "snippetSupport":true,"insertReplaceSupport":true,"preselectSupport":true,
                            "insertTextModeSupport":{"valueSet":[1,2]},
                            "documentationFormat":["plaintext","markdown"],
                            "resolveSupport":{"properties":["detail","documentation"]},
                            "labelDetailsSupport":true
                        },
                        "completionList":{"itemDefaults":["insertTextFormat","editRange","insertTextMode","data"]},
                        "completionItemKind":{"valueSet":(1..=25).collect::<Vec<_>>()}
                    },
                    "signatureHelp":{
                        "signatureInformation":{
                            "documentationFormat":["plaintext","markdown"],
                            "parameterInformation":{"labelOffsetSupport":true},
                            "activeParameterSupport":true
                        }
                    },
                    "definition":{"linkSupport":true},
                    "declaration":{"linkSupport":true},
                    "typeDefinition":{"linkSupport":true},
                    "implementation":{"linkSupport":true},
                    "documentSymbol":{"hierarchicalDocumentSymbolSupport":true,
                        "symbolKind":{"valueSet":(1..=26).collect::<Vec<_>>()}},
                    "codeAction":{"codeActionLiteralSupport":{"codeActionKind":{"valueSet":["quickfix"]}}},
                    "rangeFormatting":{"dynamicRegistration":false},
                    "hover":{"contentFormat":["plaintext","markdown"]},
                    "formatting":{"dynamicRegistration":false},
                    "publishDiagnostics":{"versionSupport":true}
                }
            }
        }}),
    );
    let mut server = Server {
        folders,
        send: &send,
        emit,
        docs: HashMap::new(),
        pending: HashMap::new(),
        next: 2,
        incremental: false,
        rust,
        luau,
        signature_help: false,
        semantic: None,
        highlights: false,
        resolve: false,
        inlays: false,
        lenses: false,
        resolve_lenses: false,
        completion_commands: Vec::new(),
        ready: false,
        early: Vec::new(),
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let result = loop {
        let action = if server.ready {
            rx.recv().ok()
        } else {
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .ok()
        };
        match action {
            None => {
                break Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Initialization timed out",
                ));
            }
            Some(Action::Failed(e)) => break Err(io::Error::other(e)),
            Some(Action::Stop) => {
                if server.ready {
                    let id = server.next;
                    send(json!({"jsonrpc":"2.0","id":id,"method":"shutdown","params":null}));
                    let until = Instant::now() + Duration::from_millis(300);
                    while let Ok(event) =
                        rx.recv_timeout(until.saturating_duration_since(Instant::now()))
                    {
                        if matches!(event,Action::Message(ref v) if v["id"] == id) {
                            break;
                        }
                        if Instant::now() >= until {
                            break;
                        }
                    }
                    send(json!({"jsonrpc":"2.0","method":"exit","params":null}));
                    for _ in 0..10 {
                        if let Ok(Some(_)) = child.try_wait() {
                            return Ok(());
                        }
                        thread::sleep(Duration::from_millis(15));
                    }
                }
                break Ok(());
            }
            Some(Action::Message(v)) => {
                if let Err(e) = server.message(v) {
                    break Err(e);
                }
            }
            Some(Action::Sync(path, lang, text)) => {
                // A tab change may happen between UI service selection and
                // sync. Verify the path again here before forwarding edits.
                if kind == ServiceKind::Luau
                    && !matches!((root.canonicalize(), path.canonicalize()),
                        (Ok(base), Ok(file)) if file.starts_with(&base))
                {
                    server.close(path);
                    continue;
                }
                if let Err(e) = server.sync(path, lang, text) {
                    emit(Event::Status(e.to_string()));
                }
            }
            Some(Action::Close(path)) => server.close(path),
            Some(Action::Query(q, path)) => server.query(q, path),
            Some(Action::LensReferences(path, request, params)) => {
                server.lens_references(path, request, &params)
            }
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

struct Document {
    diagnostics: Vec<Value>,
    uri: String,
    language: String,
    text: String,
    version: u64,
}

impl Document {
    fn open(&self) -> Value {
        json!({"jsonrpc":"2.0", "method":"textDocument/didOpen", "params":{
            "textDocument":{"uri":self.uri, "languageId":self.language,
                            "version":self.version, "text":self.text}
        }})
    }
}

struct Server<'a> {
    folders: Value,
    send: &'a dyn Fn(Value),
    emit: &'a dyn Fn(Event),
    docs: HashMap<PathBuf, Document>,
    pending: HashMap<u64, (Query, PathBuf, u64)>,
    next: u64,
    incremental: bool,
    rust: bool,
    luau: Option<Value>,
    signature_help: bool,
    semantic: Option<crate::semantic::Legend>,
    highlights: bool,
    resolve: bool,
    inlays: bool,
    lenses: bool,
    resolve_lenses: bool,
    completion_commands: Vec<String>,
    ready: bool,
    early: Vec<(Query, PathBuf, u64)>,
}

impl Server<'_> {
    fn sync(&mut self, path: PathBuf, lang: String, text: String) -> io::Result<()> {
        if let Some(doc) = self.docs.get_mut(&path) {
            if doc.text == text {
                return Ok(());
            }
            doc.version += 1;
            doc.diagnostics.clear();
            if self.ready {
                let change = if self.incremental {
                    incremental_change(&doc.text, &text)
                } else {
                    json!({"text":text})
                };
                (self.send)(
                    json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
                        "textDocument":{"uri":doc.uri, "version":doc.version}, "contentChanges":[change]
                    }}),
                );
            }
            doc.text = text;
        } else {
            let uri = file_uri(&path)?;
            let language = match lang.to_ascii_lowercase().as_str() {
                "c++" => "cpp".into(),
                "c#" => "csharp".into(),
                "shell script" => "shellscript".into(),
                other => other.replace(' ', ""),
            };
            let doc = Document {
                diagnostics: Vec::new(),
                uri,
                language,
                text,
                version: 1,
            };
            if self.ready {
                (self.send)(doc.open());
            }
            self.docs.insert(path, doc);
        }
        // Opening an unsaved file can change a rename's input snapshot just
        // as an edit to another open file can.
        self.pending
            .retain(|_, (kind, _, _)| !matches!(kind, Query::Provider(_)));
        Ok(())
    }

    fn close(&mut self, path: PathBuf) {
        self.early.retain(|(_, p, _)| p != &path);
        self.pending
            .retain(|_, (kind, p, _)| p != &path && !matches!(kind, Query::Provider(_)));
        if let Some(doc) = self.docs.remove(&path) {
            if self.ready {
                (self.send)(json!({"jsonrpc":"2.0","method":"textDocument/didClose",
                    "params":{"textDocument":{"uri":doc.uri}}}));
            }
            (self.emit)(Event::Diagnostics(path, Vec::new()));
        }
    }

    fn query(&mut self, q: Query, path: PathBuf) {
        let Some(doc) = self.docs.get(&path) else {
            let message = "Open a saved file first".to_owned();
            (self.emit)(if let Query::Provider(req) = q {
                Event::Provider(path, req.id, ProviderResult::Error(message))
            } else {
                Event::Status(message)
            });
            return;
        };
        if !self.ready {
            // Opening a document can race the first keystroke. Keep only the
            // latest request of each kind, guarded by its document version.
            self.early
                .retain(|(old, _, _)| std::mem::discriminant(old) != std::mem::discriminant(&q));
            self.early.push((q, path, doc.version));
            return;
        }
        let at = |row, col| {
            let line = doc.text.split('\n').nth(row).unwrap_or_default();
            let units: usize = line.chars().take(col).map(char::len_utf16).sum();
            json!({"textDocument":{"uri":doc.uri},"position":{"line":row,"character":units}})
        };
        let (method, params) = match q {
            Query::Provider(ref request) => {
                match request.lsp_query(&doc.uri, &doc.text, &doc.diagnostics) {
                    Ok(query) => query,
                    Err(message) => {
                        (self.emit)(Event::Provider(
                            path,
                            request.id,
                            ProviderResult::Error(message.into()),
                        ));
                        return;
                    }
                }
            }
            Query::Highlights(ref request) if self.highlights => (
                "textDocument/documentHighlight",
                json!({
                    "textDocument":{"uri":doc.uri},"position":{"line":request.row,"character":request.column},
                }),
            ),
            Query::Highlights(_) => return,
            Query::Tokens(request) => {
                let Some(query) = self
                    .semantic
                    .as_ref()
                    .and_then(|legend| legend.query(&doc.uri, request))
                else {
                    (self.emit)(Event::Semantic(path, request, None));
                    return;
                };
                query
            }
            Query::Inline(request) => ("textDocument/inlineCompletion", request.lsp(&doc.uri)),
            Query::Inlays(request) if self.inlays => (
                "textDocument/inlayHint",
                json!({
                    "textDocument":{"uri":doc.uri},"range":request.lsp_range()
                }),
            ),
            Query::Lenses(_) if self.lenses => (
                "textDocument/codeLens",
                json!({"textDocument":{"uri":doc.uri}}),
            ),
            Query::Inlays(_) | Query::Lenses(_) | Query::LensDetail(_) => return,
            Query::Complete(row, col, _) => ("textDocument/completion", at(row, col)),
            Query::Resolve(ref request) => {
                let completion::Target::LanguageServer(item) = &*request.target else {
                    return;
                };
                if !self.resolve {
                    return;
                }
                ("completionItem/resolve", item.clone())
            }
            Query::Accepted(ref params) => {
                if !self
                    .completion_commands
                    .iter()
                    .any(|id| params["command"] == *id)
                {
                    (self.emit)(Event::Status(
                        "The language server did not advertise this command.".into(),
                    ));
                    return;
                }
                ("workspace/executeCommand", params.clone())
            }
            Query::Definition(row, col) => ("textDocument/definition", at(row, col)),
            Query::Hover(row, col) => ("textDocument/hover", at(row, col)),
            Query::Signature(row, col, _) if self.signature_help => {
                ("textDocument/signatureHelp", at(row, col))
            }
            Query::Signature(_, _, ticket) => {
                (self.emit)(Event::Signature(path, ticket, None));
                return;
            }
            Query::Format {
                tab_size,
                insert_spaces,
            } => (
                "textDocument/formatting",
                json!({"textDocument":{"uri":doc.uri},
                    "options":{"tabSize":tab_size.max(1),"insertSpaces":insert_spaces}}),
            ),
        };
        let id = self.next;
        self.next += 1;
        self.pending.retain(|pending_id, (kind, _, _)| {
            if !matches!(q, Query::Accepted(_))
                && (std::mem::discriminant(kind) == std::mem::discriminant(&q)
                    || matches!((&q, &*kind), (Query::Lenses(_), Query::LensDetail(_))))
            {
                (self.send)(
                    json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":pending_id}}),
                );
                false
            } else {
                true
            }
        });
        self.pending.insert(id, (q, path, doc.version));
        (self.send)(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
    }

    // A client-side command can already contain exact result locations.
    // Normalize them on this worker against the same open buffers, local URI
    // policy and trusted root as ordinary language-server references.
    fn lens_references(&self, path: PathBuf, request: ProviderRequest, params: &Value) {
        let args = &params["arguments"];
        if !request.trusted
            || request.kind != Provider::References
            || !self.docs.contains_key(&path)
            || !matches!(
                params["command"].as_str(),
                Some("rust-analyzer.showReferences" | "editor.action.showReferences")
            )
            || !local_path(&args[0]).is_some_and(|p| providers::same_path(&p, &path))
            || !args[2].is_array()
        {
            (self.emit)(Event::Provider(
                path,
                request.id,
                ProviderResult::Locations(vec![]),
            ));
            return;
        }
        self.decode_provider(path, request, &args[2]);
    }
    fn decode_provider(&self, path: PathBuf, request: ProviderRequest, result: &Value) {
        let root = local_path(&self.folders[0]["uri"]).unwrap_or_default();
        let files = self
            .docs
            .iter()
            .map(|(path, doc)| (path, doc.text.as_str(), Some(doc.version)));
        let reply = providers::decode(providers::Wire::Lsp, &request, &path, &root, files, result);
        (self.emit)(Event::Provider(path, request.id, reply));
    }

    fn next_lens(&mut self, path: PathBuf, version: u64, mut batch: crate::annotations::Batch) {
        if let Some((method, params)) = batch.next_task() {
            let id = self.next;
            self.next += 1;
            self.pending
                .insert(id, (Query::LensDetail(Box::new(batch)), path, version));
            (self.send)(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        } else {
            (self.emit)(Event::Annotations(path, batch.request, batch.finish()));
        }
    }
    fn message(&mut self, v: Value) -> io::Result<()> {
        let params = &v["params"];
        if let Some(method) = v["method"].as_str() {
            if method == "textDocument/publishDiagnostics" {
                self.diagnostics(params);
            } else if let Some(id) = v.get("id") {
                let result = match method {
                    "workspace/configuration" => Value::Array(
                        params["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|item| {
                                let section = item["section"].as_str().unwrap_or_default();
                                if self.rust && (section == "rust-analyzer" || section.is_empty()) {
                                    rust_options()
                                } else if section == "luau-lsp"
                                    && let Some(luau) = &self.luau
                                {
                                    luau.clone()
                                } else {
                                    json!({})
                                }
                            })
                            .collect(),
                    ),
                    "workspace/workspaceFolders" => self.folders.clone(),
                    "workspace/inlayHint/refresh" | "workspace/codeLens/refresh" => {
                        (self.emit)(Event::RefreshAnnotations(
                            method == "workspace/inlayHint/refresh",
                        ));
                        Value::Null
                    }
                    "workspace/semanticTokens/refresh" => {
                        (self.emit)(Event::RefreshTokens);
                        Value::Null
                    }
                    "window/workDoneProgress/create" | "window/showMessageRequest" => Value::Null,
                    _ => {
                        (self.send)(
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported request"}}),
                        );
                        return Ok(());
                    }
                };
                (self.send)(json!({"jsonrpc":"2.0","id":id,"result":result}));
            }
            return Ok(());
        }
        let Some(id) = v["id"].as_u64() else {
            return Ok(());
        };
        let result = &v["result"];
        if let Some(msg) = v["error"]["message"].as_str() {
            if id == 1 {
                return Err(io::Error::other(msg.to_owned()));
            }
            if let Some((kind, path, version)) = self.pending.remove(&id)
                && self
                    .docs
                    .get(&path)
                    .is_some_and(|doc| doc.version == version)
            {
                if let Query::LensDetail(mut batch) = kind {
                    batch.resolve(&Value::Null);
                    self.next_lens(path, version, *batch);
                    return Ok(());
                }
                (self.emit)(if let Query::Resolve(request) = kind {
                    Event::Resolved(path, request.ticket, None)
                } else if let Query::Tokens(request) = kind {
                    Event::Semantic(path, request, None)
                } else if let Query::Signature(_, _, ticket) = kind {
                    Event::Signature(path, ticket, None)
                } else if let Query::Provider(request) = kind {
                    Event::Provider(
                        path,
                        request.id,
                        ProviderResult::Error(msg.chars().take(400).collect()),
                    )
                } else {
                    Event::Status(msg.into())
                });
            }
        } else if id == 1 && !self.ready {
            let sync = &result["capabilities"]["textDocumentSync"];
            self.incremental = sync["change"] == 2 || *sync == 2;
            let highlights = &result["capabilities"]["documentHighlightProvider"];
            self.highlights = highlights.is_object() || *highlights == true;
            let provider = &result["capabilities"]["signatureHelpProvider"];
            self.signature_help = provider.is_object() || *provider == true;
            self.semantic =
                crate::semantic::Legend::server(&result["capabilities"]["semanticTokensProvider"]);
            let inline = &result["capabilities"]["inlineCompletionProvider"];
            if inline.is_object() || *inline == true {
                (self.emit)(Event::InlineReady);
            }
            let inlays = &result["capabilities"]["inlayHintProvider"];
            self.inlays = inlays.is_object() || *inlays == true;
            let lenses = &result["capabilities"]["codeLensProvider"];
            self.lenses = lenses.is_object() || *lenses == true;
            self.resolve_lenses = lenses["resolveProvider"] == true;
            self.resolve = result["capabilities"]["completionProvider"]["resolveProvider"] == true;
            self.completion_commands = result["capabilities"]["executeCommandProvider"]["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(1024)
                .map(str::to_owned)
                .collect();
            (self.send)(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
            self.ready = true;
            for doc in self.docs.values() {
                (self.send)(doc.open());
            }
            for (query, path, version) in std::mem::take(&mut self.early) {
                if self
                    .docs
                    .get(&path)
                    .is_some_and(|doc| doc.version == version)
                {
                    self.query(query, path);
                }
            }
            let name = result["serverInfo"]["name"]
                .as_str()
                .unwrap_or(if self.luau.is_some() {
                    "Luau LSP"
                } else {
                    "Language server"
                });
            (self.emit)(Event::Status(format!("{name} ready")));
        } else if let Some((kind, path, version)) = self.pending.remove(&id)
            && let Some(doc) = self.docs.get(&path)
            && version == doc.version
        {
            match kind {
                Query::Provider(request) => self.decode_provider(path, request, result),
                Query::Accepted(_) => {}
                Query::Inline(request) => {
                    let items = crate::inline::protocol(&path, &doc.text, request, result);
                    (self.emit)(Event::Inline(path, request, items));
                }
                Query::Inlays(request) => {
                    let data = crate::annotations::lsp_hints(&doc.text, request, result);
                    (self.emit)(Event::Annotations(path, request, data));
                }
                Query::Lenses(request) => {
                    let batch = crate::annotations::Batch::protocol(
                        request,
                        &doc.text,
                        result,
                        self.resolve_lenses,
                    );
                    self.next_lens(path, version, batch);
                }
                Query::LensDetail(mut batch) => {
                    batch.resolve(result);
                    self.next_lens(path, version, *batch);
                }
                Query::Resolve(request) => {
                    let completion::Target::LanguageServer(item) = &*request.target else {
                        return Ok(());
                    };
                    let detail = (result["label"] == item["label"]).then(|| completion::Detail {
                        display: if result["detail"].as_str().is_some() {
                            item_detail(result)
                        } else {
                            String::new()
                        },
                        documentation: brief(&hover_text(&result["documentation"]), 4096),
                    });
                    (self.emit)(Event::Resolved(path, request.ticket, detail));
                }
                Query::Highlights(request) => {
                    let marks = crate::document_highlights::protocol(&doc.text, result);
                    (self.emit)(Event::Highlights(path, request, marks, None));
                }
                Query::Tokens(request) => {
                    let data = self
                        .semantic
                        .as_ref()
                        .and_then(|legend| crate::semantic::Data::lsp(legend, result));
                    (self.emit)(Event::Semantic(path, request, data));
                }
                Query::Complete(row, col, revision) => {
                    let line = doc.text.split('\n').nth(row).unwrap_or_default();
                    let end = line.char_indices().nth(col).map_or(line.len(), |(n, _)| n);
                    let prefix = line[..end]
                        .rsplit(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '_' | '$'))
                        .next()
                        .unwrap_or_default();
                    let rope = ropey::Rope::from_str(&doc.text);
                    if let Some(snapshot) =
                        completion::Snapshot::native(&rope, &path, revision, row, col)
                    {
                        (self.emit)(Event::Completions(completions_at(
                            result,
                            prefix,
                            &snapshot,
                            self.resolve,
                        )));
                    }
                }
                Query::Definition(..) => {
                    let event = self
                        .definition(result)
                        .unwrap_or_else(|| Event::Status("No local definition found".into()));
                    (self.emit)(event);
                }
                Query::Hover(row, col) => {
                    let text = hover_text(&result["contents"]);
                    (self.emit)(if text.is_empty() {
                        Event::Status("No hover information available".into())
                    } else {
                        Event::Hover(path, row, col, text, None)
                    });
                }
                Query::Signature(_, _, ticket) => {
                    (self.emit)(Event::Signature(path, ticket, signature_help(result)));
                }
                Query::Format { .. } => {
                    (self.emit)(match format_text(&doc.text, result) {
                        Some(text) if text != doc.text => Event::Formatted(path, text),
                        Some(_) => Event::Status("No formatting changes".into()),
                        None => Event::Status(
                            "Rejected malformed or overlapping formatting edits".into(),
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    fn diagnostics(&mut self, params: &Value) {
        let Some(path) = local_path(&params["uri"]) else {
            return;
        };
        let Some((original, doc)) = self.docs.get_key_value(&path).or_else(|| {
            self.docs.iter().find(|(_, d)| {
                d.uri
                    .eq_ignore_ascii_case(params["uri"].as_str().unwrap_or(""))
            })
        }) else {
            return;
        };
        if let Some(version) = params["version"].as_u64()
            && version != doc.version
        {
            return;
        }
        let lines: Vec<_> = doc.text.split('\n').collect();
        let entries = params["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                let (line, column) = scalar_position(&lines, &d["range"]["start"])?;
                let (end_line, end_column) = scalar_position(&lines, &d["range"]["end"])?;
                Some(Diagnostic {
                    source: d["source"].as_str().unwrap_or_default().into(),
                    line,
                    column,
                    end_line,
                    end_column,
                    severity: d["severity"].as_u64().unwrap_or(1).clamp(1, 4) as u8,
                    message: d["message"].as_str()?.into(),
                })
            })
            .collect();
        let original = original.clone();
        if let Some(doc) = self.docs.get_mut(&original) {
            doc.diagnostics = params["diagnostics"]
                .as_array()
                .into_iter()
                .flatten()
                .take(1000)
                .cloned()
                .collect();
        }
        (self.emit)(Event::Diagnostics(original, entries));
    }

    fn definition(&self, result: &Value) -> Option<Event> {
        let entry = if result.is_array() {
            result.get(0)?
        } else {
            result
        };
        let (uri, pos) = if entry.get("targetUri").is_some() {
            (&entry["targetUri"], &entry["targetSelectionRange"]["start"])
        } else {
            (&entry["uri"], &entry["range"]["start"])
        };
        let path = local_path(uri)?;
        let disk;
        let text = if let Some(doc) = self.docs.get(&path) {
            &doc.text
        } else {
            let info = path.metadata().ok()?;
            if !info.is_file() || info.len() > 128 * 1024 * 1024 {
                return None;
            }
            disk = std::fs::read_to_string(&path).ok()?;
            disk.trim_start_matches('\u{feff}')
        };
        let lines: Vec<_> = text.split('\n').collect();
        let (line, column) = scalar_position(&lines, pos)?;
        Some(Event::Definition(path, line, column))
    }
}

pub(crate) fn file_uri(path: &Path) -> io::Result<String> {
    Url::from_file_path(std::path::absolute(path)?)
        .map(String::from)
        .map_err(|()| io::Error::other("Expected an absolute local path"))
}

fn local_path(value: &Value) -> Option<PathBuf> {
    let url = Url::parse(value.as_str()?).ok()?;
    if url.scheme() != "file" || url.host_str().is_some() {
        return None;
    }
    url.to_file_path().ok()
}

fn scalar_position(lines: &[&str], pos: &Value) -> Option<(usize, usize)> {
    let row = pos["line"].as_u64()? as usize;
    let line = lines.get(row)?;
    let mut units = pos["character"].as_u64()? as usize;
    let count = line
        .chars()
        .take_while(|c| {
            if let Some(n) = units.checked_sub(c.len_utf16()) {
                units = n;
                true
            } else {
                false
            }
        })
        .count();
    Some((row, count))
}

fn position(prefix: &str) -> Value {
    let row = prefix.bytes().filter(|b| *b == b'\n').count();
    let col = prefix
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .encode_utf16()
        .count();
    json!({"line":row,"character":col})
}

fn incremental_change(before: &str, after: &str) -> Value {
    // Find the narrowest contiguous replacement without splitting a codepoint.
    let start: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let tail: usize = before[start..]
        .chars()
        .rev()
        .zip(after[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    json!({"range":{"start":position(&before[..start]), "end":position(&before[..before.len() - tail])},
           "text":&after[start..after.len() - tail]})
}

fn documentation_part(part: &Value) -> Option<std::borrow::Cow<'_, str>> {
    let text = part.as_str().or_else(|| part["value"].as_str())?.trim();
    if part["kind"] == "plaintext" || part["language"].is_string() || !text.contains("```") {
        return Some(text.into());
    }
    // Text-only hover cards use the first line as the signature. A Markdown
    // language tag (e.g. Luau's fenced types) should not become that line.
    let mut out = String::with_capacity(text.len());
    let mut opening = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if opening.is_some() && trimmed == "```" {
            opening = None;
        } else if opening.is_none()
            && let Some(language) = trimmed.strip_prefix("```")
            && !language.contains('`')
        {
            opening = Some((out.len(), line));
        } else {
            out.push_str(line);
        }
    }
    if let Some((start, line)) = opening {
        out.insert_str(start, line);
    }
    out.truncate(out.trim_end().len());
    Some(out.into())
}

fn hover_text(contents: &Value) -> String {
    // Both MarkupContent and legacy MarkedString objects use a 'value' field.
    let parts = contents
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(contents));
    let text = parts
        .iter()
        .filter_map(documentation_part)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    // Some language servers embed large base64 icons in their Markdown.
    // Keep the surrounding documentation readable in the text-only popup.
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some((before, after)) = rest.split_once("](data:image/") {
        let Some((_, suffix)) = after.split_once(')') else {
            break;
        };
        out.push_str(
            before
                .rsplit_once("![")
                .map_or(before, |(prefix, _)| prefix),
        );
        rest = suffix.trim_start();
    }
    out.push_str(rest);
    out
}

fn format_text(text: &str, result: &Value) -> Option<String> {
    if result.is_null() {
        return Some(text.to_owned());
    }
    let pos = |p: &Value| Some((p["line"].as_u64()?, p["character"].as_u64()?));
    let mut edits = Vec::new();
    for edit in result.as_array()? {
        let start = pos(&edit["range"]["start"])?;
        let end = pos(&edit["range"]["end"])?;
        let new_text = edit["newText"].as_str()?;
        if end < start || new_text.contains('\0') {
            return None;
        }
        edits.push((start, end, new_text));
    }
    // A stable sort preserves the server's order for multiple inserts at the
    // same position. Translate UTF-16 positions in one forward scan, rejecting
    // overlaps, out-of-bounds positions and half-surrogate boundaries.
    edits.sort_by_key(|&(start, end, _)| (start, end));
    let mut cursor = (0, 0);
    let mut chars = text.char_indices().peekable();
    let mut byte_offset = |target| {
        while cursor < target {
            match chars.next()?.1 {
                '\n' => cursor = (cursor.0 + 1, 0),
                ch => cursor.1 += ch.len_utf16() as u64,
            }
        }
        (cursor == target).then(|| chars.peek().map_or(text.len(), |&(n, _)| n))
    };
    let mut out = String::with_capacity(text.len());
    let mut previous = 0;
    for (from, to, replacement) in edits {
        let start = byte_offset(from)?;
        let end = byte_offset(to)?;
        out.push_str(&text[previous..start]);
        if replacement.contains('\r') {
            out.push_str(&replacement.replace("\r\n", "\n").replace('\r', "\n"));
        } else {
            out.push_str(replacement);
        }
        previous = end;
    }
    out.push_str(&text[previous..]);
    Some(out)
}

fn brief(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.len() <= limit {
        text.to_owned()
    } else {
        format!("{}…", &text[..text.floor_char_boundary(limit)])
    }
}

fn parameter_label<'a>(signature: &'a str, label: &'a Value) -> Option<(&'a str, Option<usize>)> {
    if let Some(name) = label.as_str() {
        return Some((name, None));
    }
    // Label ranges are UTF-16 offsets even when the signature includes emoji.
    let start = label.get(0)?.as_u64()?;
    let end = label.get(1)?.as_u64()?;
    let mut units = 0;
    let mut chars = signature.char_indices().peekable();
    let mut offset = |index| {
        while units < index {
            units += chars.next()?.1.len_utf16() as u64;
        }
        (units == index).then(|| chars.peek().map_or(signature.len(), |&(n, _)| n))
    };
    let start = offset(start)?;
    let end = offset(end)?;
    Some((signature.get(start..end)?, Some(start)))
}

pub(crate) fn signature_help(result: &Value) -> Option<SignatureHelp> {
    let list = result["signatures"].as_array()?;
    let selected = result["activeSignature"].as_u64().unwrap_or(0) as usize;
    let selected = if selected < list.len() { selected } else { 0 };
    let mut help = SignatureHelp {
        items: Vec::new(),
        selected: 0,
    };
    // Keep an unusually high active overload visible without retaining
    // unbounded provider text for every candidate.
    for (n, item) in list
        .iter()
        .enumerate()
        .skip(selected.saturating_sub(31))
        .take(32)
    {
        let Some(label) = item["label"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let active = item
            .get("activeParameter")
            .or_else(|| result.get("activeParameter"))
            .map_or(Some(0), Value::as_u64);
        let mut parameter = String::new();
        let mut argument = None;
        if let Some(active) = active
            && let Some(p) = item["parameters"].get(active as usize)
            && let Some((name, explicit)) =
                parameter_label(label, &p["label"]).filter(|(s, _)| !s.is_empty())
        {
            let start = explicit.or_else(|| {
                // Resolve repeated literal labels in declaration order.
                let mut from = label.find('(').map_or(0, |n| n + 1);
                for prev in item["parameters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(active as usize)
                {
                    if let Some((needle, offset)) = parameter_label(label, &prev["label"]) {
                        if let Some(pos) = offset {
                            from = from.max(pos + needle.len());
                        } else if let Some(offset) = label[from..].find(needle) {
                            from += offset + needle.len();
                        }
                    }
                }
                label[from..]
                    .find(name)
                    .map(|pos| pos + from)
                    .or_else(|| label.find(name))
            });
            argument = start.map(|i| i..i + name.len());
            parameter = brief(name, 128);
            let detail = hover_text(&p["documentation"]);
            if !detail.is_empty() {
                parameter.push_str(" — ");
                parameter.push_str(&brief(&detail, 512));
            }
        }
        if n == selected {
            help.selected = help.items.len();
        }
        let end = label.floor_char_boundary(2048.min(label.len()));
        help.items.push(Signature {
            label: label[..end].to_owned(),
            argument: argument.filter(|r| r.end <= end),
            parameter,
            documentation: brief(&hover_text(&item["documentation"]), 2048),
        });
    }
    (!help.items.is_empty()).then_some(help)
}
#[cfg(test)]
fn signature_text(result: &Value) -> Option<String> {
    Some(signature_help(result)?.text())
}

#[cfg(test)]
fn completions(result: &Value, prefix: &str) -> Vec<Completion> {
    let rope = ropey::Rope::from_str(prefix);
    let at =
        completion::Snapshot::native(&rope, Path::new("test"), 1, 0, rope.len_chars()).unwrap();
    completions_at(result, prefix, &at, false)
}

fn item_detail(entry: &Value) -> String {
    let mut parts = [
        &entry["labelDetails"]["detail"],
        &entry["detail"],
        &entry["labelDetails"]["description"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>();
    parts.dedup();
    brief(&parts.join("  "), 512)
}

fn completions_at(
    result: &Value,
    prefix: &str,
    at: &completion::Snapshot<'_>,
    resolve: bool,
) -> Vec<Completion> {
    let Some(items) = result.as_array().or_else(|| result["items"].as_array()) else {
        return Vec::new();
    };
    let defaults = &result["itemDefaults"];
    let format = &defaults["insertTextFormat"];
    // Keep at most 2 MiB of wire data for lazy metadata. Avoid cloning a
    // large shared data block for every returned completion.
    let mut budget = if resolve { 2 * 1024 * 1024 } else { 0 };
    let default_bytes = if resolve {
        defaults.get("data").map_or(0, |v| v.to_string().len())
    } else {
        0
    };
    // Some servers return every known member. Rank before truncating so that
    // even symbols near the end of the alphabet can reach the suggestion UI.
    let prefix = prefix.to_lowercase();
    let mut items: Vec<_> = items
        .iter()
        .filter_map(|v| {
            let label = v["label"].as_str()?;
            let filter = v["filterText"].as_str().unwrap_or(label);
            // The final edit range can be narrower than the lexical word.
            // Keep lower-ranked replies until the workbench checks the range.
            let score = completion::quality(&prefix, filter).unwrap_or((4, 0));
            Some(((score, v["sortText"].as_str().unwrap_or(label)), v))
        })
        .collect();
    items.sort_by_key(|(key, _)| *key);
    items
        .into_iter()
        .filter_map(|(_, entry)| {
            let label = entry["label"].as_str()?;
            let insert = entry["textEdit"]["newText"]
                .as_str()
                .or_else(|| entry["textEditText"].as_str())
                .or_else(|| entry["insertText"].as_str())
                .unwrap_or(label);
            if label.is_empty()
                || label.len() > 4096
                || insert.len() > 65536
                || insert.contains('\0')
            {
                return None;
            }
            let kind = entry["kind"]
                .as_u64()
                .filter(|n| (1..=25).contains(n))
                .unwrap_or(1);
            let mut plan = at.lsp(entry, defaults)?;
            if budget > 0 && (!entry["detail"].is_string() || entry["documentation"].is_null()) {
                let inherits_data = entry.get("data").is_none() && default_bytes != 0;
                let bytes = entry.to_string().len() + if inherits_data { default_bytes } else { 0 };
                if bytes <= budget.min(65536) {
                    let mut raw = entry.clone();
                    if inherits_data {
                        raw["data"] = defaults["data"].clone();
                    }
                    for key in ["insertTextFormat", "insertTextMode"] {
                        if raw.get(key).is_none() && defaults[key].is_u64() {
                            raw[key] = defaults[key].clone();
                        }
                    }
                    plan.resolve = Some(completion::Resolver::new(
                        completion::Target::LanguageServer(raw),
                    ));
                    budget -= bytes;
                }
            }
            Some(Completion {
                label: label.into(),
                insert: completion::normalized(insert),
                detail: item_detail(entry),
                kind: kind as u32,
                documentation: brief(&hover_text(&entry["documentation"]), 4096),
                snippet: entry.get("insertTextFormat").unwrap_or(format) == 2,
                edit: Some(plan),
            })
        })
        .take(512)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn bundled_server_uses_local_schemas_only() {
        let opts = initialization_options(
            false,
            &["dist/node/jsonServerMain.js".into(), "--stdio".into()],
        );
        assert_eq!(opts["provideFormatter"], true);
        assert_eq!(opts["handledSchemaProtocols"], json!(["file"]));
        assert!(initialization_options(false, &["--stdio".into()]).is_null());
        assert!(bundled("../bin/unsafe").is_none());
    }

    #[test]
    fn late_completions_are_reachable_in_large_lists() {
        let mut items = vec![json!({"label":"another"}); 540];
        items.push(json!({"label":"zone","detail":"i32","labelDetails":{"description":"i32"}}));
        let selected = completions(&Value::Array(items), "ZO");
        assert_eq!(selected.len(), 512);
        assert_eq!(selected[0].label, "zone");
        assert_eq!(selected[0].detail, "i32");
    }

    #[test]
    fn rust_toolchain_stays_offline() {
        let opts = rust_options();
        assert_eq!(opts["checkOnSave"], false);
        assert_eq!(opts["cargo"]["buildScripts"]["enable"], false);
        assert_eq!(opts["procMacro"]["enable"], false);
        assert_eq!(opts["cargo"]["metadataExtraArgs"][0], "--offline");
        let exe = std::env::current_dir().unwrap().join("rust-analyzer");
        let mut cmd = Command::new(&exe);
        configure_rust(&mut cmd, &exe);
        assert!(
            cmd.get_envs().any(
                |(key, value)| key == "CARGO_NET_OFFLINE" && value.is_some_and(|s| s == "true")
            )
        );
    }

    #[test]
    fn rich_completion_data_and_priorities() {
        let value = json!({
        "itemDefaults":{"insertTextFormat":2},
        "items":[
            {"label":"abc","sortText":"z","kind":7,"insertText":"ABC","insertTextFormat":1},
            {"label":"run","sortText":"a","kind":3,"labelDetails":{"detail":"(value)","description":"parser"},
             "documentation":{"kind":"markdown","value":"Runs the parser."},
             "insertText":"fallback","textEdit":{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"run(${1:value})$0"}},
            {"label":"hey","sortText":"c","textEditText":"hello","kind":4000},
            {"label":"bad","insertText":"\0"}
        ]});
        let result = completions(&value, "");
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].kind, 3);
        assert_eq!(result[0].insert, "run(${1:value})$0");
        assert!(result[0].snippet);
        assert_eq!(result[0].documentation, "Runs the parser.");
        assert_eq!(result[0].detail, "(value)  parser");
        assert_eq!(result[1].insert, "hello");
        assert_eq!(result[1].kind, 1);
        assert!(!result[2].snippet);
        assert_eq!(result[2].insert, "ABC");
        assert!(
            completions(&json!([{"label":"orphan"}]), "")[0]
                .documentation
                .is_empty()
        );
    }

    #[test]
    fn active_overload_and_utf16_parameter_selection() {
        let value = json!({
            "signatures":[
                {"label":"add()"},
                {"label":"add(😀, second)","documentation":"Calculate sum.",
                 "activeParameter":1,
                 "parameters":[{"label":"first"},{"label":[8,14],"documentation":{"value":"Second operand."}}]}
            ],"activeSignature":1,"activeParameter":0
        });
        assert_eq!(
            signature_text(&value).unwrap(),
            "2/2  add(😀, second)\n\nsecond — Second operand.\n\nCalculate sum."
        );
        let mut help = signature_help(&value).unwrap();
        let sig = help.active();
        assert_eq!(&sig.label[sig.argument.clone().unwrap()], "second");
        help.cycle(1);
        assert_eq!(help.active().label, "add()");
        help.cycle(-1);
        assert_eq!(help.active().label, "add(😀, second)");
        let repeated = json!({"signatures":[{"label":"f(x, x, x)","activeParameter":2,"parameters":[{"label":[2,3]},{"label":"x"},{"label":"x"}]}]});
        assert_eq!(
            signature_help(&repeated).unwrap().active().argument,
            Some(8..9)
        );
        assert!(signature_text(&Value::Null).is_none());
        assert!(parameter_label("😀", &json!([0, 1])).is_none());
        assert!(parameter_label("abc", &json!([2, 0])).is_none());
        assert_eq!(signature_text(&json!({"signatures":[{"label":"a","parameters":[{"label":"v"}]}],"activeSignature":5})).unwrap(),"a\n\nv");
    }

    #[test]
    fn hover_markup_and_legacy_strings() {
        let fenced = "```luau\nnumber\n```";
        assert_eq!(
            hover_text(&json!({"kind":"markdown","value":fenced})),
            "number"
        );
        assert_eq!(
            hover_text(&json!({"kind":"plaintext","value":fenced})),
            fenced
        );
        assert_eq!(hover_text(&json!("```luau\nnumber")), "```luau\nnumber");
        assert_eq!(
            hover_text(&json!(format!("{fenced}\n\nParameter type."))),
            "number\n\nParameter type."
        );
        let markup = json!({"kind":"markdown","value":"Info\n\n![icon](data:image/png;base64,abc) explanation"});
        assert_eq!(hover_text(&markup), "Info\n\nexplanation");
        assert_eq!(
            hover_text(&json!([{"language":"rust","value":"fn draw()"}," Draws "])),
            "fn draw()\n\nDraws"
        );
        assert_eq!(hover_text(&Value::Null), "");
    }

    #[test]
    fn formatting_validates_unicode_boundaries_and_original_offsets() {
        let edit = |a, b, s: &str| {
            json!({"range":{
            "start":{"line":0,"character":a},"end":{"line":0,"character":b}
        },"newText":s})
        };
        let source = "😀abc\n";
        assert_eq!(
            format_text(
                source,
                &json!([
                    edit(4, 5, "x\r\ny"),
                    edit(2, 2, "1"),
                    edit(2, 2, "2"),
                    edit(2, 4, "z")
                ])
            )
            .unwrap(),
            "😀12zx\ny\n"
        );
        assert!(format_text(source, &json!([edit(1, 2, "X")])).is_none());
        assert!(format_text(source, &json!([edit(2, 4, ""), edit(3, 5, "")])).is_none());
        assert!(format_text(source, &json!([edit(5, 6, "")])).is_none());
        assert_eq!(format_text(source, &Value::Null).unwrap(), source);
    }

    #[test]
    fn framed_utf8_messages_and_invalid_lengths() {
        let value = json!({"jsonrpc":"2.0","id":3,"result":{"name":"α😀"}});
        let mut bytes = Vec::new();
        write_message(&mut bytes, &value).unwrap();
        write_message(&mut bytes, &Value::Null).unwrap();
        let mut input = &bytes[..];
        assert_eq!(read_message(&mut input).unwrap(), value);
        assert_eq!(read_message(&mut input).unwrap(), Value::Null);
        assert!(input.is_empty());
        assert!(read_message(&mut &b"Content-Length: 2147483648\r\n\r\n"[..]).is_err());
        assert!(read_message(&mut &b"Content-Length: 42\r\n\r\n{}"[..]).is_err());
    }

    #[test]
    fn edits_cover_only_the_changed_utf16_range() {
        let actual = incremental_change("a\n😀tést\nrest", "a\n😀!\nnext\nrest");
        assert_eq!(
            actual,
            json!({"range":{
            "start":{"line":1, "character":2}, "end":{"line":1, "character":5}
        }, "text":"!\nnex"})
        );
        assert_eq!(
            scalar_position(&["a", "😀tést"], &actual["range"]["start"]),
            Some((1, 1))
        );
        assert_eq!(incremental_change("αβ", "α🙂β")["text"], "🙂");
        assert_eq!(incremental_change("αβ", "β")["text"], "");
    }

    fn test_server<'a>(send: &'a dyn Fn(Value), emit: &'a dyn Fn(Event)) -> Server<'a> {
        Server {
            folders: json!([]),
            send,
            emit,
            docs: HashMap::new(),
            pending: HashMap::new(),
            next: 2,
            incremental: false,
            rust: false,
            luau: None,
            signature_help: false,
            semantic: None,
            highlights: false,
            resolve: false,
            inlays: false,
            lenses: false,
            resolve_lenses: false,
            completion_commands: Vec::new(),
            ready: false,
            early: Vec::new(),
        }
    }

    #[test]
    fn lens_reference_commands_only_peek_local_targets_of_the_synced_origin() {
        let sent = RefCell::new(Vec::new());
        let received = RefCell::new(Vec::new());
        let send = |v| sent.borrow_mut().push(v);
        let emit = |event| received.borrow_mut().push(event);
        let mut server = test_server(&send, &emit);
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let path = root.path().join("sample.rs");
        let external = other.path().join("outside.rs");
        std::fs::write(&external, "must remain external").unwrap();
        let uri = file_uri(&path).unwrap();
        let outside = file_uri(&external).unwrap();
        server.folders = json!([{"uri":file_uri(root.path()).unwrap()}]);
        server
            .message(json!({"id":1,"result":{"capabilities":{}}}))
            .unwrap();
        server
            .sync(path.clone(), "Rust".into(), "🙂 xyz".into())
            .unwrap();
        let before = sent.borrow().len();
        let range = json!({"start":{"line":0,"character":3},"end":{"line":0,"character":6}});
        let make = |source: &str| {
            json!({"command":"rust-analyzer.showReferences","arguments":[source,range["start"],[
                {"uri":uri,"range":range},{"uri":outside,"range":range},{"uri":"https://invalid.invalid/","range":range}
            ]]})
        };
        let mut req = ProviderRequest {
            id: 25,
            kind: Provider::References,
            line: 0,
            column: 2,
            end_line: 0,
            end_column: 2,
            trusted: true,
        };
        server.lens_references(path.clone(), req.clone(), &make(&uri));
        assert!(
            matches!(received.borrow().last(),Some(Event::Provider(p,25,ProviderResult::Locations(v)))
            if *p==path && v.len()==1 && v[0].column==2 && v[0].end_column==5 && v[0].label=="🙂 xyz")
        );
        server.lens_references(path.clone(), req.clone(), &make(&outside));
        assert!(
            matches!(received.borrow().last(),Some(Event::Provider(_,25,ProviderResult::Locations(v))) if v.is_empty())
        );
        req.trusted = false;
        server.lens_references(path, req, &make(&uri));
        assert!(
            matches!(received.borrow().last(),Some(Event::Provider(_,25,ProviderResult::Locations(v))) if v.is_empty())
        );
        assert_eq!(sent.borrow().len(), before, "no server command executed");
    }

    #[test]
    fn inlays_inline_and_lazy_lenses_are_concurrent_and_discard_superseded_edits() {
        use crate::annotations::{Data, Kind, Request};
        let sent = RefCell::new(Vec::new());
        let received = RefCell::new(Vec::new());
        let send = |v| sent.borrow_mut().push(v);
        let emit = |event| received.borrow_mut().push(event);
        let mut server = test_server(&send, &emit);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sample.rs");
        let text = "🙂 pri";
        let mut doc = crate::Doc::new("sample.rs".into(), text, Some(path.clone()));
        doc.b.set_cursor(5, false);
        server
            .message(json!({"id":1,"result":{"capabilities":{
                "codeLensProvider":{"resolveProvider":true},
                "inlineCompletionProvider":{}, "inlayHintProvider":true
            }}}))
            .unwrap();
        assert!(
            received
                .borrow()
                .iter()
                .any(|e| matches!(e, Event::InlineReady))
        );
        server
            .sync(path.clone(), "Rust".into(), text.into())
            .unwrap();
        let hints = Request::new(Kind::Hints(Default::default()), &doc, 0..1, true, None);
        let lenses = Request::new(Kind::Lenses(Default::default()), &doc, 0..1, true, None);
        let inline = crate::inline::Request::new(0, &doc, true, None);
        server.query(Query::Inlays(hints), path.clone());
        server.query(Query::Lenses(lenses), path.clone());
        server.query(Query::Inline(inline), path.clone());
        {
            let sent = sent.borrow();
            let last = &sent[sent.len() - 3..];
            assert_eq!(last[0]["method"], "textDocument/inlayHint");
            assert_eq!(last[0]["params"]["range"]["end"]["character"], 6);
            assert_eq!(last[1]["method"], "textDocument/codeLens");
            assert_eq!(last[2]["method"], "textDocument/inlineCompletion");
            assert_eq!(last[2]["params"]["position"]["character"], 6);
            assert_eq!(last[2]["params"]["context"]["triggerKind"], 1);
        }
        let range = json!({"start":{"line":0,"character":3},"end":{"line":0,"character":6}});
        server
            .message(json!({"id":3,"result":[
                {"range":range,"data":0},{"range":range,"data":1}
            ]}))
            .unwrap();
        server.message(json!({"id":2,"result":[
            {"position":{"line":0,"character":3},"label":[{"value":"param:"}],"kind":2,"paddingRight":true}
        ]})).unwrap();
        server
            .message(json!({"id":4,"result":{"items":[
                {"insertText":"print!()", "range":range}
            ]}}))
            .unwrap();
        assert!(received.borrow().iter().any(|e|matches!(e,Event::Annotations(_,r, Data::Hints(v)) if *r==hints && v.len()==1 && v[0].at==2 && v[0].text=="param:" && v[0].right)));
        assert!(received.borrow().iter().any(|e|matches!(e,Event::Inline(_,r,v) if *r==inline && v[0].insert=="print!()" && v[0].edit.as_ref().unwrap().replace==Some(2..5))));
        assert_eq!(sent.borrow().last().unwrap()["method"], "codeLens/resolve");
        assert_eq!(sent.borrow().last().unwrap()["params"]["data"], 0);
        server
            .message(json!({"id":5,"error":{"code":-32001,"message":"not ready"}}))
            .unwrap();
        assert_eq!(sent.borrow().last().unwrap()["params"]["data"], 1);
        server.message(json!({"id":6,"result":{"range":range, "command":{"title":"Find references","command":"references"}}})).unwrap();
        assert!(received.borrow().iter().any(|e|matches!(e,Event::Annotations(_,r, Data::Lenses(v)) if *r==lenses && v.len()==1 && v[0].title=="Find references")));
        server.query(Query::Lenses(lenses), path.clone());
        server
            .message(json!({"id":7,"result":[{"range":range, "data":2}]}))
            .unwrap();
        server.query(Query::Inline(inline), path.clone());
        let count = received.borrow().len();
        server.sync(path, "Rust".into(), "updated".into()).unwrap();
        server
            .message(json!({"id":8,"result":{"range":range, "command":{"title":"Old lens"}}}))
            .unwrap();
        server
            .message(json!({"id":9,"result":[{"insertText":"stale"}]}))
            .unwrap();
        assert_eq!(received.borrow().len(), count);
    }

    #[test]
    fn luau_configuration_completion_and_definition() {
        let sent = RefCell::new(Vec::new());
        let received = RefCell::new(Vec::new());
        let send = |v| sent.borrow_mut().push(v);
        let emit = |event| received.borrow_mut().push(event);
        let mut server = test_server(&send, &emit);
        let root = tempfile::tempdir().unwrap();
        server.luau = Some(crate::luau::configuration(root.path(), &[]));
        server
            .message(json!({"id":1,"result":{"capabilities":{"textDocumentSync":2}}}))
            .unwrap();
        server.message(json!({"id":7, "method":"workspace/configuration", "params":{
            "items":[{"section":"luau-lsp"},{"section":"luau-lsp","scopeUri":file_uri(root.path()).unwrap()}]
        }})).unwrap();
        let options = sent.borrow()[1]["result"].clone();
        assert_eq!(options[0], options[1]);
        assert_eq!(options[0]["completion"]["enabled"], true);
        assert_eq!(options[0]["sourcemap"]["autogenerate"], false);
        let path = root.path().join("example.luau");
        server
            .sync(
                path.clone(),
                "Luau".into(),
                "local value = {x = 1}\nvalue.".into(),
            )
            .unwrap();
        assert_eq!(
            sent.borrow()[2]["params"]["textDocument"]["languageId"],
            "luau"
        );
        server.query(Query::Complete(1, 6, 1), path.clone());
        server
            .message(json!({"id":2,"result":[{"label":"x","kind":5}]}))
            .unwrap();
        assert!(matches!(&received.borrow()[1], Event::Completions(c) if c[0].label == "x"));
        server.query(Query::Definition(1, 0), path.clone());
        server
            .message(json!({"id":3,"result":[{"uri":file_uri(&path).unwrap(),
            "range":{"start":{"line":0,"character":6},"end":{"line":0,"character":11}}}]}))
            .unwrap();
        assert!(matches!(&received.borrow()[2], Event::Definition(p, 0, 6) if p == &path));
    }

    #[test]
    fn resolve_uses_item_data_and_cancels_stale_selection_or_document() {
        let sent = RefCell::new(Vec::new());
        let received = RefCell::new(Vec::new());
        let send = |v| sent.borrow_mut().push(v);
        let emit = |event| received.borrow_mut().push(event);
        let mut server = test_server(&send, &emit);
        let path = std::env::current_dir().unwrap().join("metadata.rs");
        server
            .message(json!({"id":1,"result":{"capabilities":{
                "completionProvider":{"resolveProvider":true}
            }}}))
            .unwrap();
        server
            .sync(path.clone(), "Rust".into(), "🙂 f".into())
            .unwrap();
        server.query(Query::Complete(0, 3, 42), path.clone());
        server
            .message(json!({"id":2,"result":{
                "itemDefaults":{"data":{"n":1},"insertTextFormat":2},
                "items":[{"label":"first","insertText":"first($1)"},{"label":"foo","data":{"n":2}}]
            }}))
            .unwrap();
        let Event::Completions(items) = received.borrow_mut().pop().unwrap() else {
            panic!("no completion list")
        };
        let request = |index: usize| {
            items[index]
                .edit
                .as_ref()
                .unwrap()
                .resolve
                .as_ref()
                .unwrap()
                .clone()
        };
        assert_ne!(request(0).ticket, request(1).ticket);
        server.query(Query::Resolve(request(0)), path.clone());
        assert_eq!(sent.borrow()[3]["method"], "completionItem/resolve");
        assert_eq!(sent.borrow()[3]["params"]["data"]["n"], 1);
        assert_eq!(sent.borrow()[3]["params"]["insertTextFormat"], 2);
        server.query(Query::Resolve(request(1)), path.clone());
        assert_eq!(sent.borrow()[4]["method"], "$/cancelRequest");
        assert_eq!(sent.borrow()[5]["params"]["data"]["n"], 2);
        received.borrow_mut().clear();
        server
            .message(json!({"id":3,"result":{"label":"first","detail":"stale"}}))
            .unwrap();
        assert!(received.borrow().is_empty());
        server
            .message(json!({"id":4,"result":{"label":"foo","detail":"fn foo()",
            "documentation":{"kind":"plaintext","value":"Call foo."},"insertText":"unexpected",
            "additionalTextEdits":[{"newText":"unexpected"}]}}))
            .unwrap();
        let Event::Resolved(file, key, Some(detail)) = received.borrow_mut().pop().unwrap() else {
            panic!("no metadata")
        };
        assert_eq!(file, path);
        assert_eq!(key, request(1).ticket);
        assert_eq!(detail.display, "fn foo()");
        assert_eq!(detail.documentation, "Call foo.");
        assert_eq!(items[1].insert, "foo");
        server.query(Query::Resolve(request(0)), path.clone());
        server
            .message(json!({"id":5,"result":{"label":"foo","detail":"wrong"}}))
            .unwrap();
        assert!(matches!(
            received.borrow_mut().pop(),
            Some(Event::Resolved(_, _, None))
        ));
        server.query(Query::Resolve(request(0)), path.clone());
        server
            .sync(path.clone(), "Rust".into(), "🙂 fo".into())
            .unwrap();
        server
            .message(json!({"id":6,"result":{"label":"first","detail":"stale"}}))
            .unwrap();
        assert!(received.borrow().is_empty());
    }

    #[test]
    fn initialize_sync_and_discard_superseded_responses() {
        let sent = RefCell::new(Vec::new());
        let received = RefCell::new(Vec::new());
        let send = |v| sent.borrow_mut().push(v);
        let emit = |event| received.borrow_mut().push(event);
        let mut server = test_server(&send, &emit);
        let path = std::env::current_dir().unwrap().join("α #1.ts");
        let uri = file_uri(&path).unwrap();
        assert_eq!(local_path(&json!(uri)), Some(path.clone()));
        assert_eq!(local_path(&json!("https://example.com/a")), None);
        server
            .sync(path.clone(), "TypeScript".into(), "🙂abc".into())
            .unwrap();
        server.query(Query::Complete(0, 1, 1), path.clone());
        server.query(Query::Complete(0, 3, 1), path.clone());
        assert!(sent.borrow().is_empty());
        server
            .message(json!({"id":1,"result":{"capabilities":{"textDocumentSync":{"change":2}}}}))
            .unwrap();
        assert_eq!(sent.borrow()[0]["method"], "initialized");
        assert_eq!(
            sent.borrow()[1]["params"]["textDocument"]["languageId"],
            "typescript"
        );
        assert_eq!(sent.borrow().len(), 3);
        assert_eq!(sent.borrow()[2]["params"]["position"]["character"], 4);
        server
            .sync(path.clone(), "TypeScript".into(), "🙂ab".into())
            .unwrap();
        received.borrow_mut().clear();
        server
            .message(json!({"id":2,"result":[{"label":"stale"}]}))
            .unwrap();
        server.diagnostics(&json!({"uri":uri,"version":1,"diagnostics":[]}));
        assert!(received.borrow().is_empty());
        server.query(Query::Complete(0, 3, 1), path.clone());
        server
            .message(
                json!({"id":3,"result":{"items":[{"label":"abc","textEdit":{"newText":"abc()","range":{"start":{"line":0,"character":2},"end":{"line":0,"character":4}}}}]}}),
            )
            .unwrap();
        assert!(matches!(&received.borrow()[0], Event::Completions(c) if c[0].insert=="abc()"));
        let range = json!({"start":{"line":0,"character":2},"end":{"line":0,"character":4}});
        server.diagnostics(
            &json!({"uri":uri,"version":2,"diagnostics":[{"range":range,"message":"invalid"}]}),
        );
        assert!(
            matches!(&received.borrow()[1], Event::Diagnostics(_,d) if d[0].column==1 && d[0].end_column==3)
        );
        let target = server.definition(&json!([{"targetUri":uri,"targetSelectionRange":range}]));
        assert!(matches!(target, Some(Event::Definition(_, 0, 1))));
        server.close(path);
        assert_eq!(
            sent.borrow().last().unwrap()["method"],
            "textDocument/didClose"
        );
    }

    #[test]
    fn provider_requests_cancel_superseded_work_and_drop_stale_workspace_renames() {
        let sent = RefCell::new(Vec::new());
        let received = RefCell::new(Vec::new());
        let send = |v| sent.borrow_mut().push(v);
        let emit = |v| received.borrow_mut().push(v);
        let mut server = test_server(&send, &emit);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source.ts");
        let other = temp.path().join("other.ts");
        let query = |id, kind| {
            Query::Provider(ProviderRequest {
                id,
                kind,
                line: 0,
                column: 1,
                end_line: 0,
                end_column: 1,
                trusted: true,
            })
        };
        server
            .sync(path.clone(), "typescript".into(), "🙂name".into())
            .unwrap();
        server
            .sync(other.clone(), "typescript".into(), "name".into())
            .unwrap();
        server.query(query(10, Provider::References), path.clone());
        server.query(query(11, Provider::References), path.clone());
        server
            .message(json!({"id":1,"result":{"capabilities":{}}}))
            .unwrap();
        let at = sent.borrow().last().unwrap().clone();
        assert_eq!(at["id"], 2);
        assert_eq!(at["method"], "textDocument/references");
        assert_eq!(at["params"]["position"]["character"], 2);
        server.query(query(12, Provider::Implementation), path.clone());
        assert!(
            sent.borrow()
                .iter()
                .any(|m| m["method"] == "$/cancelRequest" && m["params"]["id"] == 2)
        );
        received.borrow_mut().clear();
        server
            .message(json!({"id":2,"error":{"message":"stale"}}))
            .unwrap();
        assert!(received.borrow().is_empty());
        let uri = file_uri(&path).unwrap();
        let range = json!({"start":{"line":0,"character":2},"end":{"line":0,"character":6}});
        server
            .message(json!({"id":3,"result":[{"uri":uri,"range":range}]}))
            .unwrap();
        assert!(matches!(received.borrow().as_slice(),
            [Event::Provider(p,12,ProviderResult::Locations(items))] if p==&path && items[0].column==1 && items[0].end_column==5));
        server.diagnostics(&json!({"uri":uri,"version":1,"diagnostics":[{"range":range,"message":"name", "code":"rename-me"}]}));
        server.query(query(13, Provider::QuickFix), path.clone());
        assert_eq!(
            sent.borrow().last().unwrap()["params"]["context"]["diagnostics"][0]["code"],
            "rename-me"
        );
        server.query(query(14, Provider::Rename("renamed".into())), path.clone());
        server
            .sync(other, "typescript".into(), "unrelated edit".into())
            .unwrap();
        received.borrow_mut().clear();
        server.message(json!({"id":5,"result":{"changes":{(uri.clone()):[{"range":range,"newText":"renamed"}]}}})).unwrap();
        assert!(received.borrow().is_empty());
        server.query(query(15, Provider::Declaration), path.clone());
        server
            .sync(path, "typescript".into(), "🙂changed".into())
            .unwrap();
        server
            .message(json!({"id":6,"error":{"message":"obsolete provider error"}}))
            .unwrap();
        assert!(received.borrow().is_empty());
        server.query(
            query(16, Provider::Rename("newName".into())),
            temp.path().join("source.ts"),
        );
        server
            .sync(
                temp.path().join("new.ts"),
                "typescript".into(),
                "new unsaved file".into(),
            )
            .unwrap();
        server
            .message(
                json!({"id":7,"result":{"changes":{(uri):[{"range":range,"newText":"newName"}]}}}),
            )
            .unwrap();
        assert!(received.borrow().is_empty());
    }
}
