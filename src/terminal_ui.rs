//! Terminal groups, pane controls and the VT viewport. Every PTY owns its
//! focus ID, scroll position, selection and find widget across tab switches.
use super::*;
use crate::{
    icons as i,
    style::{action_button, button_motion},
};
use egui::{PointerButton, Pos2, Response, RichText, Sense, Stroke, pos2};

pub(crate) fn menu_control(ui: &mut Ui, glyph: &str, hint: &str) -> Response {
    let (width, size, dx) = match glyph {
        i::CHEVRON_DOWN => (14., 12., -2.),
        i::ADD => (20., 16., 1.),
        _ => (25., 16., -1.),
    };
    let (rect, response) = control_rect(ui, width, hint);
    ui.painter().text(
        rect.center() + vec2(dx, 0.),
        egui::Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(size),
        colors().text,
    );
    response
}
fn control_rect(ui: &mut Ui, width: f32, hint: &str) -> (Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 22.), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), hint));
    let (hover, press) = button_motion(ui, &response);
    if hover > 0. {
        ui.painter().rect_filled(
            rect.shrink(1. + press),
            4,
            colors().hover.gamma_multiply(hover),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            4,
            Stroke::new(1f32, colors().focus),
            egui::StrokeKind::Inside,
        );
    }
    (
        rect.translate(vec2(0., press * 0.7)),
        response
            .on_hover_text(hint)
            .on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}
const DIVIDER: f32 = 5.;
const SAFE_PANE: f32 = 124.;

#[derive(Clone, Copy)]
enum Action {
    Activate(usize),
    Next(bool),
    New,
    Split(usize),
    Unsplit(usize),
    Close(usize),
    Restart(usize),
}
struct Pane {
    index: usize,
    rect: Rect,
    active: bool,
    focus: bool,
    split: bool,
}
fn dimensions(rect: Rect, cell: Vec2) -> (Rect, PtySize) {
    let top = rect.min + vec2(20., 10.);
    let end = (rect.max - vec2(11., 5.)).max(top + vec2(2., 1.));
    let grid = Rect::from_min_max(top, end);
    let size = PtySize {
        cols: (grid.width() / cell.x).clamp(2., 640.) as u16,
        rows: (grid.height() / cell.y).clamp(1., 240.) as u16,
        pixel_width: cell.x.round() as u16,
        pixel_height: cell.y.round() as u16,
    };
    (grid, size)
}

fn word_at(screen: &Screen, row: u16, col: u16) -> Option<(Cell, Cell)> {
    let (rows, cols) = screen.size();
    if row >= rows || col >= cols {
        return None;
    }
    let mut col = col;
    if screen.cell(row, col)?.is_wide_continuation() {
        col = col.saturating_sub(1);
    }
    let category = |c| -> Option<u8> {
        let cell = screen.cell(row, c)?;
        let ch = cell.contents().chars().next().unwrap_or(' ');
        Some(if cell.is_wide_continuation() {
            3
        } else if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || matches!(ch, '_' | '-') {
            1
        } else {
            2
        })
    };
    let group = category(col)?;
    let mut start = col;
    let mut end = col + 1;
    while start > 0 {
        let before = start.saturating_sub(if category(start - 1) == Some(3) { 2 } else { 1 });
        if category(before) != Some(group) {
            break;
        }
        start = before;
    }
    while end < cols && matches!(category(end),Some(k) if k==group||k==3) {
        end += 1;
    }
    Some(((row, start), (row, end)))
}

