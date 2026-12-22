//! Read-only comparisons of file, index and editor snapshots.
#[path = "diff_split.rs"]
mod split;
use crate::style::palette as colors;
use crate::{document::Doc, icons, style::*, syntax::Syntax};
use eframe::egui::{self, *};
use ropey::Rope;
use std::{borrow::Cow, collections::HashMap, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

const HEIGHT: f32 = 21.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Context(usize, usize),
    Removed(usize, Option<usize>),
    Inserted(usize, Option<usize>),
}

impl Row {
    fn line(self, side: usize) -> Option<usize> {
        match (self, side) {
            (Self::Context(a, _), 0) | (Self::Removed(a, _), 0) => Some(a),
            (Self::Context(_, b), 1) | (Self::Inserted(b, _), 1) => Some(b),
            _ => None,
        }
    }
}

// Find equal lines in order. Discarding common ends first makes a single
// edit cheap even in a long document. Use exact LCS for small gaps and
// split larger gaps at a shared line near the middle to bound memory.
fn align(
    a: &[Cow<'_, str>],
    b: &[Cow<'_, str>],
    mut i: usize,
    mut j: usize,
    matches: &mut Vec<(usize, usize)>,
    depth: usize,
) {
    let mut m = a.len();
    let mut n = b.len();
    while i < m && j < n && a[i] == b[j] {
        matches.push((i, j));
        i += 1;
        j += 1;
    }
    while i < m && j < n && a[m - 1] == b[n - 1] {
        m -= 1;
        n -= 1;
    }
    if i < m && j < n {
        let w = n - j + 1;
        let h = m - i + 1;
        if w.saturating_mul(h) <= 512 * 1024 {
            let mut lengths = vec![0u32; w * h];
            for x in (0..h - 1).rev() {
                for y in (0..w - 1).rev() {
                    let k = x * w + y;
                    lengths[k] = if a[i + x] == b[j + y] {
                        1 + lengths[k + w + 1]
                    } else {
                        lengths[k + w].max(lengths[k + 1])
                    };
                }
            }
            let (mut x, mut y) = (0, 0);
            while x + 1 < h && y + 1 < w {
                let k = x * w + y;
                if a[i + x] == b[j + y] {
                    matches.push((i + x, j + y));
                    x += 1;
                    y += 1;
                } else if lengths[k + w] >= lengths[k + 1] {
                    x += 1;
                } else {
                    y += 1;
                }
            }
        } else if depth < 24 {
            let mut positions = HashMap::new();
            for (y, line) in b.iter().enumerate().take(n).skip(j) {
                positions
                    .entry(line.as_ref())
                    .and_modify(|pos: &mut usize| {
                        if y.abs_diff((j + n) / 2) < pos.abs_diff((j + n) / 2) {
                            *pos = y;
                        }
                    })
                    .or_insert(y);
            }
            let anchor = (i..m)
                .filter_map(|x| positions.get(a[x].as_ref()).map(|&y| (x, y)))
                .min_by_key(|&(x, y)| x.abs_diff((i + m) / 2) + y.abs_diff((j + n) / 2));
            drop(positions);
            if let Some((x, y)) = anchor {
                align(&a[..x], &b[..y], i, j, matches, depth + 1);
                matches.push((x, y));
                align(&a[..m], &b[..n], x + 1, y + 1, matches, depth + 1);
            }
        }
    }
    matches.extend((m..a.len()).zip(n..b.len()));
}

fn lines(text: &Rope) -> Vec<Cow<'_, str>> {
    // Keep newline terminators so adding a final newline is a visible edit.
    text.lines()
        .filter(|s| s.len_bytes() != 0)
        .map(Cow::from)
        .collect()
}

pub struct Diff {
    text: [Rope; 2],
    syntax: [Syntax; 2],
    ext: String,
    rows: Vec<Row>,
    changes: Vec<usize>,
    current: usize,
    reveal: bool,
    added: usize,
    removed: usize,
    format_change: String,
    comparison_label: &'static str,
    pub(crate) title: String,
    split: split::Split,
}

impl Diff {
    pub fn open(doc: &Doc) -> Result<Self, String> {
        let disk = match &doc.path {
            Some(path) => Doc::open(path).map_err(|e| format!("Cannot compare with disk — {e}"))?,
            None => Doc::new(String::new(), "", None),
        };
        Self::compare(doc, disk)
    }
    pub fn compare(doc: &Doc, disk: Doc) -> Result<Self, String> {
        let mut format = Vec::new();
        if disk.b.crlf != doc.b.crlf && doc.path.is_some() {
            format.push(if doc.b.crlf {
                "LF → CRLF"
            } else {
                "CRLF → LF"
            });
        }
        if doc.encoding != disk.encoding {
            format.push(doc.encoding.label(doc.b.bom));
        } else if disk.b.bom != doc.b.bom {
            format.push(if doc.b.bom {
                "BOM added"
            } else {
                "BOM removed"
            });
        }
        let old = lines(&disk.b.rope);
        let new = lines(&doc.b.rope);
        let mut matches = Vec::new();
        align(&old, &new, 0, 0, &mut matches, 0);
        let removed = old.len() - matches.len();
        let added = new.len() - matches.len();
        let mut rows = Vec::with_capacity(old.len() + added);
        let mut changes = Vec::new();
        let (mut i, mut j) = (0, 0);
        matches.push((old.len(), new.len()));
        for (x, y) in matches {
            if i < x || j < y {
                changes.push(rows.len());
                rows.extend((i..x).map(|p| Row::Removed(p, (j + p - i < y).then_some(j + p - i))));
                rows.extend((j..y).map(|p| Row::Inserted(p, (i + p - j < x).then_some(i + p - j))));
            }
            if x < old.len() {
                rows.push(Row::Context(x, y));
            }
            i = x + 1;
            j = y + 1;
        }
        drop(old);
        Ok(Self {
            text: [disk.b.rope, doc.b.rope.clone()],
            syntax: Default::default(),
            ext: doc.ext.clone(),
            rows,
            changes,
            current: 0,
            reveal: true,
            added,
            removed,
            format_change: format.join("   "),
            comparison_label: "Disk   →   Editor",
            title: "Unsaved Changes".into(),
            split: Default::default(),
        })
    }

    pub(crate) fn git(
        after: &Doc,
        before: Doc,
        staged: bool,
        path: std::path::PathBuf,
    ) -> Result<Self, String> {
        let mut view = Self::compare(after, before)?;
        view.split.path = Some(path);
        view.split.ratio = 0.5;
        view.toggle_split();
        view.title = format!(
            "{} ({})",
            after.title,
            if staged { "Index" } else { "Working Tree" }
        );
        view.comparison_label = if staged {
            "HEAD   →   Index"
        } else {
            "Index   →   Working Tree"
        };
        Ok(view)
    }

    pub(crate) fn files(after: &Doc, before: Doc) -> Result<Self, String> {
        let mut diff = Self::compare(after, before)?;
        diff.split.ratio = 0.5;
        diff.toggle_split();
        diff.comparison_label = "Original   \u{2192}   Modified";
        Ok(diff)
    }

    pub(crate) fn proposed(after: &Doc, before: Doc) -> Result<Self, String> {
        let mut diff = Self::compare(after, before)?;
        diff.comparison_label = "Current   →   Proposed";
        Ok(diff)
    }

    fn toolbar(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal(|ui| {
            ui.set_height(34.);
            ui.spacing_mut().item_spacing.x = 7.;
            ui.add_space(8.);
            if self.changes.is_empty() {
                let message = if self.format_change.is_empty() {
                    "No changes"
                } else {
                    &self.format_change
                };
                ui.label(RichText::new(message).color(colors().dim));
            } else {
                if ui.available_width() > 435. {
                    ui.label(RichText::new(self.comparison_label).color(colors().dim));
                    ui.add_space(8.);
                }
                ui.label(RichText::new(format!("+{}", self.added)).color(colors().green));
                ui.label(RichText::new(format!("−{}", self.removed)).color(colors().red));
                if !self.format_change.is_empty() && ui.available_width() > 340. {
                    ui.label(RichText::new(&self.format_change).color(colors().dim));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                ui.add_space(6.);
                let close = btn(ui, icons::CLOSE, "Close Comparison");
                let count = self.changes.len();
                if count != 0 {
                    if btn(ui, icons::ARROW_DOWN, "Next Change") {
                        self.current = (self.current + 1) % count;
                        self.reveal = true;
                    }
                    if btn(ui, icons::ARROW_UP, "Previous Change") {
                        self.current = (self.current + count - 1) % count;
                        self.reveal = true;
                    }
                    if ui.available_width() > 66. {
                        ui.add_space(6.);
                        ui.label(
                            RichText::new(format!("{} of {count}", self.current + 1))
                                .color(colors().dim),
                        );
                    }
                }
                close
            })
            .inner
        })
        .inner
    }

    pub fn show(&mut self, ui: &mut Ui) -> bool {
        ui.painter()
            .rect_filled(ui.available_rect_before_wrap(), 0, colors().bg);
        let close = self.toolbar(ui);
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.cursor().min.y - 2.,
            Stroke::new(1.0_f32, colors().line),
        );
        let width = ui.available_width();
        let gutter = (self.rows.len().to_string().len().max(3) as f32) * 8. + 14.;
        let mut scroll = ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt("inline_diff");
        if self.reveal
            && let Some(&row) = self.changes.get(self.current)
        {
            scroll = scroll.vertical_scroll_offset(row.saturating_sub(4) as f32 * HEIGHT);
            self.reveal = false;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            scroll.show_rows(ui, HEIGHT, self.rows.len(), |ui, visible| {
                for side in 0..2 {
                    let mut lines = self.rows[visible.clone()]
                        .iter()
                        .filter_map(|row| row.line(side));
                    if let Some(start) = lines.next() {
                        let end = lines.next_back().unwrap_or(start) + 1;
                        self.syntax[side].update(
                            ui.ctx(),
                            &self.text[side],
                            0,
                            &self.ext,
                            start..end,
                        );
                    }
                }
                for index in visible {
                    self.paint_row(ui, index, width, gutter);
                }
            });
        });
        close
    }

    fn paint_row(&self, ui: &mut Ui, index: usize, width: f32, gutter: f32) {
        let row = self.rows[index];
        let (side, line, peer, sign, color, bg, strong) = match row {
            Row::Context(_, n) => (1, n, None, "", colors().dim, colors().bg, colors().bg),
            Row::Removed(n, p) => (
                0,
                n,
                p,
                "−",
                colors().red,
                colors().diff_removed,
                colors().diff_removed_text,
            ),
            Row::Inserted(n, p) => (
                1,
                n,
                p,
                "+",
                colors().green,
                colors().diff_added,
                colors().diff_added_text,
            ),
        };
        let text = source_line(&self.text[side], line);
        let emphasis = peer.map(|n| changed_bytes(&text, &source_line(&self.text[1 - side], n)));
        let spans = self.syntax[side].spans(line, &text);
        let mut job = egui::text::LayoutJob::default();
        let mut start = 0;
        for (end, fg) in spans.iter().copied().chain([(text.len(), colors().text)]) {
            let end = end.min(text.len());
            while start < end {
                let mut fmt = TextFormat::simple(FontId::monospace(14.), fg);
                let mut to = end;
                if let Some(range) = &emphasis {
                    if start < range.start {
                        to = to.min(range.start);
                    } else if start < range.end {
                        fmt.background = strong;
                        to = to.min(range.end);
                    }
                }
                job.append(&text[start..to], 0., fmt);
                start = to;
            }
        }
        if !matches!(row, Row::Context(..)) && line + 1 == self.text[side].len_lines() {
            job.append(
                "   No newline at end of file",
                0.,
                TextFormat::simple(FontId::proportional(12.), colors().dim),
            );
        }
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let pad = gutter * 2. + 34.;
        let (r, _) = ui.allocate_exact_size(
            vec2(width.max(pad + galley.size().x + 20.), HEIGHT),
            Sense::hover(),
        );
        let p = ui.painter();
        let mut fill = r;
        fill.max.x = fill.max.x.max(ui.clip_rect().max.x);
        p.rect_filled(fill, 0, bg);
        if !sign.is_empty() {
            p.rect_filled(Rect::from_min_size(r.min, vec2(3., HEIGHT)), 0, color);
        }
        let at = r.left_center();
        for side in 0..2 {
            if let Some(n) = row.line(side) {
                p.text(
                    at + vec2((side + 1) as f32 * gutter, 0.),
                    Align2::RIGHT_CENTER,
                    (n + 1).to_string(),
                    FontId::monospace(14.),
                    colors().dim,
                );
            }
        }
        p.text(
            at + vec2(gutter * 2. + 17., 0.),
            Align2::CENTER_CENTER,
            sign,
            FontId::monospace(15.),
            color,
        );
        p.galley(at + vec2(pad, -galley.size().y / 2.), galley, colors().text);
    }
}

