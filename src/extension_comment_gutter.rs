//! Sparse comment annotations for visible editors. A marker references one
//! host projection. No comment text or command arguments travel in this layer.
use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommentMarker {
    Add,
    Unresolved,
    Resolved,
    Draft,
    Comment,
}
#[derive(Default)]
struct Map {
    threads: BTreeMap<usize, CommentMarker>,
    spans: BTreeMap<usize, (usize, usize)>,
    ranges: Vec<(usize, usize)>,
}
#[derive(Default, Clone)]
pub(crate) struct CommentGutter(Arc<Map>);
impl CommentGutter {
    fn new(
        threads: impl IntoIterator<Item = (usize, CommentMarker)>,
        mut ranges: Vec<(usize, usize)>,
        spans: BTreeMap<usize, (usize, usize)>,
    ) -> Self {
        ranges.sort_unstable();
        let mut merged = Vec::<(usize, usize)>::new();
        for (start, end) in ranges {
            if let Some((_, last)) = merged
                .last_mut()
                .filter(|(_, last)| start <= last.saturating_add(1))
            {
                *last = (*last).max(end);
            } else if start <= end {
                merged.push((start, end));
            }
        }
        Self(Arc::new(Map {
            threads: threads.into_iter().collect(),
            spans,
            ranges: merged,
        }))
    }
    pub(crate) fn marker(&self, row: usize) -> Option<CommentMarker> {
        if let Some(marker) = self.0.threads.get(&row) {
            return Some(*marker);
        }
        self.range(row).map(|_| CommentMarker::Add)
    }
    pub(crate) fn range(&self, row: usize) -> Option<(usize, usize)> {
        let ix = self.0.ranges.partition_point(|(_, end)| *end < row);
        self.0
            .ranges
            .get(ix)
            .copied()
            .filter(|(start, _)| *start <= row)
    }
    pub(crate) fn threads(&self) -> impl Iterator<Item = (usize, CommentMarker)> + '_ {
        self.0.threads.iter().map(|(row, marker)| (*row, *marker))
    }
    // Mirrors VS Code's findNearestCommentThread and findNearestCommentingRange.
    // Threads stop at an edge, whereas eligible commenting ranges wrap.
    fn next_thread(
        &self,
        b: &crate::buffer::Buffer,
        at: usize,
        reverse: bool,
    ) -> Option<(usize, usize, usize)> {
        let row = b.row_col(at).0;
        let span = |n| {
            self.0
                .spans
                .get(&n)
                .copied()
                .unwrap_or_else(|| (b.pos(n, 0), b.pos(n, usize::MAX)))
        };
        if self.0.threads.contains_key(&row) {
            let (start, end) = span(row);
            if if reverse { start < at } else { start > at } {
                return Some((row, start, end));
            }
        }
        let (&n, _) = if reverse {
            self.0.threads.range(..row).next_back()
        } else {
            self.0.threads.range(row + 1..).next()
        }?;
        let (start, end) = span(n);
        Some((n, start, end))
    }
    fn next_range(&self, row: usize, reverse: bool) -> Option<usize> {
        let ranges = &self.0.ranges;
        if reverse {
            let index = ranges.partition_point(|(_, end)| *end < row);
            index
                .checked_sub(1)
                .and_then(|i| ranges.get(i))
                .or_else(|| ranges.last())
                .map(|r| r.1)
        } else {
            let index = ranges.partition_point(|(start, _)| *start <= row);
            ranges.get(index).or_else(|| ranges.first()).map(|r| r.0)
        }
    }
    #[cfg(test)]
    pub(crate) fn fixture(threads: &[(usize, CommentMarker)], ranges: &[(usize, usize)]) -> Self {
        Self::new(threads.iter().copied(), ranges.to_vec(), BTreeMap::new())
    }
}
pub(super) struct Projection {
    version: u64,
    language: String,
    seq: u64,
    gutter: CommentGutter,
}
impl App {
    fn valid_comment_projection(&self, ix: usize) -> Option<(&Path, &Projection)> {
        if !(self.trusted && self.has_folder && (ix == self.active || self.second == Some(ix))) {
            return None;
        }
        let doc = self.docs.get(ix)?;
        let path = doc.host_path()?;
        let data = self.extensions.views.comments.gutters.get(path)?;
        (data.version == doc.b.revision
            && data.language == self.extensions.language(doc)
            && !(data.gutter.0.ranges.is_empty() && data.gutter.0.threads.is_empty()))
        .then_some((path, data))
    }
    pub(crate) fn comment_gutter(&self, ix: usize) -> Option<CommentGutter> {
        self.valid_comment_projection(ix)
            .map(|(_, data)| data.gutter.clone())
    }
    pub(crate) fn comment_gutter_click(
        &mut self,
        ctx: &Context,
        ix: usize,
        first: usize,
        last: usize,
    ) {
        let Some((path, data)) = self.valid_comment_projection(ix) else {
            return;
        };
        let (start, end) = (first.min(last), first.max(last));
        if data.gutter.marker(start).is_none()
            || end >= self.docs[ix].b.lines()
            || (start != end && data.gutter.range(start).is_none_or(|(_, z)| end > z))
        {
            return;
        }
        self.view_intents(
            ctx,
            vec![json!({"op":"commentControl","action":"line","seq":data.seq,
            "path":path,"version":data.version,"language":data.language,"start":start,"end":end})],
        );
    }
    pub(crate) fn editor_comment_action(&mut self, ctx: &Context, action: crate::Action) {
        use crate::Action::*;
        let ix = self.current();
        if action == ReviewAdd
            && self.trusted
            && self.has_folder
            && self.extensions.running()
            && self.doc().host_path().is_some()
        {
            // The extension host owns the active selection (including UTF-16
            // columns), provider disambiguation and file-wide comments.
            self.view_intents(ctx, vec![json!({"op":"commentControl","action":"add"})]);
            return;
        }
        let Some(gutter) = self.comment_gutter(ix) else {
            self.notice("No review comments or commenting ranges in this file.");
            return;
        };
        let b = &self.docs[ix].b;
        let selection = b.primary();
        let row = b.row_col(selection.head).0;
        if action == ReviewFocus {
            let at = if gutter.0.threads.contains_key(&row) {
                Some(row)
            } else {
                gutter
                    .0
                    .spans
                    .range(..row)
                    .next_back()
                    .filter(|(_, (_, end))| b.row_col(*end).0 >= row)
                    .map(|(&n, _)| n)
            };
            if let Some(n) = at {
                self.comment_gutter_click(ctx, ix, n, n);
            } else {
                self.notice("No comment on this line.");
            }
            return;
        }
        let reverse = matches!(
            action,
            ReviewPreviousThread | ReviewPreviousCommented | ReviewPreviousRange
        );
        if matches!(action, ReviewNextRange | ReviewPreviousRange) {
            let Some(n) = gutter.next_range(b.row_col(selection.end()).0, reverse) else {
                self.notice("No commenting ranges in this file.");
                return;
            };
            self.remember();
            let d = &mut self.docs[ix];
            d.go(n, if reverse { usize::MAX } else { 0 });
            d.view.reveal_range(n, n, 2);
        } else if matches!(
            action,
            ReviewNextThread | ReviewPreviousThread | ReviewNextCommented | ReviewPreviousCommented
        ) {
            let at = if reverse {
                selection.start()
            } else {
                selection.end()
            };
            let Some((n, start, end)) = gutter.next_thread(b, at, reverse) else {
                return;
            };
            self.remember();
            let d = &mut self.docs[ix];
            d.b.set_cursor(start, false);
            d.b.set_cursor(end, true);
            d.view.reveal_range(n, d.b.row_col(end).0, 2);
            if matches!(action, ReviewNextThread | ReviewPreviousThread) {
                self.comment_gutter_click(ctx, ix, n, n);
            }
        }
        ctx.request_repaint();
    }
    pub(super) fn extension_comment_gutter_event(&mut self, v: &Value) {
        let Some((ix, _)) = self.extension_editor_target(v) else {
            return;
        };
        let d = &self.docs[ix];
        let Some(path) = d.host_path() else { return };
        let Some(seq) = v["seq"].as_u64().filter(|n| *n > 0) else {
            return;
        };
        let language = self.extensions.language(d);
        let views = &mut self.extensions.views.comments.gutters;
        if views.get(path).is_some_and(|p| p.seq >= seq) {
            return;
        }
        let Ok(rows) = Vec::<[usize; 2]>::deserialize(&v["markers"]) else {
            return;
        };
        let Ok(ranges) = Vec::<(usize, usize)>::deserialize(&v["ranges"]) else {
            return;
        };
        if rows.len() > 4096
            || ranges.len() > 4096
            || rows
                .iter()
                .any(|[row, kind]| *row >= d.b.lines() || *kind > 3)
            || ranges.iter().any(|(a, z)| a > z || *z >= d.b.lines())
        {
            return;
        }
        let threads = rows.iter().map(|[row, kind]| {
            (
                *row,
                match kind {
                    1 => CommentMarker::Unresolved,
                    2 => CommentMarker::Resolved,
                    3 => CommentMarker::Draft,
                    _ => CommentMarker::Comment,
                },
            )
        });
        let mut spans = BTreeMap::new();
        if let Some(data) = v["spans"].as_array() {
            if data.len() > 4096 {
                return;
            }
            for span in data {
                let Ok([row, col, last, end_col]) = <[usize; 4]>::deserialize(span) else {
                    continue;
                };
                let Some(start) = crate::lsp::completion::at_utf16(&d.b.rope, row, col) else {
                    continue;
                };
                let Some(end) = crate::lsp::completion::at_utf16(&d.b.rope, last, end_col) else {
                    continue;
                };
                if start <= end {
                    spans.insert(row, (start, end));
                }
            }
        }
        let gutter = CommentGutter::new(threads, ranges, spans);
        views.insert(
            path.to_owned(),
            Projection {
                version: d.b.revision,
                language,
                seq,
                gutter,
            },
        );
    }
    pub(super) fn extension_comment_gutter_retain(&mut self) {
        let docs = &self.docs;
        let active = self.active;
        let side = self.second;
        self.extensions.views.comments.gutters.retain(|p, _| {
            [Some(active), side]
                .into_iter()
                .flatten()
                .any(|ix| docs.get(ix).and_then(|d| d.host_path()) == Some(p))
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_uses_utf16_thread_spans_and_chords_skip_current_range() {
        use eframe::egui::{Event, Key, Modifiers, RawInput};
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.ts");
        let text = "first\n🙂start\nend\nunmarked\nnext\nlast";
        std::fs::write(&path, text).unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![path], None);
        app.trusted = true;
        app.welcome = false;
        app.prefs.auto_tools = false;
        let ix = app.current();
        app.extension_comment_gutter_event(&json!({
            "path":app.doc().host_path().unwrap(),
            "version":app.doc().b.revision,"seq":1,
            "markers":[[1,1],[4,2]],
            "spans":[[1,2,2,3],[4,0,4,4]],
            "ranges":[[0,2],[4,5]]
        }));
        let g = app.comment_gutter(ix).expect("current projection");
        assert_eq!(g.next_range(0, true), Some(5));
        assert_eq!(g.next_range(4, false), Some(0));
        assert_eq!(g.next_thread(&app.doc().b, 0, true), None);
        assert_eq!(g.next_thread(&app.doc().b, app.doc().b.len(), false), None);
        let send = |app: &mut App, key, modifiers| {
            let input = RawInput {
                focused: true,
                events: vec![
                    Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        repeat: false,
                        physical_key: Some(key),
                    },
                    Event::Key {
                        key,
                        modifiers,
                        pressed: false,
                        repeat: false,
                        physical_key: Some(key),
                    },
                ],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.keyboard(ctx));
        };
        let selection = |app: &App| {
            let b = &app.doc().b;
            let c = b.primary();
            b.rope.slice(c.start()..c.end()).to_string()
        };
        send(&mut app, Key::F10, Modifiers::ALT);
        assert_eq!(selection(&app), "start\nend");
        send(&mut app, Key::F10, Modifiers::ALT);
        assert_eq!(selection(&app), "next");
        send(&mut app, Key::F10, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(selection(&app), "start\nend");
        send(&mut app, Key::K, Modifiers::COMMAND);
        send(
            &mut app,
            Key::ArrowDown,
            Modifiers::COMMAND | Modifiers::ALT,
        );
        assert_eq!(app.doc().b.primary().head, app.doc().b.pos(4, 0));
        send(&mut app, Key::K, Modifiers::COMMAND);
        send(&mut app, Key::ArrowUp, Modifiers::COMMAND | Modifiers::ALT);
        assert_eq!(app.doc().b.primary().head, app.doc().b.pos(2, 3));
        assert_eq!(app.doc().b.cursors.len(), 1);
        assert_eq!(app.doc().b.text(), text);
        app.doc_mut().b.insert("changed");
        assert!(app.comment_gutter(ix).is_none());
    }
    #[test]
    fn marker_lookup_merges_ranges_and_prioritizes_review_threads() {
        let gutter = CommentGutter::fixture(
            &[
                (8, CommentMarker::Resolved),
                (12, CommentMarker::Unresolved),
            ],
            &[(7, 8), (2, 6), (12, 14), (12, 13)],
        );
        assert_eq!(gutter.marker(1), None);
        assert_eq!(gutter.range(5), Some((2, 8)));
        assert_eq!(gutter.marker(7), Some(CommentMarker::Add));
        assert_eq!(gutter.marker(8), Some(CommentMarker::Resolved));
        assert_eq!(gutter.marker(10), None);
        assert_eq!(gutter.range(12), Some((12, 14)));
        assert_eq!(gutter.threads().count(), 2);
    }
}
