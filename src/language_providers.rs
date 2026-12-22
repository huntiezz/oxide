//! Shared, data-only normalization for language server and tsserver requests.
//! Neither protocol may run commands, create files or write the workspace.
//! Text edits are checked against the exact source and handed to the UI.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Provider {
    References,
    Implementation,
    TypeDefinition,
    Declaration,
    DocumentSymbols,
    Rename(String),
    QuickFix,
    Refactors,
    ResolveRefactor(Refactor),
    FormatSelection { tab: usize, spaces: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRequest {
    pub id: u64,
    pub kind: Provider,
    /// Zero-based row and Unicode scalar column of the beginning and end.
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub trusted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub label: String,
    /// LSP SymbolKind, or zero for an ordinary reference.
    pub kind: u32,
    /// Full declaration for scope tracking. The four fields above still
    /// identify just the selection, so Go To Symbol can select the name.
    pub scope: Option<(Point, Point)>,
    /// Some providers describe siblings whose source ranges overlap, such as
    /// the property declared by a TypeScript constructor parameter.
    pub tree_depth: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub create: bool,
    pub before: String,
    pub after: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refactor {
    pub group: String,
    pub command: String,
    pub title: String,
    pub kind: String,
    pub target: Option<PathBuf>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditAction {
    pub title: String,
    /// TypeScript sends the edits lazily, after an action is chosen.
    pub refactor: Option<Refactor>,
    pub files: Vec<FileEdit>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderResult {
    Locations(Vec<Target>),
    Actions(Vec<EditAction>),
    Error(String),
}

type Answer<T> = Result<T, &'static str>;
const INVALID_POSITION: &str = "The server returned a position outside this document.";
const INVALID_EDIT: &str = "The server returned an invalid or overlapping edit.";
const FILE_UNAVAILABLE: &str = "A target is outside the trusted workspace or unavailable.";
const LIMIT: &str = "The language service response exceeds the local edit limit.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    Lsp,
    TypeScript,
}

fn utf16(text: &str, line: usize, column: usize) -> Answer<usize> {
    let line = text
        .split('\n')
        .nth(line)
        .ok_or("The requested line is no longer available.")?;
    let mut chars = line.trim_end_matches('\r').chars();
    let mut count = 0;
    for _ in 0..column {
        count += chars
            .next()
            .ok_or("The requested position is no longer available.")?
            .len_utf16();
    }
    Ok(count)
}

type Point = (usize, usize);
fn point(pos: &Value, wire: Wire) -> Option<Point> {
    let offset = if wire == Wire::TypeScript {
        "offset"
    } else {
        "character"
    };
    let base = usize::from(wire == Wire::TypeScript);
    let line = usize::try_from(pos["line"].as_u64()?)
        .ok()?
        .checked_sub(base)?;
    let col = usize::try_from(pos[offset].as_u64()?)
        .ok()?
        .checked_sub(base)?;
    Some((line, col))
}

impl ProviderRequest {
    fn positions(&self, text: &str) -> Answer<(Point, Point)> {
        let start = (self.line, utf16(text, self.line, self.column)?);
        let end = (self.end_line, utf16(text, self.end_line, self.end_column)?);
        if end < start {
            return Err("Reversed language service selection.");
        }
        match &self.kind {
            Provider::Rename(name)
                if name.trim().is_empty()
                    || name.len() > 1024
                    || name.chars().any(char::is_control) =>
            {
                return Err("Enter a non-empty symbol name.");
            }
            Provider::FormatSelection { .. } if start == end => {
                return Err("Select text to format first.");
            }
            _ => (),
        }
        Ok((start, end))
    }

    pub(super) fn lsp_query(
        &self,
        uri: &str,
        text: &str,
        diagnostics: &[Value],
    ) -> Answer<(&'static str, Value)> {
        let ((line, col), (end_line, end_col)) = self.positions(text)?;
        let position = json!({"line":line,"character":col});
        let range = json!({"start":position,"end":{"line":end_line,"character":end_col}});
        let document = json!({"uri":uri});
        let at = json!({"textDocument":document,"position":position});
        Ok(match &self.kind {
            Provider::References => (
                "textDocument/references",
                json!({"textDocument":document,"position":position,"context":{"includeDeclaration":true}}),
            ),
            Provider::Implementation => ("textDocument/implementation", at),
            Provider::TypeDefinition => ("textDocument/typeDefinition", at),
            Provider::Declaration => ("textDocument/declaration", at),
            Provider::DocumentSymbols => (
                "textDocument/documentSymbol",
                json!({"textDocument":document}),
            ),
            Provider::Rename(name) => (
                "textDocument/rename",
                json!({"textDocument":document,"position":position,"newName":name}),
            ),
            Provider::FormatSelection { tab, spaces } => (
                "textDocument/rangeFormatting",
                json!({
                    "textDocument":document, "range":range, "options":{"tabSize":(*tab).max(1),"insertSpaces":spaces}
                }),
            ),
            Provider::Refactors | Provider::ResolveRefactor(_) => {
                return Err("This request requires TypeScript.");
            }
            Provider::QuickFix => {
                let relevant: Vec<_> = diagnostics
                    .iter()
                    .filter(|d| {
                        let r = &d["range"];
                        matches!((point(&r["start"],Wire::Lsp),point(&r["end"],Wire::Lsp)),
                        (Some(a),Some(b)) if a<=(end_line,end_col) && b>=(line,col))
                    })
                    .take(80)
                    .collect();
                (
                    "textDocument/codeAction",
                    json!({"textDocument":document,"range":range,
                    "context":{"diagnostics":relevant,"only":["quickfix"],"triggerKind":1}}),
                )
            }
        })
    }

    pub(crate) fn ts_query(
        &self,
        path: &Path,
        text: &str,
        diagnostics: &[Value],
    ) -> Answer<(&'static str, Value)> {
        let (start, end) = self.positions(text)?;
        let at = json!({"file":path,"line":start.0+1,"offset":start.1+1});
        Ok(match &self.kind {
            Provider::References => ("references", at),
            Provider::Implementation => ("implementation", at),
            Provider::TypeDefinition => ("typeDefinition", at),
            // tsserver's definition command returns declaration sites.
            Provider::Declaration => ("definition", at),
            Provider::DocumentSymbols => ("navtree", json!({"file":path})),
            Provider::Rename(_) => (
                "rename",
                json!({
                    "file":path,"line":start.0+1,"offset":start.1+1,"findInStrings":false,"findInComments":false,
                    "providePrefixAndSuffixTextForRename":true
                }),
            ),
            Provider::FormatSelection { .. } => (
                "format",
                json!({
                    "file":path,"line":start.0+1,"offset":start.1+1,"endLine":end.0+1,"endOffset":end.1+1
                }),
            ),
            Provider::Refactors | Provider::ResolveRefactor(_) => {
                if !self.trusted {
                    return Err(FILE_UNAVAILABLE);
                }
                let mut args = json!({"file":path,"startLine":start.0+1,"startOffset":start.1+1,
                    "endLine":end.0+1,"endOffset":end.1+1});
                if let Provider::ResolveRefactor(action) = &self.kind {
                    args["refactor"] = json!(action.group);
                    args["action"] = json!(action.command);
                    if let Some(target) = &action.target {
                        args["interactiveRefactorArguments"] = json!({"targetFile":target});
                    }
                    ("getEditsForRefactor", args)
                } else {
                    args["triggerReason"] = json!("invoked");
                    args["includeInteractiveActions"] = json!(true);
                    ("getApplicableRefactors", args)
                }
            }
            Provider::QuickFix => {
                let mut codes = Vec::new();
                let mut span = None;
                for d in diagnostics {
                    let (Some(a), Some(b), Some(code)) = (
                        point(&d["start"], Wire::TypeScript),
                        point(&d["end"], Wire::TypeScript),
                        d["code"].as_u64(),
                    ) else {
                        continue;
                    };
                    if a > end || b < start || span.is_some_and(|s| s != (a, b)) {
                        continue;
                    }
                    span = Some((a, b));
                    codes.push(code);
                }
                let (a, b) = span.ok_or("No diagnostic at this position has a quick fix.")?;
                (
                    "getCodeFixes",
                    json!({
                        "file":path,"startLine":a.0+1,"startOffset":a.1+1,
                        "endLine":b.0+1,"endOffset":b.1+1,"errorCodes":codes
                    }),
                )
            }
        })
    }
}

const MIB: usize = 1024 * 1024;
const MAX_TARGETS: usize = 5000;
const MAX_FILES: usize = 128;
const MAX_ACTIONS: usize = 32;
const MAX_EDITS: usize = 10000;
type Open<'a> = (&'a PathBuf, &'a str, Option<u64>);

struct Snapshot {
    path: PathBuf,
    text: String,
    index: ropey::Rope,
    // tsserver reads closed files from disk. Open buffers have already
    // been synchronized using LF, independently of their save encoding.
    crlf: Vec<bool>,
    version: Option<u64>,
}

impl Snapshot {
    fn line(&self, row: usize) -> Answer<&str> {
        if row >= self.index.len_lines() {
            return Err(INVALID_POSITION);
        }
        let start = self.index.line_to_byte(row);
        let end = self.index.line_to_byte(row + 1);
        Ok(self.text[start..end].trim_end_matches('\n'))
    }

    /// tsserver reports a deleted line ending as the final column of
    /// the old line in some refactors, including the line break itself.
    /// Accept exactly the start of the next row, never a position inside it.
    fn edit_byte(&self, point: Point, wire: Wire) -> Answer<usize> {
        if let Ok((_, _, byte)) = self.local(point) {
            return Ok(byte);
        }
        let (row, units) = point;
        if wire == Wire::TypeScript && row < self.index.len_lines().saturating_sub(1) {
            let first = self.index.line_to_char(row);
            let next = self.index.line_to_char(row + 1);
            let length = self.index.char_to_utf16_cu(next) - self.index.char_to_utf16_cu(first);
            let extra = usize::from(self.crlf.get(row).copied().unwrap_or(false));
            if units == length + extra {
                return Ok(self.index.char_to_byte(next));
            }
        }
        Err(INVALID_POSITION)
    }

    // Thousands of references may share one minified line. Use the rope's
    // UTF-16 index, with a round trip to reject split surrogate pairs.
    fn local(&self, (row, units): Point) -> Answer<(usize, usize, usize)> {
        if row >= self.index.len_lines() {
            return Err(INVALID_POSITION);
        }
        let start = self.index.line_to_char(row);
        let target = self
            .index
            .char_to_utf16_cu(start)
            .checked_add(units)
            .ok_or(INVALID_POSITION)?;
        let at = self
            .index
            .try_utf16_cu_to_char(target)
            .map_err(|_| INVALID_POSITION)?;
        if self.index.char_to_line(at) != row || self.index.char_to_utf16_cu(at) != target {
            return Err(INVALID_POSITION);
        }
        Ok((row, at - start, self.index.char_to_byte(at)))
    }
}

fn normalized(path: &Path) -> Answer<PathBuf> {
    use std::path::Component;
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(FILE_UNAVAILABLE);
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(FILE_UNAVAILABLE);
        };
        // std::fs::canonicalize can return a verbatim drive path (\\?\C:\...).
        // Accept local drive spellings only. UNC, device paths, alternate data
        // streams and parent traversal cannot become language-service files.
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            return Err(FILE_UNAVAILABLE);
        };
        let mut result = PathBuf::from(format!("{}:\\", drive as char));
        for part in components {
            if let Component::Normal(name) = part {
                let part = name.to_string_lossy();
                if part.contains([':', '/', '\\']) || part.ends_with(['.', ' ']) {
                    return Err(FILE_UNAVAILABLE);
                }
                result.push(name);
            }
        }
        Ok(result)
    }
    #[cfg(not(windows))]
    {
        if path.to_string_lossy().starts_with("//") {
            return Err(FILE_UNAVAILABLE);
        }
        Ok(path.components().collect())
    }
}

