//! The results tab follows the workbench's tree-right layout. Raw output is
//! always retained. Compact display applies only to our own Node TAP runner.
use super::view::{elapsed, result_style};
use super::*;
use crate::icons as i;

const RERUN: &str = "\u{ebc0}";
const STOP: &str = "\u{ead7}";
struct Previous {
    title: String,
    output: String,
    status: Status,
}
#[derive(Default)]
pub(super) struct History {
    title: String,
    tests: Vec<TestId>,
    prior: VecDeque<Previous>,
    pub(super) index: Option<usize>,
    compact: String,
    raw: bool,
    can_compact: bool,
    pub dirty: bool,
    hidden: bool,
    collapsed: bool,
    fraction: Option<f32>,
}
impl History {
    fn archive(&mut self, text: &mut String, totals: Totals) {
        if !self.title.is_empty() && (!text.is_empty() || totals.completed() > 0) {
            let mut output = std::mem::take(text);
            if output.is_empty() {
                output = format!(
                    "{} passed, {} failed, {} skipped",
                    totals.passed, totals.failed, totals.skipped
                );
            }
            self.prior.push_front(Previous {
                title: std::mem::take(&mut self.title),
                output,
                status: if totals.failed > 0 {
                    Status::Failed
                } else if totals.passed > 0 {
                    Status::Passed
                } else {
                    Status::Skipped
                },
            });
            self.prior.truncate(8);
        }
        self.collapsed = false;
        self.index = None;
        self.dirty = true;
        self.tests.clear();
        text.clear();
    }
    fn text<'a>(&'a self, raw: &'a str) -> &'a str {
        if let Some(previous) = self.index.and_then(|i| self.prior.get(i)) {
            &previous.output
        } else if self.can_compact && !self.raw && !self.compact.is_empty() {
            &self.compact
        } else {
            raw
        }
    }
    fn refresh(&mut self, raw: &str) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.compact.clear();
        if self.can_compact && raw.contains("TAP version ") {
            let mut failing = false;
            for line in raw.lines() {
                let s = line.trim_start();
                if s.starts_with("not ok ") {
                    failing = true;
                }
                if s == "..." {
                    failing = false;
                    continue;
                }
                if s.starts_with("TAP version ")
                    || s.starts_with("# Subtest: ")
                    || s == "---"
                    || s.starts_with("type: '")
                    || s.starts_with("duration_ms: ")
                    || s.starts_with("1..")
                {
                    continue;
                }
                if let Some(result) = s.strip_prefix("ok ").or_else(|| s.strip_prefix("not ok ")) {
                    let label = result.split_once(" - ").map_or(result, |(_, title)| title);
                    let status = if s.starts_with("not ok ") {
                        "FAIL"
                    } else if s.contains(" # SKIP") || s.contains(" # TODO") {
                        "SKIP"
                    } else {
                        "PASS"
                    };
                    self.compact.push_str(status);
                    self.compact.push_str("  ");
                    self.compact.push_str(label);
                    self.compact.push('\n');
                } else if failing || !s.is_empty() {
                    self.compact.push_str(line);
                    self.compact.push('\n');
                }
            }
        }
    }
}
impl State {
    pub(super) fn begin_results(&mut self, plan: &Plan) {
        let label = if plan.ids.len() == 1 {
            let id = plan.ids[0];
            self.controller(id.source).map(|c| {
                id.item
                    .and_then(|item| c.item(item))
                    .map(|item| item.label.clone())
                    .unwrap_or_else(|| c.label.clone())
            })
        } else {
            None
        };
        let title = if plan.local.len() == 1 && plan.host.is_empty() {
            let unit = &plan.local[0].unit;
            let file = unit.file.file_name().unwrap_or_default().to_string_lossy();
            let name = if unit.provider() == discovery::NODE {
                "Node.js"
            } else {
                "Cargo"
            };
            format!("{name} · {file}")
        } else {
            label.unwrap_or_else(|| "Test Run".to_owned())
        };
        self.history.archive(&mut self.output, self.totals);
        self.history.title = title;
        self.history.can_compact = plan.host.is_empty()
            && !plan.local.is_empty()
            && plan
                .local
                .iter()
                .all(|t| t.unit.provider() == discovery::NODE);
    }
    pub(super) fn update_result_items(&mut self) {
        let selected: HashSet<TestId> = self.last.iter().copied().collect();
        let mut results = Vec::new();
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
            let whole = selected.is_empty() || selected.contains(&TestId::new(source, None));
            for item in &controller.items {
                if item.status == Status::Unset
                    || !controller.children_of(Some(item.key)).is_empty()
                {
                    continue;
                }
                if !whole {
                    let mut included = false;
                    let mut next = Some(item.key);
                    for _ in 0..64 {
                        let Some(id) = next else { break };
                        if selected.contains(&TestId::new(source, Some(id))) {
                            included = true;
                            break;
                        }
                        next = controller.item(id).and_then(|item| item.parent);
                    }
                    if !included {
                        continue;
                    }
                }
                results.push(TestId::new(source, Some(item.key)));
            }
        }
        results.sort_by_key(|id| {
            self.controller(id.source)
                .and_then(|c| id.item.and_then(|key| c.item(key)))
                .is_none_or(|item| !item.status.failed())
        });
        self.history.tests = results;
    }
    fn selected_test(&self) -> Option<&Item> {
        let id = self.selected_result?;
        self.controller(id.source)?.item(id.item?)
    }
}

