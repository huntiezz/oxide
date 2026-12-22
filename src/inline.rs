//! Inline completions stay out of the rope until explicitly accepted.
//! Provider plans share the same range and command guards as the suggestion
//! list, including snippets, UTF-16 conversion and one-step undo.
use crate::{
    Action, App, Doc,
    intelligence::Client,
    lsp::{Completion, completion},
    snippet,
};
use eframe::egui::{Context, Key, Modifiers};
use ropey::Rope;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

fn next_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub ticket: u64,
    pub origin: (usize, u64, usize),
    pub offset: usize,
    pub row: usize,
    pub column: usize,
    pub manual: bool,
    host: Option<u32>,
}
impl Request {
    pub(crate) fn new(index: usize, doc: &Doc, manual: bool, host: Option<u32>) -> Self {
        let b = &doc.b;
        let head = b.primary().head;
        let row = b.rope.char_to_line(head);
        let offset = b.rope.char_to_utf16_cu(head);
        Self {
            ticket: next_key(),
            origin: (index, b.revision, head),
            offset,
            row,
            column: offset - b.rope.char_to_utf16_cu(b.rope.line_to_char(row)),
            manual,
            host,
        }
    }
    pub fn extension_event(self) -> Value {
        json!({"op":"inlineCompletions","ticket":self.ticket,"offset":self.offset,"triggerKind":if self.manual{0}else{1}})
    }
    pub fn lsp(self, uri: &str) -> Value {
        json!({"textDocument":{"uri":uri},"position":{"line":self.row,"character":self.column},
            "context":{"triggerKind":if self.manual{1}else{2}}})
    }
}

/// Parse on the server thread. A response can contain arbitrary JSON, but
/// the workbench receives only a small bounded list of validated edits.
pub fn protocol(path: &Path, text: &str, request: Request, result: &Value) -> Vec<Completion> {
    let Some(items) = result.as_array().or_else(|| result["items"].as_array()) else {
        return Vec::new();
    };
    if items.is_empty() {
        return Vec::new();
    }
    let rope = Rope::from_str(text);
    let Some(line) = rope.get_line(request.row) else {
        return Vec::new();
    };
    let head = request.origin.2;
    if head > rope.len_chars()
        || rope.char_to_utf16_cu(head) != request.offset
        || rope.char_to_line(head) != request.row
    {
        return Vec::new();
    }
    let column = head - rope.line_to_char(request.row);
    let Some(at) = completion::Snapshot::native(&rope, path, request.origin.1, request.row, column)
    else {
        return Vec::new();
    };
    let start = head - crate::syntax::prefix(&rope, head).chars().count();
    let end = rope.line_to_char(request.row) + line.len_chars()
        - usize::from(request.row + 1 < rope.len_lines());
    items
        .iter()
        .take(20)
        .filter_map(|v| {
            let snippet = v["insertText"]["kind"] == "snippet";
            let value = if snippet {
                &v["insertText"]["value"]
            } else {
                &v["insertText"]
            };
            let raw = value
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 65536 && !s.contains('\0'))?;
            let mut metadata = json!({"insertTextMode":1});
            if let Some(range) = v.get("range") {
                metadata["textEdit"] = json!({"newText":raw,"range":range});
            }
            if let Some(cmd) = v.get("command").filter(|c| c.to_string().len() < 65536) {
                metadata["command"] = cmd.clone();
            }
            if let Some(filter) = v["filterText"].as_str().filter(|s| s.len() <= 4096) {
                metadata["filterText"] = json!(filter);
            }
            let mut plan = at.lsp(&metadata, &Value::Null)?;
            plan.replace.get_or_insert(start..end);
            Some(Completion {
                label: "Inline suggestion".into(),
                insert: completion::normalized(raw),
                snippet,
                kind: 1,
                detail: String::new(),
                documentation: String::new(),
                edit: Some(plan),
            })
        })
        .collect()
}

