use crate::style::palette as colors;
use crate::{document::Doc, lsp::Diagnostic, style::*, syntax::LineStyles};
use eframe::egui::{
    self,
    text::{CCursor, LayoutJob},
    *,
};
use std::{collections::VecDeque, ops::Range, sync::Arc, time::Duration};
use syntect::highlighting::FontStyle;
use unicode_width::UnicodeWidthChar;

#[path = "editor_comments.rs"]
mod comments;
#[path = "folding.rs"]
mod folding;
#[path = "injections.rs"]
mod injections;
#[path = "minimap.rs"]
mod minimap;
#[path = "scrolling.rs"]
mod scrolling;

// Durations stay fixed across displays. The frame clock only changes sampling.
const GLIDE: f64 = 8. / 120.;
const TYPE: f64 = 12. / 120.;
fn ease(t: f64) -> f32 {
    1. - (1. - t.clamp(0., 1.) as f32).powi(3)
}

fn blink(phase: f64, motion: bool) -> f32 {
    if !motion {
        return if phase < 0.53 { 1. } else { 0. };
    }
    if phase < 0.53 {
        1. - ease((phase - 0.45) / 0.08)
    } else {
        ease((phase - 0.98) / 0.08)
    }
}

/// Keep recent input at its final glyph position. Only a translucent
/// accent fades, so repeated keys and rapid updates never rerasterize text.
struct TypeMark {
    range: Range<usize>,
    at: f64,
}
#[derive(Default)]
struct Typing {
    marks: VecDeque<TypeMark>,
    revision: u64,
}
impl Typing {
    fn update(
        &mut self,
        b: &crate::buffer::Buffer,
        now: f64,
        at: f64,
        typed: usize,
        enabled: bool,
    ) {
        let caret = b.primary();
        if !enabled
            || !caret.is_empty()
            || b.cursors.len() != 1
            || !(1..=4).contains(&typed)
            || !(0.0..TYPE).contains(&(now - at))
        {
            self.marks.clear();
            return;
        }
        while self.marks.front().is_some_and(|mark| now - mark.at >= TYPE) {
            self.marks.pop_front();
        }
        let end = caret.head;
        if self.revision == b.revision
            && self
                .marks
                .back()
                .is_some_and(|m| m.at == at && m.range.end == end)
        {
            return;
        }
        let start = end.saturating_sub(typed);
        if self.revision.checked_add(1) != Some(b.revision)
            || self.marks.back().is_some_and(|m| m.range.end != start)
        {
            self.marks.clear();
        }
        self.revision = b.revision;
        if start == end || b.rope.char_to_line(start) != b.rope.char_to_line(end) {
            self.marks.clear();
            return;
        }
        if self.marks.len() == 8 {
            self.marks.pop_front();
        }
        self.marks.push_back(TypeMark {
            range: start..end,
            at,
        });
    }
    fn paint(&self, row: &Row, p: &Painter, height: f32, now: f64) {
        if self.marks.is_empty() {
            return;
        }
        let tint = colors().link.lerp_to_gamma(colors().cursor, 0.28);
        let y = row.origin.y;
        for mark in &self.marks {
            if mark.range.start < row.start || mark.range.end > row.end {
                continue;
            }
            let age = ((now - mark.at) / TYPE).clamp(0., 1.) as f32;
            let alpha = (1. - age).powi(2) * (1. + 2. * age);
            let x = row.x(mark.range.start);
            let end = row.x(mark.range.end);
            if end <= x {
                continue;
            }
            let rect = Rect::from_min_max(pos2(x, y + 1.), pos2(end, y + height - 1.));
            p.rect_filled(rect, 1, tint.gamma_multiply(0.105 * alpha));
            p.hline(
                x..=end,
                y + height - 1.5,
                Stroke::new(1f32, tint.gamma_multiply(0.25 * alpha)),
            );
        }
        p.ctx().request_repaint();
    }
}

fn next_blink(elapsed: f64, motion: bool) -> f64 {
    let phase = (elapsed - 0.42).max(0.) % 1.06;
    let delay = (0.42 - elapsed).max(0.);
    if !motion {
        return delay + 0.53 - phase % 0.53;
    }
    if phase < 0.45 {
        delay + 0.45 - phase
    } else if (0.53..0.98).contains(&phase) {
        0.98 - phase
    } else {
        0.
    }
}

#[derive(Clone, Copy)]
pub struct PointerTarget {
    pub point: Pos2,
    pub rect: Rect,
    pub row: usize,
    pub column: usize,
    pub start: usize,
    pub end: usize,
    pub definition: bool,
}

#[derive(Default)]
pub struct View {
    pub(crate) preview: Option<crate::preview::State>,
    pub(crate) markdown_tab: bool,
    pub reveal: bool,
    requested_range: Option<(usize, usize, u8)>,
    pub page: usize,
    pub sticky: bool,
    folds: folding::Model,
    scroll: Vec2,
    target: Vec2,
    caret: Option<Pos2>,
    origin: Pos2,
    since: f64,
    pub input_time: f64,
    pub typed: usize,
    typing: Typing,
    pub screen_cursor: Pos2,
    pub(crate) viewport: Option<Rect>,
    pub(crate) code: Option<Rect>,
    pub pointer: Option<PointerTarget>,
    pub(crate) breakpoint: Option<usize>,
    pub(crate) comments: comments::State,
    pub(crate) highlights:crate::document_highlights::State,
    pub(crate) annotations:crate::annotations::State,
    zones: Option<injections::Zones>,
    pub ime: String,
    last_size: f32,
    advance: f32,
    minimap: minimap::Minimap,
    matches: MatchRows,
    bars: scrolling::State,
    cached: RowCache,
}
impl View {
    pub(crate) fn external_reload(&mut self) {
        // Keep the viewport, but never reuse stale shaped rows, annotations,
        // cursor interpolation or fold coordinates for the replaced text.
        self.cached=Default::default();
        self.folds=Default::default();
        self.caret=None;
        self.pointer=None;
        self.input_time=0.;
        self.typed=0;
        self.typing=Default::default();
        self.highlights=Default::default();
        self.annotations=Default::default();
        self.ime.clear();
        self.requested_range=None;
    }

    /// Return the exact device-independent bounds of a rendered text span,
    /// including tabs and fallback glyphs. Offscreen rows have no popup.
    pub(crate) fn text_rect(&self, start: usize, end: usize) -> Option<Rect> {
        let row = self
            .cached
            .rows
            .iter()
            .find(|r| r.start <= start && start <= r.end)?;
        let h = (self.last_size * 1.38).round().max(1.);
        // The text shaper snaps individual glyphs to subpixels. For a
        // fixed-width run anchor the widget to the unrounded column,
        // rounding only once. Keep measured advances for fallback fonts.
        let x = |p: usize| {
            let measured = row.x(p);
            if row.spans.is_empty() && row.source.is_ascii() && self.advance > 0. {
                let col = row.offsets[p.clamp(row.start, row.end) - row.start];
                let projected = row.origin.x + (self.advance * col as f32).round();
                if (projected - measured).abs() <= 1.5 {
                    return projected;
                }
            }
            measured
        };
        let rect = Rect::from_min_max(pos2(x(start), row.origin.y), pos2(x(end), row.origin.y + h));
        self.code.filter(|body| body.intersects(rect)).map(|_| rect)
    }
    #[cfg(feature = "visual-tests")]
    pub(crate) fn settled(&self) -> bool {
        self.requested_range.is_none() && (self.scroll - self.target).length() < 0.2
    }

    // A symbol or line picker scrolls without disturbing undo or selection.
    pub(crate) fn navigation_scroll(&self) -> Vec2 {
        self.target
    }
    pub(crate) fn restore_navigation_scroll(&mut self, target: Vec2) {
        self.reveal = false;
        self.requested_range = None;
        self.target = target;
    }

    /// VS Code TextEditorRevealType. End row is inclusive. This scrolls
    /// without touching the document's selection, carets or undo state.
    pub fn reveal_range(&mut self, start_row: usize, end_row: usize, mode: u8) {
        self.requested_range = Some((start_row.min(end_row), end_row.max(start_row), mode));
        self.reveal = false;
    }

    pub(crate) fn visible_editor_rows(&self) -> impl Iterator<Item=usize> + '_ {
        let bottom=self.code.map_or(f32::INFINITY, |rect|rect.bottom());
        self.cached.rows.iter().take_while(move |r|r.origin.y<bottom).map(|r|r.number)
    }

    pub(crate) fn semantic_rows(&self, caret: usize) -> Range<usize> {
        let rows=&self.cached.rows;
        match (rows.front(),rows.back()) {
            (Some(a),Some(b)) => a.number..b.number.saturating_add(1),
            _=>caret..caret.saturating_add(1),
        }
    }

    pub(crate) fn scope_headers(&self, row: usize) -> Vec<usize> {
        self.folds.scope_headers(row)
    }
    pub(crate) fn fold(
        &mut self,
        ctx: &Context,
        b: &mut crate::buffer::Buffer,
        ext: &str,
        action: crate::Action,
    ) {
        use crate::Action::*;
        use folding::Op;
        let op = match action {
            Fold => Op::Fold,
            Unfold => Op::Unfold,
            ToggleFold => Op::Toggle,
            FoldAll => Op::All(true),
            UnfoldAll => Op::All(false),
            FoldRecursively => Op::Recursive(true),
            UnfoldRecursively => Op::Recursive(false),
            FoldComments => Op::Comments,
            FoldRegions => Op::Regions(true),
            UnfoldRegions => Op::Regions(false),
            ToggleRecursive => Op::ToggleRecursive,
            FoldAllExcept => Op::Except(true),
            UnfoldAllExcept => Op::Except(false),
            ToggleImports => Op::Imports,
            GotoParentFold => Op::Parent,
            GotoPreviousFold => Op::Previous,
            GotoNextFold => Op::Next,
            CreateManualFold => Op::Manual(true),
            RemoveManualFold => Op::Manual(false),
            FoldLevel1 => Op::Level(1),
            FoldLevel2 => Op::Level(2),
            FoldLevel3 => Op::Level(3),
            FoldLevel4 => Op::Level(4),
            FoldLevel5 => Op::Level(5),
            FoldLevel6 => Op::Level(6),
            FoldLevel7 => Op::Level(7),
            _ => return,
        };
        let height = (self.last_size * 1.38).round().max(1.);
        let top = self.zones.as_ref().map_or_else(||(self.scroll.y / height).floor() as usize,|z|z.line(self.scroll.y));
        let anchor = self.folds.logical(top);
        self.folds.command(ctx, b, ext, op);
        self.bars.cancel();
        // Keep the viewport anchored to its first visible logical row even
        // when ranges above the viewport are opened or closed.
        let shift = (self.folds.visual(anchor) as f32 - top as f32) * height;
        self.scroll.y += shift;
        self.target.y += shift;
        self.reveal = true;
        ctx.request_repaint();
    }
    pub(crate) fn add_vertical(&self, b: &mut crate::buffer::Buffer, delta: isize) {
        self.folds.add_vertical(b, delta);
    }
    pub(crate) fn reveal_cursors(&mut self, b: &crate::buffer::Buffer, follow_last: bool) {
        self.folds.reveal_cursors(b);
        if follow_last && let Some(last) = b.cursors.last() {
            let row = b.rope.char_to_line(last.head);
            self.reveal_range(row, row, 0);
        }
    }
    pub(crate) fn move_vertical(&self, b: &mut crate::buffer::Buffer, delta: isize, extend: bool) {
        self.folds.navigate_vertical(b, delta, extend);
    }
    pub(crate) fn move_horizontal(
        &self,
        b: &mut crate::buffer::Buffer,
        right: bool,
        extend: bool,
        word: bool,
    ) {
        self.folds.navigate_horizontal(b, right, extend, word);
    }
    fn animate(&mut self, goal: Pos2, now: f64, enabled: bool) -> Pos2 {
        let last = self.caret.unwrap_or(goal);
        if last != goal {
            self.origin = self.origin.lerp(last, ease((now - self.since) / GLIDE));
            self.since = now;
        }
        if self.caret.is_none()
            || !enabled
            || (last.y - goal.y).abs() > 0.5
            || self.origin.distance(goal) > 108.
        {
            self.origin = goal
        }
        self.caret = Some(goal);
        self.origin.lerp(goal, ease((now - self.since) / GLIDE))
    }
}
pub struct Options<'a> {
    pub size: f32,
    pub active: bool,
    pub overlay: bool,
    pub peek_height: f32,
    pub peek_preview: Option<Range<usize>>,
    pub motion: bool,
    pub block: bool,
    pub minimap: bool,
    pub numbers: bool,
    pub relative: bool,
    pub inline_diagnostics: bool,
    pub debug: crate::debug::Gutter,
    pub comments: Option<crate::extensions::CommentGutter>,
    pub matches: &'a [Range<usize>],
    pub diagnostics: &'a [Diagnostic],
}
#[derive(Default)]
struct RowCache {
    font: Option<Arc<Galley>>,
    tab: usize,
    diff: bool,
    theme: u64,
    rows: VecDeque<Row>,
}

