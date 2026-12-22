//! File notifications never mutate a buffer in the worker. On the UI thread,
//! match each response to the exact disk generation it was requested for,
//! then check for local edits again. An in-flight save, reopen or Save As
//! therefore takes precedence over any older filesystem event.
#[path = "file_watch_disk.rs"]
mod disk;
#[cfg(test)]
#[path = "file_watch_tests.rs"]
mod tests;
#[path = "file_watch_worker.rs"]
mod worker;

use crate::{App, Doc, document::Encoding, intelligence};
pub(crate) use disk::{Disk, Raw};
use disk::{Loaded, Problem};
use eframe::egui::Context;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc::TryRecvError},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Revert {
    key: u64,
    revision: u64,
    bom: bool,
    crlf: bool,
    encoding: Encoding,
}
impl Revert {
    fn for_doc(d: &Doc) -> Option<Self> {
        Some(Self {
            key: d.disk.as_ref()?.key,
            revision: d.b.revision,
            bom: d.b.bom,
            crlf: d.b.crlf,
            encoding: d.encoding,
        })
    }
}

#[derive(Clone)]
struct Target {
    path: PathBuf,
    key: u64,
    canonical: Option<PathBuf>,
    digest: [u8; 32],
    recover: bool,
}

fn targets(app: &App) -> impl Iterator<Item = (&Path, &Disk, bool)> {
    app.docs.iter().filter_map(|doc| {
        if doc.binary.is_some() || doc.uri.is_some() || !doc.listed && !doc.dirty() {
            return None;
        }
        let disk = doc.disk.as_ref()?;
        let recover =
            disk.problem == Problem::Changed && !doc.content_dirty() && doc.view.ime.is_empty();
        Some((doc.path.as_deref()?, disk, recover))
    })
}

fn roots(app: &App) -> impl Iterator<Item = &Path> {
    app.project
        .folders()
        .iter()
        .filter(|_| app.trusted && app.has_folder)
        .map(|f| f.path.as_path())
}

#[derive(Default)]
struct Scope {
    roots: Vec<PathBuf>,
    files: Vec<Target>,
}
impl Scope {
    fn new(app: &App) -> Self {
        Self {
            roots: roots(app).map(Path::to_owned).collect(),
            files: targets(app)
                .map(|(path, disk, recover)| Target {
                    path: path.to_owned(),
                    key: disk.key,
                    digest: disk.digest,
                    canonical: disk.canonical.clone(),
                    recover,
                })
                .collect(),
        }
    }
    fn matches(&self, app: &App) -> bool {
        self.roots.iter().map(PathBuf::as_path).eq(roots(app))
            && self
                .files
                .iter()
                .map(|f| (f.path.as_path(), f.key, f.recover))
                .eq(targets(app).map(|(path, disk, recover)| (path, disk.key, recover)))
    }
}

enum Change {
    Verified(PathBuf),
    Loaded(Box<Loaded>),
    Missing(Option<PathBuf>),
    Failed(String),
}
enum Update {
    File(u64, PathBuf, Option<Revert>, Change),
    Workspace(bool),
}

#[derive(Default)]
pub(crate) struct Watch {
    worker: Option<worker::Worker>,
    scope: Arc<Scope>,
    refresh: bool,
    revert: Option<Revert>,
    focused: Option<bool>,
    tree: bool,
    git: bool,
    failed: bool,
}

impl Doc {
    pub(crate) fn file_suffix(&self) -> Option<&'static str> {
        match &self.disk.as_ref()?.problem {
            Problem::Clear => None,
            Problem::Changed => Some(" (changed on disk)"),
            Problem::Missing(None) => Some(" (deleted)"),
            Problem::Missing(Some(_)) => Some(" (moved)"),
            Problem::Failed(_) => Some(" (unavailable)"),
        }
    }
}

impl App {
    /// Request a byte-for-byte refresh, including equal-length changes whose
    /// timestamps were preserved by source control.
    pub(crate) fn refresh_external_files(&mut self) {
        self.files.refresh = true;
    }

    pub(crate) fn revert_file(&mut self, ctx: &Context) {
        let d = self.doc();
        let Some(action) = Revert::for_doc(d)
            .filter(|_| d.path.is_some() && d.binary.is_none() && d.uri.is_none())
        else {
            self.notice("Open a saved text file to revert it.");
            return;
        };
        if d.content_dirty() {
            let response = rfd::MessageDialog::new()
                .set_title("Revert File")
                .set_description(format!(
                    "Discard unsaved changes to {} and reload the file from disk?",
                    d.title
                ))
                .set_buttons(rfd::MessageButtons::OkCancel)
                .set_level(rfd::MessageLevel::Warning)
                .show();
            if response != rfd::MessageDialogResult::Ok {
                return;
            }
        }
        self.files.revert = Some(action);
        ctx.request_repaint();
    }

