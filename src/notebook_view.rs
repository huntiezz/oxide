//! Native notebook workbench, using the compact Code – OSS cell geometry.
use super::*;
use crate::marketplace::docs::Document as Markdown;
use Action::*;
use icons as i;
#[path = "notebook_content.rs"]
mod content;
const PLAY: &str = "\u{eb2c}";
const SERVER: &str = "\u{eba3}";
const STOP: &str = "\u{ea72}";
const LEFT: f32 = 44.;
const RIGHT: f32 = 16.;
const GAP: f32 = 30.;

#[derive(Default)]
pub(super) struct Cache {
    syntax: HashMap<String, content::Syntax>,
    pub markdown: HashMap<String, Markdown>,
    outputs: HashMap<String, Vec<content::Piece>>,
    heights: HashMap<String, f32>,
    pub cursor: HashMap<String, usize>,
    pub caret: HashMap<String, Rect>,
    drag: Option<(usize, bool)>,
}
impl Cache {
    pub fn invalidate(&mut self, id: &str) {
        self.syntax.remove(id);
        self.markdown.remove(id);
        self.outputs.remove(id);
        self.heights.remove(id);
        self.caret.remove(id);
        self.cursor.remove(id);
    }
}
pub(super) fn cell_input(path: &Path, id: &str, right: bool) -> Id {
    Id::new(("notebook-source", path, id, right))
}
fn button(ui: &mut Ui, icon: &str, label: &str, tip: &str) -> bool {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.), colors().text);
    let width = if label.is_empty() {
        24.
    } else {
        (galley.size().x + 32.).ceil()
    };
    let (r, response) = ui.allocate_exact_size(vec2(width, 22.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), tip));
    let (hover, press) = button_motion(ui, &response);
    if hover > 0. {
        ui.painter()
            .rect_filled(r.shrink(press), 4, colors().hover.gamma_multiply(hover));
    }
    let y = r.center().y - 1. + press * 0.7;
    ui.painter().text(
        pos2(r.left() + 12., y),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        colors().dim.lerp_to_gamma(colors().text, hover),
    );
    if !label.is_empty() {
        ui.painter().galley(
            pos2(r.left() + 25., y - galley.size().y * 0.5),
            galley,
            colors().text,
        );
    }
    response
        .on_hover_text(tip)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}
fn icon_at(ui: &mut Ui, center: Pos2, icon: &str, tip: &str) -> bool {
    let r = Rect::from_center_size(center, vec2(23., 22.));
    let response = ui.interact(r, ui.id().with(tip), Sense::click());
    let (hover, press) = button_motion(ui, &response);
    ui.painter()
        .rect_filled(r.shrink(press), 3, colors().hover.gamma_multiply(hover));
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        colors().dim.lerp_to_gamma(colors().text, hover),
    );
    response
        .on_hover_text(tip)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}
