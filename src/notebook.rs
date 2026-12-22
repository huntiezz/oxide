//! Native Jupyter editors. The JSON text buffer remains authoritative for save,
//! conflict detection, undo and the ordinary text editor.
use super::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
#[path = "notebook_model.rs"]
mod model;
use model::{Document, Kind};
#[path = "notebook_commands.rs"]
mod commands;
#[path = "notebook_edit.rs"]
mod edit;
#[path = "notebook_host.rs"]
mod host;
#[path = "notebook_kernel.rs"]
mod kernel;
#[cfg(test)]
#[path = "notebook_tests.rs"]
mod tests;
#[path = "notebook_view.rs"]
mod view;
#[cfg(feature = "visual-tests")]
#[path = "notebook_visual.rs"]
mod visual;
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(crate) struct State {
    text: HashSet<PathBuf>,
    books: HashMap<PathBuf, Book>,
    dialog: Option<Dialog>,
    #[cfg(feature = "visual-tests")]
    fixture: Option<tempfile::TempDir>,
}
impl State {
    pub(crate) fn modal(&self) -> bool {
        self.dialog.is_some()
    }
}
#[derive(Clone, PartialEq, Eq, Debug)]
enum Target {
    Python(PathBuf),
    Controller(u32, host::Controller),
}
impl Target {
    fn supports(&self, language: &str) -> bool {
        match self {
            Self::Python(_) => matches!(
                language.to_lowercase().as_str(),
                "python" | "python3" | "py"
            ),
            Self::Controller(_, c) => {
                c.languages.is_empty()
                    || c.languages.iter().any(|l| l.eq_ignore_ascii_case(language))
            }
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Python(_) => "Python",
            Self::Controller(_, c) => &c.label,
        }
    }
    fn detail(&self) -> String {
        match self {
            Self::Python(p) => p.to_string_lossy().to_string(),
            Self::Controller(_, c) => {
                if c.description.is_empty() {
                    c.owner.clone()
                } else {
                    format!("{}  ·  {}", c.owner, c.description)
                }
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    Stay,
    Next,
    Insert,
}
#[derive(Clone, Debug)]
struct Request {
    path: PathBuf,
    version: u64,
    indices: Vec<usize>,
    after: After,
}
enum Dialog {
    Select(Request, Vec<Target>),
    Review(Request, Target),
}
struct Flight {
    ticket: u64,
    version: u64,
    indices: Vec<usize>,
    started: HashMap<usize, Instant>,
    complete: HashSet<usize>,
    previews: HashMap<usize, Vec<Value>>,
    created: Instant,
    after: After,
    selected: usize,
}
#[derive(Default)]
struct Search {
    query: String,
    open: bool,
    focus: bool,
    current: Option<usize>,
}
struct Book {
    data: Document,
    selected: usize,
    editing: bool,
    focus: bool,
    reveal: bool,
    alert: Option<String>,
    host: host::Host,
    target: Option<Target>,
    approved: bool,
    session: Option<kernel::Session>,
    flight: Option<Flight>,
    cache: view::Cache,
    search: Search,
    completions: Option<edit::Popup>,
}
impl Book {
    fn new(data: Document) -> Self {
        Self {
            data,
            selected: 0,
            editing: false,
            focus: false,
            reveal: false,
            alert: None,
            host: Default::default(),
            target: None,
            approved: false,
            session: None,
            flight: None,
            cache: Default::default(),
            search: Default::default(),
            completions: None,
        }
    }
    fn select(&mut self, ix: usize, edit: bool) {
        self.completions = None;
        self.selected = ix.min(self.data.cells.len().saturating_sub(1));
        self.editing = edit && !self.data.cells.is_empty();
        self.focus = self.editing;
        self.reveal = true;
        if self.editing {
            self.data.cells[self.selected].collapsed = false;
        }
    }
    fn stop(&mut self, path: &Path, ext: &crate::extensions::Manager) {
        if let Some(run) = self.flight.take()
            && matches!(self.target, Some(Target::Controller(..)))
            && self.host.pid.is_some()
            && self.host.pid == ext.completion_host()
        {
            ext.send(json!({"op":"notebookControl","action":"cancel","path":path,
                    "version":run.version,"ticket":run.ticket}));
        }
        self.session = None;
        self.approved = false;
    }
    fn close(&mut self, path: &Path, ext: &crate::extensions::Manager) {
        self.stop(path, ext);
        self.host.close(path, ext);
    }
    fn commit(&mut self, doc: &mut Doc) -> bool {
        match self.data.commit(doc) {
            Ok(changed) => changed,
            Err(e) => {
                // Reload the authoritative text after any rejected change.
                self.data.revision = u64::MAX;
                self.alert = Some(e.into());
                false
            }
        }
    }
    fn cell_event(&mut self, v: &Value, doc: &mut Doc, extension: bool) -> Result<(), String> {
        let Some(run) = self.flight.as_mut() else {
            return Ok(());
        };
        if Some(run.ticket) != v["ticket"].as_u64()
            || extension != matches!(self.target, Some(Target::Controller(..)))
        {
            return Ok(());
        }
        if v["action"] == "done" {
            if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
                self.alert = Some(e.chars().take(2048).collect());
            }
            let after = run.after;
            let same = run.selected == self.selected && self.alert.is_none();
            self.flight = None;
            if same && after != After::Stay {
                self.advance(after)?;
                self.commit(doc);
            }
            return Ok(());
        }
        if v["action"] != "cell" || doc.b.revision != self.data.revision {
            return Ok(());
        }
        let Some(ix) = v["index"].as_u64().and_then(|i| usize::try_from(i).ok()) else {
            return Ok(());
        };
        let Some(cell) = self.data.cells.get_mut(ix) else {
            return Ok(());
        };
        if !run.indices.contains(&ix)
            || run.complete.contains(&ix)
            || cell.kind != Kind::Code
            || v["id"] != cell.id
        {
            return Ok(());
        }
        let start = run.started.entry(ix).or_insert_with(Instant::now);
        let outputs = if v["outputs"].is_array() {
            if extension {
                host::from_outputs(&v["outputs"])?
            } else {
                v["outputs"].as_array().cloned().unwrap_or_default()
            }
        } else {
            Vec::new()
        };
        match v["state"].as_str() {
            Some("running") => {
                if run.previews.len() < 8 || run.previews.contains_key(&ix) {
                    run.previews.insert(ix, outputs);
                }
                self.cache.invalidate(&cell.id);
                cell.hide_output = false;
            }
            Some("complete") => {
                run.complete.insert(ix);
                run.previews.remove(&ix);
                cell.elapsed = Some(start.elapsed());
                cell.success = v["success"].as_bool();
                cell.output(outputs, v["executionOrder"].as_u64());
                self.cache.invalidate(&cell.id);
                self.data.commit(doc).inspect_err(|_| {
                    self.data.revision = u64::MAX;
                })?;
            }
            _ => {}
        }
        Ok(())
    }
    fn poll_kernel(&mut self, doc: &mut Doc, ctx: &Context) {
        if let Some(job) = self.flight.as_ref() {
            ctx.request_repaint_after(Duration::from_millis(66));
            if self.session.as_ref().is_some_and(|s| !s.ready)
                && job.created.elapsed() > Duration::from_secs(45)
            {
                self.alert = Some("The selected Python kernel did not start in time.".into());
                self.session = None;
                self.flight = None;
                self.approved = false;
                return;
            }
        }
        for _ in 0..16 {
            let Some(reply) = self.session.as_mut().and_then(kernel::Session::receive) else {
                break;
            };
            let result = reply.and_then(|event| {
                if event["action"] == "failed" {
                    return Err(event["error"]
                        .as_str()
                        .unwrap_or("Could not start Python.")
                        .to_owned());
                }
                self.cell_event(&event, doc, false)
            });
            if let Err(e) = result {
                self.alert = Some(e);
                self.session = None;
                self.flight = None;
                self.approved = false;
                break;
            }
        }
    }
}
fn key(doc: &Doc) -> Option<&Path> {
    if doc.binary.is_some(){return None;}
    if doc.path.as_ref().is_some_and(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
    }) || doc.path.is_none() && doc.title.to_ascii_lowercase().ends_with(".ipynb")
    {
        doc.host_path()
    } else {
        None
    }
}

impl App {
    /// External reloads invalidate kernel approval as well as cached cells.
    pub(crate) fn notebook_will_reload(&mut self, ix: usize) {
        if let Some(path) = self.docs.get(ix).and_then(key)
            && let Some(mut book) = self.notebooks.books.remove(path)
        {
            book.close(path, &self.extensions);
            self.notebooks.dialog = None;
        }
    }
    pub(crate) fn notebook_saved(&mut self, ix: usize) {
        if let Some(path) = key(&self.docs[ix])
            && let Some(book) = self.notebooks.books.get_mut(path)
        {
            book.host.saved_pending = true;
        }
    }
    pub(crate) fn notebook_status(&self) -> Option<(usize, usize, bool)> {
        if !self.active_notebook() {
            return None;
        }
        let book = self.notebooks.books.get(key(self.doc())?)?;
        let n = book.data.cells.len();
        Some(((book.selected + 1).min(n), n, book.editing))
    }
    pub(crate) fn notebook_enabled(&self, ix: usize) -> bool {
        self.docs
            .get(ix)
            .and_then(key)
            .is_some_and(|path| !self.notebooks.text.contains(path))
    }
    pub(crate) fn active_notebook(&self) -> bool {
        !self.welcome
            && self.multiple.is_none()
            && self.review.is_none()
            && self.extensions.selected.is_none()
            && self.notebook_enabled(self.current())
    }
    pub(crate) fn notebook_mode(&mut self, ix: usize, visual: bool) {
        let Some(path) = self.docs.get(ix).and_then(key).map(Path::to_owned) else {
            self.notice("Open a Jupyter notebook (.ipynb) first.");
            return;
        };
        if visual {
            self.notebooks.text.remove(&path);
            self.ensure_notebook(ix);
        } else {
            if let Some(mut book) = self.notebooks.books.remove(&path) {
                book.close(&path, &self.extensions);
            }
            self.notebooks.text.insert(path);
        }
        self.suggest = Default::default();
        self.snippet = None;
        self.find.visible = false;
        self.notebooks.dialog = None;
        self.language.dismiss_hints();
    }
    fn ensure_notebook(&mut self, ix: usize) -> bool {
        if !self.notebook_enabled(ix) {
            return false;
        }
        let doc = &self.docs[ix];
        let path = key(doc).unwrap();
        if self
            .notebooks
            .books
            .get(path)
            .is_some_and(|b| b.data.revision == doc.b.revision)
        {
            return true;
        }
        let path = path.to_owned();
        let data = match Document::parse(doc) {
            Ok(data) => data,
            Err(message) => {
                if let Some(mut old) = self.notebooks.books.remove(&path) {
                    old.close(&path, &self.extensions);
                }
                self.notebooks.text.insert(path);
                self.notice(format!("{message} Opened with Text Editor."));
                return false;
            }
        };
        if let Some(book) = self.notebooks.books.get_mut(&path) {
            if book.flight.is_some() {
                book.stop(&path, &self.extensions);
            }
            book.data = data;
            book.cache = Default::default();
            book.select(book.selected, book.editing);
        } else {
            self.notebooks.books.insert(path, Book::new(data));
        }
        true
    }
    pub(crate) fn poll_notebooks(&mut self, ctx: &Context) {
        if self.active_notebook() {
            self.ensure_notebook(self.current());
            if let Some(other) = self.second {
                self.ensure_notebook(if self.focus_right { self.active } else { other });
            }
        }
        if self.notebooks.books.is_empty() && self.notebooks.text.is_empty() {
            return;
        }
        let open = self
            .docs
            .iter()
            .enumerate()
            .filter(|(_, d)| d.listed || d.dirty())
            .filter_map(|(i, d)| key(d).map(|p| (p.to_owned(), i)))
            .collect::<HashMap<_, _>>();
        self.notebooks.text.retain(|p| open.contains_key(p));
        self.notebooks.books.retain(|path, book| {
            if open.contains_key(path) {
                return true;
            }
            book.close(path, &self.extensions);
            false
        });
        let focused = self.active_notebook().then(|| self.current());
        let paths = self.notebooks.books.keys().cloned().collect::<Vec<_>>();
        for path in paths {
            let ix = open[&path];
            if !self.ensure_notebook(ix) {
                continue;
            }
            let book = self.notebooks.books.get_mut(&path).unwrap();
            let doc = &mut self.docs[ix];
            let allowed = self.trusted && self.has_folder && doc.path.is_some();
            if !allowed {
                if book.session.is_some() || book.host.pid.is_some() || book.flight.is_some() {
                    book.close(&path, &self.extensions);
                }
                continue;
            }
            book.poll_kernel(doc, ctx);
            // Revalidate the canonical path on each new host or revision.
            // Avoid touching the filesystem on idle frames.
            if self.extensions.ready
                && (book.host.pid != self.extensions.completion_host()
                    || book.host.sent != Some(doc.b.revision))
                && !self.project.contains(&path)
            {
                book.close(&path, &self.extensions);
                continue;
            }
            host::sync(
                &path,
                book,
                focused == Some(ix),
                doc.dirty(),
                &self.extensions,
            );
        }
    }
    pub(crate) fn extension_notebook_event(&mut self, v: &Value) {
        if v["action"] == "saveRequest" {
            if let Some(k) = v["key"].as_u64() {
                let saved = self.notebook_request(v).is_some_and(|(path, i)| {
                    let book = &self.notebooks.books[&path];
                    let doc = &self.docs[i];
                    book.flight.is_none()
                        && !doc.b.read_only
                        && Some(doc.b.revision) == book.host.sent
                        && path.is_file()
                        && self.project.contains(&path)
                        && self.save_doc(i, false)
                });
                self.extensions
                    .send(json!({"op":"reply","key":k,"value":saved}));
            }
            return;
        }
        let Some((path, ix)) = self.notebook_request(v) else {
            return;
        };
        let Some(book) = self.notebooks.books.get_mut(&path) else {
            return;
        };
        match v["action"].as_str() {
            Some("controllers") => {
                book.host.receive(v);
                if let Some(Target::Controller(_, c)) = &book.target
                    && !book.host.controllers.iter().any(|entry| entry.key == c.key)
                {
                    book.stop(&path, &self.extensions);
                    book.target = None;
                }
            }
            Some("reveal") => {
                if let Some(sel) = v["selected"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n < book.data.cells.len())
                {
                    book.select(sel, false);
                    self.activate(ix);
                }
            }
            Some("cell" | "done") => {
                if let Err(e) = book.cell_event(v, &mut self.docs[ix], true) {
                    book.stop(&path, &self.extensions);
                    book.alert = Some(e);
                }
            }
            _ => {}
        }
    }
    fn notebook_request(&self, v: &Value) -> Option<(PathBuf, usize)> {
        if !self.trusted || !self.has_folder || !self.extensions.ready {
            return None;
        }
        let path = Path::new(v["path"].as_str()?);
        let book = self.notebooks.books.get(path)?;
        if !book.host.accepts(self.extensions.completion_host(), v) {
            return None;
        }
        let i = self
            .docs
            .iter()
            .position(|doc| doc.path.as_deref() == Some(path))?;
        Some((path.to_owned(), i))
    }
}
