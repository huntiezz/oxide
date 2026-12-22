//! SourceControl providers contributed by enabled extensions. Input text is
//! optimistic until a matching acknowledgement arrives. All resource and menu
//! actions remain scoped to one live provider and host snapshot.
use super::render::{action_at, plain_action};
use super::*;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Feedback {
    message: String,
    #[serde(rename = "type")]
    severity: u8,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    revision: u64,
    ack: u64,
    visible: bool,
    enabled: bool,
    value: String,
    placeholder: String,
    validation: Option<Feedback>,
}
impl Input {
    fn accepts(&self, next: &Self) -> bool {
        next.revision > self.revision || next.revision == self.revision && next.ack >= self.ack
    }
    fn valid(&self) -> bool {
        !self.visible || self.enabled && self.validation.as_ref().is_none_or(|v| v.severity != 0)
    }
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Resource {
    key: u64,
    label: String,
    description: String,
    tooltip: String,
    strike: bool,
    faded: bool,
    icon: Icon,
    dark: Icon,
    light: Icon,
    actions: Vec<Command>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Group {
    key: u64,
    label: String,
    start: usize,
    count: usize,
    more: bool,
    actions: Vec<Command>,
    items: Vec<Resource>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Provider {
    key: u64,
    label: String,
    owner: String,
    root: String,
    selected: bool,
    count: u32,
    icon: Icon,
    input: Input,
    accept: Option<Command>,
    extra: Vec<Command>,
    actions: Vec<Command>,
    groups: Vec<Group>,
}
#[derive(Default)]
pub(super) struct State {
    watching: bool,
    seq: u64,
    providers: Vec<Provider>,
    truncated: bool,
    ui: Display,
}
#[derive(Default)]
struct Display {
    busy: HashSet<u64>,
    folded: HashSet<u64>,
    cursor: HashMap<u64, usize>,
    selected: HashMap<u64, Vec<u64>>,
    anchor: HashMap<u64, u64>,
    target: Option<u64>,
    row: Option<u64>,
}
impl State {
    fn receive(&mut self, v: &Value) {
        if !self.watching {
            return;
        }
        let key = v["provider"].as_u64().unwrap_or_default();
        match v["action"].as_str().unwrap_or_default() {
            "snapshot" => {
                let Some(seq) = v["seq"].as_u64().filter(|n| *n > self.seq) else {
                    return;
                };
                let Ok(mut providers) = Vec::<Provider>::deserialize(&v["providers"]) else {
                    return;
                };
                if providers.len() > 48
                    || providers.iter().any(|p| {
                        p.groups.len() > 64 || p.groups.iter().any(|g| g.items.len() > 100)
                    })
                {
                    return;
                }
                let mut visible = HashSet::new();
                let mut nodes = HashSet::new();
                for provider in &mut providers {
                    visible.insert(provider.key);
                    if let Some(old) = self.providers.iter_mut().find(|p| p.key == provider.key)
                        && !old.input.accepts(&provider.input)
                    {
                        provider.input = std::mem::take(&mut old.input);
                    }
                    for group in &provider.groups {
                        visible.insert(group.key);
                        nodes.extend(group.items.iter().map(|r| r.key));
                    }
                }
                self.ui.folded.retain(|key| visible.contains(key));
                self.ui.cursor.retain(|key, _| visible.contains(key));
                self.ui.busy.retain(|key| visible.contains(key));
                self.ui
                    .anchor
                    .retain(|k, row| visible.contains(k) && nodes.contains(row));
                self.ui.selected.retain(|k, rows| {
                    rows.retain(|row| nodes.contains(row));
                    visible.contains(k) && !rows.is_empty()
                });
                self.ui.row = self.ui.row.filter(|k| nodes.contains(k));
                self.seq = seq;
                self.providers = providers;
                self.truncated = v["truncated"].as_bool().unwrap_or_default();
            }
            "input" => {
                if let Some(provider) = self.providers.iter_mut().find(|p| p.key == key)
                    && let Ok(next) = Input::deserialize(&v["input"])
                    && provider.input.accepts(&next)
                {
                    provider.input = next;
                }
            }
            "selection" => {
                for item in &mut self.providers {
                    item.selected = item.key == key;
                }
            }
            "busy" => {
                if v["busy"].as_bool().unwrap_or_default() {
                    self.ui.busy.insert(key);
                } else {
                    self.ui.busy.remove(&key);
                }
            }
            _ => {}
        }
    }
}

impl App {
    pub(crate) fn has_scm_sections(&self) -> bool {
        self.trusted && self.has_folder && !self.extensions.views.scm.providers.is_empty()
    }
    pub(crate) fn scm_sections(&mut self, ui: &mut Ui) -> bool {
        if !self.has_scm_sections() {
            return false;
        }
        let state = &mut self.extensions.views.scm;
        let mut out = vec![];
        for provider in &mut state.providers {
            let mut draw = Draw {
                seq: state.seq,
                provider: provider.key,
                images: &self.extensions.views.images,
                state: &mut state.ui,
                out: &mut out,
            };
            ui.push_id(("extension-scm", provider.key), |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                draw.provider(ui, provider);
            });
        }
        if state.truncated {
            ui.label(
                RichText::new("More changes are available in the provider.")
                    .size(12.)
                    .color(colors().dim),
            );
        }
        self.view_intents(ui.ctx(), out);
        true
    }
    pub(in crate::extensions) fn extension_scm_event(&mut self, v: &Value) {
        if !self.trusted || !self.has_folder {
            return;
        }
        if v["action"] == "focus" {
            let state = &mut self.extensions.views.scm;
            state.ui.target = v["provider"].as_u64();
            if let Some(key) = state.ui.target {
                state.ui.folded.remove(&key);
            }
            self.side(Side::Git);
            return;
        }
        self.extensions.views.scm.receive(v);
    }
    pub(in crate::extensions) fn extension_scm_tick(&mut self, ctx: &Context) {
        if !self.trusted || !self.has_folder || !self.extensions.running() || !self.extensions.ready
        {
            return;
        }
        let visible = self.sidebar && self.side == Side::Git && !self.zen;
        if visible == self.extensions.views.scm.watching {
            return;
        }
        if !self
            .extensions
            .send(json!({"op":"scmControl","action":"watch","visible":visible}))
        {
            ctx.request_repaint_after(Duration::from_millis(32));
            return;
        }
        let state = &mut self.extensions.views.scm;
        state.watching = visible;
        if !visible {
            state.providers.clear();
            state.ui.busy.clear();
        }
    }
}

struct Draw<'a> {
    seq: u64,
    provider: u64,
    images: &'a Images,
    state: &'a mut Display,
    out: &'a mut Vec<Value>,
}
fn text_label(s: &str) -> String {
    prompt::label(s).replace("&&", "&")
}
impl Draw<'_> {
    fn request(&self, action: &str) -> Value {
        json!({"op":"scmControl","action":action,"provider":self.provider,"seq":self.seq})
    }
    fn command(&mut self, key: u64, input: Option<&Input>, selection: &[u64]) {
        let mut event = self.request("command");
        event["key"] = json!(key);
        if !selection.is_empty() {
            event["selection"] = json!(selection);
        }
        if let Some(input) = input {
            event["revision"] = json!(input.revision);
            event["serial"] = json!(input.ack);
            event["value"] = json!(input.value);
            event["cursor"] = json!(
                self.state
                    .cursor
                    .get(&self.provider)
                    .copied()
                    .unwrap_or_else(|| input.value.encode_utf16().count())
            );
        }
        self.out.push(event);
    }
    fn header(&mut self, ui: &mut Ui, p: &Provider, group: Option<&Group>) -> bool {
        let c = colors();
        let key = group.map_or(p.key, |g| g.key);
        let id = ui.id().with(("scm-provider-header", key));
        let active = !self.state.folded.contains(&key);
        let header = group.is_none();
        let commands = group.map_or(&p.actions, |g| &g.actions);
        let label = group.map_or(&p.label, |g| &g.label);
        let (r, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), if header { 28. } else { 22. }),
            Sense::hover(),
        );
        let hit = ui
            .interact(r.shrink2(vec2(5., 0.)), id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let paint = ui.painter_at(r);
        let (hover, _) = button_motion(ui, &hit);
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, true, label));
        if header {
            paint.hline(
                (r.left() + 9.)..=(r.right() - 9.),
                r.top() + 0.5,
                Stroke::new(1f32, c.line),
            );
        }
        if hover > 0. {
            paint.rect_filled(r.shrink2(vec2(5., 0.5)), 4, c.hover.gamma_multiply(hover));
        }
        let y = r.center().y;
        let mut x = r.left() + if header { 19. } else { 23. };
        paint.text(
            pos2(x, y),
            Align2::CENTER_CENTER,
            if active {
                i::CHEVRON_DOWN
            } else {
                i::CHEVRON_RIGHT
            },
            FontId::proportional(14.),
            c.dim,
        );
        x += 10.;
        if header
            && p.icon
                .paint(&paint, self.images, pos2(x + 8., y), 16., c.text, false)
        {
            x += 21.;
        }
        let mut right = r.right() - 8.;
        let mut over = false;
        let rect = |right: &mut f32| {
            *right -= 21.;
            Rect::from_center_size(pos2(*right + 10., y), Vec2::splat(20.))
        };
        if header || !commands.is_empty() {
            let menu = action_at(
                ui,
                self.images,
                rect(&mut right),
                id.with("more"),
                &plain_action("More Actions"),
                i::ELLIPSIS,
            );
            over |= menu.contains_pointer();
            let popup = |ui: &mut Ui| {
                for cmd in commands {
                    if ui
                        .add_enabled(cmd.enabled, Button::new(text_label(&cmd.title)))
                        .clicked()
                    {
                        self.command(cmd.key, None, &[]);
                        ui.close();
                    }
                }
                if header {
                    if !commands.is_empty() {
                        ui.separator();
                    }
                    if ui.button("Refresh View").clicked() {
                        self.out.push(self.request("refresh"));
                        ui.close();
                    }
                }
            };
            Popup::menu(&menu).width(212.).show(popup);
        }
        if header || hit.contains_pointer() {
            for cmd in commands
                .iter()
                .filter(|v| v.inline && v.icon.present())
                .rev()
                .take(4)
            {
                if right - x < 92. {
                    break;
                }
                let b = action_at(
                    ui,
                    self.images,
                    rect(&mut right),
                    id.with(cmd.key),
                    cmd,
                    i::ELLIPSIS,
                );
                over |= b.contains_pointer();
                if b.clicked() {
                    self.command(cmd.key, None, &[]);
                }
            }
            if header && right - x > 96. && !commands.iter().any(|v| v.icon.glyph == "refresh") {
                let b = action_at(
                    ui,
                    self.images,
                    rect(&mut right),
                    id.with("refresh"),
                    &plain_action("Refresh View"),
                    i::REFRESH,
                );
                over |= b.contains_pointer();
                if b.clicked() {
                    self.out.push(self.request("refresh"));
                }
            }
        }
        let count = group.map_or(p.count, |g| g.count.min(99999999) as u32);
        if count > 0 && right - x > 65. {
            right -= 28.;
            let txt = if count > 99 {
                "99+".to_owned()
            } else {
                count.to_string()
            };
            let pill = Rect::from_center_size(
                pos2(right + 12., y),
                vec2(16f32.max(txt.len() as f32 * 6. + 6.), 16.),
            );
            paint.rect_filled(pill, 8, c.active);
            paint.text(
                pill.center(),
                Align2::CENTER_CENTER,
                txt,
                FontId::proportional(11.),
                c.text,
            );
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            text_label(label),
            if header {
                semibold(12.)
            } else {
                FontId::proportional(13.)
            },
            c.text,
        );
        if header && !p.root.is_empty() && p.root != *label {
            job.append(
                &p.root,
                7.,
                TextFormat::simple(FontId::proportional(12.), c.dim),
            );
        }
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x - 3.).max(1.));
        let galley = paint.layout_job(job);
        paint.galley(pos2(x, y - galley.size().y * 0.5), galley, c.text);
        if hit.clicked() && !over {
            if active {
                self.state.folded.insert(key);
            } else {
                self.state.folded.remove(&key);
            }
            if header && !p.selected {
                self.out.push(self.request("select"));
            }
            ui.ctx().request_repaint();
        }
        if header {
            hit.on_hover_text(format!("{} · {}", p.label, p.owner));
        }
        active
    }

    fn input(&mut self, ui: &mut Ui, p: &mut Provider) {
        let enabled = !self.state.busy.contains(&p.key);
        if !p.input.visible && p.accept.is_none() {
            return;
        }
        let mut submit = false;
        let c = colors();
        let id = ui.id().with(("scm-provider-input", p.key));
        let input = &mut p.input;
        Frame::NONE
            .inner_margin(Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(0., 5.);
                if input.visible {
                    let focus = ui.memory(|m| m.has_focus(id));
                    if focus && enabled && input.enabled {
                        submit = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
                        if input.validation.is_some()
                            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
                        {
                            input.validation = None;
                            self.out.push(self.request("clearValidation"));
                        }
                    }
                    let stroke = match input.validation.as_ref().map(|v| v.severity) {
                        Some(0) => c.red,
                        Some(1) => c.orange,
                        _ if focus => c.focus,
                        _ => c.input_edge,
                    };
                    Frame::NONE
                        .fill(c.input_bg)
                        .stroke(Stroke::new(1f32, stroke))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(7, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let resp = ui
                                .add_enabled_ui(enabled && input.enabled, |ui| {
                                    let edit = TextEdit::multiline(&mut input.value)
                                        .id(id)
                                        .frame(false)
                                        .margin(Margin::ZERO)
                                        .font(FontId::proportional(13.))
                                        .text_color(c.text)
                                        .hint_text(
                                            RichText::new(input.placeholder.replace(
                                                "{0}",
                                                if cfg!(target_os = "macos") {
                                                    "⌘Enter"
                                                } else {
                                                    "Ctrl+Enter"
                                                },
                                            ))
                                            .color(c.dim),
                                        )
                                        .desired_rows(1)
                                        .char_limit(65536)
                                        .desired_width(ui.available_width());
                                    edit.show(ui)
                                })
                                .inner;
                            if self.state.target == Some(p.key) && enabled && input.enabled {
                                self.state.target = None;
                                resp.response.request_focus();
                                resp.response.scroll_to_me(Some(Align::Center));
                            }
                            if resp.response.gained_focus() && !p.selected {
                                self.out.push(self.request("select"));
                            }
                            if let Some(cursor) = resp.cursor_range {
                                let units = input
                                    .value
                                    .chars()
                                    .take(cursor.primary.index)
                                    .map(char::len_utf16)
                                    .sum();
                                self.state.cursor.insert(p.key, units);
                            }
                            if resp.response.changed() {
                                if input.value.len() > 65536 {
                                    let mut units = 0;
                                    if let Some((cut, _)) =
                                        input.value.char_indices().find(|(_, ch)| {
                                            units += ch.len_utf16();
                                            units > 65536
                                        })
                                    {
                                        input.value.truncate(cut);
                                    }
                                }
                                input.ack = input.ack.saturating_add(1);
                                input.validation = None;
                                let mut event = self.request("input");
                                event["revision"] = json!(input.revision);
                                event["serial"] = json!(input.ack);
                                event["value"] = json!(input.value);
                                event["cursor"] = json!(self.state.cursor.get(&p.key));
                                self.out.push(event);
                            }
                        });
                    if let Some(v) = &input.validation {
                        let color = match v.severity {
                            0 => c.red,
                            1 => c.orange,
                            _ => c.link,
                        };
                        ui.label(RichText::new(&v.message).size(12.).color(color));
                    }
                }
                if let Some(cmd) = &p.accept {
                    let can = enabled && input.valid() && cmd.enabled;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.;
                        let width = (ui.available_width()
                            - if p.extra.is_empty() { 0. } else { 29. })
                        .max(32.);
                        let button = ui
                            .add_enabled_ui(can, |ui| {
                                wide_primary_button(ui, &text_label(&cmd.title), width)
                            })
                            .inner;
                        if can && (button.clicked() || submit) {
                            self.command(cmd.key, Some(input), &[]);
                        }
                        if !p.extra.is_empty() {
                            let drop = ui.add_enabled(
                                can,
                                Button::new(i::CHEVRON_DOWN).min_size(Vec2::splat(26.)),
                            );
                            Popup::menu(&drop).width(212.).show(|ui| {
                                for item in &p.extra {
                                    if ui
                                        .add_enabled(
                                            item.enabled,
                                            Button::new(text_label(&item.title)),
                                        )
                                        .clicked()
                                    {
                                        self.command(item.key, Some(input), &[]);
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                }
            });
    }
    fn provider(&mut self, ui: &mut Ui, p: &mut Provider) {
        if !self.header(ui, p, None) {
            return;
        }
        self.input(ui, p);
        for group in &p.groups {
            if !self.header(ui, p, Some(group)) {
                continue;
            }
            let focus = ui.id().with(("scm-resource-group", group.key));
            let bounds = Rect::from_min_size(
                ui.next_widget_position(),
                vec2(ui.available_width(), ROW * group.items.len() as f32),
            );
            let keys = ui.interact(bounds, focus, Sense::focusable_noninteractive());
            if keys.has_focus() && !group.items.is_empty() {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        focus,
                        EventFilter {
                            vertical_arrows: true,
                            escape: true,
                            ..Default::default()
                        },
                    )
                });
                let at = group
                    .items
                    .iter()
                    .position(|r| Some(r.key) == self.state.row)
                    .unwrap_or_default();
                let (up, down, enter, escape, m) = ui.input_mut(|i| {
                    let m = i.modifiers;
                    (
                        i.consume_key(m, Key::ArrowUp),
                        i.consume_key(m, Key::ArrowDown),
                        i.consume_key(m, Key::Enter),
                        i.consume_key(m, Key::Escape),
                        m,
                    )
                });
                if up || down {
                    let index = if up {
                        at.saturating_sub(1)
                    } else {
                        (at + 1).min(group.items.len() - 1)
                    };
                    self.choose(group, index, m);
                    let top = bounds.top() + ROW * index as f32;
                    ui.scroll_to_rect(
                        Rect::from_min_size(pos2(bounds.left(), top), vec2(30., ROW)),
                        None,
                    );
                } else if enter {
                    self.open(group.items[at].key);
                } else if escape {
                    keys.surrender_focus();
                }
            }
            for (index, row) in group.items.iter().enumerate() {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                if !ui.is_rect_visible(r) {
                    continue;
                }
                self.resource(ui, r, group, index, row, focus);
            }
            if group.start > 0 || group.more {
                ui.horizontal(|ui| {
                    ui.add_space(16.);
                    let prev = ui
                        .add_enabled(group.start > 0, Button::new(i::CHEVRON_LEFT))
                        .on_hover_text("Previous changes");
                    ui.add_space(7.);
                    ui.label(
                        RichText::new(format!(
                            "{}–{} of {}",
                            group.start.saturating_add(1),
                            group.start.saturating_add(group.items.len()),
                            group.count
                        ))
                        .size(12.)
                        .color(colors().dim),
                    );
                    ui.add_space(7.);
                    let next = ui
                        .add_enabled(group.more, Button::new(i::CHEVRON_RIGHT))
                        .on_hover_text("Next changes");
                    if prev.clicked() || next.clicked() {
                        let mut event = self.request("page");
                        event["group"] = json!(group.key);
                        event["start"] = json!(if next.clicked() {
                            group.start.saturating_add(100)
                        } else {
                            group.start.saturating_sub(100)
                        });
                        self.out.push(event);
                        ui.scroll_to_rect(bounds, None);
                    }
                });
            }
        }
    }
    fn open(&mut self, key: u64) {
        let mut event = self.request("open");
        event["key"] = json!(key);
        self.out.push(event);
    }
    fn choose(&mut self, group: &Group, index: usize, m: Modifiers) {
        let key = group.items[index].key;
        let rows = self.state.selected.entry(group.key).or_default();
        if m.shift {
            let from = group
                .items
                .iter()
                .position(|row| Some(&row.key) == self.state.anchor.get(&group.key))
                .unwrap_or(index);
            *rows = group.items[from.min(index)..=from.max(index)]
                .iter()
                .map(|r| r.key)
                .collect();
        } else if m.command {
            if rows.contains(&key) {
                rows.retain(|v| *v != key)
            } else {
                rows.push(key)
            }
            self.state.anchor.insert(group.key, key);
        } else {
            *rows = vec![key];
            self.state.anchor.insert(group.key, key);
        }
        self.state.row = Some(key);
    }
    fn resource(&mut self, ui: &Ui, r: Rect, g: &Group, index: usize, row: &Resource, focus: Id) {
        let c = colors();
        let id = focus.with(row.key);
        let hit = ui
            .interact(r, id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let p = ui.painter_at(r);
        let selected = self
            .state
            .selected
            .get(&g.key)
            .is_some_and(|s| s.contains(&row.key));
        let cursor = ui.memory(|m| m.has_focus(focus)) && self.state.row == Some(row.key);
        let (hover, _) = button_motion(ui, &hit);
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::SelectableLabel, true, &row.label));
        if selected || hover > 0. {
            p.rect_filled(
                r.shrink2(vec2(5., 0.)),
                4,
                if selected {
                    c.list_selected
                } else {
                    c.hover.gamma_multiply(hover)
                },
            );
        }
        if cursor {
            p.rect_stroke(
                r.shrink2(vec2(5., 0.5)),
                4,
                Stroke::new(1f32, c.focus),
                StrokeKind::Inside,
            );
        }
        let x = r.left() + 29.;
        let y = r.center().y;
        paint_file(&p, pos2(x + 8., y), Path::new(&row.label), 16.);
        let mut right = r.right() - 11.;
        let icon = if c.dark { &row.dark } else { &row.light };
        let at = pos2(right - 8., y);
        if icon.paint(&p, self.images, at, 16., c.text, false)
            || row.icon.paint(&p, self.images, at, 16., c.text, false)
        {
            right -= 22.;
        }
        let mut over = false;
        let values = if selected {
            self.state.selected.get(&g.key).cloned().unwrap_or_default()
        } else {
            vec![row.key]
        };
        if hit.contains_pointer() || cursor {
            for cmd in row
                .actions
                .iter()
                .filter(|v| v.inline && v.icon.present())
                .rev()
            {
                if right - x < 96. {
                    break;
                }
                let at = Rect::from_center_size(pos2(right - 10., y), Vec2::splat(20.));
                let b = action_at(ui, self.images, at, id.with(cmd.key), cmd, i::ELLIPSIS);
                over |= b.contains_pointer();
                if b.clicked() {
                    self.command(cmd.key, None, &values);
                }
                right -= 21.;
            }
        }
        if right > x + 24. {
            let tint = if row.faded { c.dim } else { c.text };
            let mut style = TextFormat::simple(FontId::proportional(13.), tint);
            if row.strike {
                style.strikethrough = Stroke::new(1f32, tint);
            }
            let mut job = egui::text::LayoutJob::default();
            job.append(&row.label, 0., style);
            if !row.description.is_empty() {
                job.append(
                    &row.description,
                    7.,
                    TextFormat::simple(FontId::proportional(12.), c.dim),
                );
            }
            job.wrap = egui::text::TextWrapping::truncate_at_width(right - x - 21.);
            let galley = p.layout_job(job);
            p.galley(pos2(x + 21., y - galley.size().y * 0.5), galley, c.text);
        }
        hit.context_menu(|ui| {
            if ui.button("Open").clicked() {
                self.open(row.key);
                ui.close();
            }
            if !row.actions.is_empty() {
                ui.separator();
            }
            for cmd in &row.actions {
                if ui
                    .add_enabled(cmd.enabled, Button::new(text_label(&cmd.title)))
                    .clicked()
                {
                    self.command(cmd.key, None, &values);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Copy Name").clicked() {
                ui.ctx().copy_text(row.label.clone());
                ui.close();
            }
        });
        if (hit.clicked() || hit.secondary_clicked()) && !over {
            ui.memory_mut(|m| m.request_focus(focus));
            let mods = ui.input(|i| i.modifiers);
            if !selected || hit.clicked() {
                self.choose(g, index, mods);
            }
            if hit.clicked() && !mods.shift && !mods.command {
                self.open(row.key);
            }
        }
        if !over && !row.tooltip.is_empty() {
            hit.on_hover_text(&row.tooltip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scm_rejects_stale_input_updates_and_clears_after_provider_disposal() {
        let mut state = State {
            watching: true,
            ..Default::default()
        };
        state.receive(&json!({"action":"snapshot","seq":10,
            "providers":[{"key":1,"input":{"revision":3,"ack":7,"value":"new"}}]}));
        assert_eq!(state.providers[0].input.value, "new");
        state.receive(&json!({"action":"snapshot","seq":11,
            "providers":[{"key":1,"input":{"revision":3,"ack":6,"value":"old"}}]}));
        state.receive(
            &json!({"action":"input","provider":1,"input":{"revision":2,"ack":9,"value":"older"}}),
        );
        assert_eq!(state.providers[0].input.value, "new");
        state.receive(&json!({"action":"input","provider":1,"input":{"revision":4,"ack":0,"value":"provider"}}));
        assert_eq!(state.providers[0].input.value, "provider");
        state.receive(&json!({"action":"snapshot","seq":12,"providers":[]}));
        state.receive(&json!({"action":"snapshot","seq":8,"providers":[{"key":1}]}));
        assert!(state.providers.is_empty());
    }
    struct Test {
        app: App,
        ctx: Context,
        _tmp: tempfile::TempDir,
    }
    impl Test {
        fn new() -> Self {
            let ctx = Context::default();
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let file = root.join("sample.js");
            fs::write(&file, "let a = 1;").unwrap();
            let mut app = App::new(&ctx, root.to_path_buf(), vec![file], None);
            app.trusted = true;
            app.has_folder = true;
            app.sidebar = true;
            app.side = Side::Git;
            app.prefs.auto_tools = false;
            app.prefs.motion = false;
            app.visual_test = true;
            app.banner = false;
            app.extensions = Manager::default();
            let ext = root.join("provider");
            fs::create_dir(&ext).unwrap();
            fs::write(ext.join("package.json"),json!({"name":"scm","publisher":"fixture","version":"1.0.0","main":"./main.cjs","activationEvents":["*"]}).to_string()).unwrap();
            fs::write(ext.join("main.cjs"),r#"
const v=require('vscode');
exports.activate=()=>{
  const root=v.workspace.workspaceFolders[0].uri;
  const source=v.scm.createSourceControl('changes','Changes Provider',root);
  const input=source.inputBox;
  input.placeholder='Describe change';
  input.validateInput=async value=>value.length<3?{type:0,message:'Write more'}:undefined;
  const group=source.createResourceGroup('docs','Documents');
  const obj={resourceUri:v.Uri.joinPath(root,'sample.js'),decorations:{tooltip:'Edited'},command:{command:'fixture.show',arguments:[input]}};
  group.resourceStates=[obj];
  source.acceptInputCommand={title:'Use Message',command:'fixture.accept',arguments:[source]};
  v.commands.registerCommand('fixture.show',box=>{if(box===input)group.label='Opened';});
  v.commands.registerCommand('fixture.accept',s=>{if(s===source){
      group.label=input.value;
      input.value='';
  }});
};"#).unwrap();
            app.extensions.start_test_host(
                &ctx,
                root,
                &root.join("storage"),
                vec![json!({"id":"fixture.scm","dir":ext})],
            );
            Self {
                app,
                ctx,
                _tmp: tmp,
            }
        }
        fn frame(&mut self, events: Vec<Event>) -> FullOutput {
            self.app.extension_tick(&self.ctx);
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(304., 680.))),
                events,
                focused: true,
                ..Default::default()
            };
            self.ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        ScrollArea::vertical().show(ui, |ui| {
                            self.app.scm_sections(ui);
                        });
                    });
            })
        }
        fn click(&mut self, label: &str) {
            let mut found = None;
            for _ in 0..3 {
                let frame = self.frame(vec![]);
                found = frame.shapes.iter().find_map(|s| {
                    if let Shape::Text(t) = &s.shape
                        && t.galley.text() == label
                    {
                        Some(t.pos + t.galley.size() * 0.5)
                    } else {
                        None
                    }
                });
                if found.is_some() {
                    break;
                }
            }
            let pos = found.unwrap_or_else(|| panic!("Missing UI label {label}"));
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
        fn until(&mut self, ready: impl Fn(&State) -> bool) {
            let start = Instant::now();
            while !ready(&self.app.extensions.views.scm) {
                let s = &self.app.extensions.views.scm;
                assert!(
                    start.elapsed() < Duration::from_secs(8),
                    "No result, status {:?}, providers {:?}",
                    self.app.status,
                    s.providers
                        .iter()
                        .map(|p| (
                            &p.label,
                            &p.input.value,
                            p.groups.iter().map(|g| &g.label).collect::<Vec<_>>()
                        ))
                        .collect::<Vec<_>>()
                );
                self.frame(vec![]);
                thread::sleep(Duration::from_millis(12));
            }
        }
        fn submit(&mut self) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key: Key::Enter,
                    modifiers: Modifiers::COMMAND,
                    physical_key: Some(Key::Enter),
                    pressed,
                    repeat: false,
                }]);
            }
        }
    }
    #[test]
    #[ignore = "Uses Node.js and synthetic SCM data in a disposable workspace. No Git operations."]
    fn native_scm_live_host_input_validation_shortcut_and_resource_commands() {
        let mut test = Test::new();
        test.until(|s| s.providers.len() == 1);
        assert!(test.app.has_scm_sections());
        test.click("Describe change");
        test.frame(vec![Event::Text("x".into())]);
        test.until(|s| s.providers[0].input.validation.is_some());
        test.submit();
        assert_eq!(
            test.app.extensions.views.scm.providers[0].groups[0].label,
            "Documents"
        );
        test.frame(vec![Event::Text("yz".into())]);
        test.until(|s| s.providers[0].input.valid());
        test.submit();
        test.until(|s| {
            s.providers[0].groups[0].label == "xyz" && s.providers[0].input.value.is_empty()
        });
        test.click("sample.js");
        test.until(|s| s.providers[0].groups[0].label == "Opened");
        test.click("Describe change");
        test.frame(vec![Event::Text("Click".into())]);
        test.click("Use Message");
        test.until(|s| s.providers[0].groups[0].label == "Click");
        test.app.sidebar = false;
        test.frame(vec![]);
        assert!(!test.app.has_scm_sections());
        assert_eq!(test.app.doc().b.text(), "let a = 1;");
        test.app.extensions.stop();
    }
}
