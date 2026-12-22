//! Native Run and Debug side bar, debug toolbar, and console.
use super::session::{Channel, Phase, Session};
use super::*;
use crate::icons as i;

const CONTINUE: &str = "\u{eacf}";
const PAUSE: &str = "\u{ead1}";
const RESTART: &str = "\u{ead2}";
const STEP_IN: &str = "\u{ead4}";
const STEP_OUT: &str = "\u{ead5}";
const STEP_OVER: &str = "\u{ead6}";
const STOP: &str = "\u{ead7}";
const GRIP: &str = "\u{eb04}";
const CLEAR: &str = "\u{eabf}";

fn icon(ui: &mut Ui, glyph: &str, hint: &str, ink: Color32, enabled: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(
        vec2(26., 26.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, hint));
    let (hover, press) = if enabled {
        button_motion(ui, &response)
    } else {
        (0., 0.)
    };
    if hover > 0. {
        ui.painter().rect_filled(
            r.shrink(1. + press),
            4,
            colors().hover.gamma_multiply(hover),
        );
    }
    ui.painter().text(
        r.center() + vec2(0., press * 0.8),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(16.),
        if enabled {
            ink
        } else {
            colors().dim.gamma_multiply(0.55)
        },
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            r.shrink(1.),
            4,
            Stroke::new(1_f32, colors().focus),
            StrokeKind::Inside,
        );
    }
    let response = response.on_hover_text(hint);
    enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn toolbar(ui: &mut Ui, phase: Phase) -> Option<Command> {
    let paused = phase == Phase::Paused;
    let mut result = None;
    ui.spacing_mut().item_spacing = vec2(1., 0.);
    ui.horizontal(|ui| {
        ui.label(RichText::new(GRIP).size(16.).color(colors().dim))
            .on_hover_cursor(CursorIcon::Grab);
        let head = if paused {
            (
                CONTINUE,
                "Continue (F5)",
                colors().green,
                true,
                Command::Start,
            )
        } else {
            (
                PAUSE,
                "Pause (F6)",
                colors().link,
                phase == Phase::Running,
                Command::Pause,
            )
        };
        for (glyph, tip, color, enabled, action) in [
            head,
            (
                STEP_OVER,
                "Step Over (F10)",
                colors().link,
                paused,
                Command::StepOver,
            ),
            (
                STEP_IN,
                "Step Into (F11)",
                colors().link,
                paused,
                Command::StepInto,
            ),
            (
                STEP_OUT,
                "Step Out (Shift+F11)",
                colors().link,
                paused,
                Command::StepOut,
            ),
            (
                RESTART,
                "Restart (Ctrl+Shift+F5)",
                colors().green,
                phase != Phase::Stopping,
                Command::Restart,
            ),
            (
                STOP,
                "Stop (Shift+F5)",
                colors().red,
                phase != Phase::Stopping,
                Command::Stop,
            ),
        ] {
            if action == Command::Restart {
                ui.separator();
            }
            if icon(ui, glyph, tip, color, enabled) {
                result = Some(action);
            }
        }
    });
    result
}

fn preview(ui: &mut Ui, launch: &config::Launch) {
    ui.label(RichText::new("Start debugging?").font(semibold(18.)));
    ui.label(format!("{} · {}", launch.name, launch.origin));
    ui.separator();
    ui.label(
        "The debugger runs with your permissions. Check the program and arguments before starting.",
    );
    if launch.js_debug {
        ui.weak("This debugger uses a private local connection. Child targets remain part of the reviewed launch.");
        if launch.arguments["program"].as_str().is_some_and(|p| {
            matches!(
                Path::new(p).extension().and_then(|e| e.to_str()),
                Some("ts" | "cts" | "mts")
            )
        }) {
            ui.weak("Node.js runs erasable TypeScript directly. For a build step, use compiled output and source maps.");
        }
    }
    if launch.console_changed {
        ui.label(
            RichText::new(
                "This launch uses the Debug Console. Interactive terminal input is unavailable.",
            )
            .color(colors().orange),
        );
    }
    // Reserve the scroll viewport on the modal's sizing pass. Otherwise the
    // footer moves between layout passes while an Area grows to fit it.
    let height = (ui.ctx().content_rect().height() - 270.).clamp(110., 430.);
    ScrollArea::vertical()
        .min_scrolled_height(height)
        .max_height(height)
        .show(ui, |ui| {
            let mut field = |label: &str, value: String| {
                ui.label(RichText::new(label).font(semibold(12.)).color(colors().dim));
                ui.add(Label::new(RichText::new(value).monospace().size(12.)).wrap());
            };
            field("Folder", launch.root.display().to_string());
            field("Adapter", launch.program.display().to_string());
            if !launch.args.is_empty() {
                field(
                    "Adapter arguments",
                    serde_json::to_string(&launch.args).unwrap_or_default(),
                );
            }
            // Preserve the actual arguments while hiding environment values
            // from the visible summary in case the configuration contains keys.
            let mut args = launch.arguments.clone();
            if let Some(fields) = args.as_object_mut()
                && let Some(env) = fields.get_mut("env")
            {
                *env = serde_json::Value::String("Configured in launch.json".into());
            }
            field(
                "Configuration",
                serde_json::to_string_pretty(&args).unwrap_or_default(),
            );
        });
}

