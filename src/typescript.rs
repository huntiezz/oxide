//! TypeScript/JavaScript language service. This is the native client for
//! the installed TypeScript compiler's tsserver protocol, which is not LSP.
//! Based in part on VS Code's extensions/typescript-language-features/src/
//! tsServer/{spawner,versionProvider.electron}.ts and languageFeatures/completions.ts.
//! Copyright (c) Microsoft Corporation. Licensed under MIT, see LICENSE.txt.
use crate::lsp::completion;
use crate::lsp::{
    Completion, Diagnostic, Event, Provider, ProviderRequest, ProviderResult, providers,
};
use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

const MAX_TEXT: usize = 2 * 1024 * 1024;
const MAX_MESSAGE: usize = 32 * 1024 * 1024;

/// Resolve only installed runtimes. Never run npm, a workspace TypeScript
/// version, or a program found by searching the project's current directory.
fn installed() -> Result<(PathBuf, PathBuf), String> {
    let node =
        crate::lsp::node().ok_or("Node.js is missing from the standard installation folders.")?;
    let server = crate::lsp::runtime_file("node_modules/typescript/lib/tsserver.js")
        .or_else(|| {
            crate::lsp::code_script(&[
                "extensions/node_modules/typescript/lib/tsserver.js",
                "extensions/typescript-language-features/node_modules/typescript/lib/tsserver.js",
                "node_modules/typescript/lib/tsserver.js",
            ])
        })
        .or_else(|| global_typescript(&node))
        .ok_or("No installed VS Code or global TypeScript server was found.")?;
    Ok((node, server))
}

#[cfg(windows)]
fn global_typescript(node: &Path) -> Option<PathBuf> {
    node.parent()
        .map(Path::to_owned)
        .into_iter()
        .chain(std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("npm")))
        .find_map(|base| {
            crate::lsp::installed_file(&base, "node_modules/typescript/lib/tsserver.js")
        })
}

#[cfg(not(windows))]
fn global_typescript(node: &Path) -> Option<PathBuf> {
    let user = std::env::home_dir();
    node.ancestors()
        .nth(2)
        .map(Path::to_owned)
        .into_iter()
        .chain(["/opt/homebrew", "/usr/local", "/usr"].map(PathBuf::from))
        .chain(user.as_ref().map(|p| p.join(".npm-global")))
        .chain(user.map(|p| p.join(".local")))
        .find_map(|prefix| {
            [
                "lib/node_modules/typescript/lib/tsserver.js",
                "share/nodejs/typescript/lib/tsserver.js",
            ]
            .iter()
            .find_map(|name| crate::lsp::installed_file(&prefix, name))
        })
}

fn supports_partial(server: &Path) -> bool {
    let Some(package) = server
        .parent()
        .and_then(Path::parent)
        .map(|p| p.join("package.json"))
    else {
        return false;
    };
    let Some(info) = fs::File::open(package)
        .ok()
        .and_then(|f| serde_json::from_reader::<_, Value>(f.take(512 * 1024)).ok())
    else {
        return false;
    };
    info["name"] == "typescript"
        && info["version"]
            .as_str()
            .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
            .is_some_and(|major| major >= 5)
}

enum Request {
    Sync(PathBuf, String),
    Close(PathBuf),
    Ask(PathBuf, Query),
    Message(Value),
    Failed(String),
    Stop,
}
#[derive(Debug)]
enum Query {
    Provider(ProviderRequest),
    FixDiagnostics(ProviderRequest, bool),
    Complete(usize, usize, u64),
    Details(Vec<Completion>),
    Resolve(completion::Resolver),
    Inlays(crate::annotations::Request),
    Lenses(crate::annotations::Request),
    LensDetail(Box<crate::annotations::Batch>),
    Hover(usize, usize, u8),
    Definition(usize, usize),
    Signature(usize, usize, u64),
    Format(usize, bool),
    Syntax,
    Semantic,
    Tokens(crate::semantic::Request),
    Highlights(crate::document_highlights::Request),
}
impl Query {
    fn group(&self) -> u8 {
        match self {
            Self::Complete(..) | Self::Details(..) => 0,
            Self::Hover(..) => 1,
            Self::Definition(..) => 2,
            Self::Signature(..) => 3,
            Self::Format(..) => 4,
            Self::Syntax => 5,
            Self::Semantic => 6,
            Self::Provider(_) | Self::FixDiagnostics(..) => 7,
            Self::Tokens(_) => 8,
            Self::Highlights(_) => 9,
            Self::Resolve(_) => 10,
            Self::Inlays(_) => 11,
            Self::Lenses(_) | Self::LensDetail(_) => 12,
        }
    }
}