fn tree_line(
    ui: &mut Ui,
    depth: f32,
    icon: &str,
    color: Color32,
    name: &str,
    detail: &str,
    selected: bool,
) -> Response {
    let (slot, response) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::click());
    let r = slot.shrink2(vec2(5., 0.));
    let p = ui.painter_at(r);
    let c = colors();
    if selected || response.hovered() {
        p.rect_filled(r, 4, if selected { c.list_selected } else { c.hover });
    }
    let start = r.left_center() + vec2(12. + depth, 0.);
    p.text(
        start,
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        color,
    );
    let text = p.text(
        start + vec2(14., 0.),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.),
        c.text,
    );
    if !detail.is_empty() {
        p.text(
            text.right_center() + vec2(7., 0.),
            Align2::LEFT_CENTER,
            detail,
            FontId::proportional(12.),
            c.dim,
        );
    }
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(name)
}
enum Pick {
    Output,
    Previous(usize),
    Item(TestId),
    Toggle,
    Goto(TestId),
}
fn history_ui(ui: &mut Ui, state: &State) -> Option<Pick> {
    let history = &state.history;
    let count = if history.collapsed {
        0
    } else {
        history.tests.len()
    };
    let selected = history.index.is_none() && state.selected_result.is_none();
    let mut pick = None;
    ui.spacing_mut().item_spacing.y = 0.;
    ScrollArea::vertical()
        .id_salt("testing-result-list")
        .auto_shrink([false, false])
        .show_rows(ui, 22., 1 + count + history.prior.len(), |ui, range| {
            for n in range {
                if n == 0 {
                    let icon = if history.tests.is_empty() {
                        i::OUTPUT
                    } else if history.collapsed {
                        i::CHEVRON_RIGHT
                    } else {
                        i::CHEVRON_DOWN
                    };
                    let title = if history.title.is_empty() {
                        "Test Output"
                    } else {
                        &history.title
                    };
                    let detail = if state.running() {
                        "Running".into()
                    } else if history.tests.is_empty() {
                        String::new()
                    } else {
                        format!("{} tests", history.tests.len())
                    };
                    let resp = tree_line(ui, 0., icon, colors().dim, title, &detail, selected);
                    if resp.clicked() {
                        pick = Some(
                            if !history.tests.is_empty()
                                && resp
                                    .interact_pointer_pos()
                                    .is_some_and(|p| p.x < resp.rect.left() + 27.)
                            {
                                Pick::Toggle
                            } else {
                                Pick::Output
                            },
                        );
                    }
                } else if n <= count {
                    let id = history.tests[n - 1];
                    let Some(item) = state
                        .controller(id.source)
                        .and_then(|c| id.item.and_then(|key| c.item(key)))
                    else {
                        continue;
                    };
                    let (glyph, color) = result_style(item.status);
                    let detail = item.duration.map(elapsed).unwrap_or_default();
                    let resp = tree_line(
                        ui,
                        16.,
                        glyph,
                        color,
                        &item.label,
                        &detail,
                        state.selected_result == Some(id),
                    );
                    if resp.double_clicked() {
                        pick = Some(Pick::Goto(id));
                    } else if resp.clicked() {
                        pick = Some(Pick::Item(id));
                    }
                } else {
                    let index = n - 1 - count;
                    let old = &history.prior[index];
                    let (glyph, color) = result_style(old.status);
                    if tree_line(
                        ui,
                        0.,
                        glyph,
                        color,
                        &old.title,
                        "Previous run",
                        history.index == Some(index),
                    )
                    .clicked()
                    {
                        pick = Some(Pick::Previous(index));
                    }
                }
            }
        });
    pick
}