impl RowCache {
    fn begin(
        &mut self,
        ui: &Ui,
        size: f32,
        tab: usize,
        diff: bool,
        visible: Range<usize>,
    ) -> VecDeque<Row> {
        // egui 0.33 recreates its galley cache whenever the font atlas resets.
        // A live probe in that cache also tracks the context, size and DPI.
        let font =
            ui.painter()
                .layout_no_wrap("M".to_owned(), FontId::monospace(size), colors().text);
        let mut rows = std::mem::take(&mut self.rows);
        let theme = crate::theme::current_id();
        if self.tab != tab
            || self.theme != theme
            || self.diff != diff
            || !self.font.as_ref().is_some_and(|f| Arc::ptr_eq(f, &font))
        {
            rows.clear();
        }
        self.theme = theme;
        self.font = Some(font);
        self.tab = tab;
        self.diff = diff;
        while rows.front().is_some_and(|r| r.number < visible.start) {
            rows.pop_front();
        }
        while rows.back().is_some_and(|r| r.number >= visible.end) {
            rows.pop_back();
        }
        rows
    }

    fn finish(&mut self, mut rows: VecDeque<Row>) {
        // Limit retained geometry per document, including expanded tab glyphs.
        // A huge line can still be displayed without being held by a hidden tab.
        let mut glyphs = 0;
        let count = rows
            .iter()
            .take(128)
            .take_while(|r| {
                glyphs += r.galley.job.text.len();
                glyphs <= 8192
            })
            .count();
        rows.truncate(count);
        if rows.capacity() > 256 {
            rows.shrink_to(128);
        }
        self.rows = rows;
    }
}

/// One overview marker per logical line. Avoid re-querying the rope for
/// every match on each caret blink and animation frame.
#[derive(Default)]
struct MatchRows {
    revision: u64,
    source: Vec<Range<usize>>,
    rows: Vec<usize>,
}
impl MatchRows {
    fn update(&mut self, b: &crate::buffer::Buffer, all: &[Range<usize>]) {
        let matches = &all[..all.len().min(10_000)];
        if matches.is_empty() {
            if !self.source.is_empty() {
                *self = Self::default();
            }
            return;
        }
        if self.revision == b.revision && self.source == matches {
            return;
        }
        self.revision = b.revision;
        self.source.clear();
        self.source.extend_from_slice(matches);
        self.rows.clear();
        let mut next = 0;
        for m in matches {
            if m.start < next || m.start >= b.len() {
                continue;
            }
            let n = b.rope.char_to_line(m.start);
            self.rows.push(n);
            next = b.rope.line_to_char(n + 1);
        }
    }
}

fn diagnostic_underline(p: &Painter, start: f32, end: f32, y: f32, color: Color32, hint: bool) {
    let left = start.max(p.clip_rect().left());
    let right = end.min(p.clip_rect().right());
    if left >= right {
        return;
    }
    if hint {
        for i in 0..3 {
            let x = left + 1. + i as f32 * 3.;
            if x < right {
                p.circle_filled(pos2(x, y), 0.9, color);
            }
        }
    } else {
        let steps = ((right - left) / 2.).ceil() as usize;
        let points = (0..=steps)
            .map(|i| {
                pos2(
                    (left + i as f32 * 2.).min(right),
                    y + if i % 2 == 0 { 0. } else { -1.65 },
                )
            })
            .collect::<Vec<_>>();
        p.add(Shape::line(points, Stroke::new(1.05_f32, color)));
    }
}

fn diagnostic_color(d: &Diagnostic) -> Color32 {
    match d.severity {
        1 => colors().red,
        2 => colors().orange,
        3 => colors().link,
        _ => colors().dim,
    }
}

fn line_number(n: usize, current: usize, relative: bool) -> usize {
    if relative && n != current {
        n.abs_diff(current)
    } else {
        n + 1
    }
}

struct Row {
    number: usize,
    decoration_revision: u64,
    marks: Vec<Mark>,
    revision: u64,
    len: usize,
    skip: usize,
    source: String,
    styles: LineStyles,
    indent: usize,
    label: Option<(usize, bool, Arc<Galley>)>,
    galley: Arc<Galley>,
    offsets: Vec<usize>,
    spans: Vec<injections::Span>,
    layout_key: (u64,u64),
    start: usize,
    end: usize,
    origin: Pos2,
}
impl Row {
    /// An edit on an earlier row can shift character indices without
    /// invalidating this row's source, shaped glyphs, tab stops or columns.
    /// A line count change or overlapping edit takes the normal read path.
    fn rebase(&mut self, b: &crate::buffer::Buffer) -> bool {
        let Some(changes) = b.changes_since(self.revision) else {
            return false;
        };
        let mut start = self.start;
        let mut end = self.end;
        for edit in changes {
            if self.number < edit.first {
                continue;
            }
            if edit.before != edit.after || self.number <= edit.before {
                return false;
            }
            let (Some(a), Some(z)) = (
                start.checked_add_signed(edit.char_delta),
                end.checked_add_signed(edit.char_delta),
            ) else {
                return false;
            };
            start = a;
            end = z;
        }
        self.start = start;
        self.end = end;
        self.revision = b.revision;
        true
    }
    fn number_label(&mut self, p: &Painter, number: usize, active: bool, size: f32) -> Arc<Galley> {
        if let Some((old, was_active, g)) = &self.label
            && *old == number
            && *was_active == active
        {
            return g.clone();
        }
        let color = if active {
            colors().active_number
        } else {
            colors().line_number
        };
        let label = p.layout_no_wrap(number.to_string(), FontId::monospace(size), color);
        self.label = Some((number, active, label.clone()));
        label
    }
    fn x(&self, p: usize) -> f32 {
        let idx = p.clamp(self.start, self.end) - self.start;
        self.origin.x
            + self
                .galley
                .pos_from_cursor(CCursor::new(self.offsets[idx]))
                .min
                .x
    }
    fn hit(&self, pos: Pos2) -> usize {
        let ix = self.galley.cursor_from_pos(pos - self.origin).index;
        if let Some(at)=self.spans.iter().find_map(|s|s.hit(ix)){return at;}
        let mut col = self
            .offsets
            .partition_point(|&c| c < ix)
            .min(self.offsets.len() - 1);
        if col > 0 && self.offsets[col].saturating_sub(ix) > ix - self.offsets[col - 1] {
            col -= 1
        }
        self.start + col
    }