pub(crate) fn path_key(path: &Path) -> Option<PathBuf> {
    let path = normalized(path).ok()?;
    #[cfg(windows)]
    {
        let mut key = path;
        key.as_mut_os_string().make_ascii_lowercase();
        Some(key)
    }
    #[cfg(not(windows))]
    Some(path)
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(windows)]
    if let (Ok(a), Ok(b)) = (normalized(a), normalized(b)) {
        return a.as_os_str().eq_ignore_ascii_case(b.as_os_str());
    }
    false
}

struct Documents<'a> {
    wire: Wire,
    origin: &'a Path,
    root: Option<&'a Path>,
    open: Vec<Open<'a>>,
    cache: HashMap<PathBuf, Snapshot>,
    bytes_left: usize,
    output_left: usize,
}

impl Documents<'_> {
    fn source(&mut self, path: &Path) -> Answer<&Snapshot> {
        let key = normalized(path)?;
        if !self.cache.contains_key(&key) {
            if self.cache.len() >= MAX_FILES {
                return Err(LIMIT);
            }
            let mut crlf = Vec::new();
            let (path, text, version) = if let Some((path, text, version)) =
                self.open.iter().find(|(p, _, _)| same_path(p, &key))
            {
                if text.len() > self.bytes_left {
                    return Err(LIMIT);
                }
                ((*path).clone(), (*text).to_owned(), *version)
            } else {
                let root = self
                    .root
                    .filter(|r| r.is_absolute())
                    .ok_or(FILE_UNAVAILABLE)?;
                // Reject external paths before any metadata lookup. Check
                // canonical containment too, including symlink targets.
                let within = key.ancestors().any(|p| same_path(p, root));
                if !within {
                    return Err(FILE_UNAVAILABLE);
                }
                let base = root.canonicalize().map_err(|_| FILE_UNAVAILABLE)?;
                let file = key.canonicalize().map_err(|_| FILE_UNAVAILABLE)?;
                if !file.starts_with(&base) || !file.is_file() {
                    return Err(FILE_UNAVAILABLE);
                }
                let max = self.bytes_left.min(4 * MIB);
                let mut data = String::new();
                std::fs::File::open(file)
                    .map_err(|_| FILE_UNAVAILABLE)?
                    .take(max as u64 + 1)
                    .read_to_string(&mut data)
                    .map_err(|_| FILE_UNAVAILABLE)?;
                if data.len() > max || data.contains('\0') {
                    return Err(FILE_UNAVAILABLE);
                }
                if self.wire == Wire::TypeScript && data.contains("\r\n") {
                    let bytes = data.as_bytes();
                    for (i, &byte) in bytes.iter().enumerate() {
                        if byte == b'\n' {
                            crlf.push(i != 0 && bytes[i - 1] == b'\r');
                        } else if byte == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
                            crlf.push(false);
                        }
                    }
                }
                let text = data
                    .strip_prefix('\u{feff}')
                    .unwrap_or(&data)
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                (key.clone(), text, None)
            };
            self.bytes_left = self.bytes_left.checked_sub(text.len()).ok_or(LIMIT)?;
            let index = ropey::Rope::from_str(&text);
            self.cache.insert(
                key.clone(),
                Snapshot {
                    path,
                    text,
                    index,
                    crlf,
                    version,
                },
            );
        }
        self.cache.get(&key).ok_or(FILE_UNAVAILABLE)
    }

    fn location(
        &mut self,
        path: &Path,
        span: &Value,
        label: Option<&str>,
        kind: u32,
    ) -> Answer<Target> {
        let wire = self.wire;
        let from = point(&span["start"], wire).ok_or(INVALID_POSITION)?;
        let to = point(&span["end"], wire).ok_or(INVALID_POSITION)?;
        if from > to {
            return Err(INVALID_POSITION);
        }
        let doc = self.source(path)?;
        let (line, column, _) = doc.local(from)?;
        let (end_line, end_column, _) = doc.local(to)?;
        let label = label
            .unwrap_or(doc.line(line)?)
            .trim()
            .chars()
            .take(240)
            .collect();
        Ok(Target {
            path: doc.path.clone(),
            line,
            column,
            end_line,
            end_column,
            label,
            kind,
            scope: None,
            tree_depth: None,
        })
    }

    fn lsp_location(&mut self, v: &Value, symbol: bool) -> Answer<Target> {
        let item = if v["location"].is_object() {
            &v["location"]
        } else {
            v
        };
        let (path, range) = if item.get("targetUri").is_some() {
            (
                super::local_path(&item["targetUri"]).ok_or(FILE_UNAVAILABLE)?,
                item.get("targetSelectionRange")
                    .unwrap_or(&item["targetRange"]),
            )
        } else {
            let path = if symbol && item.get("uri").is_none() {
                self.origin.to_owned()
            } else {
                super::local_path(&item["uri"]).ok_or(FILE_UNAVAILABLE)?
            };
            (path, item.get("selectionRange").unwrap_or(&item["range"]))
        };
        let kind = v["kind"].as_u64().unwrap_or(0).min(26) as u32;
        self.location(&path, range, v["name"].as_str(), kind)
    }

    fn scope(&mut self, target: &Target, span: &Value) -> Option<(Point, Point)> {
        let start = point(&span["start"], self.wire)?;
        let end = point(&span["end"], self.wire)?;
        let doc = self.source(&target.path).ok()?;
        let (r1, c1, _) = doc.local(start).ok()?;
        let (r2, c2, _) = doc.local(end).ok()?;
        let from = (r1, c1);
        let to = (r2, c2);
        (from <= (target.line, target.column)
            && (target.end_line, target.end_column) <= to
            && from < to)
            .then_some((from, to))
    }

    fn symbols(&mut self, items: &Value, out: &mut Vec<Target>, depth: usize) {
        if depth >= 60 {
            return;
        }
        for item in items.as_array().into_iter().flatten() {
            if out.len() >= MAX_TARGETS {
                break;
            }
            match self.wire {
                Wire::Lsp => {
                    if let Ok(mut t) = self.lsp_location(item, true) {
                        let span = item.get("range").unwrap_or(&item["location"]["range"]);
                        t.scope = self.scope(&t, span);
                        t.tree_depth = item.get("range").map(|_| depth);
                        out.push(t);
                    }
                    self.symbols(&item["children"], out, depth + 1);
                }
                Wire::TypeScript => {
                    let span = item
                        .get("nameSpan")
                        .filter(|v| v.is_object())
                        .unwrap_or(&item["spans"][0]);
                    let kind = ts_symbol(item["kind"].as_str().unwrap_or_default());
                    if let Ok(mut t) = self.location(self.origin, span, item["text"].as_str(), kind)
                    {
                        t.scope = self.scope(&t, &item["spans"][0]);
                        t.tree_depth = Some(depth);
                        out.push(t);
                    }
                    self.symbols(&item["childItems"], out, depth + 1);
                }
            }
        }
    }

    fn targets(&mut self, kind: &Provider, result: &Value) -> Vec<Target> {
        let mut targets = Vec::new();
        if matches!(kind, Provider::DocumentSymbols) {
            let nodes = if self.wire == Wire::TypeScript {
                &result["childItems"]
            } else {
                result
            };
            self.symbols(nodes, &mut targets, 0);
        } else {
            let items = if self.wire == Wire::TypeScript && matches!(kind, Provider::References) {
                &result["refs"]
            } else {
                result
            };
            let list = items
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(items));
            for item in list.iter().take(MAX_TARGETS) {
                let t = match self.wire {
                    Wire::Lsp => self.lsp_location(item, false),
                    Wire::TypeScript => {
                        let Some(file) = item["file"].as_str() else {
                            continue;
                        };
                        self.location(Path::new(file), item, item["lineText"].as_str(), 0)
                    }
                };
                if let Ok(t) = t {
                    targets.push(t);
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        if matches!(kind, Provider::DocumentSymbols) {
            targets.sort_by_key(|t| (t.line, t.column));
        }
        targets.retain(|t| {
            seen.insert((
                t.path.clone(),
                t.line,
                t.column,
                t.end_line,
                t.end_column,
                t.kind,
            ))
        });
        targets
    }
}

fn ts_symbol(kind: &str) -> u32 {
    match kind {
        "module" | "external module name" => 2,
        "namespace" => 3,
        "class" | "local class" => 5,
        "method" => 6,
        "property" | "member variable" | "getter" | "setter" => 7,
        "constructor" => 9,
        "enum" => 10,
        "interface" => 11,
        "function" | "local function" | "call" | "index" => 12,
        // The TS document-symbol provider classifies const as a variable.
        "const" => 13,
        "enum member" => 22,
        "type" | "type parameter" => 26,
        _ => 13,
    }
}

// Resolve each position once against the original text. A multi-file edit is
// returned only when all its files and ranges validate as one transaction.
#[derive(Default)]
struct Changes {
    files: std::collections::BTreeMap<PathBuf, Vec<(usize, usize, String)>>,
    count: usize,
    replacement_bytes: usize,
}

impl Changes {
    fn append(
        &mut self,
        docs: &mut Documents<'_>,
        path: &Path,
        version: Option<u64>,
        items: &Value,
        rename: Option<&str>,
    ) -> Answer<()> {
        let wire = docs.wire;
        let doc = docs.source(path)?;
        if version.is_some() && doc.version != version {
            return Err("A document changed before the edit could be applied.");
        }
        let edits = self.files.entry(doc.path.clone()).or_default();
        for change in items.as_array().ok_or(INVALID_EDIT)? {
            if self.count >= MAX_EDITS || change.get("annotationId").is_some() {
                return Err(INVALID_EDIT);
            }
            let span = if wire == Wire::Lsp {
                &change["range"]
            } else {
                change
            };
            let start = point(&span["start"], wire).ok_or(INVALID_EDIT)?;
            let end = point(&span["end"], wire).ok_or(INVALID_EDIT)?;
            let a = doc.edit_byte(start, wire)?;
            let b = doc.edit_byte(end, wire)?;
            if a > b {
                return Err(INVALID_EDIT);
            }
            let replacement = if let Some(name) = rename {
                format!(
                    "{}{}{}",
                    change["prefixText"].as_str().unwrap_or_default(),
                    name,
                    change["suffixText"].as_str().unwrap_or_default()
                )
            } else {
                change["newText"]
                    .as_str()
                    .ok_or(INVALID_EDIT)?
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
            };
            self.replacement_bytes += replacement.len();
            if self.replacement_bytes > 4 * MIB || replacement.contains('\0') {
                return Err(LIMIT);
            }
            self.count += 1;
            edits.push((a, b, replacement));
        }
        Ok(())
    }

    fn lsp(&mut self, docs: &mut Documents<'_>, edit: &Value) -> Answer<()> {
        if let Some(changes) = edit["documentChanges"].as_array() {
            for group in changes {
                if group.get("kind").is_some() {
                    return Err("This edit requires a file operation.");
                }
                let id = &group["textDocument"];
                let path = super::local_path(&id["uri"]).ok_or(FILE_UNAVAILABLE)?;
                let version = if id["version"].is_null() {
                    None
                } else {
                    Some(id["version"].as_u64().ok_or(INVALID_EDIT)?)
                };
                self.append(docs, &path, version, &group["edits"], None)?;
            }
        } else if let Some(changes) = edit["changes"].as_object() {
            for (uri, edits) in changes {
                let path =
                    super::local_path(&Value::String(uri.clone())).ok_or(FILE_UNAVAILABLE)?;
                self.append(docs, &path, None, edits, None)?;
            }
        } else if !edit.is_null() && !edit.as_object().is_some_and(|o| o.is_empty()) {
            return Err(INVALID_EDIT);
        }
        Ok(())
    }

    fn ts(&mut self, docs: &mut Documents<'_>, changes: &Value, name: Option<&str>) -> Answer<()> {
        let (file_key, edit_key) = if name.is_some() {
            ("file", "locs")
        } else {
            ("fileName", "textChanges")
        };
        for group in changes.as_array().ok_or(INVALID_EDIT)? {
            if group["isNewFile"] == true {
                return Err("This edit requires creating a file.");
            }
            let file = group[file_key].as_str().ok_or(INVALID_EDIT)?;
            self.append(docs, Path::new(file), None, &group[edit_key], name)?;
        }
        Ok(())
    }

    fn finish(self, docs: &mut Documents<'_>, title: &str) -> Answer<Option<EditAction>> {
        let mut files = Vec::new();
        let mut budget = docs.output_left;
        for (path, mut edits) in self.files {
            let doc = docs.source(&path)?;
            let before = &doc.text;
            edits.sort_by_key(|(a, b, _)| (*a, *b));
            let mut last = 0;
            let mut after = String::with_capacity(before.len());
            for (start, end, new) in edits {
                if start < last {
                    return Err(INVALID_EDIT);
                }
                after.push_str(&before[last..start]);
                after.push_str(&new);
                last = end;
            }
            after.push_str(&before[last..]);
            if &after == before {
                continue;
            }
            budget = budget
                .checked_sub(before.len() + after.len())
                .ok_or(LIMIT)?;
            files.push(FileEdit {
                create: false,
                path,
                before: before.clone(),
                after,
            });
        }
        docs.output_left = budget;
        Ok((!files.is_empty()).then(|| EditAction {
            refactor: None,
            title: title.chars().take(240).collect(),
            files,
        }))
    }
}

impl Documents<'_> {
    fn quick_fix(&mut self, item: &Value) -> Answer<Option<EditAction>> {
        let mut changes = Changes::default();
        let title = match self.wire {
            Wire::Lsp => {
                if item.get("disabled").is_some()
                    || !item["command"].is_null()
                    || !item["edit"].is_object()
                {
                    return Ok(None);
                }
                changes.lsp(self, &item["edit"])?;
                item["title"].as_str().ok_or(INVALID_EDIT)?
            }
            Wire::TypeScript => {
                if item["commands"].as_array().is_some_and(|a| !a.is_empty()) {
                    return Ok(None);
                }
                changes.ts(self, &item["changes"], None)?;
                item["description"].as_str().ok_or(INVALID_EDIT)?
            }
        };
        changes.finish(self, title)
    }

    /// TS sends a zero-based sentinel for the first insertion of a
    /// proposed file. Only a selected "move to new file" action can use
    /// this form. Return an empty-baseline edit and leave creation to Save.
    fn moved_file(&self, path: &Path, change: &Value) -> Answer<FileEdit> {
        let path = normalized(path)?;
        let root = self.root.ok_or(FILE_UNAVAILABLE)?;
        let parent = path.parent().ok_or(FILE_UNAVAILABLE)?;
        if !path.ancestors().any(|a| same_path(a, root))
            || !parent.is_dir()
            || !parent
                .canonicalize()
                .map_err(|_| FILE_UNAVAILABLE)?
                .starts_with(root.canonicalize().map_err(|_| FILE_UNAVAILABLE)?)
            || !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs")
            )
            || !path
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            || self.open.iter().any(|(p, _, _)| same_path(p, &path))
        {
            return Err(FILE_UNAVAILABLE);
        }
        let start = &change["start"];
        if start != &change["end"]
            || !matches!(
                (start["line"].as_u64(), start["offset"].as_u64()),
                (Some(0), Some(0)) | (Some(1), Some(1))
            )
        {
            return Err(INVALID_EDIT);
        }
        let raw = change["newText"].as_str().ok_or(INVALID_EDIT)?;
        if raw.is_empty() || raw.len() > 2 * MIB || raw.contains('\0') {
            return Err(INVALID_EDIT);
        }
        Ok(FileEdit {
            path,
            create: true,
            before: String::new(),
            after: raw.replace("\r\n", "\n").replace('\r', "\n"),
        })
    }

    fn resolve_refactor(&mut self, refactor: &Refactor, result: &Value) -> Answer<ProviderResult> {
        if self.root.is_none() || self.wire != Wire::TypeScript {
            return Err(FILE_UNAVAILABLE);
        }
        if let Some(reason) = result["notApplicableReason"].as_str() {
            return Ok(ProviderResult::Error(reason.chars().take(400).collect()));
        }
        let mut changes = Changes::default();
        let mut created = None;
        let edits = result["edits"].as_array().ok_or(INVALID_EDIT)?;
        if edits.len() > MAX_FILES {
            return Err(LIMIT);
        }
        for group in edits {
            let path = Path::new(group["fileName"].as_str().ok_or(INVALID_EDIT)?);
            let items = &group["textChanges"];
            if group["isNewFile"] == true || items[0]["start"]["line"] == 0 {
                if created.is_some()
                    || !matches!(refactor.kind.as_str(), "refactor.move.newFile")
                    || items.as_array().is_none_or(|a| a.len() != 1)
                {
                    return Err(INVALID_EDIT);
                }
                created = Some(self.moved_file(path, &items[0])?);
            } else {
                changes.append(self, path, None, items, None)?;
            }
        }
        let mut action = changes.finish(self, &refactor.title)?.ok_or(INVALID_EDIT)?;
        if let Some(created) = created {
            action.files.push(created);
        }
        Ok(ProviderResult::Actions(vec![action]))
    }

    fn respond(&mut self, request: &ProviderRequest, result: &Value) -> Answer<ProviderResult> {
        let mut changes = Changes::default();
        let action = match &request.kind {
            Provider::Rename(name) => {
                match self.wire {
                    Wire::Lsp => changes.lsp(self, result)?,
                    Wire::TypeScript => {
                        if result["info"]["canRename"] != true {
                            return Ok(ProviderResult::Error(
                                result["info"]["localizedErrorMessage"]
                                    .as_str()
                                    .unwrap_or("This symbol cannot be renamed.")
                                    .chars()
                                    .take(300)
                                    .collect(),
                            ));
                        }
                        changes.ts(self, &result["locs"], Some(name))?;
                    }
                }
                changes.finish(self, &format!("Rename to {name}"))?
            }
            Provider::Refactors => {
                if self.root.is_none() || self.wire != Wire::TypeScript {
                    return Err(FILE_UNAVAILABLE);
                }
                let mut actions = Vec::new();
                for group in result.as_array().into_iter().flatten().take(MAX_ACTIONS) {
                    let Some(group_name) = group["name"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                    else {
                        continue;
                    };
                    for candidate in group["actions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(MAX_ACTIONS)
                    {
                        if actions.len() >= MAX_ACTIONS {
                            break;
                        }
                        let Some(command) = candidate["name"]
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 256)
                        else {
                            continue;
                        };
                        if candidate["notApplicableReason"].is_string()
                            || candidate["isInteractive"] == true && command != "Move to file"
                        {
                            continue;
                        }
                        let kind = candidate["kind"].as_str().unwrap_or("refactor");
                        let title: String = candidate["description"]
                            .as_str()
                            .unwrap_or(command)
                            .chars()
                            .take(240)
                            .collect();
                        let refactor = Refactor {
                            group: group_name.into(),
                            command: command.into(),
                            title: title.clone(),
                            kind: kind.chars().take(120).collect(),
                            target: None,
                        };
                        actions.push(EditAction {
                            title,
                            files: Vec::new(),
                            refactor: Some(refactor),
                        });
                    }
                }
                return Ok(ProviderResult::Actions(actions));
            }
            Provider::ResolveRefactor(refactor) => return self.resolve_refactor(refactor, result),
            Provider::QuickFix => {
                let mut actions = Vec::new();
                let mut error = None;
                for item in result.as_array().into_iter().flatten().take(MAX_ACTIONS) {
                    match self.quick_fix(item) {
                        Ok(Some(action)) => actions.push(action),
                        Ok(None) => (),
                        Err(e) => error = Some(e),
                    }
                }
                if actions.is_empty()
                    && let Some(message) = error
                {
                    return Err(message);
                }
                return Ok(ProviderResult::Actions(actions));
            }
            Provider::FormatSelection { .. } => {
                if result.is_null() {
                    return Ok(ProviderResult::Actions(Vec::new()));
                }
                changes.append(self, self.origin, None, result, None)?;
                let source = self.source(self.origin)?;
                let (from, to) = request.positions(&source.text)?;
                let first = source.local(from)?.2;
                let last = source.local(to)?.2;
                for (start, end, _) in changes.files.values().flatten() {
                    if *start < first || *end > last {
                        return Err("The formatter returned edits outside the selected range.");
                    }
                }
                changes.finish(self, "Format Selection")?
            }
            kind => return Ok(ProviderResult::Locations(self.targets(kind, result))),
        };
        Ok(ProviderResult::Actions(action.into_iter().collect()))
    }
}