impl App {
    pub(super) fn debug_overlay(&mut self, ctx: &Context) {
        if let Some(edit) = self.debug.edit.as_mut() {
            let mut save = false;
            let mut cancel = false;
            let response = egui::Modal::new(Id::new("breakpoint-review")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 70.).clamp(225., 395.));
                ui.spacing_mut().item_spacing = vec2(8., 7.);
                ui.label(RichText::new("Edit Breakpoint").font(semibold(17.)));
                ui.label(
                    RichText::new(format!("{} · Line {}", name(&edit.path), edit.row + 1))
                        .color(colors().dim),
                );
                ui.separator();
                for (title, hint, field) in [
                    (
                        "Expression",
                        "Break when this expression is true",
                        &mut edit.rule.condition,
                    ),
                    (
                        "Hit Count",
                        "Break after a number of hits",
                        &mut edit.rule.hits,
                    ),
                    (
                        "Log Message",
                        "Log text and {expressions} without pausing",
                        &mut edit.rule.log,
                    ),
                ] {
                    ui.label(RichText::new(title).font(semibold(12.)));
                    ui.add(
                        TextEdit::singleline(field)
                            .hint_text(hint)
                            .desired_width(ui.available_width())
                            .char_limit(4096),
                    );
                }
                ui.weak("Leave all fields empty for a regular breakpoint.");
                ui.separator();
                ui.horizontal(|ui| {
                    save = action_button(ui, "Save", true).clicked();
                    cancel = action_button(ui, "Cancel", false).clicked();
                });
            });
            if save {
                let edit = self.debug.edit.take().unwrap();
                if let Some(markers) = self.debug.breakpoints.get_mut(&edit.path)
                    && let Some(point) = Arc::make_mut(markers).get_mut(&edit.row)
                {
                    point.rule = edit.rule;
                    point.reset();
                    self.debug.sync(&edit.path);
                }
            } else if cancel || response.should_close() {
                self.debug.edit = None;
            }
            return;
        }
        if let Some(launch) = self.debug.review.as_ref() {
            let mut start = false;
            let mut cancel = false;
            let response = egui::Modal::new(Id::new("debug-review")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 74.).clamp(235., 520.));
                ui.spacing_mut().item_spacing = vec2(8., 7.);
                preview(ui, launch);
                ui.separator();
                ui.horizontal(|ui| {
                    start = action_button(
                        ui,
                        if launch.request == "attach" {
                            "Attach"
                        } else {
                            "Start Debugging"
                        },
                        true,
                    )
                    .clicked();
                    cancel = action_button(ui, "Cancel", false).clicked();
                });
            });
            if start {
                self.start_reviewed_debug(ctx);
            } else if cancel || response.should_close() {
                self.debug.review = None;
            }
            return;
        }
        if let Some(session) = self.debug.session.as_ref().filter(|s| s.active()) {
            let phase = session.focused().phase;
            let pos = pos2(
                ctx.content_rect().center().x - 98.,
                if self.zen { 6. } else { 37. },
            );
            let choice = Area::new(Id::new("debug-toolbar"))
                .order(Order::Foreground)
                .default_pos(pos)
                .constrain(true)
                .movable(true)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(colors().menu)
                        .stroke(Stroke::new(1_f32, colors().surface_edge))
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(5, 3))
                        .show(ui, |ui| toolbar(ui, phase))
                        .inner
                })
                .inner;
            if let Some(action) = choice {
                self.debug_command(ctx, action);
            }
        }
    }
}

