//! Pixel-precise scrolling. Wheel steps ease toward their accumulated target,
//! while touchpads, minimap scrubbing and scrollbar drags stay at the pointer.
use super::{SCROLLBAR, colors, ease};
use eframe::egui::*;
use std::time::Duration;

const WHEEL_DURATION: f64 = 0.120;
const FADE_DELAY: f64 = 0.55;
const FADE_DURATION: f64 = 0.16;
const HORIZONTAL: f32 = 12.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Horizontal,
    Vertical,
    Minimap,
}
impl Axis {
    fn point(self, pos: Pos2) -> f32 {
        if self == Axis::Horizontal {
            pos.x
        } else {
            pos.y
        }
    }
    fn value(self, p: Vec2) -> f32 {
        if self == Axis::Horizontal { p.x } else { p.y }
    }
    fn set(self, p: &mut Vec2, x: f32) {
        if self == Axis::Horizontal {
            p.x = x;
        } else {
            p.y = x;
        }
    }
}

#[derive(Clone, Copy)]
struct Rail {
    axis: Axis,
    track: Rect,
    thumb: Rect,
    max: f32,
}
impl Rail {
    fn new(axis: Axis, track: Rect, viewport: f32, max: f32, offset: f32) -> Self {
        let length = axis.value(track.size()).max(0.);
        let width = (length * viewport / (max + viewport).max(1.))
            .max(24.)
            .min(length);
        let start = offset.clamp(0., max) * (length - width) / max.max(1.);
        let thumb = if axis == Axis::Horizontal {
            Rect::from_min_size(track.min + vec2(start, 0.), vec2(width, track.height()))
        } else {
            Rect::from_min_size(track.min + vec2(0., start), vec2(track.width(), width))
        };
        Self {
            axis,
            track,
            thumb,
            max,
        }
    }
    fn units_per_pixel(self) -> f32 {
        self.max
            / self
                .axis
                .value(self.track.size() - self.thumb.size())
                .max(1.)
    }
    fn drag(self, origin: Pos2, current: Vec2, mini: Option<MiniLayout>, h: f32) -> Drag {
        let point = self.axis.point(origin);
        let offset = if self.thumb.contains(origin) {
            self.axis.value(current)
        } else if self.axis == Axis::Minimap
            && let Some(map) = mini
        {
            // The minimap shows a sliding window in large files. A click
            // centers the code at this pixel, not the same percentage of file.
            (map.first as f32 + (point - self.track.top() - self.thumb.height() * 0.5) * 0.5) * h
        } else {
            (point - self.axis.point(self.track.min) - self.axis.value(self.thumb.size()) * 0.5)
                * self.units_per_pixel()
        };
        Drag {
            axis: self.axis,
            point,
            offset: offset.clamp(0., self.max),
            scale: self.units_per_pixel(),
            max: self.max,
        }
    }
}
#[derive(Clone, Copy)]
struct Drag {
    axis: Axis,
    point: f32,
    offset: f32,
    scale: f32,
    max: f32,
}
impl Drag {
    fn at(self, pos: Pos2) -> f32 {
        (self.offset + (self.axis.point(pos) - self.point) * self.scale).clamp(0., self.max)
    }
}