pub(crate) fn decode<'a>(
    wire: Wire,
    request: &ProviderRequest,
    origin: &Path,
    root: &Path,
    open: impl Iterator<Item = Open<'a>>,
    result: &Value,
) -> ProviderResult {
    let mut docs = Documents {
        wire,
        origin,
        root: request.trusted.then_some(root),
        open: open.collect(),
        cache: HashMap::new(),
        bytes_left: 16 * MIB,
        output_left: 32 * MIB,
    };
    docs.respond(request, result)
        .unwrap_or_else(|e| ProviderResult::Error(e.into()))
}

#[cfg(test)]
mod tests {
    use super::super::file_uri;
    use super::*;
    use std::{fs, iter};

    fn request(kind: Provider) -> ProviderRequest {
        ProviderRequest {
            id: 9,
            kind,
            line: 0,
            column: 1,
            end_line: 0,
            end_column: 4,
            trusted: false,
        }
    }
    fn span(start: usize, end: usize) -> Value {
        json!({"start":{"line":0,"character":start},"end":{"line":0,"character":end}})
    }
    fn ts_span(start: usize, end: usize) -> Value {
        json!({"start":{"line":1,"offset":start},"end":{"line":1,"offset":end}})
    }
    fn reply(path: &PathBuf, req: &ProviderRequest, wire: Wire, result: Value) -> ProviderResult {
        decode(
            wire,
            req,
            path,
            path.parent().unwrap(),
            iter::once((path, "🙂abc", Some(3))),
            &result,
        )
    }

