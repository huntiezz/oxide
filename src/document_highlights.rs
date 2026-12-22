//! Symbol occurrences use the active language service when it has a
//! document highlight provider. Text selections still use lexical matches.
use crate::{
    App,
    lsp::{completion, providers::same_path},
};
use eframe::egui::{Color32, Context};
use ropey::Rope;
use serde_json::Value;
use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

const LIMIT: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
struct Linked {
    path: PathBuf,
    revision: u64,
    native: bool,
}
impl Linked {
    fn key(&self) -> (&Path, u64, bool) {
        (&self.path, self.revision, self.native)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub ticket: u64,
    pub row: usize,
    pub column: usize, // UTF-16
    head: usize,
    revision: u64,
    providers: (bool, bool),
    linked: Option<Arc<Linked>>,
}
impl Request {
    pub(crate) fn other_native(&self) -> Option<&Path> {
        self.linked
            .as_deref()
            .filter(|file| file.native)
            .map(|file| file.path.as_path())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Text,
    Read,
    Write,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub range: Range<usize>,
    pub row: usize,
    access: Access,
}
impl Mark {
    pub fn background(&self, p: &crate::theme::LanguageColors) -> Color32 {
        p.symbol_background[self.access as usize]
    }
    pub fn overview(&self, p: &crate::theme::LanguageColors) -> Color32 {
        p.symbol_marker[self.access as usize]
    }
}
fn parse(
    rope: &Rope,
    items: &Value,
    decode: impl Fn(&Value) -> Option<(Range<usize>, Access)>,
) -> Option<Vec<Mark>> {
    let mut marks = Vec::new();
    for item in items.as_array()?.iter().take(LIMIT) {
        let (range, access) = decode(item)?;
        if range.is_empty() || range.start > range.end || range.end > rope.len_chars() {
            return None;
        }
        let row = rope.char_to_line(range.start);
        marks.push(Mark { range, row, access });
    }
    marks.sort_by_key(|m| {
        (
            m.range.start,
            m.range.end,
            std::cmp::Reverse(m.access as u8),
        )
    });
    marks.dedup_by(|a, b| a.range == b.range);
    // Painting relies on sorted, non-overlapping ranges for binary search.
    if marks.windows(2).any(|p| p[0].range.end > p[1].range.start) {
        return None;
    }
    Some(marks)
}
pub(crate) fn typescript(path: &Path, text: &str, body: &Value) -> Option<Vec<Mark>> {
    let groups = body.as_array()?;
    if groups.is_empty() {
        return Some(vec![]);
    }
    let group = groups.iter().find(|item| {
        item["file"]
            .as_str()
            .is_some_and(|p| same_path(Path::new(p), path))
    })?;
    let rope = Rope::from_str(text);
    parse(&rope, &group["highlightSpans"], |v| {
        let range = completion::span(&rope, v, true)?;
        let access = if v["kind"] == "writtenReference" {
            Access::Write
        } else {
            Access::Read
        };
        Some((range, access))
    })
}
pub(crate) fn protocol(text: &str, body: &Value) -> Option<Vec<Mark>> {
    if body.is_null() {
        return Some(vec![]);
    }
    let rope = Rope::from_str(text);
    parse(&rope, body, |v| {
        let range = completion::span(&rope, &v["range"], false)?;
        let access = match v["kind"].as_u64() {
            Some(3) => Access::Write,
            Some(2) => Access::Read,
            _ => Access::Text,
        };
        Some((range, access))
    })
}
pub(crate) fn extension(rope: &Rope, items: &Value) -> Option<Vec<Mark>> {
    parse(rope, items, |v| {
        let range = completion::offset(rope, &v["start"])?..completion::offset(rope, &v["end"])?;
        let access = match v["kind"].as_u64() {
            Some(2) => Access::Write,
            Some(1) => Access::Read,
            _ => Access::Text,
        };
        Some((range, access))
    })
}

#[derive(Default)]
pub(crate) struct State {
    pub request: Option<Request>,
    forced: Option<(u64, usize)>,
    disabled: bool,
    no_selection: bool,
    delay_ms: u16,
    marks: Option<Arc<[Mark]>>,
    linked: Option<Arc<[Mark]>>,
    pub linked_view: Option<Arc<[Mark]>>,
    host_won: bool,
}
impl State {
    pub(crate) fn configure(&mut self, occurrences: bool, selection: bool, delay_ms: u16) {
        self.disabled = !occurrences;
        self.no_selection = !selection;
        self.delay_ms = delay_ms.min(2000);
    }
    pub(crate) fn enabled(
        &mut self,
        ctx: &Context,
        revision: u64,
        cursor: crate::buffer::Cursor,
        elapsed: f64,
    ) -> bool {
        if self.forced == Some((revision, cursor.head)) && cursor.is_empty() {
            return true;
        }
        self.forced = None;
        if !cursor.is_empty() {
            return !self.no_selection;
        }
        if self.disabled {
            return false;
        }
        if self.delay_ms == 0 {
            return true;
        }
        let remaining = self.delay_ms as f64 / 1000. - elapsed;
        if remaining > 0. {
            ctx.request_repaint_after(Duration::from_secs_f64(remaining.min(2.)));
            return false;
        }
        true
    }
    pub(crate) fn current(&self, revision: u64, head: usize) -> Option<std::sync::Arc<[Mark]>> {
        let r = self.request.as_ref()?;
        if (r.revision, r.head) != (revision, head) {
            return None;
        }
        self.marks.clone()
    }
    pub(crate) fn receive(
        &mut self,
        request: Request,
        data: Option<Vec<Mark>>,
        linked: Option<Vec<Mark>>,
        extension: bool,
    ) {
        if self.request != Some(request) || self.host_won {
            return;
        }
        if let Some(marks) = data {
            self.host_won = extension;
            self.marks = Some(marks.into());
            self.linked = linked.map(Into::into);
        }
    }
}

impl App {
    pub(crate) fn symbol_highlight(&mut self, ctx: &Context, action: crate::Action) {
        use crate::Action::*;
        if action == ToggleHighlights {
            self.prefs.occurrences_highlight = !self.prefs.occurrences_highlight;
            self.doc_mut().view.highlights = State::default();
            return;
        }
        let doc = self.doc();
        let b = &doc.b;
        if b.cursors.len() != 1 || !b.primary().is_empty() {
            return;
        }
        let head = b.primary().head;
        let revision = b.revision;
        if action == TriggerHighlight {
            self.doc_mut().view.highlights = State {
                forced: Some((revision, head)),
                ..Default::default()
            };
            self.sync_language(ctx, true);
            self.query_highlights(ctx);
            return;
        }
        let force = doc.view.highlights.forced == Some((revision, head));
        if !self.prefs.occurrences_highlight && !force {
            return;
        }
        let marks = doc.view.highlights.current(revision, head);
        let backward = action == PreviousHighlight;
        let target = if let Some(marks) = &marks {
            let at = marks
                .iter()
                .position(|m| m.range.start <= head && head <= m.range.end);
            let Some(at) = at else { return };
            let index = if backward {
                (at + marks.len() - 1) % marks.len()
            } else {
                (at + 1) % marks.len()
            };
            marks[index].range.start
        } else {
            // The same whole-word fallback used by the renderer when
            // there is no semantic document highlight provider.
            let Some(word) = crate::editor::highlight_word(b) else {
                return;
            };
            let ranges = b.find_all(&word, true, true, false);
            let Some(at) = ranges.iter().position(|m| m.start <= head && head <= m.end) else {
                return;
            };
            let index = if backward {
                (at + ranges.len() - 1) % ranges.len()
            } else {
                (at + 1) % ranges.len()
            };
            ranges[index].start
        };
        self.remember();
        let d = self.doc_mut();
        let row = d.b.rope.char_to_line(target);
        d.b.set_cursor(target, false);
        d.view.reveal_range(row, row, 2);
        if marks.is_some()
            && let Some(request) = &mut d.view.highlights.request
        {
            request.head = target;
            request.row = row;
            request.column = d.b.rope.char_to_utf16_cu(target)
                - d.b.rope.char_to_utf16_cu(d.b.rope.line_to_char(row));
        }
        if force {
            d.view.highlights.forced = Some((revision, target));
        }
    }