fn interactive_label(ui: &mut Ui, label: &str, detail: &str, selected: bool) -> Response {
    let width = ui.available_width().max(18.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 21.), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if selected || response.hovered() {
            p.rect_filled(
                rect,
                3,
                if selected {
                    colors().list_selected
                } else {
                    colors().hover
                },
            );
        }
        let font = FontId::proportional(12.5);
        let suffix = p.layout_no_wrap(detail.to_owned(), FontId::proportional(12.), colors().dim);
        let budget = if detail.is_empty() {
            0.
        } else {
            (width * 0.43).min(suffix.size().x + 9.)
        };
        let left = Rect::from_min_max(rect.min, pos2(rect.right() - budget, rect.bottom()));
        p.with_clip_rect(p.clip_rect().intersect(left)).text(
            rect.left_center() + vec2(4., 0.),
            Align2::LEFT_CENTER,
            label,
            font,
            colors().text,
        );
        if budget > 0. {
            let right = Rect::from_min_max(pos2(left.right(), rect.top()), rect.max);
            p.with_clip_rect(p.clip_rect().intersect(right)).galley(
                rect.right_center() - vec2(suffix.size().x + 4., suffix.size().y * 0.5),
                suffix,
                colors().dim,
            );
        }
    }
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn variable_row(
    ui: &mut Ui,
    session: &Session,
    item: &session::Item,
    path: &mut Vec<i64>,
    queue: &mut Vec<(i64, bool)>,
) {
    let reference = item.reference;
    let summary = if item.value.is_empty() {
        item.name.clone()
    } else {
        format!("{} = {}", item.name, item.value)
    };
    let tooltip = if item.kind.is_empty() {
        summary.clone()
    } else {
        format!("{} · {}", item.kind, summary)
    };
    if reference <= 0 || path.contains(&reference) || path.len() >= 10 {
        let mut job = egui::text::LayoutJob::default();
        for (part, color) in [
            (&item.name[..], colors().link),
            (" = ", colors().dim),
            (&item.value[..], colors().text),
        ] {
            job.append(
                part,
                0.,
                TextFormat {
                    font_id: FontId::monospace(12.),
                    color,
                    ..Default::default()
                },
            );
        }
        let response = ui
            .add(Label::new(job).truncate().sense(Sense::click()))
            .on_hover_text(&tooltip);
        response.context_menu(|ui| {
            if ui.button("Copy Value").clicked() {
                ui.ctx().copy_text(item.value.clone());
                ui.close();
            }
        });
        return;
    }
    let is_scope = path.is_empty() && item.value.is_empty();
    let title = if is_scope {
        RichText::new(&summary).font(semibold(12.))
    } else {
        RichText::new(&summary).font(FontId::monospace(12.))
    };
    ui.scope(|ui| {
        ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
        let result = CollapsingHeader::new(title)
            .id_salt(("variable", reference, &item.name))
            .default_open(is_scope && !item.expensive)
            .show(ui, |ui| {
                if let Some(children) = session.variables.get(&reference) {
                    if children.is_empty() {
                        ui.weak("No values");
                    }
                    path.push(reference);
                    for (n, child) in children.iter().enumerate() {
                        ui.push_id(n, |ui| variable_row(ui, session, child, path, queue));
                    }
                    path.pop();
                    if session.more.contains(&reference) && ui.link("Load more…").clicked() {
                        queue.push((reference, true));
                    }
                } else {
                    ui.weak("Loading…");
                    if !session.pending_variables.contains(&reference) && queue.len() < 12 {
                        queue.push((reference, false));
                    }
                }
            });
        result.header_response.on_hover_text(tooltip);
    });
}

