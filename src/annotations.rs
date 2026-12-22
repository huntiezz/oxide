//! Viewport-scoped inlay hints and code lenses. Provider offsets are decoded
//! once against an immutable snapshot. The base buffer never contains labels.
use crate::{Action, App, Doc, intelligence, lsp::completion};
use eframe::egui::Context;
use ropey::Rope;
use serde_json::{Value, json};
use std::{
    ops::Range,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
#[path = "annotation_settings.rs"]
mod settings;
pub(crate) use settings::{Settings, TsHints, TsLenses};
#[path = "annotation_providers.rs"]
mod providers;
pub(crate) use providers::*;

const MAX_LENSES: usize = 512;
const MAX_HINTS: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Hints(TsHints),
    Lenses(TsLenses),
}
impl Kind {
    fn op(self) -> &'static str {
        match self {
            Self::Hints(_) => "inlayHints",
            Self::Lenses(_) => "codeLenses",
        }
    }
    // Inlay hints arrive in a single ranged response. Lazy lenses may each
    // require a separate request, so keep the prefetch small on both sides.
    fn padding(self) -> (usize, usize) {
        match self {
            Self::Hints(_) => (24, 32),
            Self::Lenses(_) => (4, 6),
        }
    }
    fn enabled(self) -> bool {
        match self {
            Self::Hints(options) => options.active(),
            Self::Lenses(options) => options.active(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Request {
    pub ticket: u64,
    pub kind: Kind,
    pub revision: u64,
    pub first: usize,
    pub last: usize,
    pub offset: usize,
    pub end: usize,
    end_col: usize,
    native: bool,
    host: Option<u32>,
}
impl Request {
    pub(crate) fn new(
        kind: Kind,
        doc: &Doc,
        visible: Range<usize>,
        native: bool,
        host: Option<u32>,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let b = &doc.b;
        // The layout cache can still describe the previous revision when a
        // change removes most of the document before the next layout pass.
        let (before, after) = kind.padding();
        let first = visible.start.min(b.lines() - 1).saturating_sub(before);
        let last = visible
            .end
            .saturating_add(after)
            .clamp(first + 1, (first + 400).min(b.lines()))
            - 1;
        let at = b.rope.line_to_char(last);
        let end = at + b.rope.line(last).len_chars() - usize::from(last + 1 < b.lines());
        let offset = b.rope.char_to_utf16_cu(b.rope.line_to_char(first));
        let end = b.rope.char_to_utf16_cu(end);
        Self {
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            kind,
            revision: b.revision,
            first,
            last,
            offset,
            end,
            end_col: end - b.rope.char_to_utf16_cu(at),
            native,
            host,
        }
    }
    fn covers(
        self,
        doc: &Doc,
        visible: &Range<usize>,
        kind: Kind,
        native: bool,
        host: Option<u32>,
    ) -> bool {
        self.kind == kind
            && self.revision == doc.b.revision
            && self.native == native
            && self.host == host
            && self.first <= visible.start
            && (self.last + 1 >= visible.end.min(doc.b.lines())
                || (self.first == visible.start.saturating_sub(kind.padding().0)
                    && self.last + 1 == self.first + 400))
    }
    pub fn contains(self, row: usize) -> bool {
        (self.first..=self.last).contains(&row)
    }
    pub fn lsp_range(self) -> Value {
        json!({"start":{"line":self.first,"character":0},"end":{"line":self.last,"character":self.end_col}})
    }
    pub fn event(self) -> Value {
        json!({"op":self.kind.op(),"offset":self.offset,"end":self.end,"ticket":self.ticket})
    }
}

#[derive(Clone, Debug)]
pub struct Hint {
    pub row: usize,
    pub at: usize,
    pub text: String,
    pub tooltip: String,
    pub kind: usize,
    pub left: bool,
    pub right: bool,
    pub edits: Vec<(Range<usize>, String)>,
}
#[derive(Clone, Debug)]
pub enum Command {
    Extension(u32, u64),
    References,
    Implementations,
    Server(Value),
}
#[derive(Clone, Debug)]
pub struct Lens {
    pub row: usize,
    pub at: usize,
    pub title: String,
    pub tooltip: String,
    pub command: Option<Command>,
}
#[derive(Debug)]
pub enum Data {
    Hints(Vec<Hint>),
    Lenses(Vec<Lens>),
}
#[derive(Clone, Debug)]
pub enum Click {
    Hint(usize),
    Lens(usize),
}
#[derive(Clone, Default)]
pub struct Layers {
    pub settings: Settings,
    pub hints: Option<Arc<Vec<Hint>>>,
    pub lenses: Option<Arc<Vec<Lens>>>,
    pub key: u64,
    pub ghost: Option<Arc<crate::inline::Ghost>>,
}
impl Layers {
    pub fn ghost_for(&self, range: &Range<usize>) -> Option<&crate::inline::Ghost> {
        self.ghost
            .as_deref()
            .filter(|g| range.start <= g.head && g.head <= range.end)
    }
    pub fn hints_for(&self, range: Range<usize>) -> (usize, &[Hint]) {
        let Some(items) = &self.hints else {
            return (0, &[]);
        };
        let start = items.partition_point(|h| h.at < range.start);
        let end = items.partition_point(|h| h.at <= range.end);
        (start, &items[start..end])
    }
    pub fn lenses(&self) -> &[Lens] {
        self.lenses.as_deref().map_or(&[], Vec::as_slice)
    }
}

struct Slot<T> {
    pending: Option<Request>,
    data: Option<Arc<Vec<T>>>,
    version: u64,
    generation: u64,
    settled: bool,
    host_won: bool,
}
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            pending: None,
            data: None,
            version: 0,
            generation: 0,
            settled: false,
            host_won: false,
        }
    }
}
impl<T> Slot<T> {
    fn start(&mut self, request: Request) {
        self.host_won = false;
        self.settled = false;
        self.pending = Some(request);
    }
    fn receive(&mut self, request: Request, items: Vec<T>, extension: bool) {
        if self.pending != Some(request)
            || self.host_won
            || extension && items.is_empty() && request.native
        {
            return;
        }
        self.generation = generation();
        self.host_won = extension;
        self.settled = true;
        self.version = request.revision;
        self.data = (!items.is_empty()).then(|| Arc::new(items));
    }
    fn current(&self, revision: u64) -> Option<Arc<Vec<T>>> {
        self.data
            .as_ref()
            .filter(|_| self.version == revision)
            .cloned()
    }
}
fn generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn remap(
    row: &mut usize,
    at: &mut usize,
    changes: &[crate::buffer::LineChange],
    keep_row: bool,
) -> bool {
    for change in changes {
        if *row < change.first {
            continue;
        }
        if *row <= change.before {
            if keep_row && change.before == change.after {
                continue;
            }
            return false;
        }
        let Some(next) = at.checked_add_signed(change.char_delta) else {
            return false;
        };
        *row = *row - change.before + change.after;
        *at = next;
    }
    true
}

