//! Manual MCP browser. Connecting, approving a tool, copying a result and
//! attaching it to chat are separate actions. Server text is always inert.
use crate::{
    icons as i, mcp,
    style::{self, palette, semibold},
};
use eframe::egui::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MCP: &str = "\u{ec47}";
const COPY: &str = "\u{ebcc}";
const DISCONNECT: &str = "\u{ead0}";
const TABS: [&str; 3] = ["Tools", "Prompts", "Resources"];
const ICONS: [&str; 3] = [i::TOOLS, i::COMMENT_DISCUSSION, i::SYMBOL_FILE];
const MAX_INPUT: usize = 64 * 1024;
const MAX_PREVIEW: usize = 64 * 1024;

struct Item {
    key: String,
    name: String,
    description: String,
    searchable: String,
    schema: Value,
}
impl Item {
    fn new(key: String, name: String, description: String, schema: Value) -> Self {
        let searchable = format!("{name} {key} {description}").to_lowercase();
        Self {
            key,
            name,
            description,
            searchable,
            schema,
        }
    }
    fn tool(t: mcp::Tool) -> Self {
        Self::new(t.name.clone(), t.name, t.description, t.schema)
    }
    fn resource(r: mcp::Resource) -> Self {
        Self::new(r.uri, r.name, r.description, Value::Null)
    }
}

struct Review {
    name: String,
    args: Value,
    json: String,
    armed_at: Instant,
}
struct Output {
    name: String,
    text: String,
    failed: bool,
    copied: Option<Instant>,
}
#[derive(Default)]
pub struct Panel {
    client: Option<mcp::Client>,
    open: bool,
    ready: bool,
    name: String,
    server: String,
    items: [Vec<Item>; 3],
    tab: usize,
    selected: Option<usize>,
    query: String,
    args: String,
    schema: Option<String>,
    focus_search: bool,
    focus_args: bool,
    reveal: bool,
    compact_detail: bool,
    error: Option<String>,
    review: Option<Review>,
    waiting: Option<String>,
    output: Option<Output>,
}

