//! Output view actions and local channels. Only extension-owned channels
//! participate in the host watch protocol. Native channels never leave Rust.
use super::*;

const CHANNELS: [Kind; 3] = [Kind::Tasks, Kind::Language, Kind::Host];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Kind {
    #[default]
    Tasks,
    Language,
    Host,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Tasks => "Tasks",
            Self::Language => "Language Tools",
            Self::Host => "Extension Host",
        }
    }
}
#[derive(Default)]
pub(crate) struct Native {
    selected: Kind,
    channels: [Lines; 3],
    root: PathBuf,
    trusted: bool,
    language: String,
    language_status: String,
    host: Option<&'static str>,
    focus_filter: bool,
}
impl Native {
    pub(super) fn lines(&mut self) -> &mut Lines {
        &mut self.channels[self.selected as usize]
    }
    pub(super) fn id(&self) -> Id {
        Id::new(("native-output", self.selected))
    }
    fn observe(
        &mut self,
        root: &Path,
        trusted: bool,
        language: &str,
        status: &str,
        host: Option<&'static str>,
    ) {
        if self.root != root || self.trusted != trusted {
            *self = Self {
                root: root.to_owned(),
                trusted,
                ..Default::default()
            };
        }
        if self.host != host {
            let kind = host.unwrap_or("Stopped");
            self.channels[Kind::Host as usize].append(&format!("{kind}\n"));
            self.host = host;
        }
        if self.language != language || self.language_status != status {
            self.language.clear();
            self.language.push_str(language);
            self.language_status.clear();
            self.language_status.push_str(status);
            if !status.trim().is_empty() {
                let prefix = if language.is_empty() {
                    String::new()
                } else {
                    format!("[{language}] ")
                };
                self.channels[Kind::Language as usize]
                    .append(&format!("{prefix}{}\n", status.trim_end()));
            }
        }
    }
    fn task(&mut self, id: u64, label: &str, exit: Option<Option<u32>>) {
        let status = match exit {
            None => "started".to_owned(),
            Some(Some(code)) => format!("exited with code {code}"),
            Some(None) => "stopped".to_owned(),
        };
        let label: String = label
            .chars()
            .filter(|ch| !ch.is_control())
            .take(160)
            .collect();
        self.channels[Kind::Tasks as usize].append(&format!("[{id}] {label} {status}\n"));
    }
}
impl App {
    pub(crate) fn native_output_tick(&mut self) {
        let host = if self.extensions.failed {
            Some("Failed to start")
        } else if self.extensions.ready {
            Some("Ready")
        } else if self.extensions.running() {
            Some("Starting")
        } else {
            None
        };
        let native = &mut self.extensions.native_output;
        native.observe(
            &self.project.root,
            self.trusted,
            &self.language.ext,
            &self.language.status,
            host,
        );
        for (id, label, exit) in self.terminal.task_events() {
            if self.trusted {
                native.task(id, &label, exit);
            }
        }
    }
    pub(crate) fn extension_output_actions(&mut self, ui: &mut Ui) {
        let mgr = &mut self.extensions;
        let host = mgr.host.as_ref().filter(|_| self.trusted);
        mgr.output.actions(ui, &mut mgr.native_output, host);
    }
}

