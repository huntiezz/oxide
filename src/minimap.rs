//! The minimap is a row-addressable circular texture. A wheel step usually
//! uploads a few newly visible lines. A keystroke uploads one pair of pixels.
use super::{MINI_GUTTER, colors, folding, scrolling};
use crate::{buffer::Buffer, syntax::Syntax};
use eframe::egui::*;
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Geometry {
    theme: u64,
    projection: u64,
    tab: usize,
    width: usize,
    rows: usize,
}
#[derive(Clone, Copy)]
struct Snapshot {
    geometry: Geometry,
    first: usize,
    revision: u64,
    syntax: u64,
}
impl Snapshot {
    fn window(&self, lines: usize) -> Range<usize> {
        self.first..(self.first + self.geometry.rows).min(lines)
    }
    fn changes(
        &self,
        prev: Option<Self>,
        b: &Buffer,
        syntax: &Syntax,
        folds: &folding::Model,
    ) -> Range<usize> {
        let visible = self.window(folds.total(b.lines()));
        let Some(old) = prev.filter(|last| last.geometry == self.geometry) else {
            return visible;
        };
        let mut start = visible.end;
        let mut end = visible.start;
        let mut include = |range: Range<usize>| {
            if range.start < range.end && range.start < visible.end && range.end > visible.start {
                start = start.min(range.start.max(visible.start));
                end = end.max(range.end.min(visible.end));
            }
        };
        if old.first != self.first {
            include(visible.start..old.first);
            include(old.first + old.geometry.rows..visible.end);
        }
        if old.revision != self.revision {
            let Some(changes) = b.changes_since(old.revision) else {
                return visible;
            };
            for d in changes {
                let first = folds.visual(d.first);
                let last = if d.before == d.after {
                    folds.visual(d.after) + 1
                } else {
                    visible.end
                };
                include(first..last);
            }
        }
        if old.syntax != self.syntax {
            for n in syntax.colored_rows(self.revision) {
                let row = folds.visual(n);
                include(row..row + 1);
            }
        }
        start.min(end)..end
    }
}

fn slices(rows: Range<usize>, capacity: usize) -> [Range<usize>; 2] {
    debug_assert!(rows.len() <= capacity);
    let at = (rows.start + capacity - rows.start % capacity).min(rows.end);
    [rows.start..at, at..rows.end]
}

#[derive(Default)]
pub(super) struct Minimap {
    previous: Option<Snapshot>,
    texture: Option<TextureHandle>,
}
impl Minimap {
    pub(super) fn draw(
        &mut self,
        p: &Painter,
        map: scrolling::MiniLayout,
        b: &Buffer,
        syntax: &Syntax,
        folds: &folding::Model,
    ) {
        let area = map.area;
        let width = (area.width() - MINI_GUTTER) as usize;
        let capacity = map.capacity;
        if width == 0 || capacity == 0 {
            return;
        }
        let geometry = Geometry {
            theme: crate::theme::current_id(),
            projection: folds.generation(),
            tab: b.tab_size,
            width,
            rows: capacity,
        };
        let next = Snapshot {
            geometry,
            first: map.first,
            revision: b.revision,
            syntax: syntax.generation(),
        };
        let rows = next.window(folds.total(b.lines()));
        let size = [width, capacity * 2];
        let bg = colors().minimap_bg;
        if self.texture.as_ref().is_none_or(|t| t.size() != size) {
            let mut image = ColorImage::filled(size, bg);
            for range in slices(rows.clone(), capacity) {
                if !range.is_empty() {
                    let start = range.start % capacity;
                    paint(&mut image, start, range, b, syntax, folds);
                }
            }
            if let Some(texture) = &mut self.texture {
                texture.set(image, TextureOptions::NEAREST);
            } else {
                self.texture = Some(p.ctx().load_texture(
                    "editor-minimap",
                    image,
                    TextureOptions::NEAREST,
                ));
            }
        } else if let Some(texture) = &mut self.texture {
            let changes = next.changes(self.previous, b, syntax, folds);
            for range in slices(changes, capacity) {
                if range.is_empty() {
                    continue;
                }
                let destination = [0, range.start % capacity * 2];
                let mut image = ColorImage::filled([width, range.len() * 2], bg);
                paint(&mut image, 0, range, b, syntax, folds);
                texture.set_partial(destination, image, TextureOptions::NEAREST);
            }
        }
        self.previous = Some(next);
        p.rect_filled(area, 0, bg);
        if let Some(texture) = &self.texture {
            for range in slices(rows, capacity) {
                if range.is_empty() {
                    continue;
                }
                let at = range.start % capacity;
                let top = (range.start - map.first) as f32 * 2.;
                let image = Rect::from_min_size(
                    area.min + vec2(MINI_GUTTER, top),
                    vec2(width as f32, range.len() as f32 * 2.),
                );
                let uv = Rect::from_min_max(
                    pos2(0., at as f32 / capacity as f32),
                    pos2(1., (at + range.len()) as f32 / capacity as f32),
                );
                p.image(texture.id(), image, uv, Color32::WHITE);
            }
        }
    }
}