impl<T: Clone> Slot<T> {
    fn rebase(
        &mut self,
        b: &crate::buffer::Buffer,
        mut update: impl FnMut(&mut T, &[crate::buffer::LineChange]) -> bool,
    ) {
        if self.version == b.revision || self.data.is_none() {
            return;
        }
        let Some(changes) = b.changes_since(self.version) else {
            self.data = None;
            return;
        };
        let changes: Vec<_> = changes.collect();
        let data = self.data.as_mut().unwrap();
        Arc::make_mut(data).retain_mut(|item| update(item, &changes));
        if data.is_empty() {
            self.data = None;
        }
        self.generation = generation();
        self.version = b.revision;
    }
}

/// Only the foreground view sends queries. LSP, tsserver and the extension
/// host may cancel an outstanding query when a different tab becomes active.
/// Give each service and each split view its own identity without storing paths.
#[derive(Default)]
pub struct Focus {
    service: u64,
    active: u64,
}
impl Focus {
    fn activate(&mut self, state: &mut State) {
        if self.service == 0 {
            self.service = generation();
        }
        if state.service != self.service {
            state.service = self.service;
            state.identity = generation();
            state.hints = Slot::default();
            state.lenses = Slot::default();
        }
        if self.active != state.identity {
            self.active = state.identity;
            if !state.hints.settled {
                state.hints.pending = None;
            }
            // The extension host keeps command keys only for its most recent
            // result set. Refresh them even when the displayed labels remain
            // valid, so returning to a tab cannot execute an expired key.
            if !state.lenses.settled || state.lenses.host_won {
                state.lenses.pending = None;
                state.lenses.settled = false;
            }
        }
    }
}

