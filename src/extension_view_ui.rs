//! Native extension activity bar, Explorer sections and tree rows.
use super::*;

impl Icon {
    pub(super) fn present(&self) -> bool {
        !self.glyph.is_empty() || self.dark.is_some() || self.light.is_some()
    }
    pub(super) fn paint(
        &self,
        p: &Painter,
        images: &Images,
        center: Pos2,
        size: f32,
        tint: Color32,
        mask: bool,
    ) -> bool {
        let c = colors();
        if let Some(ch) = codicon(&self.glyph) {
            let color = if self.color.is_empty() || mask {
                tint
            } else {
                crate::decorations::color(&Value::String(self.color.clone())).unwrap_or(tint)
            };
            p.text(
                center,
                Align2::CENTER_CENTER,
                ch,
                FontId::proportional(size),
                color,
            );
            return true;
        }
        let key = if c.dark {
            self.dark.or(self.light)
        } else {
            self.light.or(self.dark)
        };
        if let Some(image) = key.and_then(|k| images.get(&k)) {
            let rect = Rect::from_center_size(center, Vec2::splat(size));
            if mask {
                p.image(
                    image.mask.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    tint,
                );
            } else {
                crate::art::paint(p, &image.normal, rect);
            }
            return true;
        }
        false
    }
}
fn badge(p: &Painter, point: Pos2, count: u32) {
    if count == 0 {
        return;
    }
    let label = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    let c = colors();
    let size = vec2(16f32.max(label.len() as f32 * 6. + 6.), 16.);
    p.rect_filled(Rect::from_center_size(point, size), 8, c.blue);
    p.text(
        point,
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.),
        c.button_fg,
    );
}

