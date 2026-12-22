//! Native Extensions view. Filtering local packages runs immediately.
//! The search field dispatches complete queries only after a short pause.
use super::*;
use egui::Frame;
use extensions::{Decision, Tab};
use icons as i;
use marketplace::{Listing, Query, Scope, Sort};
use packages::Package;
#[path = "extension_details.rs"]
mod details;
#[path = "extension_markdown.rs"]
mod markdown;
use markdown::render_readme;
#[cfg(test)]
#[path = "extension_ui_tests.rs"]
mod tests;

const DOWNLOAD: &str = "\u{eac2}";
const STAR: &str = "\u{eb59}";
const VERIFIED: &str = "\u{ebe9}";
const FILTERED: &str = "\u{ebce}";
const COPY: &str = "\u{ebcc}";
const ROW: f32 = 72.;

#[derive(Clone, Copy)]
enum Item<'a> {
    Local(&'a Package),
    Remote(&'a Listing),
}
impl Item<'_> {
    fn id(&self) -> &str {
        match self {
            Self::Local(p) => &p.id,
            Self::Remote(p) => &p.id,
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Local(p) => &p.name,
            Self::Remote(p) => &p.name,
        }
    }
    fn publisher(&self) -> &str {
        match self {
            Self::Local(p) => &p.publisher,
            Self::Remote(p) => &p.publisher,
        }
    }
    fn description(&self) -> &str {
        match self {
            Self::Local(p) => &p.description,
            Self::Remote(p) => &p.description,
        }
    }
    fn version(&self) -> &str {
        match self {
            Self::Local(p) => &p.version,
            Self::Remote(p) => &p.version,
        }
    }
    fn remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }
    fn verified(&self) -> bool {
        matches!(self,Self::Remote(r) if r.verified)
    }
    fn select(&self) -> Event {
        Event::Select(self.id().to_owned(), self.remote())
    }
}
enum Event {
    Select(String, bool),
    Install(Box<Listing>),
    Review(String, Vec<String>),
    Dependencies(String),
    Enable(Box<Package>),
    Disable(Box<Package>),
    Remove(Box<Package>),
    More,
    Command(String),
    Browse(Query),
    Trust,
    Workbench,
    Vsix,
}
fn primary(ui: &mut Ui, label: &str) -> bool {
    action_button(ui, label, true).clicked()
}
fn secondary(ui: &mut Ui, label: &str) -> bool {
    action_button(ui, label, false).clicked()
}