fn row(ui: &mut Ui, r: Rect, salt: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(salt)
            .max_rect(r)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    child.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    child
}
fn crumbs(ui: &mut Ui, book: &Book, path: &Path) -> Option<Action> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
    let p = ui.painter_at(r);
    let y = r.center().y;
    paint_file(&p, pos2(r.left() + 25., y), path, 16.);
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    let mut x = r.left() + 38.;
    let right = r.right() - 132.;
    let mut draw = |s: &str| {
        let text = p.layout_no_wrap(s.to_owned(), FontId::proportional(13.), colors().dim);
        let width = text.size().x;
        if x + width < right {
            p.galley(pos2(x, y - text.size().y / 2.), text, colors().dim);
        }
        x += width + 3.;
    };
    draw(&label);
    if let Some(cell) = book.data.cells.get(book.selected) {
        if let Some(section) = book.data.cells[..=book.selected].iter().rev().find(|c| {
            c.kind == Kind::Markdown && c.text.lines().next().is_some_and(|s| s.starts_with('#'))
        }) {
            draw(i::CHEVRON_RIGHT);
            let name = section
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches('#')
                .trim();
            draw(&format!(
                "{} {}",
                i::MARKDOWN,
                name.chars().take(100).collect::<String>()
            ));
        }
        if cell.kind != Kind::Markdown {
            draw(i::CHEVRON_RIGHT);
            draw(&format!(
                "{} {}",
                i::FILE_CODE,
                cell.text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .chars()
                    .take(100)
                    .collect::<String>()
            ));
        }
    }
    let top = Rect::from_min_max(pos2(right.max(r.left()), r.top()), r.max);
    let response = ui.interact(top, ui.id().with("notebook-kind"), Sense::click());
    p.text(
        pos2(r.right() - 7., y),
        Align2::RIGHT_CENTER,
        format!("Jupyter Notebook {}", i::CHEVRON_DOWN),
        FontId::proportional(12.),
        if response.hovered() {
            colors().text
        } else {
            colors().dim
        },
    );
    let mut action = None;
    Popup::menu(&response).show(|ui| {
        if ui.button("Reopen Editor With Text Editor").clicked() {
            action = Some(NotebookText);
            ui.close();
        }
    });
    action
}
fn commands(ui: &mut Ui, book: &Book) -> Option<Action> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
    let mut action = None;
    let kernel = book.target.as_ref().map_or("Select Kernel", Target::name);
    let compact = r.width() < 500.;
    let label = if compact {
        String::new()
    } else {
        kernel.chars().take(24).collect()
    };
    let kernel_width = if compact {
        29.
    } else {
        ui.painter()
            .layout_no_wrap(label.clone(), FontId::proportional(13.), colors().text)
            .size()
            .x
            .ceil()
            + 39.
    };
    let mut right = r;
    right.min.x = (r.right() - kernel_width).max(r.left());
    let mut strip = row(ui, right, "kernel");
    if button(&mut strip, SERVER, &label, "Select Kernel") {
        action = Some(NotebookSelect);
    }
    let mut left = r;
    left.min.x += 5.;
    left.max.x = (right.left() - 1.).max(left.left() + 1.);
    let mut strip = row(ui, left, "notebook-actions");
    let ui = &mut strip;
    if ui.available_width() > 84. {
        if button(
            ui,
            i::ADD,
            if compact { "" } else { "Code" },
            "Insert Code Cell Below",
        ) {
            action = Some(NotebookCode);
        }
        if !compact {
            ui.add_space(5.);
        }
        if button(
            ui,
            if compact { i::MARKDOWN } else { i::ADD },
            if compact { "" } else { "Markdown" },
            "Insert Markdown Cell Below",
        ) {
            action = Some(NotebookMarkdown);
        }
    }
    let (rule, _) = ui.allocate_exact_size(vec2(12., 16.), Sense::hover());
    ui.painter().vline(
        rule.center().x,
        rule.y_range(),
        Stroke::new(1f32, colors().rule),
    );
    if book.flight.is_some() {
        if button(
            ui,
            STOP,
            if compact { "" } else { "Stop" },
            "Stop running cells",
        ) {
            action = Some(NotebookStop);
        }
    } else if button(
        ui,
        i::RUN_ALL,
        if compact { "" } else { "Run All" },
        "Run All Cells",
    ) {
        action = Some(NotebookRunAll);
    }
    if book.session.is_some()
        && book.flight.is_none()
        && ui.available_width() > 102.
        && button(ui, STOP, "Stop", "Stop Kernel")
    {
        action = Some(NotebookStop);
    }
    ui.menu_button(
        RichText::new(i::ELLIPSIS).size(16.).color(colors().dim),
        |ui| {
            if let Some(a) = crate::panels::toolbar(
                ui,
                &[
                    NotebookCode,
                    NotebookMarkdown,
                    NotebookRunAll,
                    NotebookStop,
                    NotebookClearAll,
                    NotebookSelect,
                    Find,
                    NotebookText,
                ],
            ) {
                action = Some(a);
            }
        },
    );
    action
}
fn overlay(ui: &mut Ui, book: &mut Book) {
    if let Some(message) = &book.alert {
        let mut close = false;
        Frame::NONE
            .fill(colors().panel)
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_width(ui.available_width());
                    let width = (ui.available_width() - 28.).max(40.);
                    ui.add_sized(
                        vec2(width, 22.),
                        Label::new(RichText::new(message).color(colors().text).size(13.))
                            .truncate(),
                    )
                    .on_hover_text(message);
                    close = btn(ui, i::CLOSE, "Dismiss");
                });
            });
        if close {
            book.alert = None;
        }
    }
    if book.search.open {
        let mut next = false;
        let mut back = false;
        let mut changed = false;
        Frame::NONE
            .fill(colors().panel)
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 152.).clamp(60., 350.);
                    let input = ui.add(
                        TextEdit::singleline(&mut book.search.query)
                            .hint_text("Find in notebook")
                            .desired_width(width),
                    );
                    changed = input.changed();
                    if book.search.focus {
                        input.request_focus();
                        book.search.focus = false;
                    }
                    if input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        next = true;
                        back = ui.input(|i| i.modifiers.shift);
                        input.request_focus();
                    }
                    if !book.search.query.is_empty() && book.search.current.is_none() {
                        ui.weak("No results");
                    }
                    if btn(ui, i::ARROW_UP, "Previous match") {
                        next = true;
                        back = true;
                    }
                    if btn(ui, i::ARROW_DOWN, "Next match") {
                        next = true;
                    }
                    if btn(ui, i::CLOSE, "Close find") {
                        book.search.open = false;
                    }
                });
            });
        if next || changed {
            book.search(next, back);
        }
    }
}
fn toolbar(ui: &mut Ui, r: Rect, kind: Kind, editing: bool) -> Option<Action> {
    if r.width() < 170. {
        return None;
    }
    let edge = Rect::from_min_size(
        pos2(r.right() - RIGHT - 162., r.top() - 20.),
        vec2(136., 28.),
    );
    ui.painter().rect(
        edge,
        5,
        colors().menu,
        Stroke::new(1f32, colors().input_edge),
        StrokeKind::Inside,
    );
    let mut strip = row(ui, edge.shrink2(vec2(4., 2.)), "cell-toolbar");
    let ui = &mut strip;
    ui.spacing_mut().item_spacing.x = 1.;
    ui.spacing_mut().button_padding = vec2(3., 1.);
    let mut op = None;
    if kind == Kind::Markdown {
        if button(ui, PLAY, "", "Render Markdown") {
            op = Some(NotebookRun);
        }
        if editing {
            if button(ui, i::CHECK, "", "Stop Editing Cell") {
                op = Some(NotebookQuitEdit);
            }
        } else if button(ui, i::EDIT, "", "Edit Cell") {
            op = Some(NotebookEdit);
        }
    } else {
        if button(ui, i::RUN_ABOVE, "", "Execute Cells Above") {
            op = Some(NotebookRunAbove);
        }
        if button(ui, i::RUN_BELOW, "", "Execute Cell and Below") {
            op = Some(NotebookRunBelow);
        }
    }
    if button(ui, i::SPLIT_VERTICAL, "", "Split Cell") {
        op = Some(NotebookSplit);
    }
    ui.menu_button(
        RichText::new(i::ELLIPSIS).size(16.).color(colors().dim),
        |ui| {
            let convert = if kind == Kind::Code {
                NotebookToMarkdown
            } else {
                NotebookToCode
            };
            if let Some(a) = crate::panels::toolbar(
                ui,
                &[
                    NotebookEdit,
                    NotebookRun,
                    NotebookAbove,
                    NotebookCode,
                    NotebookMarkdown,
                    NotebookMoveUp,
                    NotebookMoveDown,
                    NotebookSplit,
                    convert,
                    NotebookClear,
                    NotebookDelete,
                ],
            ) {
                op = Some(a);
            }
        },
    );
    if button(ui, i::DELETE, "", "Delete Cell") {
        op = Some(NotebookDelete);
    }
    op
}
fn label(lang: &str) -> &str {
    crate::languages::by_id(lang).map_or_else(
        || match lang {
            "markdown" => "Markdown",
            "raw" => "Raw",
            _ => lang,
        },
        |l| l.label(),
    )
}
struct Render<'a> {
    typing: edit::TypeOptions,
    path: &'a Path,
    right: bool,
    active: bool,
    locked: bool,
    size: f32,
}
struct Outcome {
    click: bool,
    edit: bool,
    changed: bool,
    action: Option<Action>,
    height: f32,
}
#[allow(clippy::too_many_arguments)]
fn source(
    ui: &mut Ui,
    cell: &mut model::Cell,
    opts: &Render<'_>,
    language: &str,
    cache: &mut Cache,
    editing: bool,
    focus: bool,
    running: bool,
    elapsed: Option<Duration>,
) -> Outcome {
    let code = cell.kind == Kind::Code;
    let markdown = cell.kind == Kind::Markdown && !editing;
    let mut result = Outcome {
        click: false,
        edit: false,
        changed: false,
        action: None,
        height: 0.,
    };
    let before = ui.cursor().min;
    let width = ui.available_width().max(40.);
    if cell.collapsed {
        let preview = cell.text.lines().next().unwrap_or_default();
        let response = ui.add_sized(
            vec2(width, 28.),
            Label::new(RichText::new(preview).monospace().color(colors().dim))
                .truncate()
                .sense(Sense::click()),
        );
        if response.clicked() {
            cell.collapsed = false;
            result.click = true;
        }
    } else if markdown {
        let parsed = cache
            .markdown
            .entry(cell.id.clone())
            .or_insert_with(|| content::parse(&cell.text));
        let content = ui.scope(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.;
            content::markdown(ui, parsed, opts.size);
        });
        let response = ui.interact(
            content.response.rect,
            ui.id().with("markdown"),
            Sense::click(),
        );
        result.click = response.clicked();
        result.edit = response.double_clicked() && !opts.locked;
    } else {
        let bg = colors().panel;
        let border = if opts.active && editing {
            colors().focus.lerp_to_gamma(colors().bg, 0.30)
        } else {
            colors().input_edge.lerp_to_gamma(colors().bg, 0.21)
        };
        let frame = Frame::NONE
            .fill(bg)
            .stroke(Stroke::new(1f32, border))
            .corner_radius(5)
            .inner_margin(Margin {
                left: 34,
                right: 7,
                top: if code { 15 } else { 11 },
                bottom: if code { 21 } else { 11 },
            });
        let line_height = content::line_height(opts.size);
        let lang = cell.language(language).to_owned();
        let input = frame.show(ui, |ui| {
            ui.set_width(ui.available_width().max(12.));
            let bounds = ui.max_rect();
            let id = cell_input(opts.path, &cell.id, opts.right);
            let syntax = cache.syntax.entry(cell.id.clone()).or_default();
            let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, width: f32| {
                syntax.layout(ui, buf.as_str(), &lang, opts.size, width)
            };
            let highlight = ui.painter().add(Shape::Noop);
            let edit = TextEdit::multiline(&mut cell.text)
                .id(id)
                .code_editor()
                .cursor_at_end(false)
                .frame(false)
                .font(FontId::monospace(opts.size))
                .margin(Margin::ZERO)
                .desired_rows(1)
                .desired_width(f32::INFINITY)
                .char_limit(model::MAX_SOURCE)
                .interactive(!opts.locked)
                .layouter(&mut layouter);
            let response = edit.show(ui);
            let focus_now = response.response.has_focus();
            if focus && !opts.locked {
                response.response.request_focus();
            }
            result.changed = response.response.changed();
            result.click = response.response.clicked() || response.response.drag_started();
            result.edit = result.click || focus_now;
            if let Some(cursor) = response.cursor_range {
                cache.cursor.insert(cell.id.clone(), cursor.primary.index);
                cache.caret.insert(
                    cell.id.clone(),
                    response
                        .galley
                        .pos_from_cursor(cursor.primary)
                        .translate(response.galley_pos.to_vec2()),
                );
                if code && (focus_now || focus) {
                    let y = response.galley_pos.y
                        + response.galley.pos_from_cursor(cursor.primary).top()
                        - 4.;
                    let line = Rect::from_min_size(
                        pos2(bounds.left(), y),
                        vec2(bounds.width() + 6., line_height),
                    );
                    ui.painter().set(
                        highlight,
                        Shape::rect_filled(line, 0, colors().current_line),
                    );
                }
            }
            if code {
                for (n, line) in cell.text.lines().take(512).enumerate() {
                    if line.starts_with("    ") || line.starts_with('\t') {
                        let y = bounds.top() - 4. + n as f32 * line_height;
                        if y < response.response.rect.bottom() {
                            ui.painter().vline(
                                bounds.left(),
                                y..=(y + line_height),
                                Stroke::new(1f32, colors().rule),
                            );
                        }
                    }
                }
            }
        });
        let r = input.response.rect;
        if result.changed {
            cell.edited();
            cache.markdown.remove(&cell.id);
        }
        if code {
            let y = r.bottom() - 11.;
            ui.painter().text(
                pos2(r.right() - 5., y),
                Align2::RIGHT_CENTER,
                label(&lang),
                FontId::proportional(12.),
                colors().text,
            );
            if let Some(t) = elapsed.or(cell.elapsed) {
                let icon = if running {
                    i::SYNC
                } else if cell.success == Some(false) {
                    i::CLOSE
                } else {
                    i::CHECK
                };
                let tint = if running {
                    colors().dim
                } else if cell.success == Some(false) {
                    colors().red
                } else {
                    colors().green
                };
                ui.painter().text(
                    pos2(r.left() + 9., y),
                    Align2::LEFT_CENTER,
                    icon,
                    FontId::proportional(14.),
                    tint,
                );
                ui.painter().text(
                    pos2(r.left() + 28., y),
                    Align2::LEFT_CENTER,
                    format!("{:.1}s", t.as_secs_f32()),
                    FontId::proportional(12.),
                    colors().dim,
                );
            }
        }
        if input.response.clicked() {
            result.click = true;
        }
    }
    result.height = (ui.min_rect().bottom() - before.y).max(22.);
    result
}

