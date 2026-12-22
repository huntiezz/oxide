//! Docked review list. File and comment rows share the workbench's 22 px rhythm.
//! An existing conversation opens its replies immediately below the preview.
use super::super::render::{action_at, plain_action};
use super::*;

#[path = "extension_comment_notes.rs"]
mod notes;

fn symbol(name: &str, otherwise: &str) -> String {
    codicon(name)
        .map(|c| c.to_string())
        .unwrap_or_else(|| otherwise.into())
}
fn retain_focus(ui: &Ui, id: Id, tab: bool) {
    ui.memory_mut(|m| {
        if m.has_focus(id) {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    tab,
                    escape: true,
                },
            );
        }
    });
}
fn relative(timestamp: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let elapsed = now.saturating_sub(timestamp / 1000);
    if elapsed < 60 {
        return "now".into();
    }
    for (unit, suffix) in [
        (31_536_000, "yr"),
        (2_592_000, "mo"),
        (604800, "wk"),
        (86400, "day"),
        (3600, "hr"),
        (60, "min"),
    ] {
        if elapsed >= unit {
            return format!("{} {suffix} ago", elapsed / unit);
        }
    }
    "now".into()
}
fn draw(p: &Painter, x: &mut f32, y: f32, end: f32, text: &str, size: f32, color: Color32) {
    let available = end - *x;
    if text.is_empty() || available < 5. {
        return;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(available);
    let galley = p.layout_job(job);
    let width = galley.size().x;
    p.galley(pos2(*x, y - galley.size().y * 0.5), galley, color);
    *x += width + 5.;
}

impl App {
    pub(crate) fn extension_comments_actions(&mut self, ui: &mut Ui) {
        let state = &mut self.extensions.views.comments;
        let mut out = vec![];
        if ui.available_width() >= 24. {
            let collapse = state
                .groups
                .iter()
                .any(|g| !state.ui.folded.contains(&g.key));
            let (glyph, title) = if collapse {
                (i::COLLAPSE_ALL, "Collapse All")
            } else {
                (i::EXPAND_ALL, "Expand All")
            };
            if btn(ui, glyph, title) {
                state.ui.folded.clear();
                if collapse {
                    state.ui.folded.extend(state.groups.iter().map(|g| g.key));
                }
                state.ui.close_conversation(state.seq, &mut out);
                state.ui.selected = state.groups.first().map(|g| Cursor::File(g.key));
            }
        }
        if state.can_add
            && ui.available_width() >= 52.
            && btn(
                ui,
                &symbol("comment-add", i::ADD),
                "Add Comment at Selection",
            )
        {
            out.push(json!({"op":"commentControl","action":"add"}));
        }
        if ui.available_width() >= 24. && state.ui.filter.header(ui) {
            state.ui.selected = None;
            state.rebuild();
        }
        self.view_intents(ui.ctx(), out);
    }
    pub(crate) fn extension_comments_ui(&mut self, ui: &mut Ui) {
        if !self.comments_visible() {
            self.panel.tab = PanelTab::Problems;
            ui.ctx().request_repaint();
            return;
        }
        let views = &mut self.extensions.views;
        let mut out = vec![];
        views
            .comments
            .render(ui, &views.images, &mut self.panel.focus, &mut out);
        self.view_intents(ui.ctx(), out);
    }
}

impl Filters {
    fn header(&mut self, ui: &mut Ui) -> bool {
        let width = ui.available_width().min(200.);
        let wide = width >= 78.;
        let (r, _) =
            ui.allocate_exact_size(vec2(if wide { width } else { 23. }, 24.), Sense::hover());
        let r = r.translate(vec2(0., -1.));
        let c = colors();
        let p = ui.painter_at(r);
        let id = filter_id();
        let mut changed = false;
        if wide {
            p.rect(
                r,
                4,
                c.input_bg,
                Stroke::new(
                    1f32,
                    if ui.memory(|m| m.has_focus(id)) {
                        c.focus
                    } else {
                        c.input_edge
                    },
                ),
                StrokeKind::Inside,
            );
            let area = Rect::from_min_max(r.min + vec2(6., 0.), r.max - vec2(24., 0.));
            if self.text.is_empty() {
                crate::extension_ui::truncate(
                    &p,
                    area.left_center() - vec2(0., 7.),
                    "Filter (e.g. text, author)",
                    FontId::proportional(12.),
                    c.dim.gamma_multiply(0.65),
                    area.right(),
                );
            }
            let mut field = ui.new_child(
                UiBuilder::new()
                    .max_rect(area)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            field.set_clip_rect(area.intersect(ui.clip_rect()));
            let response = field
                .add(
                    TextEdit::singleline(&mut self.text)
                        .id(id)
                        .font(FontId::proportional(12.))
                        .margin(Margin::ZERO)
                        .text_color(c.input_fg)
                        .frame(false)
                        .char_limit(1024)
                        .desired_width(area.width()),
                )
                .on_hover_text(
                    "Filter comments by text, author or file. Start with ! to exclude matches.",
                );
            if std::mem::take(&mut self.focus) {
                response.request_focus();
            }
            retain_focus(ui, id, false);
            changed |= response.changed();
        }
        let b = Rect::from_center_size(r.right_center() - vec2(11., 0.), Vec2::splat(21.));
        let response = ui
            .interact(b, id.with("filters"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let (h, press) = button_motion(ui, &response);
        if h > 0. {
            p.rect_filled(b.shrink(press), 4, c.hover.gamma_multiply(h));
        }
        let active = self.hide_resolved || self.hide_unresolved || self.recent;
        p.text(
            b.center(),
            Align2::CENTER_CENTER,
            if active { "\u{ebce}" } else { i::FILTER },
            FontId::proportional(16.),
            if active { c.link } else { c.dim },
        );
        Popup::menu(&response).width(212.).show(|ui| {
            ui.spacing_mut().item_spacing = vec2(5., 4.);
            if !wide {
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut self.text)
                            .hint_text("Filter comments")
                            .id(id)
                            .char_limit(1024),
                    )
                    .changed();
            }
            for (hidden, label) in [
                (&mut self.hide_resolved, "Show Resolved"),
                (&mut self.hide_unresolved, "Show Unresolved"),
            ] {
                let mut visible = !*hidden;
                if ui.checkbox(&mut visible, label).changed() {
                    *hidden = !visible;
                    changed = true;
                }
            }
            ui.separator();
            changed |= ui
                .radio_value(&mut self.recent, false, "Sort by Position")
                .changed();
            changed |= ui
                .radio_value(&mut self.recent, true, "Sort by Updated Time")
                .changed();
            ui.separator();
            if ui.button("Clear Filters").clicked() {
                self.clear();
                changed = true;
                ui.close();
            }
        });
        response.on_hover_text("More Filters");
        changed
    }
}
struct Draw<'a> {
    seq: u64,
    images: &'a Images,
    display: &'a mut Display,
    out: &'a mut Vec<Value>,
    multi: bool,
    focused: bool,
}
impl State {
    fn render(&mut self, ui: &mut Ui, images: &Images, focus: &mut bool, out: &mut Vec<Value>) {
        let id = list_id();
        let list = ui.interact(ui.max_rect(), id, Sense::focusable_noninteractive());
        if std::mem::take(focus) {
            list.request_focus();
            if self.ui.selected.is_none() {
                self.ui.selected = self
                    .groups
                    .first()
                    .and_then(|g| g.rows.first())
                    .map(|&ix| Cursor::Thread(self.threads[ix].key));
            }
        }
        let multi = self.threads.first().is_some_and(|first| {
            self.threads
                .iter()
                .any(|t| t.owner != first.owner || t.controller != first.controller)
        });
        retain_focus(ui, id, false);
        let mut draw = Draw {
            seq: self.seq,
            images,
            display: &mut self.ui,
            out,
            multi,
            focused: list.has_focus(),
        };
        ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                if self.groups.is_empty() {
                    let msg = if !self.threads.is_empty() {
                        "No comments match the current filters."
                    } else if self.count > 0 && !self.watching {
                        "Loading comments…"
                    } else {
                        "There are no comments in this workspace yet."
                    };
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                    let mut x = r.left() + 20.;
                    draw_text_message(ui, r, &mut x, msg);
                }
                for group in &self.groups {
                    if !draw.file(ui, group, &self.threads) {
                        continue;
                    }
                    for &ix in &group.rows {
                        let t = &self.threads[ix];
                        draw.preview(ui, t);
                        if draw.display.open == Some(t.key) {
                            draw.details(ui, t);
                        }
                    }
                }
                if self.truncated {
                    ui.label(
                        RichText::new("More comments are available in this extension.")
                            .size(12.)
                            .color(colors().dim),
                    );
                }
            });
    }
}
fn draw_text_message(ui: &Ui, r: Rect, x: &mut f32, text: &str) {
    draw(
        &ui.painter_at(r),
        x,
        r.center().y,
        r.right() - 10.,
        text,
        13.,
        colors().text,
    );
}
impl Draw<'_> {
    fn request(&mut self, t: &Thread, action: &str) {
        self.out.push(event(self.seq, t.key, action));
    }
    fn invoke(&mut self, t: &Thread, key: u64, text: Option<&str>) {
        if self.display.busy.contains(&t.key) {
            return;
        }
        let mut message = event(self.seq, t.key, "command");
        message["key"] = json!(key);
        if let Some(text) = text {
            message["text"] = json!(text);
        }
        self.out.push(message);
    }
    fn background(
        &mut self,
        ui: &mut Ui,
        cursor: Cursor,
        height: f32,
        label: &str,
    ) -> Option<(Rect, Response, Painter)> {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        if self.display.scroll_to == Some(cursor) {
            ui.scroll_to_rect(r, Some(Align::Center));
            self.display.scroll_to = None;
        }
        if !ui.is_rect_visible(r) {
            return None;
        }
        let hit = ui
            .interact(r, list_id().with(cursor), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::SelectableLabel, true, label));
        let p = ui.painter_at(r);
        let c = colors();
        let selected = self.display.selected == Some(cursor);
        let (hover, _) = button_motion(ui, &hit);
        if selected || hover > 0. {
            let fill = if selected {
                if self.focused {
                    c.list_selected
                } else {
                    c.active
                }
            } else {
                c.hover.gamma_multiply(hover)
            };
            p.rect_filled(r.shrink2(vec2(5., 0.)), 4, fill);
        }
        if selected && self.focused {
            p.rect_stroke(
                r.shrink2(vec2(5., 0.5)),
                4,
                Stroke::new(1f32, c.focus),
                StrokeKind::Inside,
            );
        }
        Some((r, hit, p))
    }
    fn file(&mut self, ui: &mut Ui, group: &Group, threads: &[Thread]) -> bool {
        let first = &threads[group.rows[0]];
        let key = group.key;
        let cursor = Cursor::File(key);
        let open = !self.display.folded.contains(&key);
        let Some((r, hit, p)) = self.background(ui, cursor, ROW, &first.filename) else {
            return open;
        };
        let c = colors();
        let y = r.center().y;
        p.text(
            pos2(r.left() + 19., y),
            Align2::CENTER_CENTER,
            if open {
                i::CHEVRON_DOWN
            } else {
                i::CHEVRON_RIGHT
            },
            FontId::proportional(14.),
            c.text,
        );
        paint_file(&p, pos2(r.left() + 36., y), Path::new(&first.resource), 16.);
        let mut x = r.left() + 49.;
        let end = r.right() - 12.;
        draw(&p, &mut x, y, end, &first.filename, 13., c.text);
        if let Some((directory, _)) = first.resource.rsplit_once('/') {
            draw(&p, &mut x, y, end, directory, 12., c.dim);
        }
        if self.multi {
            draw(&p, &mut x, y, end, "·", 13., c.dim);
            draw(&p, &mut x, y, end, &first.controller, 12., c.dim);
        }
        if hit.clicked() {
            self.display.selected = Some(cursor);
            ui.memory_mut(|m| m.request_focus(list_id()));
            if open {
                self.display.folded.insert(key);
                if let Some(k) = self.display.open
                    && group.rows.iter().any(|&ix| threads[ix].key == k)
                {
                    self.display.close_conversation(self.seq, self.out);
                }
            } else {
                self.display.folded.remove(&key);
            }
        }
        hit.on_hover_text(&first.resource);
        open
    }
    fn preview(&mut self, ui: &mut Ui, t: &Thread) {
        let cursor = Cursor::Thread(t.key);
        let height = if t.count > 1 { ROW * 2. } else { ROW };
        let Some((r, hit, p)) = self.background(ui, cursor, height, &t.preview) else {
            return;
        };
        let c = colors();
        let y = r.top() + ROW * 0.5;
        let first = t.comments.first();
        let hovered = hit.contains_pointer();
        let mut right = r.right() - 10.;
        let mut over = false;
        if hovered || (self.focused && self.display.selected == Some(cursor)) {
            let mut show = |cmd: &Command| {
                if right < r.left() + 125. {
                    return false;
                }
                let rect = Rect::from_center_size(pos2(right - 10., y), Vec2::splat(20.));
                let button = action_at(
                    ui,
                    self.images,
                    rect,
                    list_id().with((t.key, cmd.key)),
                    cmd,
                    i::ELLIPSIS,
                );
                right -= 21.;
                over |= button.contains_pointer();
                button.clicked()
            };
            let mut discussion = plain_action("Show Conversation");
            discussion.icon.glyph = "comment-discussion".into();
            let expand = show(&discussion);
            let selected = t
                .actions
                .iter()
                .rev()
                .filter(|cmd| cmd.icon.present())
                .find(|cmd| show(cmd));
            if let Some(cmd) = selected {
                self.invoke(t, cmd.key, None);
            }
            if expand {
                if self.display.open == Some(t.key) {
                    self.collapse(ui, t);
                } else {
                    self.expand(ui, t, false);
                }
            }
        }
        let end = right;
        let mut x = r.left() + 35.;
        let draft = t.comments.iter().any(|note| note.draft);
        let name = if draft {
            "comment-draft"
        } else if t.state == Some(0) {
            "comment-unresolved"
        } else {
            "comment"
        };
        p.text(
            pos2(x + 8., y),
            Align2::CENTER_CENTER,
            symbol(name, i::COMMENT_DISCUSSION),
            FontId::proportional(16.),
            if t.state == Some(0) { c.focus } else { c.text },
        );
        x += 21.;
        if let Some(note) = first {
            draw(&p, &mut x, y, end, &note.author, 13., c.strong);
            if let Some(value) = note.timestamp {
                draw(&p, &mut x, y, end, &relative(value), 13., c.dim);
            }
        } else {
            draw(&p, &mut x, y, end, &t.controller, 13., c.strong);
        }
        if t.outdated {
            let badge = Rect::from_min_size(pos2(x, y - 7.), vec2(61., 15.));
            p.rect_filled(badge, 2, c.active);
            p.text(
                badge.center(),
                Align2::CENTER_CENTER,
                "Outdated",
                FontId::proportional(12.),
                c.text,
            );
            x += 65.;
        } else {
            draw(&p, &mut x, y, end, "·", 13., c.dim);
        }
        let range = t.location();
        let reserve = if range.is_empty() {
            0.
        } else {
            p.layout_no_wrap(range.clone(), FontId::proportional(13.), c.dim)
                .size()
                .x
                + 7.
        };
        let preview = if t.temporary {
            "New Comment"
        } else {
            &t.preview
        };
        draw(&p, &mut x, y, end - reserve, preview, 13., c.text);
        draw(&p, &mut x, y, end, &range, 13., c.dim);
        if t.count > 1
            && let Some(last) = t.comments.last()
        {
            let mut x = r.left() + 51.;
            let y = y + ROW;
            p.text(
                pos2(x + 8., y),
                Align2::CENTER_CENTER,
                symbol("indent", "↳"),
                FontId::proportional(16.),
                c.dim,
            );
            x += 21.;
            let count = if t.count == 2 {
                "1 reply".into()
            } else {
                format!("{} replies", t.count - 1)
            };
            draw(&p, &mut x, y, end, &count, 13., c.text);
            draw(
                &p,
                &mut x,
                y,
                end,
                &format!("Last reply from {}", last.author),
                12.,
                c.dim,
            );
            if let Some(time) = last.timestamp {
                draw(&p, &mut x, y, end, "·", 12., c.dim);
                draw(&p, &mut x, y, end, &relative(time), 12., c.dim);
            }
        }
        if self.display.menu == Some(t.key) {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&hit));
            self.display.menu = None;
        }
        Popup::menu(&hit)
            .open_memory(None)
            .at_position(r.left_center() + vec2(38., 8.))
            .width(204.)
            .show(|ui| {
                if ui.button("Go to Source").clicked() {
                    self.request(t, "open");
                    ui.close();
                }
                if ui.button("Show Conversation").clicked() {
                    self.expand(ui, t, false);
                    ui.close();
                }
                if !t.reply.is_empty() && ui.button("Reply").clicked() {
                    self.expand(ui, t, true);
                    ui.close();
                }
                if !t.actions.is_empty() {
                    ui.separator();
                }
                for command in &t.actions {
                    if ui
                        .add_enabled(command.enabled, Button::new(&command.title))
                        .clicked()
                    {
                        self.invoke(t, command.key, None);
                        ui.close();
                    }
                }
            });
        if !over {
            if hit.secondary_clicked() {
                Popup::open_id(ui.ctx(), Popup::default_response_id(&hit));
            }
            if hit.clicked() {
                self.display.selected = Some(cursor);
                ui.memory_mut(|m| m.request_focus(list_id()));
                if t.temporary {
                    self.expand(ui, t, true);
                } else {
                    self.request(t, "open");
                }
            }
            if !t.preview.is_empty() {
                hit.on_hover_text(&t.preview);
            }
        }
    }
    fn expand(&mut self, ui: &Ui, t: &Thread, reply: bool) {
        self.display.open = Some(t.key);
        self.display.selected = Some(Cursor::Thread(t.key));
        self.request(t, "select");
        if reply {
            self.display.focus_input = Some((t.key, 0));
        }
        ui.ctx().request_repaint();
    }
    fn collapse(&mut self, ui: &Ui, t: &Thread) {
        if self.display.open == Some(t.key) {
            self.display.close_conversation(self.seq, self.out);
        }
        ui.memory_mut(|m| m.request_focus(list_id()));
    }
}