fn icon(ui: &Ui, cache: &mut HashMap<String, TextureHandle>, p: &Item<'_>, r: Rect) {
    let key = match p {
        Item::Remote(p) => format!("market/{}", p.id),
        Item::Local(p) => p.id.clone(),
    };
    if let Item::Local(pkg) = p
        && let Some(data) = &pkg.icon
        && !cache.contains_key(&key)
        && let Some(image) = crate::art::decode(data, 128)
    {
        cache.insert(
            key.clone(),
            ui.ctx()
                .load_texture(key.clone(), image, TextureOptions::LINEAR),
        );
    }
    if let Some(texture) = cache.get(&key) {
        crate::art::paint(ui.painter(), texture, r);
    } else {
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            i::EXTENSIONS,
            FontId::proportional(r.width() * 0.76),
            colors().dim,
        );
    }
}
pub(crate) fn truncate(
    p: &Painter,
    pos: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    right: f32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.replace(['\r', '\n', '\t'], " "),
        font,
        color,
    );
    job.wrap.max_width = (right - pos.x).max(5.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    p.galley(pos, p.layout_job(job), color);
}
fn downloads(value: u64) -> String {
    for (threshold, unit) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if value >= threshold {
            let n = value as f64 / threshold as f64;
            let number = if n >= 10. {
                format!("{n:.0}")
            } else {
                format!("{n:.1}")
            };
            return format!("{}{unit}", number.trim_end_matches(".0"));
        }
    }
    value.to_string()
}
fn query_for(id: &str) -> Query {
    Query {
        exact: Some(id.to_owned()),
        ..Default::default()
    }
}
fn menu_item(
    ui: &mut Ui,
    label: &str,
    action: impl FnOnce() -> Event,
    pending: &mut Option<Event>,
) {
    if ui.button(label).clicked() {
        *pending = Some(action());
        ui.close();
    }
}
fn row_actions(
    ui: &mut Ui,
    p: Item<'_>,
    local: Option<&Package>,
    busy: bool,
    event: &mut Option<Event>,
) {
    ui.set_min_width(188.);
    menu_item(ui, "Open Details", || p.select(), event);
    ui.separator();
    ui.add_enabled_ui(!busy, |ui| {
        if let Some(pkg) = local {
            if pkg.paused {
                menu_item(
                    ui,
                    "Review Dependencies",
                    || Event::Dependencies(pkg.id.clone()),
                    event,
                );
            }
            if crate::cli::profile().disabled(&pkg.id) {
                ui.weak("Disabled by the command line");
            } else if pkg.enabled || pkg.paused {
                menu_item(
                    ui,
                    "Disable",
                    || Event::Disable(Box::new(pkg.clone())),
                    event,
                );
            } else {
                menu_item(
                    ui,
                    "Enable…",
                    || Event::Enable(Box::new(pkg.clone())),
                    event,
                );
            }
            if pkg.owned {
                menu_item(
                    ui,
                    "Uninstall…",
                    || Event::Remove(Box::new(pkg.clone())),
                    event,
                );
            }
        }
        if let Item::Remote(item) = p
            && local.is_none_or(|installed| !installed.owned || installed.version != item.version)
        {
            let label = if local.is_some_and(|pkg| pkg.owned) {
                "Update…"
            } else {
                "Install in Oxide"
            };
            menu_item(ui, label, || Event::Install(Box::new(item.clone())), event);
        } else if !p.remote() {
            menu_item(
                ui,
                "Find on Open VSX",
                || Event::Browse(query_for(p.id())),
                event,
            );
        }
    });
    ui.separator();
    if ui.button("Copy Extension ID").clicked() {
        ui.ctx().copy_text(p.id().into());
        ui.close();
    }
    if let Item::Remote(item) = p
        && ui.button("Copy Extension Link").clicked()
    {
        ui.ctx().copy_text(item.public_link());
        ui.close();
    }
}

