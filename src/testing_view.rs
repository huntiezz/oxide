use super::*;
use crate::icons as i;

const PASS: &str = "\u{eba4}";
const UNSET: &str = "\u{eabc}";
const SKIPPED: &str = "\u{ead6}";
const ERRORED: &str = "\u{eb0c}";

const CHECKLIST: &str = "\u{eab3}";
const COVERAGE: &str = "\u{ec2d}";
const STOP: &str = "\u{ead7}";
const LIST: &str = "\u{eb84}";

pub(super) fn result_style(status: Status) -> (&'static str, Color32) {
    let c = colors();
    match status {
        Status::Queued => (i::HISTORY, c.orange),
        Status::Running => (i::SYNC, c.link),
        Status::Passed => (PASS, Color32::from_rgb(0x73, 0xc9, 0x91)),
        Status::Skipped => (SKIPPED, Color32::from_gray(0x84)),
        Status::Failed => (i::ERROR, c.red),
        Status::Errored => (ERRORED, c.red),
        Status::Unset => (UNSET, Color32::from_gray(0x84)),
    }
}
pub(super) fn elapsed(ms: f64) -> String {
    if ms >= 1000. {
        format!("{:.2}s", ms / 1000.)
    } else if ms < 1. {
        format!("{ms:.1}ms")
    } else {
        format!("{ms:.0}ms")
    }
}
fn priority(s: Status) -> u8 {
    match s {
        Status::Running => 7,
        Status::Queued => 6,
        Status::Errored => 5,
        Status::Failed => 4,
        Status::Passed => 3,
        Status::Skipped => 2,
        Status::Unset => 1,
    }
}
struct Tree<'a> {
    source: Source,
    controller: &'a Controller,
    state: &'a State,
    filters: &'a [String],
    rows: &'a mut Vec<Row>,
    failures: &'a mut Vec<TestId>,
    totals: &'a mut Totals,
}
impl Tree<'_> {
    fn visit(
        &mut self,
        key: Option<u64>,
        depth: usize,
        visible: bool,
        root_hidden: bool,
    ) -> (Status, bool) {
        if depth >= 48 {
            return (Status::Unset, false);
        }
        let item = key.and_then(|id| self.controller.item(id));
        let children = self.controller.children_of(key);
        let id = TestId::new(self.source, key);
        let leaf = item.is_some() && children.is_empty() && !item.is_some_and(|t| t.can_resolve);
        let mut status = item.map_or(Status::Unset, |t| t.status);
        if leaf {
            self.totals.add(status);
            if status.failed() {
                self.failures.push(id);
            }
        }
        let filtering =
            !self.filters.is_empty() || self.state.failed_only || self.state.current_only;
        let open = filtering || (!children.is_empty() && !self.state.collapsed.contains(&id));
        let idx = self.rows.len();
        let show = visible && !root_hidden && (!self.state.flat || leaf);
        let label = item.map_or(self.controller.label.as_str(), |v| v.label.as_str());
        let title = label.to_lowercase();
        let matches = leaf
            && (!self.state.failed_only || status.failed())
            && (!self.state.current_only
                || self
                    .controller
                    .location(key.unwrap())
                    .is_some_and(|(path, _, _)| Some(path) == self.state.filter_path.as_deref()))
            && self.filters.iter().all(|word| {
                let word = word.trim();
                let negated = word.starts_with('!');
                let term = word.trim_start_matches('!');
                let hit = match term {
                    "@failed" => status.failed(),
                    "@executed" => status != Status::Unset,
                    "@passed" => status == Status::Passed,
                    "@running" => status.active(),
                    "@skipped" => status == Status::Skipped,
                    "@doc" => self
                        .controller
                        .location(key.unwrap())
                        .is_some_and(|(path, _, _)| {
                            Some(path) == self.state.filter_path.as_deref()
                        }),
                    _ if term.starts_with('@') => item.is_some_and(|test| {
                        test.tags
                            .iter()
                            .any(|tag| tag.eq_ignore_ascii_case(&term[1..]))
                    }),
                    _ => {
                        title.contains(term)
                            || item.is_some_and(|test| {
                                test.path.as_ref().is_some_and(|path| {
                                    path.to_string_lossy().to_lowercase().contains(term)
                                })
                            })
                    }
                };
                hit != negated
            });
        if show {
            let desc = item
                .and_then(|test| test.description.clone())
                .unwrap_or_default();
            self.rows.push(Row {
                id,
                depth: if self.state.flat { 0 } else { depth },
                label: label.to_owned(),
                description: desc,
                status,
                duration: item.and_then(|t| t.duration),
                expandable: !leaf,
                open,
                busy: item.map_or(self.controller.busy, |t| t.busy),
            });
        }
        let mut any = matches;
        for &child in children {
            let (next, matched) = self.visit(
                Some(child),
                depth + usize::from(!root_hidden),
                visible && (open || root_hidden || self.state.flat),
                false,
            );
            if priority(next) > priority(status) {
                status = next;
            }
            any |= matched;
        }
        if show {
            if filtering && !any {
                self.rows.truncate(idx)
            } else {
                self.rows[idx].status = status;
            }
        }
        (status, any)
    }
}
impl State {
    pub(super) fn rebuild(&mut self) {
        let terms = self
            .filter
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        let mut rows = Vec::new();
        let mut failures = Vec::new();
        let mut totals = Totals::default();
        let single = self.controllers.len() + self.native.controllers.len() == 1;
        for (source, controller) in self
            .controllers
            .iter()
            .map(|c| (Source::Extension(c.key), c))
            .chain(
                self.native
                    .controllers
                    .iter()
                    .map(|c| (Source::Builtin(c.key), c)),
            )
        {
            let mut tree = Tree {
                source,
                controller,
                state: self,
                filters: &terms,
                rows: &mut rows,
                totals: &mut totals,
                failures: &mut failures,
            };
            tree.visit(None, 0, true, single && !controller.items.is_empty());
        }
        self.rows = rows;
        self.totals = totals;
        self.recent_failures = failures;
        self.update_result_items();
        self.dirty = false;
    }
}

