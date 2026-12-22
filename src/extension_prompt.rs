//! Keyboard, pointer and async extension interaction for QuickPick and InputBox.
//! Session keys isolate new prompts. Revisions identify the exact item list
//! that was painted, so a late reply cannot accept a newer item by accident.
use super::*;
use crate::extension_ui::truncate;
use egui::text::{CCursor, CCursorRange};
use std::collections::{BTreeSet, VecDeque};
use std::sync::LazyLock;

// Matched to the bundled font. Source @vscode/codicons, CC BY 4.0,
// distributed with assets/CODICONS-LICENSE.txt.
static ICONS: LazyLock<HashMap<&'static str, char>> = LazyLock::new(|| {
    include_str!("../assets/codicon.csv")
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut cols = line.split(',');
            Some((cols.next()?, cols.next()?.chars().next()?))
        })
        .collect()
});
pub fn codicon(name: &str) -> Option<char> {
    ICONS.get(name.split('~').next()?).copied()
}
pub(super) fn label(text: &str) -> String {
    let mut rest = text;
    let mut out = String::with_capacity(text.len());
    while let Some((head, tail)) = rest.split_once("$(") {
        if let Some(prefix) = head.strip_suffix('\\') {
            out.push_str(prefix);
            out.push_str("$(");
            rest = tail;
            continue;
        }
        out.push_str(head);
        if let Some((name, end)) = tail.split_once(')')
            && let Some(ch) = crate::extensions::codicon(name)
        {
            out.push(ch);
            rest = end;
        } else {
            out.push_str("$(");
            rest = tail;
        }
    }
    out.push_str(rest);
    out.replace(['\r', '\n', '\t'], " ")
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
fn chars_for_utf16(text: &str, offset: usize) -> usize {
    let mut position = 0;
    text.chars()
        .take_while(|c| {
            position += c.len_utf16();
            position <= offset
        })
        .count()
}
fn number(v: &Value) -> Option<usize> {
    v.as_u64()?.try_into().ok()
}

struct Action {
    icon: String,
    tip: String,
    location: u64,
    checked: Option<bool>,
    back: bool,
}
impl Action {
    fn actions(row: &Value) -> Vec<Self> {
        row["buttons"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .map(|button| {
                let name = string(&button["icon"]);
                let tip = string(&button["tooltip"]);
                Self {
                    icon: codicon(name).unwrap_or('\u{ea7c}').to_string(),
                    tip: if !tip.is_empty() {
                        tip
                    } else if name.is_empty() {
                        "Action"
                    } else {
                        name
                    }
                    .to_owned(),
                    location: button["location"].as_u64().unwrap_or(1),
                    checked: button["checked"].as_bool(),
                    back: name == "arrow-left",
                }
            })
            .collect()
    }
    fn paint(&self, ui: &mut Ui, area: Rect, id: Id, fg: Color32) -> bool {
        let response = ui
            .interact(area, id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response
            .widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &self.tip));
        let (hover, press) = button_motion(ui, &response);
        let painter = ui.painter();
        if self.checked == Some(true) {
            painter.rect_filled(area.shrink(1.), 4, colors().select);
            painter.rect_stroke(
                area.shrink(1.),
                4,
                Stroke::new(1f32, colors().focus),
                StrokeKind::Inside,
            );
        }
        if hover > 0. {
            painter.rect_filled(
                area.shrink(1. + press),
                4,
                colors().hover.gamma_multiply(hover),
            );
        }
        painter.text(
            area.center() + vec2(0., press),
            Align2::CENTER_CENTER,
            &self.icon,
            FontId::proportional(16.),
            fg,
        );
        let clicked = response.clicked();
        response.on_hover_text(&self.tip);
        clicked
    }
}
struct Row {
    title: String,
    description: String,
    detail: String,
    searchable: String,
    separator: bool,
    always: bool,
    buttons: Vec<Action>,
}
impl Row {
    fn parse(item: &Value, description: bool, detail: bool) -> Self {
        let mut title = label(string(&item["label"]));
        if let Some(icon) = codicon(string(&item["icon"])) {
            title = format!("{icon}  {title}");
        }
        let description_text = label(string(&item["description"]));
        let detail_text = label(string(&item["detail"]));
        let search = format!(
            "{} {} {}",
            title,
            if description { &description_text } else { "" },
            if detail { &detail_text } else { "" }
        );
        Self {
            title,
            description: description_text,
            detail: detail_text,
            searchable: search.to_lowercase(),
            separator: flag(&item["separator"]),
            always: flag(&item["alwaysShow"]),
            buttons: Action::actions(item),
        }
    }
    fn matches(&self, terms: &[&str]) -> bool {
        if self.always {
            return true;
        }
        terms.iter().all(|term| {
            if self.searchable.contains(term) {
                return true;
            }
            let mut letters = self.searchable.chars();
            term.chars().all(|q| letters.any(|c| c == q))
        })
    }
}
#[derive(Default)]
pub(super) struct Prompt {
    key: u64,
    revision: u64,
    options: Value,
    actions: Vec<Action>,
    input: String,
    rows: Vec<Row>,
    visible: Vec<usize>,
    active: Option<usize>,
    reported: Option<usize>,
    selected: BTreeSet<usize>,
    scroll: f32,
    reveal: bool,
    select_text: bool,
    focused: bool,
    row_height: f32,
    outgoing: VecDeque<Value>,
}
#[derive(Default)]
struct Interaction {
    cancel: bool,
    accept: bool,
    button: Option<(Option<usize>, usize)>,
    changed: bool,
    selection: bool,
}
impl Prompt {
    fn update(&mut self, v: &Value) {
        let Some(object) = v.as_object() else { return };
        let was_private = self.private();
        let mut refilter = false;
        for (name, value) in object {
            if !matches!(
                name.as_str(),
                "items" | "selectedItems" | "activeItems" | "value" | "op"
            ) {
                self.options[name] = value.clone();
            }
        }
        self.revision = v["revision"].as_u64().unwrap_or(self.revision);
        if self.private() != was_private {
            self.input.clear();
            self.select_text = false;
        }
        if let Some(text) = v["value"].as_str()
            && !self.private()
        {
            self.input = text.chars().take(65536).collect();
            self.select_text = true;
            refilter = true;
        }
        if object.contains_key("valueSelection") {
            self.select_text = true;
        }
        if object.contains_key("buttons") {
            self.actions = Action::actions(v);
        }
        if let Some(items) = v["items"].as_array() {
            self.rows = items
                .iter()
                .take(20000)
                .map(|item| {
                    Row::parse(
                        item,
                        flag(&self.options["matchOnDescription"]),
                        flag(&self.options["matchOnDetail"]),
                    )
                })
                .collect();
            self.row_height = if self.rows.iter().any(|r| !r.detail.is_empty()) {
                43.
            } else {
                26.
            };
            if !flag(&self.options["keepScrollPosition"]) {
                self.scroll = 0.;
            }
            self.reported = None;
            refilter = true;
        }
        if let Some(items) = v["selectedItems"].as_array() {
            self.selected = items
                .iter()
                .filter_map(number)
                .filter(|&i| self.rows.get(i).is_some_and(|r| !r.separator))
                .collect();
        }
        if let Some(items) = v["activeItems"].as_array() {
            self.active = items.first().and_then(number);
            self.reveal = self.active.is_some();
            refilter = true;
        }
        if refilter {
            self.filter();
        }
    }
    fn pick(&self) -> bool {
        self.options["kind"] == "pick"
    }
    fn private(&self) -> bool {
        flag(&self.options["password"])
    }
    fn many(&self) -> bool {
        self.pick() && flag(&self.options["canSelectMany"])
    }
    fn filter(&mut self) {
        if !self.pick() {
            return;
        }
        self.visible.clear();
        let query = self.input.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut separator = None;
        for (index, row) in self.rows.iter().enumerate() {
            if row.separator {
                separator = Some(index);
                continue;
            }
            if row.matches(&terms) {
                if let Some(index) = separator.take() {
                    self.visible.push(index);
                }
                self.visible.push(index);
            }
        }
        if self
            .active
            .is_none_or(|i| !self.visible.contains(&i) || self.rows[i].separator)
        {
            self.active = self
                .visible
                .iter()
                .copied()
                .find(|&i| !self.rows[i].separator);
            self.reveal = !flag(&self.options["keepScrollPosition"]);
        }
    }
    fn shift(&mut self, step: isize) {
        let Some(active) = self.active else {
            return;
        };
        let Some(mut index) = self.visible.iter().position(|&i| i == active) else {
            return;
        };
        let count = self.visible.len() as isize;
        if count == 0 {
            return;
        }
        for _ in 0..step.unsigned_abs() {
            loop {
                index = (index as isize + step.signum()).rem_euclid(count) as usize;
                if !self.rows[self.visible[index]].separator {
                    break;
                }
            }
        }
        self.active = Some(self.visible[index]);
        self.reveal = true;
    }
    fn toggle(&mut self, index: usize) {
        if !self.selected.remove(&index) {
            self.selected.insert(index);
        }
    }
    fn queue(&mut self, event: &str, value: Value) {
        self.outgoing.push_back(json!({"op":"quickInput","key":self.key,"revision":self.revision,"event":event,"value":value}));
    }
    fn finish_frame(&mut self, result: Interaction) {
        if result.cancel {
            self.outgoing.clear();
            self.queue("cancel", Value::Null);
            return;
        }
        if result.changed && !self.private() {
            self.queue("change", json!(self.input));
        }
        if self.pick() && self.active != self.reported {
            self.queue("active", json!(self.active.into_iter().collect::<Vec<_>>()));
            self.reported = self.active;
        }
        if result.selection && self.many() {
            self.queue("selection", json!(self.selected));
        }
        if let Some((item, button)) = result.button {
            let actions = match item {
                Some(i) => &self.rows[i].buttons,
                None => &self.actions,
            };
            let checked = actions.get(button).and_then(|b| b.checked).map(|b| !b);
            self.outgoing.push_back(
                json!({"op":"quickInput","key":self.key,"revision":self.revision,
                "event":"button","item":item,"button":button,"checked":checked}),
            );
        } else if result.accept {
            if !self.pick() {
                self.queue("accept", json!(self.input));
            } else if self.many() {
                self.queue("accept", json!(self.selected));
            } else if let Some(index) = self.active {
                self.queue("accept", json!(index));
            }
        }
    }

    fn header(&self, ui: &mut Ui, out: &mut Interaction) {
        let c = colors();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::hover());
        let mut x = rect.left() + 4.;
        let mut end = rect.right();
        let enabled = self.options["enabled"] != false;
        let space = |left| Rect::from_min_size(pos2(left, rect.top()), vec2(24., 24.));
        let close = Action {
            icon: icons::CLOSE.to_owned(),
            tip: "Close (Escape)".to_owned(),
            back: false,
            checked: None,
            location: 1,
        };
        end -= 24.;
        out.cancel = close.paint(ui, space(end), ui.id().with("close"), c.text);
        for (index, button) in self.actions.iter().enumerate().rev() {
            if button.location == 3 || end - x < 105. {
                continue;
            }
            let bounds = if button.back {
                let b = space(x);
                x += 26.;
                b
            } else {
                end -= 24.;
                space(end)
            };
            if button.paint(
                ui,
                bounds,
                ui.id().with(("head", index)),
                if enabled { c.text } else { c.dim },
            ) && enabled
            {
                out.button = Some((None, index));
            }
        }
        let mut title = label(string(&self.options["title"]));
        if title.is_empty() {
            title = if self.pick() { "Quick Pick" } else { "Input" }.to_owned();
        }
        if let Some(step) = number(&self.options["step"]) {
            if let Some(total) = number(&self.options["totalSteps"]) {
                title.push_str(&format!("  ({step}/{total})"));
            } else {
                title.push_str(&format!("  ({step})"));
            }
        }
        if flag(&self.options["busy"]) {
            Spinner::new().size(14.).paint_at(
                ui,
                Rect::from_center_size(pos2(end - 12., rect.center().y), vec2(15., 15.)),
            );
            end -= 24.;
        }
        let owner = string(&self.options["extension"]);
        let p = ui.painter_at(rect);
        if !owner.is_empty() && end - x > 220. {
            let width = p
                .layout_no_wrap(owner.into(), FontId::proportional(11.), c.dim)
                .size()
                .x
                .min((end - x) * 0.43);
            let edge = end - 5.;
            end -= width + 7.;
            truncate(
                &p,
                pos2(end, rect.top() + 5.),
                owner,
                FontId::proportional(11.),
                c.dim,
                edge,
            );
            end -= 8.;
        }
        truncate(
            &p,
            pos2(x, rect.top() + 4.),
            &title,
            semibold(13.),
            c.strong,
            end,
        );
    }
    fn editor(&mut self, ui: &mut Ui, out: &mut Interaction) {
        let enabled = self.options["enabled"] != false;
        let private = self.private();
        let many = self.many();
        let c = colors();
        let width = ui.available_width();
        let pick = self.pick();
        let inline: Vec<_> = self
            .actions
            .iter()
            .enumerate()
            .filter(|(_, b)| b.location == 3)
            .take(((width - 165.).max(0.) / 25.) as usize)
            .collect();
        let mut remaining = width;
        let exact = |n: usize| if n == 1 { "item" } else { "items" };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            if many {
                let mut all = self
                    .visible
                    .iter()
                    .filter(|&&i| !self.rows[i].separator)
                    .all(|i| self.selected.contains(i))
                    && self.active.is_some();
                let select = ui
                    .checkbox(&mut all, "")
                    .on_hover_text("Toggle all visible items");
                remaining -= select.rect.width() + 4.;
                if select.changed() {
                    for &index in &self.visible {
                        if self.rows[index].separator {
                            continue;
                        }
                        if all {
                            self.selected.insert(index);
                        } else {
                            self.selected.remove(&index);
                        }
                    }
                    out.selection = true;
                }
            }
            if many || !pick {
                remaining -= 47.;
            }
            remaining -= inline.len() as f32 * 28.;
            let id = ui.id().with("filter");
            let input = ui.add_sized(
                vec2(remaining.max(56.), 28.),
                TextEdit::singleline(&mut self.input)
                    .id(id)
                    .password(private)
                    .font(FontId::proportional(13.))
                    .margin(Margin::symmetric(8, 5))
                    .text_color(c.input_fg)
                    .char_limit(65536)
                    .hint_text(string(&self.options["placeholder"]))
                    .desired_width(f32::INFINITY),
            );
            if enabled {
                input.request_focus();
            }
            if self.select_text || private {
                let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                if self.select_text && !private {
                    let range = &self.options["valueSelection"];
                    let start = number(&range[0])
                        .map(|n| chars_for_utf16(&self.input, n))
                        .unwrap_or(0);
                    let end = number(&range[1])
                        .map(|n| chars_for_utf16(&self.input, n))
                        .unwrap_or_else(|| self.input.chars().count());
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(start),
                        CCursor::new(end),
                    )));
                }
                if private {
                    state.clear_undoer();
                }
                state.store(ui.ctx(), id);
                self.select_text = false;
            }
            out.changed = input.changed();
            for (index, button) in &inline {
                let (area, _) = ui.allocate_exact_size(vec2(24., 24.), Sense::hover());
                if button.paint(ui, area, ui.id().with(("filter-button", index)), c.text) {
                    out.button = Some((None, *index));
                }
            }
            if many || !pick {
                out.accept |= action_button(ui, "OK", true).clicked();
            }
        });
        if out.changed {
            self.active = None;
            self.filter();
            self.reveal = true;
        }
        if private {
            let extension = string(&self.options["extension"]);
            ui.label(
                RichText::new(format!("Only submit a password if you trust {extension}."))
                    .color(c.orange)
                    .size(12.),
            );
        }
        if many {
            let count = self.selected.len();
            ui.weak(format!(
                "{count} {} selected   ·   Ctrl+Space to toggle",
                exact(count)
            ));
        }
        let validation = &self.options["validationMessage"];
        let warning = string(&validation["message"]);
        let msg = if warning.is_empty() {
            string(&self.options["prompt"])
        } else {
            warning
        };
        if !msg.is_empty() {
            let color = match validation["severity"].as_u64() {
                Some(1) => c.link,
                Some(2) => c.orange,
                Some(3) => c.red,
                _ => c.text,
            };
            ui.add(Label::new(RichText::new(msg).color(color).size(12.)).truncate())
                .on_hover_text(msg);
        }
    }
    fn rows(&mut self, ui: &mut Ui, out: &mut Interaction) {
        if self.visible.is_empty() {
            ui.add_space(3.);
            ui.label(
                RichText::new(if flag(&self.options["busy"]) {
                    "Loading…"
                } else {
                    "No matching results"
                })
                .color(colors().dim),
            );
            return;
        }
        let height = (ui.ctx().content_rect().height() - 190.).clamp(72., 398.);
        let stride = self.row_height;
        if std::mem::take(&mut self.reveal)
            && let Some(i) = self.visible.iter().position(|&i| Some(i) == self.active)
        {
            let top = i as f32 * stride;
            if top < self.scroll {
                self.scroll = top;
            } else if top + stride > self.scroll + height {
                self.scroll = top + stride - height;
            }
        }
        let many = self.many();
        let c = colors();
        ui.spacing_mut().item_spacing.y = 0.;
        let output = ScrollArea::vertical()
            .id_salt("choices")
            .max_height(height)
            .vertical_scroll_offset(self.scroll)
            .auto_shrink([false, true])
            .show_rows(ui, stride, self.visible.len(), |ui, range| {
                for n in range {
                    let index = self.visible[n];
                    let row = &self.rows[index];
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), stride),
                        if row.separator {
                            Sense::hover()
                        } else {
                            Sense::click()
                        },
                    );
                    let p = ui.painter_at(rect);
                    if row.separator {
                        p.hline(rect.x_range(), rect.top() + 2., Stroke::new(1f32, c.rule));
                        truncate(
                            &p,
                            rect.left_center() + vec2(8., -7.),
                            &row.title,
                            semibold(11.),
                            c.dim,
                            rect.right() - 8.,
                        );
                        continue;
                    }
                    let active = self.active == Some(index);
                    let fg = if active { c.quick_selected_fg } else { c.text };
                    let dim = if active {
                        fg.gamma_multiply(0.85)
                    } else {
                        c.dim
                    };
                    let (hover, press) = button_motion(ui, &resp);
                    if active || hover > 0. {
                        p.rect_filled(
                            rect.shrink(press * 0.4),
                            4,
                            if active {
                                c.quick_selected
                            } else {
                                c.hover.gamma_multiply(hover)
                            },
                        );
                    }
                    let mut x = rect.left() + 9.;
                    let mut right = rect.right() - 8.;
                    if many {
                        let checked = self.selected.contains(&index);
                        let box_rect =
                            Rect::from_center_size(pos2(x + 6., rect.center().y), vec2(14., 14.));
                        p.rect_filled(box_rect, 3, if checked { c.blue } else { c.input_bg });
                        p.rect_stroke(
                            box_rect,
                            3,
                            Stroke::new(1f32, if checked { c.blue } else { c.input_edge }),
                            StrokeKind::Inside,
                        );
                        if checked {
                            p.text(
                                box_rect.center(),
                                Align2::CENTER_CENTER,
                                "\u{eab2}",
                                FontId::proportional(13.),
                                c.button_fg,
                            );
                        }
                        x += 23.;
                    }
                    let y = if row.detail.is_empty() {
                        rect.center().y - 8.5
                    } else {
                        rect.top() + 3.
                    };
                    let row_id = ui.id().with(("row-action", self.revision, index));
                    for (j, button) in row.buttons.iter().enumerate().rev() {
                        if right - x < 96. {
                            break;
                        }
                        let bounds = Rect::from_center_size(
                            pos2(right - 10., rect.center().y),
                            vec2(22., 22.),
                        );
                        if button.paint(ui, bounds, row_id.with(j), fg) {
                            out.button = Some((Some(index), j));
                        }
                        right -= 23.;
                    }
                    if row.description.is_empty() || right - x < 128. {
                        truncate(
                            &p,
                            pos2(x, y),
                            &row.title,
                            FontId::proportional(13.),
                            fg,
                            right,
                        );
                    } else {
                        let size = p
                            .layout_no_wrap(row.title.clone(), FontId::proportional(13.), fg)
                            .size()
                            .x;
                        let edge = x + size.min((right - x) * 0.63);
                        truncate(
                            &p,
                            pos2(x, y),
                            &row.title,
                            FontId::proportional(13.),
                            fg,
                            edge + 1.,
                        );
                        truncate(
                            &p,
                            pos2(edge + 8., y + 1.),
                            &row.description,
                            FontId::proportional(12.),
                            dim,
                            right,
                        );
                    }
                    if !row.detail.is_empty() {
                        truncate(
                            &p,
                            pos2(x, y + 18.),
                            &row.detail,
                            FontId::proportional(12.),
                            dim,
                            right,
                        );
                    }
                    resp.widget_info(|| {
                        WidgetInfo::labeled(
                            WidgetType::SelectableLabel,
                            ui.is_enabled(),
                            &row.title,
                        )
                    });
                    if resp.clicked() && out.button.is_none() {
                        self.active = Some(index);
                        if many {
                            self.toggle(index);
                            out.selection = true;
                        } else {
                            out.accept = true;
                        }
                    }
                }
            });
        self.scroll = output.state.offset.y;
    }
    fn render(&mut self, ctx: &Context) {
        let id = Id::new(("extension-quick-input", self.key));
        let screen = ctx.content_rect();
        let width = (screen.width() * 0.58)
            .clamp(420., 675.)
            .min((screen.width() - 34.).max(240.));
        let mut out = Interaction::default();
        let mut popup = egui::Frame::popup(&ctx.style())
            .fill(colors().quick_bg)
            .inner_margin(7)
            .corner_radius(7);
        popup.stroke = Stroke::new(1f32, colors().input_edge);
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, [0., 32.]))
            .frame(popup)
            .backdrop_color(Color32::from_black_alpha(20));
        let response = modal.show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(4., 4.);
            self.header(ui, &mut out);
            let enabled = self.options["enabled"] != false;
            ui.add_enabled_ui(enabled, |ui| {
                if enabled && self.focused {
                    let key = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
                    out.accept = key(Key::Enter);
                    if self.pick() {
                        if key(Key::ArrowDown) {
                            self.shift(1);
                        }
                        if key(Key::ArrowUp) {
                            self.shift(-1);
                        }
                        if key(Key::PageDown) {
                            self.shift(7);
                        }
                        if key(Key::PageUp) {
                            self.shift(-7);
                        }
                        if self.many()
                            && let Some(i) = self.active
                            && ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::Space))
                        {
                            self.toggle(i);
                            out.selection = true;
                        }
                    }
                    if self.input.is_empty()
                        && let Some(i) = self.actions.iter().position(|b| b.back)
                        && key(Key::Backspace)
                    {
                        out.button = Some((None, i));
                    }
                }
                self.editor(ui, &mut out);
                if self.pick() {
                    self.rows(ui, &mut out);
                }
            });
            self.focused = enabled;
        });
        if flag(&self.options["ignoreFocusOut"]) {
            out.cancel |= ctx.input(|i| i.key_pressed(Key::Escape));
        } else {
            out.cancel |= response.should_close();
        }
        self.finish_frame(out);
    }
}