    fn linked_document(&self) -> Option<&crate::Doc> {
        if !self.prefs.occurrences_multi_file {
            return None;
        }
        let other = self.second?;
        let ix = if self.focus_right { self.active } else { other };
        if ix == self.current() {
            return None;
        }
        self.docs
            .get(ix)
            .filter(|doc| doc.b.rope.len_bytes() <= 2 * 1024 * 1024)
    }

    /// The non-focused view can show highlights from the active provider.
    /// Use the focused group's cursor even when the groups share one rope.
    pub(crate) fn linked_highlights(&self, ix: usize, ctx: &Context) -> Option<Arc<[Mark]>> {
        let doc = self.doc();
        let (cursor, view) = doc.group_cursor(self.focus_right)?;
        let state = &view.highlights;
        let req = state.request.as_ref()?;
        if !cursor.is_empty()
            || self.find.visible
            || (req.revision, req.head) != (doc.b.revision, cursor.head)
        {
            return None;
        }
        let forced = state.forced == Some((doc.b.revision, cursor.head));
        if !forced
            && (!self.prefs.occurrences_highlight
                || ctx.input(|i| i.time) - view.input_time
                    < self.prefs.occurrences_delay as f64 / 1000.)
        {
            return None;
        }
        if ix == self.current() {
            return state.marks.clone();
        }
        let target = self.linked_document()?;
        let req = req.linked.as_ref()?;
        if self.docs.get(ix)?.host_path() != Some(&req.path)
            || target.host_path() != Some(&req.path)
            || target.b.revision != req.revision
        {
            return None;
        }
        state.linked.clone()
    }

    pub(crate) fn extension_linked_highlights(
        &self,
        request: &Request,
        groups: &Value,
    ) -> Option<Vec<Mark>> {
        let other = request.linked.as_deref()?;
        let doc = self.linked_document()?;
        if doc.host_path() != Some(&other.path) || doc.b.revision != other.revision {
            return None;
        }
        let group = groups.as_array()?.iter().take(8).find(|group| {
            group["path"].as_str().map(Path::new) == Some(&other.path)
                && group["version"].as_u64() == Some(other.revision)
                && group["language"]
                    .as_str()
                    .is_some_and(|id| id == self.extensions.language(doc))
        })?;
        extension(&doc.b.rope, &group["items"])
    }