impl Panel {
    pub fn connect(
        &mut self,
        ctx: &Context,
        name: String,
        target: mcp::Target,
    ) -> Result<(), String> {
        let client = mcp::Client::start(ctx, target)?;
        *self = Self {
            client: Some(client),
            open: true,
            name,
            focus_search: true,
            ..Self::default()
        };
        style::clear_focus(ctx);
        ctx.request_repaint();
        Ok(())
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn connected(&self) -> bool {
        self.client.is_some()
    }
    pub fn disconnect(&mut self) {
        *self = Self::default();
    }
    pub fn reopen(&mut self) {
        self.open = true;
        self.focus_search = self.output.is_none() && self.waiting.is_none();
    }
    pub fn poll(&mut self) {
        if let Some(client) = &mut self.client {
            for event in client.poll() {
                self.event(event);
            }
        }
    }

    fn event(&mut self, event: mcp::Event) {
        match event {
            mcp::Event::Ready(server) => {
                self.server = server;
                self.ready = true;
                self.items = Default::default();
                self.review = None;
                self.select(None);
            }
            mcp::Event::Tools(items) => self.update(0, items.into_iter().map(Item::tool).collect()),
            mcp::Event::Prompts(items) => {
                self.update(1, items.into_iter().map(Item::tool).collect())
            }
            mcp::Event::Resources(items) => {
                self.update(2, items.into_iter().map(Item::resource).collect())
            }
            mcp::Event::Result(text) => self.finish(text, false),
            mcp::Event::Error(message) => self.finish(message, true),
            mcp::Event::Stopped(message) => {
                self.client = None;
                self.ready = false;
                self.review = None;
                self.finish(message, true);
            }
        }
    }

    fn finish(&mut self, text: String, failed: bool) {
        if let Some(name) = self.waiting.take() {
            self.output = Some(Output {
                name,
                text,
                failed,
                copied: None,
            });
        } else if failed {
            self.error = Some(text);
        }
    }

    fn update(&mut self, tab: usize, items: Vec<Item>) {
        if self.items[self.tab].is_empty() && !items.is_empty() && self.query.is_empty() {
            self.tab = tab;
        }
        let previous = std::mem::replace(&mut self.items[tab], items);
        if tab != self.tab {
            return;
        }
        if self.review.take().is_some() {
            self.error = Some(
                "The server changed its tools. Review the current tool before running it.".into(),
            );
        }
        if let Some(old) = self.selected.and_then(|n| previous.get(n))
            && let Some(n) = self.items[tab]
                .iter()
                .position(|item| item.key == old.key && item.schema == old.schema)
            && self.filtered().contains(&n)
        {
            self.selected = Some(n);
            return;
        }
        self.select(self.filtered().first().copied());
    }

    fn selected(&self) -> Option<&Item> {
        self.selected.and_then(|n| self.items[self.tab].get(n))
    }
    fn filtered(&self) -> Vec<usize> {
        let search = self.query.to_lowercase();
        let words: Vec<_> = search.split_whitespace().collect();
        self.items[self.tab]
            .iter()
            .enumerate()
            .filter_map(|(n, item)| {
                words
                    .iter()
                    .all(|part| item.searchable.contains(part))
                    .then_some(n)
            })
            .collect()
    }
    fn select(&mut self, n: Option<usize>) {
        self.selected = n;
        self.args = self
            .selected()
            .map_or_else(String::new, |item| template(&item.schema));
        self.review = None;
        self.schema = None;
        self.focus_args = false;
        self.reveal = true;
    }
    fn switch_tab(&mut self, tab: usize) {
        if tab != self.tab {
            self.tab = tab;
            self.query.clear();
            self.focus_search = true;
            self.compact_detail = false;
            self.select((!self.items[tab].is_empty()).then_some(0));
        }
    }

    fn prepare(&mut self) {
        let Some(item) = self.selected() else { return };
        let key = item.key.clone();
        let args = if self.tab == 2 {
            Value::Null
        } else {
            match parse_args(&self.args, &item.schema, self.tab == 1) {
                Ok(args) => args,
                Err(message) => {
                    self.error = Some(message);
                    return;
                }
            }
        };
        self.error = None;
        if self.tab == 0 {
            self.review = Some(Review {
                name: key,
                json: pretty(&args),
                args,
                armed_at: Instant::now() + Duration::from_millis(300),
            });
        } else {
            self.dispatch(&key, args);
        }
    }

    fn approve(&mut self) {
        let Some(approval) = self.review.take() else {
            return;
        };
        if self.tab == 0
            && self
                .selected()
                .is_some_and(|item| item.key == approval.name)
        {
            self.dispatch(&approval.name, approval.args);
        }
    }

    fn dispatch(&mut self, key: &str, args: Value) {
        let Some(client) = &self.client else {
            self.error = Some("The server is disconnected.".into());
            return;
        };
        let request = match self.tab {
            0 => client.call(key, args),
            1 => client.prompt(key, args),
            _ => client.read(key),
        };
        match request {
            Ok(()) => self.waiting = Some(key.to_owned()),
            Err(e) => self.error = Some(e),
        }
    }

    fn hide(&mut self) {
        self.open = false;
        self.review = None;
        self.focus_args = false;
    }

    pub fn show(&mut self, ctx: &Context) -> Option<String> {
        if !self.open {
            return None;
        }
        let p = palette();
        let area = ctx.content_rect().size();
        let inset = if area.x < 550. || area.y < 440. {
            12.
        } else {
            48.
        };
        let size = (area - Vec2::splat(inset)).clamp(vec2(220., 200.), vec2(850., 578.));
        let id = Id::new("mcp-browser");
        let mut attach = None;
        let response = Modal::new(id)
            .area(Modal::default_area(id).default_size(size + Vec2::splat(2.)))
            .frame(
                Frame::popup(&ctx.style())
                    .fill(p.quick_bg)
                    .inner_margin(0)
                    .stroke(Stroke::new(1.0_f32, p.input_edge))
                    .corner_radius(7),
            )
            .show(ctx, |ui| {
                ui.set_min_size(size);
                let r = Rect::from_min_size(ui.min_rect().min, size);
                let mut body = r;
                let top = take_top(&mut body, 42.);
                if !self.header(ui, top) {
                    return;
                }
                rule(ui, top.left_bottom(), top.right_bottom());
                if let Some(error) = self.error.as_deref() {
                    let banner = take_top(&mut body, 34.);
                    let mut bar = zone(ui, "error", banner.shrink2(vec2(10., 3.)));
                    let rect = bar.max_rect();
                    draw_line(
                        &bar,
                        rect.with_max_x(rect.right() - 28.),
                        &format!("{}  {}", i::ERROR, error),
                        FontId::proportional(13.),
                        p.red,
                    );
                    bar.interact(
                        rect.with_max_x(rect.right() - 30.),
                        id.with("error-text"),
                        Sense::hover(),
                    )
                    .on_hover_text(preview(error, 1024).0);
                    if bar
                        .with_layout(Layout::right_to_left(Align::Center), |ui| {
                            style::btn(ui, i::CLOSE, "Dismiss")
                        })
                        .inner
                    {
                        self.error = None;
                    }
                    rule(ui, banner.left_bottom(), banner.right_bottom());
                }
                if self.output.is_some() {
                    attach = self.result(ui, body);
                } else if self.review.is_some() {
                    self.confirmation(ui, body);
                } else if let Some(name) = self.waiting.as_deref() {
                    centered(ui, body, "Waiting for a response", name, true);
                } else if self.ready {
                    self.browser(ui, body);
                } else if self.connected() {
                    centered(ui, body, "Connecting to the MCP server", &self.name, true);
                } else {
                    centered(
                        ui,
                        body,
                        "Server disconnected",
                        self.error
                            .as_deref()
                            .unwrap_or("Start the server again to reconnect."),
                        false,
                    );
                }
            });
        if response.should_close() && self.review.take().is_none() {
            if self.compact_detail && self.output.is_none() && size.x < 620. {
                self.compact_detail = false;
                self.focus_search = true;
            } else {
                self.hide();
            }
        }
        if !self.open || attach.is_some() {
            style::clear_focus(ctx);
        }
        attach
    }

    fn header(&mut self, ui: &mut Ui, r: Rect) -> bool {
        let p = palette();
        let title_area = r.shrink2(vec2(12., 5.));
        let mut bar = zone(ui, "header", title_area);
        let mut disconnect = false;
        let mut close = false;
        let mut right = title_area.right();
        bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = style::btn(ui, i::CLOSE, "Close (Escape)");
            if self.connected() {
                disconnect = if r.width() > 560. {
                    secondary(ui, "Disconnect")
                        .on_hover_text("End this MCP session")
                        .clicked()
                } else {
                    style::btn(ui, DISCONNECT, "Disconnect")
                };
            }
            if self.ready && r.width() > 630. {
                ui.add_space(6.);
                ui.label(RichText::new("Connected").color(p.dim).size(12.))
                    .on_hover_text(&self.server);
                ui.label(RichText::new(i::CIRCLE_FILLED).color(p.green).size(11.));
            }
            right = ui.available_rect_before_wrap().right();
        });
        draw_line(
            &bar,
            title_area.with_max_x(title_area.left() + 20.),
            MCP,
            FontId::proportional(18.),
            p.quick_fg,
        );
        let title = if self.name.is_empty() {
            "MCP".to_owned()
        } else {
            format!("MCP   ·   {}", self.name)
        };
        draw_line(
            &bar,
            title_area
                .with_min_x(title_area.left() + 26.)
                .with_max_x(right - 8.),
            &title,
            semibold(14.),
            p.quick_fg,
        );
        if disconnect {
            self.disconnect();
        }
        if close {
            self.hide();
        }
        self.open
    }

    fn browser(&mut self, ui: &mut Ui, mut body: Rect) {
        let p = palette();
        let compact = body.width() < 620.;
        if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F)) {
            self.focus_search = true;
            self.compact_detail = false;
        }
        let tabs = take_top(&mut body, 34.);
        let mut x = tabs.left() + 12.;
        for (n, title) in TABS.iter().enumerate() {
            let active = n == self.tab;
            let name = if tabs.width() < 340. {
                title.to_string()
            } else {
                format!("{title}  {}", self.items[n].len())
            };
            let color = if active { p.quick_fg } else { p.dim };
            let galley = ui.painter().layout_no_wrap(
                name,
                if active {
                    semibold(13.)
                } else {
                    FontId::proportional(13.)
                },
                color,
            );
            let area = Rect::from_min_size(
                pos2(x, tabs.top()),
                vec2(galley.size().x + 8., tabs.height()),
            );
            let response = ui
                .interact(area, ui.id().with(("tab", n)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if response.clicked() {
                self.switch_tab(n);
            }
            if active || response.hovered() {
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        pos2(x + 2., tabs.bottom() - 2.),
                        vec2(area.width() - 4., 2.),
                    ),
                    0,
                    if active { p.focus } else { p.hover },
                );
            }
            ui.painter()
                .galley(area.center() - galley.size() * 0.5, galley, color);
            x = area.right() + 10.;
        }
        rule(ui, tabs.left_bottom(), tabs.right_bottom());
        if compact {
            if self.compact_detail && self.selected.is_some() {
                self.form(ui, body, true);
            } else {
                self.list(ui, body, true);
            }
        } else {
            self.compact_detail = false;
            let split = body.left() + (body.width() * 0.32_f32).clamp(222., 280.);
            self.list(ui, body.with_max_x(split), false);
            rule(ui, pos2(split, body.top()), pos2(split, body.bottom()));
            self.form(ui, body.with_min_x(split + 1.), false);
        }
    }

    fn list(&mut self, ui: &mut Ui, mut r: Rect, compact: bool) {
        let p = palette();
        let find = take_top(&mut r, 44.).shrink2(vec2(10., 8.));
        let search_id = ui.id().with("mcp-search");
        let focused = self.focus_search || ui.memory(|m| m.has_focus(search_id));
        let navigation = focused
            .then(|| {
                ui.input_mut(|input| {
                    [Key::ArrowDown, Key::ArrowUp, Key::Enter]
                        .into_iter()
                        .find(|key| input.consume_key(Modifiers::NONE, *key))
                })
            })
            .flatten();
        ui.painter().rect(
            find,
            4,
            p.input_bg,
            Stroke::new(1.0_f32, if focused { p.focus } else { p.input_edge }),
            StrokeKind::Inside,
        );
        draw_line(
            ui,
            find.with_min_x(find.left() + 8.),
            i::SEARCH,
            FontId::proportional(14.),
            p.dim,
        );
        let text_rect = find.shrink2(vec2(7., 3.)).with_min_x(find.left() + 28.);
        let mut filter = zone(ui, "filter", text_rect);
        let field = filter.add(
            TextEdit::singleline(&mut self.query)
                .id(search_id)
                .frame(false)
                .margin(0)
                .char_limit(180)
                .text_color(p.input_fg)
                .font(FontId::proportional(13.))
                .desired_width(f32::INFINITY)
                .hint_text(format!("Search {}", TABS[self.tab].to_lowercase())),
        );
        if std::mem::take(&mut self.focus_search) {
            field.request_focus();
        }
        let results = self.filtered();
        if field.changed() && !self.selected.is_some_and(|n| results.contains(&n)) {
            self.select(results.first().copied());
        }
        if results.is_empty() {
            let text = if self.query.is_empty() {
                format!("No {} available", TABS[self.tab].to_lowercase())
            } else {
                "No matches".into()
            };
            draw_line(
                ui,
                r.shrink2(vec2(16., 0.)).with_max_y(r.top() + 32.),
                &text,
                FontId::proportional(13.),
                p.dim,
            );
            return;
        }
        if let Some(key) = navigation {
            if key == Key::Enter {
                self.compact_detail = compact;
                self.focus_args = self.tab != 2;
            } else {
                let delta = if key == Key::ArrowDown { 1 } else { -1 };
                let current = results
                    .iter()
                    .position(|&n| Some(n) == self.selected)
                    .unwrap_or_default();
                let next = (current as isize + delta).rem_euclid(results.len() as isize) as usize;
                self.select(Some(results[next]));
                field.request_focus();
            }
        }
        let mut list = zone(ui, "items", r.shrink2(vec2(5., 4.)));
        list.spacing_mut().item_spacing = Vec2::ZERO;
        let row_height = 43.;
        let mut scroll = ScrollArea::vertical()
            .id_salt(("items", self.tab))
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reveal) {
            let at = results
                .iter()
                .position(|&n| Some(n) == self.selected)
                .unwrap_or_default();
            scroll = scroll
                .vertical_scroll_offset((at as f32 * row_height - r.height() * 0.4_f32).max(0.));
        }
        scroll.show_rows(&mut list, row_height, results.len(), |ui, range| {
            for &n in &results[range] {
                let (row, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                let active = self.selected == Some(n);
                let item = &self.items[self.tab][n];
                if active || response.hovered() {
                    ui.painter().rect_filled(
                        row.shrink2(vec2(0., 1.)),
                        4,
                        if active { p.quick_selected } else { p.hover },
                    );
                }
                let color = if active {
                    p.quick_selected_fg
                } else {
                    p.quick_fg
                };
                let main = row.shrink2(vec2(9., 3.)).with_max_y(row.top() + 22.);
                draw_line(
                    ui,
                    main.with_max_x(main.left() + 18.),
                    ICONS[self.tab],
                    FontId::proportional(15.),
                    color,
                );
                draw_line(
                    ui,
                    main.with_min_x(main.left() + 24.),
                    &item.name,
                    semibold(13.),
                    color,
                );
                let detail = if self.tab == 2 {
                    &item.key
                } else if item.description.is_empty() {
                    if self.tab == 0 { "Tool" } else { "Prompt" }
                } else {
                    &item.description
                };
                let detail_r = main.translate(vec2(0., 17.)).with_min_x(main.left() + 24.);
                draw_line(
                    ui,
                    detail_r,
                    detail,
                    FontId::proportional(12.),
                    if active { color } else { p.dim },
                );
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    if !active {
                        self.select(Some(n));
                        self.reveal = false;
                    }
                    self.compact_detail = compact;
                    self.focus_args = self.tab != 2;
                    ui.ctx().request_repaint();
                }
            }
        });
    }

    fn form(&mut self, ui: &mut Ui, mut body: Rect, compact: bool) {
        let Some(n) = self.selected else {
            centered(
                ui,
                body,
                "Select an item",
                "Choose a tool, prompt or resource to view its details.",
                false,
            );
            return;
        };
        let p = palette();
        let item = &self.items[self.tab][n];
        let mut footer = footer(ui, &mut body, "form-footer");
        let mut start = false;
        footer.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = ["Review Tool Call", "Get Prompt", "Read Resource"][self.tab];
            start = primary(ui, label, true).clicked();
            if compact && secondary(ui, "Back").clicked() {
                self.compact_detail = false;
                self.focus_search = true;
            }
        });
        let mut detail = zone(ui, "detail", body.shrink2(vec2(16., 10.)));
        let id = ("form", self.tab, n);
        ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(&mut detail, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                ui.label(
                    RichText::new(&item.name)
                        .font(semibold(16.))
                        .color(p.quick_fg),
                );
                if !item.description.is_empty() {
                    ui.add(Label::new(RichText::new(&item.description).color(p.quick_fg)).wrap());
                }
                ui.add_space(4.);
                if self.tab == 2 {
                    ui.label(RichText::new("Resource URI").font(semibold(13.)));
                    text_block(ui, &item.key, false);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Arguments").font(semibold(13.)));
                    ui.label(RichText::new("JSON").size(12.).color(p.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.link("Format").clicked() {
                            match serde_json::from_str::<Value>(&self.args) {
                                Ok(value) => {
                                    self.args = pretty(&value);
                                    self.error = None;
                                }
                                Err(e) => {
                                    self.error = Some(format!(
                                        "Invalid JSON at line {}, column {}.",
                                        e.line(),
                                        e.column()
                                    ))
                                }
                            }
                        }
                    });
                });
                let id = ui.id().with(("arguments", self.tab, n));
                let focused = ui.memory(|m| m.has_focus(id));
                let field = Frame::new()
                    .fill(p.bg)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if focused { p.focus } else { p.input_edge },
                    ))
                    .inner_margin(8)
                    .corner_radius(4)
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut self.args)
                                .code_editor()
                                .id(id)
                                .frame(false)
                                .char_limit(MAX_INPUT)
                                .desired_rows(6)
                                .desired_width(f32::INFINITY)
                                .font(FontId::monospace(13.))
                                .layouter(&mut |ui, buf, width| {
                                    let mut job = json_layout(buf.as_str());
                                    job.wrap.max_width = width;
                                    ui.painter().layout_job(job)
                                }),
                        )
                    })
                    .inner;
                if std::mem::take(&mut self.focus_args) {
                    field.request_focus();
                }
                if field.changed() {
                    self.error = None;
                }
                let fold = if self.schema.is_some() {
                    i::CHEVRON_DOWN
                } else {
                    i::CHEVRON_RIGHT
                };
                if ui
                    .add(Button::new(format!("{fold}  Input Schema")).frame(false))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    self.schema = if self.schema.is_some() {
                        None
                    } else {
                        Some(pretty(&item.schema))
                    };
                }
                if let Some(schema) = &self.schema {
                    text_block(ui, preview(schema, MAX_PREVIEW).0, true);
                    if schema.len() > MAX_PREVIEW {
                        ui.label("Showing the first 64 KiB of the schema.");
                    }
                }
            });
        if start {
            self.prepare();
            style::clear_focus(ui.ctx());
        }
    }

    fn confirmation(&mut self, ui: &mut Ui, mut body: Rect) {
        let p = palette();
        let review = self.review.as_ref().unwrap();
        let mut footer = footer(ui, &mut body, "review-footer");
        let mut approve = false;
        let mut cancel = false;
        let armed = Instant::now() >= review.armed_at;
        if !armed {
            ui.ctx()
                .request_repaint_after(review.armed_at.saturating_duration_since(Instant::now()));
        }
        footer.with_layout(Layout::right_to_left(Align::Center), |ui| {
            cancel = secondary(ui, "Cancel").clicked();
            approve = primary(ui, "Run Once", armed).clicked();
        });
        let mut details = zone(ui, "review", body.shrink2(vec2(18., 12.)));
        ScrollArea::vertical()
            .id_salt("review")
            .auto_shrink([false,false])
            .show(&mut details, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                ui.label(RichText::new(format!("{}  Review Tool Call", i::SHIELD)).font(semibold(16.)).color(p.quick_fg));
                ui.label("The server may read or change files and contact other services. Check the tool and arguments before running it.");
                ui.add_space(4.);
                ui.label(RichText::new("Server").font(semibold(13.)));
                ui.add(Label::new(&self.name).wrap());
                ui.label(RichText::new("Tool").font(semibold(13.)));
                ui.add(Label::new(RichText::new(&review.name).monospace()).wrap());
                ui.label(RichText::new("Arguments").font(semibold(13.)));
                text_block(ui, &review.json, true);
            });
        if cancel {
            self.review = None;
        } else if approve && armed {
            self.approve();
        }
    }

    fn result(&mut self, ui: &mut Ui, mut body: Rect) -> Option<String> {
        let p = palette();
        let result = self.output.as_mut().unwrap();
        let mut footer = footer(ui, &mut body, "result-footer");
        let mut attach = false;
        let mut back = false;
        footer.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !result.failed {
                attach = primary(ui, "Attach to Chat", !result.text.is_empty())
                    .on_hover_text("Add the full text to the chat draft")
                    .clicked();
            }
            let copied = result.copied.is_some_and(|until| Instant::now() < until);
            let copy_label = if copied { "Copied" } else { "Copy" };
            let copy = if ui.available_width() > 163. {
                secondary(ui, copy_label).clicked()
            } else {
                style::btn(ui, if copied { i::CHECK } else { COPY }, "Copy full text")
            };
            if copy {
                ui.ctx().copy_text(result.text.clone());
                result.copied = Some(Instant::now() + Duration::from_secs(2));
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
            back = if ui.available_width() > 75. {
                secondary(ui, "Back").clicked()
            } else {
                style::btn(ui, i::ARROW_LEFT, "Back")
            };
        });
        let mut output = zone(ui, "result", body.shrink2(vec2(16., 12.)));
        ScrollArea::vertical()
            .id_salt("output")
            .auto_shrink([false, false])
            .show(&mut output, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                let (icon, label, color) = if result.failed {
                    (i::ERROR, "Request failed", p.red)
                } else {
                    (i::PASS, "Result", p.green)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon).color(color).size(16.));
                    ui.label(RichText::new(label).font(semibold(15.)).color(p.quick_fg));
                    ui.add(Label::new(RichText::new(&result.name).color(p.dim)).truncate());
                });
                let (text, cut) = preview(&result.text, MAX_PREVIEW);
                if cut {
                    ui.label("Showing the first 64 KiB. Copy and Attach include the full result.");
                }
                text_block(
                    ui,
                    if text.is_empty() {
                        "No text returned."
                    } else {
                        text
                    },
                    false,
                );
            });
        if attach {
            self.hide();
            return self.output.take().map(|result| result.text);
        }
        if back {
            self.output = None;
        }
        None
    }
}

