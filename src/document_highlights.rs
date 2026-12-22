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
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub ticket: u64,
    pub row: usize,
    pub column: usize, // UTF-16
    head: usize,
    revision: u64,
    providers: (bool, bool),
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
    marks: Option<std::sync::Arc<[Mark]>>,
    host_won: bool,
}
impl State {
    pub(crate) fn current(&self, revision: u64, head: usize) -> Option<std::sync::Arc<[Mark]>> {
        let r = self.request?;
        if (r.revision, r.head) != (revision, head) {
            return None;
        }
        self.marks.clone()
    }
    pub(crate) fn receive(&mut self, request: Request, data: Option<Vec<Mark>>, extension: bool) {
        if self.request != Some(request) || self.host_won {
            return;
        }
        if let Some(marks) = data {
            self.host_won = extension;
            self.marks = Some(marks.into());
        }
    }
}

impl App {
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
        let native =
            self.language.supports(&doc.ext) && self.language.synced.get(path) == Some(&revision);
        let host = self.trusted && self.extensions.running();
        let providers = (native, host);
        let pending = doc.view.highlights.request;
        if pending.is_some_and(|req| {
            (req.revision, req.head, req.providers) == (revision, head, providers)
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
        if elapsed < 0.24 {
            ctx.request_repaint_after(Duration::from_secs_f64((0.25 - elapsed).clamp(0.01, 0.25)));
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
        };
        let path = path.to_owned();
        self.doc_mut().view.highlights = State {
            request: Some(request),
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
        extension: bool,
    ) {
        let doc = self.doc_mut();
        if doc.host_path() == Some(path)
            && (request.head, request.revision) == (doc.b.primary().head, doc.b.revision)
        {
            doc.view.highlights.receive(request, marks, extension);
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