    pub(crate) fn query_highlights(&mut self, ctx: &Context) {
        if self.welcome
            || self.multiple.is_some()
            || self.review.is_some()
            || self.extensions.selected.is_some()
        {
            return;
        }
        let doc = self.doc();
        let b = &doc.b;
        if b.cursors.len() != 1 || !b.primary().is_empty() || b.rope.len_bytes() > 2 * 1024 * 1024 {
            return;
        }
        let Some(path) = doc.host_path() else { return };
        let revision = b.revision;
        let head = b.primary().head;
        let forced = doc.view.highlights.forced == Some((revision, head));
        if !self.prefs.occurrences_highlight && !forced {
            return;
        }
        let native =
            self.language.supports(&doc.ext) && self.language.synced.get(path) == Some(&revision);
        let host = self.trusted && self.extensions.running();
        let providers = (native, host);
        let pending = doc.view.highlights.request.as_ref();
        // Never open a second file on a server to obtain highlights. Only
        // ask for files already synchronized in the current language scope.
        let linked = self.linked_document().and_then(|other| {
            let path = other.host_path()?;
            let native = native
                && crate::intelligence::js(&doc.ext)
                && crate::intelligence::js(&other.ext)
                && self.language.synced.get(path) == Some(&other.b.revision);
            (host || native).then_some((path, other.b.revision, native))
        });
        if pending.is_some_and(|req| {
            (req.revision, req.head, req.providers) == (revision, head, providers)
                && req.linked.as_deref().map(Linked::key) == linked
        }) {
            return;
        }
        if !native && !host {
            if pending.is_some() {
                self.doc_mut().view.highlights = State::default();
            }
            return;
        }
        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '#');
        if !(head > 0 && word(b.rope.char(head - 1)) || head < b.len() && word(b.rope.char(head))) {
            return;
        }
        let elapsed = ctx.input(|i| i.time) - doc.view.input_time;
        let quiet = if doc.view.typed > 0 { 0.09 } else { 0.03 };
        if !forced && elapsed < quiet {
            ctx.request_repaint_after(Duration::from_secs_f64(
                (quiet - elapsed).clamp(0.001, quiet),
            ));
            return;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let row = b.rope.char_to_line(head);
        let column =
            b.rope.char_to_utf16_cu(head) - b.rope.char_to_utf16_cu(b.rope.line_to_char(row));
        let request = Request {
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            row,
            column,
            head,
            revision,
            providers,
            linked: linked.map(|(path, revision, native)| {
                Arc::new(Linked {
                    path: path.to_owned(),
                    revision,
                    native,
                })
            }),
        };
        let path = path.to_owned();
        self.doc_mut().view.highlights = State {
            request: Some(request.clone()),
            forced: forced.then_some((revision, head)),
            ..Default::default()
        };
        if native && let Some(client) = &mut self.language.client {
            client.highlights(&path, request);
        }
        if host {
            self.extension_provider("documentHighlights", head);
        }
    }
    pub(crate) fn receive_highlights(
        &mut self,
        path: &Path,
        request: Request,
        marks: Option<Vec<Mark>>,
        linked: Option<Vec<Mark>>,
        extension: bool,
    ) {
        let doc = self.doc_mut();
        if doc.host_path() == Some(path)
            && (request.head, request.revision) == (doc.b.primary().head, doc.b.revision)
        {
            doc.view
                .highlights
                .receive(request, marks, linked, extension);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn all_providers_use_the_same_offsets_and_write_access() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ts");
        let text = "🐻 word\nword";
        let expected = vec![
            Mark {
                range: 2..6,
                row: 0,
                access: Access::Write,
            },
            Mark {
                range: 7..11,
                row: 1,
                access: Access::Read,
            },
        ];
        let ts = json!([{"file":path,"highlightSpans":[
            {"start":{"line":2,"offset":1},"end":{"line":2,"offset":5},"kind":"reference"},
            {"start":{"line":1,"offset":4},"end":{"line":1,"offset":8},"kind":"writtenReference"}
        ]}]);
        assert_eq!(typescript(&path, text, &ts).unwrap(), expected);
        assert!(typescript(&dir.path().join("other.ts"), text, &ts).is_none());
        let lsp = json!([
            {"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"kind":3},
            {"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":4}},"kind":2}
        ]);
        assert_eq!(protocol(text, &lsp).unwrap(), expected);
        let ext = json!([{"start":3,"end":7,"kind":2},{"start":8,"end":12,"kind":1}]);
        let rope = Rope::from_str(text);
        assert_eq!(extension(&rope, &ext).unwrap(), expected);
        assert!(extension(&rope, &json!([{"start":1,"end":3}])).is_none());
        assert!(extension(&rope, &json!([{"start":2,"end":6},{"start":3,"end":7}])).is_none());
    }
}