fn pretty(value: &Value) -> String {
    // Keep deeply nested, server-provided schemas from expanding without a
    // bound during indentation. Compact JSON still preserves every value.
    let mut buffer = vec![0; MAX_INPUT];
    let mut remaining = buffer.as_mut_slice();
    if serde_json::to_writer_pretty(&mut remaining, value).is_err() {
        return value.to_string();
    }
    let used = MAX_INPUT - remaining.len();
    buffer.truncate(used);
    String::from_utf8(buffer).expect("serde_json produces valid UTF-8")
}
fn template(schema: &Value) -> String {
    let mut args = json!({});
    if let Some(required) = schema["required"].as_array() {
        for name in required.iter().filter_map(Value::as_str).take(100) {
            args[name] = match schema["properties"][name]["type"].as_str() {
                Some("string") => json!(""),
                Some("array") => json!([]),
                Some("object") => json!({}),
                _ => Value::Null,
            };
        }
    }
    let text = pretty(&args);
    if text.len() > MAX_INPUT {
        "{}".into()
    } else {
        text
    }
}
fn parse_args(input: &str, schema: &Value, prompt: bool) -> Result<Value, String> {
    if input.len() > MAX_INPUT {
        return Err("Arguments exceed 64 KiB.".into());
    }
    let args: Value = serde_json::from_str(input)
        .map_err(|e| format!("Invalid JSON at line {}, column {}.", e.line(), e.column()))?;
    let fields = args.as_object().ok_or("Arguments must be a JSON object.")?;
    if prompt && !fields.values().all(Value::is_string) {
        return Err("Prompt arguments must be strings.".into());
    }
    if let Some(required) = schema["required"].as_array() {
        for name in required.iter().filter_map(Value::as_str) {
            if !fields.contains_key(name) {
                return Err(format!("Missing required argument “{name}”."));
            }
        }
    }
    for (name, value) in fields {
        let Some(kind) = schema["properties"][name]["type"].as_str() else {
            continue;
        };
        let valid = match kind {
            "string" => value.is_string(),
            "object" => value.is_object(),
            "boolean" => value.is_boolean(),
            "array" => value.is_array(),
            "number" => value.is_number(),
            "integer" => {
                value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|v| v.fract() == 0.)
            }
            "null" => value.is_null(),
            _ => true,
        };
        if !valid {
            return Err(format!("Argument “{name}” must have type {kind}."));
        }
    }
    Ok(args)
}