fn inspector(ui: &mut Ui, session: &mut Session) {
    let mut variables = Vec::new();
    CollapsingHeader::new(RichText::new("Variables").font(semibold(12.)))
        .id_salt("debug-scopes")
        .default_open(true)
        .show(ui, |ui| {
            if !session.paused() {
                ui.weak("Available when paused");
                return;
            }
            if session.scopes.is_empty() {
                ui.weak("No variables");
            }
            let mut path = Vec::new();
            for (n, item) in session.scopes.iter().enumerate() {
                ui.push_id(n, |ui| {
                    variable_row(ui, session, item, &mut path, &mut variables)
                });
            }
        });
    ui.separator();
    let mut remove = None;
    CollapsingHeader::new(RichText::new("Watch").font(semibold(12.)))
        .id_salt("debug-watch")
        .default_open(true)
        .show(ui, |ui| {
            let mut submit = false;
            ui.horizontal(|ui| {
                let id = ui.make_persistent_id("add-watch");
                let enter = ui.memory(|m| m.has_focus(id))
                    && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                ui.add(
                    TextEdit::singleline(&mut session.watch_input)
                        .id(id)
                        .char_limit(2048)
                        .font(FontId::monospace(12.))
                        .hint_text("Expression")
                        .desired_width((ui.available_width() - 30.).max(40.)),
                );
                submit = btn(ui, i::ADD, "Add Expression") || enter;
            });
            if submit && !session.watch_input.trim().is_empty() {
                let expression = std::mem::take(&mut session.watch_input);
                if let Err(message) = session.add_watch(&expression) {
                    session.console.add(Channel::Error, &message);
                }
            }
            for (index, watch) in session.watches.iter().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            vec2((ui.available_width() - 28.).max(24.), 18.),
                            Layout::top_down(Align::Min),
                            |ui| match &watch.result {
                                Some(Ok(item)) => {
                                    variable_row(ui, session, item, &mut vec![], &mut variables)
                                }
                                Some(Err(message)) => {
                                    ui.add(
                                        Label::new(
                                            RichText::new(format!(
                                                "{} = unavailable",
                                                watch.expression
                                            ))
                                            .monospace()
                                            .color(colors().red),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(message);
                                }
                                None => {
                                    ui.add(
                                        Label::new(
                                            RichText::new(&watch.expression)
                                                .monospace()
                                                .color(colors().dim),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text("Evaluated when the debugger pauses");
                                }
                            },
                        );
                        if btn(ui, i::CLOSE, "Remove Expression") {
                            remove = Some(index);
                        }
                    });
                });
            }
        });
    if let Some(index) = remove {
        session.watches.remove(index);
    }
    for (reference, next) in variables {
        if let Err(message) = session.expand(reference, next) {
            session.console.add(Channel::Error, &message);
        }
    }
    ui.separator();
    let mut selected_frame = None;
    let mut selected_thread = None;
    CollapsingHeader::new(RichText::new("Call Stack").font(semibold(12.)))
        .id_salt("debug-stack")
        .default_open(true)
        .show(ui, |ui| {
            if !session.paused() {
                ui.weak(session.label());
                return;
            }
            if let Some(thread) = session
                .threads
                .iter()
                .find(|t| Some(t.id) == session.thread_id)
            {
                if session.threads.len() > 1 {
                    ComboBox::from_id_salt("debug-thread")
                        .width(ui.available_width())
                        .selected_text(&thread.name)
                        .show_ui(ui, |ui| {
                            for thread in &session.threads {
                                if ui
                                    .selectable_label(
                                        Some(thread.id) == session.thread_id,
                                        &thread.name,
                                    )
                                    .clicked()
                                {
                                    selected_thread = Some(thread.id);
                                }
                            }
                        });
                } else {
                    ui.weak(&thread.name);
                }
            }
            for frame in &session.frames {
                let location = format!("{} · {}", frame.source, frame.row + 1);
                let full = frame
                    .file
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                if interactive_label(
                    ui,
                    &frame.name,
                    &location,
                    Some(frame.id) == session.frame_id,
                )
                .on_hover_text(format!(
                    "{}\n{}:{}:{}",
                    frame.name,
                    full,
                    frame.row + 1,
                    frame.column + 1
                ))
                .clicked()
                {
                    selected_frame = Some(frame.id);
                }
            }
        });
    if let Some(id) = selected_thread {
        if let Err(error) = session.select_thread(id) {
            session.console.add(Channel::Error, &error);
        }
    } else if let Some(id) = selected_frame
        && let Err(error) = session.select_frame(id)
    {
        session.console.add(Channel::Error, &error);
    }
}