fn render_cell(ui: &mut Ui, book: &mut Book, ix: usize, opts: &Render<'_>) -> Outcome {
    let cell = &mut book.data.cells[ix];
    let selected = book.selected == ix;
    let editing = selected && book.editing && opts.active;
    let focus = editing && book.focus;
    if focus {
        book.focus = false;
    }
    let running = book
        .flight
        .as_ref()
        .is_some_and(|job| job.started.contains_key(&ix) && !job.complete.contains(&ix));
    let pending = book
        .flight
        .as_ref()
        .is_some_and(|job| job.indices.contains(&ix) && !job.complete.contains(&ix));
    let elapsed = book
        .flight
        .as_ref()
        .filter(|_| running)
        .and_then(|job| job.started.get(&ix))
        .map(Instant::elapsed);
    let at = ui.cursor().min;
    let width = ui.available_width();
    let left = at.x + LEFT;
    let inner = (width - LEFT - RIGHT).max(46.);
    let origin = pos2(left, at.y);
    let bounds = Rect::from_min_size(origin, vec2(inner, 40000.));
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt("source")
            .max_rect(bounds)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(
        Rect::from_min_max(origin, pos2(left + inner, at.y + 40000.)).intersect(ui.clip_rect()),
    );
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let mut outcome = source(
        &mut child,
        cell,
        opts,
        &book.data.language,
        &mut book.cache,
        editing,
        focus,
        running,
        elapsed,
    );
    let source_end = at.y + outcome.height;
    let mut end = source_end;
    let outputs = book
        .flight
        .as_ref()
        .and_then(|job| job.previews.get(&ix))
        .or_else(|| cell.data["outputs"].as_array());
    if let Some(outputs) = outputs.filter(|o| !o.is_empty())
        && cell.kind == Kind::Code
    {
        let toggle = pos2(at.x + 23., source_end + 18.);
        if icon_at(
            ui,
            toggle,
            if cell.hide_output {
                i::CHEVRON_RIGHT
            } else {
                i::ELLIPSIS
            },
            "Toggle Cell Output",
        ) {
            cell.hide_output = !cell.hide_output;
            outcome.click = true;
        }
        let output_at = pos2(left + 8., source_end + 13.);
        let mut output = ui.new_child(
            UiBuilder::new()
                .id_salt("output")
                .max_rect(Rect::from_min_size(
                    output_at,
                    vec2((inner - 16.).max(40.), 360.),
                ))
                .layout(Layout::top_down(Align::Min)),
        );
        output.spacing_mut().item_spacing = Vec2::ZERO;
        if cell.hide_output {
            if output
                .add(
                    Label::new(RichText::new("Outputs hidden").color(colors().dim))
                        .sense(Sense::click()),
                )
                .clicked()
            {
                cell.hide_output = false;
            }
        } else {
            if book.cache.outputs.len() > 24 && !book.cache.outputs.contains_key(&cell.id) {
                book.cache.outputs.clear();
            }
            let pieces = book
                .cache
                .outputs
                .entry(cell.id.clone())
                .or_insert_with(|| content::pieces(ui.ctx(), outputs));
            ScrollArea::vertical()
                .id_salt("output-scroll")
                .max_height(340.)
                .auto_shrink([false, true])
                .show(&mut output, |ui| {
                    content::output(ui, pieces, opts.size);
                });
        }
        end = output.min_rect().bottom() + 9.;
    }
    let area = Rect::from_min_size(at, vec2(width, end - at.y));
    let hot = ui.rect_contains_pointer(area.expand2(vec2(0., 15.)));
    let gutter = pos2(at.x + 26., at.y + 14.);
    if (selected || hot || pending) && cell.kind == Kind::Code {
        if icon_at(
            ui,
            gutter,
            if pending { STOP } else { PLAY },
            if pending {
                "Stop Kernel"
            } else {
                "Execute Cell (Ctrl+Enter)"
            },
        ) {
            outcome.action = Some(if pending { NotebookStop } else { NotebookRun });
        }
    } else if (selected || hot)
        && cell.kind != Kind::Code
        && icon_at(
            ui,
            pos2(at.x + 26., at.y + 17.),
            if cell.collapsed {
                i::CHEVRON_RIGHT
            } else {
                i::CHEVRON_DOWN
            },
            "Toggle Cell Input",
        )
    {
        cell.collapsed = !cell.collapsed;
        outcome.click = true;
    }
    if cell.kind == Kind::Code {
        let label = if pending {
            "[..]".to_owned()
        } else if let Some(n) = cell.data["execution_count"].as_u64() {
            format!("[{n}]")
        } else {
            "[ ]".to_owned()
        };
        ui.painter().text(
            pos2(at.x + 26., source_end - 11.),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(10.),
            colors().dim,
        );
    }
    if selected || hot {
        let color = if selected && opts.active {
            colors().focus.lerp_to_gamma(colors().bg, 0.30)
        } else {
            colors().rule
        };
        let stripe = |top: f32, bottom: f32| {
            let bar = Rect::from_min_max(pos2(at.x + 4., top), pos2(at.x + 7., bottom));
            ui.painter().rect_filled(bar, 2, color);
        };
        stripe(at.y, source_end);
        if end > source_end + 4. {
            stripe(source_end + 3., end);
        }
    }
    if selected && book.search.open && book.search.current == Some(ix) {
        ui.painter().rect_stroke(
            Rect::from_min_max(origin, pos2(origin.x + inner, source_end)),
            4,
            Stroke::new(1f32, colors().orange),
            StrokeKind::Inside,
        );
    }
    if !opts.locked
        && (selected || hot)
        && let Some(a) = toolbar(ui, area, cell.kind, editing)
    {
        outcome.action = Some(a);
    }
    let hot_bottom = Rect::from_min_size(pos2(at.x, end), vec2(width, GAP));
    if ui.rect_contains_pointer(hot_bottom) && !opts.locked && width > 255. {
        let bounds = Rect::from_center_size(hot_bottom.center(), vec2(152., 24.));
        let mut insert = row(ui, bounds, "insert");
        if button(&mut insert, i::ADD, "Code", "Insert Code Cell Below") {
            outcome.action = Some(NotebookCode);
        }
        if button(
            &mut insert,
            i::ADD,
            "Markdown",
            "Insert Markdown Cell Below",
        ) {
            outcome.action = Some(NotebookMarkdown);
        }
    }
    if ui.rect_contains_pointer(area) && ui.input(|i| i.pointer.primary_clicked()) {
        outcome.click = true;
    }
    if selected && book.reveal && opts.active {
        ui.scroll_to_rect(area.expand2(vec2(0., 18.)), None);
        book.reveal = false;
    }
    outcome.height = (end - at.y).max(22.);
    outcome
}
fn cells(ui: &mut Ui, book: &mut Book, opts: &Render<'_>) -> Option<Action> {
    let mut action = None;
    let mut drop_at = None;
    if opts.locked {
        book.cache.drag = None;
    }
    ScrollArea::vertical()
        .id_salt(("notebook", opts.path, opts.right))
        .auto_shrink([false, false])
        .show_viewport(ui, |ui, _| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.add_space(24.);
            if book.data.cells.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(18.);
                    if action_button(ui, "+ Code", false).clicked() {
                        action = Some(NotebookCode);
                    }
                    ui.add_space(9.);
                    if action_button(ui, "+ Markdown", false).clicked() {
                        action = Some(NotebookMarkdown);
                    }
                });
            }
            for ix in 0..book.data.cells.len() {
                let cell = &book.data.cells[ix];
                let line = content::line_height(opts.size);
                let height = book
                    .cache
                    .heights
                    .get(&cell.id)
                    .copied()
                    .unwrap_or_else(|| {
                        (cell.text.lines().take(80).count().max(1) as f32 * line + 38.).max(75.)
                    });
                let placeholder =
                    Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
                if !ui.is_rect_visible(placeholder.expand2(vec2(0., 300.)))
                    && !(ix == book.selected && book.reveal)
                {
                    ui.add_space(height + GAP);
                    continue;
                }
                let id = cell.id.clone();
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .id_salt(&id)
                        .max_rect(ui.available_rect_before_wrap())
                        .layout(Layout::top_down(Align::Min)),
                );
                let outcome = render_cell(&mut child, book, ix, opts);
                if !opts.locked {
                    let grip = Rect::from_min_size(placeholder.min, vec2(14., outcome.height));
                    let response = ui
                        .interact(grip, child.id().with("move-cell"), Sense::drag())
                        .on_hover_cursor(CursorIcon::Grab)
                        .on_hover_text("Drag to move cell");
                    if response.drag_started() {
                        book.cache.drag = Some((ix, opts.right));
                        book.selected = ix;
                        book.editing = false;
                        clear_focus(ui.ctx());
                    }
                    if let Some((from, right)) = book.cache.drag
                        && right == opts.right
                        && let Some(point) = ui.input(|i| i.pointer.latest_pos())
                    {
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        let target = Rect::from_min_size(
                            placeholder.min,
                            vec2(placeholder.width(), outcome.height),
                        )
                        .expand2(vec2(0., GAP / 2.));
                        if target.contains(point) && from != ix {
                            let y = if from < ix {
                                target.bottom() - 4.
                            } else {
                                target.top() + 4.
                            };
                            ui.painter().hline(
                                (target.left() + 12.)..=(target.right() - RIGHT),
                                y,
                                Stroke::new(2f32, colors().focus),
                            );
                            if ui.input(|i| i.pointer.primary_released()) {
                                drop_at = Some((from, ix));
                            }
                        }
                    }
                }
                if outcome.click || outcome.action.is_some() || outcome.changed {
                    book.selected = ix;
                    book.editing = outcome.edit;
                    book.focus = outcome.edit && book.data.cells[ix].kind == Kind::Markdown;
                }
                if outcome.changed && opts.typing.suggest && !opts.locked {
                    book.complete(false);
                }
                if outcome.action.is_some() {
                    action = outcome.action;
                }
                book.cache.heights.insert(id, outcome.height);
                ui.add_space(outcome.height + GAP);
            }
            ui.add_space(160.);
        });
    if let Some((from, to)) = drop_at {
        book.data.move_to(from, to);
        book.select(to, false);
    }
    if book
        .cache
        .drag
        .is_some_and(|(_, right)| right == opts.right)
        && !ui.input(|i| i.pointer.primary_down())
    {
        book.cache.drag = None;
    }
    action
}

