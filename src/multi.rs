//! Search excerpts backed by the same documents as editor tabs. Edits are
//! in memory and go through each buffer's ordinary undo stack.
use crate::style::palette as ui_colors;
use crate::{document::Doc, icons as icon, project::Hit, style::*, syntax::Syntax};
use eframe::egui::{self, *};
use ropey::Rope;
use std::{
    collections::VecDeque,
    ops::Range,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_FILES: usize = 32;
const MAX_HITS: usize = 1000;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LINE: usize = 8192;
const HISTORY: usize = 64;

struct Line {
    number: usize,
    ranges: Vec<Range<usize>>,
    checked: bool,
}

struct File {
    doc: usize,
    path: PathBuf,
    revision: u64,
    lines: Vec<Line>,
    collapsed: bool,
    preview: Option<Preview>,
}

// Unlike the editor, two adjacent rows might be thousands of lines apart.
// Feed the regular syntax worker only the excerpts around the viewport.
struct Preview {
    rev: u64,
    sequence: u64,
    first: usize,
    text: Rope,
    syntax: Syntax,
}

impl File {
    fn current(&self, docs: &[Doc]) -> bool {
        docs.get(self.doc).is_some_and(|doc| {
            doc.path.as_ref() == Some(&self.path) && doc.b.revision == self.revision
        })
    }

    fn prepare(&mut self, ctx: &egui::Context, doc: &Doc, rows: &[Row], range: Range<usize>) {
        if self.preview.as_ref().is_none_or(|p| {
            p.rev != doc.b.revision
                || p.first > range.start
                || range.end > p.first + p.text.len_lines() - 1
        }) {
            let first = range.start.saturating_sub(12);
            let end = (range.end + 12).min(rows.len());
            let mut text = String::new();
            for row in &rows[first..end] {
                let number = match *row {
                    Row::Match(f, l) if f == rows[range.start].file() => Some(self.lines[l].number),
                    Row::Context(f, n) if f == rows[range.start].file() => Some(n),
                    _ => None,
                };
                if let Some(number) = number
                    && let Some(s) = line_text(doc, number)
                {
                    text.push_str(&s);
                }
                text.push('\n');
            }
            // Reuse a single worker while these excerpts are on screen. New
            // snapshots invalidate in-flight results even when scrolling
            // changes the excerpt range without changing the document.
            let (syntax, sequence) = self.preview.take().map_or_else(
                || (Syntax::default(), 0),
                |old| (old.syntax, old.sequence + 1),
            );
            self.preview = Some(Preview {
                rev: doc.b.revision,
                sequence,
                first,
                text: Rope::from_str(&text),
                syntax,
            });
        }
        let p = self.preview.as_mut().unwrap();
        let ext = if doc.title == "Cargo.lock" {
            "toml"
        } else {
            doc.ext.as_str()
        };
        p.syntax
            .update(ctx, &p.text, p.sequence, ext, 0..p.text.len_lines());
    }

    fn spans(&self, index: usize, text: &str) -> &[(usize, Color32)] {
        if let Some(p) = &self.preview
            && index >= p.first
        {
            p.syntax.spans(index - p.first, text)
        } else {
            &[]
        }
    }
}

#[derive(Clone, Copy)]
enum Row {
    Header(usize),
    Context(usize, usize),
    Match(usize, usize),
}
impl Row {
    fn file(self) -> usize {
        match self {
            Self::Header(f) | Self::Context(f, _) | Self::Match(f, _) => f,
        }
    }
}

// Each operation pushes one undo record per changed document. Alongside
// that history retain the exact search ranges invalidated by that edit.
struct FileEdit {
    file: usize,
    highlights: Vec<(usize, Vec<Range<usize>>)>,
}
type Edit = Vec<FileEdit>;

pub struct Multi {
    files: Vec<File>,
    rows: Vec<Row>,
    replacement: String,
    skipped: usize,
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    id: Id,
    root: PathBuf,
}

fn line_text(doc: &Doc, number: usize) -> Option<String> {
    let slice = doc.b.rope.get_line(number)?;
    if slice.len_chars() > MAX_LINE + 1 {
        return None;
    }
    let mut text = slice.to_string();
    if text.ends_with('\n') {
        text.pop();
    }
    (text.chars().count() <= MAX_LINE).then_some(text)
}

fn single_line(text: &str) -> bool {
    !text.contains([
        '\n', '\r', '\u{000b}', '\u{000c}', '\u{0085}', '\u{2028}', '\u{2029}',
    ])
}

impl Multi {
    pub fn contains(&self, doc: usize) -> bool {
        self.files.iter().any(|f| f.doc == doc)
    }
    pub fn set_replacement(&mut self, value: String) {
        self.replacement = value;
    }

    pub fn new(hits: &[Hit], docs: &mut Vec<Doc>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut files = Vec::new();
        let mut rows = Vec::new();
        let mut remaining = MAX_BYTES;
        let mut skipped = hits.len();
        let mut sorted: Vec<_> = hits.iter().take(MAX_HITS).collect();
        sorted.sort_unstable_by_key(|h| (&h.path, h.line, h.column));
        for group in sorted.chunk_by(|a, b| a.path == b.path).take(MAX_FILES) {
            let path = &group[0].path;
            let index = docs.iter().position(|doc| doc.path.as_ref() == Some(path));
            let idx = match index {
                Some(i) => i,
                None => {
                    if !path.metadata().is_ok_and(|m| m.len() <= remaining) {
                        continue;
                    }
                    let Ok(doc) = Doc::open(path) else { continue };
                    remaining = remaining.saturating_sub(doc.b.rope.len_bytes() as u64);
                    docs.push(doc);
                    docs.len() - 1
                }
            };
            let doc = &docs[idx];
            let mut lines = Vec::new();
            for matches in group.chunk_by(|a, b| a.line == b.line) {
                let number = matches[0].line;
                let Some(text) = line_text(doc, number) else {
                    continue;
                };
                if !matches[0].matches_line(&text) {
                    // Search runs against disk. Ignore results made stale
                    // by unsaved edits or external changes.
                    continue;
                }
                let mut ranges: Vec<_> = matches.iter().map(|h| h.column..h.end_column).collect();
                ranges.dedup();
                let length = text.chars().count();
                if ranges.iter().any(|r| r.start > r.end || r.end > length)
                    || ranges.windows(2).any(|p| p[0].end > p[1].start)
                {
                    continue;
                }
                skipped -= ranges.len();
                lines.push(Line {
                    number,
                    ranges,
                    checked: true,
                });
            }
            if lines.is_empty() {
                if index.is_none() {
                    docs.pop();
                }
                continue;
            }
            let f = files.len();
            rows.push(Row::Header(f));
            let mut next = 0;
            for (l, line) in lines.iter().enumerate() {
                if line.number > next {
                    rows.push(Row::Context(f, line.number - 1));
                }
                rows.push(Row::Match(f, l));
                next = line.number + 1;
                if next < doc.b.lines() && lines.get(l + 1).is_none_or(|n| n.number != next) {
                    rows.push(Row::Context(f, next));
                    next += 1;
                }
            }
            files.push(File {
                path: path.clone(),
                doc: idx,
                revision: doc.b.revision,
                lines,
                collapsed: false,
                preview: None,
            });
        }
        let mut root = files
            .first()
            .and_then(|f| f.path.parent())
            .map(PathBuf::from)
            .unwrap_or_default();
        for file in &files {
            while !file.path.starts_with(&root) && root.pop() {}
        }
        Self {
            root,
            files,
            rows,
            skipped,
            replacement: String::new(),
            undo: VecDeque::new(),
            redo: Vec::new(),
            id: Id::new(("project-excerpts", NEXT.fetch_add(1, Ordering::Relaxed))),
        }
    }

    fn current(&self, docs: &[Doc]) -> bool {
        self.files.iter().all(|f| f.current(docs))
    }

    fn remember(&mut self, edit: Edit) {
        if !edit.is_empty() {
            if self.undo.len() >= HISTORY {
                self.undo.pop_front();
            }
            self.undo.push_back(edit);
            self.redo.clear();
        }
    }

    fn edit_line(&mut self, docs: &mut [Doc], f: usize, l: usize, text: String) {
        let file = &mut self.files[f];
        if !file.current(docs) || !single_line(&text) || text.chars().count() > MAX_LINE {
            return;
        }
        let doc = &mut docs[file.doc];
        let line = &mut file.lines[l];
        let start = doc.b.pos(line.number, 0);
        let end = doc.b.pos(line.number, usize::MAX);
        doc.b.replace_ranges(vec![(start..end, text)]);
        if doc.b.revision != file.revision {
            file.revision = doc.b.revision;
            let old = std::mem::take(&mut line.ranges);
            self.remember(vec![FileEdit {
                file: f,
                highlights: vec![(l, old)],
            }]);
        }
    }

    fn replace(&mut self, docs: &mut [Doc]) {
        if !self.current(docs) || !single_line(&self.replacement) {
            return;
        }
        let mut edit = Vec::new();
        for (f, file) in self.files.iter_mut().enumerate() {
            let doc = &mut docs[file.doc];
            let mut ranges = Vec::new();
            let mut affected = Vec::new();
            for (l, line) in file.lines.iter().enumerate() {
                if line.checked && !line.ranges.is_empty() {
                    let start = doc.b.pos(line.number, 0);
                    let count = ranges.len();
                    for r in &line.ranges {
                        let range = (start + r.start)..(start + r.end);
                        if doc.b.rope.slice(range.clone()) != self.replacement.as_str() {
                            ranges.push((range, self.replacement.clone()));
                        }
                    }
                    if ranges.len() != count {
                        affected.push(l);
                    }
                }
            }
            if !ranges.is_empty() && doc.b.replace_ranges(ranges) && doc.b.revision != file.revision
            {
                file.revision = doc.b.revision;
                let highlights = affected
                    .into_iter()
                    .map(|l| (l, std::mem::take(&mut file.lines[l].ranges)))
                    .collect();
                edit.push(FileEdit {
                    file: f,
                    highlights,
                });
            }
        }
        self.remember(edit);
    }

    fn history(&mut self, docs: &mut [Doc], redo: bool) {
        if !self.current(docs) {
            return;
        }
        let Some(mut edit) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        }) else {
            return;
        };
        for entry in &mut edit {
            let file = &mut self.files[entry.file];
            let doc = &mut docs[file.doc];
            if redo {
                doc.b.redo();
            } else {
                doc.b.undo();
            }
            file.revision = doc.b.revision;
            for (l, ranges) in &mut entry.highlights {
                std::mem::swap(&mut file.lines[*l].ranges, ranges);
            }
        }
        if redo {
            self.undo.push_back(edit);
        } else {
            self.redo.push(edit);
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, docs: &mut [Doc]) {
        let current = self.current(docs);
        let mut count = 0;
        let mut selected = 0;
        for line in self.files.iter().flat_map(|f| f.lines.iter()) {
            count += line.ranges.len();
            if line.checked {
                selected += line.ranges.len();
            }
        }
        let input = self.id.with("replacement");
        let focused = ui.memory(|m| m.focused());
        if focused != Some(input)
            && focused.is_some_and(|id| {
                self.rows
                    .iter()
                    .enumerate()
                    .any(|(i, _)| id == self.id.with(i))
            })
        {
            if ui.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y)
            }) {
                self.history(docs, true);
            } else if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
                self.history(docs, false);
            }
        }
        // Match the native workbench's 26 px replace field and 25 px
        // action bar. Switch to two rows before the labels would collide.
        let two_rows = ui.available_width() < 650.;
        let (bar, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), if two_rows { 77. } else { 46. }),
            Sense::hover(),
        );
        let p = ui.painter_at(bar);
        p.rect_filled(bar, 0, ui_colors().bg);
        p.hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            Stroke::new(1.0_f32, ui_colors().line),
        );
        let y = bar.top() + if two_rows { 19. } else { 23. };
        let fold = self.files.iter().any(|file| !file.collapsed);
        let mut x = bar.right() - 23.;
        if action(
            ui,
            self.id.with("fold-all"),
            pos2(x, y),
            if fold { icon::COLLAPSE_ALL } else { "\u{eb95}" },
            if fold { "Collapse All" } else { "Expand All" },
            !self.files.is_empty(),
        ) {
            for file in &mut self.files {
                file.collapsed = fold;
            }
        }
        x -= 27.;
        if action(
            ui,
            self.id.with("redo"),
            pos2(x, y),
            "\u{ebb0}",
            "Redo",
            current && !self.redo.is_empty(),
        ) {
            self.history(docs, true);
        }
        x -= 25.;
        if action(
            ui,
            self.id.with("undo"),
            pos2(x, y),
            "\u{eae2}",
            "Undo",
            current && !self.undo.is_empty(),
        ) {
            self.history(docs, false);
        }
        x -= 20.;
        if !two_rows {
            p.vline(
                x,
                y - 8. ..=y + 8.,
                Stroke::new(1.0_f32, ui_colors().input_edge),
            );
        }
        let right = if two_rows { bar.right() - 15. } else { x - 13. };
        let edit_y = if two_rows { bar.top() + 54. } else { y };
        let button_width = if bar.width() >= 290. { 108. } else { 30. };
        let button = Rect::from_center_size(
            pos2(right - button_width / 2., edit_y),
            vec2(button_width, 26.),
        );
        let start = if two_rows {
            bar.left() + 15.
        } else {
            (button.left() - 365.).max(bar.left() + 244.)
        };
        let summary_right = if two_rows { x } else { start - 8. };
        let mut all = selected == count && count > 0;
        if check(
            ui,
            self.id.with("all"),
            pos2(bar.left() + 23., y),
            all,
            selected > 0 && selected < count,
            count > 0,
            "Select All Matches",
        ) {
            all = !all;
            for line in self.files.iter_mut().flat_map(|f| f.lines.iter_mut()) {
                line.checked = all;
            }
        }
        let files = self.files.len();
        let noun = if files == 1 { "file" } else { "files" };
        let label = if selected != count {
            format!("{selected} of {count} selected · {files} {noun}")
        } else if count == 1 {
            format!("1 result in {files} {noun}")
        } else {
            format!("{count} results in {files} {noun}")
        };
        let summary = Rect::from_min_max(
            pos2(bar.left() + 42., y - 12.),
            pos2(summary_right, y + 12.),
        );
        if summary.is_positive() {
            let title = if self.skipped > 0 {
                format!("{label}  {} {}", icon::WARNING, self.skipped)
            } else {
                label.clone()
            };
            let galley = ui
                .painter()
                .layout(title, FontId::proportional(13.), ui_colors().text, f32::INFINITY);
            p.with_clip_rect(summary).galley(
                summary.left_center() - vec2(0., galley.size().y * 0.5),
                galley,
                ui_colors().text,
            );
            let tooltip = if self.skipped > 0 {
                format!(
                    "{label}\n{} skipped. Lines may have changed, failed to open or exceeded the 32 file, 1,000 match or 16 MiB limit.",
                    self.skipped
                )
            } else {
                label
            };
            ui.interact(summary, self.id.with("summary"), Sense::hover())
                .on_hover_text(tooltip);
        }

        let field = Rect::from_min_max(
            pos2(start, edit_y - 13.),
            pos2(button.left() - 7., edit_y + 13.),
        );
        if !current {
            p.with_clip_rect(field).text(
                field.left_center(),
                Align2::LEFT_CENTER,
                "File changed. Run search again.",
                FontId::proportional(13.),
                ui_colors().orange,
            );
            return;
        }
        if field.width() < 40. {
            return;
        }
        let focus = ui.memory(|m| m.has_focus(input));
        p.rect_filled(field, 3, ui_colors().input_bg);
        p.rect_stroke(
            field,
            3,
            Stroke::new(1.0_f32, if focus { ui_colors().blue } else { ui_colors().input_edge }),
            StrokeKind::Inside,
        );
        ui.place(
            field,
            TextEdit::singleline(&mut self.replacement)
                .id(input)
                .font(FontId::proportional(13.))
                .desired_width(field.width())
                .char_limit(1024)
                .margin(Margin::symmetric(7, 0))
                .vertical_align(Align::Center)
                .frame(false)
                .hint_text(RichText::new("Replace").color(ui_colors().dim)),
        );
        let enabled = selected > 0;
        let resp = ui.interact(
            button,
            self.id.with("replace"),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let primary = enabled && !self.replacement.is_empty();
        let fill = match (enabled, primary, resp.hovered()) {
            (false, _, _) => ui_colors().line,
            (_, true, true) => ui_colors().button_hover,
            (_, true, false) => ui_colors().blue,
            (_, false, true) => ui_colors().hover,
            _ => ui_colors().input_bg,
        };
        p.rect_filled(button, 3, fill);
        let tint = if !enabled {
            ui_colors().dim
        } else if primary {
            ui_colors().strong
        } else {
            ui_colors().text
        };
        let compact = button_width < 40.;
        let title = if selected == count {
            "Replace All"
        } else {
            "Replace"
        };
        p.text(
            if compact {
                button.center()
            } else {
                button.left_center() + vec2(16., 0.)
            },
            Align2::CENTER_CENTER,
            icon::REPLACE_ALL,
            FontId::proportional(16.),
            tint,
        );
        if !compact {
            p.text(
                button.center() + vec2(10., 0.),
                Align2::CENTER_CENTER,
                title,
                FontId::proportional(13.),
                tint,
            );
        }
        if enabled {
            let verb = if self.replacement.is_empty() {
                "Delete"
            } else {
                "Replace"
            };
            let tooltip = format!(
                "{verb} {selected} selected matches in open editors\nCtrl+S saves all modified files"
            );
            if resp
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(tooltip)
                .clicked()
            {
                self.replace(docs);
            }
        }
    }

    /// Returns the selected source index with its cursor already positioned.
    pub fn show(&mut self, ui: &mut egui::Ui, docs: &mut [Doc]) -> Option<usize> {
        self.toolbar(ui, docs);
        if self.rows.is_empty() {
            ui.centered_and_justified(|ui| ui.label("No current matches to edit."));
            return None;
        }
        let mut jump = None;
        let (layout, height) = self.layout();
        let mut toggle = None;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(self.id)
            .show_viewport(ui, |ui, viewport| {
                let origin = ui.max_rect().min;
                let width = ui.available_width();
                ui.set_min_size(vec2(width, height + 16.));
                let start = layout.partition_point(|r| r.top + r.height < viewport.top());
                let end = layout.partition_point(|r| r.top - r.gap < viewport.bottom());
                let showing = &layout[start.min(end)..end];
                let mut spans = vec![usize::MAX..usize::MAX; self.files.len()];
                for row in showing {
                    let span = &mut spans[self.rows[row.index].file()];
                    span.start = span.start.min(row.index);
                    span.end = row.index + 1;
                }
                for (file, range) in self.files.iter_mut().zip(spans) {
                    if file.collapsed || range.is_empty() {
                        file.preview = None;
                        continue;
                    }
                    if let Some(doc) = docs.get(file.doc) {
                        file.prepare(ui.ctx(), doc, &self.rows, range);
                    }
                }
                for row in showing {
                    let index = row.index;
                    let kind = self.rows[index];
                    let f = kind.file();
                    let file = &self.files[f];
                    let Some(doc) = docs.get(file.doc) else {
                        continue;
                    };
                    let rect =
                        Rect::from_min_size(origin + vec2(0., row.top), vec2(width, row.height));
                    let id = self.id.with(index);
                    let gutter_x = rect.left() + 70.;
                    let x = gutter_x + 19.;
                    let y = rect.center().y;
                    let paint = ui.painter_at(rect);
                    if row.gap > 0. {
                        let top = rect.top() - row.gap * 0.5;
                        ui.painter().text(
                            pos2(gutter_x - 8., top),
                            Align2::CENTER_CENTER,
                            "\u{ea7c}",
                            FontId::proportional(14.),
                            ui_colors().dim,
                        );
                        ui.painter()
                            .hline(x..=rect.right() - 18., top, Stroke::new(1.0_f32, ui_colors().line));
                    }
                    match kind {
                        Row::Header(_) => {
                            let (fold, open) = header(ui, id, rect, file, doc, &self.root);
                            if fold {
                                toggle = Some(f)
                            }
                            if open {
                                let first = &file.lines[0];
                                jump = Some((
                                    file.doc,
                                    first.number,
                                    first.ranges.first().cloned().unwrap_or_default(),
                                ));
                            }
                        }
                        Row::Context(_, number) => {
                            let Some(text) = line_text(doc, number) else {
                                continue;
                            };
                            paint.text(
                                pos2(gutter_x, y),
                                Align2::RIGHT_CENTER,
                                (number + 1).to_string(),
                                FontId::monospace(14.),
                                ui_colors().line_number,
                            );
                            let g =
                                highlight(ui, &text, file.spans(index, &text), &[], false, true);
                            paint.galley(pos2(x, y - g.size().y * 0.5), g, ui_colors().dim);
                            if ui
                                .interact(rect, id.with("open-context"), Sense::click())
                                .on_hover_text("Open in Editor")
                                .clicked()
                            {
                                jump = Some((file.doc, number, 0..0));
                            }
                        }
                        Row::Match(_, l) => {
                            let current = file.current(docs);
                            let line = &file.lines[l];
                            let Some(mut text) = line_text(doc, line.number) else {
                                continue;
                            };
                            let focused = ui.memory(|m| m.has_focus(id));
                            let hover = ui.rect_contains_pointer(rect);
                            if focused || hover {
                                paint.rect_filled(
                                    rect,
                                    0,
                                    if focused {
                                        ui_colors().hover
                                    } else {
                                        ui_colors().menu
                                    },
                                );
                            }
                            let at = pos2(rect.left() + 23., y);
                            if line.ranges.is_empty() {
                                paint.text(
                                    at,
                                    Align2::CENTER_CENTER,
                                    icon::CHECK,
                                    FontId::proportional(16.),
                                    ui_colors().green,
                                );
                            }
                            let toggled = !line.ranges.is_empty()
                                && check(
                                    ui,
                                    id.with("include"),
                                    at,
                                    line.checked,
                                    false,
                                    current,
                                    "Include in Replace",
                                );
                            let number_rect = Rect::from_min_max(
                                pos2(rect.left() + 36., rect.top()),
                                pos2(gutter_x + 6., rect.bottom()),
                            );
                            let number = ui
                                .interact(number_rect, id.with("line"), Sense::click())
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Open in Editor");
                            paint.text(
                                pos2(gutter_x, y),
                                Align2::RIGHT_CENTER,
                                (line.number + 1).to_string(),
                                FontId::monospace(14.),
                                if focused || number.hovered() {
                                    ui_colors().strong
                                } else if line.checked {
                                    ui_colors().text
                                } else {
                                    ui_colors().dim
                                },
                            );
                            if number.clicked() {
                                jump = Some((
                                    file.doc,
                                    line.number,
                                    line.ranges.first().cloned().unwrap_or_default(),
                                ));
                            }
                            if rect.width() < 130. {
                                continue;
                            }
                            let field = Rect::from_min_max(
                                pos2(x, rect.top()),
                                pos2(rect.right() - 14., rect.bottom()),
                            );
                            let layout = |ui: &Ui, s: &str| {
                                highlight(
                                    ui,
                                    s,
                                    file.spans(index, s),
                                    &line.ranges,
                                    line.checked,
                                    false,
                                )
                            };
                            let galley = layout(ui, &text);
                            // Let TextEdit handle the full line, including clicks and
                            // selection. Move its left edge behind the clip rectangle
                            // when the first match would otherwise be off screen.
                            let offset =
                                excerpt_offset(ui, id, &galley, line, field.width(), focused);
                            let mut editor = field;
                            editor.min.x -= offset;
                            if offset > 0. {
                                paint.text(
                                    pos2(x - 9., y),
                                    Align2::CENTER_CENTER,
                                    "…",
                                    FontId::monospace(13.),
                                    ui_colors().dim,
                                );
                            }
                            let mut layouter = |ui: &Ui, value: &dyn TextBuffer, _: f32| {
                                if value.as_str() == galley.job.text {
                                    galley.clone()
                                } else {
                                    layout(ui, value.as_str())
                                }
                            };
                            let clip = ui.clip_rect();
                            ui.set_clip_rect(clip.intersect(field.expand(1.)));
                            let changed = ui
                                .place(
                                    editor,
                                    TextEdit::singleline(&mut text)
                                        .id(id)
                                        .desired_width(editor.width())
                                        .clip_text(true)
                                        .interactive(current)
                                        .char_limit(MAX_LINE)
                                        .frame(false)
                                        .vertical_align(Align::Center)
                                        .margin(Margin::ZERO)
                                        .font(FontId::monospace(14.))
                                        .layouter(&mut layouter),
                                )
                                .changed();
                            ui.set_clip_rect(clip);
                            if toggled {
                                self.files[f].lines[l].checked = !line.checked;
                            }
                            if changed {
                                self.edit_line(docs, f, l, text);
                            }
                        }
                    }
                }
            });
        if let Some(f) = toggle {
            self.files[f].collapsed = !self.files[f].collapsed;
        }
        jump.map(|(index, line, range)| {
            docs[index].jump_to(line, range.start, range.end);
            index
        })
    }

    fn layout(&self) -> (Vec<Placement>, f32) {
        let mut top = 0.;
        let mut last = None;
        let mut layout = Vec::with_capacity(self.rows.len());
        for (index, row) in self.rows.iter().enumerate() {
            let f = row.file();
            if self.files[f].collapsed && !matches!(row, Row::Header(_)) {
                continue;
            }
            let line = match *row {
                Row::Header(_) => None,
                Row::Match(_, l) => Some(self.files[f].lines[l].number),
                Row::Context(_, n) => Some(n),
            };
            let gap = if line.zip(last).is_some_and(|(n, prev)| n > prev + 1) {
                12.
            } else {
                0.
            };
            top += gap;
            let height = if line.is_none() { 32. } else { 21. };
            layout.push(Placement {
                index,
                top,
                height,
                gap,
            });
            top += height;
            last = line;
        }
        (layout, top)
    }
}