fn preview(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    (&text[..text.floor_char_boundary(max)], true)
}

fn zone(ui: &mut Ui, key: &str, r: Rect) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(key)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child
}
fn take_top(r: &mut Rect, height: f32) -> Rect {
    let top = r.with_max_y(r.top() + height);
    r.min.y = top.bottom();
    top
}
fn rule(ui: &Ui, a: Pos2, b: Pos2) {
    ui.painter()
        .line_segment([a, b], Stroke::new(1.0_f32, palette().surface_edge));
}
fn footer(ui: &mut Ui, body: &mut Rect, key: &str) -> Ui {
    let r = body.with_min_y(body.bottom() - 48.);
    body.max.y = r.top();
    rule(ui, r.left_top(), r.right_top());
    zone(ui, key, r.shrink2(vec2(12., 7.)))
}
fn draw_line(ui: &Ui, r: Rect, text: &str, font: FontId, color: Color32) {
    if !r.is_positive() {
        return;
    }
    let s = preview(text.lines().next().unwrap_or_default(), 512).0;
    let mut job = text::LayoutJob::simple_singleline(s.into(), font, color);
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter_at(r).galley(
        pos2(r.left(), r.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}
fn primary(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    button(ui, label, enabled, true)
}
fn secondary(ui: &mut Ui, label: &str) -> Response {
    button(ui, label, true, false)
}
fn button(ui: &mut Ui, label: &str, enabled: bool, primary: bool) -> Response {
    let p = palette();
    let (fg, bg, hover, stroke, width) = if primary {
        (p.button_fg, p.blue, p.button_hover, Stroke::NONE, 94.)
    } else {
        (
            p.quick_fg,
            p.input_bg,
            p.hover,
            Stroke::new(1.0_f32, p.input_edge),
            64.,
        )
    };
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = bg;
        widgets.hovered.weak_bg_fill = hover;
        widgets.active.weak_bg_fill = hover;
        ui.add_enabled(
            enabled,
            Button::new(RichText::new(label).color(fg))
                .min_size(vec2(width, 26.))
                .stroke(stroke)
                .corner_radius(4),
        )
        .on_hover_cursor(CursorIcon::PointingHand)
    })
    .inner
}
// Use the active syntax palette for editing, schema previews and approval.
fn json_layout(source: &str) -> text::LayoutJob {
    static TOKENS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""(?:[^"\\]|\\.)*"|-?\b[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?\b|\b(?:true|false|null)\b"#).unwrap()
    });
    let theme = crate::theme::current();
    let code = &theme.code;
    let mut job = text::LayoutJob::default();
    let font = FontId::monospace(13.);
    let mut from = 0;
    for token in TOKENS.find_iter(source) {
        if from < token.start() {
            job.append(
                &source[from..token.start()],
                0.,
                TextFormat::simple(font.clone(), theme.colors.editor_fg),
            );
        }
        let color = match token.as_str().as_bytes()[0] {
            b'"' if source[token.end()..].trim_start().starts_with(':') => code.property,
            b'"' => code.string,
            b'-' | b'0'..=b'9' => code.number,
            _ => code.literal,
        };
        job.append(token.as_str(), 0., TextFormat::simple(font.clone(), color));
        from = token.end();
    }
    if from < source.len() || source.is_empty() {
        job.append(
            &source[from..],
            0.,
            TextFormat::simple(font, theme.colors.editor_fg),
        );
    }
    job.wrap.break_anywhere = true;
    job
}
fn text_block(ui: &mut Ui, text: &str, syntax: bool) {
    let p = palette();
    Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0_f32, p.surface_edge))
        .corner_radius(4)
        .inner_margin(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let label = if syntax {
                Label::new(json_layout(text))
            } else {
                Label::new(
                    RichText::new(text)
                        .font(FontId::monospace(13.))
                        .color(p.editor_fg),
                )
            };
            ui.add(label.selectable(true).wrap());
        });
}
fn centered(ui: &mut Ui, r: Rect, title: &str, subtitle: &str, busy: bool) {
    let p = palette();
    let mut inner = zone(ui, "empty", r.shrink2(vec2(14., 6.)));
    inner.add_space((r.height() * 0.5 - 48.).max(0.));
    inner.vertical_centered(|ui| {
        if busy {
            ui.add(Spinner::new().size(18.).color(p.link));
        } else {
            ui.label(RichText::new(MCP).size(22.).color(p.dim));
        }
        ui.add_space(5.);
        ui.label(RichText::new(title).font(semibold(14.)).color(p.quick_fg));
        ui.add(Label::new(RichText::new(subtitle).color(p.dim)).truncate());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tools() -> Vec<mcp::Tool> {
        vec![
            mcp::Tool {
                name: "list_directory".into(),
                description: "List entries".into(),
                schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
            },
            mcp::Tool {
                name: "search_logs".into(),
                description: "Search local logs".into(),
                schema: json!({"type":"object"}),
            },
        ]
    }
    fn fixture() -> Panel {
        let mut panel = Panel {
            open: true,
            focus_search: true,
            name: "Fixture".into(),
            ..Panel::default()
        };
        panel.event(mcp::Event::Ready("server".into()));
        panel.event(mcp::Event::Tools(tools()));
        panel.event(mcp::Event::Resources(vec![mcp::Resource {
            name: "Notes".into(),
            description: "Test".into(),
            uri: "file:///example".into(),
        }]));
        panel
    }

    #[test]
    fn typed_arguments_preserve_unicode_and_reject_invalid_values() {
        let schema = json!({"properties":{"name":{"type":"string"},"count":{"type":"integer"}},"required":["name","count"]});
        let expected = json!({"name":"a\"λ🌙","count":1});
        assert_eq!(
            parse_args(&pretty(&expected), &schema, false).unwrap(),
            expected
        );
        assert!(parse_args(&pretty(&expected), &schema, true).is_err());
        assert!(parse_args("[]", &schema, false).is_err());
        assert!(parse_args("{}", &schema, false).is_err());
        assert!(parse_args(&template(&schema), &schema, false).is_err());
        assert!(parse_args("not-json", &schema, false).is_err());
        assert_eq!(json_layout(&pretty(&expected)).text, pretty(&expected));
        assert_eq!(preview("aλb", 2), ("a", true));
    }

    #[test]
    fn approval_is_scoped_to_the_current_tool_and_exact_arguments() {
        let mut panel = fixture();
        panel.args = "[]".into();
        panel.prepare();
        assert!(panel.error.is_some() && panel.review.is_none());
        panel.args = r#"{"path":"src"}"#.into();
        panel.prepare();
        assert_eq!(panel.review.as_ref().unwrap().args, json!({"path":"src"}));
        assert!(panel.waiting.is_none());
        panel.event(mcp::Event::Tools(tools()));
        assert!(panel.review.is_none() && panel.error.is_some());
        assert_eq!(panel.args, r#"{"path":"src"}"#);
        panel.prepare();
        panel.hide();
        panel.reopen();
        assert!(panel.review.is_none() && panel.waiting.is_none());
        panel.switch_tab(2);
        panel.query = "EXAMPLE notes".into();
        assert_eq!(panel.filtered(), vec![0]);
        panel.query = "missing".into();
        assert!(panel.filtered().is_empty());
    }

    struct Preview {
        ctx: Context,
        panel: Panel,
        size: Vec2,
        labels: Vec<(String, Pos2)>,
    }
    impl Preview {
        fn new(width: f32, height: f32) -> Self {
            let ctx = Context::default();
            style::chrome(&ctx);
            let mut view = Self {
                ctx,
                panel: fixture(),
                size: vec2(width, height),
                labels: Vec::new(),
            };
            view.redraw();
            view
        }
        fn redraw(&mut self) {
            for _ in 0..3 {
                assert!(self.frame(vec![]).is_none());
            }
        }
        fn frame(&mut self, events: Vec<Event>) -> Option<String> {
            let mut attached = None;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let output = self.ctx.run(input, |ctx| {
                if let Some(text) = self.panel.show(ctx) {
                    attached = Some(text);
                }
            });
            self.labels.clear();
            for s in output.shapes {
                if let Shape::Text(label) = s.shape {
                    let center = label.pos + label.galley.size() * 0.5;
                    if s.clip_rect.contains(center) {
                        self.labels.push((label.galley.text().to_owned(), center));
                    }
                }
            }
            attached
        }
        fn click(&mut self, text: &str) -> Option<String> {
            let pos = self
                .labels
                .iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("Missing {text} in {:?}", self.labels))
                .1;
            let pointer = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos), pointer(true)]);
            self.frame(vec![pointer(false)])
        }
    }

    #[test]
    fn modal_review_requires_confirmation_and_escape_cancels() {
        let mut view = Preview::new(1060., 708.);
        assert!(view.click("Review Tool Call").is_none());
        assert!(view.panel.review.is_some());
        assert!(view.panel.waiting.is_none());
        view.redraw();
        let key = Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(view.frame(vec![key]).is_none());
        assert!(view.panel.is_open());
        assert!(view.panel.review.is_none());
        assert!(view.panel.waiting.is_none());
    }

    #[test]
    fn keyboard_navigation_never_invokes_an_item() {
        let mut view = Preview::new(390., 520.);
        let key = |key| Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        view.frame(vec![key(Key::ArrowDown)]);
        assert_eq!(view.panel.selected, Some(1));
        view.frame(vec![key(Key::Enter)]);
        view.redraw();
        assert!(view.panel.compact_detail);
        assert!(view.panel.review.is_none() && view.panel.waiting.is_none());
    }

    #[test]
    fn compact_search_and_manual_attach_only() {
        let mut view = Preview::new(390., 520.);
        view.frame(vec![Event::Text("logs".into())]);
        view.redraw();
        assert_eq!(view.panel.selected, Some(1));
        assert!(view.click("search_logs").is_none());
        view.redraw();
        assert!(view.panel.compact_detail);
        assert!(view.labels.iter().any(|(s, _)| s == "Review Tool Call"));
        view.panel.waiting = Some("search_logs".into());
        view.panel
            .event(mcp::Event::Result("Inert server output\n🌙".into()));
        view.redraw();
        assert!(view.click("Copy").is_none());
        view.redraw();
        assert_eq!(
            view.click("Attach to Chat").as_deref(),
            Some("Inert server output\n🌙")
        );
        assert!(!view.panel.is_open());
        assert!(view.frame(vec![]).is_none());
    }

    #[test]
    fn failed_results_have_no_attach_action() {
        let mut view = Preview::new(760., 500.);
        view.panel.waiting = Some("list_directory".into());
        view.panel.event(mcp::Event::Error("Not allowed".into()));
        view.redraw();
        assert!(
            view.labels
                .iter()
                .any(|(label, _)| label == "Request failed")
        );
        assert!(
            view.labels
                .iter()
                .all(|(label, _)| label != "Attach to Chat")
        );
        view.click("Back");
        assert!(view.panel.output.is_none());
    }
}
