//! Coordinate native language requests with the exact editor state they came from.
use super::*;
use lsp::{EditAction, Provider, ProviderRequest, ProviderResult, Target, providers::Refactor};
#[path = "extension_locations.rs"]
mod locations;
#[path = "provider_ui.rs"]
mod ui;

struct Origin {
    path: PathBuf,
    ix: usize,
    version: u64,
    anchor: usize,
    head: usize,
    id: u64,
    action: Action,
}
impl Origin {
    fn valid(&self, app: &App) -> bool {
        let d = app.doc();
        app.current() == self.ix
            && d.path.as_ref() == Some(&self.path)
            && d.b.revision == self.version
            && d.b.primary().anchor == self.anchor
            && d.b.primary().head == self.head
            && !app.welcome
            && app.multiple.is_none()
            && app.extensions.selected.is_none()
    }
}
enum Mode {
    Rename,
    Locations(Vec<Target>),
    Fixes(Vec<EditAction>),
    MoveTo(Refactor),
    Preview(EditAction),
}
#[derive(Default)]
pub(super) struct State {
    pub(super) serial: u64,
    pub(super) indent_mode: Option<bool>,
    origin: Option<Origin>,
    mode: Option<Mode>,
    preview_requested: bool,
    resolve: Option<Refactor>,
    preview: Option<ui::Preview>,
    peek: Option<ui::Peek>,
    query: String,
    index: usize,
    focus: bool,
    started: Option<Instant>,
    extension_locations: Option<locations::Pending>,
}
impl State {
    #[cfg(feature = "visual-tests")]
    pub(super) fn peek_ready(&self) -> bool {
        self.peek.as_ref().is_some_and(ui::Peek::ready)
    }

    pub fn modal(&self) -> bool {
        self.mode.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.modal() || self.started.is_some()
    }
    pub(super) fn peek_height(&self, ix: usize, area: f32, line: f32) -> f32 {
        if self.peek.is_some() && self.origin.as_ref().is_some_and(|o| o.ix == ix) {
            ((area * 0.44 / line).round().clamp(4., 18.) * line).min((area - 2. * line).max(0.))
        } else {
            0.
        }
    }
    fn close(&mut self) {
        self.mode = None;
        self.preview = None;
        self.peek = None;
    }
    fn open(&mut self, mode: Mode, query: String) {
        self.close();
        self.query = query;
        self.index = 0;
        self.mode = Some(mode);
        self.focus = true;
        self.started = None;
    }
}
fn operation(action: Action) -> Option<&'static str> {
    use Action::*;
    Some(match action {
        Declaration => "declaration",
        TypeDefinition => "typeDefinition",
        Implementations => "implementation",
        References => "references",
        ProviderSymbols => "symbols",
        Rename => "rename",
        QuickFix => "codeActions",
        FormatSelection => "formatSelection",
        _ => return None,
    })
}
impl App {
    pub(super) fn provider_command(&mut self, ctx: &Context, action: Action) {
        self.start_provider(ctx, action, None);
    }

    pub(super) fn lens_references(&mut self, ctx: &Context, at: usize, params: serde_json::Value) {
        let d = self.doc();
        let Some(path) = d.path.as_deref() else {
            return;
        };
        if !self.trusted_file() || self.language.synced.get(path) != Some(&d.b.revision) {
            return;
        }
        self.doc_mut().b.set_cursor(at, false);
        self.start_provider(ctx, Action::References, Some(params));
    }

    fn start_provider(
        &mut self,
        ctx: &Context,
        action: Action,
        locations: Option<serde_json::Value>,
    ) {
        if self.welcome || self.multiple.is_some() {
            self.notice("Open a document to use language features.");
            return;
        }
        let doc = self.doc();
        if doc.path.is_none()
            || !self.language.supports(&doc.ext)
            || doc.b.rope.len_bytes() > 2 * 1024 * 1024
        {
            self.provider_fallback(ctx, action, None);
            return;
        }
        self.provider_origin(action);
        if action == Action::Rename {
            let d = self.doc();
            let query = d.b.rope.slice(language_ui::symbol(d)).to_string();
            self.provider.open(Mode::Rename, query);
        } else {
            self.send_provider(ctx, None, locations);
        }
    }