impl Manager {
    pub(super) fn quick_message(&mut self, op: &str, value: &Value) {
        let Some(key) = value["key"].as_u64() else {
            return;
        };
        if op == "prompt" {
            if !matches!(value["kind"].as_str(), Some("pick" | "input")) {
                self.send(json!({"op":"reply","key":key,"value":null}));
                return;
            }
            let mut prompt = Prompt {
                key,
                ..Default::default()
            };
            prompt.update(value);
            self.prompt = Some(prompt);
        } else if let Some(p) = &mut self.prompt
            && p.key == key
        {
            if op == "cancelPrompt" {
                self.prompt = None;
            } else if op == "promptUpdate"
                && value["revision"].as_u64().unwrap_or(p.revision) >= p.revision
            {
                p.update(value);
            }
        }
    }
    pub fn quick_ui(&mut self, ctx: &Context) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let Some(host) = &self.host else {
            self.prompt = None;
            return;
        };
        if prompt.outgoing.is_empty() {
            prompt.render(ctx);
        }
        while let Some(event) = prompt.outgoing.front() {
            if !host.send(event.clone()) {
                // Preserve active/selection/accept ordering under backpressure.
                ctx.request_repaint_after(Duration::from_millis(12));
                return;
            }
            let close = event["event"] == "cancel";
            prompt.outgoing.pop_front();
            if close {
                self.prompt = None;
                clear_focus(ctx);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn picker() -> Value {
        json!({"op":"prompt","kind":"pick","title":"Choose a branch","key":4,"revision":3,
            "canSelectMany":true,"matchOnDescription":true,"matchOnDetail":true,"selectedItems":[1],
            "items":[{"separator":true,"label":"Branches"},{"label":"$(git-branch) main","description":"local"},
                {"separator":true,"label":"Other"},{"label":"Update","detail":"Change from staging"},
                {"label":"Explore","alwaysShow":true}]})
    }
    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            modifiers,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
        }
    }
    fn frame(ctx: &Context, p: &mut Prompt, events: Vec<egui::Event>) -> egui::FullOutput {
        let inp = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(920., 550.))),
            events,
            focused: true,
            ..Default::default()
        };
        ctx.run(inp, |ctx| p.render(ctx))
    }
    #[test]
    fn icons_filters_separators_and_selection_are_stable_across_live_updates() {
        let mut manager = Manager::default();
        manager.quick_message("prompt", &picker());
        let p = manager.prompt.as_mut().unwrap();
        assert_eq!(codicon("arrow-left"), Some('\u{ea9b}'));
        assert_eq!(label("$(sync~spin) now"), format!("{} now", icons::SYNC));
        assert_eq!(label("\\$(sync) $(unknown)"), "$(sync) $(unknown)");
        assert_eq!(p.active, Some(1));
        assert_eq!(p.visible, &[0, 1, 2, 3, 4]);
        p.shift(-1);
        assert_eq!(p.active, Some(4));
        p.shift(1);
        assert_eq!(p.active, Some(1));
        p.shift(1);
        assert_eq!(p.active, Some(3));
        p.input = "staging".into();
        p.filter();
        assert_eq!(p.visible, &[2, 3, 4]);
        p.input = "lcl".into();
        p.filter();
        assert_eq!(p.visible, &[0, 1, 2, 4]);
        assert_eq!(p.active, Some(1));
        p.toggle(4);
        p.finish_frame(Interaction {
            accept: true,
            selection: true,
            ..Default::default()
        });
        let reply = p.outgoing.pop_back().unwrap();
        assert_eq!(reply["event"], "accept");
        assert_eq!(reply["value"], json!([1, 4]));
        assert_eq!(reply["revision"], 3);
        manager.quick_message("promptUpdate", &json!({"key":4,"revision":2,"items":[]}));
        manager.quick_message("cancelPrompt", &json!({"key":8}));
        assert_eq!(manager.prompt.as_ref().unwrap().rows.len(), 5);
        manager.quick_message("promptUpdate",&json!({"key":4,"revision":4,"items":[{"label":"New"}],"selectedItems":[],"activeItems":[],"value":""}));
        assert_eq!(manager.prompt.as_ref().unwrap().active, Some(0));
        manager.quick_message("cancelPrompt", &json!({"key":4}));
        assert!(!manager.modal());
    }
    #[test]
    fn native_picker_keyboard_events_and_cancellation() {
        let ctx = Context::default();
        chrome(&ctx);
        let mut m = Manager::default();
        m.quick_message("prompt", &picker());
        let p = m.prompt.as_mut().unwrap();
        frame(&ctx, p, vec![]);
        frame(&ctx, p, vec![]);
        frame(&ctx, p, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(p.active, Some(3));
        frame(&ctx, p, vec![key(Key::Space, Modifiers::CTRL)]);
        assert!(p.selected.contains(&3));
        frame(&ctx, p, vec![egui::Event::Text("staging".to_owned())]);
        assert_eq!(p.visible, &[2, 3, 4]);
        frame(&ctx, p, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(p.outgoing.back().unwrap()["value"], json!([1, 3]));
        frame(&ctx, p, vec![key(Key::Escape, Modifiers::NONE)]);
        assert_eq!(p.outgoing.len(), 1);
        assert_eq!(p.outgoing.front().unwrap()["event"], "cancel");
    }
    #[test]
    fn native_input_uses_utf16_selection_and_masks_password_changes() {
        assert_eq!(chars_for_utf16("😀ñxo", 3), 2);
        let ctx = Context::default();
        chrome(&ctx);
        let mut m = Manager::default();
        m.quick_message(
            "prompt",
            &json!({"key":5,"kind":"input","value":"😀one","valueSelection":[2,5]}),
        );
        let p = m.prompt.as_mut().unwrap();
        frame(&ctx, p, vec![]);
        frame(&ctx, p, vec![]);
        frame(&ctx, p, vec![egui::Event::Text("two".into())]);
        assert_eq!(p.input, "😀two");
        assert_eq!(p.outgoing.front().unwrap()["event"], "change");
        m.quick_message(
            "prompt",
            &json!({"key":6,"kind":"input","password":true,"value":"prefill"}),
        );
        let p = m.prompt.as_mut().unwrap();
        assert!(p.input.is_empty());
        frame(&ctx, p, vec![]);
        frame(&ctx, p, vec![]);
        let result = frame(&ctx, p, vec![egui::Event::Text("masked".into())]);
        assert_eq!(p.input, "masked");
        assert!(p.outgoing.is_empty());
        for primitive in result.shapes {
            if let egui::Shape::Text(t) = primitive.shape {
                assert!(!t.galley.text().contains("masked"));
            }
        }
        frame(&ctx, p, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(p.outgoing.len(), 1);
        assert_eq!(p.outgoing.front().unwrap()["event"], "accept");
        p.update(&json!({"password":false}));
        assert!(p.input.is_empty());
    }
    #[test]
    #[ignore = "requires installed Node.js"]
    fn real_host_quick_input_and_document_language_round_trip() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("sample.js");
        fs::write(&file, "// unchanged").unwrap();
        let mut app = App::new(&ctx, temp.path().into(), vec![file.clone()], None);
        app.trusted = true;
        app.prefs.auto_tools = false;
        let demo = temp.path().join("quick-test");
        fs::create_dir(&demo).unwrap();
        fs::write(demo.join("package.json"),json!({"name":"quick","publisher":"oxide",
            "version":"1.0.0","engines":{"vscode":"^1.100.0"},"main":"./extension.cjs",
            "activationEvents":["onStartupFinished"],"contributes":{"commands":[{"command":"oxide.quick","title":"Test quick picker"}]}
        }).to_string()).unwrap();
        fs::write(demo.join("extension.cjs"),r#"
const v=require("vscode"),assert=require("node:assert/strict");
exports.activate=c=>c.subscriptions.push(v.commands.registerCommand('oxide.quick',async()=>{
    try {
        const old=v.window.activeTextEditor.document;
        const items=await v.window.showQuickPick([{label:'Rust',picked:true},{label:'Format'}],{canPickMany:true});
        assert.deepEqual(items.map(item=>item.label),['Rust','Format']);
        const name=await v.window.showInputBox({title:'Rename',value:'🌙a',valueSelection:[2,3],validateInput:s=>s.endsWith('b')?undefined:'Need b'});
        assert.equal(name,'🌙b');
        const next=await v.languages.setTextDocumentLanguage(old,'rust');
        assert.equal(next,v.window.activeTextEditor.document);
        assert.equal(old.isClosed,true);
        assert.equal(next.languageId,'rust');
        assert.equal(old.version,next.version);
        v.window.showInformationMessage('quick-round-trip-ok');
    }catch(e){v.window.showErrorMessage('quick-test-failed '+e.message);}
}));
"#).unwrap();
        app.extensions.host = Some(
            Host::start(
                &ctx,
                temp.path(),
                &temp.path().join("storage"),
                vec![json!({"id":"oxide.quick","dir":demo})],
            )
            .unwrap(),
        );
        let start = Instant::now();
        let mut sent = false;
        let mut sessions = HashMap::<u64, usize>::new();
        loop {
            app.extension_tick(&ctx);
            if app.extensions.ready && !sent {
                app.run_extension_command(&ctx, "oxide.quick");
                sent = true;
            }
            if let Some(p) = &app.extensions.prompt {
                let count = sessions.entry(p.key).or_default();
                *count += 1;
                let event = match (p.pick(), *count) {
                    (true, 3) => Some(key(Key::ArrowDown, Modifiers::NONE)),
                    (true, 4) => Some(key(Key::Space, Modifiers::CTRL)),
                    (true, 5) | (false, 4) => Some(key(Key::Enter, Modifiers::NONE)),
                    (false, 3) => Some(egui::Event::Text("b".into())),
                    _ => None,
                };
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 760.))),
                    events: event.into_iter().collect(),
                    focused: true,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| app.extension_dialogs(ctx));
            }
            if app
                .notices
                .iter()
                .any(|n| n.contains("quick-round-trip-ok"))
            {
                break;
            }
            assert!(
                !app.notices.iter().any(|n| n.contains("quick-test-failed"))
                    && start.elapsed() < Duration::from_secs(8),
                "{:?} {:?}",
                app.notices,
                sessions
            );
            thread::sleep(Duration::from_millis(8));
        }
        assert_eq!(sessions.len(), 2);
        assert!(!app.extensions.modal());
        assert_eq!(app.doc().language_id.as_deref(), Some("rust"));
        assert_eq!(app.doc().b.text(), "// unchanged");
        assert_eq!(fs::read_to_string(file).unwrap(), "// unchanged");
    }
}