impl App {
    pub(crate) fn debug_sidebar_ui(&mut self, ui: &mut Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(3., 3.);
            if !self.has_folder {
                ui.label("Open a folder to configure a debugger.");
            } else if !self.trusted {
                ui.label("Debugging requires a trusted workspace.");
                if ui.link("Manage Workspace Trust").clicked() {
                    self.trust_dialog = true;
                }
            } else {
                self.debug_refresh(false);
                ui.horizontal(|ui| {
                    let selected = self
                        .debug
                        .configs
                        .get(self.debug.selected)
                        .map(|config| config.name.as_str())
                        .unwrap_or("Select a configuration");
                    let mut choose = None;
                    ComboBox::from_id_salt("debug-configs")
                        .width((ui.available_width() - 57.).max(60.))
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (n, config) in self.debug.configs.iter().enumerate() {
                                if ui
                                    .selectable_label(n == self.debug.selected, &config.name)
                                    .on_hover_text(&config.kind)
                                    .clicked()
                                {
                                    choose = Some(n);
                                }
                            }
                        });
                    if let Some(index) = choose {
                        self.debug.selected = index;
                        self.debug.error = None;
                    }
                    if btn(ui, i::REFRESH, "Reload launch configurations") {
                        self.debug_refresh(true);
                    }
                    if btn(ui, i::GEAR, "Open or create launch.json") {
                        self.debug_command(ui.ctx(), Command::OpenConfig);
                    }
                });
                if !self.debug.active() {
                    let label = if self.debug.configs.is_empty() {
                        "Create or Open launch.json"
                    } else {
                        "Run and Debug"
                    };
                    if ui
                        .add_sized(
                            [ui.available_width(), 27.],
                            Button::new(RichText::new(label).color(colors().button_fg))
                                .fill(colors().blue),
                        )
                        .clicked()
                    {
                        let action = if self.debug.configs.is_empty() {
                            Command::OpenConfig
                        } else {
                            Command::Start
                        };
                        self.debug_command(ui.ctx(), action);
                    }
                }
                if let Some(error) = self.debug.error.as_ref() {
                    ui.colored_label(colors().red, error);
                }
                if let Some(session) = self.debug.session.as_mut() {
                    ui.add_space(4.);
                    if session.targets.len() > 1
                        || session
                            .targets
                            .iter()
                            .any(|child| !child.targets.is_empty())
                    {
                        let mut targets = Vec::new();
                        session.target_list(&mut targets);
                        let mut chosen = None;
                        ComboBox::from_id_salt("debug-target")
                            .width(ui.available_width())
                            .selected_text(&session.focused().launch.name)
                            .show_ui(ui, |ui| {
                                let active = session.focused().target_id();
                                for (id, name, phase) in targets {
                                    if ui
                                        .selectable_label(
                                            Some(id) == active,
                                            format!("{name} · {phase:?}"),
                                        )
                                        .clicked()
                                    {
                                        chosen = Some(id.to_owned());
                                    }
                                }
                            });
                        if let Some(id) = chosen
                            && session.select_target(&id)
                        {
                            session.navigation = session
                                .focused()
                                .location
                                .clone()
                                .map(|(path, row)| (path, row, 0));
                        }
                    }
                    let session = session.focused_mut();
                    let state = if session.reason.is_empty() {
                        session.label().to_owned()
                    } else {
                        format!("{} · {}", session.label(), session.reason)
                    };
                    ui.horizontal(|ui| {
                        let color = match session.phase {
                            Phase::Paused => colors().orange,
                            Phase::Running => colors().green,
                            _ => colors().dim,
                        };
                        ui.colored_label(color, state);
                        if btn(ui, i::DEBUG_CONSOLE, "Show Debug Console") {
                            self.debug.extension_console = false;
                            self.panel.tab = panel::Tab::Debug;
                            self.panel.focus = true;
                            self.terminal_open = true;
                        }
                    });
                    ui.separator();
                    inspector(ui, session);
                } else if self.debug.configs.is_empty() {
                    ui.label("Choose a debugger in .vscode/launch.json, then press F5.");
                }
            }
            ui.separator();
            self.debug_breakpoints_ui(ui);
        });
    }

    fn debug_breakpoints_ui(&mut self, ui: &mut Ui) {
        let mut remove = None;
        let mut toggle = None;
        let mut navigate = None;
        let mut edit = None;
        let mut clear = false;
        let editable = self.trusted && self.has_folder;
        CollapsingHeader::new(RichText::new("Breakpoints").font(semibold(12.)))
            .id_salt("debug-breakpoints")
            .default_open(true)
            .show(ui, |ui| {
                if self.debug.breakpoints.is_empty() {
                    ui.weak("Click the gutter or press F9.");
                } else if ui.link("Remove All Breakpoints").clicked() {
                    clear = true;
                }
                for (path, lines) in &self.debug.breakpoints {
                    for (&row, point) in lines.iter() {
                        ui.horizontal(|ui| {
                            let mut enabled = point.enabled;
                            if ui.checkbox(&mut enabled, "").changed() {
                                toggle = Some((path.clone(), row));
                            }
                            let (dot, _) = ui.allocate_exact_size(vec2(12., 18.), Sense::hover());
                            if point.enabled && point.verified {
                                let color = if !point.rule.log.is_empty() {
                                    colors().orange
                                } else if !point.rule.condition.is_empty()
                                    || !point.rule.hits.is_empty()
                                {
                                    colors().link
                                } else {
                                    colors().red
                                };
                                ui.painter().circle_filled(dot.center(), 4.5, color);
                            } else {
                                ui.painter().circle_stroke(
                                    dot.center(),
                                    4.,
                                    Stroke::new(1.3_f32, colors().dim),
                                );
                            }
                            let tooltip = point
                                .message
                                .clone()
                                .unwrap_or_else(|| path.display().to_string());
                            let width =
                                (ui.available_width() - if editable { 55. } else { 28. }).max(28.);
                            ui.allocate_ui(vec2(width, 21.), |ui| {
                                if interactive_label(ui, &name(path), &(row + 1).to_string(), false)
                                    .on_hover_text(tooltip)
                                    .clicked()
                                {
                                    navigate = Some((path.clone(), row));
                                }
                            });
                            if editable && btn(ui, i::EDIT, "Edit Breakpoint") {
                                edit = Some(EditPoint {
                                    path: path.clone(),
                                    row,
                                    rule: point.rule.clone(),
                                });
                            }
                            if btn(ui, i::CLOSE, "Remove Breakpoint") {
                                remove = Some((path.clone(), row));
                            }
                        });
                    }
                }
            });
        if let Some(edit) = edit {
            self.debug.edit = Some(edit);
        }
        if let Some((path, row)) = toggle {
            if let Some(lines) = self.debug.breakpoints.get_mut(&path)
                && let Some(point) = Arc::make_mut(lines).get_mut(&row)
            {
                point.enabled = !point.enabled;
                point.reset();
            }
            self.debug.sync(&path);
        }
        if let Some((path, row)) = remove {
            self.debug_toggle_breakpoint(ui.ctx(), &path, row);
        }
        if let Some((path, row)) = navigate {
            self.debug_open_line(path, row, 0);
        }
        if clear {
            self.debug_command(ui.ctx(), Command::ClearBreakpoints);
        }
    }
}