impl App {
    pub(crate) fn extension_activities(
        &mut self,
        ui: &mut Ui,
        bounds: Rect,
        x: f32,
        testing: bool,
    ) {
        let state = &self.extensions.views;
        if !self.trusted || state.groups.is_empty() {
            return;
        }
        let mut groups = state
            .groups
            .iter()
            .filter(|c| c.id != EXPLORER && c.views.iter().any(|v| !state.hidden.contains(&v.id)))
            .peekable();
        if groups.peek().is_none() {
            return;
        }
        let first = bounds.top() + 23. + 44. * if testing { 6. } else { 5. };
        let slots = ((bounds.bottom() - first - 64.) / 44.).floor().max(0.) as usize;
        if slots == 0 {
            return;
        }
        let mut picked = None;
        for n in 0..slots {
            let Some(group) = groups.next() else { break };
            let menu = n + 1 == slots && groups.peek().is_some();
            let extra = if menu {
                Some(
                    std::iter::once(group)
                        .chain(groups.by_ref())
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            let selected = extra.as_ref().map_or_else(
                || group.id == state.active,
                |list| list.iter().any(|g| g.id == state.active),
            );
            let active = self.sidebar && self.side == Side::ExtensionViews && selected;
            let name = if menu {
                "More Extension Views"
            } else {
                group.title.as_str()
            };
            let r = Rect::from_center_size(pos2(x, first + n as f32 * 44.), Vec2::splat(32.));
            let resp = ui
                .interact(
                    r,
                    ui.id().with(("extension-activity", &group.id)),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
            let (hover, press) = button_motion(ui, &resp);
            let focus = if self.prefs.motion {
                ui.ctx()
                    .animate_bool_with_time(resp.id.with("focus"), active, 0.12)
            } else {
                u8::from(active) as f32
            };
            let p = ui.painter();
            let c = colors();
            let tint = c
                .activity_dim
                .lerp_to_gamma(c.activity_fg, focus.max(hover));
            if hover > 0. || focus > 0. {
                let fill = c
                    .activity_bg
                    .lerp_to_gamma(c.activity_hover, hover)
                    .lerp_to_gamma(c.activity_active, focus);
                p.rect_filled(r.shrink(press), 4, fill);
            }
            let center = r.center() + vec2(0., 0.7 * press);
            if menu || !group.icon.paint(p, &state.images, center, 24., tint, true) {
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    if menu { i::ELLIPSIS } else { i::LIST_TREE },
                    FontId::proportional(24.),
                    tint,
                );
            }
            if let Some(list) = extra {
                Popup::menu(&resp).width(212.).show(|ui| {
                    for g in list {
                        if ui
                            .selectable_label(
                                self.side == Side::ExtensionViews && state.active == g.id,
                                &g.title,
                            )
                            .clicked()
                        {
                            picked = Some(g.id.clone());
                            ui.close();
                        }
                    }
                });
            } else {
                let count = group.views.iter().map(|v| v.badge).sum();
                badge(p, center + vec2(9., 9.), count);
                if resp.clicked() {
                    picked = Some(group.id.clone());
                }
            }
            resp.on_hover_text(name);
        }
        if let Some(id) = picked {
            clear_focus(ui.ctx());
            let state = &mut self.extensions.views;
            if self.sidebar && self.side == Side::ExtensionViews && state.active == id {
                self.sidebar = false;
            } else {
                state.active = id;
                if let Some(view) = state.desired(&state.active).first()
                    && let Some(pane) = state.panes.get_mut(view)
                {
                    pane.focus = true;
                }
                self.side(Side::ExtensionViews);
            }
            ui.ctx().request_repaint();
        }
    }

    pub(crate) fn extension_view_title(&self) -> &str {
        let state = &self.extensions.views;
        state
            .group(&state.active)
            .map_or("Extension Views", |group| group.title.as_str())
    }
    pub(crate) fn extension_view_header(&mut self, ui: &mut Ui) {
        let state = &mut self.extensions.views;
        let mut refresh = false;
        let mut focus = None;
        let menu = small_button(
            ui,
            ui.id().with("views-options"),
            i::ELLIPSIS,
            "Views and More Actions",
        );
        Popup::menu(&menu).width(208.).show(|ui| {
            if let Some(group) = state.group(&state.active) {
                for view in &group.views {
                    if ui
                        .selectable_label(!state.hidden.contains(&view.id), &view.title)
                        .clicked()
                    {
                        focus = Some(view.id.clone());
                        ui.close();
                    }
                }
            }
            ui.separator();
            if ui.button("Refresh All Views").clicked() {
                refresh = true;
                ui.close();
            }
            if ui.button("Close Side Bar").clicked() {
                self.sidebar = false;
                ui.close();
            }
        });
        if let Some(id) = focus {
            if !state.hidden.remove(&id) {
                state.hidden.insert(id);
            }
            ui.ctx().request_repaint();
        }
        let mut intents = vec![];
        if refresh {
            for id in state.desired(&state.active) {
                intents.push(json!({"op":"treeControl","action":"refresh","id":id}));
            }
        }
        self.view_intents(ui.ctx(), intents);
    }
    pub(crate) fn extension_explorer_height(&self, available: f32) -> f32 {
        if !self.trusted {
            return 0.;
        }
        let state = &self.extensions.views;
        let Some(group) = state.group(EXPLORER) else {
            return 0.;
        };
        let shown = group.views.iter().filter(|v| !state.hidden.contains(&v.id));
        let headers = shown.clone().count() as f32 * HEADER;
        let count = shown.filter(|v| !state.collapsed.contains(&v.id)).count() as f32;
        let maximum = (available - 100.).max(0.);
        let desired = headers + (count * 220.).min((available * 0.49 - headers).max(64.));
        desired.min(maximum)
    }
    pub(crate) fn extension_view_panel(&mut self, ui: &mut Ui, explorer: bool) {
        if !self.trusted {
            return;
        }
        let state = &mut self.extensions.views;
        let group = if explorer {
            EXPLORER
        } else {
            state.active.as_str()
        };
        let Some(group) = state.groups.iter().find(|c| c.id == group) else {
            return;
        };
        let views = group.views.iter().filter(|v| !state.hidden.contains(&v.id));
        let headers = views.clone().count();
        if headers == 0 {
            if !explorer {
                ui.add_space(12.);
                ui.horizontal(|ui| {
                    ui.add_space(12.);
                    if action_button(ui, "Show All Views", true).clicked() {
                        for v in &group.views {
                            state.hidden.remove(&v.id);
                        }
                        ui.ctx().request_repaint();
                    }
                });
            }
            return;
        }
        let open = views
            .clone()
            .filter(|v| !state.collapsed.contains(&v.id))
            .count()
            .max(1);
        let height = ((ui.available_height() - HEADER * headers as f32) / open as f32).max(68.);
        let mut intents = vec![];
        let motion = self.prefs.motion;
        let panel_id = ui.id().with(("extension-panes", &group.id));
        ScrollArea::vertical()
            .min_scrolled_height(0.)
            .id_salt(panel_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for view in views {
                    let Some(pane) = state.panes.get_mut(&view.id) else {
                        continue;
                    };
                    let opened = !state.collapsed.contains(&view.id);
                    let ident = panel_id.with(&view.id);
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::hover());
                    let toggled = pane.header(ui, rect, view, opened, &state.images, &mut intents);
                    if toggled {
                        if opened {
                            state.collapsed.insert(view.id.clone());
                        } else {
                            state.collapsed.remove(&view.id);
                            pane.focus = true;
                        }
                        ui.ctx().request_repaint();
                    }
                    let ease = if motion {
                        ui.ctx()
                            .animate_bool_with_time(ident.with("show"), opened, 0.115)
                    } else {
                        u8::from(opened) as f32
                    };
                    if ease <= 0. {
                        continue;
                    }
                    let (r, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), height * ease),
                        Sense::hover(),
                    );
                    if !ui.is_rect_visible(r) || !opened {
                        continue;
                    }
                    ui.scope_builder(
                        UiBuilder::new()
                            .id_salt(ident)
                            .max_rect(r)
                            .layout(Layout::top_down(Align::Min)),
                        |ui| {
                            ui.set_clip_rect(r.intersect(ui.clip_rect()));
                            pane.body(ui, view, &state.images, &mut intents);
                        },
                    );
                }
            });
        self.view_intents(ui.ctx(), intents);
    }
}