#[derive(Default)]
pub struct State {
    service: u64,
    identity: u64,
    lens_viewport: Option<(Range<usize>, f64)>,
    hints: Slot<Hint>,
    lenses: Slot<Lens>,
    settings: Settings,
    pub click: Option<Click>,
    pub ghost: Option<Arc<crate::inline::Ghost>>,
}
impl State {
    pub fn configure(&mut self, settings: Settings) {
        if self.settings != settings {
            self.hints.generation = generation();
            self.settings = settings;
        }
    }
    /// Keep decoration positions stable while waiting for the next provider
    /// pass. Stale ranges are display-only: commands and text edits cannot
    /// be replayed against the rebased buffer.
    pub fn rebase(&mut self, b: &crate::buffer::Buffer) {
        self.hints.rebase(b, |hint, changes| {
            hint.edits.clear();
            remap(&mut hint.row, &mut hint.at, changes, false)
        });
        self.lenses.rebase(b, |lens, changes| {
            lens.command = None;
            if !remap(&mut lens.row, &mut lens.at, changes, true) || lens.row >= b.lines() {
                return false;
            }
            lens.at = b.rope.line_to_char(lens.row);
            true
        });
    }
    pub fn layers(&self, revision: u64, pressed: bool) -> Layers {
        let settings = self.settings;
        let hints = if settings.inlay.enabled(pressed) {
            self.hints.current(revision)
        } else {
            None
        };
        let key = if hints.is_some() {
            self.hints.generation
        } else {
            0
        };
        Layers {
            settings,
            ghost: self.ghost.clone(),
            key,
            hints,
            lenses: if settings.lenses {
                self.lenses.current(revision)
            } else {
                None
            },
        }
    }
    fn pending(&self, kind: Kind) -> Option<Request> {
        match kind {
            Kind::Hints(_) => self.hints.pending,
            Kind::Lenses(_) => self.lenses.pending,
        }
    }
    fn deactivate(&mut self, kind: Kind) {
        match kind {
            Kind::Hints(_) => self.hints = Slot::default(),
            Kind::Lenses(_) => self.lenses = Slot::default(),
        }
    }
    fn wait_for_scroll(&mut self, rows: &Range<usize>, now: f64) -> f64 {
        // Smooth wheel scrolling can produce a new range on each frame. Query
        // once after the viewport settles instead of resolving every candidate
        // on the intervening pages.
        const WAIT: f64 = 0.12;
        if let Some((old, due)) = &self.lens_viewport
            && old == rows
        {
            return (due - now).clamp(0., WAIT);
        }
        self.lens_viewport = Some((rows.clone(), now + WAIT));
        WAIT
    }
    fn start(&mut self, request: Request) {
        if matches!(request.kind, Kind::Lenses(_)) {
            self.lens_viewport = None;
        }
        match request.kind {
            Kind::Hints(_) => self.hints.start(request),
            Kind::Lenses(_) => self.lenses.start(request),
        }
    }
    fn receive(&mut self, request: Request, data: Data, extension: bool) {
        match data {
            Data::Hints(items) => self.hints.receive(request, items, extension),
            Data::Lenses(items) => self.lenses.receive(request, items, extension),
        }
    }
}

impl App {
    pub(crate) fn annotation_command(&mut self, ctx: &Context, action: Action) {
        use Action::*;
        let js = matches!(self.doc().ext.as_str(), "js" | "jsx" | "mjs" | "cjs");
        let p = &mut self.prefs.annotations;
        match action {
            ToggleHints => {
                p.inlay = if p.inlay.enabled(false) {
                    settings::Display::Off
                } else {
                    settings::Display::On
                }
            }
            ToggleLenses => p.lenses = !p.lenses,
            ToggleTypeHints => {
                let opts = if js { &mut p.js_hints } else { &mut p.ts_hints };
                *opts = if opts.active() {
                    TsHints::default()
                } else {
                    TsHints::preset()
                };
                if opts.active() {
                    p.inlay = settings::Display::On;
                }
            }
            ToggleReferenceLenses | ToggleImplementationLenses => {
                let opts = if js {
                    &mut p.js_lenses
                } else {
                    &mut p.ts_lenses
                };
                if action == ToggleReferenceLenses {
                    opts.references = !opts.references
                } else {
                    opts.implementations = !opts.implementations
                }
                if opts.active() {
                    p.lenses = true;
                }
            }
            _ => return,
        }
        for d in &mut self.docs {
            d.view.annotations = State::default();
        }
        self.query_annotations(ctx);
        ctx.request_repaint();
    }

