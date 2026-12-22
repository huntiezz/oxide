//! Geometry for injected text and view zones. The rope and its selections
//! always use document coordinates. Labels exist only in the shaped galley.
use super::*;
use crate::annotations::{Click, Hint, Layers};

pub(super) struct Zones {
    before: Vec<(usize, f32)>,
    pub font: f32,
    code_size: f32,
    pub lens_height: f32,
    line_height: f32,
}
impl Zones {
    pub fn new(layers: &Layers, folds: &folding::Model, size: f32, line_height: f32) -> Self {
        let font = if layers.settings.lens_font_size >= 5 {
            layers.settings.lens_font_size as f32
        } else {
            (size * 0.9).floor()
        };
        let lens_height = (font * (line_height / size).max(1.3)).floor().max(1.);
        let mut before = Vec::new();
        let mut previous = None;
        for lens in layers.lenses() {
            if previous == Some(lens.row) {
                continue;
            }
            previous = Some(lens.row);
            let line = folds.visual(lens.row);
            if folds.logical(line) == lens.row {
                before.push((line, (before.len() + 1) as f32 * lens_height));
            }
        }
        if let Some(ghost) = &layers.ghost
            && ghost.lines.len() > 1
        {
            let at = folds.visual(ghost.row) + 1;
            let extra = (ghost.lines.len() - 1) as f32 * line_height;
            let index = before.partition_point(|(row, _)| *row < at);
            let sum = if index == 0 { 0. } else { before[index - 1].1 };
            for (_, height) in &mut before[index..] {
                *height += extra;
            }
            if before.get(index).is_none_or(|(row, _)| *row != at) {
                before.insert(index, (at, sum + extra));
            }
        }
        Self {
            before,
            code_size: size,
            font,
            lens_height,
            line_height,
        }
    }
    pub fn top(&self, visual: usize) -> f32 {
        let n = self.before.partition_point(|(row, _)| *row <= visual);
        visual as f32 * self.line_height + if n > 0 { self.before[n - 1].1 } else { 0. }
    }
    pub fn line(&self, y: f32) -> usize {
        // All of the space reserved before a row belongs to that row.
        let n = self
            .before
            .partition_point(|(row, extra)| *row as f32 * self.line_height + *extra <= y);
        let prior = if n > 0 { self.before[n - 1].1 } else { 0. };
        let row = ((y - prior) / self.line_height).floor() as usize;
        self.before.get(n).map_or(row, |(next, _)| row.min(*next))
    }
    pub fn fraction(&self, y: f32, first: usize) -> f32 {
        ((y - self.top(first)) / self.line_height).clamp(0., 1.)
    }
    pub fn extra(&self) -> f32 {
        self.before.last().map_or(0., |p| p.1)
    }
}

pub(super) struct Span {
    anchor: usize,
    glyphs: Range<usize>,
    index: usize,
    pad: f32,
}
impl Span {
    fn bounds(&self, row: &Row, height: f32) -> Rect {
        let x = |glyph| row.galley.pos_from_cursor(CCursor::new(glyph)).min.x + row.origin.x;
        Rect::from_min_max(
            pos2(x(self.glyphs.start) - self.pad, row.origin.y + 1.),
            pos2(x(self.glyphs.end) + self.pad, row.origin.y + height - 1.),
        )
    }
    pub fn hit(&self, glyph: usize) -> Option<usize> {
        (self.glyphs.start <= glyph && glyph <= self.glyphs.end).then_some(self.anchor)
    }
}