fn small_button(ui: &mut Ui, id: Id, icon: &str, label: &str) -> Response {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
    let resp = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let (hover, press) = button_motion(ui, &resp);
    let c = colors();
    let p = ui.painter_at(r);
    p.rect_filled(r.shrink(press), 4, c.hover.gamma_multiply(hover));
    p.text(
        r.center() + vec2(0., 0.6 * press),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        c.text,
    );
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    resp.on_hover_text(label)
}

pub(super) fn action_at(
    ui: &Ui,
    images: &Images,
    r: Rect,
    id: Id,
    action: &Command,
    fallback: &str,
) -> Response {
    let mut resp = ui.interact(
        r,
        id,
        if action.enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if action.enabled {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, action.enabled, &action.title));
    let (hover, press) = button_motion(ui, &resp);
    let c = colors();
    let tint = if action.enabled {
        c.text
    } else {
        c.dim.gamma_multiply(0.65)
    };
    let p = ui.painter_at(r);
    if action.enabled && hover > 0. {
        p.rect_filled(r.shrink(press + 0.5), 4, c.active.gamma_multiply(hover));
    }
    let center = r.center() + vec2(0., press * 0.7);
    if !action.icon.paint(&p, images, center, 16., tint, false) {
        p.text(
            center,
            Align2::CENTER_CENTER,
            fallback,
            FontId::proportional(16.),
            tint,
        );
    }
    resp.on_hover_text(&action.title)
}
pub(super) fn plain_action(title: &str) -> Command {
    Command {
        title: title.to_owned(),
        enabled: true,
        ..Default::default()
    }
}