fn row(
    ui: &mut Ui,
    cache: &mut HashMap<String, TextureHandle>,
    p: Item<'_>,
    active: bool,
    existing: Option<&Package>,
    busy: bool,
) -> Option<Event> {
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    if !ui.is_rect_visible(outer) {
        return None;
    }
    let c = colors();
    let paint = ui.painter_at(outer);
    let r = outer.shrink2(vec2(5., 0.));
    let local = match p {
        Item::Local(pkg) => Some(pkg),
        Item::Remote(_) => existing,
    };
    let label = match p {
        Item::Local(pkg) if crate::cli::profile().disabled(&pkg.id) => i::SETTINGS_GEAR,
        Item::Local(pkg) if pkg.paused => "Review",
        Item::Local(pkg) if !pkg.enabled => "Enable",
        Item::Local(_) => i::SETTINGS_GEAR,
        Item::Remote(item) if local.is_some_and(|p| p.version == item.version) => i::SETTINGS_GEAR,
        Item::Remote(_) if local.is_some_and(|p| p.owned) => "Update",
        Item::Remote(_) => "Install",
    };
    let gear = label == i::SETTINGS_GEAR;
    let width = if gear {
        23.
    } else if label == "Install" {
        49.
    } else {
        55.
    };
    let right = r.right() - 6.;
    let btn_rect = Rect::from_min_size(pos2(right - width, r.top() + 47.), vec2(width, 20.));
    let action = ui.interact(btn_rect, resp.id.with("action"), Sense::click());
    let (row_hover, row_press) = button_motion(ui, &resp);
    let (hover, press) = button_motion(ui, &action);
    let keep = if active {
        c.list_selected
    } else {
        c.hover.gamma_multiply(row_hover.max(hover))
    };
    paint.rect_filled(r, 5, keep);
    if row_press > 0. {
        paint.rect_filled(r, 5, c.strong.gamma_multiply(row_press * 0.045));
    }
    let img = Rect::from_center_size(r.left_center() + vec2(29., 0.), Vec2::splat(36.));
    icon(ui, cache, &p, img);
    let x = img.right() + 16.;
    let top = r.top();
    let mut title_end = right;
    if let Item::Remote(item) = p
        && right - x > 160.
    {
        let mut stats = vec![];
        if let Some(score) = item.rating
            && right - x > 210.
        {
            stats.push((STAR, format!("{score:.1}")));
        }
        stats.push((DOWNLOAD, downloads(item.downloads)));
        for (glyph, value) in stats {
            let galley = paint.layout_no_wrap(value, FontId::proportional(11.), c.dim);
            title_end -= galley.size().x;
            paint.galley(pos2(title_end, top + 8.), galley, c.dim);
            paint.text(
                pos2(title_end - 8., top + 15.),
                Align2::CENTER_CENTER,
                glyph,
                FontId::proportional(12.),
                c.dim,
            );
            title_end -= 22.;
        }
    }
    let disabled = matches!(p,Item::Local(pkg) if !pkg.enabled);
    let title = if matches!(p,Item::Remote(item) if item.deprecated) {
        c.orange
    } else if disabled {
        c.text
    } else {
        c.strong
    };
    truncate(
        &paint,
        pos2(x, top + 6.),
        p.name(),
        semibold(13.),
        title,
        title_end,
    );
    truncate(
        &paint,
        pos2(x, top + 26.),
        p.description(),
        FontId::proportional(13.),
        if active { c.text } else { c.dim },
        right,
    );
    let publisher = if p.verified() {
        paint.text(
            pos2(x + 6., top + 57.),
            Align2::CENTER_CENTER,
            VERIFIED,
            FontId::proportional(13.),
            c.link,
        );
        x + 16.
    } else {
        x
    };
    truncate(
        &paint,
        pos2(publisher, top + 50.),
        p.publisher(),
        semibold(11.),
        c.dim,
        btn_rect.left() - 7.,
    );
    let fill = if gear {
        c.active.gamma_multiply(hover)
    } else {
        c.blue.lerp_to_gamma(c.button_hover, hover)
    };
    let visual = btn_rect.shrink2(vec2(0.9 * press, 0.5 * press));
    paint.rect_filled(
        visual,
        4,
        fill.lerp_to_gamma(c.bg, press * 0.08)
            .gamma_multiply(if busy { 0.6 } else { 1. }),
    );
    paint.text(
        visual.center() + vec2(0., 0.6 * press),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(if gear { 16. } else { 12. }),
        if gear { c.text } else { c.button_fg },
    );
    if action.has_focus() {
        paint.rect_stroke(
            btn_rect.expand(1.),
            4,
            Stroke::new(1f32, c.focus),
            StrokeKind::Inside,
        );
    }
    action.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            !busy,
            if gear { "Manage" } else { label },
        )
    });
    let mut event = None;
    if gear {
        egui::Popup::menu(&action)
            .width(206.)
            .show(|ui| row_actions(ui, p, local, busy, &mut event));
    } else if action.clicked() && !busy {
        event = Some(match p {
            Item::Remote(item) => Event::Install(Box::new(item.clone())),
            Item::Local(pkg) if pkg.paused => Event::Dependencies(pkg.id.clone()),
            Item::Local(pkg) => Event::Enable(Box::new(pkg.clone())),
        });
    }
    resp.context_menu(|ui| row_actions(ui, p, local, busy, &mut event));
    if resp.clicked() && !action.contains_pointer() {
        event = Some(p.select());
    }
    action
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if gear { "Manage Extension" } else { label });
    resp.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.set_max_width(315.);
            ui.label(RichText::new(p.name()).font(semibold(14.)));
            ui.weak(format!("{}    v{}", p.id(), p.version()));
            ui.label(p.description());
            if let Item::Remote(item) = p {
                if item.verified {
                    ui.label(format!("{VERIFIED} Verified publisher on Open VSX"));
                }
                ui.weak(format!(
                    "{} downloads    ·    {} reviews",
                    item.downloads, item.reviews
                ));
            } else if let Some(pkg) = local {
                ui.weak(if pkg.enabled {
                    "Enabled in Oxide"
                } else if pkg.paused {
                    "Waiting for required extensions"
                } else if crate::cli::profile().disabled(&pkg.id) {
                    "Disabled by the command line"
                } else {
                    "Disabled in Oxide"
                });
            }
        });
    event
}