pub struct Client {
    tx: Sender<Request>,
    events: Receiver<Event>,
}
impl Client {
    pub fn start(root: &Path, ctx: &egui::Context, partial: bool) -> Result<Self, String> {
        let (node, server) = installed()?;
        // Old servers can silently ignore --serverMode and read a workspace's
        // tsconfig. Restrict automatic open-file analysis to supported versions.
        if partial && !supports_partial(&server) {
            return Err("Open-file analysis requires an installed TypeScript 5 or newer.".into());
        }
        let root = std::path::absolute(root).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(node);
        // Keep the host default of no workspace plugin loading. No global
        // plugins, probe locations, logging switches, or telemetry flag.
        cmd.arg(&server)
            .args([
                "--useInferredProjectPerProjectRoot",
                "--disableAutomaticTypingAcquisition",
                "--noGetErrOnBackgroundUpdate",
                "--suppressDiagnosticEvents",
            ])
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .env_remove("NODE_COMPILE_CACHE")
            .env_remove("NODE_V8_COVERAGE")
            .env_remove("TSS_LOG")
            .current_dir(server.parent().ok_or("Invalid TypeScript path")?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if partial {
            cmd.args(["--serverMode", "partialSemantic"]);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Cannot start tsserver: {e}"))?;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        let (writes, writer) = mpsc::channel::<Value>();
        let (out, events) = mpsc::channel();
        let fail = tx.clone();
        let input = tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            for msg in writer {
                // Requests are newline-delimited. Only replies use byte framing.
                if let Err(e) = serde_json::to_writer(&mut stdin, &msg)
                    .map_err(io::Error::from)
                    .and_then(|_| stdin.write_all(b"\n"))
                    .and_then(|_| stdin.flush())
                {
                    let _ = fail.send(Request::Failed(e.to_string()));
                    break;
                }
            }
        });
        thread::spawn(move || {
            loop {
                match read_reply(&mut stdout) {
                    Ok(msg) if msg["type"] == "response" => {
                        if input.send(Request::Message(msg)).is_err() {
                            break;
                        }
                    }
                    // Drop all unsolicited events, including server statistics.
                    Ok(_) => {}
                    Err(e) => {
                        let _ = input.send(Request::Failed(e.to_string()));
                        break;
                    }
                }
            }
        });
        thread::spawn(move || {
            let emit = |ev| {
                let _ = out.send(ev);
                ctx.request_repaint();
            };
            let mut session = Session {
                partial,
                root,
                docs: HashMap::new(),
                pending: HashMap::new(),
                seq: 0,
                writes,
                emit: &emit,
            };
            let reason = session.run(rx);
            // The child is exclusively ours. Drop never blocks the editor.
            let _ = child.kill();
            let _ = child.wait();
            emit(Event::Stopped(reason));
        });
        Ok(Self { tx, events })
    }
    pub fn sync(&mut self, path: &Path, _language: &str, text: &str) {
        if text.len() <= MAX_TEXT {
            let _ = self.tx.send(Request::Sync(path.into(), text.to_owned()));
        } else {
            self.close(path)
        }
    }
    pub fn close(&mut self, path: &Path) {
        let _ = self.tx.send(Request::Close(path.into()));
    }
    fn ask(&self, path: &Path, q: Query) {
        let _ = self.tx.send(Request::Ask(path.into(), q));
    }
    pub fn complete(&mut self, path: &Path, line: usize, column: usize, revision: u64) {
        self.ask(path, Query::Complete(line, column, revision));
    }
    pub fn annotations(&mut self, path: &Path, request: crate::annotations::Request) {
        use crate::annotations::Kind;
        self.ask(
            path,
            match request.kind {
                Kind::Hints(_) => Query::Inlays(request),
                Kind::Lenses(_) => Query::Lenses(request),
            },
        );
    }
    pub fn resolve(&mut self, path: &Path, request: completion::Resolver) {
        self.ask(path, Query::Resolve(request));
    }
    pub fn highlights(&mut self, path: &Path, request: crate::document_highlights::Request) {
        self.ask(path, Query::Highlights(request));
    }
    pub fn semantic(&mut self, path: &Path, request: crate::semantic::Request) {
        self.ask(path, Query::Tokens(request));
    }
    pub fn signature(&mut self, path: &Path, line: usize, column: usize, ticket: u64) {
        self.ask(path, Query::Signature(line, column, ticket));
    }
    pub fn hover(&mut self, path: &Path, line: usize, column: usize) {
        self.hover_at(path, line, column, 0);
    }
    pub fn hover_at(&self, path: &Path, line: usize, column: usize, level: u8) {
        self.ask(path, Query::Hover(line, column, level.min(10)));
    }
    pub fn definition(&mut self, path: &Path, line: usize, column: usize) {
        self.ask(path, Query::Definition(line, column));
    }
    pub fn provider(&mut self, path: &Path, request: ProviderRequest) {
        self.ask(path, Query::Provider(request));
    }
    pub fn format(&mut self, path: &Path, tab_size: usize, insert_spaces: bool) {
        self.ask(path, Query::Format(tab_size, insert_spaces));
    }
    pub fn poll(&mut self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(Request::Stop);
    }
}