impl Pane {
    fn header(
        &self,
        ui: &Ui,
        r: Rect,
        view: &View,
        open: bool,
        images: &Images,
        out: &mut Vec<Value>,
    ) -> bool {
        let c = colors();
        let p = ui.painter_at(r);
        let id = self.focus_id().with("header");
        let body = r.shrink2(vec2(5., 1.));
        let resp = ui
            .interact(body, id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let (hover, _) = button_motion(ui, &resp);
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, true, &view.title));
        if hover > 0. {
            p.rect_filled(body, 4, c.hover.gamma_multiply(hover));
        }
        p.hline(
            (r.left() + 9.)..=(r.right() - 9.),
            r.top() + 0.5,
            Stroke::new(1f32, c.line),
        );
        p.text(
            r.left_center() + vec2(19., 0.),
            Align2::CENTER_CENTER,
            if open {
                i::CHEVRON_DOWN
            } else {
                i::CHEVRON_RIGHT
            },
            FontId::proportional(14.),
            c.dim,
        );
        let center = r.center().y;
        let mut x = r.left() + 29.;
        if view
            .icon
            .paint(&p, images, pos2(x + 8., center), 16., c.text, false)
        {
            x += 20.;
        }
        let mut right = r.right() - 7.;
        let mut over_action = false;
        if open && !view.webview {
            let at = |right: &mut f32| {
                *right -= 22.;
                Rect::from_center_size(pos2(*right + 11., center), Vec2::splat(22.))
            };
            let menu = action_at(
                ui,
                images,
                at(&mut right),
                id.with("more"),
                &plain_action("More Actions"),
                i::ELLIPSIS,
            );
            over_action |= menu.contains_pointer();
            Popup::menu(&menu).width(212.).show(|ui| {
                self.action_menu(ui, None, out);
                if ui.button("Refresh").clicked() {
                    out.push(self.request("refresh", None));
                    ui.close();
                }
                if self.data.collapse && ui.button("Collapse All").clicked() {
                    out.push(self.request("collapse", None));
                    ui.close();
                }
            });
            if self.data.collapse && right - x > 98. {
                let b = action_at(
                    ui,
                    images,
                    at(&mut right),
                    id.with("collapse"),
                    &plain_action("Collapse All"),
                    i::COLLAPSE_ALL,
                );
                over_action |= b.contains_pointer();
                if b.clicked() {
                    out.push(self.request("collapse", None));
                }
            }
            for action in self
                .data
                .actions
                .iter()
                .filter(|a| a.inline && a.icon.present())
                .rev()
                .take(5)
            {
                if right - x < 100. {
                    break;
                }
                let b = action_at(
                    ui,
                    images,
                    at(&mut right),
                    id.with(action.key),
                    action,
                    i::ELLIPSIS,
                );
                over_action |= b.contains_pointer();
                if b.clicked() {
                    out.push(self.menu_command(action.key, None));
                }
            }
        }
        let title = prompt::label(&view.title);
        let mut job = egui::text::LayoutJob::simple_singleline(title, semibold(12.), c.text);
        if !view.description.is_empty() {
            job.append(
                &view.description,
                7.,
                TextFormat::simple(FontId::proportional(12.), c.dim),
            );
        }
        if view.badge > 0 && right - x > 67. {
            right -= 28.;
            badge(&p, pos2(right + 12., center), view.badge);
        }
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x - 4.).max(1.));
        let galley = p.layout_job(job);
        p.galley(pos2(x, center - galley.size().y * 0.5), galley, c.text);
        let clicked = resp.clicked() && !over_action;
        resp.on_hover_text(if !view.badge_tooltip.is_empty() {
            &view.badge_tooltip
        } else {
            &view.title
        });
        clicked
    }

    fn action_menu(&self, ui: &mut Ui, row: Option<&Row>, out: &mut Vec<Value>) {
        let buttons = row.map_or(self.data.actions.as_slice(), |r| r.actions.as_slice());
        let target = row.map(|r| r.key);
        let mut inline = true;
        for action in buttons {
            if inline && !action.inline && action.key != buttons[0].key {
                ui.separator();
            }
            inline = action.inline;
            if ui
                .add_enabled(action.enabled, Button::new(&action.title))
                .clicked()
            {
                out.push(self.menu_command(action.key, target));
                ui.close();
            }
        }
        if !buttons.is_empty() {
            ui.separator();
        }
        if let Some(row) = row {
            if row.branch
                && ui
                    .button(if row.expanded { "Collapse" } else { "Expand" })
                    .clicked()
            {
                out.push(self.expand(row.key, !row.expanded));
                ui.close();
            }
            if row.checked.is_some()
                && ui
                    .button(if row.checked == Some(true) {
                        "Uncheck"
                    } else {
                        "Check"
                    })
                    .clicked()
            {
                out.push(self.request("check", Some(row.key)));
                ui.close();
            }
            if ui.button("Copy Label").clicked() {
                ui.ctx().copy_text(row.label.clone());
                ui.close();
            }
        }
    }

    fn body(&mut self, ui: &mut Ui, view: &View, images: &Images, out: &mut Vec<Value>) {
        let key = self.focus_id();
        let r = ui.available_rect_before_wrap();
        let focus = ui.interact(r, key, Sense::focusable_noninteractive());
        if self.focus {
            focus.request_focus();
            self.focus = false;
        }
        if ui.memory(|m| m.has_focus(key)) {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    key,
                    EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                        ..Default::default()
                    },
                )
            });
        }
        if view.webview {
            Frame::NONE
                .inner_margin(Margin::symmetric(19, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if wide_primary_button(ui, "Open in Browser", ui.available_width()).clicked() {
                        out.push(self.request("webview", None));
                    }
                });
            return;
        }
        if self.data.seq == 0 {
            ui.painter_at(r).text(
                r.left_top() + vec2(19., 10.),
                Align2::LEFT_TOP,
                "Loading…",
                FontId::proportional(13.),
                colors().dim,
            );
            return;
        }
        if !self.data.message.is_empty() || self.data.rows.is_empty() {
            let cap = if self.data.rows.is_empty() {
                r.height()
            } else {
                (r.height() * 0.45).max(28.)
            };
            ScrollArea::vertical()
                .min_scrolled_height(0.)
                .id_salt(key.with("message"))
                .max_height(cap)
                .show(ui, |ui| {
                    Frame::NONE
                        .inner_margin(Margin::symmetric(19, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 7.;
                            if self.data.message.is_empty() && self.data.welcome.is_empty() {
                                ui.label(
                                    RichText::new("No items to display.")
                                        .size(13.)
                                        .color(colors().dim),
                                );
                            } else if !self.data.message.is_empty() {
                                let text = self
                                    .data
                                    .message
                                    .lines()
                                    .map(prompt::label)
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                ui.label(RichText::new(text).size(13.).color(colors().text));
                            }
                            for button in &self.data.welcome {
                                ui.add_enabled_ui(button.enabled, |ui| {
                                    if wide_primary_button(ui, &button.title, ui.available_width())
                                        .clicked()
                                    {
                                        out.push(self.menu_command(button.key, None));
                                    }
                                });
                            }
                        });
                });
        }
        if self.data.rows.is_empty() || ui.available_height() < 4. {
            return;
        }
        let height = ui.available_height();
        self.page = (height / ROW).floor().max(1.) as usize;
        let mut area = ScrollArea::vertical()
            .min_scrolled_height(0.)
            .id_salt(key.with("rows"))
            .auto_shrink([false, false]);
        if let Some(index) = self.scroll_to.take() {
            let y = ROW * index as f32;
            if y < self.offset {
                area = area.vertical_scroll_offset(y);
            } else if y + ROW > self.offset + height {
                area = area.vertical_scroll_offset((y + ROW - height).max(0.));
            }
        }
        let focused = ui.memory(|m| m.has_focus(key));
        let result = area.show_rows(ui, ROW, self.data.rows.len(), |ui, range| {
            let mut over = false;
            for index in range {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                over |= self.paint_row(ui, r, index, images, focused, out);
            }
            if !over {
                self.hover = None;
            }
        });
        self.offset = result.state.offset.y;
    }

    fn paint_row(
        &mut self,
        ui: &Ui,
        r: Rect,
        index: usize,
        images: &Images,
        focused: bool,
        out: &mut Vec<Value>,
    ) -> bool {
        let row = &self.data.rows[index];
        let key = row.key;
        let id = self.focus_id().with(key);
        let hit = ui
            .interact(r, id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::SelectableLabel, true, &row.label));
        let p = ui.painter_at(r);
        let c = colors();
        let selected = self.data.selection.contains(&key);
        let cursor = focused && self.cursor == Some(key);
        let hovered = hit.contains_pointer();
        let (hover, _) = button_motion(ui, &hit);
        if selected || hover > 0. {
            let fill = if selected {
                if focused { c.list_selected } else { c.active }
            } else {
                c.hover.gamma_multiply(hover)
            };
            p.rect_filled(r.shrink2(vec2(5., 0.)), 4, fill);
        }
        if cursor {
            p.rect_stroke(
                r.shrink2(vec2(5., 0.5)),
                4,
                Stroke::new(1f32, c.focus),
                StrokeKind::Inside,
            );
        }
        let mut x = r.left() + 13. + (row.depth as f32 * 8.).min(r.width() * 0.45);
        let y = r.center().y;
        let twisty = Rect::from_center_size(pos2(x + 8., y), vec2(16., ROW));
        if row.branch {
            p.text(
                twisty.center(),
                Align2::CENTER_CENTER,
                if row.expanded {
                    i::CHEVRON_DOWN
                } else {
                    i::CHEVRON_RIGHT
                },
                FontId::proportional(14.),
                c.text,
            );
        }
        x += 16.;
        let mut checkbox = None;
        if let Some(checked) = row.checked {
            let rect = Rect::from_center_size(pos2(x + 8., y), Vec2::splat(15.));
            p.rect(
                rect,
                3,
                if checked { c.blue } else { c.input_bg },
                Stroke::new(1f32, if checked { c.blue } else { c.input_edge }),
                StrokeKind::Inside,
            );
            if checked {
                p.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    codicon("check").unwrap_or('✓'),
                    FontId::proportional(13.),
                    c.button_fg,
                );
            }
            checkbox = Some(rect.expand(2.));
            x += 21.;
        }
        let center = pos2(x + 8., y);
        let material = !row.resource.is_empty()
            && matches!(row.icon.glyph.as_str(), "file" | "folder" | "folder-opened");
        if material {
            let path = Path::new(&row.resource);
            if row.branch || row.icon.glyph.starts_with("folder") {
                paint_folder(&p, center, path, 16., row.expanded)
            } else {
                paint_file(&p, center, path, 16.)
            }
            x += 21.;
        } else if row.icon.paint(&p, images, center, 16., c.text, false) {
            x += 21.;
        }
        let mut right = r.right() - 9.;
        let mut over_button = false;
        if hovered || cursor {
            for action in row
                .actions
                .iter()
                .filter(|a| a.inline && a.icon.present())
                .rev()
            {
                if right - x < 92. {
                    break;
                }
                let rect = Rect::from_center_size(pos2(right - 10., y), Vec2::splat(20.));
                let b = action_at(ui, images, rect, id.with(action.key), action, i::ELLIPSIS);
                over_button |= b.contains_pointer();
                if b.clicked() {
                    out.push(self.menu_command(action.key, Some(key)));
                }
                right -= 21.;
            }
        }
        if right > x {
            let mut job = label_job(row);
            job.wrap = egui::text::TextWrapping::truncate_at_width(right - x);
            let galley = p.layout_job(job);
            p.galley(pos2(x, y - galley.size().y * 0.5), galley, c.text);
        }
        if self.menu == Some(key) {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&hit));
            self.menu = None;
        }
        Popup::menu(&hit)
            .open_memory(None)
            .at_position(r.left_center() + vec2(34., 8.))
            .width(208.)
            .show(|ui| self.action_menu(ui, Some(row), out));
        if hit.secondary_clicked() {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&hit));
            ui.ctx().request_repaint();
        }
        let tooltip = if row.tooltip.is_empty() {
            row.label.as_str()
        } else {
            row.tooltip.as_str()
        };
        if hovered && !over_button {
            let now = Instant::now();
            let start = match self.hover {
                Some((k, t)) if k == key => t,
                _ => {
                    self.hover = Some((key, now));
                    now
                }
            };
            if row.tooltip.is_empty() && !self.resolved.contains(&key) {
                let wait =
                    Duration::from_millis(450).saturating_sub(now.saturating_duration_since(start));
                if wait.is_zero() {
                    self.resolved.insert(key);
                    out.push(self.request("tooltip", Some(key)));
                } else {
                    ui.ctx().request_repaint_after(wait);
                }
            }
            hit.clone().on_hover_text(tooltip);
        }
        if !over_button && (hit.clicked() || hit.secondary_clicked()) {
            ui.memory_mut(|m| m.request_focus(self.focus_id()));
            let at = hit.interact_pointer_pos().unwrap_or(r.center());
            let m = ui.input(|i| i.modifiers);
            if hit.secondary_clicked() {
                if !selected {
                    out.extend(self.choose(index, Modifiers::NONE, false));
                }
            } else if checkbox.is_some_and(|a| a.contains(at)) {
                self.cursor = Some(key);
                out.push(self.request("check", Some(key)));
            } else if row.branch
                && (twisty.contains(at) || (!row.command && !m.shift && !m.command))
            {
                let expanded = row.expanded;
                out.extend(self.choose(index, m, false));
                out.push(self.expand(key, !expanded));
            } else {
                out.extend(self.choose(index, m, true));
            }
        }
        hovered
    }
}
fn label_job(row: &Row) -> egui::text::LayoutJob {
    let c = colors();
    let mut job = egui::text::LayoutJob::default();
    let label = &row.label;
    if row.highlights.is_empty() {
        job.append(
            label,
            0.,
            TextFormat::simple(FontId::proportional(13.), c.text),
        );
    } else {
        let mut offset = 0;
        let mut run = 0;
        let mut marked = false;
        let append = |job: &mut egui::text::LayoutJob, s: &str, marked: bool| {
            let style = if marked {
                TextFormat::simple(semibold(13.), c.link)
            } else {
                TextFormat::simple(FontId::proportional(13.), c.text)
            };
            job.append(s, 0., style);
        };
        for (byte, ch) in label.char_indices() {
            let here = row
                .highlights
                .iter()
                .any(|[a, b]| *a <= offset && offset < *b);
            if here != marked {
                append(&mut job, &label[run..byte], marked);
                marked = here;
                run = byte;
            }
            offset += ch.len_utf16() as i64;
        }
        append(&mut job, &label[run..], marked);
    }
    if !row.description.is_empty() {
        job.append(
            &row.description,
            7.,
            TextFormat::simple(FontId::proportional(12.), c.dim),
        );
    }
    job
}
