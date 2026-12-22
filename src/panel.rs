//! Docked views share a resizable panel. Showing output or diagnostics must
//! never create a shell process, especially in a restricted workspace.
use super::*;

#[path = "problem_filter.rs"]
mod problem_filter;

fn problems_id() -> Id {
    Id::new("problem-list")
}
fn filter_id() -> Id {
    Id::new("problem-list-filter")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    Problems,
    Output,
    Debug,
    #[default]
    Terminal,
    Ports,
    Tests,
    Comments,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) tab: Tab,
    pub(crate) focus: bool,
    pub(crate) maximized: bool,
    ports: crate::ports::Model,
    debug: bool,
    filter: String,
    matcher: problem_filter::Filter,
    focus_filter: bool,
    selected: usize,
    current_only: bool,
    hidden: HashSet<PathBuf>,
    levels: [bool; 4],
    table: bool,
}

impl App {
    pub(crate) fn extension_output_visibility(
        &mut self,
        show: bool,
        debug: bool,
        preserve_focus: bool,
    ) {
        let tab = if debug { Tab::Debug } else { Tab::Output };
        if show {
            self.panel.debug |= debug;
            self.panel.tab = tab;
            self.terminal_open = true;
            if !preserve_focus {
                self.panel.focus = true;
            }
        } else if self.panel.tab == tab {
            self.terminal_open = false;
            self.panel.focus = false;
        }
    }
    pub(crate) fn select_terminal(&mut self) {
        if !self.trusted {
            return;
        }
        self.panel.tab = Tab::Terminal;
        self.terminal_open = true;
    }
    pub(crate) fn terminal_visible(&self) -> bool {
        self.terminal_open && self.panel.tab == Tab::Terminal
    }
}