impl State {
    pub(super) fn browse_history(&mut self, older: bool) {
        if older {
            if self.history.is_empty() {
                return;
            }
            let i = if let Some(current) = self.history_index {
                current.saturating_sub(1)
            } else {
                self.draft = self.input.clone();
                self.history.len() - 1
            };
            self.history_index = Some(i);
            self.input = self.history[i].clone();
        } else if let Some(i) = self.history_index {
            if let Some(next) = self.history.get(i + 1) {
                self.history_index = Some(i + 1);
                self.input = next.clone();
            } else {
                self.history_index = None;
                self.input = std::mem::take(&mut self.draft);
            }
        }
    }

    fn debugger_input(&mut self, ui: &mut Ui, focus: bool) {
        let enabled = self
            .session
            .as_ref()
            .is_some_and(|s| matches!(s.focused().phase, Phase::Running | Phase::Paused));
        let id = ui.make_persistent_id("debugger-repl");
        let focused = enabled && ui.memory(|m| m.has_focus(id));
        if focused {
            for (key, older) in [(Key::ArrowUp, true), (Key::ArrowDown, false)] {
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    self.browse_history(older);
                }
            }
        }
        let enter = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        ui.horizontal(|ui| {
            ui.label(RichText::new("›").size(17.).color(colors().link));
            let placeholder = match self.session.as_ref().map(|s| s.focused().phase) {
                Some(Phase::Finished) => "Debug session ended.",
                Some(Phase::Starting) => "Starting debugger…",
                Some(Phase::Stopping) => "Stopping debugger…",
                _ => "Evaluate an expression",
            };
            let response = ui.add_enabled(
                enabled,
                TextEdit::singleline(&mut self.input)
                    .font(FontId::monospace(13.))
                    .id(id)
                    .hint_text(placeholder)
                    .desired_width(ui.available_width()),
            );
            if enabled && (focus || enter) {
                response.request_focus();
            }
            if response.changed() {
                self.history_index = None;
            }
        });
        if enter
            && !self.input.trim().is_empty()
            && let Some(s) = self.session.as_mut()
        {
            if let Err(message) = s.evaluate(&self.input) {
                s.console.add(Channel::Error, &message);
            } else {
                let input = std::mem::take(&mut self.input);
                self.history_index = None;
                self.draft.clear();
                if self.history.last() != Some(&input) {
                    self.history.push(input);
                    if self.history.len() > 100 {
                        self.history.remove(0);
                    }
                }
            }
        }
    }
}

