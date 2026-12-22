//! Native document synchronization for the extension host.
//! Render frames only enqueue immutable Rope snapshots. The pipe thread converts
//! them to strings. Mutations from providers are checked on the UI thread.
use super::*;
use crate::buffer::Buffer;
use ropey::Rope;
use std::ops::Range;

#[path="extension_groups.rs"]
mod groups;
const INACTIVE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_BATCH: usize = 16 * 1024 * 1024;
type Edit = (Range<usize>, String);

pub(super) enum Payload {
    Empty,
    Document(Rope),
    Tabs(Vec<(usize, Rope)>),
}
impl Payload {
    pub(super) fn serialize_into(self, message: &mut Value) {
        match self {
            Self::Document(text) => message["document"]["text"] = Value::String(text.to_string()),
            Self::Tabs(values) => {
                for (i, rope) in values {
                    message["tabs"][i]["text"] = Value::String(rope.to_string());
                }
            }
            Self::Empty => {}
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    // Includes hidden and out-of-scope tabs to avoid stat calls on every frame.
    seen: Vec<Tab>,
    active: Option<PathBuf>,
    layout:groups::Layout,
}
struct Tab {
    path: Option<PathBuf>,
    language: Option<String>,
    version: u64,
    dirty: bool,
    listed: bool,
    visible: bool,
    read_only: bool,
    groups:[bool;2],
}
impl State {
    pub(super) fn known(&self, path: &Path) -> bool {
        self.seen
            .iter()
            .any(|d| d.visible && d.path.as_deref() == Some(path))
    }
    fn matches(&self, docs: &[Doc], active: Option<&Path>) -> bool {
        self.active.as_deref() == active
            && docs.len() == self.seen.len()
            && self.seen.iter().zip(docs).all(|(tab, d)| {
                d.host_path() == tab.path.as_deref()
                    && d.listed == tab.listed
                    && d.language_id == tab.language
                    && d.b.revision == tab.version
                    && d.dirty() == tab.dirty
                    && d.b.read_only == tab.read_only
                    && tab.groups==[d.contains_group(false),d.contains_group(true)]
            })
    }
}
fn local_to(root: &Project, file: &Path) -> bool {
    file.is_absolute() && file.is_file() && root.contains(file)
}
fn eligible(root: &Project, d: &Doc) -> bool {
    d.binary.is_none() && d.b.rope.len_bytes() <= LIMIT
        && (d.listed || d.dirty())
        && d.path
            .as_deref()
            .map_or_else(|| d.uri.is_some(), |p| local_to(root, p))
}
fn metadata(mgr: &Manager, d: &Doc, path: &Path) -> Value {
    json!({"path":path,"title":d.title,"uri":d.uri,"readOnly":d.b.read_only,
        "version":d.b.revision,"language":mgr.language(d),"dirty":d.dirty(),
        "tabSize":d.b.tab_size,"insertSpaces":d.b.spaces})
}
impl App {
    pub(super) fn extension_document_visible(&self) -> bool {
        let d = self.doc();
        self.trusted
            && d.binary.is_none()
            && !self.notebook_enabled(self.current())
            && !self.welcome
            && self.extensions.selected.is_none()
            && self.review.is_none()
            && self.multiple.is_none()
            && d.b.rope.len_bytes() <= LIMIT
            && (d.listed || d.dirty())
            && (d.uri.is_some() || self.trusted_file())
    }
    pub fn sync_extensions(&mut self) {
        if !self.extensions.running() || !self.trusted || !self.has_folder {
            return;
        }
        let doc = self.doc();
        let active = doc
            .host_path()
            .filter(|_| self.extension_document_visible());
        let next = active.map(|p| {
            (
                p.to_owned(),
                doc.b.revision,
                doc.b.primary().anchor,
                doc.b.primary().head,
                doc.dirty(),
            )
        });
        let mut next_tabs = None;
        let mgr = &self.extensions;
        let Some(host) = mgr.host.as_ref() else {
            return;
        };
        let layout=groups::Layout::new(self);
        let focus_changed=layout.right!=mgr.tabs.layout.right;
        if layout!=mgr.tabs.layout || !mgr.tabs.matches(&self.docs, active) {
            let mut list = Vec::new();
            let mut seen = Vec::with_capacity(self.docs.len());
            let mut snapshots = Vec::new();
            let mut budget = INACTIVE_LIMIT;
            let previous: HashMap<_, _> = mgr
                .tabs
                .seen
                .iter()
                .filter_map(|t| Some((t.path.as_deref()?, t)))
                .collect();
            for d in &self.docs {
                let key = d.host_path();
                let previous = key.and_then(|k| previous.get(k));
                let visible = if d.b.rope.len_bytes() > LIMIT || (!d.listed && !d.dirty()) {
                    false
                } else if previous.is_some_and(|t| t.visible) {
                    true
                } else {
                    eligible(&self.project, d)
                };
                seen.push(Tab {
                    path: key.map(Path::to_owned),
                    version: d.b.revision,
                    dirty: d.dirty(),
                    listed: d.listed,
                    visible,
                    read_only: d.b.read_only,
                    groups:[d.contains_group(false),d.contains_group(true)],
                    language: d.language_id.clone(),
                });
                if let Some(key) = key
                    && visible
                {
                    if Some(key) != active
                        && previous.is_none_or(|t| !t.visible || t.version != d.b.revision)
                        && d.b.rope.len_bytes() <= budget
                    {
                        snapshots.push((list.len(), d.b.rope.clone()));
                        budget -= d.b.rope.len_bytes();
                    }
                    list.push(metadata(mgr, d, key));
                }
            }
            if !host.enqueue(
                json!({"op":"tabs","active":active,"tabs":list,"groups":layout.json(self,&seen,active),
                    "activeGroup":if layout.right{2}else{1}}),
                Payload::Tabs(snapshots),
            ) {
                return;
            }
            next_tabs = Some(State {
                seen,
                active: active.map(Path::to_owned),
                layout,
            });
        }
        let mut sent = false;
        if next != mgr.sent || mgr.force_sync || focus_changed {
            let mut payload = Payload::Empty;
            let data = match &next {
                Some((path, version, anchor, head, _)) => {
                    let rope = &doc.b.rope;
                    let mut data = metadata(mgr, doc, path);
                    data["anchor"] = json!(rope.char_to_utf16_cu(*anchor));
                    data["head"] = json!(rope.char_to_utf16_cu(*head));
                    data["group"]=json!(if layout.right{2}else{1});
                    if !mgr
                        .sent
                        .as_ref()
                        .is_some_and(|old| old.0 == *path && old.1 == *version)
                    {
                        payload = Payload::Document(rope.clone());
                    }
                    data
                }
                None => Value::Null,
            };
            sent = host.enqueue(json!({"op":"sync","document":data}), payload);
        }
        if let Some(tabs) = next_tabs {
            self.extensions.diags.retain(|p, _| tabs.known(p));
            self.extensions.tabs = tabs;
        }
        if focus_changed && !sent{self.extensions.force_sync=true;}
        if sent {
            self.extensions.sent = next;
            self.extensions.force_sync = false;
        }
    }

    pub(super) fn extension_doc_index(&self, path: &Path) -> Option<usize> {
        self.docs
            .iter()
            .position(|doc| doc.host_path() == Some(path) && eligible(&self.project, doc))
    }
    pub(super) fn extension_diagnostics(&mut self, v: &Value) {
        if !self.trusted {
            return;
        }
        let path = PathBuf::from(string(&v["path"]));
        let Some(ix) = self.extension_doc_index(&path) else {
            return;
        };
        let b = &self.docs[ix].b;
        if v["version"]
            .as_u64()
            .is_some_and(|version| version != b.revision)
        {
            return;
        }
        let items = v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .take(1500)
            .filter_map(|i| {
                let (line, column) = b.row_col(offset(&b.rope, &i["start"])?);
                let (end_line, end_column) = b.row_col(offset(&b.rope, &i["end"])?);
                Some(lsp::Diagnostic {
                    source: string(&i["source"]),
                    line,
                    column,
                    end_line,
                    end_column,
                    severity: i["severity"].as_u64().unwrap_or(1).clamp(1, 4) as u8,
                    message: string(&i["message"]),
                })
            })
            .collect();
        self.extensions.diags.insert(path, items);
    }
    pub(super) fn apply_host_request(&mut self, op: &str, v: &Value) -> Result<Value, String> {
        if !self.trusted || !self.has_folder {
            return Err("Workspace is restricted".into());
        }
        let ok = match op {
            "clipboard" => return clipboard(v),
            "dialog" => return Ok(dialog(v, &self.project.root)),
            "document" => self.host_document(v)?,
            "workspaceEdits" => self.workspace_edits(v)?,
            "edit" | "snippet" => {
                let Some((ix,right))=self.extension_editor_target(v) else{return Ok(json!(false));};
                let d=&self.docs[ix];
                if d.b.read_only{return Ok(json!(false));}
                if op=="edit" {
                    let edits=decode_edits(&d.b,&v["edits"])?;
                    let changed=self.docs[ix].in_group(right,|d|{
                        let changed=d.b.replace_ranges(edits);
                        if changed{d.view.reveal=true;}
                        changed
                    }).unwrap_or(false);
                    if changed && ix==self.current(){
                        self.snippet=None;
                        self.suggest=Default::default();
                    }
                    return Ok(json!(changed));
                } else {
                    // Interactive tab stops belong to the focused view.
                    if right!=self.focus_right{return Ok(json!(false));}
                    let a = offset(&d.b.rope, &v["start"]).ok_or("Invalid snippet start")?;
                    let h = offset(&d.b.rope, &v["end"]).ok_or("Invalid snippet end")?;
                    let text = v["text"].as_str().ok_or("Missing snippet")?;
                    if h < a || text.len() > LIMIT {
                        return Ok(json!(false));
                    }
                    let d = self.doc_mut();
                    d.b.set_cursor(a, false);
                    d.b.set_cursor(h, true);
                    self.snippet = snippet::Session::insert_exact(&mut d.b, text, &d.title);
                }
                self.doc_mut().view.reveal = true;
                self.suggest = Default::default();
                true
            }
            _ => return Err("Unknown document request".into()),
        };
        Ok(json!(ok))
    }

    fn host_document(&mut self, v: &Value) -> Result<bool, String> {
        let path = Path::new(v["path"].as_str().ok_or("Missing document path")?);
        let ix = self.extension_doc_index(path);
        if let Some(ix) = ix
            && v["version"]
                .as_u64()
                .is_some_and(|version| self.docs[ix].b.revision != version)
        {
            return Ok(false);
        }
        let action = v["action"].as_str().unwrap_or("");
        let original=self.focus_right;
        let preserve=v["preserveFocus"].as_bool().unwrap_or(false);
        let right=match v.get("viewColumn"){
            Some(value) if !value.is_null()=>match value.as_i64(){
                Some(-2)=>!original,
                Some(-1)=>original,
                Some(1)=>false,
                Some(2)=>true,
                _=>return Ok(false),
            },
            _=>original,
        };
        match action {
            "language" => {
                let Some(ix) = ix else {
                    return Ok(false);
                };
                let Some(id) = v["language"].as_str().filter(|id| {
                    !id.trim().is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
                }) else {
                    return Ok(false);
                };
                if v["version"].as_u64() != Some(self.docs[ix].b.revision) {
                    return Ok(false);
                }
                if self.extensions.language(&self.docs[ix]) != id {
                    self.set_document_language(ix, id);
                }
                return Ok(true);
            }
            "open" => {
                if !local_to(&self.project, path)
                    || path.metadata().map_or(true, |m| m.len() > LIMIT as u64)
                {
                    return Ok(false);
                }
                let index=if let Some(i)=ix{i}else{
                    let mut doc=Doc::open(path).map_err(|e|e.to_string())?;
                    if right!=original{
                        self.prefs.languages.configure(&mut doc,"");
                        doc.group.right=right;
                        self.docs.push(doc);
                        self.docs.len()-1
                    }else{self.add(doc)}
                };
                self.host_activate_in(index,right);
            }
            "virtual" | "refresh" => {
                let uri = v["uri"].as_str().ok_or("Missing virtual document URI")?;
                let parsed = url::Url::parse(uri).map_err(|_| "Invalid virtual document URI")?;
                if uri.len() > 8192
                    || matches!(
                        parsed.scheme(),
                        "file" | "http" | "https" | "command" | "javascript"
                    )
                    || parsed.scheme().len() < 2
                    || uri != v["path"].as_str().unwrap_or_default()
                    || uri.contains(['\r', '\n', '\0'])
                {
                    return Ok(false);
                }
                let text = v["text"].as_str().ok_or("Missing document text")?;
                if text.len() > LIMIT || text.contains('\0') {
                    return Ok(false);
                }
                if action == "refresh" {
                    let Some(ix) = ix else {
                        return Ok(false);
                    };
                    let d = &mut self.docs[ix];
                    if !d.b.read_only || d.uri.as_deref() != Some(uri) {
                        return Ok(false);
                    }
                    let head = d.b.primary().head;
                    let revision = d.b.revision + 1;
                    d.b = Buffer::new(text);
                    d.b.set_cursor(head.min(d.b.len()), false);
                    d.b.read_only = true;
                    d.b.revision = revision;
                    d.syntax = Default::default();
                    return Ok(true);
                }
                let ix = match ix {
                    Some(ix) => ix,
                    None => {
                        let title = v["title"]
                            .as_str()
                            .filter(|t| !t.is_empty())
                            .unwrap_or("Untitled")
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(180)
                            .collect();
                        let readonly = v["readOnly"]
                            .as_bool()
                            .unwrap_or(parsed.scheme() != "untitled");
                        let mut doc = Doc::new(title, if readonly { text } else { "" }, None);
                        if !readonly && !text.is_empty() {
                            doc.b.insert(text);
                            doc.b.set_cursor(0, false);
                        }
                        doc.b.read_only = readonly;
                        doc.uri = Some(uri.to_owned());
                        doc.language_id = v["language"]
                            .as_str()
                            .filter(|s| s.len() <= 128)
                            .map(str::to_owned);
                        if right!=original{
                            doc.group.right=right;
                            self.docs.push(doc);
                            self.docs.len()-1
                        }else{self.add(doc)}
                    }
                };
                self.host_activate_in(ix,right);
            }
            "save" | "saveAs" => {
                let Some(ix) = ix else {
                    return Ok(false);
                };
                if self.docs[ix].b.read_only && action == "save" {
                    return Ok(false);
                }
                return Ok(self.save_doc(ix, action == "saveAs"));
            }
            "close" => {
                let Some(ix) = ix else {
                    return Ok(false);
                };
                let target=match v.get("group"){
                    None|Some(Value::Null)=>if self.docs[ix].contains_group(original){original}else{!original},
                    Some(g)=>match g.as_u64(){Some(1)=>false,Some(2)=>true,_=>return Ok(false)},
                };
                if !self.docs[ix].contains_group(target)
                    || self.docs[ix].dirty() && !self.docs[ix].contains_group(!target){return Ok(false);}
                self.focus_group(target);
                self.close(ix);
                if self.second.is_some() && (preserve || target!=original){self.focus_group(original);}
                return Ok(true);
            }
            _ => return Err("Unknown document operation".into()),
        }
        if let Some(row) = v["line"].as_u64() {
            let d = self.doc_mut();
            let row = (row as usize).min(d.b.lines() - 1);
            let line = d.b.rope.line(row);
            let column = v["column"].as_u64().unwrap_or(0) as usize;
            d.go(row, line.utf16_cu_to_char(column.min(line.len_utf16_cu())));
        }
        if preserve && self.focus_right!=original {self.focus_group(original);}
        Ok(true)
    }
    fn workspace_edits(&mut self, v: &Value) -> Result<bool, String> {
        let plans = v["documents"]
            .as_array()
            .filter(|d| !d.is_empty() && d.len() <= 128)
            .ok_or("Invalid workspace edit set")?;
        enum Change {
            Existing(usize, Box<Buffer>),
            New(Box<Doc>),
        }
        let mut prepared = Vec::with_capacity(plans.len());
        let mut seen = HashSet::new();
        let mut budget = MAX_BATCH;
        for plan in plans {
            let path = Path::new(plan["path"].as_str().ok_or("Edit has no document")?);
            let ix = self.extension_doc_index(path);
            let canonical = if path.is_absolute() {
                if !local_to(&self.project, path) {
                    return Ok(false);
                }
                path.canonicalize().map_err(|e| e.to_string())?
            } else if ix.is_some() {
                path.to_owned()
            } else {
                return Ok(false);
            };
            if !seen.insert(canonical.clone()) {
                return Ok(false);
            }
            let mut opened;
            let (mut b, edits) = if let Some(ix) = ix {
                let b = &self.docs[ix].b;
                if b.read_only || plan["version"].as_u64() != Some(b.revision) {
                    return Ok(false);
                }
                opened = None;
                (b.clone(), decode_edits(b, &plan["edits"])?)
            } else {
                // Refuse to open the same physical file twice via an alias.
                if self
                    .docs
                    .iter()
                    .filter_map(|d| d.path.as_deref())
                    .any(|p| p == path || p.canonicalize().is_ok_and(|p| p == canonical))
                {
                    return Ok(false);
                }
                let Some(expected) = plan["text"].as_str() else {
                    return Ok(false);
                };
                if expected.len() > LIMIT
                    || path.metadata().map_or(true, |m| m.len() > LIMIT as u64)
                {
                    return Ok(false);
                }
                let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
                if text.contains('\0')
                    || (text != expected && text.strip_prefix('\u{feff}') != Some(expected))
                {
                    return Ok(false);
                }
                let doc = Doc::new(name(path), &text, Some(path.to_owned()));
                let edits = decode_disk_edits(expected, &doc.b, &plan["edits"])?;
                let b = doc.b.clone();
                opened = Some(Box::new(doc));
                (b, edits)
            };
            budget = budget
                .checked_sub(b.rope.len_bytes())
                .ok_or("Workspace edit input limit exceeded")?;
            if !b.replace_ranges(edits) || b.rope.len_bytes() > LIMIT {
                return Ok(false);
            }
            if let Some(ix) = ix {
                prepared.push(Change::Existing(ix, Box::new(b)));
            } else if let Some(mut doc) = opened.take() {
                doc.b = b;
                prepared.push(Change::New(doc));
            }
        }
        // No changes become observable until every version, range and file is valid.
        for change in prepared {
            match change {
                Change::Existing(ix, b) => {
                    self.docs[ix].b = *b;
                    self.docs[ix].view.reveal = true;
                    self.docs[ix].listed = true;
                }
                Change::New(doc) => self.docs.push(*doc),
            }
        }
        self.suggest = Default::default();
        self.snippet = None;
        Ok(true)
    }
}

fn edits_with(v: &Value, convert: impl Fn(&Value) -> Option<usize>) -> Result<Vec<Edit>, String> {
    let entries = v
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 20_000)
        .ok_or("Invalid edit list")?;
    entries
        .iter()
        .map(|e| {
            let a = convert(&e["start"]).ok_or("Invalid UTF-16 start")?;
            let b = convert(&e["end"]).ok_or("Invalid UTF-16 end")?;
            Ok((
                a..b,
                e["text"]
                    .as_str()
                    .ok_or("Missing replacement text")?
                    .to_owned(),
            ))
        })
        .collect()
}
fn decode_edits(b: &Buffer, v: &Value) -> Result<Vec<Edit>, String> {
    edits_with(v, |pos| offset(&b.rope, pos))
}
fn decode_disk_edits(raw: &str, b: &Buffer, v: &Value) -> Result<Vec<Edit>, String> {
    if !raw.contains('\r') && !raw.starts_with('\u{feff}') {
        return decode_edits(b, v);
    }
    let rope = Rope::from_str(raw);
    let mut skipped = Vec::new();
    if raw.starts_with('\u{feff}') {
        skipped.push(0);
    }
    let mut iter = raw.chars().enumerate().peekable();
    while let Some((i, c)) = iter.next() {
        if c == '\r' && iter.peek().is_some_and(|(_, next)| *next == '\n') {
            skipped.push(i);
        }
    }
    edits_with(v, |pos| {
        let index = offset(&rope, pos)?;
        let n = skipped.partition_point(|i| *i < index);
        if n > 0 && skipped[n - 1] + 1 == index && rope.char(skipped[n - 1]) == '\r' {
            return None;
        }
        index.checked_sub(n)
    })
}
fn dialog(v: &Value, root: &Path) -> Value {
    let title = v["title"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect::<String>();
    let title = if title.is_empty() {
        "Oxide · Extension".to_owned()
    } else {
        format!("Oxide · Extension · {title}")
    };
    let mut picker = rfd::FileDialog::new().set_title(title).set_directory(root);
    if let Some(p) = v["defaultPath"]
        .as_str()
        .map(Path::new)
        .filter(|p| p.is_absolute() && p.starts_with(root))
    {
        if p.is_dir() {
            picker = picker.set_directory(p);
        } else if let (Some(dir), Some(label)) =
            (p.parent(), p.file_name().and_then(|f| f.to_str()))
        {
            picker = picker.set_directory(dir).set_file_name(label);
        }
    }
    if let Some(filters) = v["filters"].as_object() {
        for (name, exts) in filters.iter().take(24) {
            let exts: Vec<_> = exts
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 32
                        && s.chars().all(|c| {
                            c.is_ascii_alphanumeric() || matches!(c, '*' | '.' | '-' | '_')
                        })
                })
                .take(100)
                .collect();
            if !exts.is_empty() {
                picker = picker.add_filter(name, &exts);
            }
        }
    }
    let many = v["multiple"].as_bool() == Some(true);
    let folder = v["folders"].as_bool() == Some(true) && v["files"].as_bool() != Some(true);
    match (v["kind"].as_str(), folder, many) {
        (Some("save"), _, _) => json!(picker.save_file()),
        (Some("open"), true, true) => json!(picker.pick_folders()),
        (Some("open"), true, false) => json!(picker.pick_folder()),
        (Some("open"), false, true) => json!(picker.pick_files()),
        (Some("open"), false, false) => json!(picker.pick_file()),
        _ => Value::Null,
    }
}
fn clipboard(v: &Value) -> Result<Value, String> {
    let action = match v["action"].as_str() {
        Some("read") => "read the text on",
        Some("write") => "replace the text on",
        _ => return Err("Unknown clipboard operation".into()),
    };
    let id = v["extension"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        })
        .unwrap_or("an enabled extension");
    let approved = rfd::MessageDialog::new()
        .set_title("Oxide · Clipboard access")
        .set_description(format!(
            "Allow {id} to {action} your clipboard once?\n\nOnly allow extensions you trust."
        ))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    if approved != rfd::MessageDialogResult::Yes {
        return Err("Clipboard access declined".into());
    }
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    if v["action"] == "read" {
        let text = cb.get_text().map_err(|e| e.to_string())?;
        if text.len() > LIMIT {
            return Err("Clipboard text exceeds 2 MiB".into());
        }
        Ok(json!(text))
    } else {
        let text = v["text"]
            .as_str()
            .filter(|s| s.len() <= LIMIT)
            .ok_or("Invalid clipboard text")?;
        cb.set_text(text).map_err(|e| e.to_string())?;
        Ok(json!(true))
    }
}
impl App {
    pub(super) fn extension_decorations(&mut self, v: &Value) {
        if !self.trusted {
            return;
        }
        let Some(key) = v["key"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
        else {
            return;
        };
        let path = PathBuf::from(string(&v["path"]));
        let Some(ix) = self.extension_doc_index(&path) else {
            return;
        };
        let d = &mut self.docs[ix];
        let version = d.b.revision;
        if v["version"].as_u64() != Some(version) {
            return;
        }
        d.decoration_revision = d.decoration_revision.wrapping_add(1);
        d.decorations
            .retain(|d| d.key != key && d.version == version);
        if d.decorations.len() >= 256 {
            return;
        }
        let remaining =
            50_000usize.saturating_sub(d.decorations.iter().map(|d| d.ranges.len()).sum::<usize>());
        let ranges: Vec<_> = v["ranges"]
            .as_array()
            .into_iter()
            .flatten()
            .take(remaining)
            .filter_map(|r| {
                let a = offset(&d.b.rope, &r["start"])?;
                let b = offset(&d.b.rope, &r["end"])?;
                (a <= b).then_some(a..b)
            })
            .collect();
        if !ranges.is_empty() {
            d.decorations.push(crate::decorations::Set::from_style(
                key.into(),
                version,
                ranges,
                &v["style"],
            ));
        }
    }
}

#[cfg(test)]
#[path="extension_group_tests.rs"]
mod group_tests;
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> (tempfile::TempDir, Context, App, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let a = dir.path().join("a.ts");
        let b = dir.path().join("b.ts");
        fs::write(&a, "const a = 1;\n").unwrap();
        fs::write(&b, "// 🌙\r\nconst b = 2;\r\n").unwrap();
        let mut app = App::new(&ctx, dir.path().into(), vec![a.clone()], None);
        app.trusted = true;
        (dir, ctx, app, a, b)
    }
    #[test]
    fn invalidation_retries_a_lost_active_document_after_a_full_channel() {
        let (_dir, _ctx, mut app, a, _) = fixture();
        app.has_folder = true;
        app.welcome = true;
        app.extensions = Manager::default();
        let (tx, recv) = mpsc::sync_channel(1);
        let (_send, rx) = mpsc::channel();
        app.extensions.host = Some(Host {
            tx: Some(tx),
            rx,
            child: None,
            dir: None,
        });
        app.extensions.sent = Some((a, app.doc().b.revision, 0, 0, false));
        app.extensions.invalidate_document();
        app.extensions.invalidate_document();
        app.sync_extensions();
        assert_eq!(recv.try_recv().unwrap().0["op"], "tabs");
        assert!(app.extensions.force_sync);
        app.sync_extensions();
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"sync","document":null})
        );
        assert!(!app.extensions.force_sync);
        app.sync_extensions();
        assert!(recv.try_recv().is_err());
    }

    #[test]
    fn language_mode_updates_refresh_tabs_and_reject_stale_requests() {
        let (_dir, _ctx, mut app, a, b) = fixture();
        let revision = app.doc().b.revision;
        app.extensions.sent = Some((a.clone(), revision, 0, 0, false));
        let mut req = json!({"action":"language","language":"rust","version":revision,"path":a});
        assert_eq!(
            app.apply_host_request("document", &req).unwrap(),
            json!(true)
        );
        assert_eq!(app.doc().language_id.as_deref(), Some("rust"));
        assert_eq!(app.doc().b.revision, revision);
        assert!(app.extensions.sent.is_none());
        app.open(b);
        let current = app.current();
        req["language"] = json!("go");
        req["version"] = json!(revision + 1);
        assert!(!app.host_document(&req).unwrap());
        req["version"] = json!(revision);
        assert!(app.host_document(&req).unwrap());
        assert_eq!(app.current(), current);
        assert_eq!(
            app.docs[app.extension_doc_index(&a).unwrap()]
                .language_id
                .as_deref(),
            Some("go")
        );
        req["language"] = json!("bad\nmode");
        assert!(!app.host_document(&req).unwrap());
        app.trusted = false;
        assert!(app.apply_host_request("document", &req).is_err());
    }
    #[test]
    fn workspace_edit_is_atomic_crlf_and_undoable() {
        let (_dir, _ctx, mut app, a, b) = fixture();
        let mut plans = json!({"documents":[
            {"path":a,"version":0,"edits":[{"start":10,"end":11,"text":"10"}]},
            {"path":b,"text":"// 🌙\r\nconst b = 2;\r\n","edits":[{"start":17,"end":18,"text":"42"}]}
        ]});
        let before = app.doc().b.text();
        let raw = fs::read_to_string(&b).unwrap();
        plans["documents"][1]["text"] = json!("stale");
        assert!(!app.workspace_edits(&plans).unwrap());
        assert_eq!(app.doc().b.text(), before);
        assert_eq!(app.docs.len(), 1);
        plans["documents"][1]["text"] = json!(raw);
        assert!(app.workspace_edits(&plans).unwrap());
        assert_eq!(app.docs[0].b.text(), "const a = 10;\n");
        assert_eq!(app.docs[1].b.text(), "// 🌙\nconst b = 42;\n");
        assert_eq!(fs::read_to_string(&a).unwrap(), before);
        assert_eq!(fs::read_to_string(&b).unwrap(), raw);
        assert!(!app.workspace_edits(&plans).unwrap());
        app.docs[0].b.undo();
        app.docs[1].b.undo();
        assert!(!app.docs[0].dirty() && !app.docs[1].dirty());
    }
    #[test]
    fn invalid_ranges_and_external_paths_cannot_change_tabs() {
        let (_dir, _ctx, mut app, a, b) = fixture();
        let other = tempfile::tempdir().unwrap();
        let outside = other.path().join("outside.ts");
        fs::write(&outside, "x").unwrap();
        assert!(
            !app.host_document(&json!({"action":"open","path":outside}))
                .unwrap()
        );
        for pos in [4usize, 6, 500] {
            let raw = fs::read_to_string(&b).unwrap();
            let plans = json!({"documents":[{"path":b,"text":raw,"edits":[{"start":pos,"end":pos,"text":"X"}]}]});
            assert!(app.workspace_edits(&plans).is_err());
        }
        let plans = json!({"documents":[{"path":a,"version":0,"edits":[
            {"start":1,"end":3,"text":"x"},{"start":2,"end":4,"text":"y"}]}]});
        assert!(!app.workspace_edits(&plans).unwrap());
        assert_eq!(app.docs.len(), 1);
        app.doc_mut().b.insert("new");
        assert!(
            !app.host_document(&json!({"action":"close","path":a,"version":1}))
                .unwrap()
        );
        assert_eq!(app.doc().b.text(), "newconst a = 1;\n");
    }
    #[test]
    fn content_provider_respects_readonly_and_stale_events() {
        let (_dir, _ctx, mut app, _, _) = fixture();
        let uri = "example-preview:/version.ts";
        let v = json!({"action":"virtual","title":"version.ts","text":"old","readOnly":true,"language":"typescript","uri":uri,"path":uri});
        assert!(app.host_document(&v).unwrap());
        app.doc_mut().b.insert("no");
        assert_eq!(app.doc().b.text(), "old");
        let refresh = json!({"action":"refresh","path":uri,"uri":uri,"version":0,"text":"fresh"});
        assert!(app.host_document(&refresh).unwrap());
        assert!(!app.host_document(&refresh).unwrap());
        assert_eq!(app.doc().b.text(), "fresh");
        let event = json!({"op":"decorations","path":uri,"version":1,"key":"fg","style":{"color":"#f00","fontStyle":"italic"},"ranges":[{"start":0,"end":3}]});
        app.extension_event(&event);
        assert_eq!(app.doc().decorations.len(), 1);
        assert!(app.doc().decorations[0].italic);
        assert_eq!(app.doc().decorations[0].color, Some(Color32::RED));
        app.extension_event(&json!({"op":"diagnostics","path":uri,"version":0,"items":[{"start":0,"end":1,"message":"old"}]}));
        assert!(app.extensions.diags.is_empty());
        assert!(
            app.host_document(&json!({"action":"close","path":uri,"version":1}))
                .unwrap()
        );
        assert_eq!(app.docs.len(), 1);
    }
    #[test]
    fn unsaved_scope_and_bad_prefixes_do_not_send_user_tabs() {
        let (dir, _ctx, mut app, _, _) = fixture();
        let outside = tempfile::tempdir().unwrap();
        let external = outside.path().join("extra.js");
        fs::write(&external, "private").unwrap();
        app.open(external);
        assert!(!app.extension_document_visible());
        assert!(!eligible(&app.project, app.doc()));
        let mut d = Doc::untitled(2);
        d.b.insert("private");
        app.add(d);
        app.has_folder = false;
        app.attach_folder(dir.path().into());
        assert!(app.docs.last().unwrap().host_path().is_none());
    }
    #[test]
    #[ignore = "requires installed Node.js"]
    fn real_host_edits_saves_opens_and_refreshes() {
        let (dir, ctx, mut app, a, b) = fixture();
        let demo = dir.path().join("oxide-test-extension");
        fs::create_dir(&demo).unwrap();
        fs::write(demo.join("package.json"),json!({"name":"docbridge","publisher":"oxide",
            "version":"1.0.0","engines":{"vscode":"^1.100.0"},"main":"./extension.cjs",
            "activationEvents":["onStartupFinished"],"contributes":{"commands":[{"command":"oxide.sample","title":"Sample"}]}
        }).to_string()).unwrap();
        fs::write(demo.join("extension.cjs"),r#"
const v=require("vscode"),assert=require("node:assert/strict");
exports.activate=c=>c.subscriptions.push(v.commands.registerCommand('oxide.sample',async()=>{
    try {
        const first=v.window.activeTextEditor.document;
        const second=await v.workspace.openTextDocument(v.Uri.joinPath(v.workspace.workspaceFolders[0].uri,'b.ts'));
        const edits=new v.WorkspaceEdit();
        edits.replace(first.uri,new v.Range(0,10,0,11),'15');
        edits.replace(second.uri,new v.Range(1,10,1,11),'26');
        assert.equal(await v.workspace.applyEdit(edits),true);
        assert.match(first.getText(),/15/);
        const shown=await v.window.showTextDocument(second);
        assert.match(shown.document.getText(),/26/);
        assert.equal(await shown.document.save(),true);
        await v.commands.executeCommand('setContext','oxide.valid',true);
        await v.commands.executeCommand('workbench.action.closeActiveEditor');
        v.workspace.registerTextDocumentContentProvider('oxide-probe',{provideTextDocumentContent(){return 'preview';}});
        const virtual=await v.workspace.openTextDocument(v.Uri.parse('oxide-probe:/test.ts'));
        const ed=await v.window.showTextDocument(virtual);
        assert.equal(ed.document.getText(),'preview');
        v.window.showInformationMessage('native-bridge-tests-passed');
    }catch(e){v.window.showErrorMessage('native-test-failed '+e.message);}
}));
"#).unwrap();
        app.extensions.host = Some(
            Host::start(
                &ctx,
                dir.path(),
                &dir.path().join("storage"),
                vec![json!({"id":"oxide.docbridge","dir":demo})],
            )
            .unwrap(),
        );
        let start = Instant::now();
        let mut sent = false;
        loop {
            app.extension_tick(&ctx);
            if app.extensions.ready && !sent {
                app.run_extension_command(&ctx, "oxide.sample");
                sent = true;
            }
            if app
                .notices
                .iter()
                .any(|s| s.contains("native-bridge-tests-passed"))
            {
                break;
            }
            assert!(
                !app.notices.iter().any(|s| s.contains("native-test-failed"))
                    && start.elapsed() < Duration::from_secs(12),
                "{:?}  / {} {}",
                app.notices,
                app.doc().title,
                app.doc().b.text()
            );
            thread::sleep(Duration::from_millis(8));
        }
        assert!(app.docs[0].dirty());
        assert!(app.doc().b.read_only);
        assert_eq!(fs::read_to_string(a).unwrap(), "const a = 1;\n");
        assert_eq!(fs::read_to_string(b).unwrap(), "// 🌙\r\nconst b = 26;\r\n");
    }
}