const RUN: &str = "\u{eb2c}";

#[derive(Debug)]
pub(super) enum Click {
    Toggle(TestId),
    Select(TestId),
    Launch(Request),
    Output(TestId),
    Copy(String),
}
fn icon_button(ui: &mut Ui, r: Rect, id: Id, icon: &str, label: &str) -> Response {
    let response = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let (hover, press) = button_motion(ui, &response);
    let p = ui.painter();
    if hover > 0. {
        p.rect_filled(
            r.shrink(1. + press),
            4,
            colors().input_bg.gamma_multiply(hover),
        );
    }
    p.text(
        r.center() + vec2(0., press * 0.6),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        colors().text,
    );
    response.on_hover_text(label)
}

fn row_ui(ui: &mut Ui, state: &State, row: &Row) -> Option<Click> {
    let c = colors();
    let mut clicked = None;
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
    if !ui.is_rect_visible(slot) {
        return None;
    }
    let group = state.controller(row.id.source)?;
    let item = row.id.item.and_then(|key| group.item(key));
    let area = slot.shrink2(vec2(5., 0.));
    let hovered = ui.rect_contains_pointer(area);
    let selected = state.selected == Some(row.id);
    let id = ui.make_persistent_id(("test-row", row.id));
    if hovered || selected {
        ui.painter()
            .rect_filled(area, 4, if selected { c.list_selected } else { c.hover });
    }
    let indent = 14. * row.depth as f32;
    let twist = Rect::from_center_size(area.left_center() + vec2(12. + indent, 0.), vec2(16., 20.));
    let mut end = area.right() - 5.;
    if (hovered || selected) && !state.running() && !row.busy {
        for (kind, glyph, verb) in [(2, i::DEBUG_ALT_SMALL, "Debug"), (1, RUN, "Run")] {
            if group.profile(kind, item).is_none() || end < twist.right() + 76. {
                continue;
            }
            let rect = Rect::from_center_size(pos2(end - 10., area.center().y), vec2(20., 20.));
            if icon_button(
                ui,
                rect,
                id.with(kind),
                glyph,
                &format!("{verb} {}", row.label),
            )
            .clicked()
            {
                clicked = Some(Click::Launch(Request::new(Scope::Item(row.id), kind)));
            }
            end -= 21.;
        }
    }
    if row.expandable {
        let glyph = if row.open {
            i::CHEVRON_DOWN
        } else {
            i::CHEVRON_RIGHT
        };
        let response = ui
            .interact(twist, id.with("expand"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        ui.painter().text(
            twist.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(16.),
            c.text,
        );
        if response.clicked() {
            clicked = Some(Click::Toggle(row.id));
        }
    }
    let location = twist.right_center() + vec2(9., 0.);
    let (glyph, color) = result_style(row.status);
    if row.busy || row.status == Status::Running {
        Spinner::new()
            .size(13.)
            .color(c.link)
            .paint_at(ui, Rect::from_center_size(location, vec2(13., 13.)));
    } else {
        ui.painter().text(
            location,
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(16.),
            color,
        );
    }
    let left = location.x + 13.;
    let right = end.max(left + 1.);
    let text_area = Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()));
    let p = ui.painter_at(text_area);
    let label = p.layout_no_wrap(row.label.clone(), FontId::proportional(13.), c.text);
    let detail = match (row.duration, row.description.as_str()) {
        (Some(ms), "") => elapsed(ms),
        (Some(ms), s) => format!("{} · {s}", elapsed(ms)),
        (None, s) => s.to_owned(),
    };
    if !detail.is_empty() && label.size().x + 12. < text_area.width() {
        p.text(
            text_area.left_center() + vec2(label.size().x + 6., 0.),
            Align2::LEFT_CENTER,
            detail,
            FontId::proportional(12.),
            c.dim,
        );
    }
    p.galley(
        text_area.left_center() - vec2(0., label.size().y * 0.5),
        label,
        c.text,
    );
    let hit = Rect::from_min_max(pos2(twist.right(), area.top()), pos2(right, area.bottom()));
    let response = ui
        .interact(hit, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &row.label));
    let located = row.id.item.and_then(|key| group.location(key)).is_some();
    if response.clicked() {
        clicked = Some(
            if row.expandable && (!located || response.double_clicked()) {
                Click::Toggle(row.id)
            } else {
                Click::Select(row.id)
            },
        );
    }
    response.context_menu(|ui| {
        ui.set_min_width(182.);
        if !state.running() {
            for profile in group
                .profiles
                .iter()
                .filter(|profile| profile.supports(item))
            {
                let icon = match profile.kind {
                    2 => i::DEBUG_ALT_SMALL,
                    3 => COVERAGE,
                    _ => RUN,
                };
                if ui.button(format!("{icon}  {}", profile.label)).clicked() {
                    clicked = Some(Click::Launch(Request {
                        scope: Scope::Item(row.id),
                        kind: profile.kind,
                        profile: Some(profile.key),
                        continuous: false,
                    }));
                    ui.close();
                }
                if profile.continuous
                    && ui
                        .button(format!("Run {} Continuously", profile.label))
                        .clicked()
                {
                    clicked = Some(Click::Launch(Request {
                        scope: Scope::Item(row.id),
                        kind: profile.kind,
                        profile: Some(profile.key),
                        continuous: true,
                    }));
                    ui.close();
                }
            }
            ui.separator();
        }
        if located && ui.button("Go to Test").clicked() {
            clicked = Some(Click::Select(row.id));
            ui.close();
        }
        if ui.button("Show Test Output").clicked() {
            clicked = Some(Click::Output(row.id));
            ui.close();
        }
        if let Some(message) = item.and_then(|t| t.message.as_ref())
            && ui.button("Copy Failure Message").clicked()
        {
            clicked = Some(Click::Copy(message.clone()));
            ui.close();
        }
        if ui.button("Copy Test Name").clicked() {
            clicked = Some(Click::Copy(row.label.clone()));
            ui.close();
        }
    });
    response.on_hover_ui(|ui| {
        ui.set_max_width(360.);
        ui.label(RichText::new(&row.label).font(semibold(13.)));
        let provider = if group.extension.is_empty() {
            group.label.as_str()
        } else {
            group.extension.as_str()
        };
        ui.weak(format!("{} · {}", row.status.label(), provider));
        if let Some(message) = item.and_then(|t| t.message.as_ref()) {
            ui.separator();
            ui.label(RichText::new(clip(message, 420)).monospace());
        }
    });
    clicked
}