impl Session {
    fn select_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let state = self.shared.lock().ok()?;
        let screen = state.parser.screen();
        let ((r1, c1), (r2, c2)) = (a.min(b), a.max(b));
        let cols = screen.size().1;
        Some(screen.contents_between(r1, c1.min(cols), r2, c2.min(cols)))
    }
    fn begin_find(&mut self) {
        self.search.start(self.select_text());
    }
    fn set_offset(&mut self, offset: usize) {
        if let Ok(mut state) = self.shared.lock() {
            state.parser.screen_mut().set_scrollback(offset);
            state.dirty = true;
            self.selection = None;
        }
    }

    fn scrollbar(&mut self, ui: &mut Ui, rect: Rect) {
        let max = self.view.history;
        if max == 0 || rect.height() < 22. {
            return;
        }
        let track = Rect::from_min_max(pos2(rect.right() - 10., rect.top()), rect.max);
        let rows = f32::from(self.size.rows);
        let size = (track.height() * rows / (rows + max as f32)).clamp(20., track.height());
        let range = (track.height() - size).max(0.);
        let y = track.top() + range * (1. - self.view.offset as f32 / max as f32);
        let thumb = Rect::from_min_size(pos2(track.left() + 1., y), vec2(8., size));
        let bar = ui.interact(track, self.id.with("scrollbar"), Sense::click_and_drag());
        if (bar.clicked() || bar.dragged())
            && range >= 1.
            && let Some(point) = bar.interact_pointer_pos()
        {
            let grab = ui
                .input(|i| i.pointer.press_origin())
                .filter(|p| thumb.contains(*p))
                .map_or(size * 0.5, |p| p.y - thumb.top());
            let fraction = ((point.y - track.top() - grab) / range).clamp(0., 1.);
            self.set_offset(((1. - fraction) * max as f32).round() as usize);
            ui.ctx().request_repaint();
        }
        let p = ui.painter_at(rect);
        p.vline(
            track.left(),
            track.y_range(),
            Stroke::new(1f32, colors().scrollbar_border),
        );
        p.rect_filled(
            thumb,
            4,
            if bar.hovered() || bar.dragged() {
                colors().scrollbar_hover
            } else {
                colors().scrollbar
            },
        );
    }

    fn paste_review(&mut self, ctx: &Context) {
        let Some(text) = &self.paste else { return };
        let response = egui::Modal::new(self.id.with("paste")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(205., 420.));
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            ui.label(RichText::new("Paste multiple lines?").font(crate::style::semibold(16.)));
            ui.label("The shell may run each line immediately.");
            let height = (ctx.content_rect().height() - 190.).clamp(75., 190.);
            egui::ScrollArea::vertical()
                .min_scrolled_height(height)
                .max_height(height)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(text.chars().take(5000).collect::<String>()).monospace(),
                        )
                        .wrap(),
                    );
                });
            if text.chars().nth(5000).is_some() {
                ui.weak("Only the first 5,000 characters are shown.");
            }
            ui.horizontal(|ui| {
                let paste = action_button(ui, "Paste", true).clicked();
                if action_button(ui, "Cancel", false).clicked() {
                    ui.close();
                }
                paste
            })
            .inner
        });
        if response.inner || response.should_close() {
            if let Some(text) = self.paste.take()
                && response.inner
            {
                self.write(paste_bytes(text, self.view.bracketed));
            }
            self.restore_focus = true;
            ctx.request_repaint();
        }
    }

    fn keys(&mut self, ctx: &Context, index: usize) -> Option<Action> {
        if ctx.current_pass_index() != 0 {
            return None;
        }
        let events = ctx.input(|i| i.events.clone());
        let has_copy = events.iter().any(|e| matches!(e, Event::Copy));
        let has_paste = events.iter().any(|e| matches!(e, Event::Paste(_)));
        let has_cut = events.iter().any(|e| matches!(e, Event::Cut));
        for event in events {
            if let Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = event
            {
                if modifiers.command || modifiers.ctrl {
                    match key {
                        Key::F if !modifiers.alt && !modifiers.shift => {
                            self.begin_find();
                            break;
                        }
                        Key::C if has_copy => continue,
                        Key::X if has_cut => continue,
                        Key::V if has_paste => continue,
                        Key::V if modifiers.shift || modifiers.mac_cmd => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                            continue;
                        }
                        Key::C if self.selection.is_some() || modifiers.shift => {
                            self.copy(ctx);
                            continue;
                        }
                        Key::Home => {
                            self.set_offset(usize::MAX);
                            continue;
                        }
                        Key::End => {
                            self.set_offset(0);
                            continue;
                        }
                        Key::ArrowUp if modifiers.shift => {
                            self.scroll(1);
                            continue;
                        }
                        Key::ArrowDown if modifiers.shift => {
                            self.scroll(-1);
                            continue;
                        }
                        Key::PageUp | Key::PageDown => {
                            return Some(Action::Next(key == Key::PageUp));
                        }
                        Key::Num5 if modifiers.shift => return Some(Action::Split(index)),
                        _ => {}
                    }
                }
                if key == Key::Escape && self.search.open {
                    self.search.open = false;
                    continue;
                }
                if key == Key::F3 && self.search.open {
                    self.search.advance(modifiers.shift);
                    continue;
                }
                if key == Key::Enter && self.view.exit.is_some() {
                    return Some(Action::Restart(index));
                }
            }
            if self.view.exit.is_none()
                || matches!(
                    event,
                    Event::Copy
                        | Event::Key {
                            key: Key::PageUp | Key::PageDown,
                            ..
                        }
                )
            {
                self.read_key(ctx, event);
            }
            if self.paste.is_some() {
                break;
            }
        }
        None
    }

    fn pane(
        &mut self,
        ui: &mut Ui,
        pane: Pane,
        cell: Vec2,
        font: &FontId,
    ) -> (Response, Option<Action>) {
        let ctx = ui.ctx().clone();
        let rect = pane.rect;
        let (grid, size) = dimensions(rect, cell);
        self.resize(size);
        self.refresh(&ctx);
        let body = Rect::from_min_max(
            rect.min,
            pos2((rect.right() - 10.).max(rect.left()), rect.bottom()),
        );
        let response = ui
            .interact(body, self.id, Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Text);
        let activate =
            response.clicked() || response.secondary_clicked() || response.drag_started();
        let restore =
            pane.active && ctx.current_pass_index() == 0 && std::mem::take(&mut self.restore_focus);
        if (activate || pane.focus || restore) && !self.search.focused(&ctx, self.id) {
            response.request_focus();
        }
        let mut action = activate.then_some(Action::Activate(pane.index));
        if response.hovered() {
            self.wheel += ctx.input(|i| i.smooth_scroll_delta.y) / cell.y;
            let lines = self.wheel.trunc() as isize;
            if lines != 0 {
                self.scroll(lines);
                self.wheel -= lines as f32;
            }
        }
        let to_cell = |point: Pos2| -> Cell {
            let p = point - grid.min;
            (
                ((p.y / cell.y).floor() as u16).min(size.rows - 1),
                ((p.x / cell.x).round() as u16).min(size.cols),
            )
        };
        if response.clicked() {
            self.selection = None;
        }
        if response.dragged_by(PointerButton::Primary)
            && let Some(origin) = ctx.input(|i| i.pointer.press_origin())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let (a, b) = (to_cell(origin), to_cell(pos));
            self.selection = (a != b).then_some((a, b));
        }
        if response.triple_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let (r, _) = to_cell(pos);
            self.selection = Some(((r, 0), (r, size.cols)));
        } else if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let p = pos - grid.min;
            if let Ok(state) = self.shared.lock() {
                self.selection = word_at(
                    state.parser.screen(),
                    (p.y / cell.y).floor() as u16,
                    (p.x / cell.x).floor() as u16,
                );
            }
        }
        let focused = response.has_focus() && (pane.active || activate);
        if focused {
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    self.id,
                    egui::EventFilter {
                        tab: true,
                        vertical_arrows: true,
                        horizontal_arrows: true,
                        escape: true,
                    },
                )
            });
            if self.paste.is_none()
                && !response.context_menu_opened()
                && !self.search.focused(&ctx, self.id)
            {
                action = self.keys(&ctx, pane.index).or(action);
            }
        }
        self.paste_review(&ctx);
        if self.search.ui(&ctx, self.id, rect) {
            self.restore_focus = true;
            response.request_focus();
        }
        if let Some(offset) = self.search.poll(&ctx, &self.shared, self.view.version) {
            self.set_offset(offset);
        }
        self.refresh(&ctx);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0, colors().terminal_bg);
        self.paint(&painter, grid, cell, font, focused);
        if pane.split && (pane.active || activate) {
            painter.hline(
                rect.x_range(),
                rect.top() + 0.5,
                Stroke::new(1f32, colors().focus),
            );
        }
        self.scrollbar(ui, rect);
        (response, action)
    }
}