impl App {
    pub(crate) fn notebook_view(&mut self, ui: &mut Ui, ix: usize, active: bool) -> bool {
        if !self.ensure_notebook(ix) {
            return false;
        }
        let path = key(&self.docs[ix]).unwrap().to_owned();
        let right = self.second.is_some()
            && if active {
                self.focus_right
            } else {
                !self.focus_right
            };
        let readonly = self.docs[ix].b.read_only;
        let typing = edit::TypeOptions::from(&self.docs[ix], self);
        let modal = self.notebooks.modal();
        let book = self.notebooks.books.get_mut(&path).unwrap();
        let opts = Render {
            typing,
            path: &path,
            right,
            active: active && !modal,
            locked: readonly || book.flight.is_some() || modal,
            size: self.prefs.size,
        };
        let mut action = None;
        let tapped =
            ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.primary_clicked());
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        if !self.zen {
            action = crumbs(ui, book, &path);
        }
        if let Some(a) = commands(ui, book) {
            action = Some(a);
        }
        overlay(ui, book);
        if let Some(a) = cells(ui, book, &opts) {
            action = Some(a);
        }
        if opts.active && !opts.locked && action.is_none() {
            book.suggestions_ui(ui.ctx(), &path, right, typing);
        }
        let changed = book.commit(&mut self.docs[ix]);
        if !active && (tapped || changed || action.is_some()) {
            self.activate(ix);
        }
        if let Some(action) = action {
            self.action(ui.ctx(), action);
        }
        true
    }
    pub(crate) fn notebook_dialog(&mut self, ctx: &Context) {
        let Some(dialog) = self.notebooks.dialog.take() else {
            return;
        };
        let width = (ctx.content_rect().width() - 60.).clamp(240., 520.);
        let mut close = false;
        let mut pick = None;
        let mut run = false;
        let response=Modal::new(Id::new("notebook-dialog")).show(ctx,|ui|{
            ui.set_width(width);
            ui.spacing_mut().item_spacing=vec2(6.,8.);
            match &dialog{
                Dialog::Select(request,targets)=>{
                    ui.horizontal(|ui|{
                        ui.label(RichText::new(SERVER).size(18.).color(colors().dim));
                        ui.label(RichText::new("Select Kernel").font(semibold(16.)));
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui|{close=btn(ui,i::CLOSE,"Cancel");});
                    });
                    if targets.is_empty(){
                        ui.label("No compatible kernel is available. Install a notebook extension or select a Python environment with ipykernel and jupyter_client.");
                    }
                    ScrollArea::vertical().max_height(300.).show(ui,|ui|{
                        for target in targets{
                            let (r,response)=ui.allocate_exact_size(vec2(ui.available_width(),42.),Sense::click());
                            let p=ui.painter_at(r);
                            if response.hovered()||response.has_focus(){p.rect_filled(r,4,colors().hover);}
                            if let Target::Python(_)=target{
                                paint_file(&p,pos2(r.left()+15.,r.center().y),Path::new("kernel.py"),16.);
                            }else{
                                p.text(pos2(r.left()+15.,r.center().y),Align2::CENTER_CENTER,SERVER,FontId::proportional(16.),colors().dim);
                            }
                            p.text(r.left_top()+vec2(32.,3.),Align2::LEFT_TOP,target.name(),semibold(13.),colors().text);
                            let detail=target.detail();
                            p.text(r.left_top()+vec2(32.,21.),Align2::LEFT_TOP,&detail,FontId::proportional(12.),colors().dim);
                            if response.on_hover_text(detail).on_hover_cursor(CursorIcon::PointingHand).clicked(){
                                pick=Some((request.clone(),target.clone()));
                            }
                        }
                    });
                    ui.separator();
                    if action_button(ui,"Choose Python Interpreter…",false).clicked()
                        && let Some(path)=rfd::FileDialog::new().set_title("Select Python Interpreter").pick_file(){
                        pick=Some((request.clone(),Target::Python(path)));
                    }
                }
                Dialog::Review(request,target)=>{
                    ui.horizontal(|ui|{
                        ui.label(RichText::new(PLAY).size(18.).color(colors().green));
                        ui.label(RichText::new("Run notebook code?").font(semibold(16.)));
                    });
                    let name=request.path.file_name().unwrap_or_default().to_string_lossy();
                    let n=request.indices.len();
                    ui.label(format!("Run {n} code {} in {name} with {}?",if n==1{"cell"}else{"cells"},target.name()));
                    Frame::NONE.fill(colors().panel).corner_radius(4).inner_margin(Margin::same(10)).show(ui,|ui|{
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(match target{Target::Python(_)=>"Python interpreter",Target::Controller(..)=>"Extension controller"}).font(semibold(12.)));
                        ui.add(Label::new(RichText::new(target.detail()).monospace()).wrap());
                        ui.label(RichText::new("Working directory").font(semibold(12.)));
                        ui.add(Label::new(RichText::new(request.path.parent().unwrap_or(Path::new("")).to_string_lossy()).monospace()).wrap());
                    });
                    ui.label("Code can read and modify files on your computer. Only continue if you trust this notebook and the selected kernel.");
                    ui.weak("This approval lasts until you stop or change kernels, close the notebook or revoke workspace trust.");
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        if action_button(ui,"Run Cells",true).clicked(){
                            run=true;pick=Some((request.clone(),target.clone()));
                        }
                        close=action_button(ui,"Cancel",false).clicked();
                    });
                }
            }
        });
        if close || response.should_close() {
            return;
        }
        if let Some((request, target)) = pick {
            if !run && !request.indices.is_empty() {
                self.notebooks.dialog = Some(Dialog::Review(request, target));
            } else {
                self.notebook_confirm(ctx, request, target, run);
            }
        } else {
            self.notebooks.dialog = Some(dialog);
        }
    }
}