impl App {
    pub(super) fn test_click(&mut self, ctx: &Context, click: Click) {
        match click {
            Click::Toggle(id) => {
                self.testing.selected = Some(id);
                let unresolved = if let (Source::Extension(controller), Some(key)) =
                    (id.source, id.item)
                    && self.testing.controller(id.source).is_some_and(|group| {
                        group.children_of(id.item).is_empty()
                            && group
                                .item(key)
                                .is_some_and(|item| item.can_resolve && !item.busy)
                    }) {
                    self.test_control(json!({"op":"testControl","action":"resolve","controller":controller,"item":key}));
                    true
                } else {
                    false
                };
                if unresolved || !self.testing.collapsed.insert(id) {
                    self.testing.collapsed.remove(&id);
                }
                self.testing.dirty = true;
            }
            Click::Select(id) => {
                self.testing.selected = Some(id);
                let Some((path, line, col)) = self
                    .testing
                    .controller(id.source)
                    .and_then(|c| id.item.and_then(|key| c.location(key)))
                else {
                    return;
                };
                let path = path.to_owned();
                if self.trusted
                    && self
                        .project
                        .root_for(&path)
                        .is_some_and(|root| discovery::inside(&path, root))
                    && path.is_file()
                    && !workspace_actions::is_workspace_file(&path)
                {
                    if self.doc().path.as_deref() != Some(&path)
                        || self.welcome
                        || self.review.is_some()
                    {
                        self.open(path.clone());
                    }
                    if self.doc().path.as_ref() == Some(&path) {
                        let b = &self.doc().b;
                        let row = line.min(b.lines().saturating_sub(1));
                        let text = b.rope.line(row);
                        let col = text.utf16_cu_to_char(col.min(text.len_utf16_cu()));
                        self.doc_mut().go(row, col);
                    }
                } else {
                    self.notice("Test source is not available in the trusted workspace.");
                }
            }
            Click::Launch(request) => self.test_queue(ctx, request),
            Click::Output(id) => {
                self.testing.history.index = None;
                let fallback = self.testing.recent_failures.iter().find(|failed| {
                    failed.source == id.source
                        && (id.item.is_none()
                            || self.testing.controller(id.source).is_some_and(|c| {
                                failed
                                    .item
                                    .zip(id.item)
                                    .is_some_and(|(key, parent)| c.in_group(key, parent))
                            }))
                });
                self.testing.selected_result = fallback
                    .copied()
                    .or(Some(id).filter(|id| id.item.is_some()));
                self.show_test_results(ctx);
            }
            Click::Copy(text) => ctx.copy_text(text),
        }
        ctx.request_repaint();
    }