    pub(crate) fn query_annotations(&mut self, ctx: &Context) {
        if self.welcome
            || self.multiple.is_some()
            || self.review.is_some()
            || self.extensions.selected.is_some()
        {
            self.language.annotation_focus.active = 0;
            return;
        }
        let ix = self.current();
        self.language
            .annotation_focus
            .activate(&mut self.docs[ix].view.annotations);
        let settings = self.prefs.annotations;
        let (hints, lenses) = settings.language(&self.doc().ext);
        for kind in [Kind::Hints(hints), Kind::Lenses(lenses)] {
            let enabled = match kind {
                Kind::Hints(_) => settings.inlay != settings::Display::Off,
                Kind::Lenses(_) => settings.lenses,
            };
            let doc = self.doc();
            let Some(path) = doc.host_path() else { return };
            let ts = matches!(
                self.language.client,
                Some(intelligence::Client::TypeScript(_))
            );
            let native = (!ts || kind.enabled())
                && self.language.supports(&doc.ext)
                && self.language.synced.get(path) == Some(&doc.b.revision);
            let host = self.extensions.completion_host().filter(|_| self.trusted);
            let pending = doc.view.annotations.pending(kind);
            if !enabled || doc.b.rope.len_bytes() > 2 * 1024 * 1024 || !native && host.is_none() {
                if pending.is_some() {
                    self.doc_mut().view.annotations.deactivate(kind);
                }
                continue;
            }
            let visible = doc
                .view
                .semantic_rows(doc.b.rope.char_to_line(doc.b.primary().head));
            if pending.is_some_and(|r| r.covers(doc, &visible, kind, native, host)) {
                continue;
            }
            // Resolving lenses can launch several requests. Keep both that
            // work and transient labels away from the hot key-to-paint path.
            let now = ctx.input(|i| i.time);
            let elapsed = now - doc.view.input_time;
            if matches!(kind, Kind::Lenses(_))
                && pending.is_some_and(|p| p.revision == doc.b.revision)
            {
                let wait = self
                    .doc_mut()
                    .view
                    .annotations
                    .wait_for_scroll(&visible, now);
                if wait > 0. {
                    ctx.request_repaint_after(Duration::from_secs_f64(wait));
                    continue;
                }
            }
            let delay = if matches!(kind, Kind::Hints(_)) {
                0.22
            } else {
                0.4
            };
            if elapsed < delay {
                ctx.request_repaint_after(Duration::from_secs_f64(
                    (delay - elapsed).clamp(0.001, delay),
                ));
                continue;
            }
            let doc = self.doc();
            let request = Request::new(kind, doc, visible, native, host);
            let Some(path) = doc.host_path().map(Path::to_owned) else {
                continue;
            };
            self.doc_mut().view.annotations.start(request);
            if request.end.saturating_sub(request.offset) > 150_000 {
                continue;
            }
            if native && let Some(client) = &mut self.language.client {
                client.annotations(&path, request);
            }
            if host.is_some() {
                self.request_annotation(request);
            }
        }
    }