impl TerminalPanel {
    pub(crate) fn find(&mut self) {
        if let Some(session) = self.sessions.get_mut(self.active) {
            session.begin_find();
        }
    }
    pub(crate) fn can_unsplit(&self) -> bool {
        self.sessions.get(self.active).is_some_and(|s| {
            self.sessions
                .iter()
                .any(|t| t.id != s.id && t.group == s.group)
        })
    }
    pub(crate) fn unsplit(&mut self) {
        if !self.can_unsplit() {
            return;
        }
        let current = &mut self.sessions[self.active];
        // The first pane's ID may still identify its previous group.
        current.group = fresh_id();
        current.weight = 1.;
        self.focus();
    }
    pub(crate) fn split_shell(&mut self, ctx: &Context, cwd: &Path) {
        if self.sessions.len() >= 64 {
            return;
        }
        if self.sessions.is_empty() {
            self.new_shell(ctx, cwd);
        }
        let Some(current) = self.sessions.get(self.active) else {
            return;
        };
        let group = current.group;
        let size = current.size;
        let mut shell = Session::start(ctx.clone(), size, cwd.to_path_buf(), None);
        shell.group = group;
        for session in self.sessions.iter_mut().filter(|s| s.group == group) {
            session.weight = 1.;
        }
        self.active += 1;
        self.sessions.insert(self.active, shell);
        self.focus();
        ctx.request_repaint();
    }