    fn test_filter_ui(&mut self, ui: &mut Ui) {
        let s = &mut self.testing;
        let c = colors();
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
        let r = slot.shrink2(vec2(12., 4.));
        let id = ui.make_persistent_id("test-list-filter");
        let focused = ui.memory(|m| m.has_focus(id));
        let icon = Rect::from_center_size(r.right_center() - vec2(13., 0.), vec2(21., 21.));
        let p = ui.painter_at(r);
        p.rect(
            r,
            4,
            c.input_bg,
            Stroke::new(1f32, if focused { c.focus } else { c.input_edge }),
            StrokeKind::Inside,
        );
        let area = Rect::from_min_max(r.min + vec2(6., 0.), pos2(icon.left() - 4., r.bottom()));
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(area)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(area);
                if s.filter.is_empty() {
                    let mut job = egui::text::LayoutJob::simple_singleline(
                        "Filter (e.g. text, !exclude, @tag)".into(),
                        FontId::proportional(13.),
                        c.dim,
                    );
                    job.wrap = egui::text::TextWrapping::truncate_at_width(area.width());
                    let label = p.layout_job(job);
                    p.galley(
                        area.left_center() - vec2(0., label.size().y * 0.5),
                        label,
                        c.dim,
                    );
                }
                let edit = ui.add(
                    TextEdit::singleline(&mut s.filter)
                        .id(id)
                        .frame(false)
                        .char_limit(512)
                        .font(FontId::proportional(13.))
                        .desired_width(area.width())
                        .margin(Margin::ZERO),
                );
                if edit.changed() {
                    s.dirty = true;
                }
                if std::mem::take(&mut s.filter_focus) {
                    edit.request_focus();
                }
                if focused && ui.input(|input| input.key_pressed(Key::Escape)) {
                    s.filter.clear();
                    s.dirty = true;
                    edit.surrender_focus();
                }
            },
        );
        if s.failed_only || s.current_only {
            p.rect_filled(icon, 3, c.list_selected);
        }
        let menu = icon_button(ui, icon, id.with("menu"), i::FILTER, "Filter Tests");
        Popup::menu(&menu).width(206.).show(|ui| {
            ui.set_min_width(188.);
            if ui
                .checkbox(&mut s.failed_only, "Show Only Failed Tests")
                .changed()
            {
                s.dirty = true;
            }
            if ui
                .checkbox(&mut s.current_only, "Active File Only")
                .changed()
            {
                s.dirty = true;
            }
            ui.separator();
            for (name, value) in [
                ("Executed Tests", "@executed"),
                ("Passed Tests", "@passed"),
                ("Skipped Tests", "@skipped"),
                ("Running Tests", "@running"),
            ] {
                if ui.button(name).clicked() {
                    s.filter = value.into();
                    s.dirty = true;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Clear All Filters").clicked() {
                s.filter.clear();
                s.failed_only = false;
                s.current_only = false;
                s.dirty = true;
                ui.close();
            }
        });
    }
    fn test_summary_ui(&mut self, ui: &mut Ui) {
        let totals = self.testing.totals;
        if totals.completed() == 0 && !self.testing.running() {
            return;
        }
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 27.), Sense::hover());
        let r = bar.shrink2(vec2(12., 0.));
        let anchor = r.left_top() + vec2(0., 10.);
        let count = totals.passed + totals.failed;
        let mut title = if self.testing.running() {
            format!("Running {}/{} tests", totals.completed(), totals.all)
        } else if count == 0 {
            format!("{} skipped", totals.skipped)
        } else {
            format!(
                "{}/{} passed ({:.0}%)",
                totals.passed,
                count,
                100. * totals.passed as f32 / count as f32
            )
        };
        if totals.skipped > 0 && count > 0 {
            title.push_str(&format!(", {} skipped", totals.skipped));
        }
        let result = Rect::from_center_size(pos2(r.right() - 10., anchor.y), vec2(20., 20.));
        let p = ui.painter_at(Rect::from_min_max(
            r.min,
            pos2(result.left() - 2., r.bottom()),
        ));
        p.text(
            anchor,
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(12.),
            colors().text,
        );
        if self.testing.running() && totals.all > 0 {
            let width = (r.width() - 24.) * totals.completed() as f32 / totals.all as f32;
            p.hline(
                r.left()..=r.left() + width,
                r.bottom() - 4.,
                Stroke::new(2f32, colors().link),
            );
        }
        if icon_button(
            ui,
            result,
            ui.id().with("results"),
            CHECKLIST,
            "Show Test Results",
        )
        .clicked()
        {
            self.show_test_results(ui.ctx());
        }
    }
    pub(crate) fn test_header_ui(&mut self, ui: &mut Ui) {
        if !self.has_folder || !self.trusted {
            return;
        }
        ui.spacing_mut().item_spacing.x = 1.;
        let ctx = ui.ctx().clone();
        let menu = terminal::menu_control(ui, i::ELLIPSIS, "Views and More Actions");
        Popup::menu(&menu).width(238.).show(|ui| {
            ui.set_min_width(216.);
            if ui.button("Show Test Results").clicked() {
                self.show_test_results(&ctx);
                ui.close();
            }
            if ui.button("Rerun Failed Tests").clicked() {
                self.test_queue(&ctx, Request::new(Scope::Failed, 1));
                ui.close();
            }
            if ui.button("Rerun Last Run").clicked() {
                self.test_queue(&ctx, Request::new(Scope::Last, 1));
                ui.close();
            }
            ui.separator();
            if ui.button("Filter Tests").clicked() {
                self.testing.filter_focus = true;
                ui.close();
            }
            if ui
                .button(if self.testing.flat {
                    format!("{}  View as Tree", i::LIST_TREE)
                } else {
                    format!("{LIST}  View as List")
                })
                .clicked()
            {
                self.testing.flat = !self.testing.flat;
                self.testing.dirty = true;
                ui.close();
            }
            if ui.button("Collapse All").clicked() {
                self.testing.collapsed.extend(
                    self.testing
                        .rows
                        .iter()
                        .filter(|row| row.expandable)
                        .map(|row| row.id),
                );
                self.testing.dirty = true;
                ui.close();
            }
            if ui.button("Expand All").clicked() {
                self.testing.collapsed.clear();
                self.testing.dirty = true;
                ui.close();
            }
            ui.separator();
            if ui.button("Clear All Results").clicked() {
                self.test_clear();
                ui.close();
            }
        });
        if self.testing.busy() || self.testing.pending.is_some() {
            if btn(ui, STOP, "Cancel Test Run") {
                self.test_cancel();
            }
        } else {
            let supported = |kind| {
                self.testing
                    .controllers
                    .iter()
                    .chain(&self.testing.native.controllers)
                    .any(|c| c.profiles.iter().any(|p| p.kind == kind))
            };
            let (debug, coverage) = (supported(2), supported(3));
            if coverage
                && ui.available_width() >= 96.
                && btn(ui, COVERAGE, "Run All Tests with Coverage")
            {
                self.test_queue(&ctx, Request::new(Scope::All, 3));
            }
            if debug
                && ui.available_width() >= 72.
                && btn(ui, i::DEBUG_ALT_SMALL, "Debug All Tests")
            {
                self.test_queue(&ctx, Request::new(Scope::All, 2));
            }
            if btn(ui, i::RUN_ALL, "Run All Tests") {
                self.test_queue(&ctx, Request::new(Scope::All, 1));
            }
            if btn(ui, i::REFRESH, "Refresh Tests") {
                self.test_refresh(&ctx, true);
            }
        }
    }
    pub(crate) fn testing_ui(&mut self, ui: &mut Ui) {
        if !self.has_folder || !self.trusted {
            Frame::NONE.inner_margin(20).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 9.;
                if !self.has_folder {
                    ui.label("Open a folder to discover and run tests.");
                    if ui.link("Open Folder").clicked() {
                        self.action(ui.ctx(), Action::Folder);
                    }
                } else {
                    ui.label("Testing requires a trusted workspace.");
                    if ui.link("Manage Workspace Trust").clicked() {
                        self.trust_dialog = true;
                    }
                }
            });
            return;
        }
        let current = self.doc().path.clone();
        if self.testing.filter_path != current {
            self.testing.filter_path = current;
            self.testing.dirty = true;
        }
        ui.spacing_mut().item_spacing.y = 0.;
        self.test_filter_ui(ui);
        if self.testing.dirty {
            self.testing.rebuild();
        }
        self.test_summary_ui(ui);
        if let Some(message) = &self.testing.error {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.colored_label(colors().red, message);
                });
        }
        if self.testing.host_truncated || self.testing.native.truncated {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.weak("Showing a limited set of tests in this large workspace.");
                });
        }
        if self.testing.rows.is_empty() {
            Frame::NONE.inner_margin(20).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.;
                if self.testing.scan.is_some()
                    || self.project.indexing
                    || (self.testing.watching && !self.testing.host_ready)
                {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Discovering tests…");
                    });
                } else if self.testing.totals.all > 0 {
                    ui.label("No tests match the current filter.");
                    if ui.link("Clear Filters").clicked() {
                        self.testing.filter.clear();
                        self.testing.failed_only = false;
                        self.testing.current_only = false;
                        self.testing.dirty = true;
                    }
                } else {
                    ui.label("No tests have been found in this workspace.");
                    ui.label("Add tests using node:test or Cargo, or install a testing extension.");
                    if wide_primary_button(ui, "Browse Extensions", ui.available_width()).clicked()
                    {
                        self.action(ui.ctx(), Action::Extensions);
                    }
                }
            });
            return;
        }
        let mut click = None;
        ScrollArea::vertical()
            .id_salt("testing-list")
            .auto_shrink([false, false])
            .show_rows(ui, 22., self.testing.rows.len(), |ui, range| {
                for n in range {
                    if let Some(action) = row_ui(ui, &self.testing, &self.testing.rows[n]) {
                        click = Some(action);
                    }
                }
            });
        if let Some(click) = click {
            self.test_click(ui.ctx(), click);
        }
    }
}