fn action(ui: &mut Ui, glyph: &str, tip: &str, active: bool) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(24., 22.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tip));
    let c = colors();
    let (h, p) = button_motion(ui, &response);
    if active || h > 0. {
        ui.painter().rect_filled(
            r.shrink(1. + p),
            4,
            c.hover.gamma_multiply(if active { 1. } else { h }),
        );
    }
    ui.painter().text(
        r.center() + vec2(0., 0.6 * p),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(16.),
        if active {
            c.strong
        } else {
            c.tab_inactive_fg.lerp_to_gamma(c.strong, h)
        },
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip)
}
fn channel_button(ui: &mut Ui, label: &str, tip: &str) -> Response {
    let c = colors();
    let width = ui.available_width().min(170.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 23.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, true, label));
    let (h, p) = button_motion(ui, &response);
    let border = if response.has_focus() {
        c.focus
    } else {
        c.input_edge.lerp_to_gamma(c.dim, h * 0.5)
    };
    let paint = ui.painter();
    paint.rect(
        rect,
        3,
        c.input_bg,
        Stroke::new(1f32, border),
        StrokeKind::Inside,
    );
    crate::extension_ui::truncate(
        paint,
        rect.left_center() + vec2(8., -7.5 + 0.5 * p),
        label,
        FontId::proportional(12.),
        c.input_fg,
        rect.right() - 24.,
    );
    paint.text(
        rect.right_center() - vec2(12., 0.),
        Align2::CENTER_CENTER,
        icons::CHEVRON_DOWN,
        FontId::proportional(16.),
        c.text,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip)
}
fn filter_input(ui: &mut Ui, value: &mut String, request_focus: bool) {
    let c = colors();
    let width = ui.available_width().min(200.);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.), Sense::hover());
    let bg = ui.painter().add(Shape::Noop);
    let mut field = ui.new_child(
        UiBuilder::new()
            .id_salt("output-filter")
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    field.set_clip_rect(rect.intersect(ui.clip_rect()));
    let response = field
        .add_sized(
            rect.size(),
            TextEdit::singleline(value)
                .font(FontId::proportional(12.))
                .margin(Margin::symmetric(7, 3))
                .frame(false)
                .char_limit(4096)
                .text_color(c.input_fg),
        )
        .on_hover_text("Separate alternatives with commas. Prefix an exclusion with !.");
    if request_focus {
        response.request_focus();
    }
    if (response.has_focus() || response.lost_focus())
        && !value.is_empty()
        && field.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
    {
        value.clear();
        response.request_focus();
    }
    let focus = response.has_focus();
    if value.is_empty() {
        crate::extension_ui::truncate(
            field.painter(),
            rect.left_center() + vec2(7., -7.),
            "Filter (e.g. text, !excludeText, text1,text2)",
            FontId::proportional(12.),
            c.dim.gamma_multiply(0.65),
            rect.right() - 22.,
        );
    }
    ui.painter()
        .set(bg, Shape::rect_filled(rect, 4, c.input_bg));
    ui.painter().rect_stroke(
        rect,
        4,
        Stroke::new(1f32, if focus { c.focus } else { c.input_edge }),
        StrokeKind::Inside,
    );
}
impl State {
    fn choose(&mut self, ui: &mut Ui, native: &mut Native) {
        ui.set_min_width(208.);
        ui.set_max_width(360.);
        egui::ScrollArea::vertical()
            .max_height(380.)
            .show(ui, |ui| {
                for kind in CHANNELS {
                    let selected = self.selected.is_none() && native.selected == kind;
                    if ui.selectable_label(selected, kind.name()).clicked() {
                        self.selected = None;
                        native.selected = kind;
                        ui.close();
                    }
                }
                if self.channels.values().any(|c| !c.debug) {
                    ui.separator();
                }
                for (&id, c) in self.channels.iter().filter(|(_, c)| !c.debug) {
                    let label = if !c.owner.is_empty() && c.owner != "unknown" {
                        format!("{}   \u{b7}   {}", c.name, c.owner)
                    } else {
                        c.name.clone()
                    };
                    if ui
                        .selectable_label(self.selected == Some(id), label)
                        .clicked()
                    {
                        self.selected = Some(id);
                        ui.close();
                    }
                }
            });
    }
    fn clear(&mut self, native: &mut Native, host: Option<&Host>) {
        if self.selected.is_none() {
            *native.lines() = Default::default();
        } else if self.selected == self.watching
            && host.is_some_and(|host| self.command(host, "clear", json!({})))
        {
            self.output = Default::default();
        }
    }
    fn actions(&mut self, ui: &mut Ui, native: &mut Native, host: Option<&Host>) {
        let old = (self.selected, native.selected);
        let width = ui.available_width();
        let compact = width < 156.;
        let hide_picker = width < 110.;
        let more = action(ui, icons::ELLIPSIS, "More Actions", false);
        egui::Popup::menu(&more).width(212.).show(|ui| {
            ui.set_min_width(196.);
            if hide_picker {
                ui.menu_button("Show Output Channels", |ui| self.choose(ui, native));
                ui.separator();
            }
            if compact {
                if ui.button("Clear Output").clicked() {
                    self.clear(native, host);
                    ui.close();
                }
                if ui.checkbox(&mut self.locked, "Scroll Lock").changed() {
                    ui.close();
                }
            }
            if width >= 330. && ui.button("Filter Output").clicked() {
                native.focus_filter = true;
                ui.close();
            }
            if width < 330. {
                let filter = ui.add(
                    TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter Output")
                        .char_limit(4096),
                );
                if std::mem::take(&mut native.focus_filter) {
                    filter.request_focus();
                }
                ui.separator();
            }
            if ui.button("Copy Visible Output").clicked() {
                let lines = if self.selected.is_none() {
                    native.lines()
                } else {
                    &mut self.output
                };
                lines.refresh(&self.filter);
                ui.ctx().copy_text(lines.copy());
                ui.close();
            }
            if !self.filter.is_empty() && ui.button("Clear Filter").clicked() {
                self.filter.clear();
                ui.close();
            }
            if let Some(channel) = self
                .selected
                .and_then(|id| self.channels.get(&id))
                .filter(|c| c.log)
                && let Some(host) = host
            {
                ui.separator();
                ui.menu_button(format!("Set Log Level ({})", LEVELS[channel.level]), |ui| {
                    for (level, name) in LEVELS.iter().enumerate() {
                        if ui.selectable_label(level == channel.level, *name).clicked() {
                            self.command(host, "level", json!({"level":level}));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Use Settings").clicked() {
                        self.command(host, "level", json!({"level":null}));
                        ui.close();
                    }
                });
            }
        });
        if !compact {
            if action(
                ui,
                if self.locked { "\u{eb74}" } else { "\u{ea75}" },
                if self.locked {
                    "Resume Scrolling"
                } else {
                    "Toggle Scroll Lock"
                },
                self.locked,
            )
            .clicked()
            {
                self.locked = !self.locked;
            }
            if action(ui, icons::CLEAR_ALL, "Clear Output", false).clicked() {
                self.clear(native, host);
            }
        }
        if !hide_picker {
            let channel = self.selected.and_then(|id| self.channels.get(&id));
            let name = channel.map_or(native.selected.name(), |c| c.name.as_str());
            let tip = channel.map_or_else(
                || "Show Output Channels".to_owned(),
                |c| format!("{}   \u{b7}   {}", c.owner, c.language),
            );
            let picker = channel_button(ui, name, &tip);
            egui::Popup::menu(&picker)
                .width(246.)
                .show(|ui| self.choose(ui, native));
        }
        if width >= 330. {
            ui.add_space(2.);
            filter_input(
                ui,
                &mut self.filter,
                std::mem::take(&mut native.focus_filter),
            );
        }
        if old != (self.selected, native.selected) {
            self.filter.clear();
            self.locked = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_channels_collect_only_current_workspace_events_and_use_literal_filters() {
        let mut native = Native::default();
        for _ in 0..2 {
            native.observe(
                Path::new("one"),
                true,
                "rust",
                "rust-analyzer ready",
                Some("Ready"),
            );
        }
        native.task(9, "Build", None);
        native.task(9, "Build", Some(Some(0)));
        native.task(10, "Check", Some(None));
        let tasks = native.lines();
        tasks.refresh("build, !started");
        assert_eq!(tasks.copy(), "[9] Build exited with code 0\n");
        tasks.refresh("STARTED,stopped");
        assert_eq!(tasks.rows.len(), 2);
        tasks.append("!attention\na,b issue\n");
        tasks.refresh(r#"\!attention, "a,b""#);
        assert_eq!(tasks.copy(), "!attention\na,b issue\n");
        native.selected = Kind::Language;
        assert_eq!(native.lines().text, "[rust] rust-analyzer ready\n");
        native.selected = Kind::Host;
        assert_eq!(native.lines().text, "Ready\n");
        native.observe(Path::new("two"), false, "", "", None);
        assert!(native.channels.iter().all(|l| l.text.is_empty()));
    }

    struct Output {
        ctx: Context,
        app: App,
        _tmp: tempfile::TempDir,
    }
    impl Output {
        fn new() -> Self {
            let ctx = Context::default();
            let tmp = tempfile::tempdir().unwrap();
            let mut app = App::new(&ctx, tmp.path().to_owned(), vec![], None);
            app.extensions = Manager::default();
            app.trusted = false;
            app.panel.tab = panel::Tab::Output;
            app.terminal_open = true;
            app.language.status = "Trust required".into();
            app.native_output_tick();
            Self {
                ctx,
                app,
                _tmp: tmp,
            }
        }
        fn frame(&mut self, width: f32, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
            let full = self.ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 420.))),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            ui.spacing_mut().item_spacing = vec2(2., 0.);
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), 27.),
                                Layout::right_to_left(Align::Center),
                                |ui| self.app.extension_output_actions(ui),
                            );
                            self.app.extension_output_ui(ui, false);
                        });
                },
            );
            full.shapes
                .into_iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = s.shape
                        && !t.galley.text().is_empty()
                    {
                        Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                    } else {
                        None
                    }
                })
                .collect()
        }
        fn click(&mut self, needle: &str) {
            let labels = self.frame(660., vec![]);
            let pos = labels
                .iter()
                .find(|(s, _)| s.starts_with(needle))
                .unwrap_or_else(|| panic!("Missing {needle} in {labels:?}"))
                .1
                .center();
            for pressed in [true, false] {
                self.frame(
                    660.,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            self.frame(660., vec![]);
        }
    }

    #[test]
    fn tasks_picker_filter_clear_and_lock_work_without_host_or_workspace_trust() {
        let mut view = Output::new();
        for width in [72., 145., 244., 340., 660.] {
            let labels = view.frame(width, vec![]);
            for (s, r) in &labels {
                assert!(r.min.x >= 0. && r.max.x <= width, "{width}, {s}: {r:?}");
            }
            assert_eq!(labels.iter().any(|(s, _)| s == "Tasks"), width >= 110.);
        }
        view.click("Tasks");
        view.click("Language Tools");
        assert_eq!(view.app.extensions.native_output.selected, Kind::Language);
        assert!(
            view.frame(660., vec![])
                .iter()
                .any(|(s, _)| s == "Trust required")
        );
        view.click("\u{ea75}");
        assert!(view.app.extensions.output.locked);
        view.click("Filter (");
        let labels = view.frame(660., vec![egui::Event::Text("ignored".into())]);
        assert!(
            labels.iter().any(|(s, _)| s == "No matching output."),
            "{labels:?}"
        );
        view.click(icons::CLEAR_ALL);
        assert!(view.app.extensions.native_output.lines().text.is_empty());
        assert!(!view.app.extensions.running());
    }
}