fn filter_menu(ui: &mut Ui, query: &Query) -> Option<Event> {
    let mut event = None;
    ui.set_min_width(196.);
    for &(scope, title, _) in Scope::OPTIONS {
        if ui.selectable_label(query.scope == scope, title).clicked() {
            let q = Query {
                scope,
                term: query.term.clone(),
                category: query.category,
                ..Default::default()
            };
            event = Some(Event::Browse(q));
            ui.close();
        }
    }
    ui.separator();
    ui.menu_button("Category", |ui| {
        ui.set_min_width(186.);
        if ui
            .selectable_label(query.category.is_none(), "All Categories")
            .clicked()
        {
            event = Some(Event::Browse(Query {
                category: None,
                error: None,
                ..query.clone()
            }));
            ui.close();
        }
        ui.separator();
        ScrollArea::vertical().max_height(435.).show(ui, |ui| {
            for &category in marketplace::CATEGORIES {
                if ui
                    .selectable_label(query.category == Some(category), category)
                    .clicked()
                {
                    let q = Query {
                        category: Some(category),
                        exact: None,
                        error: None,
                        ..query.clone()
                    };
                    event = Some(Event::Browse(q));
                    ui.close();
                }
            }
        });
    });
    if query.local() {
        ui.add_enabled(false, Button::new("Sort By"))
            .on_disabled_hover_text("Sort orders apply to Open VSX results.");
    } else {
        ui.menu_button("Sort By", |ui| {
            ui.set_min_width(160.);
            for &(sort, title, _) in Sort::OPTIONS {
                if ui.selectable_label(query.sort == sort, title).clicked() {
                    event = Some(Event::Browse(Query {
                        sort,
                        exact: None,
                        error: None,
                        ..query.clone()
                    }));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    menu_item(ui, "Install from VSIX…", || Event::Vsix, &mut event);
    menu_item(ui, "Open Oxide Workbench", || Event::Workbench, &mut event);
    if event.is_some() {
        ui.close();
    }
    event
}

fn input_bar(ui: &mut Ui, mgr: &mut extensions::Manager) -> Option<Event> {
    let c = colors();
    let mut event = None;
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    let rect = Rect::from_min_max(outer.min + vec2(13., 5.), outer.max - vec2(12., 8.));
    let bg = ui.painter().rect_filled(rect, 4, c.input_bg);
    let cancel = !mgr.query.is_empty() || mgr.searched.is_some();
    let button = |n: f32| {
        Rect::from_center_size(
            rect.right_center() - vec2(14. + 22. * n, 0.),
            vec2(21., 22.),
        )
    };
    let filter = button(0.);
    let search = button(1.);
    let clear = button(2.);
    let right = if cancel { clear.left() } else { search.left() };
    let area = Rect::from_min_max(rect.min + vec2(6., 0.), pos2(right - 1., rect.bottom()));
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt("extension-query")
            .max_rect(area)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    let id = ui.id().with("text-entry");
    let had_focus = ui.memory(|m| m.has_focus(id));
    let mut select = false;
    let mut submit = false;
    let mut reset = false;
    if had_focus {
        let keys = ui.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::Enter),
                input.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if keys.0 || keys.1 {
            let row = mgr.browser.focus_row.map_or(0, |n| {
                if keys.0 {
                    n.saturating_add(1)
                } else {
                    n.saturating_sub(1)
                }
            });
            mgr.browser.focus_row = Some(row);
            mgr.browser.keyboard = true;
        }
        if keys.2 {
            if mgr.browser.keyboard {
                select = true;
            } else {
                submit = true;
            }
        }
        if keys.3 {
            if cancel {
                reset = true;
            } else {
                clear_focus(ui.ctx());
            }
        }
    }
    let input = child.add(
        TextEdit::singleline(&mut mgr.query)
            .id(id)
            .font(FontId::proportional(13.))
            .text_color(c.input_fg)
            .margin(Margin::ZERO)
            .frame(false)
            .desired_width(area.width())
            .hint_text(RichText::new("Search Extensions in Open VSX").color(c.dim)),
    );
    if std::mem::take(&mut mgr.focus) {
        input.request_focus();
    }
    if input.changed() {
        mgr.changed_query(ui.ctx());
    }
    // egui releases text focus at the beginning of an Escape frame.
    if input.lost_focus()
        && cancel
        && !mgr.modal()
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
    {
        reset = true;
    }
    let focus = input.has_focus();
    ui.painter()
        .set(bg, egui::Shape::rect_filled(rect, 4, c.input_bg));
    ui.painter().rect_stroke(
        rect,
        4,
        Stroke::new(1f32, if focus { c.focus } else { c.input_edge }),
        StrokeKind::Inside,
    );
    let tool = |ui: &mut Ui, r: Rect, key: &str, glyph: &str, tip: &str, highlight: bool| {
        let response = ui.interact(r, id.with(key), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tip));
        let (h, p) = button_motion(ui, &response);
        if h > 0. {
            ui.painter()
                .rect_filled(r.shrink(p), 4, c.hover.gamma_multiply(h));
        }
        ui.painter().text(
            r.center() + vec2(0., 0.6 * p),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(if key == "clear" { 14. } else { 15. }),
            if highlight { c.link } else { c.text },
        );
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(tip)
    };
    let query = Query::parse(&mgr.query);
    let filtering = query.local() || query.category.is_some() || query.sort != Sort::Relevance;
    let filter_response = tool(
        ui,
        filter,
        "filter",
        if filtering { FILTERED } else { i::FILTER },
        "Filter Extensions",
        filtering,
    );
    egui::Popup::menu(&filter_response).width(206.).show(|ui| {
        event = filter_menu(ui, &query);
    });
    if cancel && tool(ui, clear, "clear", i::CLOSE, "Clear Search", false).clicked() {
        reset = true;
    }
    if mgr.searching() || mgr.busy() {
        Spinner::new().size(13.).paint_at(ui, search.shrink(4.));
    } else if tool(
        ui,
        search,
        "search",
        i::SEARCH,
        if query.local() {
            "Apply Local Filter"
        } else {
            "Search Open VSX (Enter)"
        },
        false,
    )
    .clicked()
    {
        submit = true;
    }
    if reset {
        mgr.query.clear();
        mgr.changed_query(ui.ctx());
        input.request_focus();
    } else if select {
        let n = mgr.browser.focus_row.unwrap_or_default();
        if mgr.searched.is_some() {
            if let Some(item) = mgr.results.get(n) {
                event = Some(Item::Remote(item).select());
            }
        } else if let Some(pkg) = mgr.packages.iter().filter(|p| query.matches(p)).nth(n) {
            event = Some(Item::Local(pkg).select());
        }
    } else if submit && !mgr.searching() {
        if query.local() {
            if let Some(pkg) = mgr.packages.iter().find(|p| query.matches(p)) {
                event = Some(Item::Local(pkg).select());
            }
        } else {
            mgr.search_market(ui.ctx(), false);
        }
    }
    event
}

fn section(
    ui: &mut Ui,
    title: &str,
    count: usize,
    remote: bool,
    collapsed: &mut bool,
) -> Option<Event> {
    let c = colors();
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
    let button = Rect::from_center_size(rect.right_center() - vec2(45., 0.), vec2(72., 21.));
    let mode = ui.interact(button, resp.id.with("mode"), Sense::click());
    let painter = ui.painter_at(rect);
    let (hover, press) = button_motion(ui, &resp);
    painter.rect_filled(
        rect.shrink2(vec2(5., 1. + press)),
        4,
        c.hover.gamma_multiply(hover * 0.66),
    );
    painter.text(
        rect.left_center() + vec2(18., 0.),
        Align2::CENTER_CENTER,
        if *collapsed {
            i::CHEVRON_RIGHT
        } else {
            i::CHEVRON_DOWN
        },
        FontId::proportional(14.),
        c.dim,
    );
    let text = painter.layout_no_wrap(title.into(), semibold(12.), c.text);
    let x = rect.left() + 29.;
    let right = button.left() - 6.;
    let bound = (x + text.size().x + 7.).min(right - 36.);
    if bound > x {
        truncate(
            &painter,
            pos2(x, rect.center().y - 7.5),
            title,
            semibold(12.),
            c.text,
            bound,
        );
        let label = downloads(count as u64);
        let w = (9. + label.len() as f32 * 6.).max(17.);
        let badge = Rect::from_min_size(pos2(bound, rect.center().y - 8.5), vec2(w, 17.));
        painter.rect_filled(badge, 9, c.active);
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.),
            c.text,
        );
    }
    let (h, p) = button_motion(ui, &mode);
    painter.rect_filled(button.shrink(p), 4, c.active.gamma_multiply(h));
    let caption = if remote { "Installed" } else { "Browse" };
    painter.text(
        button.center() + vec2(0., 0.6 * p),
        Align2::CENTER_CENTER,
        caption,
        FontId::proportional(12.),
        c.link,
    );
    if mode
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if remote {
            "Show Installed Extensions"
        } else {
            "Browse Open VSX"
        })
        .clicked()
    {
        return Some(Event::Browse(Query {
            scope: if remote {
                Scope::Installed
            } else {
                Scope::Market
            },
            ..Default::default()
        }));
    }
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        *collapsed = !*collapsed;
    }
    None
}