    pub(crate) fn poll_external_files(&mut self, ctx: &Context) {
        let focused = ctx.input(|i| i.focused);
        if self.files.focused.replace(focused) == Some(false) && focused {
            self.refresh_external_files();
        }
        let changed = !self.files.scope.matches(self);
        if changed || self.files.refresh || self.files.revert.is_some() {
            let scope = if changed {
                Arc::new(Scope::new(self))
            } else {
                self.files.scope.clone()
            };
            if scope.files.is_empty() && scope.roots.is_empty() {
                self.files = Watch::default();
                return;
            }
            if self.files.worker.is_none() && !self.files.failed {
                match worker::Worker::spawn(ctx) {
                    Ok(w) => self.files.worker = Some(w),
                    Err(error) => {
                        self.files.failed = true;
                        self.notice(format!("Could not watch files · {error}"));
                    }
                }
            }
            if let Some(worker) = &self.files.worker {
                match worker.configure(scope.clone(), self.files.refresh, self.files.revert) {
                    Ok(()) => {
                        self.files.scope = scope;
                        self.files.refresh = false;
                        self.files.revert = None;
                    }
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(32))
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.files.worker = None;
                        self.files.refresh = true;
                        ctx.request_repaint();
                    }
                }
            }
        }
        // Drain a bounded amount per frame. A worker never blocks input.
        for _ in 0..4 {
            let Some(worker) = &self.files.worker else {
                break;
            };
            match worker.rx.try_recv() {
                Ok(Update::File(key, path, revert, change)) => {
                    self.apply_file_change(ctx, key, &path, revert, change)
                }
                Ok(Update::Workspace(tree)) if self.trusted && self.has_folder => {
                    self.files.tree |= tree;
                    self.files.git = true;
                }
                Ok(Update::Workspace(_)) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.files.worker = None;
                    self.files.refresh = true;
                    ctx.request_repaint();
                    break;
                }
            }
        }
        if !self.trusted || !self.has_folder {
            self.files.tree = false;
            self.files.git = false;
        } else if self.files.tree && !self.project.indexing {
            self.files.tree = false;
            self.files.git = false;
            self.project.refresh();
        } else if self.files.git && !self.project.git_busy && !self.files.tree {
            self.files.git = false;
            self.project.refresh_git();
        }
    }

    fn set_problem(&mut self, ix: usize, issue: Problem) {
        let d = &mut self.docs[ix];
        let Some(disk) = &mut d.disk else {
            return;
        };
        if disk.problem == issue {
            return;
        }
        let msg = match &issue {
            Problem::Clear => None,
            Problem::Changed => Some(format!(
                "{} changed on disk. Your edits are intact. Compare with Saved or use Save As.",
                d.title
            )),
            Problem::Missing(Some(to)) => Some(format!(
                "{} moved to {}. This tab keeps the previous contents. Use Save As to keep a copy.",
                d.title,
                to.display()
            )),
            Problem::Missing(None) => Some(format!(
                "{} was deleted on disk. Use Save As to keep a copy.",
                d.title
            )),
            Problem::Failed(reason) => Some(format!("Could not reload {} · {reason}", d.title)),
        };
        disk.problem = issue;
        if let Some(msg) = msg {
            self.notice(msg);
        }
    }

    fn apply_file_change(
        &mut self,
        ctx: &Context,
        key: u64,
        path: &Path,
        revert: Option<Revert>,
        change: Change,
    ) {
        let Some(ix) = self.docs.iter().position(|d| {
            d.path.as_deref() == Some(path)
                && d.uri.is_none()
                && d.binary.is_none()
                && d.disk.as_ref().is_some_and(|s| s.key == key)
        }) else {
            return;
        };
        let d = &self.docs[ix];
        if revert.is_some() && revert != Revert::for_doc(d) {
            self.notice("The editor changed while reverting. Your newer edits are intact.");
            self.refresh_external_files();
            return;
        }
        match change {
            Change::Verified(canonical) => {
                let disk = self.docs[ix].disk.as_mut().unwrap();
                disk.canonical = Some(canonical);
                disk.problem = Problem::Clear;
            }
            Change::Missing(moved) => self.set_problem(ix, Problem::Missing(moved)),
            Change::Failed(message) => self.set_problem(ix, Problem::Failed(message)),
            Change::Loaded(_)
                if revert.is_none() && (d.content_dirty() || !d.view.ime.is_empty()) =>
            {
                self.set_problem(ix, Problem::Changed);
            }
            Change::Loaded(loaded) => {
                self.notebook_will_reload(ix);
                let d = &mut self.docs[ix];
                d.b.reload_saved(loaded.buffer);
                d.encoding = loaded.encoding;
                d.accept_disk(loaded.disk);
                d.syntax = Default::default();
                d.navigation = Default::default();
                d.decorations.clear();
                d.decoration_revision = d.b.revision;
                d.view.external_reload();
                d.in_group(!d.group.right, |other| other.view.external_reload());
                self.sync_external_reload(ctx, ix, path);
                if revert.is_some() {
                    self.notice(format!("Reverted {}", self.docs[ix].title));
                }
                ctx.request_repaint();
            }
        }
    }

    fn sync_external_reload(&mut self, ctx: &Context, ix: usize, path: &Path) {
        let active = ix == self.current();
        self.language.diags.remove(path);
        let synced = self.language.synced.remove(path).is_some();
        if self
            .language
            .format_request
            .as_ref()
            .is_some_and(|(p, _)| p == path)
        {
            self.language.format_request = None;
        }
        if active {
            self.outline_source = None;
            self.find.source = None;
            self.suggest = Default::default();
            self.snippet = None;
            self.language.pending = None;
            self.language.requested = None;
            self.language.waiting = None;
            self.language.semantic = None;
            self.language.hover = None;
            self.language.dismiss_hints();
            self.language.inline.clear();
            self.review = None;
        }
        let notebook = self.notebook_enabled(ix);
        if synced {
            let d = &self.docs[ix];
            if let Some(client) = &mut self.language.client {
                if !notebook
                    && d.b.rope.len_bytes() <= 2 * 1024 * 1024
                    && intelligence::matches(client, &self.language.ext, &d.ext)
                {
                    client.sync(path, &d.service_language(), &d.b.text());
                    self.language.synced.insert(path.to_owned(), d.b.revision);
                } else {
                    client.close(path);
                }
            }
        } else if active && !notebook {
            self.sync_language(ctx, true);
        }
        self.sync_extensions();
    }
}