impl App {
    pub(crate) fn test_results_actions(&mut self, ui: &mut Ui) {
        if !self.trusted {
            return;
        }
        if self.testing.running() {
            if btn(ui, STOP, "Cancel Test Run") {
                self.test_cancel();
            }
        } else if btn(ui, RERUN, "Rerun Last Run") {
            self.test_queue(ui.ctx(), Request::new(Scope::Last, 1));
        }
        let history = &mut self.testing.history;
        if ui.available_width() >= 72.
            && btn(
                ui,
                i::HISTORY,
                if history.hidden {
                    "Show Test History"
                } else {
                    "Hide Test History"
                },
            )
        {
            history.hidden = !history.hidden;
        }
        if ui.available_width() >= 72.
            && history.can_compact
            && history.index.is_none()
            && btn(
                ui,
                i::OUTPUT,
                if history.raw {
                    "Show Compact Results"
                } else {
                    "Show Raw Test Output"
                },
            )
        {
            history.raw = !history.raw;
            self.testing.reveal_output = true;
        }
        if ui.available_width() >= 48. && btn(ui, i::COPY, "Copy Test Output") {
            let text = self
                .testing
                .selected_test()
                .and_then(|item| item.message.as_deref())
                .or_else(|| {
                    self.testing
                        .history
                        .index
                        .and_then(|n| self.testing.history.prior.get(n))
                        .map(|entry| entry.output.as_str())
                })
                .unwrap_or(&self.testing.output);
            ui.ctx().copy_text(text.to_owned());
        }
        if btn(ui, i::CLEAR_ALL, "Clear All Results") {
            self.test_clear();
        }
    }
    pub(crate) fn test_results_ui(&mut self, ui: &mut Ui) {
        if !self.has_folder || !self.trusted {
            ui.weak("Trust a workspace before running tests.");
            return;
        }
        if self.testing.dirty {
            self.testing.rebuild();
        }
        self.testing.history.refresh(&self.testing.output);
        let c = colors();
        let body = ui.max_rect();
        let mut content = body;
        let mut go = None;
        if !self.testing.history.hidden && body.width() > 240. {
            let width = (body.width() * self.testing.history.fraction.unwrap_or(0.5))
                .clamp(100., body.width() - 100.);
            let divider = body.left() + width;
            content.max.x = divider;
            let right = Rect::from_min_max(pos2(divider + 1., body.top()), body.max);
            let mut choice = None;
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(right)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_clip_rect(right);
                    choice = history_ui(ui, &self.testing);
                },
            );
            let grip = Rect::from_min_max(
                pos2(divider - 2., body.top()),
                pos2(divider + 3., body.bottom()),
            );
            let dragged = ui
                .interact(
                    grip,
                    ui.id().with("testing-results-split"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            if dragged.double_clicked() {
                self.testing.history.fraction = None;
            } else if dragged.dragged()
                && let Some(pointer) = dragged.interact_pointer_pos()
            {
                self.testing.history.fraction =
                    Some(((pointer.x - body.left()) / body.width()).clamp(0., 1.));
            }
            ui.painter().vline(
                divider,
                body.y_range(),
                if dragged.hovered() || dragged.dragged() {
                    Stroke::new(2f32, c.focus)
                } else {
                    Stroke::new(1f32, c.line)
                },
            );
            if let Some(pick) = choice {
                match pick {
                    Pick::Toggle => {
                        self.testing.history.collapsed = !self.testing.history.collapsed
                    }
                    Pick::Output => {
                        self.testing.history.index = None;
                        self.testing.selected_result = None;
                    }
                    Pick::Previous(n) => {
                        self.testing.history.index = Some(n);
                        self.testing.selected_result = None;
                    }
                    Pick::Item(id) => {
                        self.testing.history.index = None;
                        self.testing.selected_result = Some(id);
                    }
                    Pick::Goto(id) => go = Some(id),
                }
                self.testing.reveal_output = true;
            }
        }
        let selected = self.testing.selected_result;
        let reset_scroll = std::mem::take(&mut self.testing.reveal_output);
        let end = std::mem::take(&mut self.testing.scroll_end);
        let bounds = Rect::from_min_max(content.min + vec2(20., 6.), content.max - vec2(7., 6.));
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(bounds)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(bounds);
                let item = self.testing.selected_test();
                if let Some(item) = item {
                    ui.horizontal(|ui| {
                        let (glyph, color) = result_style(item.status);
                        ui.colored_label(color, glyph);
                        ui.add(
                            Label::new(RichText::new(&item.label).font(semibold(13.))).truncate(),
                        );
                        if let Some(ms) = item.duration {
                            ui.weak(elapsed(ms));
                        }
                        if btn(ui, i::GO_TO_FILE, "Go to Test") {
                            go = selected;
                        }
                    });
                    ui.separator();
                }
                let history = &self.testing.history;
                let output = if let Some(item) = item {
                    item.message
                        .as_deref()
                        .unwrap_or_else(|| item.status.label())
                } else {
                    history.text(&self.testing.output)
                };
                if output.trim().is_empty() {
                    if self.testing.running() {
                        ui.weak("Waiting for test output…");
                    } else if self.testing.totals.completed() > 0 {
                        ui.weak(format!(
                            "{} passed, {} failed, {} skipped",
                            self.testing.totals.passed,
                            self.testing.totals.failed,
                            self.testing.totals.skipped
                        ));
                    } else {
                        ui.weak("Run a test to see its results.");
                    }
                    return;
                }
                ui.spacing_mut().item_spacing.y = 0.;
                let mut scroll = ScrollArea::both()
                    .id_salt(("testing-output", selected, history.index, history.raw))
                    .auto_shrink([false, false])
                    .stick_to_bottom(selected.is_none() && history.index.is_none());
                if reset_scroll {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                if end && selected.is_none() {
                    scroll = scroll.vertical_scroll_offset(f32::MAX);
                }
                scroll.show_rows(ui, 17., output.lines().count(), |ui, range| {
                    for line in output.lines().skip(range.start).take(range.len()) {
                        let color = if line.trim_start().starts_with("not ok ")
                            || line.ends_with("... FAILED")
                            || line.starts_with("FAIL ")
                        {
                            c.red
                        } else if line.trim_start().starts_with("ok ")
                            || line.ends_with("... ok")
                            || line.starts_with("PASS ")
                        {
                            c.green
                        } else if line.starts_with("# ") || line.starts_with("SKIP ") {
                            c.dim
                        } else {
                            c.text
                        };
                        let text = RichText::new(line)
                            .font(FontId::monospace(13.))
                            .color(color);
                        let (r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width().max(1.), 17.),
                            Sense::hover(),
                        );
                        ui.scope_builder(
                            UiBuilder::new()
                                .max_rect(r)
                                .layout(Layout::left_to_right(Align::Center)),
                            |ui| {
                                ui.add(Label::new(text).selectable(true).extend());
                            },
                        );
                    }
                });
            },
        );
        if let Some(id) = go {
            self.test_click(ui.ctx(), super::view::Click::Select(id));
        }
    }
}

#[cfg(test)]
impl History {
    pub(super) fn has_previous_for_test(&self) -> bool {
        !self.prior.is_empty()
    }
}