struct Placement {
    index: usize,
    top: f32,
    height: f32,
    gap: f32,
}

fn excerpt_offset(ui: &Ui, id: Id, galley: &Galley, line: &Line, width: f32, focused: bool) -> f32 {
    let Some(range) = line.ranges.first() else {
        return 0.;
    };
    let x = |n| galley.pos_from_cursor(egui::text::CCursor::new(n)).min.x;
    if galley.size().x <= width || x(range.end) <= width {
        return 0.;
    }
    let mut offset = (x(range.start) - width * 0.3)
        .max((x(range.end) - width + 10.).min(x(range.start)))
        .min(galley.size().x - width);
    if focused
        && let Some(cursor) = TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range())
    {
        offset = offset.min(x(cursor.primary.index) - 8.);
    }
    offset.max(0.).floor()
}

fn action(ui: &Ui, id: Id, at: Pos2, symbol: &str, hint: &str, enabled: bool) -> bool {
    let r = Rect::from_center_size(at, vec2(23., 23.));
    let resp = ui.interact(
        r,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if enabled && resp.hovered() {
        ui.painter().rect_filled(r, 4, ui_colors().hover);
    }
    ui.painter().text(
        at,
        Align2::CENTER_CENTER,
        symbol,
        FontId::proportional(16.),
        if enabled {
            ui_colors().text
        } else {
            ui_colors().dim
        },
    );
    enabled
        && resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked()
}

fn check(
    ui: &Ui,
    id: Id,
    at: Pos2,
    checked: bool,
    partial: bool,
    enabled: bool,
    hint: &str,
) -> bool {
    let hit = Rect::from_center_size(at, vec2(22., 20.));
    let response = ui.interact(
        hit,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = enabled && response.hovered();
    let r = Rect::from_center_size(at, vec2(14., 14.));
    let p = ui.painter();
    p.rect_filled(
        r,
        2,
        if hover {
            ui_colors().hover
        } else if checked || partial {
            ui_colors().input_bg
        } else {
            ui_colors().bg
        },
    );
    p.rect_stroke(
        r,
        2,
        Stroke::new(1.0_f32, if hover { ui_colors().blue } else { ui_colors().input_edge }),
        StrokeKind::Inside,
    );
    if checked || partial {
        let color = if hover { ui_colors().strong } else { ui_colors().text };
        if partial {
            p.hline(at.x - 4. ..=at.x + 4., at.y, Stroke::new(1.4_f32, color));
        } else {
            p.text(
                at,
                Align2::CENTER_CENTER,
                icon::CHECK,
                FontId::proportional(14.),
                color,
            );
        }
    }
    enabled
        && response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint)
            .clicked()
}

fn header(
    ui: &Ui,
    id: Id,
    rect: Rect,
    file: &File,
    doc: &Doc,
    base: &std::path::Path,
) -> (bool, bool) {
    let paint = ui.painter_at(rect);
    let at = rect.left_center();
    let mut left = rect;
    left.max.x = rect.left() + 36.;
    let mut right = rect;
    right.min.x = left.max.x;
    let fold = ui
        .interact(left, id.with("fold"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if file.collapsed { "Expand" } else { "Collapse" });
    let open = ui
        .interact(right, id.with("open"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(file.path.display().to_string());
    let hover = fold.hovered() || open.hovered();
    paint.rect_filled(
        rect,
        0,
        if hover {
            ui_colors().hover
        } else {
            ui_colors().menu
        },
    );
    paint.hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0_f32, ui_colors().menu),
    );
    paint.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, ui_colors().menu),
    );
    paint.text(
        at + vec2(23., 0.),
        Align2::CENTER_CENTER,
        if file.collapsed {
            icon::CHEVRON_RIGHT
        } else {
            icon::CHEVRON_DOWN
        },
        FontId::proportional(16.),
        ui_colors().text,
    );
    paint_file(&paint, at + vec2(45., 0.), &file.path, 18.);
    let count = file.lines.iter().map(|l| l.ranges.len()).sum::<usize>();
    let badge = count.to_string();
    let width = (badge.len() as f32 * 7. + 10.).max(18.);
    let count_at = rect.right_center() - vec2(47. + width / 2., 0.);
    paint.rect_filled(
        Rect::from_center_size(count_at, vec2(width, 17.)),
        8,
        ui_colors().input_edge,
    );
    paint.text(
        count_at,
        Align2::CENTER_CENTER,
        badge,
        FontId::proportional(12.),
        ui_colors().strong,
    );
    paint.text(
        rect.right_center() - vec2(23., 0.),
        Align2::CENTER_CENTER,
        icon::GO_TO_FILE,
        FontId::proportional(16.),
        if hover { ui_colors().text } else { ui_colors().dim },
    );
    let mut label = right;
    label.min.x = at.x + 61.;
    label.max.x = count_at.x - width / 2. - 12.;
    if label.is_positive() {
        let p = paint.with_clip_rect(label);
        let title = if doc.dirty() {
            format!("{}  {}", doc.title, icon::CIRCLE_FILLED)
        } else {
            doc.title.clone()
        };
        let name = p.text(
            label.left_center(),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(13.),
            ui_colors().strong,
        );
        if let Some(parent) = file
            .path
            .parent()
            .and_then(|path| path.strip_prefix(base).ok())
        {
            let width = (label.right() - name.right() - 11.).max(0.);
            let mut s = parent.to_string_lossy().replace('\\', "/");
            while !s.is_empty()
                && p.layout_no_wrap(s.clone(), FontId::proportional(12.), ui_colors().dim)
                    .size()
                    .x
                    > width
            {
                let Some((_, tail)) = s.trim_start_matches("…/").split_once('/') else {
                    s.clear();
                    break;
                };
                s = format!("…/{tail}");
            }
            if !s.is_empty() {
                p.text(
                    name.right_center() + vec2(11., 0.),
                    Align2::LEFT_CENTER,
                    s,
                    FontId::proportional(12.),
                    ui_colors().dim,
                );
            }
        }
    }
    (fold.clicked(), open.clicked())
}