fn paint(
    image: &mut ColorImage,
    start: usize,
    rows: Range<usize>,
    b: &Buffer,
    syntax: &Syntax,
    folds: &folding::Model,
) {
    let theme = crate::theme::current();
    let code = &theme.code;
    let bg = theme.colors.minimap_bg;
    let width = image.width();
    for (offset, projected) in rows.enumerate() {
        let sample = start + offset;
        let n = folds.logical(projected);
        let cached = syntax.cached_line(n, b.revision);
        let fallback;
        let (s, spans) = if let Some(line) = cached {
            line
        } else {
            let line = b.rope.line(n);
            if line.len_bytes() <= 4096
                && let Some(s) = line.as_str()
            {
                (s, &[][..])
            } else {
                fallback = line.chars().take(width).collect::<String>();
                (fallback.as_str(), &[][..])
            }
        };
        let mut it = spans.iter().peekable();
        let mut x = 0;
        let comment = s.trim_start().starts_with("//") || s.trim_start().starts_with("/*");
        let mut quote = None;
        for (i, ch) in s.char_indices() {
            if x >= width {
                break;
            }
            if ch == '\t' {
                x += b.tab_size - x % b.tab_size;
                continue;
            }
            if ch.is_whitespace() {
                x += 1;
                continue;
            }
            while it.peek().is_some_and(|(end, _)| *end <= i) {
                it.next();
            }
            let color = if let Some((_, c)) = it.peek() {
                *c
            } else if comment {
                code.comment
            } else if matches!(ch, '\'' | '"' | '`') {
                quote = if quote == Some(ch) { None } else { Some(ch) };
                code.string
            } else if quote.is_some() {
                code.string
            } else if ch.is_ascii_digit() {
                code.number
            } else if ch.is_uppercase() {
                code.type_name
            } else if matches!(ch, '(' | ')' | '[' | ']' | '{' | '}') {
                code.brackets[0]
            } else {
                theme.colors.editor_fg
            };
            // Two vertical samples keep the shapes of descenders,
            // punctuation and capitals legible at one pixel per column.
            let (upper, lower) = match ch {
                '.' | ',' | '_' => (0., 0.19),
                '"' | '\'' | '-' => (0.32, 0.),
                'i' | 'j' | 'l' => (0.27, 0.24),
                't' | 'r' => (0.34, 0.15),
                'm' | 'w' | 'p' | 'g' | 'y' => (0.42, 0.39),
                'A'..='Z' | '0'..='9' => (0.61, 0.31),
                _ => (0.38, 0.26),
            };
            image[(x, sample * 2)] = bg.lerp_to_gamma(color, upper);
            image[(x, sample * 2 + 1)] = bg.lerp_to_gamma(color, lower);
            x += ch.width().unwrap_or(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texture_updates_for_a_keystroke_only_upload_the_changed_line() {
        let ctx = Context::default();
        let area = Rect::from_min_size(Pos2::ZERO, vec2(900., 800.));
        let mut b = Buffer::new(&"let a = 1;\n".repeat(2000));
        b.track_lines();
        let folds = folding::Model::default();
        let syntax = Syntax::default();
        let mut mini = Minimap::default();
        let layout = scrolling::Layout::new(area, area.shrink(60.), 88., 20., b.lines());
        let draw = |mini: &mut Minimap, b: &Buffer, scroll: f32| {
            let map = layout.mini(vec2(0., scroll)).unwrap();
            let out = ctx.run(RawInput::default(), |ctx| {
                let p = ctx.layer_painter(LayerId::background());
                mini.draw(&p, map, b, &syntax, &folds);
            });
            let id = mini.texture.as_ref().unwrap().id();
            out.textures_delta
                .set
                .into_iter()
                .filter(|(texture, _)| *texture == id)
                .map(|(_, change)| (change.pos, change.image.size()))
                .collect::<Vec<_>>()
        };
        assert_eq!(draw(&mut mini, &b, 0.), [(None, [80, 800])]);
        b.set_cursor(b.pos(100, 0), false);
        b.insert("π");
        assert_eq!(draw(&mut mini, &b, 0.), [(Some([0, 200]), [80, 2])]);
        assert!(draw(&mut mini, &b, 0.).is_empty());
        assert_eq!(draw(&mut mini, &b, 80.), [(Some([0, 0]), [80, 6])]);
        assert_eq!(draw(&mut mini, &b, 0.), [(Some([0, 0]), [80, 6])]);
    }
    #[test]
    fn dirty_rows_are_bounded_by_edits_and_circular_scroll() {
        let mut b = Buffer::new(&"let a = 1;\n".repeat(2000));
        b.track_lines();
        let folds = folding::Model::default();
        let syntax = Syntax::default();
        let geometry = Geometry {
            theme: 1,
            projection: 0,
            tab: 4,
            width: 80,
            rows: 400,
        };
        let a = Snapshot {
            geometry,
            first: 40,
            revision: 0,
            syntax: 0,
        };
        let mut c = a;
        c.first = 43;
        assert_eq!(c.changes(Some(a), &b, &syntax, &folds), 440..443);
        assert_eq!(a.changes(Some(c), &b, &syntax, &folds), 40..43);
        assert_eq!(slices(395..402, 400), [395..400, 400..402]);
        b.set_cursor(b.pos(100, 0), false);
        b.insert("x");
        c.first = 40;
        c.revision = b.revision;
        assert_eq!(c.changes(Some(a), &b, &syntax, &folds), 100..101);
        b.insert("\n");
        c.revision = b.revision;
        assert_eq!(c.changes(Some(a), &b, &syntax, &folds), 100..440);
        let prev = c;
        b.set_cursor(b.pos(600, 0), false);
        b.insert("x");
        c.revision = b.revision;
        assert!(c.changes(Some(prev), &b, &syntax, &folds).is_empty());
        b.undo();
        c.revision = b.revision;
        assert_eq!(c.changes(Some(prev), &b, &syntax, &folds), 40..440);
    }
}