    pub(crate) fn refresh_annotations(&mut self, hints: bool) {
        for d in &mut self.docs {
            if hints {
                d.view.annotations.hints = Slot::default()
            } else {
                d.view.annotations.lenses = Slot::default()
            }
        }
    }
    pub(crate) fn receive_annotations(&mut self, path: &Path, request: Request, data: Data) {
        let doc = self.doc_mut();
        if doc.path.as_deref() == Some(path) && doc.b.revision == request.revision {
            doc.view.annotations.receive(request, data, false);
        }
    }
    pub(crate) fn extension_annotations(&mut self, op: &str, v: &Value) {
        let doc = self.doc();
        let kind = if op == "inlayHints" {
            Kind::Hints(TsHints::default())
        } else {
            Kind::Lenses(TsLenses::default())
        };
        let Some(req) = doc.view.annotations.pending(kind) else {
            return;
        };
        if !self.trusted
            || req.revision != doc.b.revision
            || Some(req.ticket) != v["ticket"].as_u64()
            || req.host.is_none()
            || req.host != self.extensions.completion_host()
            || v["handled"] == false
            || v["offset"].as_u64() != Some(req.offset as u64)
            || v["end"].as_u64() != Some(req.end as u64)
        {
            return;
        }
        let data = providers::extension(&doc.b.rope, req, &v["items"]);
        self.doc_mut().view.annotations.receive(req, data, true);
    }
    pub(crate) fn annotation_click(&mut self, ctx: &Context, ix: usize, target: Click) {
        if ix != self.current() || self.provider.modal() || self.palette.is_some() {
            return;
        }
        let d = self.doc();
        let layers = d.view.annotations.layers(
            d.b.revision,
            ctx.input(|i| i.modifiers.ctrl && i.modifiers.alt),
        );
        match target {
            Click::Hint(index) => {
                let Some(hint) = layers.hints.as_ref().and_then(|items| items.get(index)) else {
                    return;
                };
                if d.b.read_only || hint.edits.is_empty() || d.b.cursors.len() != 1 {
                    return;
                }
                let edits = hint.edits.clone();
                let doc = self.doc_mut();
                if doc.b.replace_ranges(edits) {
                    doc.view.reveal = true;
                    self.sync_language(ctx, true);
                }
            }
            Click::Lens(index) => {
                let Some(lens) = layers.lenses().get(index) else {
                    return;
                };
                match &lens.command {
                    Some(Command::Extension(host, key))
                        if self.trusted && d.view.annotations.lenses.settled =>
                    {
                        if !self.invoke_extension_lens(*host, *key) {
                            self.notice("This CodeLens is no longer available.");
                        }
                    }
                    Some(cmd @ (Command::References | Command::Implementations)) => {
                        let action = if matches!(cmd, Command::References) {
                            Action::References
                        } else {
                            Action::Implementations
                        };
                        self.doc_mut().b.set_cursor(lens.at, false);
                        self.action(ctx, action);
                    }
                    Some(Command::Server(params))
                        if matches!(
                            params["command"].as_str(),
                            Some("rust-analyzer.showReferences" | "editor.action.showReferences")
                        ) =>
                    {
                        self.lens_references(ctx, lens.at, params.clone());
                    }
                    Some(Command::Server(params)) if self.trusted_file() => {
                        if let Some(path) = self.docs[ix].path.as_deref()
                            && let Some(
                                intelligence::Client::Protocol(client)
                                | intelligence::Client::Web(client)
                                | intelligence::Client::Luau(client),
                            ) = &mut self.language.client
                            && self.language.synced.get(path) == Some(&self.docs[ix].b.revision)
                        {
                            client.execute_completion(path, params.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
impl State {
    pub(crate) fn sample(&mut self, revision: u64, hints: Vec<Hint>, lenses: Vec<Lens>) {
        self.hints.version = revision;
        self.hints.generation += 1;
        self.hints.data = Some(Arc::new(hints));
        self.lenses.version = revision;
        self.lenses.data = Some(Arc::new(lenses));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_lenses_reach_the_bottom_of_the_viewport_and_debounce_scroll() {
        let text = "fn f() {}\n".repeat(90);
        let doc = Doc::new("source.rs".into(), &text, None);
        let kind = Kind::Lenses(TsLenses::default());
        let request = Request::new(kind, &doc, 28..68, true, None);
        let data = Value::Array(
            (0..90)
                .map(|row| {
                    json!({"range":{
                        "start":{"line":row,"character":0},"end":{"line":row,"character":2}
                    }})
                })
                .collect(),
        );
        let mut batch = Batch::protocol(request, &text, &data, true);
        while let Some((_, _)) = batch.next_task() {
            batch.resolve(&json!({"command":{"title":"references"}}))
        }
        let Data::Lenses(items) = batch.finish() else {
            panic!()
        };
        for row in 28..68 {
            assert!(items.iter().any(|lens| lens.row == row));
        }
        let mut view = State::default();
        assert!(view.wait_for_scroll(&(36..76), 0.) > 0.);
        assert!(view.wait_for_scroll(&(44..84), 0.05) > 0.);
        assert!(view.wait_for_scroll(&(44..84), 0.13) > 0.);
        assert_eq!(view.wait_for_scroll(&(44..84), 0.22), 0.);
        let small = Doc::new("source.rs".into(), "🙂", None);
        let after = Request::new(kind, &small, 55..85, true, None);
        assert_eq!(
            (after.first, after.last, after.offset, after.end),
            (0, 0, 0, 2)
        );
    }

    #[test]
    fn interrupted_requests_retry_on_focus_and_completed_results_survive_switching() {
        let doc = Doc::new("source.rs".into(), "fn name() {}", None);
        let hints = Request::new(Kind::Hints(Default::default()), &doc, 0..1, true, None);
        let lenses = Request::new(Kind::Lenses(Default::default()), &doc, 0..1, true, None);
        let mut focus = Focus::default();
        let mut a = State::default();
        let mut b = State::default();
        focus.activate(&mut a);
        a.start(hints);
        a.start(lenses);
        a.receive(hints, Data::Hints(vec![]), false);
        focus.activate(&mut a);
        assert_eq!(a.pending(lenses.kind), Some(lenses));
        focus.activate(&mut b);
        focus.activate(&mut a);
        assert_eq!(a.pending(lenses.kind), None);
        assert_eq!(a.pending(hints.kind), Some(hints));
        let extension = Request::new(lenses.kind, &doc, 0..1, false, Some(7));
        a.start(extension);
        a.receive(extension, Data::Lenses(vec![]), true);
        focus.activate(&mut b);
        focus.activate(&mut a);
        assert!(a.pending(lenses.kind).is_none());
        Focus::default().activate(&mut a);
        assert_eq!(a.pending(hints.kind), None);
    }

    #[test]
    fn exact_hint_ranges_and_lazy_lenses_ignore_invalid_provider_offsets() {
        let text = "🙂 let a = 1;\nfn f() {}\n";
        let doc = Doc::new("hints.rs".into(), text, None);
        let req = Request::new(Kind::Hints(TsHints::default()), &doc, 0..2, true, Some(7));
        let p = json!({"line":0,"character":8});
        let body = json!([
            {"position":{"line":0,"character":1},"label":"bad"},
            {"position":p,"label":[{"value":": "},{"value":"i32","tooltip":{"value":"int"}}],
                "kind":1,"textEdits":[{"range":{"start":p,"end":p},"newText":": i32"}]}
        ]);
        let Data::Hints(hints) = lsp_hints(text, req, &body) else {
            unreachable!()
        };
        assert_eq!(hints.len(), 1);
        assert_eq!(
            (
                hints[0].at,
                hints[0].text.as_str(),
                hints[0].tooltip.as_str()
            ),
            (7, ": i32", "int")
        );
        assert_eq!(hints[0].edits, [(7..7, ": i32".to_string())]);
        let ext = json!([{"offset":8,"label":": i32","paddingLeft":true,
            "edits":[{"start":1,"end":2,"text":"no"}]}]);
        let Data::Hints(items) = extension(&doc.b.rope, req, &ext) else {
            unreachable!()
        };
        assert!(items[0].left && items[0].edits.is_empty());
        let req = Request {
            kind: Kind::Lenses(TsLenses::default()),
            ..req
        };
        let p = json!({"line":1,"character":3});
        let range = json!({"start":p,"end":p});
        let body = json!([{"range":range,"data":4711},{"range":range,"command":{"title":"Type","command":""}}]);
        let mut batch = Batch::protocol(req, text, &body, true);
        let (method, args) = batch.next_task().unwrap();
        assert_eq!(method, "codeLens/resolve");
        assert_eq!(args["data"], 4711);
        batch.resolve(&json!({"command":{"title":"Debug","command":"example","arguments":[1]}}));
        assert!(batch.next_task().is_none());
        let Data::Lenses(items) = batch.finish() else {
            unreachable!()
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].row, 1);
        assert!(items[0].command.is_none());
        assert!(
            matches!(&items[1].command,Some(Command::Server(params)) if params["arguments"][0]==1)
        );
    }
}