fn source_line(text: &Rope, line: usize) -> String {
    let s = text.line(line);
    if s.len_chars() > 16384 {
        return format!("{}…", s.slice(..16384));
    }
    let mut s = s.to_string();
    if s.ends_with('\n') {
        s.pop();
    }
    s
}

fn changed_bytes(s: &str, other: &str) -> Range<usize> {
    let prefix = s
        .graphemes(true)
        .zip(other.graphemes(true))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    let suffix = s[prefix..]
        .graphemes(true)
        .rev()
        .zip(other[prefix..].graphemes(true).rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    prefix..s.len() - suffix
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn compare(old: &str, new: &str) -> Diff {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.rs");
        fs::write(&path, old).unwrap();
        let doc = Doc::new("sample.rs".into(), new, Some(path));
        Diff::open(&doc).unwrap()
    }

    #[test]
    fn compares_against_current_disk_and_never_edits_either_side() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.rs");
        fs::write(&path, "original\n").unwrap();
        let mut doc = Doc::open(&path).unwrap();
        doc.b.insert("first\n");
        fs::write(&path, "first\nexternal\n").unwrap();
        let diff = Diff::open(&doc).unwrap();
        assert_eq!(
            diff.rows,
            [
                Row::Context(0, 0),
                Row::Removed(1, Some(1)),
                Row::Inserted(1, Some(1))
            ]
        );
        assert_eq!(diff.changes, [1]);
        assert_eq!(doc.b.text(), "first\noriginal\n");
        assert!(doc.dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nexternal\n");
        fs::remove_file(path).unwrap();
        assert!(Diff::open(&doc).is_err());
    }

    #[test]
    fn empty_untitled_and_format_only_differences() {
        assert!(compare("", "").rows.is_empty());
        assert_eq!(compare("one\n", "").rows, [Row::Removed(0, None)]);
        let untitled = Doc::new("Untitled".into(), "one\ntwo", None);
        assert_eq!(Diff::open(&untitled).unwrap().added, 2);
        let format = compare("\u{feff}one\r\n", "one\n");
        assert!(format.changes.is_empty());
        assert_eq!(format.format_change, "CRLF → LF   BOM removed");
        assert_eq!(compare("one", "one\n").changes, [0]);
    }

    #[test]
    fn preserves_graphemes_and_handles_insertion_at_either_end() {
        for (old, new, changed) in [
            ("α red 🎨", "α blue 🎨", "red"),
            ("a\u{301}β", "aβ", "a\u{301}"),
            ("🧑‍💻", "🧑", "🧑‍💻"),
            ("abc", "ab", "c"),
            ("abc", "zabc", ""),
        ] {
            assert_eq!(&old[changed_bytes(old, new)], changed);
        }
    }

    #[test]
    fn sparse_edits_survive_large_repeated_blocks() {
        let mut old = String::new();
        let mut new = String::new();
        for i in 0..4000 {
            old.push_str("same\n");
            new.push_str(if matches!(i, 12 | 220 | 1500 | 3900) {
                "changed\n"
            } else {
                "same\n"
            });
        }
        let diff = compare(&old, &new);
        assert_eq!((diff.added, diff.removed, diff.changes.len()), (4, 4, 4));
        for side in 0..2 {
            assert!(
                diff.rows
                    .iter()
                    .filter_map(|row| row.line(side))
                    .eq(0..4000)
            );
        }
    }

    #[test]
    fn navigate_and_close_with_pointer() {
        let mut diff = compare("a\nb\nc\nd\n", "x\nb\nc\ny\n");
        let ctx = egui::Context::default();
        chrome(&ctx);
        let draw = |diff: &mut Diff, events: Vec<Event>| {
            let mut closed = false;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 360.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        closed = diff.show(ui);
                        assert!(ui.min_rect().height() <= 361.);
                    });
                },
            );
            closed
        };
        assert!(!draw(&mut diff, vec![]));
        let click = |diff: &mut Diff, x: f32| {
            let pos = pos2(x, 17.);
            let mut closed = false;
            for pressed in [true, false] {
                closed |= draw(
                    diff,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            closed
        };
        assert!(!click(&mut diff, 595.));
        assert_eq!(diff.current, 1);
        assert!(!click(&mut diff, 570.));
        assert_eq!(diff.current, 0);
        assert!(click(&mut diff, 621.));
    }
}
