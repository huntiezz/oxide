//! Render visible rows only. Byte offsets are never converted to an absolute
//! pixel position, so adjacent positions remain reachable in multi-GB files.
use super::*;
use Action::*;
use std::sync::LazyLock;
static HEX: LazyLock<Vec<String>> =
    LazyLock::new(|| (0..256).map(|v| format!("{v:02X}")).collect());
static BITS: LazyLock<Vec<String>> =
    LazyLock::new(|| (0..256).map(|v| format!("{v:08b}")).collect());
static ASCII: LazyLock<Vec<String>> = LazyLock::new(|| {
    (0..=255u8)
        .map(|v| {
            if (32..=126).contains(&v) {
                (v as char).to_string()
            } else {
                "·".into()
            }
        })
        .collect()
});

struct Geometry {
    font: FontId,
    char_width: f32,
    line: f32,
    offset_digits: usize,
    addresses: f32,
    left: f32,
    step: f32,
    ascii: Option<f32>,
    cols: u64,
    group: u64,
    gap: f32,
}
impl Geometry {
    fn new(ui: &Ui, doc: &Document, r: Rect, size: f32) -> Self {
        let size = size.clamp(10., 28.);
        let font = FontId::monospace(size);
        let char_width = ui.fonts_mut(|f| f.glyph_width(&font, '0')).max(5.);
        let line = (size * 1.43).round();
        let offset_digits = if doc.source.len > 0x1_0000_0000 {
            16
        } else {
            8
        };
        let addresses = r.left() + 12.;
        let left = addresses + char_width * offset_digits as f32 + 21.;
        let step = if doc.mode == Mode::Bits {
            char_width * 9.
        } else {
            char_width * 3.2
        };
        let available = (r.right() - left - 16.).max(0.);
        let group = if doc.mode == Mode::Bits { 4 } else { 8 };
        let gap = char_width;
        let width = |cols: u64| cols as f32 * step + ((cols - 1) / group) as f32 * gap;
        let with_ascii = |cols: u64| width(cols) + char_width * (cols + 3) as f32;
        let max = if doc.mode == Mode::Bits { 8 } else { 32 };
        let cols = [32, 16, 8, 4, 2, 1]
            .into_iter()
            .find(|&n| n <= max && with_ascii(n) <= available)
            .or_else(|| {
                [16, 8, 4, 2, 1]
                    .into_iter()
                    .find(|&n| n <= max && width(n) <= available)
            })
            .unwrap_or(1);
        let ascii = (with_ascii(cols) <= available).then(|| left + width(cols) + 1.5 * char_width);
        Self {
            font,
            char_width,
            line,
            offset_digits,
            addresses,
            left,
            step,
            ascii,
            cols,
            group,
            gap,
        }
    }
    fn x(&self, col: u64) -> f32 {
        self.left + col as f32 * self.step + (col / self.group) as f32 * self.gap
    }
    fn hit(&self, p: Pos2, r: Rect, first: u64, len: u64) -> Option<(u64, bool)> {
        if len == 0 || p.y < r.top() || p.y > r.bottom() {
            return None;
        }
        let row = (p.y - r.top()) / self.line;
        let from = first.saturating_add((row.floor() as u64).saturating_mul(self.cols));
        if from >= len {
            return None;
        }
        let (col, ascii) = if let Some(x) = self.ascii
            && p.x >= x - self.char_width * 0.5
        {
            (((p.x - x) / self.char_width).floor() as u64, true)
        } else {
            let col = (0..self.cols)
                .find(|&i| p.x < self.x(i) + self.step - self.char_width * 0.35)
                .unwrap_or(self.cols - 1);
            (col, false)
        };
        Some((
            from.saturating_add(col.min(self.cols - 1)).min(len - 1),
            ascii,
        ))
    }
}
fn scrollbar(ui: &mut Ui, area: Rect, first: &mut u64, last: u64, visible: u64) {
    if last == 0 {
        return;
    }
    let id = ui.id().with("binary-scrollbar");
    let response = ui.interact(area, id, Sense::click_and_drag());
    let h = area.height();
    let thumb = (h * (visible as f64 / (last + visible) as f64) as f32).clamp(22f32.min(h), h);
    let span = (h - thumb).max(1.);
    let y = area.top() + span * (*first as f64 / last as f64) as f32;
    if response.is_pointer_button_down_on()
        && let Some(p) = response.interact_pointer_pos()
    {
        if ui.input(|i| i.pointer.primary_pressed()) {
            let gap = if (y..=y + thumb).contains(&p.y) {
                p.y - y
            } else {
                thumb * 0.5
            };
            ui.data_mut(|d| d.insert_temp(id, gap));
        }
        let gap = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(thumb * 0.5);
        let percent = ((p.y - area.top() - gap) as f64 / span as f64).clamp(0., 1.);
        *first = (percent * last as f64).round() as u64;
    }
    let y = area.top() + span * (*first as f64 / last as f64) as f32;
    let r = Rect::from_min_size(pos2(area.left() + 2., y), vec2(area.width() - 4., thumb));
    ui.painter().rect_filled(
        r,
        5,
        if response.hovered() || response.dragged() {
            colors().scrollbar_hover
        } else {
            colors().scrollbar
        },
    );
}
fn scroll(ui: &mut Ui, r: Rect, doc: &mut Document, g: &Geometry, visible: u64) -> u64 {
    let total = doc.source.len.div_ceil(g.cols);
    let last = total.saturating_sub(visible);
    doc.cols = g.cols;
    doc.rows = visible;
    doc.position.scroll_to_selection(g.cols, visible);
    let mut row = (doc.position.first / g.cols).min(last);
    if ui.rect_contains_pointer(r) {
        let delta = ui.input_mut(|input| {
            let d = input.smooth_scroll_delta.y;
            input.smooth_scroll_delta.y = 0.;
            d
        });
        if delta != 0. {
            doc.wheel -= delta / g.line;
            row = row
                .saturating_add_signed(doc.wheel.trunc() as i64)
                .min(last);
            doc.wheel = doc.wheel.fract();
        }
    }
    let track = Rect::from_min_max(pos2(r.right() - 13., r.top()), r.max);
    scrollbar(ui, track, &mut row, last, visible);
    doc.position.first = row.saturating_mul(g.cols);
    doc.position.first
}