use icons as i;
use std::collections::BTreeMap;

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Self::Problems => "Problems",
            Self::Output => "Output",
            Self::Debug => "Debug Console",
            Self::Terminal => "Terminal",
            Self::Ports => "Ports",
            Self::Tests => "Test Results",
            Self::Comments => "Comments",
        }
    }
}
impl App {
    fn panel_root(&self) -> PathBuf {
        self.doc()
            .path
            .as_deref()
            .and_then(|path| self.project.root_for(path))
            .unwrap_or(&self.project.root)
            .to_owned()
    }
    fn show_panel_tab(&mut self, ctx: &Context, tab: Tab) {
        if tab == Tab::Terminal && !self.trusted {
            self.trust_dialog = true;
            return;
        }
        self.panel.tab = tab;
        self.panel.debug |= tab == Tab::Debug;
        self.terminal_open = true;
        self.panel.focus = true;
        clear_focus(ctx);
        if tab == Tab::Terminal {
            self.terminal.focus();
        }
        ctx.request_repaint();
    }
    fn hide_panel(&mut self, ctx: &Context) {
        self.terminal_open = false;
        self.panel.focus = false;
        self.panel.maximized = false;
        clear_focus(ctx);
    }
    pub(super) fn panel_shortcut(&mut self, ctx: &Context) -> bool {
        if self.terminal_open && self.panel.tab == Tab::Comments {
            return self.extension_comments_keyboard(ctx);
        }
        if !self.terminal_open || self.panel.tab != Tab::Problems {
            return false;
        }
        let (body, filter) = ctx.memory(|m| (m.has_focus(problems_id()), m.has_focus(filter_id())));
        if (body || filter) && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.panel.focus_filter = true;
            return true;
        }
        if filter
            && ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::ArrowDown)
            })
        {
            self.panel.focus = true;
            ctx.memory_mut(|m| m.surrender_focus(filter_id()));
            return true;
        }
        if filter && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.panel.filter.is_empty() {
                self.panel.focus = true;
            } else {
                self.panel.filter.clear();
                self.panel.focus_filter = true;
            }
            return true;
        }
        false
    }

    pub(super) fn panel_action(&mut self, ctx: &Context, action: Action) {
        let max = action == Action::PanelSize;
        let mut tab = match action {
            Action::Problems => Tab::Problems,
            Action::OutputPanel => Tab::Output,
            Action::DebugConsole => Tab::Debug,
            Action::Ports => Tab::Ports,
            Action::Terminal | Action::NewTerminal => Tab::Terminal,
            _ => self.panel.tab,
        };
        if !self.trusted
            && tab == Tab::Terminal
            && matches!(action, Action::TogglePanel | Action::PanelSize)
        {
            tab = Tab::Problems;
        }
        if max {
            self.panel.maximized = !self.panel.maximized;
        }
        if !max && self.terminal_open && self.panel.tab == tab && action != Action::NewTerminal {
            self.hide_panel(ctx);
        } else {
            self.show_panel_tab(ctx, tab);
            if action == Action::NewTerminal && self.trusted {
                self.terminal.new_shell(ctx, &self.panel_root());
            }
        }
    }

    fn panel_actions(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(2., 0.);
        let ctx = ui.ctx().clone();
        if btn(ui, i::CLOSE, "Close Panel  Ctrl+J") {
            self.hide_panel(&ctx);
        }
        if btn(
            ui,
            if self.panel.maximized {
                i::SCREEN_NORMAL
            } else {
                i::SCREEN_FULL
            },
            "Toggle Maximized Panel",
        ) {
            self.panel.maximized = !self.panel.maximized;
        }
        if self.panel.tab == Tab::Ports && (self.panel.ports.empty() || !self.trusted) {
            return;
        }
        ui.separator();
        if ui.available_width() < 32. {
            return;
        }
        match self.panel.tab {
            Tab::Terminal => {
                let more = terminal::menu_control(ui, i::ELLIPSIS, "More Actions");
                Popup::menu(&more).width(218.).show(|ui| {
                    ui.set_min_width(202.);
                    if ui.button("Find in Terminal    Ctrl+F").clicked() {
                        self.terminal.find();
                        ui.close();
                    }
                    if ui.button("Split Terminal").clicked() && self.trusted {
                        self.terminal.split_shell(&ctx, &self.panel_root());
                        ui.close();
                    }
                    if self.terminal.can_unsplit() && ui.button("Unsplit Terminal").clicked() {
                        self.terminal.unsplit();
                        ui.close();
                    }
                    ui.separator();
                    if let Some(action) = panels::toolbar(
                        ui,
                        &[
                            Action::NewTerminal,
                            Action::Task,
                            Action::Repeat,
                            Action::TogglePanel,
                        ],
                    ) {
                        self.action(&ctx, action);
                    }
                });
                if ui.available_width() >= 24.
                    && btn(ui, i::DELETE, "Kill Terminal")
                    && self.terminal.kill_active()
                {
                    self.hide_panel(&ctx);
                }
                if ui.available_width() >= 52.
                    && btn(ui, i::SPLIT_HORIZONTAL, "Split Terminal  Ctrl+Shift+5")
                    && self.trusted
                {
                    self.terminal.split_shell(&ctx, &self.panel_root());
                }
                if ui.available_width() >= 52. {
                    let launch = terminal::menu_control(ui, i::CHEVRON_DOWN, "Launch Terminal");
                    Popup::menu(&launch).width(190.).show(|ui| {
                        ui.set_min_width(176.);
                        if ui.button("New Terminal").clicked() {
                            self.action(&ctx, Action::NewTerminal);
                            ui.close();
                        }
                        if ui.button("Split Terminal").clicked() && self.trusted {
                            self.terminal.split_shell(&ctx, &self.panel_root());
                            ui.close();
                        }
                        if self.trusted {
                            self.terminal.profile_picker(ui, &self.panel_root());
                        }
                        ui.separator();
                        if ui.button("Run Task…").clicked() {
                            self.action(&ctx, Action::Task);
                            ui.close();
                        }
                    });
                }
                if ui.available_width() >= 20.
                    && terminal::menu_control(ui, i::ADD, "New Terminal").clicked()
                {
                    self.action(&ctx, Action::NewTerminal);
                }
                if ui.available_width() > 97. {
                    self.terminal.pick_session(ui);
                }
            }
            Tab::Problems => {
                if btn(
                    ui,
                    if self.panel.table {
                        i::LIST_TREE
                    } else {
                        "\u{eb84}"
                    },
                    "Toggle problems view mode",
                ) {
                    self.panel.table = !self.panel.table;
                }
                if !self.panel.table && btn(ui, i::COLLAPSE_ALL, "Collapse or expand all files") {
                    if self.panel.hidden.is_empty() {
                        self.panel.hidden.extend(
                            self.language
                                .diags
                                .keys()
                                .chain(self.extensions.diags.keys())
                                .cloned(),
                        );
                    } else {
                        self.panel.hidden.clear();
                    }
                }
                self.problem_filter_ui(ui);
            }
            Tab::Ports => {
                if btn(ui, i::ADD, "Forward a Port") {
                    self.panel.ports.open();
                }
            }
            Tab::Output => self.extension_output_actions(ui),
            Tab::Tests => self.test_results_actions(ui),
            Tab::Comments => self.extension_comments_actions(ui),
            _ => {}
        }
    }
    fn problem_filter_ui(&mut self, ui: &mut Ui) {
        ui.add_space(2.);
        let wide = ui.available_width() > 75.;
        let (r, _) = ui.allocate_exact_size(
            vec2(
                if wide {
                    ui.available_width().min(200.)
                } else {
                    24.
                },
                24.,
            ),
            Sense::hover(),
        );
        let r = r.translate(vec2(0., -1.));
        let filter = Rect::from_center_size(r.right_center() - vec2(10., 0.), vec2(21., 22.));
        let p = ui.painter_at(r);
        let id = filter_id();
        if wide {
            let focus = ui.memory(|m| m.has_focus(id));
            p.rect(
                r,
                4,
                colors().input_bg,
                Stroke::new(
                    1f32,
                    if focus {
                        colors().focus
                    } else {
                        colors().input_edge
                    },
                ),
                StrokeKind::Inside,
            );
            let area =
                Rect::from_min_max(r.min + vec2(7., 0.), pos2(filter.left() - 3., r.bottom()));
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(area)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.set_clip_rect(area);
                    if self.panel.filter.is_empty() {
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            "Filter (e.g. text, **/*.ts, !**/node_modules/**, @source:ts)".into(),
                            FontId::proportional(12.),
                            colors().dim.gamma_multiply(0.58),
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(area.width());
                        let label = p.layout_job(job);
                        p.galley(
                            area.left_center() - vec2(0., label.size().y * 0.5),
                            label,
                            colors().dim,
                        );
                    }
                    let edit = ui
                        .add(
                            TextEdit::singleline(&mut self.panel.filter)
                                .id(id)
                                .font(FontId::proportional(12.))
                                .frame(false)
                                .char_limit(1024)
                                .desired_width(area.width())
                                .margin(Margin::ZERO),
                        )
                        .on_hover_text(
                            "Filter by text, file glob or @source. Use ! to exclude matches.",
                        );
                    if edit.changed() {
                        self.panel.selected = 0;
                    }
                    if std::mem::take(&mut self.panel.focus_filter) {
                        edit.request_focus();
                    }
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        self.panel.focus = true;
                    }
                },
            );
        }
        let response = ui
            .interact(filter, ui.id().with("problem-filters"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let (alpha, press) = button_motion(ui, &response);
        if alpha > 0. {
            p.rect_filled(
                filter.shrink(press),
                4,
                colors().hover.gamma_multiply(alpha),
            );
        }
        let active = self.panel.current_only || self.panel.levels.iter().any(|v| *v);
        p.text(
            filter.center(),
            Align2::CENTER_CENTER,
            if active { "\u{ebce}" } else { i::FILTER },
            FontId::proportional(16.),
            if active { colors().link } else { colors().dim },
        );
        Popup::menu(&response).width(206.).show(|ui| {
            ui.spacing_mut().item_spacing = vec2(5., 4.);
            if ui
                .checkbox(&mut self.panel.current_only, "Show Active File Only")
                .changed()
            {
                self.panel.selected = 0;
            }
            ui.separator();
            for (n, title) in ["Errors", "Warnings", "Information", "Hints"]
                .iter()
                .enumerate()
            {
                let mut visible = !self.panel.levels[n];
                if ui.checkbox(&mut visible, *title).changed() {
                    self.panel.levels[n] = !visible;
                    self.panel.selected = 0;
                }
            }
            ui.separator();
            if ui.button("Clear Filters").clicked() {
                self.panel.filter.clear();
                self.panel.current_only = false;
                self.panel.levels = [false; 4];
                self.panel.selected = 0;
                ui.close();
            }
        });
        response.on_hover_text("More Filters");
    }

    fn panel_header(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
        let p = ui.painter_at(r);
        p.rect_filled(
            r,
            CornerRadius {
                nw: 6,
                ne: 6,
                sw: 0,
                se: 0,
            },
            colors().tab_inactive,
        );
        let mut x = r.left();
        let mut more = Vec::new();
        let mut clicked = None;
        let tabs = [
            Tab::Problems,
            Tab::Output,
            Tab::Debug,
            Tab::Terminal,
            Tab::Ports,
            Tab::Tests,
            Tab::Comments,
        ];
        let count = self
            .language
            .diags
            .values()
            .chain(self.extensions.diags.values())
            .map(Vec::len)
            .sum::<usize>();
        for tab in tabs {
            if tab == Tab::Comments && !self.comments_visible() {
                continue;
            }
            if tab==Tab::Tests && !self.testing_results_visible(){continue;}
            if tab == Tab::Debug && !self.panel.debug {
                continue;
            }
            let active = tab == self.panel.tab;
            let name = tab.title();
            let fg = if active {
                colors().strong
            } else {
                colors().tab_inactive_fg
            };
            let text = p.layout_no_wrap(name.into(), FontId::proportional(13.), fg);
            let count = match tab {
                Tab::Problems => count,
                Tab::Comments => self.unresolved_comments(),
                _ => 0,
            };
            let badge = count > 0;
            let width = text.size().x.ceil() + 32. + if badge { 30. } else { 0. };
            if x + width > r.right() - 106. {
                more.push(tab);
                continue;
            }
            let rect = Rect::from_min_size(pos2(x, r.top()), vec2(width, r.height()));
            let response = ui
                .interact(rect, ui.id().with(("panel", name)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let (hover, press) = button_motion(ui, &response);
            if active {
                p.rect_filled(
                    rect,
                    CornerRadius {
                        nw: 6,
                        ne: 6,
                        sw: 0,
                        se: 0,
                    },
                    colors().panel,
                );
            } else if hover > 0. {
                p.rect_filled(
                    rect.shrink(2. + press),
                    4,
                    colors().hover.gamma_multiply(hover),
                );
            } else if x != r.left() {
                p.vline(
                    x,
                    r.top() + 9.0..=r.bottom() - 9.,
                    Stroke::new(1f32, colors().rule),
                );
            }
            p.galley(
                rect.left_center() + vec2(16., -text.size().y * 0.5 + press * 0.7),
                text,
                fg,
            );
            if badge {
                let b = Rect::from_center_size(rect.right_center() - vec2(24., 0.), vec2(25., 17.));
                p.rect_filled(b, 9, colors().blue);
                p.text(
                    b.center(),
                    Align2::CENTER_CENTER,
                    if count > 99 {
                        "99+".into()
                    } else {
                        count.to_string()
                    },
                    FontId::proportional(11.),
                    colors().button_fg,
                );
            }
            if response.clicked() {
                clicked = Some(tab);
            }
            x += width;
        }
        if !more.is_empty() {
            let rect = Rect::from_center_size(pos2(x + 14., r.center().y), vec2(28., 24.));
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                ui.menu_button(RichText::new(i::ELLIPSIS).size(16.), |ui| {
                    for tab in more {
                        if ui
                            .selectable_label(tab == self.panel.tab, tab.title())
                            .clicked()
                        {
                            clicked = Some(tab);
                            ui.close();
                        }
                    }
                });
            });
            x += 32.;
        }
        if let Some(tab) = clicked {
            self.show_panel_tab(ui.ctx(), tab);
        }
        let controls = Rect::from_min_max(pos2(x, r.top() + 3.), r.max - vec2(3., 3.));
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(controls)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.set_clip_rect(controls);
                self.panel_actions(ui);
            },
        );
    }

    pub(super) fn terminal_panel(&mut self, ctx: &Context) {
        let free = ctx.available_rect().height();
        let id = if self.panel.maximized {
            "maximized-panel"
        } else {
            "integrated-terminal"
        };
        let default_height = (ctx.content_rect().height() / 3. - 4.).clamp(182., 424.);
        let mut dock = TopBottomPanel::bottom(id).show_separator_line(false).frame(
            Frame::NONE.fill(colors().panel).inner_margin(Margin {
                left: 1,
                right: 5,
                top: 5,
                bottom: 1,
            }),
        );
        dock = if self.panel.maximized {
            dock.exact_height((free - 1.).max(60.)).resizable(false)
        } else {
            dock.default_height(default_height)
                .height_range(102.0..=(free - 72.).max(102.))
                .resizable(true)
        };
        dock.show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            // Reserve the entire user-selected height even when the view is
            // empty. Egui otherwise remembers only the controls' minimum size.
            ui.set_min_height(ui.available_height());
            let r = ui.max_rect();
            ui.painter().rect(
                r.expand(1.),
                6,
                colors().panel,
                Stroke::new(1f32, colors().surface_edge),
                StrokeKind::Inside,
            );
            ui.set_clip_rect(r);
            self.panel_header(ui);
            let mut rect = ui.available_rect_before_wrap();
            rect.min.y = r.top() + 32.;
            rect.max.y = (rect.max.y - 5.).max(rect.min.y);
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_clip_rect(rect);
                    if !self.terminal_open {
                        return;
                    }
                    match self.panel.tab {
                        Tab::Terminal if self.trusted => {
                            self.panel.focus = false;
                            let cwd = self.panel_root();
                            if self.terminal.show(ui, &cwd) {
                                self.hide_panel(ctx);
                            }
                        }
                        Tab::Terminal => {
                            self.panel.tab = Tab::Problems;
                            ctx.request_repaint();
                        }
                        Tab::Problems => self.draw_problems(ui),
                        Tab::Output => self.extension_output_ui(ui, false),
                        Tab::Tests => self.test_results_ui(ui),
                        Tab::Comments => self.extension_comments_ui(ui),
                        Tab::Debug => {
                            if !self.debug_console_ui(ui) {
                                self.extension_output_ui(ui, true);
                            }
                        }
                        Tab::Ports => {
                            let body = ui.max_rect();
                            let region =
                                ui.interact(body, ui.id().with("ports-view"), Sense::click());
                            if std::mem::take(&mut self.panel.focus) {
                                region.request_focus();
                            }
                            if region.has_focus() {
                                ui.painter().rect_stroke(
                                    body,
                                    0,
                                    Stroke::new(1f32, colors().focus.gamma_multiply(0.70)),
                                    StrokeKind::Inside,
                                );
                            }
                            if !self.trusted {
                                ui.add_space(12.);
                                ui.horizontal(|ui| {
                                    ui.add_space(16.);
                                    ui.label("Port forwarding requires a trusted workspace.");
                                    if action_button(ui, "Manage Trust", true).clicked() {
                                        self.trust_dialog = true;
                                    }
                                });
                            } else {
                                self.panel.ports.show(ui);
                            }
                        }
                    }
                },
            );
        });
    }

    fn draw_problems(&mut self, ui: &mut Ui) {
        let mut reveal = None;
        let mut groups = BTreeMap::new();
        self.panel.matcher.update(&self.panel.filter);
        let filter = &self.panel.matcher;
        let total = self
            .language
            .diags
            .values()
            .chain(self.extensions.diags.values())
            .map(Vec::len)
            .sum::<usize>();
        for (path, diags) in self
            .language
            .diags
            .iter()
            .chain(self.extensions.diags.iter())
        {
            if self.panel.current_only && self.doc().path.as_ref() != Some(path) {
                continue;
            }
            if !filter.file(path) {
                continue;
            }
            let filename = name(path);
            for problem in diags {
                if self.panel.levels[problem.severity.clamp(1, 4) as usize - 1] {
                    continue;
                }
                if filter.matches(&filename, &problem.source, &problem.message) {
                    groups.entry(path).or_insert_with(Vec::new).push(problem);
                }
            }
        }
        let table = self.panel.table;
        ui.spacing_mut().item_spacing.y = 0.;
        let id = problems_id();
        let body = ui.max_rect();
        let hit = ui.interact(body, id, Sense::click());
        if self.panel.focus {
            hit.request_focus();
            self.panel.focus = false;
        }
        if hit.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    },
                )
            });
            ui.painter().rect_stroke(
                body,
                0,
                Stroke::new(1f32, colors().focus.gamma_multiply(0.70)),
                StrokeKind::Inside,
            );
        }
        if groups.is_empty() {
            ui.painter().text(
                body.left_top() + vec2(20., 11.),
                Align2::LEFT_CENTER,
                if total == 0 {
                    "No problems have been detected in the workspace."
                } else {
                    "No problems match the current filter."
                },
                FontId::proportional(13.),
                colors().text,
            );
            return;
        }
        let visible = groups
            .iter()
            .filter(|(path, _)| table || !self.panel.hidden.contains(**path))
            .map(|(_, items)| items.len())
            .sum::<usize>();
        let focused = hit.has_focus();
        let was = self.panel.selected;
        self.panel.selected = self.panel.selected.min(visible.saturating_sub(1));
        let (activate, copy) = if focused {
            ui.input_mut(|i| {
                let last = visible.saturating_sub(1);
                let step = (body.height() / 22.).floor() as usize;
                if i.key_pressed(Key::ArrowDown) {
                    self.panel.selected = (self.panel.selected + 1).min(last);
                }
                if i.key_pressed(Key::ArrowUp) {
                    self.panel.selected = self.panel.selected.saturating_sub(1);
                }
                if i.key_pressed(Key::Home) {
                    self.panel.selected = 0;
                }
                if i.key_pressed(Key::End) {
                    self.panel.selected = last;
                }
                if i.key_pressed(Key::PageDown) {
                    self.panel.selected = (self.panel.selected + step).min(last);
                }
                if i.key_pressed(Key::PageUp) {
                    self.panel.selected = self.panel.selected.saturating_sub(step);
                }
                (
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.events.iter().any(|ev| matches!(ev, Event::Copy))
                        || (i.modifiers.command && i.key_pressed(Key::C)),
                )
            })
        } else {
            (false, false)
        };
        let mut index = 0;
        ScrollArea::vertical().id_salt("problems").show(ui, |ui| {
            for (path, mut items) in groups {
                items.sort_by_key(|d| (d.line, d.column));
                let filename = name(path);
                if !table {
                    let (r, header) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::click());
                    let p = ui.painter_at(r);
                    if header.hovered() {
                        p.rect_filled(r.shrink2(vec2(5., 0.)), 4, colors().hover);
                    }
                    p.text(
                        r.left_center() + vec2(16., 0.),
                        Align2::CENTER_CENTER,
                        if self.panel.hidden.contains(path) {
                            i::CHEVRON_RIGHT
                        } else {
                            i::CHEVRON_DOWN
                        },
                        FontId::proportional(14.),
                        colors().dim,
                    );
                    paint_file(&p, r.left_center() + vec2(35., 0.), path, 16.);
                    let title = p.text(
                        r.left_center() + vec2(48., 0.),
                        Align2::LEFT_CENTER,
                        &filename,
                        FontId::proportional(13.),
                        colors().text,
                    );
                    p.text(
                        title.right_center() + vec2(10., 0.),
                        Align2::LEFT_CENTER,
                        items.len().to_string(),
                        FontId::proportional(12.),
                        colors().dim,
                    );
                    if header.clicked() && !self.panel.hidden.remove(path) {
                        self.panel.hidden.insert(path.clone());
                    }
                    if self.panel.hidden.contains(path) {
                        continue;
                    }
                }
                let row_height = 22.;
                let show = ui.clip_rect();
                for d in items {
                    let (r, hit) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_height),
                        Sense::click(),
                    );
                    let current = index;
                    index += 1;
                    let selected = focused && self.panel.selected == current;
                    if selected {
                        if was != current {
                            ui.scroll_to_rect(r, None);
                        }
                        if activate {
                            reveal = Some((path.clone(), d.line, d.column));
                        }
                        if copy {
                            ui.ctx().copy_text(d.message.clone());
                        }
                    }
                    if !show.intersects(r) {
                        continue;
                    }
                    let p = ui.painter_at(r);
                    if selected || hit.hovered() {
                        p.rect_filled(
                            r.shrink2(vec2(5., 0.)),
                            4,
                            if selected {
                                colors().list_selected
                            } else {
                                colors().hover
                            },
                        );
                    }
                    let (icon, color) = match d.severity {
                        1 => (i::ERROR, colors().red),
                        2 => (i::WARNING, colors().orange),
                        _ => (i::INFO, colors().link),
                    };
                    let x = if table { 20. } else { 39. };
                    p.text(
                        r.left_center() + vec2(x, 0.),
                        Align2::CENTER_CENTER,
                        icon,
                        FontId::proportional(16.),
                        color,
                    );
                    let coord = format!("[Ln {}, Col {}]", d.line + 1, d.column + 1);
                    let text = if table {
                        format!("{}  {coord}", filename)
                    } else {
                        coord
                    };
                    let suffix = p.text(
                        r.right_center() - vec2(16., 0.),
                        Align2::RIGHT_CENTER,
                        text,
                        FontId::proportional(12.),
                        colors().dim,
                    );
                    p.with_clip_rect(Rect::from_min_max(
                        r.min,
                        pos2(suffix.left() - 5., r.bottom()),
                    ))
                    .text(
                        r.left_center() + vec2(x + 14., 0.),
                        Align2::LEFT_CENTER,
                        d.message.lines().next().unwrap_or_default(),
                        FontId::proportional(13.),
                        colors().text,
                    );
                    if hit
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(&d.message)
                        .clicked()
                    {
                        self.panel.selected = current;
                        reveal = Some((path.clone(), d.line, d.column));
                    }
                }
            }
        });
        if let Some((path, line, col)) = reveal {
            if self.docs.iter().any(|d| d.path.as_ref() == Some(&path))
                || (self.trusted && self.project.contains(&path))
            {
                self.open(path.clone());
                if self.doc().path.as_ref() == Some(&path) {
                    self.doc_mut().go(line, col);
                }
                clear_focus(ui.ctx());
            } else {
                self.notice("This diagnostic is outside the trusted workspace.");
            }
        }
    }
}