    fn symbol(&self, rope: &ropey::Rope, point: Pos2, height: f32) -> Option<PointerTarget> {
        // The nearest caret can sit just after the character under the mouse.
        // Use the galley's actual glyph boundaries, including expanded tabs.
        if point.x < self.origin.x || point.x >= self.x(self.end) {
            return None;
        }
        let mut at = self.hit(point);
        if at > self.start && self.x(at) > point.x {
            at -= 1;
        }
        let identifier = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        if at >= self.end || !identifier(rope.char(at)) {
            return None;
        }
        let mut start = at;
        let mut end = at + 1;
        while start > self.start && at - start < 256 && identifier(rope.char(start - 1)) {
            start -= 1;
        }
        while end < self.end && end - start < 256 && identifier(rope.char(end)) {
            end += 1;
        }
        if end - start >= 256 || rope.char(start).is_numeric() {
            return None;
        }
        let row = rope.char_to_line(at);
        Some(PointerTarget {
            point,
            rect: Rect::from_min_max(
                pos2(self.x(start), self.origin.y),
                pos2(self.x(end), self.origin.y + height),
            ),
            row,
            column: at - rope.line_to_char(row),
            start,
            end,
            definition: false,
        })
    }
    fn highlight(&self, p: &Painter, r: Range<usize>, h: f32, c: Color32) {
        if r.start > self.end || r.end <= self.start || r.is_empty() {
            return;
        }
        let a = self.x(r.start);
        let b = self.x(r.end) + if r.end > self.end { 6. } else { 0. };
        p.rect_filled(
            Rect::from_min_size(pos2(a, self.origin.y), vec2((b - a).max(1.), h)),
            0,
            c,
        );
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Face {
    color: Option<Color32>,
    italic: bool,
    bold: bool,
    underline: bool,
    strike: bool,
    opacity: f32,
}
impl Default for Face {
    fn default() -> Self {
        Self {
            color: None,
            italic: false,
            bold: false,
            underline: false,
            strike: false,
            opacity: 1.,
        }
    }
}

#[derive(PartialEq)]
struct Mark {
    range: Range<usize>,
    face: Face,
    background: Option<Color32>,
    whole_line: bool,
}

// Store intersections on cached rows. A fresh extension response can update
// styles without changing text, while an edit must retire old ranges at once.
fn marks_for_line(
    sets: &[crate::decorations::Set],
    revision: u64,
    line: Range<usize>,
    visible: Range<usize>,
) -> Vec<Mark> {
    let mut marks = Vec::new();
    for set in sets.iter().filter(|s| s.version == revision) {
        let face = Face {
            color: set.color,
            italic: set.italic,
            bold: set.bold,
            underline: set.underline,
            strike: set.strike,
            opacity: set.opacity,
        };
        let background = set.background.map(|c| c.gamma_multiply(set.opacity));
        let end = set.ranges.partition_point(|r| r.start <= line.end);
        let mut last_end = visible.start;
        for r in &set.ranges[..end] {
            if set.whole_line {
                if r.end > line.start || r.start >= line.start {
                    marks.push(Mark {
                        range: visible.clone(),
                        face,
                        background,
                        whole_line: true,
                    });
                    break;
                }
            } else {
                // In one decoration type, overlapping ranges have one effect.
                let start = r.start.max(last_end);
                let end = r.end.min(visible.end);
                if end <= start {
                    continue;
                }
                marks.push(Mark {
                    range: start..end,
                    face,
                    background,
                    whole_line: false,
                });
                last_end = end;
                if last_end >= visible.end {
                    break;
                }
            }
        }
    }
    marks
}

fn glyph_faces(visible: Range<usize>, marks: &[Mark]) -> Vec<Face> {
    if marks.is_empty() {
        return Vec::new();
    }
    let mut faces = vec![Face::default(); visible.len()];
    for mark in marks {
        let face = mark.face;
        for dst in &mut faces[mark.range.start - visible.start..mark.range.end - visible.start] {
            dst.color = face.color.or(dst.color);
            dst.italic |= face.italic;
            dst.bold |= face.bold;
            dst.underline |= face.underline;
            dst.strike |= face.strike;
            dst.opacity *= face.opacity;
        }
    }
    faces
}

struct LineFormat {
    size: f32,
    height: f32,
    tab: usize,
    diff: bool,
    bold: FontId,
}

fn layout(
    ui: &Ui,
    s: &str,
    styles: &LineStyles,
    faces: &[Face],
    format: &LineFormat,
    mut runs:injections::Runs<'_>,
) -> (Arc<Galley>, Vec<usize>,Vec<injections::Span>) {
    let mut job = LayoutJob::default();
    let mut offsets = vec![0];
    let (mut width, mut idx) = (0, 0);
    let mut temp = String::with_capacity(s.len());
    let mut style = (colors().editor_fg, Face::default());
    let base = if format.diff {
        match s.chars().next() {
            Some('+') => colors().green,
            Some('-') => colors().red,
            Some('@') => colors().link,
            _ => colors().editor_fg,
        }
    } else {
        colors().editor_fg
    };
    let mut it = styles.spans.iter().peekable();
    let mut fonts = styles.fonts.iter().peekable();
    let push = |j: &mut LayoutJob, t: &str, (fg, face): (Color32, Face)| {
        let color = face.color.unwrap_or(fg).gamma_multiply(face.opacity);
        let stroke = Stroke::new(1.0_f32, color);
        j.append(
            t,
            0.,
            TextFormat {
                font_id: if face.bold {
                    format.bold.clone()
                } else {
                    FontId::monospace(format.size)
                },
                line_height: Some(format.height),
                color,
                italics: face.italic,
                underline: if face.underline { stroke } else { Stroke::NONE },
                strikethrough: if face.strike { stroke } else { Stroke::NONE },
                ..Default::default()
            },
        );
    };
    for (column, (i, c)) in s.char_indices().enumerate() {
        if runs.pending(column) {
            if !temp.is_empty() {push(&mut job,&temp,style);temp.clear();}
            runs.insert(&mut job,format,column,&mut idx,&mut offsets[column]);
        }
        while it.peek().is_some_and(|(end, _)| *end <= i) {
            it.next();
        }
        let color = it.peek().map_or(base, |(_, c)| *c);
        let mut face = faces.get(column).copied().unwrap_or_default();
        while fonts.peek().is_some_and(|(range, _)| range.end <= i) {
            fonts.next();
        }
        if let Some((range, flags)) = fonts.peek()
            && range.start <= i
        {
            face.italic |= flags.contains(FontStyle::ITALIC);
            face.bold |= flags.contains(FontStyle::BOLD);
            face.underline |= flags.contains(FontStyle::UNDERLINE);
        }
        let next = (color, face);
        if next != style && !temp.is_empty() {
            push(&mut job, &temp, style);
            temp.clear()
        }
        style = next;
        if c == '\t' {
            let n = format.tab - width % format.tab;
            temp.extend(std::iter::repeat_n(' ', n));
            width += n;
            idx += n;
        } else {
            temp.push(c);
            width += c.width().unwrap_or(1);
            idx += 1;
        }
        offsets.push(idx);
    }
    push(&mut job, &temp, style);
    let col=offsets.len()-1;
    if runs.pending(col){runs.insert(&mut job,format,col,&mut idx,&mut offsets[col]);}
    (ui.fonts_mut(|f| f.layout_job(job)), offsets,runs.finish())
}
// Monaco's typical half-width glyph, line number and decoration columns.
// See Microsoft Code - OSS editor/common/config/editorOptions.ts (MIT).
const SCROLLBAR: f32 = 14.;
const MINI_GUTTER: f32 = 8.;

fn gutter_width(lines: usize, cw: f32, line_height: f32) -> f32 {
    let digits = (lines.ilog10() + 1).max(3);
    line_height + (digits as f32 * cw).round() + 26.
}

fn minimap_width(remaining: f32, cw: f32) -> f32 {
    (((remaining - SCROLLBAR - 2.) / (cw + 1.)).floor().max(0.) + MINI_GUTTER).min(120.)
}

// A TextFormat line_height changes egui's row box without centering its
// baseline. Align code and line labels to the same measured baseline.
fn baseline(y: f32, h: f32, size: f32, g: &Galley) -> f32 {
    let Some(row) = g.rows.first() else {
        return y;
    };
    let Some(glyph) = row.glyphs.first() else {
        return y;
    };
    y + (h * 0.5 + size * 0.32).round() - row.pos.y - glyph.pos.y
}

fn guides(rows: &VecDeque<Row>, current: usize, tab: usize) -> Vec<(usize, bool)> {
    let mut levels: Vec<_> = rows.iter().map(|r| (r.indent / tab, false)).collect();
    // Blank rows inside one indented region retain their guide columns.
    let mut start = 0;
    while start < rows.len() {
        if !rows[start].source.trim().is_empty() {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < rows.len() && rows[end].source.trim().is_empty() {
            end += 1;
        }
        let before = start.checked_sub(1).map(|i| levels[i].0);
        let after = levels.get(end).map(|l| l.0);
        let level = match (before, after) {
            (Some(a), Some(b)) => a.min(b),
            _ => before.or(after).unwrap_or_default(),
        };
        levels[start..end].fill((level, false));
        start = end;
    }
    if let Some(&(level, _)) = levels.get(current)
        && level > 0
    {
        for (_, active) in levels[..current]
            .iter_mut()
            .rev()
            .take_while(|(l, _)| *l >= level)
        {
            *active = true;
        }
        for (_, active) in levels[current..]
            .iter_mut()
            .take_while(|(l, _)| *l >= level)
        {
            *active = true;
        }
    }
    levels
}

struct Occurrence {
    needle: String,
    len: usize,
    word: bool,
}
pub(crate) fn highlight_word(b:&crate::buffer::Buffer)->Option<String>{
    Some(Occurrence::new(&b.rope,b.primary())?.needle)
}
fn identifier(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$')
}
impl Occurrence {
    fn new(rope: &ropey::Rope, cursor: crate::buffer::Cursor) -> Option<Self> {
        let (mut start, mut end) = (cursor.start(), cursor.end());
        let word = cursor.is_empty();
        if word {
            while start > 0 && end - start <= 128 && identifier(rope.char(start - 1)) {
                start -= 1;
            }
            while end < rope.len_chars() && end - start <= 128 && identifier(rope.char(end)) {
                end += 1;
            }
        }
        let len = end - start;
        if !(1..=128).contains(&len) {
            return None;
        }
        let needle = rope.slice(start..end).to_string();
        if needle.trim().is_empty()
            || needle.contains('\n')
            || (word
                && (needle.starts_with(char::is_numeric)
                    || matches!(
                        needle.as_str(),
                        "if" | "else"
                            | "for"
                            | "while"
                            | "fn"
                            | "const"
                            | "let"
                            | "var"
                            | "function"
                            | "class"
                            | "return"
                            | "import"
                            | "export"
                            | "pub"
                            | "mut"
                            | "use"
                    )))
        {
            return None;
        }
        Some(Self { needle, len, word })
    }
    fn paint(&self, row: &Row, p: &Painter, height: f32) {
        let mut pos = row.start;
        let mut byte = 0;
        let color = if self.word {
            colors().word_highlight
        } else {
            colors().selection_highlight
        };
        for (i, s) in row.source.match_indices(&self.needle).take(128) {
            if self.word
                && (row.source[..i].ends_with(identifier)
                    || row.source[i + s.len()..].starts_with(identifier))
            {
                continue;
            }
            pos += row.source[byte..i].chars().count();
            row.highlight(p, pos..pos + self.len, height, color);
            pos += self.len;
            byte = i + s.len();
        }
    }
}

pub fn show(ui: &mut Ui, doc: &mut Doc, opt: Options) -> Response {
    let (area, response) = ui.allocate_exact_size(
        ui.available_size().max(vec2(1., 1.)),
        Sense::click_and_drag(),
    );
    // Keep the overview ruler inside the workbench's 1px editor border.
    let area = Rect::from_min_max(
        area.min,
        pos2((area.right() - 1.).max(area.left() + 1.), area.bottom()),
    );
    let ctx = ui.ctx();
    let (now, dt, mouse, mods) = ui.input(|s| {
        (
            s.time,
            s.stable_dt.min(0.1),
            s.pointer.interact_pos(),
            s.modifiers,
        )
    });
    let b = &mut doc.b;
    let v = &mut doc.view;
    let h = (opt.size * 1.38).round();
    let cw = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(opt.size), 'M'));
    v.advance = cw;
    v.folds.update(ctx, b, &doc.ext);
    let (row, col) = b.row_col(b.primary().head);
    if v.reveal || v.last_size != opt.size {
        v.folds.reveal(row);
    }
    if let Some((first, last, _)) = v.requested_range {
        v.folds.reveal(first);
        v.folds.reveal(last);
    }
    let logical_lines = b.lines();
    let lines = v.folds.total(logical_lines);
    let normal_gutter = if opt.numbers {
        gutter_width(logical_lines, cw, h)
    } else {
        16.
    };
    // Code - OSS reserves 24px, sharing 11px with folding when enabled.
    let extra = match (opt.comments.is_some(), opt.numbers) {
        (true, true) => 13.,
        (true, false) => 24.,
        _ => 0.,
    };
    let gutter = normal_gutter + extra;
    let number_edge = area.left() + normal_gutter - if opt.numbers { 26. } else { 0. };
    let map = if opt.minimap && area.width() > 600. {
        minimap_width(area.width() - gutter, cw)
    } else {
        0.
    };
    let body = Rect::from_min_max(
        pos2(area.left() + gutter, area.top()),
        pos2(
            (area.right() - map - SCROLLBAR).max(area.left() + gutter + 1.),
            area.bottom(),
        ),
    );
    v.viewport = Some(Rect::from_min_max(area.min, body.max));
    v.code = Some(body);
    v.annotations.rebase(b);
    let layers=v.annotations.layers(b.revision,mods.ctrl&&mods.alt);
    let zones=injections::Zones::new(&layers,&v.folds,opt.size,h);
    if let Some(old)=v.zones.take() && v.last_size==opt.size && v.scroll.y>0. {
        let anchor=old.line(v.scroll.y);
        let shift=zones.top(anchor)-old.top(anchor);
        v.scroll.y+=shift;
        v.target.y+=shift;
    }
    let max_scroll = ((lines as f32 - 1.) * h + zones.extra()).max(0.);
    v.page = (area.height() / h).floor().max(1.) as usize;
    let rail_h=if lines>1 && zones.extra()>0.{max_scroll/(lines-1) as f32}else{h};
    let rails = scrolling::Layout::new(area, body, map, rail_h, lines);
    let track = v
        .bars
        .interact(&response, rails, now, &mut v.scroll, &mut v.target);
    if v.last_size != opt.size {
        v.reveal = true;
        v.last_size = opt.size;
    }
    if let Some((first, last, mode)) = v.requested_range.take() {
        let top = zones.top(v.folds.visual(first.min(logical_lines - 1)));
        let bottom = zones.top(v.folds.visual(last.min(logical_lines - 1)))+h;
        let height = area.height();
        let outside = top < v.target.y || bottom > v.target.y + height;
        v.target.y = match mode {
            1 | 2 if mode == 1 || outside => top + ((bottom - top - height) * 0.5).min(0.),
            3 => top,
            _ if top < v.target.y || bottom - top >= height => top,
            _ if bottom > v.target.y + height => bottom - height,
            _ => v.target.y,
        };
        v.reveal = false;
    }
    if v.reveal {
        let y = zones.top(v.folds.visual(row));
        let pinned = if v.sticky {
            v.folds.sticky_rows(v.folds.visual(row), 0., 5).0.len()
        } else {
            0
        };
        let margin = ((pinned.max(2) as f32) * h).min((area.height() - h).max(0.) / 2.);
        if y < v.target.y + margin || y + h > v.target.y + area.height() - margin {
            v.target.y = if (y - v.target.y).abs() > area.height() * 1.25 {
                y - area.height() * 0.43
            } else if y < v.target.y + margin {
                y - margin
            } else {
                y + h - area.height() + margin
            };
        }
        let start = b.rope.line_to_char(row);
        let width = if col < 16384 {
            b.rope
                .slice(start..b.primary().head)
                .chars()
                .fold(0, |x, c| {
                    x + if c == '\t' {
                        b.tab_size - x % b.tab_size
                    } else {
                        c.width().unwrap_or(1)
                    }
                })
        } else {
            col
        };
        let x = width as f32 * cw;
        if x < v.target.x {
            v.target.x = x - 4. * cw
        }
        if x + cw > v.target.x + body.width() {
            v.target.x = x - body.width() + 5. * cw
        }
        v.reveal = false;
    }
    v.target.y = v.target.y.clamp(0., max_scroll);
    v.scroll.y = v.scroll.y.clamp(0., max_scroll);
    v.target.x = v.target.x.clamp(0., b.rope.len_chars() as f32 * cw);
    v.scroll.x = v.scroll.x.clamp(0., b.rope.len_chars() as f32 * cw);
    if v.bars
        .transition(now, &mut v.scroll, v.target, body.size(), opt.motion)
    {
        ctx.request_repaint();
    }
    let first = zones.line(v.scroll.y).min(lines-1);
    let last = if zones.extra()>0. {(zones.line(v.scroll.y+area.height())+3).min(lines)}else{(first+v.page+3).min(lines)};
    let first = first.min(last);
    let offset = body.min - v.scroll;
    let p = ui.painter().with_clip_rect(area);
    let text = p.with_clip_rect(body);
    let peek = opt
        .peek_preview
        .as_ref()
        .map(|_| crate::theme::current().language);
    p.rect_filled(area, 0, peek.map_or(colors().bg, |p| p.peek_bg));
    let (pinned, push) = if v.sticky {
        v.folds
            .sticky_rows(first, zones.fraction(v.scroll.y,first), (v.page / 3).min(5))
    } else {
        (vec![], 0.)
    };
    let pins_height = h * (pinned.len() as f32 - push);
    doc.syntax.update_viewport(
        ctx,
        &b.rope,
        b.revision,
        &doc.ext,
        crate::syntax::Viewport {
            rows: first..last,
            total: lines,
            generation: if v.folds.folded() {
                v.folds.generation()
            } else {
                0
            },
            pinned: &pinned,
        },
        |visual| v.folds.logical(visual),
    );
    let diff = doc.ext == "diff";
    let mut rows = v.cached.begin(
        ui,
        opt.size,
        b.tab_size,
        diff,
        v.folds.logical(first)..v.folds.logical(last),
    );
    let skip_for = |len: usize| {
        // Minified input only pays for columns around the viewport.
        if len > 4096 {
            ((v.scroll.x / cw) as usize).saturating_sub(100).min(len)
        } else {
            0
        }
    };
    let family = FontFamily::Name("mono-bold".into());
    let bold = if ui.fonts(|f| f.families().contains(&family)) {
        FontId::new(opt.size, family)
    } else {
        FontId::monospace(opt.size)
    };
    let format = LineFormat {
        size: opt.size,
        height: h,
        tab: b.tab_size,
        diff,
        bold,
    };
    let shape = |source: &str, styles: &LineStyles, visible: Range<usize>, marks: &[Mark]| {
        let runs=injections::Runs::new(&layers,visible.clone());
        let faces = glyph_faces(visible, marks);
        let (galley, offsets,spans) = layout(ui, source, styles, &faces, &format,runs);
        let indent = galley.job.text.bytes().take_while(|c| *c == b' ').count();
        (galley, offsets, indent,spans)
    };
    let layout_key=|range| {
        let ghost=layers.ghost_for(&range).map_or(0,|g|g.key);
        let hints=if layers.key>0 && !layers.hints_for(range).1.is_empty(){layers.key}else{0};
        (hints,ghost)
    };
    let mut max_x = 0f32;
    for projected in first..last {
        let n = v.folds.logical(projected);
        let ix = projected - first;
        while rows.get(ix).is_some_and(|r| r.number < n) {
            rows.remove(ix);
        }
        if let Some(r) = rows.get_mut(ix).filter(|r| r.number == n) {
            let mut changed = false;
            let scrolled = r.skip != skip_for(r.len);
            let update = r.revision != b.revision || scrolled;
            if update && (scrolled || !r.rebase(b)) {
                let line = b.rope.line(n);
                r.revision = b.revision;
                r.len = line.len_chars() - usize::from(n + 1 < logical_lines);
                r.skip = skip_for(r.len);
                let end = (r.skip + 4096).min(r.len);
                let start = b.rope.line_to_char(n);
                r.start = start + r.skip;
                r.end = start + end;
                let slice = line.slice(r.skip..end);
                if slice != r.source.as_str() {
                    r.source = slice.to_string();
                    changed = true;
                }
            }
            if update || r.decoration_revision != doc.decoration_revision {
                r.decoration_revision = doc.decoration_revision;
                let start = r.start - r.skip;
                let marks = marks_for_line(
                    &doc.decorations,
                    b.revision,
                    start..start + r.len,
                    r.start..r.end,
                );
                if marks != r.marks {
                    r.marks = marks;
                    changed = true;
                }
            }
            // Highlighting is asynchronous and can arrive after a revision
            // has already been painted. Compare exact spans on every frame.
            let styles = doc.syntax.styles(n, &r.source);
            let key=layout_key(r.start..r.end);
            if changed || *styles != r.styles || key!=r.layout_key {
                r.layout_key=key;
                (r.galley, r.offsets, r.indent,r.spans) =
                    shape(&r.source, styles, r.start..r.end, &r.marks);
                r.styles.clone_from(styles);
            }
        } else {
            let start = b.rope.line_to_char(n);
            let line = b.rope.line(n);
            let len = line.len_chars() - usize::from(n + 1 < logical_lines);
            let skip = skip_for(len);
            let end = (skip + 4096).min(len);
            let source = line.slice(skip..end).to_string();
            let styles = doc.syntax.styles(n, &source);
            let visible = start + skip..start + end;
            let marks = marks_for_line(
                &doc.decorations,
                b.revision,
                start..start + len,
                visible.clone(),
            );
            let key=layout_key(visible.clone());
            let (galley, offsets, indent,spans) = shape(&source, styles, visible, &marks);
            rows.insert(
                ix,
                Row {
                    number: n,
                    decoration_revision: doc.decoration_revision,
                    marks,
                    revision: b.revision,
                    len,
                    skip,
                    source,
                    styles: styles.clone(),
                    galley,
                    offsets,
                    spans,
                    layout_key:key,
                    indent,
                    label: None,
                    start: start + skip,
                    end: start + end,
                    origin: Pos2::ZERO,
                },
            );
        }
        let r = &mut rows[ix];
        r.origin = pos2(
            offset.x + r.skip as f32 * cw,
            offset.y + zones.top(projected) + if n > row { opt.peek_height } else { 0. },
        );
        max_x = max_x
            .max(r.galley.size().x + r.skip as f32 * cw)
            .max(r.len as f32 * cw);
    }
    rows.truncate(last - first);
    v.bars.max_x = (max_x - body.width() + cw * 6.).max(0.);
    v.target.x = v.target.x.min(v.bars.max_x);
    if v.scroll.x > v.bars.max_x {
        v.bars.cancel();
        v.scroll.x = v.bars.max_x;
        ctx.request_repaint();
    }
    let follow = (mods.command || mods.ctrl) && !mods.shift && !mods.alt;
    let visible_mouse = mouse.filter(|p| response.hovered() && p.x < body.right() && !track);
    let pin_hover = visible_mouse.and_then(|m| {
        if m.y >= body.top() + pins_height {
            return None;
        }
        let slot = ((m.y - body.top()) / h).floor() as usize;
        pinned.get(slot).copied()
    });
    let injections=injections::Overlay{zones:&zones,layers:&layers,text:&text,response:&response,mouse:visible_mouse.filter(|p|pin_hover.is_none()&&body.contains(*p)),cw};
    let decoration_hover=injections.hit(&rows);
    let visible_mouse=visible_mouse.filter(|_|!decoration_hover);
    let row_at=|y:f32|rows.partition_point(|r|r.origin.y+h<=y);
    let mut comments = comments::Lane::new(opt.comments.as_ref(), number_edge);
    let mut comment_pointer = None;
    if opt.comments.is_some() {
        let dragging = v.comments.dragging();
        let pointer = if dragging { mouse } else { visible_mouse };
        if let Some(point) = pointer {
            let y = point.y.clamp(area.top(), (area.bottom() - 0.1).max(area.top()));
            let row = pin_hover.or_else(|| rows.get(row_at(y)).filter(|r| y >= r.origin.y).map(|r| r.number));
            comment_pointer = row.map(|n| (point, n));
            if dragging && y != point.y {
                v.target.y += (point.y - y).clamp(-h, h);
                ctx.request_repaint();
            }
        }
    }
    comments.interact(ctx, &mut v.comments, b, comment_pointer);
    let gutter_mouse = visible_mouse.is_some_and(|p| p.x < body.left());
    let visible_mouse = visible_mouse.filter(|_| !comments.captured);
    let pin_hover = pin_hover.filter(|_| !comments.captured);
    let fade_goal = if gutter_mouse { 1f32 } else { 0f32 };
    if opt.motion && (v.folds.fade - fade_goal).abs() > 0.015 {
        v.folds.fade += (fade_goal - v.folds.fade) * (1. - (-dt * 29.).exp());
        ctx.request_repaint();
    } else {
        v.folds.fade = fade_goal;
    }
    let fold_center = body.left() - if opt.comments.is_some() { 9. } else { 13. };
    let gutter_button = |x: f32| {
        opt.numbers && x >= (fold_center - 10.).max(number_edge + if extra > 0. { 21. } else { 0. })
            && x < body.left() - 2.
    };
    let fold_hover = visible_mouse.and_then(|m| {
        if let Some(row) = pin_hover {
            return gutter_button(m.x).then_some(row);
        }
        let slot = row_at(m.y);
        let r = rows.get(slot)?;
        if m.y<r.origin.y{return None;}
        let gutter = gutter_button(m.x) && v.folds.foldable(r.number);
        let end = r.x(r.end);
        let ellipsis = v.folds.closed_at(r.number)
            && m.x >= body.left()
            && (end..=end + cw * 4.).contains(&m.x);
        (gutter || ellipsis).then_some(r.number)
    });
    let debug_width = h.min(normal_gutter);
    let debug_hover = visible_mouse.and_then(|m| {
        if doc.path.is_none() || m.x >= area.left() + debug_width {
            return None;
        }
        if pin_hover.is_some() {
            return pin_hover;
        }
        let slot = row_at(m.y);
        rows.get(slot).filter(|r|m.y>=r.origin.y).map(|r| r.number)
    });
    if fold_hover.is_some() || pin_hover.is_some() || debug_hover.is_some() {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
    if let Some(row) = debug_hover.filter(|_| response.clicked_by(PointerButton::Primary)) {
        v.breakpoint = Some(row);
    }
    let toggle = fold_hover.filter(|_| response.clicked_by(PointerButton::Primary));
    if toggle.is_none()
        && debug_hover.is_none()
        && let Some(n) = pin_hover.filter(|_| response.clicked_by(PointerButton::Primary))
    {
        clear_focus(ctx);
        b.set_cursor(b.pos(n, 0), mods.shift);
        v.reveal_range(n, n, 3);
        v.input_time = now;
        v.typed = 0;
        ctx.request_repaint();
    }
    v.pointer = None;
    if response.hovered()
        && !track
        && !response.dragged()
        && pin_hover.is_none()
        && fold_hover.is_none()
        && let Some(point) = visible_mouse.filter(|m| body.contains(*m))
        && let Some(r) = rows.get(row_at(point.y)).filter(|r|point.y>=r.origin.y)
        && let Some(mut target) = r.symbol(&b.rope, point, h)
    {
        target.definition = follow && response.clicked_by(PointerButton::Primary);
        if follow {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        v.pointer = Some(target);
    }
    if !track
        && !decoration_hover
        && !comments.captured
        && debug_hover.is_none()
        && pin_hover.is_none()
        && fold_hover.is_none()
        && !v.pointer.is_some_and(|target| target.definition)
        && (response.clicked() || response.dragged() || response.drag_started())
        && let Some(m) = mouse
    {
        clear_focus(ctx);
        let hit = |pos: Pos2| {
            let y = pos.y - offset.y;
            let before = zones.top(v.folds.visual(row)) + h;
            let y = if opt.peek_height > 0. && y >= before {
                (y - opt.peek_height).max(before)
            } else {
                y
            };
            let projected = zones.line(y).min(lines - 1);
            let n = v.folds.logical(projected);
            let ix = rows
                .get(projected.saturating_sub(first))
                .map_or_else(|| b.pos(n, 0), |r| r.hit(pos));
            (ix, n)
        };
        let (pos, n) = hit(m);
        if response.drag_started() {
            let a = ui
                .input(|s| s.pointer.press_origin())
                .map_or(pos, |p| hit(p).0);
            b.set_cursor(a, mods.shift);
        }
        if response.dragged() {
            b.set_cursor(pos, true);
            if m.y < area.top() || m.y > area.bottom() {
                v.target.y += (m.y - m.y.clamp(area.top(), area.bottom())).clamp(-h, h);
                ctx.request_repaint();
            }
        } else if m.x < body.left() || response.triple_clicked() {
            b.select_line(n)
        } else if response.double_clicked() {
            b.select_word(pos)
        } else if mods.alt {
            b.add_cursor(pos)
        } else {
            b.set_cursor(pos, mods.shift)
        }
        v.input_time = now;
        v.typed = 0;
    }
    let primary = b.primary();
    let current = b.row_col(primary.head).0;
    let mut diag_tip = None;
    let elapsed = now - v.input_time;
    let active = opt.active && ui.input(|s| s.focused);
    v.typing
        .update(b, now, v.input_time, v.typed, active && opt.motion);
    let highlight=(opt.active || opt.overlay) && b.cursors.len()==1 && opt.matches.is_empty()
        && v.highlights.enabled(ctx,b.revision,primary,elapsed);
    let symbols=if highlight && primary.is_empty(){
        v.highlights.current(b.revision,primary.head)
    }else{v.highlights.linked_view.take()};
    let symbols=symbols.as_deref();
    let symbol_colors=crate::theme::current().language;
    let highlighted=if highlight && symbols.is_none(){
        Occurrence::new(&b.rope,primary)
    }else{None};
    let matching = if (opt.active || opt.overlay) && primary.is_empty() {
        doc.syntax.enclosing(primary.head, b.revision)
    } else {
        None
    };
    let current_index = v.folds.visual(current).wrapping_sub(first);
    let levels = guides(&rows, current_index, b.tab_size);
    let active_level = levels.get(current_index).map_or(0, |(n, _)| *n);
    let chevron = |v: &View, n: usize, y: f32| {
        if !opt.numbers {
            return;
        }
        let closed = v.folds.closed_at(n);
        if !closed && (v.folds.fade <= 0.01 || !v.folds.foldable(n)) {
            return;
        }
        let at = pos2(fold_center, y + h * 0.5);
        let fg = if fold_hover == Some(n) {
            colors().strong
        } else {
            colors().dim
        };
        let icon = if closed {
            crate::icons::CHEVRON_RIGHT
        } else {
            crate::icons::CHEVRON_DOWN
        };
        p.text(
            at,
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(14.),
            if closed {
                fg
            } else {
                fg.gamma_multiply(v.folds.fade)
            },
        );
    };
    let instruction = opt
        .debug
        .instruction_line
        .filter(|&row| row < logical_lines)
        .map(|row| v.folds.logical(v.folds.visual(row)));
    let debug_mark = |row: usize, y: f32| {
        let at = pos2(area.left() + debug_width * 0.5, y + h * 0.5);
        let marker = opt.debug.marker(row);
        let red = Color32::from_rgb(229, 20, 0);
        let radius = (debug_width * 0.27).clamp(3., 7.);
        match marker {
            Some(true) => {
                p.circle_filled(at, radius, red);
            }
            Some(false) => {
                p.circle_stroke(at, radius - 0.8, Stroke::new(1.6f32, red));
            }
            None if debug_hover == Some(row) => {
                p.circle_filled(at, radius, red.gamma_multiply(0.52));
            }
            None => {}
        }
        if instruction == Some(row) {
            let yellow = Color32::from_rgb(255, 204, 64);
            text.rect_filled(
                Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), h)),
                0,
                yellow.gamma_multiply(0.2),
            );
            p.text(
                at,
                Align2::CENTER_CENTER,
                "\u{eb89}",
                FontId::proportional(16.),
                yellow,
            );
        }
    };
    for (ix, r) in rows.iter_mut().enumerate() {
        let n = r.number;
        let y = r.origin.y;
        let active_row = n == current;
        if opt.overlay && primary.head >= r.start && primary.head <= r.end {
            v.screen_cursor = pos2(r.x(primary.head), y + h);
        }
        if active_row
            && (opt.active || opt.overlay || !opt.matches.is_empty())
            && primary.is_empty()
        {
            text.rect_filled(
                Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), h)),
                0,
                colors().current_line,
            );
        }
        if let (Some(tint), Some(range)) = (peek, &opt.peek_preview) {
            r.highlight(&text, range.clone(), h, tint.peek_match);
        }
        if v.folds.closed_at(n) {
            text.rect_filled(
                Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), h)),
                0,
                colors().select.gamma_multiply(0.26),
            );
            let x = r.x(r.end) + cw * 0.5;
            if x + cw * 3. > body.left() && x < body.right() {
                text.text(
                    pos2(x, y + h / 2.),
                    Align2::LEFT_CENTER,
                    "⋯",
                    FontId::monospace(opt.size),
                    if fold_hover == Some(n) {
                        colors().link
                    } else {
                        colors().dim
                    },
                );
            }
        }
        chevron(v, n, y);
        debug_mark(n, y);
        comments.paint(&p, n, y, h, &symbol_colors.comments);
        for mark in &r.marks {
            if let Some(bg) = mark.background {
                if mark.whole_line {
                    text.rect_filled(
                        Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), h)),
                        0,
                        bg,
                    );
                } else {
                    r.highlight(&text, mark.range.clone(), h, bg);
                }
            }
        }
        if opt.numbers {
            let label = r.number_label(
                &p,
                line_number(n, current, opt.relative),
                active_row,
                opt.size,
            );
            let pos = pos2(
                number_edge - label.size().x,
                baseline(y, h, opt.size, &label),
            );
            p.galley(pos, label, colors().line_number);
        }
        for level in 0..levels[ix].0 {
            let x = (r.origin.x + (level * b.tab_size) as f32 * cw).round();
            let color = if opt.active && levels[ix].1 && active_level == level + 1 {
                colors().active_indent
            } else {
                colors().indent
            };
            text.rect_filled(Rect::from_min_size(pos2(x, y), vec2(1., h)), 0, color);
        }
        if let Some(marks)=symbols {
            let from=marks.partition_point(|m|m.range.end<=r.start);
            for mark in marks[from..].iter().take_while(|m|m.range.start<=r.end){
                r.highlight(&text,mark.range.clone(),h,mark.background(&symbol_colors));
            }
        } else if let Some(occurrence) = &highlighted {
            occurrence.paint(r, &text, h);
        }
        if let Some((opening, closing)) = matching {
            for at in [opening, closing] {
                if at >= r.start && at < r.end {
                    let rect = Rect::from_min_max(pos2(r.x(at), y), pos2(r.x(at + 1), y + h));
                    text.rect(
                        rect,
                        0,
                        colors().bracket_bg,
                        Stroke::new(1.0_f32, colors().bracket_border),
                        StrokeKind::Inside,
                    );
                }
            }
        }
        let m_start = opt.matches.partition_point(|m| m.end <= r.start);
        for m in opt.matches[m_start..]
            .iter()
            .take_while(|m| m.start <= r.end)
        {
            r.highlight(&text, m.clone(), h, colors().find_match);
        }
        for c in &b.cursors {
            r.highlight(
                &text,
                c.start()..c.end(),
                h,
                if opt.active {
                    colors().select
                } else {
                    colors().inactive_selection
                },
            );
        }
        if active_row {
            v.typing.paint(r, &text, h, now);
        }
        if let Some(click)=injections.paint(r){v.annotations.click=Some(click);}
        let glyph_origin = pos2(r.origin.x, baseline(y, h, opt.size, &r.galley));
        text.galley(glyph_origin, r.galley.clone(), colors().editor_fg);
        if follow && let Some(target) = v.pointer.filter(|t| t.row == n) {
            text.hline(
                target.rect.x_range(),
                y + h - 1.,
                Stroke::new(1f32, colors().link),
            );
        }
        let mut inline: Option<&Diagnostic> = None;
        let mut gutter_issue: Option<&Diagnostic> = None;
        for d in opt
            .diagnostics
            .iter()
            .filter(|d| d.line <= n && d.end_line >= n)
        {
            if opt.inline_diagnostics
                && n == d.line
                && inline.is_none_or(|old| d.severity < old.severity)
            {
                inline = Some(d);
            }
            let line_start = r.start - r.skip;
            let left = if n == d.line {
                r.x(line_start.saturating_add(d.column))
            } else {
                r.origin.x
            };
            let right = if n == d.end_line {
                r.x(line_start.saturating_add(d.end_column))
            } else {
                r.x(r.end)
            };
            let color = diagnostic_color(d);
            diagnostic_underline(
                &text,
                left,
                right.max(left + cw),
                y + h - 1.5,
                color,
                d.severity == 4,
            );
            if gutter_issue.is_none_or(|issue| d.severity < issue.severity) {
                gutter_issue = Some(d);
            }
            if !follow
                && pin_hover.is_none()
                && fold_hover.is_none()
                && response.hovered()
                && mouse.is_some_and(|m| {
                    m.y >= y
                        && m.y < y + h
                        && (m.x < body.left() || (m.x >= left && m.x < right.max(left + cw)))
                })
            {
                v.pointer = None;
                diag_tip = Some(d.message.as_str())
            }
        }
        if let Some(issue) = gutter_issue
            && debug_hover != Some(n)
            && opt.debug.marker(n).is_none()
            && instruction != Some(n)
        {
            p.circle_filled(
                pos2(area.left() + 7., y + h / 2.),
                3.,
                diagnostic_color(issue),
            );
        }
        // A message is an overlay, so it cannot change columns, hit testing
        // or the horizontal scroll range of the actual line.
        if let Some(d) = inline
            && r.end == r.start - r.skip + r.len
        {
            let x = (r.x(r.end)
                + if v.folds.closed_at(n) {
                    6. * cw
                } else {
                    3. * cw
                })
            .max(body.left());
            let space = body.right() - x - cw;
            if space >= 8. * cw {
                let message: String = d
                    .message
                    .chars()
                    .take(240)
                    .take_while(|c| !matches!(c, '\n' | '\r'))
                    .collect();
                let color = diagnostic_color(d).gamma_multiply(0.9);
                let mut job =
                    LayoutJob::simple_singleline(message, FontId::monospace(opt.size * 0.9), color);
                job.wrap.max_width = space;
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                let g = text.layout_job(job);
                let at = pos2(x, y + (h - g.size().y) * 0.5);
                if response.hovered()
                    && pin_hover.is_none()
                    && fold_hover.is_none()
                    && mouse.is_some_and(|m| Rect::from_min_size(at, g.size()).contains(m))
                {
                    diag_tip = Some(d.message.as_str());
                    v.pointer = None;
                }
                text.galley(at, g, color);
            }
        }
        if active {
            for (j, c) in b
                .cursors
                .iter()
                .enumerate()
                .filter(|(_, c)| c.head >= r.start && c.head <= r.end)
            {
                let goal = pos2(r.x(c.head), y);
                let mut at = goal;
                if j == 0 {
                    at = v.animate(goal + v.scroll, now, opt.motion) - v.scroll;
                    if at.distance(goal) > 0.05 {
                        ctx.request_repaint()
                    }
                    v.screen_cursor = goal + vec2(0., h);
                    ctx.output_mut(|o| {
                        o.ime = Some(egui::output::IMEOutput {
                            rect: body,
                            cursor_rect: Rect::from_min_size(goal, vec2(2., h)),
                        })
                    });
                    if !v.ime.is_empty() {
                        text.text(
                            at,
                            Align2::LEFT_TOP,
                            &v.ime,
                            FontId::monospace(opt.size),
                            colors().link,
                        );
                    }
                }
                let phase = (elapsed - 0.42).max(0.) % 1.06;
                let intensity = blink(phase, opt.motion);
                if intensity > 0. || opt.block {
                    text.rect_filled(
                        Rect::from_min_size(
                            pos2(
                                if opt.block {
                                    at.x
                                } else {
                                    (at.x - 1.).max(body.left())
                                },
                                at.y,
                            ),
                            vec2(if opt.block { cw } else { 2. }, h),
                        ),
                        0,
                        if opt.block {
                            colors().cursor.gamma_multiply(0.47)
                        } else {
                            colors().cursor.gamma_multiply(intensity)
                        },
                    );
                }
                if !opt.block && j == 0 {
                    let delay = next_blink(elapsed, opt.motion);
                    if delay <= 0. {
                        ctx.request_repaint();
                    } else {
                        ctx.request_repaint_after(Duration::from_secs_f64(delay));
                    }
                }
            }
        }
    }
    if !pinned.is_empty() {
        let background = Rect::from_min_max(area.min, pos2(body.right(), area.top() + pins_height));
        p.rect_filled(background, 0, colors().bg);
        for (i, &n) in pinned.iter().enumerate().rev() {
            let y = area.top() + (i as f32 - if i + 1 == pinned.len() { push } else { 0. }) * h;
            // Paint the parent last to mask a departing child header.
            if i + 1 < pinned.len() {
                p.rect_filled(
                    Rect::from_min_size(pos2(area.left(), y), vec2(background.width(), h)),
                    0,
                    colors().bg,
                );
            }
            if pin_hover == Some(n) {
                p.rect_filled(
                    Rect::from_min_size(pos2(area.left(), y), vec2(background.width(), h)),
                    0,
                    colors().hover,
                );
            }
            debug_mark(n, y);
            comments.paint(&p, n, y, h, &symbol_colors.comments);
            if opt.numbers {
                let label = p.layout_no_wrap(
                    line_number(n, current, opt.relative).to_string(),
                    FontId::monospace(opt.size),
                    colors().line_number,
                );
                let pos = pos2(
                    number_edge - label.size().x,
                    baseline(y, h, opt.size, &label),
                );
                p.galley(pos, label, colors().line_number);
                chevron(v, n, y);
            }
            let source = b
                .rope
                .line(n)
                .chars()
                .take(4096)
                .take_while(|c| *c != '\n')
                .collect::<String>();
            let styles = doc.syntax.styles(n, &source);
            let (g, _,_) = layout(ui, &source, styles, &[], &format,injections::Runs::new(&Default::default(),0..0));
            let at = pos2(offset.x, baseline(y, h, opt.size, &g));
            text.galley(at, g, colors().editor_fg);
        }
        for i in 0..4 {
            p.hline(
                background.x_range(),
                background.bottom() + i as f32,
                Stroke::new(1f32, Color32::from_black_alpha(42 - i * 10)),
            );
        }
    }
    v.cached.finish(rows);
    v.matches.update(b, opt.matches);
    let match_color = colors().quick_selected.gamma_multiply(0.74);
    if let Some(mini) = rails.mini(v.scroll) {
        let mp = p.with_clip_rect(mini.area);
        v.minimap.draw(&mp, mini, b, &doc.syntax, &v.folds);
        let mut previous = None;
        for mark in symbols.unwrap_or_default(){
            let row=v.folds.visual(mark.row);
            if previous!=Some(row) && let Some(y)=mini.marker(row){
                mp.rect_filled(Rect::from_min_size(pos2(mini.area.left(),y),vec2(mini.area.width(),2.)),0,symbol_colors.symbol_mini);
                previous=Some(row);
            }
        }
        let mut previous = None;
        for &row in &v.matches.rows {
            let visible = v.folds.visual(row);
            if previous != Some(visible)
                && let Some(y) = mini.marker(visible)
            {
                mp.rect_filled(
                    Rect::from_min_size(
                        pos2(mini.area.left(), y - 1.),
                        vec2(mini.area.width(), 4.),
                    ),
                    0,
                    match_color.gamma_multiply(0.67),
                );
                previous = Some(visible);
            }
        }
        for diagnostic in opt.diagnostics.iter().take(1000) {
            if let Some(y) = mini.marker(v.folds.visual(diagnostic.line)) {
                mp.rect_filled(
                    Rect::from_min_size(pos2(mini.area.left() + 1., y), vec2(MINI_GUTTER - 2., 2.)),
                    0,
                    diagnostic_color(diagnostic),
                );
            }
        }
    }
    v.bars.draw(&p, rails, v.scroll, &response, now, opt.motion);
    let ratio = area.height() / (max_scroll + area.height());
    let rail = area.right() - SCROLLBAR;
    let band = (h * ratio).clamp(4., 8.);
    let mut previous = f32::NEG_INFINITY;
    for mark in symbols.unwrap_or_default(){
        let y=area.top()+(zones.top(v.folds.visual(mark.row))+h*0.5)*ratio;
        if y-previous<1.{continue;}
        p.rect_filled(Rect::from_center_size(pos2(rail+SCROLLBAR*0.5+0.5,y),vec2(5.,(h*ratio).clamp(4.,10.))),0,mark.overview(&symbol_colors));
        previous=y;
    }
    let mut previous = f32::NEG_INFINITY;
    for &row in &v.matches.rows {
        let y = area.top() + (zones.top(v.folds.visual(row))+h*0.5)*ratio;
        if y - previous < 1. {
            continue;
        }
        p.rect_filled(
            Rect::from_center_size(pos2(rail + SCROLLBAR * 0.5 + 0.5, y), vec2(5., band)),
            0,
            match_color,
        );
        previous = y;
    }
    comments.overview(&symbol_colors.comments, |n, color| {
        if n < logical_lines {
            let y = area.top() + (zones.top(v.folds.visual(n)) + h * 0.5) * ratio;
            p.rect_filled(Rect::from_center_size(pos2(rail + SCROLLBAR * 0.5 + 0.5, y), vec2(5., band)), 0, color);
        }
    });
    let marker = |n: usize, color: Color32| {
        let y = area.top() + zones.top(v.folds.visual(n))*ratio;
        p.rect_filled(
            Rect::from_min_size(pos2(rail + 1., y - 1.), vec2(SCROLLBAR - 1., 2.)),
            0,
            color,
        );
    };
    for d in opt.diagnostics.iter().take(1000) {
        marker(d.line, diagnostic_color(d));
    }
    if opt.active {
        marker(current, colors().cursor.gamma_multiply(0.7));
    }
    v.zones=Some(zones);
    if let Some(n) = toggle {
        clear_focus(ctx);
        v.folds.toggle(b, n, mods.shift);
        v.input_time = now;
        v.typed = 0;
        ctx.request_repaint();
    }
    if let Some(row) = debug_hover {
        let text = match opt.debug.marker(row) {
            Some(false) => "Remove unverified breakpoint",
            Some(true) => "Remove breakpoint",
            None => "Add breakpoint",
        };
        response.clone().on_hover_text(text);
    } else if let Some(tip) = comments.tooltip() {
        response.clone().on_hover_text(tip);
    } else if let Some(tip) = diag_tip.filter(|_| !comments.captured) {
        response.clone().on_hover_text(tip);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caret_fades_without_sliding_between_lines() {
        let mut view = View::default();
        view.animate(pos2(80., 16.), 1., true);
        assert_eq!(view.animate(pos2(0., 32.), 1.005, true), pos2(0., 32.));
        assert_eq!(blink(0.2, true), 1.);
        assert!(blink(0.48, true) > 0. && blink(0.48, true) < 1.);
        assert_eq!(blink(0.8, true), 0.);
        assert_eq!(blink(0.49, false), 1.);
    }

    #[test]
    fn animation_is_time_based() {
        for hz in [60, 120, 360, 480] {
            let mut v = View::default();
            v.animate(Pos2::ZERO, 0., true);
            let goal = pos2(10., 0.);
            let mut last = v.animate(goal, 1., true).x;
            let mut fade = 1.;
            for i in 1..=hz / 10 {
                let dt = f64::from(i) / f64::from(hz);
                let x = v.animate(goal, 1. + dt, true).x;
                if i <= hz / 15 {
                    assert!(x > last && x <= 10.);
                } else {
                    assert_eq!(x, 10.);
                }
                if i == hz / 30 {
                    assert_eq!(x, 8.75);
                }
                let intensity = 1. - ease(dt / TYPE);
                assert!(intensity < fade);
                last = x;
                fade = intensity;
            }
            assert_eq!(fade, 0.);
            assert_eq!(v.animate(Pos2::ZERO, 1.1, false), Pos2::ZERO);
        }
    }

    #[test]
    fn typing_fades_follow_only_contiguous_edits_and_reduced_motion_is_immediate() {
        let mut b = crate::buffer::Buffer::new("");
        let mut typing = Typing::default();
        for n in 0..15 {
            let at = 1. + n as f64 / 480.;
            b.insert("π");
            typing.update(&b, at, at, 1, true);
            typing.update(&b, at + 0.001, at, 1, true);
            assert_eq!(typing.marks.len(), (n + 1).min(8));
        }
        assert_eq!(typing.marks.back().unwrap().range, 14..15);
        b.set_cursor(2, false);
        b.insert("x");
        typing.update(&b, 1.04, 1.04, 1, true);
        assert_eq!(typing.marks.len(), 1);
        typing.update(&b, 1.05, 1.04, 1, false);
        assert!(typing.marks.is_empty());
        b.insert("z");
        typing.update(&b, 1.2, 1.06, 1, true);
        assert!(typing.marks.is_empty());
        assert!((next_blink(0., true) - 0.87).abs() < 0.001);
        assert_eq!(next_blink(0.91, true), 0.);
        assert!(next_blink(0.91, false) > 0.);
    }

    #[test]
    fn relative_numbers_keep_the_active_line_absolute() {
        assert_eq!(line_number(8, 10, true), 2);
        assert_eq!(line_number(10, 10, true), 11);
        assert_eq!(line_number(13, 10, true), 3);
        assert_eq!(line_number(13, 10, false), 14);
    }

    fn frame(ctx: &Context, doc: &mut Doc, size: f32) {
        input_frame(ctx, doc, size, RawInput::default(), true, false);
    }
    fn input_frame(
        ctx: &Context,
        doc: &mut Doc,
        size: f32,
        raw: RawInput,
        motion: bool,
        minimap: bool,
    ) {
        let _ = render_frame(ctx, doc, size, raw, motion, minimap);
    }
    fn render_frame(
        ctx: &Context,
        doc: &mut Doc,
        size: f32,
        raw: RawInput,
        motion: bool,
        minimap: bool,
    ) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 500.))),
                ..raw
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        doc,
                        Options {
                            size,
                            active: true,
                            overlay: false,
                            peek_height: 0.,
                            peek_preview: None,
                            motion,
                            block: false,
                            minimap,
                            numbers: true,
                            relative: true,
                            inline_diagnostics: true,
                            debug: Default::default(),
                            comments: ctx.data(|d| d.get_temp(Id::new("comment-gutter-fixture"))),
                            matches: &[],
                            diagnostics: &[Diagnostic {
                                source: "fixture".into(),
                                line: 0,
                                column: 0,
                                end_line: 0,
                                end_column: 1,
                                severity: 1,
                                message: "demo".into(),
                            }],
                        },
                    );
                });
            },
        )
    }
    fn click(ctx: &Context, doc: &mut Doc, pos: Pos2) {
        for pressed in [true, false] {
            let events = vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ];
            input_frame(
                ctx,
                doc,
                14.,
                RawInput {
                    events,
                    ..Default::default()
                },
                false,
                false,
            );
        }
        input_frame(ctx, doc, 14., RawInput::default(), false, false);
    }

    #[test]
    fn fold_gutter_keyboard_and_ellipsis_project_the_same_logical_buffer() {
        let ctx = Context::default();
        let text = "fn sample() {\n    if condition {\n        say();\n    }\n}\nfn last() {}";
        let mut d = Doc::new("fold.rs".into(), text, None);
        frame(&ctx, &mut d, 14.);
        let gutter = d.view.cached.rows[0].origin + vec2(-13., 9.);
        click(&ctx, &mut d, gutter);
        assert!(d.view.folds.closed_at(0));
        assert_eq!(
            d.view
                .cached
                .rows
                .iter()
                .map(|r| r.number)
                .collect::<Vec<_>>(),
            [0, 4, 5]
        );
        d.view.move_vertical(&mut d.b, 1, false);
        assert_eq!(d.b.row_col(d.b.primary().head).0, 4);
        d.view.move_vertical(&mut d.b, 30, false);
        assert_eq!(d.b.primary().head, d.b.len());
        let header = &d.view.cached.rows[0];
        let ellipsis = pos2(header.x(header.end) + 8., header.origin.y + 9.);
        click(&ctx, &mut d, ellipsis);
        assert_eq!(d.view.cached.rows.len(), 6);
        d.b.set_cursor(d.b.pos(2, 3), false);
        d.view.fold(&ctx, &mut d.b, &d.ext, crate::Action::Fold);
        frame(&ctx, &mut d, 14.);
        assert!(d.view.folds.closed_at(1));
        assert_eq!(d.b.row_col(d.b.primary().head).0, 1);
        d.view.fold(&ctx, &mut d.b, &d.ext, crate::Action::FoldAll);
        d.view.reveal_range(2, 2, 0);
        frame(&ctx, &mut d, 14.);
        assert!(!d.view.folds.closed_at(0));
        assert!(!d.view.folds.closed_at(1));
        assert_eq!(d.b.text(), text);
        assert!(!d.dirty());
    }

    #[test]
    fn wheel_touchpad_and_horizontal_scroll_do_not_compound_delta() {
        let ctx = Context::default();
        let text = format!("{}\n{}", "x".repeat(240), "demo\n".repeat(80));
        let mut d = Doc::new("wheel.txt".into(), &text, None);
        let point = pos2(210., 192.);
        let tick = |d: &mut Doc, time, motion, events| {
            input_frame(
                &ctx,
                d,
                14.,
                RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                motion,
                true,
            );
        };
        let wheel = |unit, y, modifiers| Event::MouseWheel {
            unit,
            delta: vec2(0., y),
            modifiers,
        };
        tick(&mut d, 0., true, vec![Event::PointerMoved(point)]);
        tick(
            &mut d,
            1.,
            true,
            vec![wheel(MouseWheelUnit::Line, -1., Modifiers::NONE)],
        );
        assert_eq!(d.view.target.y, 57.);
        tick(&mut d, 1.060, true, vec![]);
        assert!((d.view.scroll.y - 49.875).abs() < 0.01);
        tick(&mut d, 1.150, true, vec![]);
        assert_eq!(d.view.scroll.y, 57.);
        tick(
            &mut d,
            1.160,
            true,
            vec![wheel(MouseWheelUnit::Point, -3.25, Modifiers::NONE)],
        );
        assert_eq!(d.view.scroll.y, 60.25);
        tick(&mut d, 1.2, true, vec![]);
        assert_eq!(d.view.scroll.y, 60.25);
        tick(
            &mut d,
            1.3,
            false,
            vec![wheel(MouseWheelUnit::Line, 2., Modifiers::NONE)],
        );
        assert_eq!(d.view.scroll.y, 0.);
        tick(
            &mut d,
            1.4,
            false,
            vec![wheel(MouseWheelUnit::Line, -1., Modifiers::SHIFT)],
        );
        assert_eq!(d.view.scroll, vec2(57., 0.));
        assert_eq!(d.b.primary().head, 0);
        assert_eq!(d.b.text(), text);
    }

    #[test]
    fn cached_rows_track_unicode_edits_multicursor_and_undo() {
        let ctx = Context::default();
        let mut d = Doc::new("cache.txt".into(), "π\nworld\nनमस्ते\nend", None);
        frame(&ctx, &mut d, 14.);
        let last = d.view.cached.rows[3].galley.clone();
        let verify = |d: &mut Doc| {
            frame(&ctx, d, 14.);
            for row in &d.view.cached.rows {
                let expected = d.b.rope.line_to_char(row.number);
                assert_eq!(row.start, expected);
                assert_eq!(d.b.rope.slice(row.start..row.end), row.source.as_str());
            }
            assert!(Arc::ptr_eq(&last, &d.view.cached.rows[3].galley));
        };
        d.b.add_cursor(d.b.pos(1, 1));
        d.b.insert("😀");
        d.b.insert("π");
        verify(&mut d);
        d.b.select(0, 2);
        d.b.insert("x");
        verify(&mut d);
        d.b.undo();
        verify(&mut d);
        d.b.redo();
        verify(&mut d);
    }

    #[test]
    fn injected_labels_align_glyphs_and_clicks_without_changing_buffer_coordinates() {
        use crate::annotations::{Click,Command,Hint,Lens};
        let ctx=Context::default();
        let source="\tlet a = 1;\nfn sample() {}\nlast";
        let mut d=Doc::new("injection.rs".into(),source,None);
        frame(&ctx,&mut d,14.);
        let at=source.find(" = 1").unwrap();
        let function=source.find("sample").unwrap();
        let old_x=d.view.cached.rows[0].x(at+2);
        let old_y=d.view.cached.rows[1].origin.y;
        let old_head=d.b.primary().head;
        d.view.annotations.sample(d.b.revision,
            vec![Hint{row:0,at,text:": i32".into(),kind:1,left:true,right:false,tooltip:String::new(),edits:vec![(at..at,": i32".into())]}],
            vec![Lens{row:1,at:function,title:"1 reference".into(),tooltip:String::new(),command:Some(Command::References)}]);
        frame(&ctx,&mut d,14.);
        let a=&d.view.cached.rows[0];
        let f=&d.view.cached.rows[1];
        assert!((f.origin.y-old_y-16.).abs()<=0.01);
        assert!(a.x(at+2)>old_x+24.);
        let text_point=pos2(a.x(at+3),a.origin.y+9.);
        assert_eq!(a.hit(text_point),at+3);
        let lens_point=f.origin+vec2(16.,-8.);
        click(&ctx,&mut d,lens_point);
        assert!(matches!(d.view.annotations.click.take(),Some(Click::Lens(0))));
        assert_eq!(d.b.primary().head,old_head);
        // Keep the following text click outside egui's double-click window.
        input_frame(&ctx,&mut d,14.,RawInput{time:Some(1.),..Default::default()},false,false);
        click(&ctx,&mut d,text_point);
        assert_eq!(d.b.primary().head,at+3);
        assert_eq!(d.b.text(),source);
        assert!(!d.dirty());
    }

    fn comment_fixture(ctx: &Context, doc: &mut Doc) {
        use crate::extensions::{CommentGutter, CommentMarker};
        let gutter = CommentGutter::fixture(
            &[(3, CommentMarker::Unresolved), (4, CommentMarker::Draft), (6, CommentMarker::Resolved)],
            &[(0, 3), (6, 6)],
        );
        ctx.data_mut(|d| d.insert_temp(Id::new("comment-gutter-fixture"), gutter));
        frame(ctx, doc, 14.);
    }
    fn comment_pos(doc: &Doc, row: usize) -> Pos2 {
        let line = doc.view.cached.rows.iter().find(|r| r.number == row).unwrap();
        pos2(doc.view.code.unwrap().left() - 27.5, line.origin.y + 9.)
    }
    fn comment_drag(ctx: &Context, doc: &mut Doc, start: Pos2, end: Pos2) {
        for (pos, pressed) in [(start, Some(true)), (end, None), (end, Some(false))] {
            let mut events = vec![Event::PointerMoved(pos)];
            if let Some(pressed) = pressed {
                events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            input_frame(ctx, doc, 14., RawInput { events, ..Default::default() }, false, false);
        }
    }

    #[test]
    fn review_gutter_uses_native_codicons_and_only_shows_add_on_hover() {
        let ctx = Context::default();
        chrome(&ctx);
        let mut d = Doc::new("review.ts".into(), "a\nb\nc\nd\ne\nf\ng", Some("review.ts".into()));
        comment_fixture(&ctx, &mut d);
        let painted = |output: &FullOutput, glyph: &str| {
            output.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==glyph))
        };
        let empty = render_frame(&ctx,&mut d,14.,RawInput::default(),false,false);
        for glyph in ["\u{ec0a}", "\u{ec0e}", "\u{ea6b}"] {
            assert!(painted(&empty, glyph), "missing {glyph:?}");
        }
        assert!(!painted(&empty,"\u{ea60}"));
        let at = comment_pos(&d,1);
        let raw = RawInput { events:vec![Event::PointerMoved(at)], ..Default::default() };
        let hover = render_frame(&ctx,&mut d,14.,raw,false,false);
        assert!(painted(&hover,"\u{ea60}"));
        assert_eq!(hover.platform_output.cursor_icon, CursorIcon::PointingHand);
        let off = comment_pos(&d,5);
        let raw = RawInput { events:vec![Event::PointerMoved(off)], ..Default::default() };
        let off = render_frame(&ctx,&mut d,14.,raw,false,false);
        assert!(!painted(&off,"\u{ea60}"));
    }

    #[test]
    fn changed_document_cancels_pending_comment_click() {
        let ctx = Context::default();
        let mut d = Doc::new("review.ts".into(), "a\nb\nc\nd\ne\nf\ng", Some("review.ts".into()));
        comment_fixture(&ctx, &mut d);
        let pos = comment_pos(&d,1);
        for pressed in [true,false] {
            if !pressed { d.b.insert("edit"); }
            let events=vec![Event::PointerMoved(pos),Event::PointerButton {
                pos,button: PointerButton::Primary,pressed,modifiers:Modifiers::NONE,
            }];
            input_frame(&ctx,&mut d,14.,RawInput {events,..Default::default()},false,false);
        }
        assert!(!d.view.comments.dragging());
        assert_eq!(d.view.comments.click,None);
        assert!(d.b.text().starts_with("edit"));
    }

    #[test]
    fn comment_gutter_preserves_caret_and_selection_and_never_steals_breakpoints() {
        let ctx = Context::default();
        let mut d = Doc::new("review.rs".into(), "fn f() {\n    a();\n}\nfn g() {}\n// draft\n// untouched\n// resolved", Some("review.rs".into()));
        frame(&ctx, &mut d, 14.);
        let baseline = d.view.code.unwrap().left();
        comment_fixture(&ctx, &mut d);
        assert_eq!(d.view.code.unwrap().left(), baseline + 13.);
        d.b.set_cursor(d.b.pos(0, 3), false);
        d.b.set_cursor(d.b.pos(2, 1), true);
        let before = d.b.primary();
        for (row, range) in [(1, (0, 2)), (3, (3, 3)), (4, (4, 4)), (6, (6, 6))] {
            let at = comment_pos(&d, row);
            click(&ctx, &mut d, at);
            assert_eq!(d.view.comments.click.take(), Some(range));
            assert!(d.view.breakpoint.is_none());
            assert_eq!(d.b.primary(), before);
        }
        let mut at = comment_pos(&d, 3);
        at.x = 16.;
        click(&ctx, &mut d, at);
        assert_eq!(d.view.breakpoint.take(), Some(3));
        assert!(d.view.comments.click.is_none());
        let mut at = comment_pos(&d, 0);
        at.x = d.view.code.unwrap().left() - 9.;
        click(&ctx, &mut d, at);
        assert!(d.view.folds.closed_at(0));
        assert!(d.view.comments.click.is_none());
        let at = comment_pos(&d, 3);
        click(&ctx, &mut d, at);
        assert_eq!(d.view.comments.click.take(), Some((3, 3)));
        assert!(!d.dirty());
    }

    #[test]
    fn comment_drag_uses_logical_rows_and_stops_at_non_commentable_lines() {
        let ctx = Context::default();
        let mut d = Doc::new("review.ts".into(), "a\nb\nc\nd\ne\nf\ng", Some("review.ts".into()));
        comment_fixture(&ctx, &mut d);
        let before = d.b.primary();
        for (start, end, range) in [(2, 0, (0, 2)), (1, 5, (1, 3))] {
            let from = comment_pos(&d, start);
            let to = comment_pos(&d, end);
            comment_drag(&ctx, &mut d, from, to);
            assert_eq!(d.view.comments.click.take(), Some(range));
            assert_eq!(d.b.primary(), before);
            assert!(!d.view.comments.dragging());
        }
    }

    #[test]
    fn breakpoint_gutter_click_targets_the_projected_line_without_moving_the_caret() {
        let ctx = Context::default();
        let mut d = Doc::new(
            "break.rs".into(),
            "fn f() {\n    a();\n}\nfn g() {}",
            Some("break.rs".into()),
        );
        frame(&ctx, &mut d, 14.);
        d.view.fold(&ctx, &mut d.b, &d.ext, crate::Action::FoldAll);
        frame(&ctx, &mut d, 14.);
        let at = d.view.cached.rows.iter().find(|r| r.number == 3).unwrap();
        let point = pos2(16., at.origin.y + 9.);
        let previous = d.b.primary();
        click(&ctx, &mut d, point);
        assert_eq!(d.view.breakpoint.take(), Some(3));
        assert_eq!(d.b.primary(), previous);
        assert!(!d.dirty());
        assert!(d.view.folds.closed_at(0));
    }
    #[test]
    fn sticky_scope_click_navigates_without_selecting_the_row_underneath() {
        let ctx = Context::default();
        let source = format!("fn example() {{\n{}}}\n", "    call();\n".repeat(90));
        let mut d = Doc::new("sticky.rs".into(), &source, None);
        d.view.sticky = true;
        d.b.set_cursor(d.b.pos(60, 4), false);
        d.view.reveal_range(60, 60, 3);
        frame(&ctx, &mut d, 14.);
        let first = &d.view.cached.rows[0];
        assert_eq!(first.number, 60);
        let point = first.origin + vec2(16., 9.);
        click(&ctx, &mut d, point);
        assert_eq!(d.b.primary().head, 0);
        assert_eq!(d.view.cached.rows[0].number, 0);
        assert!(!d.dirty());
    }
    #[test]
    fn cached_geometry_tracks_edits_and_font_context() {
        let ctx = Context::default();
        let mut d = Doc::new("demo.txt".into(), "a\n\tb", None);
        frame(&ctx, &mut d, 14.);
        let first = d.view.cached.rows[0].galley.clone();
        let second = d.view.cached.rows[1].galley.clone();
        frame(&ctx, &mut d, 14.);
        assert!(Arc::ptr_eq(&first, &d.view.cached.rows[0].galley));
        d.b.insert("xyz");
        frame(&ctx, &mut d, 14.);
        assert!(!Arc::ptr_eq(&first, &d.view.cached.rows[0].galley));
        assert!(Arc::ptr_eq(&second, &d.view.cached.rows[1].galley));
        assert_eq!(d.view.cached.rows[1].start, 5);
        frame(&ctx, &mut d, 20.);
        let resized = d.view.cached.rows[1].galley.clone();
        assert!(!Arc::ptr_eq(&second, &resized));
        frame(&Context::default(), &mut d, 20.);
        assert!(!Arc::ptr_eq(&resized, &d.view.cached.rows[1].galley));
        assert_eq!(d.b.text(), "xyza\n\tb");
    }

    #[test]
    fn monaco_columns_and_nested_guides_survive_blank_lines() {
        let cw = 7.70;
        let gutter = gutter_width(42, cw, 19.);
        assert_eq!(353. + gutter, 421.);
        assert_eq!(minimap_width(1082. - gutter, cw), 120.);
        assert_eq!(gutter_width(1100, cw, 19.), 76.);
        let mut d = Doc::new(
            "demo.txt".into(),
            "{\n    fn foo() {\n        a\n\n        b\n    }\n}\n",
            None,
        );
        d.b.tab_size = 4;
        frame(&Context::default(), &mut d, 14.);
        let levels = guides(&d.view.cached.rows, 2, 4);
        assert_eq!(
            &levels[1..6],
            &[(1, false), (2, true), (2, true), (2, true), (1, false)]
        );
    }

    #[test]
    fn decorations_restyle_cached_unicode_rows_and_expire_on_edit() {
        let ctx = Context::default();
        chrome(&ctx);
        let mut d = Doc::new("decorated.txt".into(), "aβ\tc\nmore", None);
        d.b.tab_size = 4;
        frame(&ctx, &mut d, 14.);
        let plain = d.view.cached.rows[0].galley.clone();
        let style = serde_json::json!({"color":"#f01020","backgroundColor":"#060810",
            "fontStyle":"italic","fontWeight":"bold","textDecoration":"underline line-through","opacity":0.5});
        d.decorations.push(crate::decorations::Set::from_style(
            "test".into(),
            d.b.revision,
            vec![1..3, 2..3],
            &style,
        ));
        d.decoration_revision += 1;
        frame(&ctx, &mut d, 14.);
        let row = &d.view.cached.rows[0];
        assert!(!Arc::ptr_eq(&plain, &row.galley));
        assert_eq!(row.marks.len(), 1);
        assert_eq!(row.marks[0].range, 1..3);
        assert!(row.marks[0].background.is_some());
        let job = &row.galley.job;
        let section = job.sections.iter().find(|s| s.format.italics).unwrap();
        assert_eq!(&job.text[section.byte_range.clone()], "β  ");
        assert_eq!(
            section.format.font_id.family,
            FontFamily::Name("mono-bold".into())
        );
        assert_eq!(
            section.format.color,
            Color32::from_rgb(240, 16, 32).gamma_multiply(0.5)
        );
        assert!(section.format.strikethrough.width > 0. && section.format.underline.width > 0.);
        d.b.set_cursor(d.b.rope.len_chars(), false);
        d.b.insert("!");
        frame(&ctx, &mut d, 14.);
        let row = &d.view.cached.rows[0];
        assert!(row.marks.is_empty());
        assert!(row.galley.job.sections.iter().all(|s| !s.format.italics));
        assert_eq!(d.b.text(), "aβ\tc\nmore!");
    }

    #[test]
    fn occurrence_lookup_respects_unicode_and_multiline_selections() {
        let text = ropey::Rope::from_str("alfa νήμα νήμα\nother");
        let word = Occurrence::new(&text, crate::buffer::Cursor::at(7)).unwrap();
        assert_eq!(word.needle, "νήμα");
        assert!(word.word);
        assert!(
            Occurrence::new(
                &text,
                crate::buffer::Cursor {
                    anchor: 0,
                    head: 16
                }
            )
            .is_none()
        );
    }

    #[test]
    fn reveal_ranges_scroll_without_moving_the_caret() {
        let ctx = Context::default();
        let mut d = Doc::new("long.txt".into(), &"line\n".repeat(150), None);
        d.view.reveal_range(80, 82, 3);
        frame(&ctx, &mut d, 14.);
        assert_eq!(d.view.target.y, 80. * 19.);
        d.view.reveal_range(83, 85, 2);
        frame(&ctx, &mut d, 14.);
        assert_eq!(d.view.target.y, 80. * 19.);
        d.view.reveal_range(83, 85, 1);
        frame(&ctx, &mut d, 14.);
        assert!(d.view.target.y < 80. * 19.);
        d.view.reveal_range(10, 11, 0);
        frame(&ctx, &mut d, 14.);
        assert_eq!(d.view.target.y, 10. * 19.);
        d.view.reveal_range(130, 131, 2);
        frame(&ctx, &mut d, 14.);
        assert!(d.view.target.y > 100. * 19.);
        assert_eq!(d.b.primary().head, 0);
    }
}