// The buffer indexes Unicode scalars and the tokenizer returns UTF-8 byte
// offsets. Merge both streams while retaining a 1:1 mapping for TextEdit.
fn highlight(
    ui: &Ui,
    text: &str,
    spans: &[(usize, Color32)],
    ranges: &[Range<usize>],
    checked: bool,
    dim: bool,
) -> std::sync::Arc<Galley> {
    let mut job = egui::text::LayoutJob::default();
    let tint = |c: Color32| if dim { c.lerp_to_gamma(ui_colors().bg, 0.27) } else { c };
    let mut colors = spans.iter().peekable();
    let mut matches = ranges.iter().peekable();
    let mut prev = None;
    let mut start = 0;
    for (column, (byte, _)) in text.char_indices().enumerate() {
        while colors.peek().is_some_and(|(to, _)| *to <= byte) {
            colors.next();
        }
        while matches.peek().is_some_and(|r| r.end <= column) {
            matches.next();
        }
        let matched = matches.peek().is_some_and(|r| r.start <= column);
        let foreground = tint(colors.peek().map_or(ui_colors().text, |(_, c)| *c));
        let color = if matched && checked {
            ui_colors().strong
        } else {
            foreground
        };
        let background = if matched && checked {
            ui_colors().find_match
        } else if matched {
            ui_colors().inactive_selection
        } else {
            Color32::TRANSPARENT
        };
        if prev
            .as_ref()
            .is_some_and(|p: &TextFormat| p.color == color && p.background == background)
        {
            continue;
        }
        if let Some(fmt) = prev.take() {
            job.append(&text[start..byte], 0., fmt);
        }
        start = byte;
        prev = Some(TextFormat {
            background,
            ..TextFormat::simple(FontId::monospace(14.), color)
        });
    }
    let fmt = prev.unwrap_or_else(|| TextFormat::simple(FontId::monospace(14.), ui_colors().text));
    job.append(&text[start..], 0., fmt);
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Project;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn setup() -> (tempfile::TempDir, Vec<Hit>, Vec<Doc>) {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("first.txt");
        fs::write(&one, "before\r\nα foo foo\r\nafter\r\nfoo").unwrap();
        fs::write(dir.path().join("second.txt"), "foo\n").unwrap();
        let mut p = Project::new(dir.path().to_owned());
        p.search("foo", false, true, true);
        let started = Instant::now();
        while p.indexing || p.searching || p.git_busy {
            assert!(started.elapsed() < Duration::from_secs(10));
            p.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(p.hits.len(), 4);
        (dir, p.hits, vec![Doc::open(&one).unwrap()])
    }

    #[test]
    fn edits_across_documents_undo_together_without_writes() {
        let (dir, hits, mut docs) = setup();
        let mut m = Multi::new(&hits, &mut docs);
        assert_eq!(docs.len(), 2);
        assert_eq!(m.files[0].lines.len(), 2);
        m.files[0].lines[1].checked = false;
        m.replacement = "ββ".to_owned();
        m.replace(&mut docs);
        assert_eq!(docs[0].b.encoded(), "before\r\nα ββ ββ\r\nafter\r\nfoo");
        assert_eq!(docs[1].b.text(), "ββ\n");
        assert!(docs.iter().all(Doc::dirty));
        m.history(&mut docs, false);
        assert!(docs.iter().all(|d| !d.dirty()));
        assert_eq!(m.files[0].lines[0].ranges, [2..5, 6..9]);
        m.history(&mut docs, true);
        assert_eq!(docs[1].b.text(), "ββ\n");
        m.edit_line(&mut docs, 0, 1, "manually edited".into());
        assert_eq!(docs[0].b.text(), "before\nα ββ ββ\nafter\nmanually edited");
        m.history(&mut docs, false);
        m.history(&mut docs, false);
        assert!(docs.iter().all(|d| !d.dirty()));
        assert_eq!(
            fs::read_to_string(dir.path().join("second.txt")).unwrap(),
            "foo\n"
        );
    }

    #[test]
    fn stale_matches_cannot_overwrite_open_edits() {
        let (_dir, hits, mut docs) = setup();
        docs[0].b.replace_range(7, 8, "edited");
        let mut m = Multi::new(&hits, &mut docs);
        assert_eq!(m.skipped, 2);
        docs[1].b.insert("changed");
        m.replacement = "replace".into();
        m.replace(&mut docs);
        assert_eq!(docs[1].b.text(), "changedfoo\n");
        assert!(docs[0].b.text().ends_with("after\nfoo"));
    }

    #[test]
    fn fold_replace_and_undo_preserve_selected_lines() {
        let (_dir, hits, mut docs) = setup();
        let mut m = Multi::new(&hits, &mut docs);
        m.set_replacement("bar".into());
        let ctx = egui::Context::default();
        chrome(&ctx);
        let draw = |m: &mut Multi, docs: &mut [Doc], events: Vec<Event>| {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 500.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        assert_eq!(m.show(ui, docs), None);
                    });
                },
            );
        };
        draw(&mut m, &mut docs, vec![]);
        let click = |m: &mut Multi, docs: &mut [Doc], pos: Pos2| {
            for pressed in [true, false] {
                draw(
                    m,
                    docs,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            draw(m, docs, vec![]);
        };
        click(&mut m, &mut docs, pos2(23., 110.)); // Deselect line two.
        assert!(!m.files[0].lines[0].checked);
        click(&mut m, &mut docs, pos2(23., 62.)); // Collapse first file.
        assert!(m.files[0].collapsed);
        assert!(m.files[0].preview.is_none());
        click(&mut m, &mut docs, pos2(741., 23.)); // Replace.
        assert_eq!(docs[0].b.text(), "before\nα foo foo\nafter\nbar");
        assert_eq!(docs[1].b.text(), "bar\n");
        click(&mut m, &mut docs, pos2(827., 23.)); // Undo.
        assert!(docs.iter().all(|d| !d.dirty()));
    }

    #[test]
    fn narrow_row_reveals_and_edits_first_distant_match() {
        let (_dir, hits, mut docs) = setup();
        let mut m = Multi::new(&hits, &mut docs);
        let file = &mut m.files[0];
        let doc = &mut docs[file.doc];
        let text = format!("{}foo{}", "α".repeat(150), "β".repeat(180));
        doc.b.replace_range(doc.b.pos(1, 0), doc.b.pos(1, 9), &text);
        file.revision = doc.b.revision;
        file.lines[0].ranges = std::iter::once(150..153).collect();
        let ctx = egui::Context::default();
        chrome(&ctx);
        let mut draw = |events: Vec<Event>| {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 360.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        assert_eq!(m.show(ui, &mut docs), None);
                        assert!(ui.min_rect().width() <= 341.);
                    });
                },
            );
        };
        draw(vec![]);
        // The first result should appear 30% into the editable area even
        // with a long Unicode prefix. Click at the start of the match.
        let pos = pos2(160., 140.);
        for pressed in [true, false] {
            draw(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        draw(vec![Event::Text("!".into())]);
        assert_eq!(docs[m.files[0].doc].b.line(1), text.replace("foo", "!foo"));
    }

    #[test]
    fn excerpt_panel_renders_editable_rows() {
        let (_dir, hits, mut docs) = setup();
        let mut m = Multi::new(&hits, &mut docs);
        let ctx = egui::Context::default();
        chrome(&ctx);
        for width in [900., 340.] {
            let frame = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        assert_eq!(m.show(ui, &mut docs), None);
                    });
                },
            );
            assert!(!frame.shapes.is_empty());
        }
    }
}