    fn perform(&mut self, action: Action, ctx: &Context, cwd: &Path) {
        match action {
            Action::Activate(index) => {
                self.active = index;
            }
            Action::Next(back) => {
                let len = self.sessions.len();
                if len > 0 {
                    self.active = if back {
                        (self.active + len - 1) % len
                    } else {
                        (self.active + 1) % len
                    };
                    self.focus();
                }
            }
            Action::New => self.new_shell(ctx, cwd),
            Action::Split(index) => {
                self.active = index;
                self.split_shell(ctx, cwd);
            }
            Action::Unsplit(index) => {
                self.active = index;
                self.unsplit();
            }
            Action::Close(index) => {
                self.active = index;
                self.kill_active();
            }
            Action::Restart(index) => {
                let old = &self.sessions[index];
                let (size, weight, group) = (old.size, old.weight, old.group);
                self.close_session(index);
                let mut shell = Session::start(ctx.clone(), size, cwd.to_path_buf(), None);
                shell.weight = weight;
                shell.group = group;
                self.sessions.insert(index, shell);
                self.active = index;
                self.focus();
            }
        }
        ctx.request_repaint();
    }

    fn layout(&mut self, ui: &mut Ui, rect: Rect) -> Vec<Pane> {
        let Some(current) = self.sessions.get(self.active) else {
            return Vec::new();
        };
        let group = current.group;
        let mut visible: Vec<_> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.group == group)
            .map(|(i, _)| i)
            .collect();
        // Keep the focused pane usable when an editor panel becomes narrow.
        // Siblings reappear at their stored ratios as soon as space returns.
        let capacity = ((rect.width() + DIVIDER) / (SAFE_PANE + DIVIDER))
            .floor()
            .max(1.) as usize;
        if visible.len() > capacity {
            let at = visible
                .iter()
                .position(|&i| i == self.active)
                .unwrap_or_default();
            let start = at
                .saturating_sub(capacity / 2)
                .min(visible.len() - capacity);
            visible = visible[start..start + capacity].to_vec();
        }
        let count = visible.len();
        let available = (rect.width() - DIVIDER * count.saturating_sub(1) as f32).max(0.);
        let extra = (available - SAFE_PANE * count as f32).max(0.);
        let weight = visible
            .iter()
            .map(|&ix| self.sessions[ix].weight)
            .sum::<f32>()
            .max(0.01);
        let mut left = rect.left();
        let mut panes = Vec::with_capacity(count);
        let focus = std::mem::take(&mut self.focus_next);
        for (n, &index) in visible.iter().enumerate() {
            let width = SAFE_PANE + extra * self.sessions[index].weight / weight;
            let right = if n + 1 == count {
                rect.right()
            } else {
                (left + width).round()
            };
            panes.push(Pane {
                index,
                rect: Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())),
                active: index == self.active,
                focus: focus && index == self.active,
                split: count > 1,
            });
            left = right + DIVIDER;
            let Some(&next) = visible.get(n + 1) else {
                continue;
            };
            let divider = Rect::from_min_max(pos2(right, rect.top()), pos2(left, rect.bottom()));
            let dragged = ui
                .interact(
                    divider,
                    self.sessions[index].id.with("terminal-divider"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if dragged.double_clicked() {
                let half = (self.sessions[index].weight + self.sessions[next].weight) * 0.5;
                self.sessions[index].weight = half;
                self.sessions[next].weight = half;
                ui.ctx().request_repaint();
            } else if dragged.dragged() && extra > 1. && ui.ctx().current_pass_index() == 0 {
                let dx = dragged.drag_delta().x * weight / extra;
                let pair = self.sessions[index].weight + self.sessions[next].weight;
                let min = 0.01_f32.min(pair * 0.25);
                let first = (self.sessions[index].weight + dx).clamp(min, pair - min);
                self.sessions[index].weight = first;
                self.sessions[next].weight = pair - first;
                ui.ctx().request_repaint();
            }
            let color = if dragged.hovered() || dragged.dragged() {
                colors().focus
            } else {
                colors().surface_edge
            };
            ui.painter().vline(
                divider.center().x,
                divider.y_range(),
                Stroke::new(1f32, color),
            );
        }
        panes
    }

    fn pane_menu(&mut self, ui: &mut Ui, index: usize) -> Option<Action> {
        let ctx = ui.ctx().clone();
        ui.set_min_width(192.);
        let mut action = None;
        let session = &mut self.sessions[index];
        if ui.button("Copy").clicked() {
            session.copy(&ctx);
            ui.close();
        }
        if ui.button("Paste").clicked() {
            self.active = index;
            self.focus_next = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
        if ui.button("Copy All").clicked() {
            let text = session
                .shared
                .lock()
                .ok()
                .map(|mut state| search::all_text(state.parser.screen_mut()));
            if let Some(text) = text {
                ctx.copy_text(text);
            }
            ui.close();
        }
        if ui.button("Select Visible Text").clicked() {
            session.selection = Some(((0, 0), (session.size.rows - 1, session.size.cols)));
            ui.close();
        }
        if ui.button("Find    Ctrl+F").clicked() {
            session.begin_find();
            self.active = index;
            ui.close();
        }
        ui.separator();
        let group = session.group;
        if ui.button("Split Terminal").clicked() {
            action = Some(Action::Split(index));
        }
        if self
            .sessions
            .iter()
            .enumerate()
            .any(|(i, s)| i != index && s.group == group)
            && ui.button("Unsplit Terminal").clicked()
        {
            action = Some(Action::Unsplit(index));
        }
        if ui.button("New Terminal").clicked() {
            action = Some(Action::New);
        }
        ui.menu_button("Switch Terminal", |ui| {
            for (ix, tab) in self.sessions.iter().enumerate() {
                if ui
                    .selectable_label(ix == index, format!("{}  {}", ix + 1, tab.label))
                    .clicked()
                {
                    action = Some(Action::Activate(ix));
                    self.focus_next = true;
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.button("Kill Terminal").clicked() {
            action = Some(Action::Close(index));
        }
        if action.is_some() {
            ui.close();
        }
        action
    }

    /// The caller hides its panel after the last PTY was closed.
    pub(crate) fn show(&mut self, ui: &mut Ui, cwd: &Path) -> bool {
        let ctx = ui.ctx().clone();
        let rect = ui.available_rect_before_wrap();
        ui.allocate_space(rect.size());
        let font = FontId::monospace(13.);
        let cell = ui.fonts_mut(|f| {
            vec2(
                f.glyph_width(&font, 'M').max(1.),
                (f.row_height(&font).ceil() + 1.).max(17.),
            )
        });
        let (_, full_size) = dimensions(rect, cell);
        self.launch_tasks(&ctx, full_size);
        if self.sessions.is_empty() {
            self.sessions.push(Session::start(
                ctx.clone(),
                full_size,
                cwd.to_path_buf(),
                None,
            ));
            self.active = 0;
        }
        self.active = self.active.min(self.sessions.len() - 1);
        let panes = self.layout(ui, rect);
        let mut pending = None;
        for pane in panes {
            let index = pane.index;
            let (response, choice) = self.sessions[index].pane(ui, pane, cell, &font);
            if choice.is_some() {
                pending = choice;
            }
            response.context_menu(|ui| {
                if let Some(action) = self.pane_menu(ui, index) {
                    pending = Some(action);
                }
            });
        }
        if let Some(choice) = pending {
            self.perform(choice, &ctx, cwd);
        }
        self.sessions.is_empty()
    }

    pub(crate) fn pick_session(&mut self, ui: &mut Ui) {
        let Some(current) = self.sessions.get(self.active) else {
            return;
        };
        let mut name = current.label.chars().take(24).collect::<String>();
        if current.label.chars().nth(24).is_some() {
            name.push('…');
        }
        let label = ui
            .painter()
            .layout_no_wrap(name, FontId::proportional(11.), colors().text);
        let width = (label.size().x + 28.).min(ui.available_width());
        let (r, response) =
            control_rect(ui, width, "Switch Terminal (Ctrl+PageUp / Ctrl+PageDown)");
        let painter = ui.painter_at(r);
        painter.text(
            r.left_center() + vec2(10., 0.),
            egui::Align2::CENTER_CENTER,
            i::TERMINAL,
            FontId::proportional(16.),
            colors().text,
        );
        painter.galley(
            r.left_center() + vec2(22., -label.size().y * 0.5),
            label,
            colors().text,
        );
        egui::Popup::menu(&response).width(206.).show(|ui| {
            ui.set_min_width(180.);
            for (ix, session) in self.sessions.iter().enumerate() {
                let label = format!(
                    "{}  {}{}",
                    ix + 1,
                    session.label,
                    if session.view.exit.is_some() {
                        " · Exited"
                    } else {
                        ""
                    }
                );
                if ui.selectable_label(ix == self.active, label).clicked() {
                    self.active = ix;
                    self.focus_next = true;
                    ui.close();
                }
            }
        });
    }
}

#[cfg(feature = "visual-tests")]
impl TerminalPanel {
    /// Live screenshots use an isolated shell with a project-only prompt.
    /// No account name, absolute local paths or personal profile are shown.
    pub(crate) fn prepare_capture(&mut self, ctx: &Context, cwd: &Path) {
        #[cfg(windows)]
        let (command, label) = {
            let mut command = shell(None);
            command.args(["-NoExit","-Command","function global:prompt { 'PS ' + (Split-Path -Leaf (Get-Location)) + '> ' }; Get-ChildItem -Name"]);
            (command, "powershell")
        };
        #[cfg(unix)]
        let (command, label) = {
            let mut command = CommandBuilder::new("/bin/sh");
            command.env("ENV", "");
            command.env("PS1", "$ ");
            command.arg("-i");
            (command, "sh")
        };
        self.sessions.clear();
        let split = std::env::var_os("OXIDE_VISUAL_TERMINAL_SPLIT").is_some();
        let group = fresh_id();
        for _ in 0..if split { 2 } else { 1 } {
            let mut session = Session::launch(
                ctx.clone(),
                PtySize::default(),
                cwd.to_owned(),
                label.into(),
                command.clone(),
            );
            session.group = group;
            self.sessions.push(session);
        }
        self.active = self.sessions.len() - 1;
        if std::env::var_os("OXIDE_VISUAL_TERMINAL_FIND").is_some() {
            self.sessions[self.active]
                .search
                .start(Some(if cfg!(windows) { "json" } else { "$" }.into()));
        }
        self.focus();
    }
    pub(crate) fn capture_ready(&self) -> bool {
        !self.sessions.is_empty()
            && self.sessions.iter().all(|s| {
                s.search.capture_ready()
                    && s.view
                        .runs
                        .iter()
                        .any(|r| r.text.contains(if cfg!(windows) { "aurora>" } else { "$" }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, panel::Tab};
    use egui::{FullOutput, RawInput};
    use std::time::Instant;

    // A real terminal parser with a controlled PTY endpoint. The app still
    // receives genuine egui key events through its production render loop.
    fn endpoint(text: &str) -> (Session, Receiver<Vec<u8>>) {
        let size = PtySize {
            rows: 8,
            cols: 70,
            pixel_width: 7,
            pixel_height: 17,
        };
        let (input, rx) = mpsc::channel();
        let (sizes, _) = mpsc::channel();
        let mut parser =
            Parser::new_with_callbacks(size.rows, size.cols, 1024, Replies(input.clone()));
        parser.process(text.as_bytes());
        let id = fresh_id();
        (
            Session {
                id,
                group: id,
                weight: 1.,
                search: Default::default(),
                restore_focus: false,
                task: None,
                extension_id: None,
                label: "Test".into(),
                shared: Arc::new(Mutex::new(State {
                    parser,
                    dirty: true,
                    version: 1,
                    exit: None,
                    child_pid: None,
                })),
                input,
                sizes,
                size,
                view: View::default(),
                selection: None,
                wheel: 0.,
                paste: None,
            },
            rx,
        )
    }
    struct Harness {
        ctx: Context,
        app: App,
        _tmp: tempfile::TempDir,
    }
    impl Harness {
        fn new(session: Session) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("test.rs");
            std::fs::write(&file, "fn main() {}\n").unwrap();
            let ctx = Context::default();
            let mut app = App::new(&ctx, tmp.path().to_path_buf(), vec![file], None);
            app.prefs.auto_tools = false;
            app.visual_test = true;
            app.trusted = true;
            app.banner = false;
            app.terminal.sessions.push(session);
            app.terminal_open = true;
            app.panel.tab = Tab::Terminal;
            app.terminal.focus();
            let mut h = Self {
                ctx,
                app,
                _tmp: tmp,
            };
            h.frame(vec![]);
            h.frame(vec![]);
            h
        }
        fn frame(&mut self, events: Vec<Event>) -> FullOutput {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                focused: true,
                events,
                ..Default::default()
            };
            self.ctx.run(input, |ctx| self.app.render(ctx))
        }
        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    modifiers,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                }]);
            }
        }
        fn click(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.frame(vec![]);
        }
        fn terminal(&self) -> &Session {
            &self.app.terminal.sessions[self.app.terminal.active]
        }
    }

    #[test]
    fn search_scrollback_routes_text_to_the_find_widget_then_restores_shell_focus() {
        let text = (0..35)
            .map(|n| {
                format!(
                    "line {n} {}\r\n",
                    if n == 1 || n == 33 { "anchor" } else { "plain" }
                )
            })
            .collect::<String>();
        let (session, rx) = endpoint(&text);
        let mut h = Harness::new(session);
        assert!(h.app.terminal.has_focus(&h.ctx));
        h.key(
            Key::F,
            Modifiers {
                ctrl: true,
                command: true,
                ..Modifiers::NONE
            },
        );
        assert!(h.terminal().search.open);
        h.frame(vec![Event::Text("anchor".into())]);
        let end = Instant::now() + Duration::from_secs(3);
        while h.terminal().search.count() != 2 {
            assert!(Instant::now() < end, "No terminal search matches");
            h.frame(vec![]);
            thread::sleep(Duration::from_millis(12));
        }
        let newest = h.terminal().view.offset;
        h.key(Key::Enter, Modifiers::SHIFT);
        assert!(h.terminal().view.offset > newest);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.terminal().view.offset, newest);
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.terminal().search.open);
        assert!(
            rx.try_recv().is_err(),
            "Find text or a shortcut leaked to the shell"
        );
        h.frame(vec![Event::Text("next".into())]);
        assert_eq!(rx.try_recv().unwrap(), b"next");
        assert_eq!(h.app.doc().b.text(), "fn main() {}\n");
    }

    #[test]
    fn split_focus_resize_and_unlink_preserve_both_pty_endpoints() {
        let (a, rx_a) = endpoint("first");
        let (mut b, rx_b) = endpoint("second");
        b.group = a.group;
        let mut h = Harness::new(a);
        let full = h.terminal().size.cols;
        h.app.terminal.sessions.push(b);
        h.frame(vec![]);
        assert!(h.app.terminal.can_unsplit());
        let first_cols = h.terminal().size.cols;
        assert!(first_cols < full && first_cols > 10);
        h.click(pos2(1160., 710.));
        assert_eq!(h.app.terminal.active, 1);
        h.frame(vec![Event::Text("right".into())]);
        assert_eq!(rx_b.try_recv().unwrap(), b"right");
        assert!(rx_a.try_recv().is_err());
        h.click(pos2(530., 710.));
        h.frame(vec![Event::Text("left".into())]);
        assert_eq!(rx_a.try_recv().unwrap(), b"left");
        assert!(rx_b.try_recv().is_err());
        h.app.terminal.unsplit();
        h.frame(vec![]);
        assert!(!h.app.terminal.can_unsplit());
        assert_eq!(h.terminal().size.cols, full);
        assert_eq!(h.app.terminal.sessions.len(), 2);
        h.key(
            Key::PageDown,
            Modifiers {
                ctrl: true,
                command: true,
                ..Modifiers::NONE
            },
        );
        assert_eq!(h.app.terminal.active, 1);
    }

    #[test]
    fn terminal_word_boundaries_respect_wide_cells_and_whitespace() {
        let mut parser = Parser::new(4, 40, 4);
        parser.process("foo_bar-1  🦀 test".as_bytes());
        let s = parser.screen();
        assert_eq!(word_at(s, 0, 3), Some(((0, 0), (0, 9))));
        assert_eq!(word_at(s, 0, 12), Some(((0, 11), (0, 13))));
        assert_eq!(word_at(s, 0, 9), Some(((0, 9), (0, 11))));
        assert_eq!(word_at(s, 0, 15), Some(((0, 14), (0, 18))));
    }

    #[test]
    fn multiline_paste_requires_review_and_strips_control_sequences() {
        let (s, rx) = endpoint("");
        let mut h = Harness::new(s);
        h.frame(vec![Event::Paste("original\r\nnext".into())]);
        assert_eq!(h.terminal().paste.as_deref(), Some("original\nnext"));
        assert!(rx.try_recv().is_err());
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.terminal().paste.is_none());
        assert!(rx.try_recv().is_err());
        h.frame(vec![Event::Paste("single\0\x1b\x03 text".into())]);
        assert_eq!(rx.try_recv().unwrap(), b"single text");
    }

    #[test]
    fn tasks_return_only_safe_labels_and_real_exit_status() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut panel = TerminalPanel::default();
        let command = if cfg!(windows) {
            "Write-Output 'hidden-test-argument'; exit 7"
        } else {
            "printf hidden-test-argument; exit 7"
        };
        panel.run_task(root.path(), command, "Build");
        panel.launch_tasks(&ctx, PtySize::default());
        let end = Instant::now() + Duration::from_secs(12);
        let mut events = Vec::new();
        loop {
            events.extend(panel.task_events());
            if events.last().is_some_and(|(_, _, exit)| exit.is_some()) {
                break;
            }
            assert!(Instant::now() < end, "The terminal task did not exit");
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            events,
            vec![
                (1, "Build".into(), None),
                (1, "Build".into(), Some(Some(7)))
            ]
        );
        assert_eq!(panel.sessions[0].label, "Build");
        assert!(panel.kill_active());
        assert!(panel.task_events().is_empty());
    }
    #[cfg(windows)]
    #[test]
    fn two_powershell_ptys_are_independent_and_stopped_when_closed() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut panel = TerminalPanel::default();
        panel.new_shell(&ctx, root.path());
        panel.split_shell(&ctx, root.path());
        assert_eq!(panel.sessions.len(), 2);
        assert!(panel.can_unsplit());
        let states = [
            panel.sessions[0].shared.clone(),
            panel.sessions[1].shared.clone(),
        ];
        let wait = |predicate: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(12);
            while !predicate() {
                assert!(Instant::now() < end, "The split terminal did not settle");
                thread::sleep(Duration::from_millis(20));
            }
        };
        wait(&|| states.iter().all(|s| s.lock().unwrap().child_pid.is_some()));
        let pids = states
            .each_ref()
            .map(|s| s.lock().unwrap().child_pid.unwrap().unwrap());
        assert_ne!(pids[0], pids[1]);
        panel.sessions[0].write(b"Write-Output ('pane-' + (20 + 22))\r".to_vec());
        panel.sessions[1].write(b"Write-Output ('pane-' + (40 + 44))\r".to_vec());
        let contains = |n: usize, needle: &str| {
            states[n]
                .lock()
                .unwrap()
                .parser
                .screen()
                .contents()
                .contains(needle)
        };
        wait(&|| contains(0, "pane-42") && contains(1, "pane-84"));
        assert!(!contains(0, "pane-84") && !contains(1, "pane-42"));
        assert!(!panel.kill_active());
        assert!(panel.kill_active());
        wait(&|| states.iter().all(|s| s.lock().unwrap().exit.is_some()));
    }
}