fn extension(doc: &Doc, host: u32, items: &Value) -> Vec<Completion> {
    let Some(path) = doc.host_path() else {
        return Vec::new();
    };
    let b = &doc.b;
    let at = completion::Snapshot::extension(&b.rope, path, b.revision, b.primary().head, host);
    items
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .filter_map(|entry| {
            let text = entry["text"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 65536)?;
            let mut v = json!({"start":entry["start"],"end":entry["end"],"insert":text,
            "snippet":entry["snippet"]==true,"label":"Inline suggestion"});
            if let Some(filter) = entry["filter"].as_str().filter(|s| s.len() <= 4096) {
                v["filterText"] = json!(filter);
            }
            if let Some(key) = entry.get("acceptKey") {
                v["acceptKey"] = key.clone();
            }
            let mut item = at.host(&v)?;
            item.edit.as_mut()?.indent = Some(false);
            Some(item)
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct Ghost {
    pub key: u64,
    pub head: usize,
    pub row: usize,
    pub lines: Vec<String>,
}
impl Ghost {
    fn new(head: usize, row: usize, text: &str) -> Self {
        let mut lines = text
            .split('\n')
            .take(14)
            .map(|s| {
                let short = &s[..s.floor_char_boundary(4096.min(s.len()))];
                short.replace('\t', "    ")
            })
            .collect::<Vec<_>>();
        let count = text.matches('\n').count() + 1;
        if count > lines.len() {
            lines.push(format!("… {} more lines", count - lines.len()));
        }
        Self {
            key: next_key(),
            head,
            row,
            lines,
        }
    }
}
struct Entry {
    shown: bool,
    accepted: usize,
    item: Completion,
    remaining: String,
    ghost: Arc<Ghost>,
}
impl Entry {
    fn feedback_key(&self) -> Option<u64> {
        let plan = self.item.edit.as_ref()?;
        plan.origin.host?;
        if let Some(completion::Command::Extension(key)) = &plan.command {
            Some(*key)
        } else {
            None
        }
    }
    fn new(doc: &Doc, item: Completion) -> Option<Self> {
        let b = &doc.b;
        let plan = item.edit.as_ref()?;
        let range = plan.replace.clone()?;
        let head = b.primary().head;
        if range.start > head
            || range.end < head
            || range.end > b.len()
            || b.rope.char_to_line(range.start) != b.rope.char_to_line(range.end)
        {
            return None;
        }
        let prefix = b.rope.slice(range.start..head).to_string();
        let suffix = b.rope.slice(head..range.end).to_string();
        if let Some(filter) = &plan.filter
            && !filter.starts_with(&prefix)
        {
            return None;
        }
        let expanded;
        let text = if item.snippet {
            let title = doc
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| doc.title.clone());
            expanded = snippet::Session::preview(b, &item.insert, &title, range)?;
            expanded.as_str()
        } else {
            item.insert.as_str()
        };
        // Single-line insertions may end in an existing suffix, as with
        // paired delimiters. Never show the suffix twice or silently hide a
        // replacement that differs from the original text at the cursor.
        let remaining = text.strip_prefix(&prefix)?.strip_suffix(&suffix)?;
        if remaining.is_empty() || remaining.contains('\n') && !suffix.is_empty() {
            return None;
        }
        let ghost = Arc::new(Ghost::new(head, b.rope.char_to_line(head), remaining));
        Some(Self {
            shown: false,
            accepted: prefix.encode_utf16().count(),
            remaining: remaining.to_owned(),
            item,
            ghost,
        })
    }
}
#[derive(Default)]
pub struct Session {
    pub native: bool,
    due: Option<f64>,
    request: Option<Request>,
    entries: Vec<Entry>,
    selected: usize,
    extension_won: bool,
}
impl Session {
    pub fn clear(&mut self) {
        self.due = None;
        self.request = None;
        self.entries.clear();
        self.selected = 0;
        self.extension_won = false;
    }
    fn receive(&mut self, doc: &Doc, req: Request, items: Vec<Completion>, host: bool) {
        if self.request != Some(req)
            || self.extension_won
            || req.origin.1 != doc.b.revision
            || req.origin.2 != doc.b.primary().head
        {
            return;
        }
        let mut entries = Vec::new();
        for item in items {
            let Some(entry) = Entry::new(doc, item) else {
                continue;
            };
            if !entries
                .iter()
                .any(|e: &Entry| e.remaining == entry.remaining)
            {
                entries.push(entry);
            }
        }
        if entries.is_empty() {
            return;
        }
        self.extension_won = host;
        self.entries = entries;
        self.selected = 0;
    }
}

fn partial(text: &str, line: bool) -> usize {
    if line {
        return text.find('\n').map_or(text.len(), |i| i + 1);
    }
    let mut chars = text.char_indices().peekable();
    while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
        if let Some((i, '\n')) = chars.next() {
            return i + 1;
        }
    }
    let Some((_, first)) = chars.next() else {
        return text.len();
    };
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    chars
        .find(|(_, c)| c.is_whitespace() || word(*c) != word(first))
        .map_or(text.len(), |(i, _)| i)
}

impl App {
    fn inline_eligible(&self, ctx: &Context) -> bool {
        if self.welcome
            || self.multiple.is_some()
            || self.review.is_some()
            || self.extensions.selected.is_some()
            || self.provider.modal()
            || self.debug.modal()
            || self.agents.modal()
            || self.snippet.is_some()
            || ctx.wants_keyboard_input()
            || !ctx.input(|i| i.focused)
        {
            return false;
        }
        let doc = self.doc();
        doc.host_path().is_some()
            && doc.view.ime.is_empty()
            && !doc.b.read_only
            && doc.b.cursors.len() == 1
            && doc.b.primary().is_empty()
            && doc.b.rope.len_bytes() <= 2 * 1024 * 1024
    }
    pub(crate) fn schedule_inline(&mut self, ctx: &Context, explicit: bool) {
        self.language.inline.clear();
        let host = self.extensions.completion_host().filter(|_| self.trusted);
        if (!self.language.inline.native || !self.language.supports(&self.doc().ext))
            && host.is_none()
        {
            if explicit {
                self.notice("No inline completion provider for this file.");
            }
            return;
        }
        if !explicit && (!self.prefs.annotations.inline || !self.inline_eligible(ctx)) {
            return;
        }
        let request = Request::new(self.current(), self.doc(), explicit, host);
        let delay = if explicit {
            0.
        } else {
            f64::from(self.prefs.annotations.inline_delay_ms.max(90)) / 1000.
        };
        self.language.inline.request = Some(request);
        self.language.inline.due = Some(ctx.input(|i| i.time) + delay);
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }
    fn inline_current(&self, request: Request) -> bool {
        let b = &self.doc().b;
        request.origin == (self.current(), b.revision, b.primary().head)
    }
    pub(crate) fn update_inline(&mut self, ctx: &Context) {
        let Some(request) = self.language.inline.request else {
            return;
        };
        if self.palette.is_some() && self.inline_current(request) {
            return;
        }
        if !self.inline_current(request) || !self.inline_eligible(ctx) {
            self.language.inline.clear();
            return;
        }
        let Some(at) = self.language.inline.due else {
            return;
        };
        let now = ctx.input(|i| i.time);
        if now < at {
            ctx.request_repaint_after(Duration::from_secs_f64(at - now));
            return;
        }
        self.language.inline.due = None;
        if request.host.is_some()
            && request.host == self.extensions.completion_host()
            && self.trusted
        {
            self.request_inline_extension(request);
        }
        if self.language.inline.native
            && self.language.supports(&self.doc().ext)
            && let Some(path) = self.doc().path.clone()
        {
            self.sync_language(ctx, true);
            if let Some(Client::Protocol(client) | Client::Web(client) | Client::Luau(client)) =
                &mut self.language.client
                && self.language.synced.get(&path) == Some(&request.origin.1)
            {
                client.inline(&path, request);
            }
        }
    }

    pub(crate) fn receive_inline(&mut self, path: &Path, request: Request, items: Vec<Completion>) {
        if !self.inline_current(request) || self.doc().path.as_deref() != Some(path) {
            return;
        }
        let doc = &self.docs[self.current()];
        self.language.inline.receive(doc, request, items, false);
    }
    pub(crate) fn trigger_inline_extension(&mut self, automatic: bool) {
        if !self.trusted || automatic && !self.prefs.annotations.inline {
            return;
        }
        let Some(host) = self.extensions.completion_host() else {
            return;
        };
        if !automatic {
            self.suggest = Default::default();
        }
        self.language.inline.clear();
        self.language.inline.request = Some(Request::new(
            self.current(),
            self.doc(),
            !automatic,
            Some(host),
        ));
        self.language.inline.due = Some(0.);
    }
    pub(crate) fn receive_inline_extension(&mut self, v: &Value) {
        let Some(request) = self.language.inline.request else {
            return;
        };
        let Some(host) = request.host else { return };
        if !self.trusted
            || self.extensions.completion_host() != Some(host)
            || !self.inline_current(request)
            || v["ticket"].as_u64() != Some(request.ticket)
            || v["offset"].as_u64() != Some(request.offset as u64)
            || v["handled"] == false
        {
            return;
        }
        let doc = &self.docs[self.current()];
        let items = extension(doc, host, &v["items"]);
        self.language.inline.receive(doc, request, items, true);
    }
    fn inline_ready(&self) -> Option<&Entry> {
        let session = &self.language.inline;
        let item = session.entries.get(session.selected)?;
        let d = self.doc();
        let origin = &item.item.edit.as_ref()?.origin;
        if !self.inline_current(session.request?)
            || d.b.read_only
            || d.b.cursors.len() != 1
            || !d.b.primary().is_empty()
            || d.host_path() != Some(origin.path.as_path())
        {
            return None;
        }
        if let Some(host) = origin.host
            && (!self.trusted || self.extensions.completion_host() != Some(host))
        {
            return None;
        }
        Some(item)
    }
    pub(crate) fn inline_ghost(&self, ctx: &Context) -> Option<Arc<Ghost>> {
        let item = self.inline_ready()?;
        if !self.inline_eligible(ctx)
            || !self.suggest.items.is_empty()
            || self.palette.is_some()
            || self.themes.is_open()
        {
            return None;
        }
        Some(item.ghost.clone())
    }
    /// Called only when the preview was painted inside a visible editor.
    /// Redraws and partial acceptance preserve the same provider item.
    pub(crate) fn inline_shown(&mut self) {
        let s = &mut self.language.inline;
        let Some(entry) = s.entries.get_mut(s.selected) else {
            return;
        };
        if !entry.shown {
            entry.shown = true;
            if let Some(key) = entry.feedback_key() {
                self.extensions.send(json!({"op":"inlineShown","key":key}));
            }
        }
    }

    pub(crate) fn inline_index(&self) -> (usize, usize) {
        let s = &self.language.inline;
        (s.selected, s.entries.len())
    }
    pub(crate) fn inline_key(&mut self, ctx: &Context, key: Key, mods: Modifiers) -> bool {
        let action = match key {
            Key::Tab if mods.is_none() => Action::InlineAccept,
            Key::ArrowRight if mods.command && !mods.shift && !mods.alt => Action::InlineWord,
            Key::OpenBracket if mods.alt && !mods.command && !mods.shift => Action::InlinePrevious,
            Key::CloseBracket if mods.alt && !mods.command && !mods.shift => Action::InlineNext,
            _ => return false,
        };
        if self.inline_ghost(ctx).is_none() {
            return false;
        }
        self.inline_command(ctx, action);
        true
    }
    pub(crate) fn inline_command(&mut self, ctx: &Context, action: Action) {
        use Action::*;
        match action {
            InlineToggle => {
                self.prefs.annotations.inline = !self.prefs.annotations.inline;
                self.language.inline.clear();
            }
            InlineTrigger => self.schedule_inline(ctx, true),
            InlineHide => {
                if let Some(key) = self.inline_ready().and_then(Entry::feedback_key) {
                    self.extensions
                        .send(json!({"op":"inlineRejected","key":key}));
                }
                self.language.inline.clear();
            }
            _ if self.inline_ready().is_none() => return,
            InlineNext | InlinePrevious => {
                let session = &mut self.language.inline;
                let n = session.entries.len();
                session.selected = if action == InlineNext {
                    (session.selected + 1) % n
                } else {
                    (session.selected + n - 1) % n
                };
            }
            InlineAccept | InlineWord | InlineLine => {
                let session = &mut self.language.inline;
                let Some(mut req) = session.request else {
                    return;
                };
                let mut entry = session.entries.swap_remove(session.selected);
                session.clear();
                let cut = if action == InlineAccept || entry.item.snippet {
                    entry.remaining.len()
                } else {
                    partial(&entry.remaining, action == InlineLine)
                };
                if cut >= entry.remaining.len() {
                    self.suggest = crate::Suggest {
                        origin: Some(req.origin),
                        items: vec![entry.item],
                        ..Default::default()
                    };
                    self.accept_suggestion(ctx, true);
                } else {
                    let Some(plan) = &mut entry.item.edit else {
                        return;
                    };
                    let Some(range) = &mut plan.replace else {
                        return;
                    };
                    let d = &mut self.docs[req.origin.0];
                    let head = req.origin.2;
                    let part = &entry.remaining[..cut];
                    let count = part.chars().count();
                    entry.accepted += part.encode_utf16().count();
                    let suffix = d.b.rope.slice(head..range.end).to_string();
                    d.b.replace_range(head, head, part);
                    d.b.set_cursor(head + count, false);
                    d.view.reveal = true;
                    d.view.input_time = ctx.input(|i| i.time);
                    d.view.typed = count;
                    entry.remaining.drain(..cut);
                    entry.item.insert = format!("{}{suffix}", entry.remaining);
                    *range = head + count..range.end + count;
                    let origin = Arc::make_mut(&mut plan.origin);
                    origin.revision = d.b.revision;
                    origin.head = head + count;
                    req = Request::new(req.origin.0, d, req.manual, req.host);
                    entry.ghost = Arc::new(Ghost::new(origin.head, req.row, &entry.remaining));
                    if let Some(key) = entry.feedback_key() {
                        self.sync_extensions();
                        self.extensions.send(
                            json!({"op":"inlinePartial","key":key,"acceptedLength":entry.accepted,
                                "kind":if action == InlineLine {2} else {1}
                            }),
                        );
                    }
                    self.language.inline.request = Some(req);
                    self.language.inline.entries.push(entry);
                    self.language.pending = None;
                    self.sync_language(ctx, true);
                }
            }
            _ => return,
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Pos2, RawInput, Rect, vec2};
    fn frame(app: &mut App, ctx: &Context, key: Option<(Key, Modifiers)>) {
        let events = key
            .into_iter()
            .map(|(key, modifiers)| Event::Key {
                key,
                modifiers,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
            })
            .collect();
        render_events(app, ctx, events);
    }
    fn render_events(app: &mut App, ctx: &Context, events: Vec<Event>) {
        let _ = ctx.run(
            RawInput {
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
                events,
                ..Default::default()
            },
            |ctx| app.render(ctx),
        );
    }
    fn show(app: &mut App, ctx: &Context, items: Value) -> Request {
        let d = app.doc();
        let req = Request::new(app.current(), d, true, None);
        let path = d.path.clone().unwrap();
        let completions = protocol(&path, &d.b.text(), req, &items);
        app.language.inline.request = Some(req);
        app.receive_inline(&path, req, completions);
        frame(app, ctx, None);
        req
    }
    #[test]
    fn hover_toolbar_accepts_a_word_without_moving_the_caret_on_press() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("editor.txt");
        std::fs::write(&file, "pri").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![file.clone()], None);
        app.prefs = crate::Settings {
            motion: false,
            auto_tools: false,
            ..Default::default()
        };
        app.doc_mut().b.set_cursor(3, false);
        frame(&mut app, &ctx, None);
        frame(&mut app, &ctx, None);
        show(&mut app, &ctx, json!([{"insertText":"print(value);"}]));
        let anchor = app.doc().view.text_rect(3, 3).unwrap();
        let ghost = anchor.left_center() + vec2(8., 0.);
        render_events(&mut app, &ctx, vec![Event::PointerMoved(ghost)]);
        frame(&mut app, &ctx, None);
        let toolbar = ctx
            .memory(|m| m.area_rect(eframe::egui::Id::new("inline-toolbar")))
            .expect("inline suggestion toolbar");
        assert!(!toolbar.shrink(1.).intersects(anchor));
        let word = toolbar.left_center() + vec2(154., 0.);
        render_events(&mut app, &ctx, vec![Event::PointerMoved(word)]);
        for pressed in [true, false] {
            render_events(
                &mut app,
                &ctx,
                vec![Event::PointerButton {
                    pos: word,
                    button: eframe::egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
            if pressed {
                assert_eq!(app.doc().b.primary().head, 3);
            }
        }
        assert_eq!(app.doc().b.text(), "print");
        assert_eq!(app.inline_ghost(&ctx).unwrap().lines, ["(value);"]);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "pri");
    }

    #[test]
    fn inline_preview_cycles_accepts_word_line_and_tab_without_touching_unrelated_rows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("editor.txt");
        let before = "🙂 pri\nunrelated";
        std::fs::write(&file, before).unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![file], None);
        app.prefs = crate::Settings {
            motion: false,
            auto_tools: false,
            ..Default::default()
        };
        app.doc_mut().b.set_cursor(5, false);
        frame(&mut app, &ctx, None);
        frame(&mut app, &ctx, None);
        let original = app.doc().view.text_rect(6, 6).unwrap();
        let items = json!({"items":[{"insertText":"print(value)\nreturn true;"},{"insertText":"private x: number;"}]});
        let req = show(&mut app, &ctx, items.clone());
        assert_eq!(req.offset, 6);
        assert_eq!(req.lsp("file:///sample")["context"]["triggerKind"], 1);
        assert_eq!(req.extension_event()["triggerKind"], 0);
        let ghost = app.inline_ghost(&ctx).unwrap();
        assert_eq!(ghost.lines, ["nt(value)", "return true;"]);
        assert_eq!(app.doc().b.text(), before);
        assert_eq!(
            app.doc().view.text_rect(6, 6).unwrap().top(),
            original.top() + 19.
        );
        frame(&mut app, &ctx, Some((Key::CloseBracket, Modifiers::ALT)));
        assert_eq!(app.inline_ghost(&ctx).unwrap().lines, ["vate x: number;"]);
        assert_eq!(
            app.doc().view.text_rect(6, 6).unwrap().top(),
            original.top()
        );
        frame(&mut app, &ctx, Some((Key::OpenBracket, Modifiers::ALT)));
        frame(&mut app, &ctx, Some((Key::ArrowRight, Modifiers::COMMAND)));
        assert_eq!(app.doc().b.text(), "🙂 print\nunrelated");
        assert_eq!(
            app.inline_ghost(&ctx).unwrap().lines,
            ["(value)", "return true;"]
        );
        app.action(&ctx, Action::InlineLine);
        assert_eq!(app.doc().b.text(), "🙂 print(value)\n\nunrelated");
        frame(&mut app, &ctx, Some((Key::Tab, Modifiers::NONE)));
        assert_eq!(
            app.doc().b.text(),
            "🙂 print(value)\nreturn true;\nunrelated"
        );
        assert!(app.inline_ghost(&ctx).is_none());
        for _ in 0..3 {
            app.doc_mut().b.undo();
        }
        assert_eq!(app.doc().b.text(), before);
        app.doc_mut().b.set_cursor(5, false);
        show(&mut app, &ctx, items);
        frame(&mut app, &ctx, Some((Key::Escape, Modifiers::NONE)));
        assert!(app.inline_ghost(&ctx).is_none());
        assert_eq!(app.doc().b.text(), before);
    }
    #[test]
    fn inline_snippet_preview_matches_tabstops_and_rejects_stale_or_split_surrogates() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.txt");
        std::fs::write(&file, "🙂 pri").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![file.clone()], None);
        app.prefs = crate::Settings {
            auto_tools: false,
            ..Default::default()
        };
        app.doc_mut().b.set_cursor(5, false);
        frame(&mut app, &ctx, None);
        let invalid = json!({"insertText":"other","range":{"start":{"line":0,"character":1},"end":{"line":0,"character":6}}});
        let snippet = json!({"insertText":{"kind":"snippet","value":"print(${1:message})$0"}});
        let items = json!([invalid, snippet]);
        let req = show(&mut app, &ctx, items.clone());
        assert_eq!(app.inline_ghost(&ctx).unwrap().lines, ["nt(message)"]);
        assert_eq!(app.language.inline.entries.len(), 1);
        frame(&mut app, &ctx, Some((Key::Tab, Modifiers::NONE)));
        assert_eq!(app.doc().b.text(), "🙂 print(message)");
        assert_eq!(app.doc().b.selected_text(), "message");
        frame(&mut app, &ctx, Some((Key::Tab, Modifiers::NONE)));
        assert_eq!(app.doc().b.primary().head, app.doc().b.len());
        app.doc_mut().b.undo();
        assert_eq!(app.doc().b.text(), "🙂 pri");
        app.receive_inline(&file, req, protocol(&file, "🙂 pri", req, &items));
        assert!(app.inline_ghost(&ctx).is_none());
        let plan = extension(
            app.doc(),
            7,
            &json!([
                {"start":1,"end":6,"text":"not valid"},
                {"start":3,"end":6,"text":"print()","acceptKey":3}
            ]),
        );
        assert_eq!(plan.len(), 1);
        assert!(matches!(
            plan[0].edit.as_ref().unwrap().command,
            Some(completion::Command::Extension(3))
        ));
    }
}