pub(super) struct Runs<'a> {
    layers: &'a Layers,
    start: usize,
    index: usize,
    hints: &'a [Hint],
    ghost: Option<&'a crate::inline::Ghost>,
    spans: Vec<Span>,
}
impl<'a> Runs<'a> {
    pub fn new(layers: &'a Layers, range: Range<usize>) -> Self {
        let (index, hints) = layers.hints_for(range.clone());
        Self {
            layers,
            start: range.start,
            index,
            hints,
            ghost: layers.ghost_for(&range),
            spans: vec![],
        }
    }
    pub fn pending(&self, column: usize) -> bool {
        self.hints
            .first()
            .is_some_and(|h| h.at == self.start + column)
            || self.ghost.is_some_and(|g| g.head == self.start + column)
    }
    pub fn insert(
        &mut self,
        job: &mut LayoutJob,
        format: &LineFormat,
        column: usize,
        idx: &mut usize,
        offset: &mut usize,
    ) {
        let settings = self.layers.settings;
        let size = settings.inlay_font_size as f32;
        let size = if size < 5. || size > format.size {
            format.size
        } else {
            size
        };
        let pad = if settings.inlay_padding {
            (size / 4.).floor().max(1.)
        } else {
            0.
        };
        let gap = (size / 3.).floor();
        let theme = crate::theme::current().language;
        if let Some(ghost) = self.ghost.filter(|g| g.head == self.start + column) {
            let shown = &ghost.lines[0];
            let glyph = *idx;
            job.append(
                shown,
                0.,
                TextFormat {
                    font_id: FontId::monospace(format.size),
                    line_height: Some(format.height),
                    color: theme.ghost_fg,
                    background: theme.ghost_bg,
                    ..Default::default()
                },
            );
            *idx += shown.chars().count();
            self.spans.push(Span {
                anchor: ghost.head,
                glyphs: glyph..*idx,
                index: usize::MAX,
                pad: 0.,
            });
            self.ghost = None;
        }
        while self
            .hints
            .first()
            .is_some_and(|h| h.at == self.start + column)
        {
            let h = &self.hints[0];
            let mut shown = h.text.as_str();
            let clipped;
            if settings.inlay_maximum > 0
                && let Some((cut, _)) = shown.char_indices().nth(settings.inlay_maximum as usize)
            {
                clipped = format!("{}…", &shown[..cut]);
                shown = &clipped;
            }
            let left = pad + if h.left { gap } else { 0. };
            let right = pad + if h.right { gap } else { 0. };
            let glyph = *idx;
            let style = TextFormat {
                font_id: FontId::monospace(size),
                line_height: Some(format.height),
                color: theme.inlay_fg[h.kind],
                ..Default::default()
            };
            job.append(shown, left, style.clone());
            *idx += shown.chars().count();
            if right > 0. {
                job.append("", right, style);
            }
            if h.right {
                *offset = *idx;
            }
            self.spans.push(Span {
                anchor: h.at,
                glyphs: glyph..*idx,
                index: self.index,
                pad,
            });
            self.index += 1;
            self.hints = &self.hints[1..];
        }
    }
    pub fn finish(self) -> Vec<Span> {
        self.spans
    }
}

