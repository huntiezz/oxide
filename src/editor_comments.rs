//! Thread markers share the line-decoration column with folding. Reserve the
//! extra space only when a provider has a projection for this exact revision.
use crate::{
    buffer::Buffer,
    extensions::{CommentGutter, CommentMarker as Marker},
    theme::CommentColors,
};
use eframe::egui::*;

#[derive(Clone, Copy)]
struct Press {
    anchor: usize,
    kind: Marker,
    revision: u64,
}

#[derive(Default)]
pub(crate) struct State {
    press: Option<Press>,
    pub(crate) click: Option<(usize, usize)>,
}

impl State {
    pub(super) fn dragging(&self) -> bool {
        self.press.is_some()
    }
}

pub(super) struct Lane<'a> {
    gutter: Option<&'a CommentGutter>,
    left: f32,
    hover: Option<usize>,
    button: Option<Marker>,
    drag: Option<(usize, usize)>,
    pub(super) captured: bool,
}

impl<'a> Lane<'a> {
    pub(super) fn new(gutter: Option<&'a CommentGutter>, left: f32) -> Self {
        Self {
            gutter,
            left,
            hover: None,
            button: None,
            drag: None,
            captured: false,
        }
    }

    pub(super) fn interact(
        &mut self,
        ctx: &Context,
        state: &mut State,
        buffer: &Buffer,
        pointer: Option<(Pos2, usize)>,
    ) {
        let Some(gutter) = self.gutter else {
            self.captured = state.press.take().is_some();
            return;
        };
        let (pressed, down, released) = ctx.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
            )
        });
        let hit = pointer.and_then(|(p, row)| {
            self.hover = Some(row);
            if !(self.left..self.left + 21.).contains(&p.x) {
                return None;
            }
            Some((row, gutter.marker(row)?))
        });
        // A text selection that started in the code and crosses the gutter
        // is still a text drag. Only a press in the gutter can start a review.
        let hit = hit.filter(|_| pressed || !down || state.press.is_some());
        self.button = hit.map(|(_, kind)| kind);
        if pressed {
            state.press = hit.map(|(anchor, kind)| Press {
                anchor,
                kind,
                revision: buffer.revision,
            });
        }
        self.captured = hit.is_some() || state.press.is_some();
        if self.captured {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let Some(press) = state.press else { return };
        if released || !down {
            state.press = None;
        }
        let Some((_, row)) = pointer else { return };
        if press.revision != buffer.revision || gutter.marker(press.anchor) != Some(press.kind) {
            return;
        }
        if press.kind == Marker::Add && row != press.anchor {
            // A drag is allowed to cross folded lines, but cannot escape the
            // contiguous interval returned by the extension.
            if let Some((low, high)) = gutter.range(press.anchor) {
                let row = row.clamp(low, high);
                self.drag = Some((row.min(press.anchor), row.max(press.anchor)));
                self.hover = Some(row);
                if released {
                    state.click = self.drag;
                }
            }
        } else if released && hit == Some((press.anchor, press.kind)) {
            let mut range = (row, row);
            let selection = buffer.primary();
            if press.kind == Marker::Add
                && !selection.is_empty()
                && let Some((low, high)) = gutter.range(row)
            {
                let first = buffer.row_col(selection.start()).0;
                let last = buffer.row_col(selection.end()).0;
                if low <= first && first <= row && row <= last && last <= high {
                    range = (first, last);
                }
            }
            state.click = Some(range);
        }
    }

    pub(super) fn tooltip(&self) -> Option<&'static str> {
        if self.drag.is_some() {
            return None;
        }
        Some(match self.button? {
            Marker::Add => "Add Comment",
            Marker::Unresolved => "Show Unresolved Comment",
            Marker::Resolved => "Show Resolved Comment",
            Marker::Draft => "Show Draft Comment",
            Marker::Comment => "Show Comment",
        })
    }

    pub(super) fn paint(
        &self,
        painter: &Painter,
        row: usize,
        y: f32,
        h: f32,
        colors: &CommentColors,
    ) {
        let Some(marker) = self.gutter.and_then(|g| g.marker(row)) else {
            return;
        };
        let bar = |top: f32, height: f32| {
            painter.rect_filled(
                Rect::from_min_size(pos2(self.left + 10., top), vec2(3., height)),
                0,
                colors.range,
            );
        };
        if marker == Marker::Add && self.hover != Some(row) {
            if self
                .drag
                .is_some_and(|(first, last)| (first..=last).contains(&row))
            {
                let mut top = y + 1.;
                while top < y + h {
                    bar(top, 3f32.min(y + h - top));
                    top += 6.;
                }
            } else {
                bar(y, h);
            }
            return;
        }
        let (glyph, fg) = match marker {
            Marker::Add => ("\u{ea60}", colors.glyph),
            Marker::Unresolved => ("\u{ec0a}", colors.unresolved),
            Marker::Draft => ("\u{ec0e}", colors.draft),
            Marker::Comment | Marker::Resolved => ("\u{ea6b}", colors.glyph),
        };
        let center = pos2(self.left + 11.5, y + h * 0.5);
        painter.rect_filled(
            Rect::from_center_size(center, vec2(19., h)),
            3,
            colors.range,
        );
        let size: f32 = if marker == Marker::Add { 16. } else { 13. };
        painter.text(
            center,
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(size.min(h)),
            fg,
        );
    }

    pub(super) fn overview(&self, colors: &CommentColors, mut mark: impl FnMut(usize, Color32)) {
        if let Some(gutter) = self.gutter {
            for (row, kind) in gutter.threads() {
                let color = match kind {
                    Marker::Draft => colors.overview_draft,
                    Marker::Unresolved => colors.overview_unresolved,
                    _ => colors.overview,
                };
                mark(row, color);
            }
        }
    }
}