impl App {
    pub(crate) fn debug_console_ui(&mut self, ui: &mut Ui) -> bool {
        let Some(session) = self.debug.session.as_mut() else {
            return false;
        };
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(4., 2.);
                ui.horizontal(|ui| {
                    ui.set_height(26.);
                    ui.selectable_value(&mut self.debug.extension_console, false, "Debugger");
                    ui.selectable_value(&mut self.debug.extension_console, true, "Extensions");
                    if !self.debug.extension_console {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon(ui, CLEAR, "Clear Console", colors().text, true) {
                                session.console.clear();
                            }
                            ui.add(
                                Label::new(
                                    RichText::new(format!(
                                        "{} · {}",
                                        session.launch.name,
                                        session.label()
                                    ))
                                    .size(12.)
                                    .color(colors().dim),
                                )
                                .truncate(),
                            );
                        });
                    }
                });
            });
        if self.debug.extension_console {
            self.extension_output_ui(ui, true);
            return true;
        }
        let focus = std::mem::take(&mut self.panel.focus);
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(4., 2.);
                let Some(session) = &self.debug.session else {
                    return;
                };
                let lines = &session.console.lines;
                ScrollArea::vertical()
                    .id_salt("native-debug-log")
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - 32.).max(20.))
                    .show_rows(ui, 18., lines.len(), |ui, range| {
                        for i in range {
                            let row = &lines[i];
                            let ink = match row.channel {
                                Channel::Input => colors().link,
                                Channel::Value => colors().green,
                                Channel::Output => colors().editor_fg,
                                Channel::Error => colors().red,
                                Channel::Info => colors().dim,
                            };
                            let response = ui.add_sized(
                                [ui.available_width(), 18.],
                                Label::new(
                                    RichText::new(&row.text)
                                        .font(FontId::monospace(13.))
                                        .color(ink),
                                )
                                .truncate()
                                .selectable(true)
                                .halign(Align::LEFT),
                            );
                            response.context_menu(|ui| {
                                if ui.button("Copy").clicked() {
                                    ui.ctx().copy_text(row.text.clone());
                                    ui.close();
                                }
                                if ui.button("Copy All").clicked() {
                                    ui.ctx().copy_text(
                                        lines
                                            .iter()
                                            .map(|row| row.text.as_str())
                                            .collect::<Vec<_>>()
                                            .join("\n"),
                                    );
                                    ui.close();
                                }
                            });
                        }
                    });
                self.debug.debugger_input(ui, focus);
            });
        true
    }
}