impl App {
    fn extension_action(&mut self, ctx: &Context, event: Event) {
        match event {
            Event::Select(id, remote) => {
                self.extensions.select_entry(ctx, &id, remote);
                self.suggest = Default::default();
                self.focus_tab = true;
                clear_focus(ctx);
            }
            Event::Install(item) => self.extensions.install_listing(ctx, *item),
            Event::Review(source, ids) => self.extensions.review_related(source, ids),
            Event::Dependencies(id) => {
                self.extensions.select_entry(ctx, &id, false);
                self.extensions.browser.tab = Tab::Dependencies;
                self.welcome = false;
                self.suggest = Default::default();
                self.focus_tab = true;
                clear_focus(ctx);
            }
            Event::Enable(pkg) => self.extensions.decision = Some(Decision::Enable(*pkg)),
            Event::Disable(pkg) => {
                if pkg.enabled
                    && !packages::paused_by(&self.extensions.packages, &pkg.id).is_empty()
                {
                    self.extensions.decision = Some(Decision::Disable(*pkg));
                } else {
                    self.reset_tools();
                    self.extensions.toggle(ctx, *pkg, false);
                }
            }
            Event::Remove(pkg) => self.extensions.decision = Some(Decision::Remove(*pkg)),
            Event::More => self.extensions.search_market(ctx, true),
            Event::Command(id) => {
                self.extensions.selected = None;
                self.run_extension_command(ctx, &id);
            }
            Event::Browse(q) => self.extensions.apply_query(ctx, q),
            Event::Trust => self.action(ctx, Action::Trust),
            Event::Vsix => self.action(ctx, Action::InstallVsix),
            Event::Workbench => self.action(ctx, Action::Workbench),
        }
    }

