//! Native-sized scrollbar and keyboard navigation for rendered Markdown.
use super::*;

#[derive(Default)]
pub(super) struct Rail {
    pub y: f32,
    page: f32,
    max: f32,
    grab: f32,
    pending: Option<f32>,
}
impl Rail {
    pub fn key(&mut self, key: Key, mods: Modifiers) -> bool {
        if mods.alt || mods.shift {
            return false;
        }
        let y = self.pending.unwrap_or(self.y);
        let page = (self.page - 24.).max(22.);
        let target = match key {
            Key::Home => 0.,
            Key::End => self.max,
            Key::PageUp => y - page,
            Key::PageDown | Key::Space => y + page,
            Key::ArrowUp => y - 22.4,
            Key::ArrowDown => y + 22.4,
            _ => return false,
        };
        self.pending = Some(target.clamp(0., self.max));
        true
    }
    pub fn start(&mut self, path: &Option<PathBuf>) -> ScrollArea {
        let scroll = ScrollArea::vertical()
            .id_salt(("markdown-preview", path))
            .auto_shrink([false, false])
            .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden);
        if let Some(y) = self.pending.take() {
            scroll.vertical_scroll_offset(y)
        } else {
            scroll
        }
    }
    pub fn finish(&mut self, ui: &mut Ui, out: scroll_area::ScrollAreaOutput<()>) -> bool {
        let r = out.inner_rect;
        let prev = self.y;
        self.page = r.height();
        self.max = (out.content_size.y - self.page).max(0.);
        self.y = out.state.offset.y.clamp(0., self.max);
        if r.height() < 65. || self.max < 1. {
            return false;
        }
        let track = Rect::from_min_max(
            pos2(r.right() - 15., r.top() + 18.),
            pos2(r.right(), r.bottom() - 18.),
        );
        let height = track.height();
        let thumb = (height * self.page / out.content_size.y.max(1.)).clamp(22., height);
        let span = (height - thumb).max(1.);
        let top = track.top() + span * self.y / self.max;
        let id = ui.id().with("preview-scroll");
        let response = ui.interact(track, id, Sense::click_and_drag());
        let p = ui.painter_at(r);
        let fill = if response.hovered() || response.dragged() {
            colors().scrollbar_hover
        } else {
            colors().scrollbar
        };
        p.rect_filled(
            Rect::from_min_size(pos2(track.left() + 3., top), vec2(9., thumb)),
            5,
            fill,
        );
        for (i, direction) in [-1., 1.].into_iter().enumerate() {
            let center = pos2(
                track.center().x,
                if i == 0 {
                    r.top() + 8.
                } else {
                    r.bottom() - 8.
                },
            );
            let arrow = Rect::from_center_size(center, Vec2::splat(15.));
            let button = ui.interact(arrow, id.with(i), Sense::click());
            if button.clicked() {
                self.pending = Some((self.y + direction * 44.8).clamp(0., self.max));
            }
            let color = if button.hovered() {
                colors().text
            } else {
                colors().dim.gamma_multiply(0.7)
            };
            let points = vec![
                center + vec2(-4.5, -3. * direction),
                center + vec2(4.5, -3. * direction),
                center + vec2(0., 3.5 * direction),
            ];
            p.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        if response.is_pointer_button_down_on()
            && let Some(p) = response.interact_pointer_pos()
        {
            if ui.input(|i| i.pointer.primary_pressed()) {
                self.grab = if (top..=top + thumb).contains(&p.y) {
                    p.y - top
                } else {
                    thumb * 0.5
                };
            }
            let v = ((p.y - track.top() - self.grab) / span).clamp(0., 1.);
            self.pending = Some(v * self.max);
        }
        if self.pending.is_some() {
            ui.ctx().request_repaint();
        }
        (self.y - prev).abs() > 1.
    }
}