pub(super) struct Overlay<'a> {
    pub zones: &'a Zones,
    pub layers: &'a Layers,
    pub text: &'a Painter,
    pub response: &'a Response,
    pub mouse: Option<Pos2>,
    pub cw: f32,
}
impl Overlay<'_> {
    pub fn hit(&self, rows: &VecDeque<Row>) -> bool {
        let Some(mouse) = self.mouse else {
            return false;
        };
        let h = self.zones.line_height;
        let i = rows.partition_point(|r| r.origin.y + h <= mouse.y);
        if let Some(ghost) = &self.layers.ghost
            && i > 0
        {
            let previous = &rows[i - 1];
            if previous.number == ghost.row
                && mouse.y < previous.origin.y + h * ghost.lines.len() as f32
            {
                return true;
            }
        }
        let Some(row) = rows.get(i) else { return false };
        if mouse.y < row.origin.y {
            return self
                .layers
                .lenses()
                .binary_search_by_key(&row.number, |l| l.row)
                .is_ok()
                && mouse.y >= row.origin.y - self.zones.lens_height;
        }
        row.spans
            .iter()
            .any(|span| span.bounds(row, h).contains(mouse))
    }
    pub fn paint(&self, row: &Row) -> Option<Click> {
        if self.layers.lenses().is_empty() && row.spans.is_empty() {
            return None;
        }
        let p = crate::theme::current().language;
        let mut clicked = None;
        let lens_height = self.zones.lens_height;
        let y = row.origin.y - lens_height;
        let mut x = row.origin.x + row.indent as f32 * self.cw;
        let lenses = self.layers.lenses();
        let first = lenses.partition_point(|l| l.row < row.number);
        for (i, lens) in lenses[first..]
            .iter()
            .take_while(|l| l.row == row.number)
            .enumerate()
        {
            if i >= 32 || x >= self.text.clip_rect().right() {
                break;
            }
            let font = FontId::monospace(self.zones.font);
            if i > 0 {
                let separator = self.text.text(
                    pos2(x, y + lens_height / 2.),
                    Align2::LEFT_CENTER,
                    " | ",
                    font.clone(),
                    p.lens_fg,
                );
                x = separator.right();
            }
            let g = self
                .text
                .layout_no_wrap(lens.title.clone(), font, p.lens_fg);
            let rect = Rect::from_min_size(pos2(x, y), vec2(g.size().x, lens_height));
            let hover = self.mouse.is_some_and(|m| rect.contains(m));
            let active = hover && lens.command.is_some();
            let pos = rect.left_center() - vec2(0., g.size().y * 0.5);
            if active {
                self.response.ctx.set_cursor_icon(CursorIcon::PointingHand);
                self.text
                    .galley_with_override_text_color(pos, g, colors().link);
                if self.response.clicked_by(PointerButton::Primary) {
                    clicked = Some(Click::Lens(first + i))
                }
            } else {
                self.text.galley(pos, g, p.lens_fg);
            }
            if hover && !lens.tooltip.is_empty() {
                self.response
                    .clone()
                    .on_hover_text_at_pointer(&lens.tooltip);
            }
            x = rect.right();
        }
        if let Some(ghost) = &self.layers.ghost
            && row.number == ghost.row
        {
            let h = self.zones.line_height;
            let size = self.zones.code_size;
            for (i, s) in ghost.lines.iter().enumerate().skip(1) {
                let y = row.origin.y + i as f32 * h;
                if y >= self.text.clip_rect().bottom() {
                    break;
                }
                let g = self
                    .text
                    .layout_no_wrap(s.clone(), FontId::monospace(size), p.ghost_fg);
                if p.ghost_bg != Color32::TRANSPARENT {
                    self.text.rect_filled(
                        Rect::from_min_size(pos2(row.origin.x, y), vec2(g.size().x, h)),
                        0,
                        p.ghost_bg,
                    );
                }
                self.text
                    .galley(pos2(row.origin.x, baseline(y, h, size, &g)), g, p.ghost_fg);
            }
        }
        for span in &row.spans {
            let Some(hint) = self.layers.hints.as_ref().and_then(|h| h.get(span.index)) else {
                continue;
            };
            let rect = span.bounds(row, self.zones.line_height);
            self.text.rect_filled(rect, span.pad, p.inlay_bg[hint.kind]);
            if self.mouse.is_some_and(|pos| rect.contains(pos)) {
                let mut tooltip = hint.tooltip.clone();
                if !hint.edits.is_empty() {
                    if !tooltip.is_empty() {
                        tooltip.push('\n');
                    }
                    tooltip.push_str("Double-click to insert");
                    if self.response.double_clicked_by(PointerButton::Primary) {
                        clicked = Some(Click::Hint(span.index))
                    }
                }
                if tooltip.is_empty()
                    && self.layers.settings.inlay_maximum > 0
                    && hint.text.chars().count() > self.layers.settings.inlay_maximum as usize
                {
                    tooltip = hint.text.clone();
                }
                if !tooltip.is_empty() {
                    self.response.clone().on_hover_text_at_pointer(tooltip);
                }
            }
        }
        clicked
    }
}