    pub fn extensions_panel(&mut self, ui: &mut Ui) {
        let mgr = &mut self.extensions;
        let mut event = input_bar(ui, mgr);
        mgr.install_progress(ui);
        let busy = mgr.busy();
        let querying = mgr.searching();
        let remote = mgr.searched.is_some();
        let query = Query::parse(&mgr.query);
        if let Some(message) = query
            .error
            .or_else(|| (!mgr.hint.is_empty()).then_some(mgr.hint.as_str()))
        {
            let text = message.to_string();
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            vec2((ui.available_width() - 25.).max(30.), 20.),
                            Label::new(RichText::new(&text).size(12.).color(colors().text))
                                .truncate(),
                        )
                        .on_hover_text(&text);
                        if query.error.is_none() && btn(ui, i::CLOSE, "Dismiss") {
                            mgr.hint.clear();
                        }
                    });
                });
        }
        let local = if !remote {
            mgr.packages
                .iter()
                .filter(|p| query.matches(p))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let count = if remote {
            mgr.results.len()
        } else {
            local.len()
        };
        let title = if remote {
            "Open VSX"
        } else if query.local() {
            query.scope.title()
        } else {
            "Installed"
        };
        let badge = if remote { mgr.total } else { count };
        if let Some(action) = section(ui, title, badge, remote, &mut mgr.browser.collapsed) {
            event = Some(action);
        }
        if !mgr.browser.collapsed {
            if let Some(n) = &mut mgr.browser.focus_row {
                *n = (*n).min(count.saturating_sub(1));
            }
            let width = ui.available_width();
            let id = ("extension-list", remote, mgr.browser.generation);
            let mut list = ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false]);
            if mgr.browser.keyboard
                && let Some(n) = mgr.browser.focus_row
            {
                let target = n as f32 * ROW;
                let top = ui
                    .data(|d| d.get_temp::<f32>(ui.id().with(id)))
                    .unwrap_or(0.);
                if target < top {
                    list = list.vertical_scroll_offset(target);
                } else if target + ROW > top + ui.available_height() {
                    list =
                        list.vertical_scroll_offset((target + ROW - ui.available_height()).max(0.));
                }
            }
            if count == 0 {
                Frame::NONE
                    .inner_margin(Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(7., 10.);
                        ui.set_width(ui.available_width());
                        if querying || busy || mgr.browser.pending() {
                            ui.horizontal(|ui| {
                                ui.add(Spinner::new().size(13.));
                                ui.weak(if querying || mgr.browser.pending() {
                                    "Searching Open VSX…"
                                } else {
                                    "Reading extensions…"
                                });
                            });
                        } else if remote {
                            ui.label(if mgr.hint.is_empty() {
                                "No matching extensions."
                            } else {
                                "Could not load results."
                            });
                            if secondary(ui, "Search Again") {
                                event = Some(Event::Browse(query.clone()));
                            }
                        } else {
                            ui.label(if query.term.is_empty() && query.category.is_none() {
                                "No installed extensions in this view."
                            } else {
                                "No local matches."
                            });
                            if primary(ui, "Browse Open VSX") {
                                event = Some(Event::Browse(Query::default()));
                            }
                            if ui.link("Install from VSIX…").clicked() {
                                event = Some(Event::Vsix);
                            }
                        }
                    });
            } else {
                let more = remote && mgr.has_more;
                let output = list.show_rows(ui, ROW, count + usize::from(more), |ui, range| {
                    ui.set_width(width.min(ui.available_width()));
                    for index in range {
                        if index == count {
                            ui.add_space(13.);
                            ui.vertical_centered(|ui| {
                                if querying {
                                    ui.spinner();
                                } else if secondary(ui, "Load More Extensions") {
                                    event = Some(Event::More);
                                }
                            });
                            continue;
                        }
                        let item = if remote {
                            Item::Remote(&mgr.results[index])
                        } else {
                            Item::Local(local[index])
                        };
                        let existing = if remote {
                            mgr.packages.iter().find(|p| p.id == item.id())
                        } else {
                            None
                        };
                        let active = if mgr.browser.keyboard {
                            mgr.browser.focus_row == Some(index)
                        } else {
                            mgr.selected.as_deref() == Some(item.id())
                        };
                        let response = ui
                            .push_id((index, item.id()), |ui| {
                                row(ui, &mut mgr.icons, item, active, existing, busy)
                            })
                            .inner;
                        if let Some(action) = response {
                            mgr.browser.keyboard = false;
                            mgr.browser.focus_row = Some(index);
                            event = Some(action);
                        }
                    }
                });
                let key = ui.id().with(id);
                ui.data_mut(|d| d.insert_temp(key, output.state.offset.y));
            }
        }
        if let Some(action) = event {
            self.extension_action(ui.ctx(), action);
        }
    }

    pub fn extension_dialogs(&mut self, ctx: &Context) {
        if self.extension_approval(ctx) {
            return;
        }
        let mgr = &mut self.extensions;
        if mgr.install_review(ctx) {
            return;
        }
        if let Some(decision) = &mgr.decision {
            let (pkg, title, button, explanation) = match decision {
                Decision::Enable(p) => (
                    p,
                    "Enable this extension?",
                    "Enable",
                    "Only enable extensions you trust. Extension code can access files and the network with your permissions in trusted folders.".to_owned(),
                ),
                Decision::Disable(p) => (
                    p,
                    "Disable this extension?",
                    "Disable",
                    "This extension will stay installed. You can enable it again at any time.".to_owned(),
                ),
                Decision::Remove(p) => (
                    p,
                    "Uninstall this extension?",
                    "Uninstall",
                    "This will remove the Oxide installation. Your VS Code profile will be left untouched.".to_owned(),
                ),
                Decision::Update(p, new) => (
                    p,
                    "Replace this extension?",
                    "Update",
                    format!(
                        "Replace the Oxide installation with version {} from Open VSX. Review and enable the new version after installation.",
                        new.version
                    ),
                ),
            };
            let enabling = matches!(decision, Decision::Enable(_));
            let required = if enabling {
                pkg.dependencies
                    .iter()
                    .filter(|id| {
                        !mgr.packages
                            .iter()
                            .any(|p| p.enabled && p.id.eq_ignore_ascii_case(id))
                    })
                    .count()
            } else {
                0
            };
            let mut review = false;
            let mut accept = false;
            let mut cancel = false;
            let response = egui::Modal::new(Id::new("extension-decision")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 56.).clamp(204., 410.));
                ui.spacing_mut().item_spacing.y = 10.;
                ui.label(RichText::new(title).font(semibold(18.)));
                ui.add(Label::new(format!("{}    v{}", pkg.name, pkg.version)).truncate())
                    .on_hover_text(&pkg.name);
                ui.add(Label::new(RichText::new(&pkg.id).size(12.).color(colors().dim)).truncate())
                    .on_hover_text(&pkg.id);
                if enabling {
                    let (text, color) = if pkg.signed {
                        ("Open VSX signature verified at installation.", colors().dim)
                    } else {
                        ("Oxide has not verified a signature for this package.", colors().orange)
                    };
                    ui.label(RichText::new(text).size(12.).color(color));
                } else if pkg.enabled {
                    extensions::dependency_notice(ui, &mgr.packages, &pkg.id);
                }
                match required {
                    0 => { ui.label(explanation); }
                    1 => { ui.label("A required extension is missing or disabled. Enable it first."); }
                    _ => { ui.label(format!("{required} required extensions are missing or disabled. Enable them first.")); }
                }
                ui.horizontal_wrapped(|ui| {
                    if required > 0 {
                        review = primary(ui, "Review Dependencies");
                    } else {
                        accept = primary(ui, button);
                    }
                    cancel = secondary(ui, "Cancel");
                });
            });
            if review {
                let id = pkg.id.clone();
                mgr.decision = None;
                mgr.select_entry(ctx, &id, false);
                mgr.browser.tab = extensions::Tab::Dependencies;
                self.welcome = false;
            } else if accept {
                match mgr.decision.take().unwrap() {
                    Decision::Enable(p) => mgr.toggle(ctx, p, true),
                    Decision::Disable(p) => {
                        mgr.toggle(ctx, p, false);
                        self.reset_tools();
                    }
                    Decision::Update(old, new) => {
                        mgr.replace(ctx, old, *new);
                        self.reset_tools();
                    }
                    Decision::Remove(p) => {
                        mgr.remove(ctx, p);
                        self.reset_tools();
                    }
                }
            } else if cancel || response.should_close() {
                mgr.decision = None;
            }
        } else if mgr.has_message_priority() {
            mgr.message_ui(ctx);
        } else {
            mgr.quick_ui(ctx);
        }
    }
}