    fn provider_origin(&mut self, action: Action) {
        self.provider.close();
        self.provider.preview_requested = false;
        self.provider.resolve = None;
        self.provider.serial = self.provider.serial.wrapping_add(1);
        let doc = self.doc();
        let cursor = doc.b.primary();
        self.provider.origin = Some(Origin {
            path: doc.path.clone().unwrap(),
            ix: self.current(),
            version: doc.b.revision,
            anchor: cursor.anchor,
            head: cursor.head,
            id: self.provider.serial,
            action,
        });
    }
    fn provider_fallback(&mut self, ctx: &Context, action: Action, error: Option<String>) {
        if let Some(op) = operation(action)
            && self.extension_provider(op, self.doc().b.primary().head)
        {
            return;
        }
        if action == Action::ProviderSymbols {
            self.action(ctx, Action::Symbol);
        } else if let Some(error) = error {
            self.notice(error);
        } else if !self.trusted {
            self.trust_dialog = true;
        } else {
            self.notice("This command needs a matching language tool or extension.");
        }
    }
    fn send_provider(
        &mut self,
        ctx: &Context,
        new_name: Option<String>,
        locations: Option<serde_json::Value>,
    ) {
        use Action::*;
        self.sync_language(ctx, true);
        let Some(origin) = self.provider.origin.as_ref().filter(|o| o.valid(self)) else {
            return;
        };
        let b = &self.doc().b;
        let kind = match origin.action {
            Declaration => Provider::Declaration,
            TypeDefinition => Provider::TypeDefinition,
            Implementations => Provider::Implementation,
            References => Provider::References,
            ProviderSymbols => Provider::DocumentSymbols,
            Rename => Provider::Rename(new_name.unwrap_or_default()),
            QuickFix => self
                .provider
                .resolve
                .clone()
                .map(Provider::ResolveRefactor)
                .unwrap_or(Provider::QuickFix),
            FormatSelection => Provider::FormatSelection {
                tab: b.tab_size,
                spaces: b.spaces,
            },
            _ => return,
        };
        let cursor = b.primary();
        let (start, end) = if matches!(origin.action, QuickFix | FormatSelection) {
            (cursor.start(), cursor.end())
        } else {
            (cursor.head, cursor.head)
        };
        let (line, column) = b.row_col(start);
        let (end_line, end_column) = b.row_col(end);
        let req = ProviderRequest {
            id: origin.id,
            kind,
            line,
            column,
            end_line,
            end_column,
            trusted: self.trusted_file(),
        };
        if let Some(client) = &mut self.language.client {
            if let Some(params) = locations {
                let (intelligence::Client::Protocol(server)
                | intelligence::Client::Web(server)
                | intelligence::Client::Luau(server)) = client
                else {
                    return;
                };
                server.lens_references(&origin.path, req, params);
            } else {
                client.provider(&origin.path, req);
            }
            self.provider.started = Some(Instant::now());
            ctx.request_repaint_after(Duration::from_secs(12));
        } else {
            self.notice("Language service stopped.");
        }
    }
    pub(super) fn provider_response(&mut self, path: PathBuf, id: u64, result: ProviderResult) {
        if let Some(ix) = self.docs.iter().position(|d| d.navigation.pending(id)) {
            let doc = &mut self.docs[ix];
            doc.navigation
                .answer(id, &path, doc.path.as_deref(), doc.b.revision, result);
            return;
        }
        let Some(origin) = self.provider.origin.as_ref() else {
            return;
        };
        if id != origin.id || path != origin.path || !origin.valid(self) {
            return;
        }
        self.provider.started = None;
        match result {
            ProviderResult::Locations(mut results) => {
                if results.is_empty() {
                    self.notice("No matching symbols found.");
                } else if results.len() == 1
                    && !matches!(origin.action, Action::ProviderSymbols | Action::References)
                {
                    self.go_to_target(&results.remove(0));
                } else if origin.action == Action::ProviderSymbols {
                    self.provider.open(Mode::Locations(results), String::new());
                } else {
                    let action = origin.action;
                    let row = self.doc().b.row_col(origin.head).0;
                    let index = results
                        .iter()
                        .position(|t| t.path == path && t.line == row)
                        .unwrap_or(0);
                    self.provider.open(Mode::Locations(results), String::new());
                    self.provider.index = index;
                    self.provider.peek = Some(ui::Peek::new(action));
                    self.doc_mut().view.reveal_range(row, row, 1);
                }
            }
            ProviderResult::Actions(mut results) => {
                if results.is_empty() {
                    self.notice("No edits are available here.");
                } else if results.len() == 1
                    && (origin.action != Action::QuickFix || self.provider.resolve.is_some())
                {
                    let action = results.remove(0);
                    if self.provider.preview_requested || action.files.iter().any(|f| f.create) {
                        self.provider.open(Mode::Preview(action), String::new());
                    } else {
                        self.apply_provider_edits(action);
                    }
                } else {
                    self.provider.open(Mode::Fixes(results), String::new());
                }
            }
            ProviderResult::Error(error) => {
                if let Some(op) = operation(origin.action)
                    && self.extension_provider(op, self.doc().b.primary().head)
                {
                    return;
                }
                self.notice(error);
            }
        }
    }
    fn go_to_target(&mut self, target: &Target) {
        if target.path != self.doc().path.clone().unwrap_or_default()
            && !self
                .docs
                .iter()
                .any(|d| d.path.as_ref() == Some(&target.path))
            && (!self.trusted_file() || !contained(&self.project, &target.path))
        {
            self.notice("The target is outside the trusted workspace.");
            return;
        }
        self.remember();
        self.open(target.path.clone());
        if self.doc().path.as_deref() == Some(target.path.as_path()) {
            self.doc_mut().go(target.line, target.column);
            if target.line == target.end_line && target.end_column > target.column {
                let b = &mut self.doc_mut().b;
                b.set_cursor(
                    b.pos(target.line.min(b.lines() - 1), target.end_column),
                    true,
                );
            }
        }
    }
    fn apply_provider_edits(&mut self, action: EditAction) {
        if let Err(message) = self.stage_edits(action) {
            self.notice(message);
        }
    }
    fn stage_edits(&mut self, action: EditAction) -> Result<(), String> {
        if action.files.is_empty() || action.files.len() > 256 {
            return Err("Invalid workspace edit size.".into());
        }
        let mut budget = 32 * 1024 * 1024usize;
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        for f in action.files {
            let f: lsp::FileEdit = f;
            budget = budget
                .checked_sub(f.before.len().saturating_add(f.after.len()))
                .ok_or("Edit exceeds the workspace limit.")?;
            let ix = self
                .docs
                .iter()
                .position(|d| d.path.as_deref() == Some(f.path.as_path()));
            if ix != Some(self.current())
                && (!self.trusted_file() || !self.project.contains(&f.path))
            {
                return Err("Workspace edits must stay inside the trusted folder.".into());
            }
            if f.before.len() > 2 * 1024 * 1024
                || f.after.len() > 2 * 1024 * 1024
                || f.after.contains('\0')
            {
                return Err("Invalid or conflicting language service edits.".into());
            }
            let mut fresh = None;
            let key = if f.create {
                if ix.is_some()
                    || !f.before.is_empty()
                    || !f
                        .path
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    return Err("New file already exists or is inaccessible.".into());
                }
                let parent = f.path.parent().ok_or("Missing destination folder.")?;
                let leaf = f.path.file_name().ok_or("Missing destination name.")?;
                let mut d = Doc::new(name(&f.path), "", None);
                d.path = Some(f.path.clone());
                fresh = Some(d);
                parent.canonicalize().map_err(|e| e.to_string())?.join(leaf)
            } else {
                f.path.canonicalize().map_err(|e| e.to_string())?
            };
            if !seen.insert(key) {
                return Err("Conflicting changes to one file.".into());
            }
            let d = if let Some(ix) = ix {
                &self.docs[ix]
            } else {
                if fresh.is_none() {
                    fresh = Some(Doc::open(&f.path).map_err(|e| e.to_string())?);
                }
                fresh.as_ref().unwrap()
            };
            if d.b.read_only || d.b.rope != f.before.as_str() {
                return Err(format!(
                    "{} changed before the operation finished. Run it again.",
                    d.title
                ));
            }
            if f.before != f.after {
                pending.push((ix, fresh, f.after));
            }
        }
        let count = pending.len();
        static BATCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = BATCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        for (ix, doc, text) in pending {
            let ix = ix.unwrap_or_else(|| {
                self.docs.push(doc.unwrap());
                self.docs.len() - 1
            });
            let d = &mut self.docs[ix];
            let (row, col) = d.b.row_col(d.b.primary().head);
            d.b.replace_range(0, d.b.len(), &text);
            if count > 1 {
                d.b.tag_batch(buffer::Batch { id, count });
            }
            d.go(row, col);
            d.listed = true;
        }
        self.snippet = None;
        self.suggest = Default::default();
        self.notice(format!("{} · {count} changed files", action.title));
        Ok(())
    }
    /// Undo or redo a provider's cross-document transaction together only
    /// while every affected buffer is still at that exact history edge.
    pub(super) fn provider_history(&mut self, redo: bool) -> bool {
        let Some(batch) = self.doc().b.pending_batch(redo) else {
            return false;
        };
        let indices: Vec<_> = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| (d.b.pending_batch(redo) == Some(batch)).then_some(i))
            .collect();
        if indices.len() != batch.count {
            return false;
        }
        for ix in indices {
            let d = &mut self.docs[ix];
            if redo {
                d.b.redo();
            } else {
                d.b.undo();
            }
            d.view.reveal = true;
        }
        self.snippet = None;
        self.multiple = None;
        self.suggest = Default::default();
        true
    }

    fn resolve_provider(&mut self, ctx: &Context, refactor: Refactor) {
        self.provider.serial = self.provider.serial.wrapping_add(1);
        if let Some(origin) = &mut self.provider.origin {
            origin.id = self.provider.serial;
        }
        self.provider.resolve = Some(refactor);
        self.provider.preview_requested = true;
        self.send_provider(ctx, None, None);
    }

    pub(super) fn provider_picker(&mut self, ctx: &Context) {
        self.poll_extension_locations(ctx);
        if self
            .provider
            .started
            .is_some_and(|t| t.elapsed() > Duration::from_secs(12))
        {
            self.provider.started = None;
            self.provider.origin = None;
            self.notice("Language service took too long to respond.");
        }
        if self.provider.mode.is_none() {
            return;
        }
        if !self.provider.origin.as_ref().is_some_and(|o| o.valid(self)) {
            self.provider.close();
            clear_focus(ctx);
            return;
        }
        let mut state = std::mem::take(&mut self.provider);
        let event = ui::show(ctx, self, &mut state);
        self.provider = state;
        match event {
            ui::Choice::Stay => return,
            ui::Choice::Cancel => {
                self.provider.close();
                clear_focus(ctx);
            }
            ui::Choice::Accept(index, preview) => {
                let Some(mode) = self.provider.mode.take() else {
                    return;
                };
                self.provider.close();
                self.provider.preview_requested = preview;
                clear_focus(ctx);
                match mode {
                    Mode::Rename => {
                        self.send_provider(ctx, Some(self.provider.query.trim().to_owned()), None)
                    }
                    Mode::Locations(targets) => {
                        if let Some(target) = targets.get(index) {
                            self.go_to_target(target);
                        }
                    }
                    Mode::Fixes(mut actions) => {
                        if index >= actions.len() {
                            return;
                        }
                        let action = actions.remove(index);
                        if let Some(refactor) = action.refactor {
                            if refactor.command == "Move to file" {
                                self.provider.open(Mode::MoveTo(refactor), String::new());
                            } else {
                                self.resolve_provider(ctx, refactor);
                            }
                        } else if preview {
                            self.provider.open(Mode::Preview(action), String::new());
                        } else {
                            self.apply_provider_edits(action);
                        }
                    }
                    Mode::MoveTo(mut refactor) => {
                        let Some(path) = self
                            .project
                            .files
                            .get(index)
                            .filter(|p| contained(&self.project, p))
                        else {
                            self.notice("Choose a file inside the current workspace.");
                            return;
                        };
                        refactor.target = Some(path.clone());
                        self.resolve_provider(ctx, refactor);
                    }
                    Mode::Preview(action) => self.apply_provider_edits(action),
                }
            }
        }
        ctx.request_repaint();
    }
}
fn contained(project: &Project, target: &Path) -> bool {
    target.is_absolute() && target.is_file() && project.contains(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::FileEdit;

    fn proposal(a: &Path, b: &Path) -> EditAction {
        EditAction {
            title: "Rename symbol".into(),
            refactor: None,
            files: [a, b]
                .into_iter()
                .map(|p| FileEdit {
                    path: p.to_owned(),
                    create: false,
                    before: "old".into(),
                    after: "new".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn preflight_rejects_stale_or_existing_targets_before_any_buffer_changes() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.ts");
        let b = dir.path().join("b.ts");
        std::fs::write(&a, "old").unwrap();
        std::fs::write(&b, "someone else").unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![a.clone()], None);
        app.trusted = true;
        let baseline = app.docs.len();
        let action = proposal(&a, &b);
        assert!(app.stage_edits(action.clone()).is_err());
        let mut proposed = action;
        proposed.files[1].create = true;
        proposed.files[1].before.clear();
        assert!(app.stage_edits(proposed).is_err());
        assert_eq!(app.docs.len(), baseline);
        assert_eq!(app.doc().b.text(), "old");
        assert!(!app.doc().dirty());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "someone else");
    }

    #[test]
    fn undo_redo_group_joins_only_unchanged_history_edges() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.ts");
        let b = dir.path().join("b.ts");
        std::fs::write(&a, "old").unwrap();
        std::fs::write(&b, "old").unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![a.clone()], None);
        app.trusted = true;
        app.stage_edits(proposal(&a, &b)).unwrap();
        let second = app
            .docs
            .iter()
            .position(|d| d.path.as_deref() == Some(&b))
            .unwrap();
        assert_eq!(app.doc().b.text(), "new");
        assert_eq!(app.docs[second].b.text(), "new");
        app.action(&ctx, Action::Undo);
        assert_eq!(app.doc().b.text(), "old");
        assert_eq!(app.docs[second].b.text(), "old");
        app.action(&ctx, Action::Redo);
        assert_eq!(app.doc().b.text(), "new");
        assert_eq!(app.docs[second].b.text(), "new");
        // A later edit to B must never be rolled back by undo in A.
        app.docs[second].b.replace_range(0, 3, "user text");
        app.action(&ctx, Action::Undo);
        assert_eq!(app.doc().b.text(), "old");
        assert_eq!(app.docs[second].b.text(), "user text");
        app.action(&ctx, Action::Redo);
        assert_eq!(app.doc().b.text(), "new");
        assert_eq!(app.docs[second].b.text(), "user text");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "old");
    }
}