pub(super) fn grid(ui: &mut Ui, doc: &mut Document, size: f32, active: bool) -> Option<Action> {
    let rect = ui.available_rect_before_wrap();
    if rect.width() < 80. || rect.height() < 42. {
        return None;
    }
    let g = Geometry::new(ui, doc, rect, size);
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), 27.));
    let area = Rect::from_min_max(pos2(rect.left(), header.bottom() + 3.), rect.max);
    let visible = (area.height() / g.line).floor().max(1.) as u64;
    let first = scroll(ui, area, doc, &g, visible);
    let end = first
        .saturating_add((visible + 1) * g.cols)
        .min(doc.source.len);
    let grid = Rect::from_min_max(area.min, pos2(area.right() - 13., area.bottom()));
    let response = ui
        .interact(grid, ui.id().with("bytes"), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Text);
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let hit = pointer.and_then(|p| g.hit(p, grid, first, doc.source.len));
    if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed())
        || response.clicked()
        || response.secondary_clicked()
    {
        clear_focus(ui.ctx());
        if let Some((at, ascii)) = hit {
            if !response.secondary_clicked() || !doc.range().contains(&at) {
                doc.position
                    .select(at, doc.source.len, ui.input(|i| i.modifiers.shift));
            }
            doc.position.ascii = ascii;
        }
    }
    if response.dragged_by(PointerButton::Primary)
        && let Some(p) = pointer
    {
        if let Some((at, _)) = hit {
            doc.position.select(at, doc.source.len, true);
        } else if p.y < grid.top() || p.y > grid.bottom() {
            let dest = if p.y < grid.top() {
                first.saturating_sub(g.cols)
            } else {
                end.saturating_add(g.cols)
            };
            doc.position.select(dest, doc.source.len, true);
            ui.ctx().request_repaint_after(Duration::from_millis(32));
        }
    }
    let mut result = None;
    response.context_menu(|ui| {
        if let Some(a) = crate::panels::toolbar(
            ui,
            &[
                BinaryCopy,
                BinaryCopyBits,
                BinaryCopyText,
                BinaryCopyOffset,
                SelectAll,
                BinarySave,
                BinaryFind,
                BinaryGoto,
                BinaryInspector,
            ],
        ) {
            result = Some(a);
        }
    });
    let head = ui.painter_at(header);
    head.rect_filled(header, 0, colors().panel);
    head.hline(
        header.x_range(),
        header.bottom() - 1.,
        Stroke::new(1f32, colors().line),
    );
    head.text(
        pos2(g.addresses, header.center().y),
        Align2::LEFT_CENTER,
        "Offset (h)",
        semibold(12.),
        colors().dim,
    );
    for c in 0..g.cols {
        let selected = doc.source.len > 0 && doc.position.head % g.cols == c;
        head.text(
            pos2(g.x(c), header.center().y),
            Align2::LEFT_CENTER,
            format!("{c:02X}"),
            FontId::monospace(12.),
            if selected {
                colors().link
            } else {
                colors().dim
            },
        );
    }
    if let Some(x) = g.ascii {
        head.text(
            pos2(x, header.center().y),
            Align2::LEFT_CENTER,
            "ASCII",
            semibold(12.),
            colors().dim,
        );
    }
    if let Err(e) = doc.page.warm(&doc.source, first, (end - first) as usize) {
        doc.message(e.to_string(), true);
        return result;
    }
    let p = ui.painter_at(grid);
    if doc.source.len == 0 {
        p.text(
            grid.center(),
            Align2::CENTER_CENTER,
            "This file is empty.",
            FontId::proportional(14.),
            colors().dim,
        );
        return result;
    }
    let range = doc.range();
    let bytes = doc.page.slice(first, (end - first) as usize);
    let active_byte = doc.position.head;
    let map = if doc.mode == Mode::Bits {
        &*BITS
    } else {
        &*HEX
    };
    let mark = if active {
        colors().select
    } else {
        colors().inactive_selection
    };
    let echo = colors().word_highlight;
    let muted = colors().dim.lerp_to_gamma(colors().bg, 0.28);
    let char_width = g.char_width;
    let cell_width = if doc.mode == Mode::Bits {
        char_width * 8.
    } else {
        char_width * 2.
    };
    for (row, data) in bytes.chunks(g.cols as usize).enumerate() {
        let offset = first + row as u64 * g.cols;
        let y = grid.top() + (row as f32 + 0.5) * g.line;
        let selected = active_byte >= offset && active_byte < offset + data.len() as u64;
        if selected {
            p.rect_filled(
                Rect::from_min_size(
                    pos2(grid.left(), y - 0.5 * g.line),
                    vec2(grid.width(), g.line),
                ),
                0,
                colors().current_line,
            );
        }
        p.text(
            pos2(g.addresses, y),
            Align2::LEFT_CENTER,
            format!("{offset:0digits$X}", digits = g.offset_digits),
            g.font.clone(),
            if selected {
                colors().active_number
            } else {
                colors().line_number
            },
        );
        for (c, &byte) in data.iter().enumerate() {
            let index = offset + c as u64;
            let x = g.x(c as u64);
            let digit = Rect::from_min_size(
                pos2(x - 2., y - g.line * 0.5),
                vec2(cell_width + 4., g.line),
            );
            let ascii = g.ascii.map(|base| {
                Rect::from_min_size(
                    pos2(base + c as f32 * char_width, y - g.line * 0.5),
                    vec2(char_width, g.line),
                )
            });
            if range.contains(&index) {
                p.rect_filled(digit, 2, if doc.position.ascii { echo } else { mark });
                if let Some(r) = ascii {
                    p.rect_filled(r, 0, if doc.position.ascii { mark } else { echo });
                }
                if index == active_byte {
                    let r = if doc.position.ascii {
                        ascii.unwrap_or(digit)
                    } else {
                        digit
                    };
                    p.rect_stroke(r, 2, Stroke::new(1f32, colors().focus), StrokeKind::Inside);
                }
            } else if response.hovered() && hit.is_some_and(|(at, _)| at == index) {
                p.rect_filled(digit, 2, colors().hover);
                if let Some(r) = ascii {
                    p.rect_filled(r, 0, colors().hover);
                }
            }
            let printable = (32..=126).contains(&byte);
            let fg = if range.contains(&index) {
                colors().strong
            } else if byte == 0 {
                muted
            } else if printable {
                colors().editor_fg
            } else if byte > 127 {
                colors().link
            } else {
                colors().dim
            };
            p.text(
                pos2(x, y),
                Align2::LEFT_CENTER,
                &map[byte as usize],
                g.font.clone(),
                fg,
            );
            if let Some(r) = ascii {
                p.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    &ASCII[byte as usize],
                    g.font.clone(),
                    if printable { fg } else { muted },
                );
            }
        }
    }
    p.vline(
        g.left - 12.,
        grid.y_range(),
        Stroke::new(1f32, colors().line),
    );
    if let Some(x) = g.ascii {
        p.vline(
            x - char_width,
            grid.y_range(),
            Stroke::new(1f32, colors().line),
        );
    }
    result
}