#[derive(Clone, Copy)]
pub(super) struct MiniLayout {
    pub first: usize,
    pub capacity: usize,
    pub area: Rect,
    rail: Rail,
}
impl MiniLayout {
    fn new(area: Rect, lines: usize, h: f32, y: f32) -> Self {
        let capacity = ((area.height() / 2.).floor() as usize).max(1).min(lines);
        let max = (lines - 1) as f32 * h;
        let thumb_height = (area.height() / h * 2.).min(area.height());
        let travel = (area.height() - thumb_height).clamp(0., (lines - 1) as f32 * 2.);
        let y = y.clamp(0., max);
        let start = y * travel / max.max(1.);
        let first = ((y / h - start * 0.5).round() as usize).min(lines - 1);
        let thumb =
            Rect::from_min_size(area.min + vec2(0., start), vec2(area.width(), thumb_height));
        let rail = Rail {
            axis: Axis::Minimap,
            track: Rect::from_min_size(area.min, vec2(area.width(), travel + thumb_height)),
            thumb,
            max,
        };
        Self {
            area,
            capacity,
            first,
            rail,
        }
    }
    pub(super) fn marker(&self, row: usize) -> Option<f32> {
        let row = row.checked_sub(self.first)?;
        (row < self.capacity).then_some(self.area.top() + row as f32 * 2.)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    area: Rect,
    body: Rect,
    map: f32,
    h: f32,
    lines: usize,
}
impl Layout {
    pub(super) fn new(area: Rect, body: Rect, map: f32, h: f32, lines: usize) -> Self {
        Self {
            area,
            body,
            map,
            h,
            lines,
        }
    }
    fn vertical(self, scroll: Vec2) -> Rail {
        let mut track = self.area;
        track.min.x = track.right() - SCROLLBAR + 1.;
        Rail::new(
            Axis::Vertical,
            track,
            self.area.height(),
            (self.lines - 1) as f32 * self.h,
            scroll.y,
        )
    }
    fn horizontal(self, scroll: Vec2, max: f32) -> Option<Rail> {
        if max < 1. {
            return None;
        }
        let mut track = self.body;
        track.min.y = track.top().max(track.bottom() - HORIZONTAL);
        Some(Rail::new(
            Axis::Horizontal,
            track,
            self.body.width(),
            max,
            scroll.x,
        ))
    }
    pub(super) fn mini(self, scroll: Vec2) -> Option<MiniLayout> {
        if self.map <= 0. {
            return None;
        }
        let area = Rect::from_min_size(
            pos2(self.area.right() - SCROLLBAR - self.map, self.area.top()),
            vec2(self.map, self.area.height()),
        );
        Some(MiniLayout::new(area, self.lines, self.h, scroll.y))
    }
    fn hovered(self, point: Pos2, scroll: Vec2, max_x: f32) -> Option<Rail> {
        if let Some(map) = self.mini(scroll)
            && map.area.contains(point)
        {
            return Some(map.rail);
        }
        let vertical = self.vertical(scroll);
        if vertical.track.contains(point) {
            return Some(vertical);
        }
        self.horizontal(scroll, max_x)
            .filter(|rail| rail.track.contains(point))
    }
}

#[derive(Default)]
struct Wheel {
    delta: Vec2,
    precise: bool,
}
impl Wheel {
    fn read(input: &InputState, h: f32, viewport: Vec2) -> Self {
        let mut result = Self::default();
        for event in &input.events {
            let Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                continue;
            };
            if modifiers.command || modifiers.ctrl {
                continue;
            }
            let amount = if modifiers.shift && delta.x == 0. {
                vec2(delta.y, 0.)
            } else {
                *delta
            };
            let points = match unit {
                MouseWheelUnit::Point => {
                    result.precise = true;
                    amount
                }
                MouseWheelUnit::Line => amount * (h * 3.),
                MouseWheelUnit::Page => amount * viewport,
            };
            result.delta -= points;
        }
        result
    }
    fn apply(self, current: &mut Vec2, target: &mut Vec2) {
        for axis in 0..2 {
            let delta = self.delta[axis];
            if delta == 0. {
                continue;
            }
            // Never make the user unwind a queued movement to reverse it.
            if self.precise || delta * (target[axis] - current[axis]) < 0. {
                target[axis] = current[axis];
            }
            target[axis] += delta;
            if self.precise {
                current[axis] = target[axis];
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Tween {
    start: f64,
    from: Vec2,
    goal: Vec2,
}
impl Tween {
    fn at(self, now: f64) -> Vec2 {
        self.from + (self.goal - self.from) * ease((now - self.start) / WHEEL_DURATION)
    }
}

#[derive(Default)]
pub(super) struct State {
    drag: Option<Drag>,
    over: Option<Axis>,
    active: Option<f64>,
    tween: Option<Tween>,
    pub max_x: f32,
}
impl State {
    pub(super) fn cancel(&mut self) {
        self.tween = None;
    }
    fn advance(&mut self, now: f64, scroll: &mut Vec2) {
        if let Some(tween) = self.tween {
            *scroll = tween.at(now);
            if now >= tween.start + WHEEL_DURATION || (*scroll - tween.goal).length_sq() < 0.0025 {
                *scroll = tween.goal;
                self.tween = None;
            }
        }
    }
    pub(super) fn interact(
        &mut self,
        response: &Response,
        layout: Layout,
        now: f64,
        scroll: &mut Vec2,
        target: &mut Vec2,
    ) -> bool {
        self.advance(now, scroll);
        let ctx = &response.ctx;
        let (mouse, origin, pressed, down) = ctx.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        let over = |p| layout.hovered(p, *scroll, self.max_x);
        self.over = if response.hovered() {
            mouse.and_then(over).map(|r| r.axis)
        } else {
            None
        };
        if self.drag.is_none()
            && (pressed || response.clicked_by(PointerButton::Primary))
            && (response.hovered() || response.is_pointer_button_down_on())
            && let Some(point) = origin.or(mouse)
            && let Some(rail) = over(point)
        {
            self.drag = Some(rail.drag(point, *scroll, layout.mini(*scroll), layout.h));
        }
        let dragging = self.drag.is_some();
        if let Some(drag) = self.drag {
            if let Some(point) = mouse {
                self.cancel();
                *target = *scroll;
                drag.axis.set(target, drag.at(point));
                *scroll = *target;
                self.active = Some(now);
            }
            if !down {
                self.drag = None;
            }
        } else if response.hovered() {
            let wheel = ctx.input(|i| Wheel::read(i, layout.h, layout.body.size()));
            if wheel.delta != Vec2::ZERO {
                if wheel.precise {
                    self.cancel();
                }
                wheel.apply(scroll, target);
                self.active = Some(now);
            }
        }
        if response.hovered() || dragging {
            self.active = Some(now);
            ctx.set_cursor_icon(if self.over.is_some() || dragging {
                CursorIcon::Default
            } else {
                CursorIcon::Text
            });
        }
        dragging || self.over.is_some()
    }
    pub(super) fn transition(
        &mut self,
        now: f64,
        scroll: &mut Vec2,
        target: Vec2,
        viewport: Vec2,
        motion: bool,
    ) -> bool {
        let d = target - *scroll;
        if !motion || d.x.abs() >= viewport.x || d.y.abs() >= viewport.y || d.length_sq() < 0.0025 {
            self.cancel();
            *scroll = target;
            return false;
        }
        if self.tween.is_none_or(|t| t.goal != target) {
            self.tween = Some(Tween {
                start: now,
                from: *scroll,
                goal: target,
            });
        }
        true
    }
    fn opacity(&self, ctx: &Context, now: f64, motion: bool, hovered: bool) -> f32 {
        if hovered || self.drag.is_some() {
            return 1.;
        }
        let Some(last) = self.active else {
            return 0.;
        };
        let dt = (now - last).max(0.);
        if dt < FADE_DELAY {
            ctx.request_repaint_after(Duration::from_secs_f64(FADE_DELAY - dt));
            return 1.;
        }
        if !motion || dt >= FADE_DELAY + FADE_DURATION {
            return 0.;
        }
        ctx.request_repaint();
        1. - ease((dt - FADE_DELAY) / FADE_DURATION)
    }
    pub(super) fn draw(
        &self,
        p: &Painter,
        layout: Layout,
        scroll: Vec2,
        response: &Response,
        now: f64,
        motion: bool,
    ) {
        let hovered = |axis| self.over == Some(axis) || self.drag.is_some_and(|d| d.axis == axis);
        let theme = colors();
        let opacity = self.opacity(&response.ctx, now, motion, response.hovered());
        let vertical = layout.vertical(scroll);
        let rail = vertical.track.left() - 1.;
        p.rect_filled(
            Rect::from_min_size(
                pos2(rail, layout.area.top()),
                vec2(1., layout.area.height()),
            ),
            0,
            theme.scrollbar_border.gamma_multiply(0.55),
        );
        if let Some(map) = layout.mini(scroll)
            && hovered(Axis::Minimap)
        {
            p.rect_filled(
                map.rail.thumb,
                0,
                theme
                    .minimap_slider
                    .gamma_multiply(if self.drag.is_some() { 0.83 } else { 0.55 }),
            );
        }
        if opacity == 0. {
            return;
        }
        let draw = |bar: Rail| {
            let color = if hovered(bar.axis) {
                theme.scrollbar_hover
            } else {
                theme.scrollbar
            };
            p.rect_filled(bar.thumb, 0, color.gamma_multiply(opacity));
        };
        draw(vertical);
        if let Some(horizontal) = layout.horizontal(scroll, self.max_x) {
            draw(horizontal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel_curves_are_wall_clock_based_and_retarget_without_a_jump() {
        let viewport = vec2(800., 500.);
        for hz in [60, 120, 240, 480] {
            let mut s = State::default();
            let mut at = Vec2::ZERO;
            let goal = vec2(50., 110.);
            assert!(s.transition(0., &mut at, goal, viewport, true));
            for i in 1..=hz / 5 {
                let t = i as f64 / hz as f64;
                s.advance(t, &mut at);
                s.transition(t, &mut at, goal, viewport, true);
                assert!((at - goal * ease(t / WHEEL_DURATION)).length() < 0.051);
            }
            assert_eq!(at, goal);
            assert!(s.tween.is_none());
            assert!(s.transition(1., &mut at, goal * 2., viewport, true));
            s.advance(1.05, &mut at);
            let midway = at;
            assert!(s.transition(1.05, &mut at, goal * 3., viewport, true));
            assert_eq!(at, midway);
            assert!(!s.transition(1.05, &mut at, goal, viewport, false));
            assert_eq!(at, goal);
            assert!(s.tween.is_none());
        }
    }
    #[test]
    fn drag_preserves_grab_offset_and_reaches_both_ends() {
        let view = Rect::from_min_size(pos2(10., 20.), vec2(900., 800.));
        let layout = Layout::new(view, view.shrink(12.), 88., 20., 81);
        let at = vec2(50., 800.);
        let rail = layout.vertical(at);
        let grab = rail.thumb.left_top() + vec2(4., 2.);
        let drag = rail.drag(grab, at, None, 20.);
        assert_eq!(drag.at(grab), 800.);
        assert!((drag.at(grab + vec2(0., 100.)) - 1100.).abs() < 0.01);
        assert_eq!(drag.at(grab - vec2(0., 400.)), 0.);
        assert_eq!(drag.at(grab + vec2(0., 400.)), 1600.);
        let horizontal = layout.horizontal(at, 100.).unwrap();
        let grab = horizontal.thumb.center();
        assert_eq!(horizontal.drag(grab, at, None, 20.).at(grab), 50.);
    }
    #[test]
    fn minimap_projects_long_and_short_documents_at_two_pixels_per_line() {
        let area = Rect::from_min_size(pos2(10., 20.), vec2(70., 800.));
        let short = MiniLayout::new(area, 90, 20., 400.);
        assert_eq!(short.first, 0);
        assert_eq!(short.capacity, 90);
        assert_eq!(short.rail.thumb.top(), 60.);
        assert_eq!(short.marker(40), Some(100.));
        let middle = MiniLayout::new(area, 10001, 20., 100000.);
        assert_eq!(middle.first, 4820);
        assert_eq!(middle.capacity, 400);
        assert_eq!(middle.marker(5000), Some(middle.rail.thumb.top()));
        assert_eq!(middle.marker(4900), Some(180.));
        assert_eq!(middle.marker(0), None);
        let end = MiniLayout::new(area, 10001, 20., 200000.);
        assert_eq!(end.rail.thumb.bottom(), area.bottom());
        assert_eq!(end.marker(10000), Some(end.rail.thumb.top()));
    }
}