fn read_reply(reader: &mut impl BufRead) -> io::Result<Value> {
    let mut left = 8192;
    let mut length = None;
    loop {
        let mut line = String::new();
        let size = reader.by_ref().take(left).read_line(&mut line)?;
        if size == 0 {
            return Err(io::Error::other("TypeScript server closed the output pipe"));
        }
        left -= size as u64;
        if line.trim().is_empty() && length.is_some() {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let len = length
        .filter(|n| *n <= MAX_MESSAGE)
        .ok_or_else(|| io::Error::other("Invalid TypeScript reply length"))?;
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

struct Source {
    text: String,
    starts: Vec<usize>,
    diagnostics: Vec<Diagnostic>,
    diagnostic_details: Vec<Value>,
    due: Option<Instant>,
}
impl Source {
    fn new(text: String) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self {
            text,
            starts,
            diagnostics: vec![],
            diagnostic_details: vec![],
            due: Some(Instant::now() + Duration::from_millis(320)),
        }
    }
    fn line(&self, row: usize) -> Option<&str> {
        let start = *self.starts.get(row)?;
        let end = self.starts.get(row + 1).copied().unwrap_or(self.text.len());
        Some(self.text[start..end].trim_end_matches(['\n', '\r']))
    }
    fn position(&self, byte: usize) -> (usize, usize) {
        let n = self.starts.partition_point(|s| *s <= byte) - 1;
        (
            n + 1,
            self.text[self.starts[n]..byte].encode_utf16().count() + 1,
        )
    }
    fn change(&self, text: &str) -> Value {
        // Compute one contiguous edit in the old coordinate space.
        let mut start = self
            .text
            .bytes()
            .zip(text.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        while !self.text.is_char_boundary(start) {
            start -= 1
        }
        let mut tail = self.text[start..]
            .bytes()
            .rev()
            .zip(text[start..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        while !self.text.is_char_boundary(self.text.len() - tail) {
            tail -= 1
        }
        let (s, so) = self.position(start);
        let (e, eo) = self.position(self.text.len() - tail);
        json!({"start":{"line":s,"offset":so},"end":{"line":e,"offset":eo},"newText":&text[start..text.len()-tail]})
    }
    /// Return zero-based row, scalar column and UTF-8 byte position. Reject
    /// offsets that split surrogate pairs instead of silently shifting edits.
    fn local(&self, pos: &Value) -> Option<(usize, usize, usize)> {
        let row = usize::try_from(pos["line"].as_u64()?)
            .ok()?
            .checked_sub(1)?;
        let mut units = usize::try_from(pos["offset"].as_u64()?)
            .ok()?
            .checked_sub(1)?;
        let mut byte = self.starts.get(row).copied()?;
        let mut col = 0;
        for c in self.line(row)?.chars() {
            if units == 0 {
                break;
            }
            units = units.checked_sub(c.len_utf16())?;
            byte += c.len_utf8();
            col += 1;
        }
        (units == 0).then_some((row, col, byte))
    }
    fn diagnostic(&self, d: &Value) -> Option<Diagnostic> {
        let (line, column, start) = self.local(&d["start"])?;
        let (end_line, end_column, end) = self.local(&d["end"])?;
        if end < start {
            return None;
        }
        let severity = match d["category"].as_str() {
            Some("warning") => 2,
            Some("suggestion") => 4,
            Some("message") => 3,
            _ => 1,
        };
        let message = format!("{}  ts({})", d["text"].as_str()?, d["code"].as_u64()?);
        Some(Diagnostic {
            source: d["source"].as_str().unwrap_or("ts").into(),
            line,
            column,
            end_line,
            end_column,
            severity,
            message,
        })
    }
    fn formatted(&self, changes: &Value) -> Option<String> {
        let mut edits = vec![];
        for item in changes.as_array()? {
            let start = self.local(&item["start"])?.2;
            let end = self.local(&item["end"])?.2;
            edits.push((start, end, item["newText"].as_str()?));
        }
        edits.sort_by_key(|(start, end, _)| (*start, *end));
        let mut result = String::with_capacity(self.text.len());
        let mut prev = 0;
        for (start, end, new) in edits {
            if start < prev || end < start {
                return None;
            }
            result.push_str(&self.text[prev..start]);
            result.push_str(new);
            prev = end;
        }
        result.push_str(&self.text[prev..]);
        Some(result.replace("\r\n", "\n"))
    }
}

const DETAIL_LIMIT: usize = 10;

struct Session<'a> {
    partial: bool,
    root: PathBuf,
    docs: HashMap<PathBuf, Source>,
    pending: HashMap<u64, (PathBuf, Query)>,
    seq: u64,
    writes: Sender<Value>,
    emit: &'a dyn Fn(Event),
}

impl Session<'_> {
    fn run(&mut self, rx: Receiver<Request>) -> String {
        self.send("configure",json!({"hostInfo":"oxide","preferences":{
            "providePrefixAndSuffixTextForRename":true,
            "includePackageJsonAutoImports":"off","includeCompletionsForModuleExports":!self.partial,
            "allowTextChangesInNewFiles":!self.partial,
            "includeCompletionsWithSnippetText":true,"includeCompletionsForImportStatements":!self.partial}}));
        self.send(
            "compilerOptionsForInferredProjects",
            json!({"options":{
            "target":"esnext","module":"esnext","moduleResolution":"bundler",
            "allowJs":true,"allowNonTsExtensions":true,"jsx":"react-jsx","strict":true,
            "allowSyntheticDefaultImports":true,"noEmit":true}}),
        );
        (self.emit)(Event::Status(if self.partial {
            "TypeScript · open files only".into()
        } else {
            "TypeScript and JavaScript IntelliSense ready".into()
        }));
        loop {
            // Run diagnostics after a pause so editing takes priority.
            let now = Instant::now();
            let mut due = vec![];
            let mut timeout = Duration::from_secs(60);
            for (file, doc) in &mut self.docs {
                if let Some(t) = doc.due {
                    if t <= now {
                        doc.due = None;
                        due.push(file.clone())
                    } else {
                        timeout = timeout.min(t - now)
                    }
                }
            }
            for file in due {
                self.ask(file.clone(), Query::Syntax);
                if !self.partial {
                    self.ask(file, Query::Semantic);
                }
            }
            match rx.recv_timeout(timeout) {
                Ok(Request::Sync(p, text)) => self.sync(p, text),
                Ok(Request::Close(p)) => {
                    self.pending.retain(|_, (f, q)| f != &p && q.group() != 7);
                    if self.docs.remove(&p).is_some() {
                        self.send("updateOpen", json!({"closedFiles":[p]}));
                        (self.emit)(Event::Diagnostics(p, vec![]));
                    }
                }
                Ok(Request::Ask(p, q)) => self.ask(p, q),
                Ok(Request::Message(msg)) => self.handle(msg),
                Ok(Request::Failed(msg)) => return format!("TypeScript server: {msg}"),
                Ok(Request::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return "TypeScript server stopped".into();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn send(&mut self, cmd: &str, args: Value) -> u64 {
        self.seq += 1;
        let _ = self
            .writes
            .send(json!({"seq":self.seq,"type":"request","command":cmd,"arguments":args}));
        self.seq
    }
    fn sync(&mut self, p: PathBuf, text: String) {
        let args = if let Some(prev) = self.docs.get(&p) {
            if prev.text == text {
                return;
            }
            json!({"changedFiles":[{"fileName":p,"textChanges":[prev.change(&text)]}]})
        } else {
            json!({"openFiles":[{"file":p,"fileContent":text,"projectRootPath":self.root}]})
        };
        // Any in-flight response for the old snapshot is now stale.
        self.pending.retain(|_, (f, q)| f != &p && q.group() != 7);
        self.docs.insert(p, Source::new(text));
        self.send("updateOpen", args);
    }
    fn formatting_options(&mut self, path: &Path, tab: usize, spaces: bool) {
        self.send("configure",json!({"file":path,"formatOptions":{
            "tabSize":tab,"indentSize":tab,"newLineCharacter":"\n","convertTabsToSpaces":spaces,
            "insertSpaceAfterCommaDelimiter":true,"insertSpaceBeforeAndAfterBinaryOperators":true,
            "insertSpaceAfterKeywordsInControlFlowStatements":true,
            "insertSpaceBeforeFunctionParenthesis":false,
            "insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces":true
        }}));
    }
    fn ask(&mut self, p: PathBuf, q: Query) {
        let Some(doc) = self.docs.get(&p) else {
            if let Query::Provider(req) = q {
                (self.emit)(Event::Provider(
                    p,
                    req.id,
                    ProviderResult::Error("Open a saved file first".into()),
                ));
            }
            return;
        };
        let (cmd, args) = match q {
            Query::Provider(ref request) => {
                let query = request.ts_query(&p, &doc.text, &doc.diagnostic_details);
                match query {
                    Ok(query) => {
                        if let Provider::FormatSelection { tab, spaces } = request.kind {
                            self.formatting_options(&p, tab, spaces);
                        }
                        query
                    }
                    Err(_) if request.kind == Provider::QuickFix => {
                        // A quick fix may precede the idle diagnostic pass.
                        self.ask(p, Query::FixDiagnostics(request.clone(), !self.partial));
                        return;
                    }
                    Err(message) => {
                        (self.emit)(Event::Provider(
                            p,
                            request.id,
                            ProviderResult::Error(message.into()),
                        ));
                        return;
                    }
                }
            }
            Query::FixDiagnostics(_, semantic) => (
                if semantic {
                    "semanticDiagnosticsSync"
                } else {
                    "syntacticDiagnosticsSync"
                },
                json!({"file":p}),
            ),
            Query::Complete(r, c, _)
            | Query::Hover(r, c, _)
            | Query::Definition(r, c)
            | Query::Signature(r, c, _) => {
                let Some(line) = doc.line(r) else { return };
                let offset = line.chars().take(c).map(char::len_utf16).sum::<usize>() + 1;
                let mut args = json!({"file":p,"line":r+1,"offset":offset});
                let cmd = match q {
                    Query::Complete(..) => {
                        args["prefix"] = json!(word(line, c));
                        args["includeExternalModuleExports"] =
                            json!(!self.partial && word(line, c).chars().count() >= 2);
                        args["includeInsertTextCompletions"] = json!(true);
                        "completionInfo"
                    }
                    Query::Hover(_, _, level) => {
                        args["verbosityLevel"] = json!(level);
                        "quickinfo"
                    }
                    Query::Definition(..) => "definition",
                    _ => "signatureHelp",
                };
                (cmd, args)
            }
            Query::Format(tab, spaces) => {
                let (line, col) = doc.position(doc.text.len());
                self.formatting_options(&p, tab, spaces);
                (
                    "format",
                    json!({"file":p,"line":1,"offset":1,"endLine":line,"endOffset":col}),
                )
            }
            Query::Highlights(ref request) => {
                let mut files = vec![p.as_path()];
                if let Some(other) = request
                    .other_native()
                    .filter(|path| self.docs.contains_key(*path))
                {
                    files.push(other);
                }
                (
                    "documentHighlights",
                    json!({
                        "file":p,"line":request.row+1,"offset":request.column+1,"filesToSearch":files
                    }),
                )
            }
            Query::Tokens(request) => (
                "encodedSemanticClassifications-full",
                json!({
                    "file":p,"start":request.start,"length":request.end-request.start,"format":"2020",
                }),
            ),
            Query::Syntax => ("syntacticDiagnosticsSync", json!({"file":p})),
            Query::Semantic => ("semanticDiagnosticsSync", json!({"file":p})),
            Query::Resolve(ref request) => {
                let completion::Target::TypeScript { name, row, column } = &*request.target else {
                    return;
                };
                (
                    "completionEntryDetails",
                    json!({
                        "file":p,"line":row + 1,"offset":column + 1,"entryNames":[name],
                    }),
                )
            }
            Query::Inlays(request) => {
                let crate::annotations::Kind::Hints(options) = request.kind else {
                    return;
                };
                // tsserver reads per-file preferences only when given the
                // configure request's formatOptions object as well.
                self.send(
                    "configure",
                    json!({"file":p,"formatOptions":{},"preferences":options.preferences()}),
                );
                (
                    "provideInlayHints",
                    json!({"file":p,"start":request.offset,"length":request.end-request.offset}),
                )
            }
            Query::Lenses(_) => ("navtree", json!({"file":p})),
            Query::Details(_) | Query::LensDetail(_) => return,
        };
        self.pending.retain(|_, (file, old)| {
            old.group() != q.group() || (matches!(q, Query::Syntax | Query::Semantic) && *file != p)
        });
        let id = self.send(cmd, args);
        self.pending.insert(id, (p, q));
    }
    fn next_lens(&mut self, path: PathBuf, mut batch: crate::annotations::Batch) {
        if let Some((method, params)) = batch.next_task() {
            let id = self.send(method, params);
            self.pending
                .insert(id, (path, Query::LensDetail(Box::new(batch))));
        } else {
            (self.emit)(Event::Annotations(path, batch.request, batch.finish()));
        }
    }
    fn handle(&mut self, msg: Value) {
        let Some(id) = msg["request_seq"].as_u64() else {
            return;
        };
        let Some((path, q)) = self.pending.remove(&id) else {
            return;
        };
        let Some(doc) = self.docs.get_mut(&path) else {
            return;
        };
        let body = &msg["body"];
        match q {
            Query::Provider(request) => {
                let reply = if msg["success"] == false {
                    let message = msg["message"]
                        .as_str()
                        .unwrap_or("TypeScript could not complete this operation.");
                    ProviderResult::Error(
                        message
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .chars()
                            .take(400)
                            .collect(),
                    )
                } else {
                    let files = self
                        .docs
                        .iter()
                        .map(|(path, doc)| (path, doc.text.as_str(), None));
                    providers::decode(
                        providers::Wire::TypeScript,
                        &request,
                        &path,
                        &self.root,
                        files,
                        body,
                    )
                };
                if request.kind == Provider::QuickFix
                    && request.trusted
                    && !self.partial
                    && matches!(&reply,ProviderResult::Actions(actions) if actions.is_empty())
                {
                    self.ask(
                        path,
                        Query::Provider(ProviderRequest {
                            kind: Provider::Refactors,
                            ..request
                        }),
                    );
                    return;
                }
                (self.emit)(Event::Provider(path, request.id, reply));
            }
            Query::FixDiagnostics(request, semantic) => {
                let errors = body.as_array().map(Vec::as_slice).unwrap_or_default();
                match request.ts_query(&path, &doc.text, errors) {
                    Ok((cmd, args)) => {
                        let key = self.send(cmd, args);
                        self.pending.insert(key, (path, Query::Provider(request)));
                    }
                    Err(_) if semantic => self.ask(path, Query::FixDiagnostics(request, false)),
                    Err(_) if request.trusted && !self.partial => {
                        self.ask(
                            path,
                            Query::Provider(ProviderRequest {
                                kind: Provider::Refactors,
                                ..request
                            }),
                        );
                    }
                    Err(message) => (self.emit)(Event::Provider(
                        path,
                        request.id,
                        ProviderResult::Error(message.into()),
                    )),
                }
            }
            Query::Inlays(request) => {
                let data = crate::annotations::ts_hints(&doc.text, request, body);
                (self.emit)(Event::Annotations(path, request, data));
            }
            Query::Lenses(request) => {
                let batch = crate::annotations::Batch::typescript(request, &path, &doc.text, body);
                self.next_lens(path, batch);
            }
            Query::LensDetail(mut batch) => {
                batch.resolve(body);
                self.next_lens(path, *batch);
            }
            Query::Highlights(request) => {
                let data = crate::document_highlights::typescript(&path, &doc.text, body);
                let linked = request.other_native().and_then(|other| {
                    let doc = self.docs.get(other)?;
                    crate::document_highlights::typescript(other, &doc.text, body)
                });
                (self.emit)(Event::Highlights(path, request, data, linked));
            }
            Query::Tokens(request) => {
                (self.emit)(Event::Semantic(
                    path,
                    request,
                    crate::semantic::Data::typescript(body),
                ));
            }
            Query::Syntax | Query::Semantic => {
                if matches!(q, Query::Syntax) {
                    doc.diagnostic_details.clear();
                    doc.diagnostics.clear()
                }
                if let Some(errors) = body.as_array() {
                    for e in errors.iter().take(1000) {
                        if let Some(d) = doc.diagnostic(e) {
                            doc.diagnostic_details.push(e.clone());
                            doc.diagnostics.push(d);
                        }
                    }
                }
                if self.partial || matches!(q, Query::Semantic) {
                    (self.emit)(Event::Diagnostics(path, doc.diagnostics.clone()))
                }
            }
            Query::Complete(r, c, revision) => {
                let Some(line) = doc.line(r) else { return };
                let prefix = word(line, c).to_lowercase();
                let rope = ropey::Rope::from_str(&doc.text);
                let Some(at) = completion::Snapshot::native(&rope, &path, revision, r, c) else {
                    return;
                };
                let mut items = complete_at(body, &prefix, &at, !self.partial);
                if items.is_empty() {
                    (self.emit)(Event::Completions(items));
                    return;
                }
                let column = line.chars().take(c).map(char::len_utf16).sum::<usize>();
                // Resolve only the first screenful in bulk. Additional members
                // keep the original UTF-16 position for selection-driven JSDoc.
                for item in items.iter_mut().skip(DETAIL_LIMIT) {
                    if let Some(plan) = &mut item.edit
                        && plan.pending_import.is_none()
                    {
                        plan.resolve =
                            Some(completion::Resolver::new(completion::Target::TypeScript {
                                name: item.label.clone(),
                                row: r,
                                column,
                            }));
                    }
                }
                // Show the ranked names as soon as possible. TypeScript can
                // spend considerably longer resolving signatures and JSDoc.
                let ready: Vec<_> = items
                    .iter()
                    .filter(|item| pending(item).is_none())
                    .cloned()
                    .collect();
                if !ready.is_empty() {
                    (self.emit)(Event::Completions(ready));
                }
                let names: Vec<_> = items
                    .iter()
                    .enumerate()
                    .filter(|(i, item)| *i < DETAIL_LIMIT || pending(item).is_some())
                    .take(DETAIL_LIMIT + 30)
                    .map(|(_, item)| pending(item).cloned().unwrap_or_else(|| json!(item.label)))
                    .collect();
                let args = json!({"file":path,"line":r+1,"offset":column+1,"entryNames":names});
                let key = self.send("completionEntryDetails", args);
                self.pending.insert(key, (path, Query::Details(items)));
            }
            Query::Resolve(request) => {
                let completion::Target::TypeScript { name, .. } = &*request.target else {
                    return;
                };
                let detail = body
                    .as_array()
                    .and_then(|entries| entries.first())
                    .filter(|entry| entry["name"].as_str() == Some(name.as_str()))
                    .map(|entry| completion::Detail {
                        display: parts(&entry["displayParts"]),
                        documentation: documentation(entry),
                    });
                (self.emit)(Event::Resolved(path, request.ticket, detail));
            }
            Query::Details(mut items) => {
                let mut changed = false;
                let mut rope = None;
                for detail in body
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(DETAIL_LIMIT + 30)
                {
                    let Some(name) = detail["name"].as_str() else {
                        continue;
                    };
                    let mut source = parts(&detail["source"]);
                    if source.is_empty() {
                        source = parts(&detail["sourceDisplay"]);
                    }
                    let Some(slot) =
                        detail_slot(&items, name, &source, detail["codeActions"].is_array())
                    else {
                        continue;
                    };
                    let item = &mut items[slot];
                    if pending(item).is_some() {
                        let text = rope.get_or_insert_with(|| ropey::Rope::from_str(&doc.text));
                        let Some(plan) = &mut item.edit else {
                            continue;
                        };
                        if plan.resolve_import(text, detail).is_none() {
                            continue;
                        }
                        changed = true;
                    }
                    let display = parts(&detail["displayParts"]);
                    if !display.is_empty() && item.detail != display {
                        item.detail = display;
                        changed = true;
                    }
                    if !source.is_empty() && !item.detail.contains(&source) {
                        item.detail.push_str("  ");
                        item.detail.push_str(&source);
                        changed = true;
                    }
                    item.documentation = documentation(detail);
                    changed |= !item.documentation.is_empty();
                }
                items.retain(|item| pending(item).is_none());
                if changed || items.is_empty() {
                    (self.emit)(Event::Completions(items));
                }
            }
            Query::Hover(r, c, level) => {
                if let Some(display) = body["displayString"].as_str() {
                    let doc = documentation(body);
                    let s = format!("{display}\n\n{doc}");
                    let verbosity = crate::lsp::Verbosity {
                        level,
                        more: level < 10 && body["canIncreaseVerbosityLevel"] == true,
                        less: level > 0,
                        extension: false,
                    };
                    (self.emit)(Event::Hover(path, r, c, s.trim().into(), Some(verbosity)));
                }
            }
            Query::Signature(_, _, ticket) => {
                (self.emit)(Event::Signature(path, ticket, signature(body)))
            }
            Query::Definition(..) => {
                if let Some(loc) = body.as_array().and_then(|locs| locs.first())
                    && let Some(file) = loc["file"].as_str()
                    && let Some((target, row, col)) =
                        self.definition(Path::new(file), &loc["start"])
                {
                    (self.emit)(Event::Definition(target, row, col));
                } else {
                    (self.emit)(Event::Status("No TypeScript definition found".into()));
                }
            }
            Query::Format(..) => {
                if let Some(text) = doc.formatted(body) {
                    (self.emit)(Event::Formatted(path, text))
                } else {
                    (self.emit)(Event::Status("Could not format this document.".into()));
                }
            }
        }
    }
    fn definition(&self, path: &Path, start: &Value) -> Option<(PathBuf, usize, usize)> {
        if !path.is_absolute() {
            return None;
        }
        let mut path: PathBuf = path.components().collect();
        if let Some((p, doc)) = self.docs.get_key_value(&path) {
            let (r, c, _) = doc.local(start)?;
            return Some((p.clone(), r, c));
        }
        // Never follow non-local URIs or UNC destinations supplied by a project.
        if cfg!(windows) && path.to_string_lossy().starts_with(r"\\") {
            return None;
        }
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
            return None;
        }
        let text = fs::read_to_string(&path).ok()?;
        let source = Source::new(text.trim_start_matches('\u{feff}').to_owned());
        let (row, col, _) = source.local(start)?;
        if let Ok(rel) = path.strip_prefix(&self.root) {
            path = self.root.join(rel)
        }
        Some((path, row, col))
    }
}
fn word(line: &str, col: usize) -> String {
    let end = line.char_indices().nth(col).map_or(line.len(), |(i, _)| i);
    line[..end]
        .rsplit(|c: char| !(c == '_' || c == '$' || c.is_alphanumeric()))
        .next()
        .unwrap_or("")
        .into()
}
fn parts(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["text"].as_str())
        .collect()
}
fn documentation(detail: &Value) -> String {
    let mut result = parts(&detail["documentation"]);
    for tag in detail["tags"].as_array().into_iter().flatten() {
        let Some(name) = tag["name"].as_str() else {
            continue;
        };
        if !result.is_empty() {
            result.push('\n');
        }
        result.push('@');
        result.push_str(name);
        let text = parts(&tag["text"]);
        if !text.is_empty() {
            result.push(' ');
            result.push_str(&text);
        }
    }
    result
}
fn signature(body: &Value) -> Option<crate::lsp::SignatureHelp> {
    use crate::lsp::{Signature, SignatureHelp};
    let selected = body["selectedItemIndex"].as_u64().unwrap_or(0) as usize;
    let active = body["argumentIndex"].as_u64().unwrap_or(0) as usize;
    let list = body["items"].as_array()?;
    let selected = if selected < list.len() { selected } else { 0 };
    let mut help = SignatureHelp {
        items: Vec::new(),
        selected: 0,
    };
    for (n, item) in list
        .iter()
        .enumerate()
        .skip(selected.saturating_sub(31))
        .take(32)
    {
        let Some(params) = item["parameters"].as_array() else {
            continue;
        };
        let mut label = parts(&item["prefixDisplayParts"]);
        let separator = parts(&item["separatorDisplayParts"]);
        let mut argument = None;
        let mut parameter = String::new();
        let index = if item["isVariadic"] == true {
            active.min(params.len().saturating_sub(1))
        } else {
            active
        };
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                label.push_str(&separator);
            }
            let start = label.len();
            label.push_str(&parts(&p["displayParts"]));
            if i == index {
                argument = Some(start..label.len());
                let docs = parts(&p["documentation"]);
                if !docs.is_empty() {
                    parameter = format!("{} — {}", p["name"].as_str().unwrap_or(""), docs);
                }
            }
            if label.len() > 2048 {
                break;
            }
        }
        label.push_str(&parts(&item["suffixDisplayParts"]));
        if label.trim().is_empty() {
            continue;
        }
        if n == selected {
            help.selected = help.items.len();
        }
        label.truncate(label.floor_char_boundary(2048.min(label.len())));
        parameter.truncate(parameter.floor_char_boundary(768.min(parameter.len())));
        let mut documentation = parts(&item["documentation"]);
        documentation.truncate(documentation.floor_char_boundary(2048.min(documentation.len())));
        help.items.push(Signature {
            argument: argument.filter(|r| r.end <= label.len()),
            label,
            parameter,
            documentation,
        });
    }
    (!help.items.is_empty()).then_some(help)
}

fn pending(item: &Completion) -> Option<&Value> {
    item.edit.as_ref()?.pending_import.as_ref()
}

/// TypeScript can omit entries from a details response. Match an exact
/// import module when available; the display module can instead be a
/// shortened specifier. In that case interchangeable candidates may share
/// the same insertion, but edits for a different insertion must never win.
fn detail_slot(items: &[Completion], name: &str, source: &str, actions: bool) -> Option<usize> {
    let mut local = None;
    let mut import = None::<usize>;
    let mut ambiguous = false;
    for (index, item) in items.iter().enumerate().filter(|(_, i)| i.label == name) {
        let Some(query) = pending(item) else {
            if local.is_none() {
                local = Some(index);
            }
            continue;
        };
        if !actions {
            continue;
        }
        if !source.is_empty()
            && (query["source"] == source || query["data"]["moduleSpecifier"] == source)
        {
            return Some(index);
        }
        if let Some(first) = import {
            let other = &items[first];
            let edits = other.edit.as_ref().zip(item.edit.as_ref());
            if other.insert != item.insert
                || other.snippet != item.snippet
                || !edits
                    .is_some_and(|(a, b)| a.replace == b.replace && a.insert_end == b.insert_end)
            {
                ambiguous = true;
            }
        } else {
            import = Some(index);
        }
    }
    if ambiguous {
        return None;
    }
    if import.is_some() {
        return import;
    }
    if !actions || source.is_empty() {
        local
    } else {
        None
    }
}

#[cfg(test)]
fn complete(body: &Value, prefix: &str) -> Vec<Completion> {
    let rope = ropey::Rope::from_str(prefix);
    let at =
        completion::Snapshot::native(&rope, Path::new("test.ts"), 1, 0, rope.len_chars()).unwrap();
    complete_at(body, prefix, &at, false)
}
fn complete_at(
    body: &Value,
    prefix: &str,
    at: &completion::Snapshot<'_>,
    allow_imports: bool,
) -> Vec<Completion> {
    let mut entries: Vec<_> = body["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if item["hasAction"] == true && !allow_imports {
                return None;
            }
            let name = item["name"].as_str()?;
            let filter = item["filterText"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(name);
            let score = completion::quality(prefix, filter)?;
            let rank = item["sortText"].as_str().unwrap_or("99");
            let default_score = !prefix.is_empty() || !at.matches_accessor(item, body);
            Some(((default_score, score, rank), name.to_lowercase(), item))
        })
        .collect();
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    entries
        .into_iter()
        .take(150)
        .filter_map(|(_, _, e)| {
            let label = e["name"].as_str().unwrap_or("");
            let detail = e["kind"].as_str().unwrap_or("text");
            let kind = match detail {
                "method" | "getter" | "setter" => 2,
                "function" | "local function" => 3,
                "constructor" => 4,
                "var" | "local var" | "let" | "parameter" | "alias" => 6,
                "class" | "local class" => 7,
                "interface" => 8,
                "module" | "external module name" => 9,
                "property" | "jsx attribute" => 10,
                "enum" => 13,
                "keyword" => 14,
                "script" => 17,
                "directory" => 19,
                "enum member" => 20,
                "const" => 21,
                "type" => 22,
                "type parameter" => 25,
                _ => 1,
            };
            let insert = e["insertText"].as_str().unwrap_or(label);
            if label.is_empty()
                || label.len() > 4096
                || insert.len() > 65536
                || insert.contains('\0')
            {
                return None;
            }
            Some(Completion {
                label: label.to_owned(),
                kind,
                detail: detail.to_owned(),
                documentation: String::new(),
                insert: completion::normalized(insert),
                snippet: e["isSnippet"] == true,
                edit: Some(at.typescript(e, body)?),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, io::Cursor};

    #[test]
    fn global_typescript_uses_platform_node_install_layout() {
        let dir = tempfile::tempdir().unwrap();
        let (node, modules) = if cfg!(windows) {
            ("node.exe", "node_modules")
        } else {
            ("bin/node", "lib/node_modules")
        };
        let node = dir.path().join(node);
        let script = dir.path().join(modules).join("typescript/lib/tsserver.js");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&node, "").unwrap();
        fs::write(&script, "").unwrap();
        assert_eq!(global_typescript(&node), Some(script));
    }

    #[test]
    fn tsserver_unicode_boundaries() {
        let src = Source::new("x\n🐳.toStr\n".into());
        assert_eq!(src.position(src.text.len()), (3, 1));
        assert_eq!(src.local(&json!({"line":2,"offset":2})), None);
        assert_eq!(src.local(&json!({"line":2,"offset":3})), Some((1, 1, 6)));
        assert_eq!(word("🐳.toStr", 7), "toStr");
        let delta = src.change("x\n🐻.toStr\n");
        assert_eq!(
            delta,
            json!({"start":{"line":2,"offset":1},
           "end":{"line":2,"offset":3},"newText":"🐻"})
        );
    }

    #[test]
    fn edits_are_applied_in_original_coordinates() {
        let src = Source::new("a=🐱".into());
        let edits = json!([
            {"start":{"line":1,"offset":3},"end":{"line":1,"offset":3},"newText":" "},
            {"start":{"line":1,"offset":2},"end":{"line":1,"offset":2},"newText":" "},
        ]);
        assert_eq!(src.formatted(&edits).as_deref(), Some("a = 🐱"));
        let invalid =
            json!([{"start":{"line":1,"offset":4},"end":{"line":1,"offset":5},"newText":""}]);
        assert!(src.formatted(&invalid).is_none());
    }

    #[test]
    fn sorts_and_filters_member_completions() {
        let items = complete(
            &json!({"entries":[
                {"name":"some","kind":"property","sortText":"10"},
                {"name":"someOther","kind":"method","sortText":"09"},
                {"name":"secret","kind":"method","sortText":"05"},
                {"name":"someImport","kind":"method","sortText":"01","hasAction":true}
            ]}),
            "som",
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "someOther");
        assert_eq!((items[0].kind, items[1].kind), (2, 10));
    }

    #[test]
    fn completion_abbreviations_rank_prefixes_and_respect_provider_filters() {
        let items = complete(
            &json!({"entries":[
                {"name":"getComputedProperty","sortText":"11"},
                {"name":"gcpSafe","sortText":"12"},
                {"name":"unused","sortText":"01"},
                {"name":"Create property","filterText":"gcp","isRecommended":true}
            ]}),
            "gcp",
        );
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Create property", "gcpSafe", "getComputedProperty"]
        );
        assert!(items[0].edit.as_ref().unwrap().preselect);
    }

    #[test]
    fn completion_details_enrich_the_first_result_without_reordering_or_editing() {
        let file = PathBuf::from("a.ts");
        let (writes, rx) = mpsc::channel();
        let results = RefCell::new(Vec::new());
        let mut session = Session {
            partial: false,
            root: PathBuf::from("."),
            docs: HashMap::new(),
            pending: HashMap::new(),
            seq: 0,
            writes,
            emit: &|e| results.borrow_mut().push(e),
        };
        session.sync(file.clone(), "/*🐻*/x.".into());
        session.ask(file.clone(), Query::Complete(0, 7, 1));
        assert_eq!(rx.recv().unwrap()["command"], "updateOpen");
        let req = rx.recv().unwrap();
        let list =
            json!({"entries":[{"name":"size","kind":"property"},{"name":"greet","kind":"method"}]});
        session.handle(json!({"request_seq":req["seq"], "body":list}));
        let details = rx.recv().unwrap();
        assert_eq!(details["command"], "completionEntryDetails");
        assert_eq!(details["arguments"]["entryNames"], json!(["greet", "size"]));
        assert_eq!(details["arguments"]["offset"], 9);
        assert!(matches!(results.borrow().as_slice(),
            [Event::Completions(items)] if items[0].label == "greet" && items[0].detail == "method"));
        let body = json!([{
            "name":"greet",
            "displayParts":[{"text":"greet("},{"text":"who: string): void"}],
            "documentation":[{"text":"Say hello."}],
            "tags":[{"name":"param","text":[{"text":"who - recipient"}]}],
            "codeActions":[{"command":"ignored"}],"insertText":"ignored"
        }]);
        session.handle(json!({"request_seq":details["seq"],"body":body}));
        {
            let results = results.borrow();
            let Event::Completions(items) = &results[1] else {
                panic!()
            };
            assert_eq!(items[0].detail, "greet(who: string): void");
            assert_eq!(items[0].documentation, "Say hello.\n@param who - recipient");
            assert_eq!(items[0].insert, "greet");
            assert_eq!(items[1].label, "size");
        }
        assert!(rx.try_recv().is_err());
        session.ask(file.clone(), Query::Complete(0, 7, 1));
        let req = rx.recv().unwrap();
        session.handle(json!({"request_seq":req["seq"], "body":list}));
        let stale = rx.recv().unwrap();
        session.sync(file, "/*🐻*/x.g".into());
        session.handle(json!({"request_seq":stale["seq"], "body":body}));
        assert_eq!(results.borrow().len(), 3);
    }

    #[test]
    fn member_replacement_matches_dot_before_default_sort_text() {
        let rope = ropey::Rope::from_str("target.length");
        let at = completion::Snapshot::native(&rope, Path::new("index.ts"), 0, 0, 7).unwrap();
        let mut body = json!({
            "isMemberCompletion":true,
            "optionalReplacementSpan":{"start":{"line":1,"offset":8},"end":{"line":1,"offset":14}},
            "entries":[
                {"name":"map","kind":"method","sortText":"11"},
                {"name":"iterator","kind":"var","sortText":"15","insertText":"[iterator]",
                    "replacementSpan":{"start":{"line":1,"offset":7},"end":{"line":1,"offset":8}}}
            ]
        });
        let items = complete_at(&body, "", &at, false);
        assert_eq!(items[0].label, "iterator");
        assert_eq!(items[0].edit.as_ref().unwrap().replace, Some(6..7));
        assert_eq!(items[1].edit.as_ref().unwrap().insert_end, Some(7));
        // With no word to the right, all members match the same dot.
        body.as_object_mut()
            .unwrap()
            .remove("optionalReplacementSpan");
        assert_eq!(complete_at(&body, "", &at, false)[0].label, "map");
    }

    #[test]
    fn auto_import_details_distinguish_same_label_modules_and_ignore_ambiguous_edits() {
        let rope = ropey::Rope::from_str("exam");
        let at = completion::Snapshot::native(&rope, Path::new("index.ts"), 0, 0, 4).unwrap();
        let body = json!({"entries":[
            {"name":"example","kind":"const","hasAction":true,"source":"/workspace/left","data":{"moduleSpecifier":"./left"}},
            {"name":"example","kind":"const","hasAction":true,"source":"/workspace/right","data":{"moduleSpecifier":"./right"}}
        ]});
        let mut items = complete_at(&body, "exam", &at, true);
        assert_eq!(detail_slot(&items, "example", "./right", true), Some(1));
        assert_eq!(
            detail_slot(&items, "example", "/workspace/left", true),
            Some(0)
        );
        assert_eq!(detail_slot(&items, "example", "", false), None);
        items[1].insert = "other".into();
        assert_eq!(detail_slot(&items, "example", "unknown", true), None);
        assert_eq!(detail_slot(&items, "example", "./right", true), Some(1));
    }

    #[test]
    fn stale_replies_are_discarded() {
        let file = PathBuf::from("a.ts");
        let (writes, rx) = mpsc::channel();
        let results = RefCell::new(Vec::new());
        let mut session = Session {
            partial: false,
            root: PathBuf::from("."),
            docs: HashMap::new(),
            pending: HashMap::new(),
            seq: 0,
            writes,
            emit: &|e| results.borrow_mut().push(e),
        };
        session.sync(file.clone(), "/*🐻*/x.".into());
        session.ask(file.clone(), Query::Complete(0, 7, 1));
        assert_eq!(rx.recv().unwrap()["command"], "updateOpen");
        let req = rx.recv().unwrap();
        assert_eq!(req["arguments"]["offset"], 9);
        session.sync(file, "/*🐻*/x.a".into());
        session.handle(json!({"request_seq":req["seq"],"body":{"entries":[]}}));
        assert!(results.borrow().is_empty());
    }

    #[test]
    fn response_framing_is_byte_based_and_bounded() {
        let body = "{\"name\":\"🙂\"}\n";
        let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        let mut reader = Cursor::new(format!("{frame}\n{frame}").into_bytes());
        assert_eq!(read_reply(&mut reader).unwrap()["name"], "🙂");
        assert_eq!(read_reply(&mut reader).unwrap()["name"], "🙂");
        assert!(read_reply(&mut &b"Content-Length: 300000000\r\n\r\n"[..]).is_err());
    }

    #[test]
    fn native_provider_cancels_stale_renames_and_requests_quick_fix_diagnostics_on_demand() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("main.ts");
        let other = root.path().join("other.ts");
        let (writes, rx) = mpsc::channel();
        let results = RefCell::new(Vec::new());
        let mut session = Session {
            partial: false,
            root: root.path().to_owned(),
            docs: HashMap::new(),
            pending: HashMap::new(),
            seq: 0,
            writes,
            emit: &|e| results.borrow_mut().push(e),
        };
        let request = |id, kind| {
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
        session.sync(file.clone(), "🙂abc".into());
        session.sync(other.clone(), "abc".into());
        assert_eq!(rx.recv().unwrap()["command"], "updateOpen");
        assert_eq!(rx.recv().unwrap()["command"], "updateOpen");
        session.ask(file.clone(), request(100, Provider::Rename("fresh".into())));
        let rename = rx.recv().unwrap();
        assert_eq!(rename["command"], "rename");
        assert_eq!(rename["arguments"]["offset"], 3);
        session.sync(other, "new content".into());
        let _ = rx.recv().unwrap();
        session.handle(json!({"request_seq":rename["seq"],"success":true,"body":{"info":{"canRename":true},"locs":[]}}));
        assert!(results.borrow().is_empty());

        session.ask(file.clone(), request(101, Provider::QuickFix));
        let diagnostic = rx.recv().unwrap();
        assert_eq!(diagnostic["command"], "semanticDiagnosticsSync");
        let start = json!({"line":1,"offset":3});
        let end = json!({"line":1,"offset":6});
        session.handle(
            json!({"request_seq":diagnostic["seq"],"body":[{"start":start,"end":end,"code":2551}]}),
        );
        let fix = rx.recv().unwrap();
        assert_eq!(fix["command"], "getCodeFixes");
        assert_eq!(fix["arguments"]["errorCodes"], json!([2551]));
        session.handle(
            json!({"request_seq":fix["seq"],"body":[{"description":"Spelling","changes":[
            {"fileName":file,"textChanges":[{"start":start,"end":end,"newText":"fixed"}]}]}]}),
        );
        assert!(
            matches!(results.borrow().as_slice(),[Event::Provider(path,101,ProviderResult::Actions(actions))]
            if path==&file && actions[0].files[0].after=="🙂fixed")
        );
        session.ask(file.clone(), request(102, Provider::References));
        let refs = rx.recv().unwrap();
        session.sync(file, "changed".into());
        session.handle(json!({"request_seq":refs["seq"],"success":false,"message":"old error"}));
        assert_eq!(results.borrow().len(), 1);
    }
}