    #[test]
    fn ts_refactor_accepts_exact_line_break_end_but_never_half_crlf_or_half_surrogate() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.ts");
        let closed = root.path().join("helpers.ts");
        let moved = root.path().join("result.ts");
        let original = "🙂a\r\nb\nc";
        fs::write(&closed, original).unwrap();
        let mut req = request(Provider::ResolveRefactor(Refactor {
            group: "Move to a new file".into(),
            command: "Move to a new file".into(),
            title: "Move".into(),
            kind: "refactor.move.newFile".into(),
            target: None,
        }));
        let response = |line: usize, end: usize| {
            json!({"edits":[
                {"fileName":closed,"textChanges":[{"start":{"line":line,"offset":1},
                    "end":{"line":line,"offset":end},"newText":""}]},
                {"fileName":moved,"textChanges":[{"start":{"line":0,"offset":0},
                    "end":{"line":0,"offset":0},"newText":"export class Moved {}\r\n"}]}
            ]})
        };
        let run = |req: &ProviderRequest, line, end| {
            reply(&path, req, Wire::TypeScript, response(line, end))
        };
        assert!(matches!(run(&req, 1, 6), ProviderResult::Error(_)));
        req.trusted = true;
        for (line, end) in [(1, 2), (1, 5), (1, 7), (2, 4), (3, 3)] {
            assert!(
                matches!(run(&req, line, end), ProviderResult::Error(_)),
                "{line}:{end}"
            );
        }
        for (line, end, expected) in [(1, 6, "b\nc"), (2, 3, "🙂a\nc")] {
            let ProviderResult::Actions(actions) = run(&req, line, end) else {
                panic!()
            };
            let files = &actions[0].files;
            assert_eq!(files.len(), 2);
            assert_eq!(files[0].after, expected);
            assert!(files[1].create && files[1].before.is_empty());
            assert_eq!(files[1].after, "export class Moved {}\n");
        }
        assert!(!moved.exists());
        fs::write(&moved, "concurrent").unwrap();
        assert!(matches!(run(&req, 1, 6), ProviderResult::Error(_)));
        assert_eq!(fs::read_to_string(&moved).unwrap(), "concurrent");
        assert_eq!(fs::read_to_string(&closed).unwrap(), original);
    }

    #[test]
    fn wire_commands_convert_scalar_ranges_and_use_intersecting_diagnostics() {
        let path = Path::new("source.ts");
        let text = "🙂abc";
        for (kind, lsp, ts) in [
            (
                Provider::References,
                "textDocument/references",
                "references",
            ),
            (
                Provider::Implementation,
                "textDocument/implementation",
                "implementation",
            ),
            (
                Provider::TypeDefinition,
                "textDocument/typeDefinition",
                "typeDefinition",
            ),
            (
                Provider::Declaration,
                "textDocument/declaration",
                "definition",
            ),
            (
                Provider::DocumentSymbols,
                "textDocument/documentSymbol",
                "navtree",
            ),
            (
                Provider::Rename("newName".into()),
                "textDocument/rename",
                "rename",
            ),
            (
                Provider::FormatSelection {
                    tab: 2,
                    spaces: true,
                },
                "textDocument/rangeFormatting",
                "format",
            ),
        ] {
            let req = request(kind);
            let (method, params) = req.lsp_query("file:///source.ts", text, &[]).unwrap();
            let (cmd, args) = req.ts_query(path, text, &[]).unwrap();
            assert_eq!(method, lsp);
            assert_eq!(cmd, ts);
            match req.kind {
                Provider::DocumentSymbols => assert!(params.get("position").is_none()),
                Provider::FormatSelection { .. } => {
                    assert_eq!(params["range"], span(2, 5));
                    assert_eq!(args["offset"], 3);
                    assert_eq!(args["endOffset"], 6);
                }
                _ => {
                    assert_eq!(args["offset"], 3);
                    assert_eq!(params["position"]["character"], 2);
                }
            }
        }
        let req = request(Provider::QuickFix);
        let mut d = ts_span(3, 6);
        d["code"] = json!(2551);
        let (cmd, args) = req.ts_query(path, text, &[d]).unwrap();
        assert_eq!(cmd, "getCodeFixes");
        assert_eq!(args["errorCodes"], json!([2551]));
        assert_eq!(args["startOffset"], 3);
        assert_eq!(args["endOffset"], 6);
        let ds = [
            json!({"code":1,"range":span(2,5)}),
            json!({"code":2,"range":span(10,12)}),
        ];
        let (method, params) = req.lsp_query("file:///source.ts", text, &ds).unwrap();
        assert_eq!(method, "textDocument/codeAction");
        assert_eq!(params["context"]["diagnostics"], json!([ds[0]]));
        assert_eq!(params["context"]["only"], json!(["quickfix"]));
    }

    #[test]
    fn locations_links_and_hierarchical_symbols_use_unsaved_text() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("🦀 main.ts");
        let uri = file_uri(&path).unwrap();
        let link =
            json!({"targetUri":uri,"targetSelectionRange":span(2,5),"targetRange":span(0,5)});
        let req = request(Provider::Implementation);
        let ProviderResult::Locations(items) = reply(
            &path,
            &req,
            Wire::Lsp,
            json!([
                link,link,{"uri":uri,"range":span(1,5)},
                {"uri":"https://example.test/unavailable","range":span(0,2)}
            ]),
        ) else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, path);
        assert_eq!((items[0].column, items[0].end_column), (1, 4));
        let req = request(Provider::DocumentSymbols);
        let ProviderResult::Locations(items) = reply(
            &path,
            &req,
            Wire::Lsp,
            json!([
                {"name":"Bar","kind":5,"range":span(0,5),"selectionRange":span(2,5),
                    "children":[{"name":"foo","kind":6,"selectionRange":span(3,4)}]},
                {"name":"Flat","kind":12,"location":{"uri":uri,"range":span(2,3)}}
            ]),
        ) else {
            panic!()
        };
        assert_eq!(items.len(), 3);
        assert_eq!(items[2].label, "foo");
        assert_eq!(items[0].scope, Some(((0, 0), (0, 4))));
        assert_eq!(items[2].scope, None);
        assert_eq!(items[1].kind, 12);
        let tree = json!({"childItems":[
            {"text":"Bar","kind":"class","nameSpan":ts_span(3,6),"childItems":[
                {"text":"foo","kind":"method","spans":[ts_span(4,5)]}]}]});
        let ProviderResult::Locations(items) = reply(&path, &req, Wire::TypeScript, tree) else {
            panic!()
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].column, 1);
        assert_eq!(items[1].kind, 6);
        assert_eq!(items[1].scope, Some(((0, 2), (0, 3))));
    }

    #[test]
    fn cross_file_rename_is_all_or_nothing_and_never_writes_disk() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.ts");
        let other = root.path().join("other.ts");
        let uri = file_uri(&path).unwrap();
        let uri2 = file_uri(&other).unwrap();
        fs::write(&other, "\u{feff}🙂abc\r\n").unwrap();
        let replace = json!({"range":span(2,5),"newText":"next"});
        let mut edit = json!({"documentChanges":[
            {"textDocument":{"uri":uri,"version":3},"edits":[replace]},
            {"textDocument":{"uri":uri2,"version":null},"edits":[replace]}
        ]});
        let mut req = request(Provider::Rename("next".into()));
        assert!(matches!(
            reply(&path, &req, Wire::Lsp, edit.clone()),
            ProviderResult::Error(_)
        ));
        req.trusted = true;
        let ProviderResult::Actions(actions) = reply(&path, &req, Wire::Lsp, edit.clone()) else {
            panic!()
        };
        assert_eq!(actions[0].files.len(), 2);
        assert!(
            actions[0]
                .files
                .iter()
                .any(|f| f.path == other && f.before == "🙂abc\n" && f.after == "🙂next\n")
        );
        assert_eq!(fs::read_to_string(other).unwrap(), "\u{feff}🙂abc\r\n");
        assert!(!path.exists());
        edit["documentChanges"][0]["textDocument"]["version"] = json!(2);
        assert!(matches!(
            reply(&path, &req, Wire::Lsp, edit.clone()),
            ProviderResult::Error(_)
        ));
        edit["documentChanges"][0]["textDocument"]["version"] = json!(3);
        edit["documentChanges"][1] = json!({"kind":"delete","uri":uri2});
        assert!(matches!(
            reply(&path, &req, Wire::Lsp, edit),
            ProviderResult::Error(_)
        ));
        let external = tempfile::NamedTempFile::new().unwrap();
        let uri = file_uri(external.path()).unwrap();
        let external_edit = json!({"changes":{(uri):[{"range":span(0,0),"newText":"external"}]}});
        assert!(matches!(
            reply(&path, &req, Wire::Lsp, external_edit),
            ProviderResult::Error(_)
        ));
    }

    #[test]
    fn quick_fixes_do_not_execute_commands_or_apply_partial_edits() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.ts");
        let uri = file_uri(&path).unwrap();
        let edit = json!({"changes":{(uri):[{"range":span(2,5),"newText":"next"}]}});
        let req = request(Provider::QuickFix);
        let fixes = json!([
            {"title":"Disabled","edit":edit,"disabled":{"reason":"unavailable"}},
            {"title":"Command","edit":edit,"command":{"command":"unused"}},
            {"title":"Plain edit","edit":edit}
        ]);
        let ProviderResult::Actions(actions) = reply(&path, &req, Wire::Lsp, fixes) else {
            panic!()
        };
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "Plain edit");
        assert_eq!(actions[0].files[0].after, "🙂next");
        let mut change = ts_span(3, 6);
        change["newText"] = json!("next");
        let edits = json!([{"fileName":path,"textChanges":[change]}]);
        let fixes = json!([
            {"description":"Command","commands":[{"type":"unused"}],"changes":edits},
            {"description":"Plain edit","changes":edits}
        ]);
        let ProviderResult::Actions(actions) = reply(&path, &req, Wire::TypeScript, fixes) else {
            panic!()
        };
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].files[0].after, "🙂next");
    }

    #[test]
    fn ts_rename_respects_shorthand_aliases_and_fails_inside_a_surrogate_pair() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.ts");
        let req = request(Provider::Rename("next".into()));
        let mut loc = ts_span(3, 6);
        loc["prefixText"] = json!("abc: ");
        let mut response = json!({"info":{"canRename":true},"locs":[{"file":path,"locs":[loc]}]});
        let ProviderResult::Actions(actions) =
            reply(&path, &req, Wire::TypeScript, response.clone())
        else {
            panic!()
        };
        assert_eq!(actions[0].files[0].after, "🙂abc: next");
        response["locs"][0]["locs"][0]["start"]["offset"] = json!(2);
        assert!(matches!(
            reply(&path, &req, Wire::TypeScript, response),
            ProviderResult::Error(_)
        ));
    }

    #[test]
    fn formatting_must_stay_inside_the_selection_and_never_overlap() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.ts");
        let req = request(Provider::FormatSelection {
            tab: 4,
            spaces: true,
        });
        let valid = json!([{"range":span(2,3),"newText":" A "},{"range":span(4,5),"newText":"C"}]);
        let ProviderResult::Actions(actions) = reply(&path, &req, Wire::Lsp, valid) else {
            panic!()
        };
        assert_eq!(actions[0].files[0].after, "🙂 A bC");
        for bad in [
            json!([{"range":span(0,3),"newText":"outside"}]),
            json!([{"range":span(1,3),"newText":"invalid"}]),
            json!([{"range":span(3,6),"newText":"past the end"}]),
            json!([{"range":span(2,4),"newText":"a"},{"range":span(3,5),"newText":"b"}]),
        ] {
            assert!(matches!(
                reply(&path, &req, Wire::Lsp, bad),
                ProviderResult::Error(_)
            ));
        }
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_drive_paths_match_ordinary_local_files_but_unc_and_devices_do_not() {
        assert!(same_path(
            Path::new(r"\\?\C:\src\main.ts"),
            Path::new("c:/src/main.ts")
        ));
        for path in [
            r"\\example\share\file.rs",
            r"\\?\UNC\example\share\file.rs",
            r"\\.\example",
            r"C:\a.rs:stream",
        ] {
            assert!(normalized(Path::new(path)).is_err());
        }
    }
}
