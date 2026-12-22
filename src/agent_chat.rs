//! Chat transcript and composer in the secondary side bar.
use super::*;
const COPY: &str = "\u{ebcc}";

fn inline(src: &str, heading: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut bold = false;
    for part in src.split("**") {
        let mut code = false;
        for text in part.split('\u{0060}') {
            let font_id = if code {
                FontId::monospace(12.)
            } else if heading {
                semibold(15.)
            } else if bold {
                semibold(13.)
            } else {
                FontId::proportional(13.)
            };
            let format = TextFormat {
                font_id,
                background: if code {
                    colors().active
                } else {
                    Color32::TRANSPARENT
                },
                color: if code {
                    colors().link
                } else if heading || bold {
                    colors().strong
                } else {
                    colors().text
                },
                ..Default::default()
            };
            job.append(text, 0., format);
            code = !code;
        }
        bold = !bold;
    }
    job
}
fn code_block(ui: &mut Ui, lang: &str, code: &str) {
    egui::Frame::NONE
        .fill(colors().bg)
        .stroke(Stroke::new(1f32, colors().rule))
        .inner_margin(7)
        .corner_radius(5)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.weak(lang.chars().take(18).collect::<String>());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if btn(ui, COPY, "Copy code") {
                        ui.ctx().copy_text(code.into());
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::both()
                .max_height(280.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut src = code;
                    ui.add(
                        TextEdit::multiline(&mut src)
                            .font(FontId::monospace(12.5))
                            .frame(false)
                            .desired_width(f32::INFINITY)
                            .desired_rows(1),
                    );
                });
        });
}
fn markdown(ui: &mut Ui, raw: &str) {
    let mut lang = None;
    let mut code = String::new();
    let mut blocks = 0;
    let body = &raw[..raw.floor_char_boundary(128 * 1024)];
    ui.spacing_mut().item_spacing.y = 4.;
    for line in body.lines().take(1000) {
        if let Some(label) = line.trim_start().strip_prefix("\u{0060}\u{0060}\u{0060}") {
            if let Some(language) = lang.take() {
                ui.push_id(blocks, |ui| {
                    code_block(ui, language, code.trim_end_matches('\n'))
                });
                blocks += 1;
                code.clear();
            } else {
                lang = Some(label.trim());
            }
        } else if lang.is_some() {
            code.push_str(line);
            code.push('\n');
        } else if line.trim().is_empty() {
            ui.add_space(4.);
        } else {
            let trimmed = line.trim_start();
            let title = trimmed.starts_with("# ")
                || trimmed.starts_with("## ")
                || trimmed.starts_with("### ");
            let s = if title {
                trimmed.trim_start_matches('#').trim_start()
            } else {
                line
            };
            if let Some(item) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
                ui.horizontal_top(|ui| {
                    ui.label("•");
                    ui.add(Label::new(inline(item, false)).wrap().selectable(true));
                });
            } else {
                ui.add(Label::new(inline(s, title)).wrap().selectable(true));
            }
        }
    }
    if let Some(lang) = lang {
        ui.push_id(blocks, |ui| code_block(ui, lang, &code));
    }
    if raw.len() > body.len() || body.lines().nth(1000).is_some() {
        ui.weak("Long message truncated. Copy to read in full.");
    }
}
fn transcript(ui: &mut Ui, chat: &acp::Conversation) {
    let start = chat.entries.len().saturating_sub(100);
    if start != 0 {
        ui.weak(format!("{start} earlier messages hidden"));
    }
    for (n, item) in chat.entries.iter().enumerate().skip(start) {
        ui.push_id(("chat-row", n, &item.key), |ui| {
            if item.activity {
                if item.text.is_empty() {
                    ui.add(Label::new(RichText::new(&item.label).color(colors().dim)).truncate());
                } else {
                    ui.collapsing(&item.label, |ui| markdown(ui, &item.text));
                }
                return;
            }
            let user = item.label == "You";
            egui::Frame::NONE
                .fill(if user {
                    colors().active
                } else {
                    Color32::TRANSPARENT
                })
                .inner_margin(Margin::symmetric(10, 6))
                .corner_radius(8)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if user { i::ACCOUNT } else { i::CHAT_SPARKLE })
                                .size(15.)
                                .color(if user { colors().text } else { colors().link }),
                        );
                        ui.add_sized(
                            vec2((ui.available_width() - 35.).max(60.), 20.),
                            Label::new(RichText::new(&item.label).font(semibold(13.))).truncate(),
                        );
                        if btn(ui, COPY, "Copy message") {
                            ui.ctx().copy_text(item.text.clone());
                        }
                    });
                    if user {
                        ui.add(
                            Label::new(&item.text[..item.text.floor_char_boundary(16384)])
                                .wrap()
                                .selectable(true),
                        );
                    } else {
                        markdown(ui, &item.text);
                    }
                });
            ui.add_space(6.);
        });
    }
}
enum Interaction {
    Catalog(Kind, bool),
    Mcp,
    Attach,
    Send,
    Extension,
    Connect(Box<Connection>, Option<String>),
    Disconnect,
    New,
    Cancel,
    ExtensionActions,
}
fn picker(ui: &mut Ui, key: &str, current: &str, choices: &[acp::Choice]) -> Option<String> {
    if choices.is_empty() {
        return None;
    }
    let mut result = None;
    let active = choices
        .iter()
        .find(|c| c.id == current)
        .map_or(key, |c| &c.name);
    ui.menu_button(
        format!(
            "{} {}",
            active.chars().take(22).collect::<String>(),
            i::CHEVRON_DOWN
        ),
        |ui| {
            for opt in choices {
                if ui.selectable_label(opt.id == current, &opt.name).clicked() {
                    result = Some(opt.id.clone());
                    ui.close();
                }
            }
        },
    );
    result
}
impl Hub {
    fn select_agent(&mut self, ui: &mut Ui, extensions: bool, action: &mut Option<Interaction>) {
        let selected = if self.extension_mode {
            "Extension"
        } else if let Some(c) = &self.client {
            &c.agent
        } else if let Some(c) = self.config.selected() {
            &c.item.name
        } else {
            "Select agent"
        };
        ui.menu_button(
            format!(
                "{} {}",
                selected.chars().take(20).collect::<String>(),
                i::CHEVRON_DOWN
            ),
            |ui| {
                ui.set_min_width(185.);
                for item in self
                    .config
                    .entries
                    .iter()
                    .filter(|c| c.item.kind == Kind::Agent)
                {
                    if ui
                        .selectable_label(
                            !self.extension_mode && self.connected.as_ref() == Some(item),
                            &item.item.name,
                        )
                        .clicked()
                    {
                        *action = Some(Interaction::Connect(Box::new(item.clone()), None));
                        ui.close();
                    }
                }
                if extensions
                    && ui
                        .selectable_label(self.extension_mode, "Extension model…")
                        .clicked()
                {
                    *action = Some(Interaction::Extension);
                    ui.close();
                }
                ui.separator();
                if ui.button("Browse Agents…").clicked() {
                    *action = Some(Interaction::Catalog(Kind::Agent, false));
                    ui.close();
                }
                if ui.button("Manage Connections…").clicked() {
                    *action = Some(Interaction::Catalog(Kind::Agent, true));
                    ui.close();
                }
            },
        );
    }
    fn configuration(&mut self, ui: &mut Ui) {
        let Some(client) = &mut self.client else {
            return;
        };
        if self.extension_mode || client.closed {
            return;
        }
        if client.session.is_none() {
            for method in client.methods.clone() {
                if ui.button(format!("Sign in · {}", method.name)).clicked()
                    && let Err(e) = client.authenticate(&method.id)
                {
                    self.problem = e;
                }
            }
        } else if !client.modes.is_empty() || !client.models.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!client.busy, |ui| {
                    if let Some(id) = picker(ui, "Mode", &client.mode, &client.modes)
                        && let Err(e) = client.select_mode(id)
                    {
                        self.problem = e;
                    }
                    if let Some(id) = picker(ui, "Model", &client.model, &client.models)
                        && let Err(e) = client.select_model(id)
                    {
                        self.problem = e;
                    }
                });
            });
        }
        if let Some((used, total)) = client.tokens
            && total > 0
        {
            ui.add(egui::ProgressBar::new((used as f32 / total as f32).min(1.)).desired_height(3.))
                .on_hover_text(format!("{used} / {total} tokens"));
        }
    }
    fn composer(&mut self, ui: &mut Ui, extensions: bool, action: &mut Option<Interaction>) {
        let busy = if self.extension_mode {
            self.extension_busy
        } else {
            self.client.as_ref().is_some_and(|c| c.busy) || self.pending
        };
        let edit_id = ui.id().with("chat-message");
        let focused = ui.memory(|m| m.has_focus(edit_id)) || self.focus;
        let border = if focused {
            colors().focus
        } else {
            colors().rule
        };
        egui::Frame::NONE
            .fill(colors().bg)
            .stroke(Stroke::new(1f32, border))
            .inner_margin(8)
            .corner_radius(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !self.attachments.is_empty() {
                    let mut remove = None;
                    ui.horizontal_wrapped(|ui| {
                        for (n, (label, _)) in self.attachments.iter().enumerate() {
                            ui.push_id(n, |ui| {
                                ui.spacing_mut().item_spacing.x = 1.;
                                if ui
                                    .small_button(label.chars().take(24).collect::<String>())
                                    .on_hover_text("Preview context")
                                    .clicked()
                                {
                                    self.peek = Some(n);
                                }
                                if btn(ui, i::CLOSE, "Remove attachment") {
                                    remove = Some(n);
                                }
                            });
                        }
                    });
                    if let Some(n) = remove {
                        self.attachments.remove(n);
                    }
                }
                let enter = focused
                    && !self.modal()
                    && ui.input_mut(|input| {
                        input.consume_key(Modifiers::NONE, Key::Enter)
                            || input.consume_key(Modifiers::COMMAND, Key::Enter)
                    });
                let r = egui::ScrollArea::vertical()
                    .id_salt("chat-scroll")
                    .max_height(145.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut self.input)
                                .font(FontId::proportional(13.))
                                .desired_width(f32::INFINITY)
                                .desired_rows(3)
                                .frame(false)
                                .id(edit_id)
                                .hint_text("Ask a question or describe a task"),
                        )
                    })
                    .inner;
                if std::mem::take(&mut self.focus) {
                    r.request_focus();
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    ui.menu_button(i::ADD, |ui| {
                        if ui.button("Current File or Selection").clicked() {
                            *action = Some(Interaction::Attach);
                            ui.close();
                        }
                        if ui.button("MCP Tools…").clicked() {
                            *action = Some(Interaction::Mcp);
                            ui.close();
                        }
                        if ui.button("Installed Skills…").clicked() {
                            *action = Some(Interaction::Catalog(Kind::Skill, true));
                            ui.close();
                        }
                    })
                    .response
                    .on_hover_text("Add Context");
                    self.select_agent(ui, extensions, action);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = !self.input.trim().is_empty();
                        let send = ui
                            .add_enabled(
                                ready || busy,
                                Button::new(
                                    RichText::new(if busy { i::SEARCH_STOP } else { i::ARROW_UP })
                                        .size(15.)
                                        .color(colors().button_fg),
                                )
                                .corner_radius(12)
                                .fill(colors().blue)
                                .min_size(Vec2::splat(24.)),
                            )
                            .on_hover_text(if busy {
                                "Stop"
                            } else {
                                "Send (Enter)  ·  New line (Shift+Enter)"
                            })
                            .clicked();
                        if busy && send {
                            *action = Some(Interaction::Cancel);
                        } else if !busy && (send || enter) && ready {
                            *action = Some(Interaction::Send);
                        }
                    });
                });
            });
        if let Some(query) = self.input.strip_prefix('/').filter(|s| !s.contains(' ')) {
            let query = query.to_lowercase();
            let mut skill = None;
            let mut command = None;
            for entry in self
                .skills
                .iter()
                .filter(|s| s.name.to_lowercase().contains(&query))
                .take(4)
            {
                if ui
                    .button(format!("{}  /{}", i::LIBRARY, entry.name))
                    .on_hover_text(&entry.description)
                    .clicked()
                {
                    skill = Some((entry.name.clone(), entry.read()));
                }
            }
            if let Some(c) = &self.client {
                for cmd in c
                    .commands
                    .iter()
                    .filter(|s| s.to_lowercase().contains(&query))
                    .take(4)
                {
                    if ui.button(format!("{}  /{}", i::AGENT, cmd)).clicked() {
                        command = Some(cmd.clone());
                    }
                }
            }
            if let Some((name, result)) = skill {
                match result {
                    Ok(body) => {
                        self.input.clear();
                        self.attach(name, body);
                    }
                    Err(e) => self.problem = e,
                }
            }
            if let Some(cmd) = command {
                self.input = format!("/{cmd} ");
                self.focus = true;
            }
        }
    }
}

impl App {
    pub fn chat_panel(&mut self, ui: &mut Ui) {
        self.load_agents();
        let ctx = ui.ctx().clone();
        let extensions = self.extensions.offers("oxide.chat.ask");
        let actions = self.extensions.offers("oxide.chat.actions");
        let h = &mut self.agents;
        let mut action = None;
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let label = if h.extension_mode {
                "Extension model"
            } else if let Some(c) = &h.client {
                c.agent.as_str()
            } else {
                "New Chat"
            };
            let span = (ui.available_width() - 111.).max(48.);
            ui.allocate_ui_with_layout(
                vec2(span, 24.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(span);
                    ui.add(Label::new(RichText::new(label).font(semibold(13.))).truncate());
                },
            );
            if btn(ui, i::ADD, "New Chat") {
                action = Some(Interaction::New);
            }
            ui.menu_button(i::HISTORY, |ui| {
                if h.history.is_empty() {
                    ui.weak("No resumable chats in this window");
                }
                for entry in &h.history {
                    if ui
                        .button(&entry.title)
                        .on_hover_text(&entry.connection.item.name)
                        .clicked()
                    {
                        action = Some(Interaction::Connect(
                            Box::new(entry.connection.clone()),
                            Some(entry.id.clone()),
                        ));
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Chat History");
            ui.menu_button(i::ELLIPSIS, |ui| {
                for kind in [Kind::Agent, Kind::Mcp, Kind::Skill] {
                    if ui
                        .button(format!("{}  Browse {}…", kind.symbol(), kind.label()))
                        .clicked()
                    {
                        action = Some(Interaction::Catalog(kind, false));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("MCP Tools…").clicked() {
                    action = Some(Interaction::Mcp);
                    ui.close();
                }
                if actions && ui.button("Follow-ups and Feedback…").clicked() {
                    action = Some(Interaction::ExtensionActions);
                    ui.close();
                }
                if h.client.is_some() && ui.button("Disconnect Agent").clicked() {
                    action = Some(Interaction::Disconnect);
                    ui.close();
                }
            })
            .response
            .on_hover_text("More Actions");
        });
        let content = ui.available_rect_before_wrap();
        let bottom_id = ui.id().with("composer-height");
        let previous = ui.data(|d| d.get_temp::<f32>(bottom_id)).unwrap_or(112.);
        let y = content.bottom() - previous.min((content.height() - 60.).max(85.));
        let input_rect = Rect::from_min_max(pos2(content.left(), y), content.max);
        {
            let mut composer = ui.new_child(
                UiBuilder::new()
                    .id_salt("compose-box")
                    .max_rect(input_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            composer.set_clip_rect(content.intersect(ui.clip_rect()));
            let ui = &mut composer;
            if !h.problem.is_empty() {
                ui.horizontal(|ui| {
                    if btn(ui, i::CLOSE, "Dismiss") {
                        h.problem.clear();
                    }
                    ui.add(Label::new(RichText::new(&h.problem).color(colors().orange)).truncate())
                        .on_hover_text(&h.problem);
                });
            } else if let Some(c) = &h.client
                && !h.extension_mode
            {
                ui.horizontal(|ui| {
                    if c.busy || (c.session.is_none() && !c.closed) {
                        ui.spinner();
                    }
                    let label = if h.last_status.is_empty() {
                        &c.status
                    } else {
                        &h.last_status
                    };
                    ui.add(
                        Label::new(RichText::new(label).size(12.).color(colors().dim)).truncate(),
                    );
                });
            } else if h.extension_busy && h.extension_mode {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Waiting for response…");
                });
            }
            h.configuration(ui);
            h.composer(ui, extensions, &mut action);
            let height = ui.min_rect().height() + 4.;
            if (previous - height).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(bottom_id, height));
                ui.ctx().request_repaint();
            }
        }
        let history = Rect::from_min_max(
            content.min,
            pos2(content.right(), (y - 5.).max(content.top())),
        );
        let rest = history.size();
        {
            let mut history_ui = ui.new_child(
                UiBuilder::new()
                    .id_salt("conversation")
                    .max_rect(history)
                    .layout(Layout::top_down(Align::Min)),
            );
            history_ui.set_clip_rect(history.intersect(ui.clip_rect()));
            let ui = &mut history_ui;
            egui::ScrollArea::vertical()
                .id_salt("chat-transcript")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if h.transcript.entries.is_empty() {
                        ui.add_space((rest.y * 0.25).clamp(6., 128.));
                        ui.vertical_centered(|ui| {
                            let agent = h
                                .client
                                .as_ref()
                                .and(h.connected.as_ref())
                                .or_else(|| h.config.selected());
                            if let Some(item) = agent {
                                registry_ui::logo(
                                    ui,
                                    h.catalog.texture(&item.item),
                                    Kind::Agent,
                                    43.,
                                );
                            } else {
                                ui.label(
                                    RichText::new(i::CHAT_SPARKLE).size(40.).color(colors().dim),
                                );
                            }
                            ui.add_space(3.);
                            ui.label(RichText::new("Build with Agent").font(semibold(18.)));
                            ui.label(
                                RichText::new(if !self.has_folder {
                                    "Open a folder to start a conversation."
                                } else if !self.trusted {
                                    "Chat requires a trusted workspace."
                                } else if h.client.is_some() || h.extension_mode {
                                    "Add context with + or type / to choose a skill."
                                } else {
                                    "Connect an agent, then attach files, skills or tool results."
                                })
                                .size(13.)
                                .color(colors().dim),
                            );
                            ui.add_space(8.);
                            if !h.extension_mode && h.client.is_none() {
                                if let Some(c) = h.config.selected() {
                                    if button(
                                        ui,
                                        &format!(
                                            "Connect to {}",
                                            c.item.name.chars().take(24).collect::<String>()
                                        ),
                                    ) {
                                        action =
                                            Some(Interaction::Connect(Box::new(c.clone()), None));
                                    }
                                } else if button(ui, "Browse Agents") {
                                    action = Some(Interaction::Catalog(Kind::Agent, false));
                                }
                            }
                            if extensions
                                && !h.extension_mode
                                && ui.link("Use an extension model").clicked()
                            {
                                action = Some(Interaction::Extension);
                            }
                            ui.add_space(5.);
                            if ui.link("Browse MCP Servers").clicked() {
                                action = Some(Interaction::Catalog(Kind::Mcp, false));
                            }
                            if ui.link("Browse Skills").clicked() {
                                action = Some(Interaction::Catalog(Kind::Skill, false));
                            }
                        });
                    } else {
                        transcript(ui, &h.transcript);
                    }
                });
        }
        ui.allocate_rect(content, Sense::hover());
        match action {
            Some(Interaction::Catalog(kind, installed)) => {
                self.open_registry(&ctx, kind, installed)
            }
            Some(Interaction::Mcp) => self.show_mcp(&ctx),
            Some(Interaction::Attach) => self.attach_editor(),
            Some(Interaction::Send) => self.send_prompt(&ctx),
            Some(Interaction::Extension) => {
                h.extension_mode = true;
                h.focus = true;
            }
            Some(Interaction::ExtensionActions) => {
                self.run_extension_command(&ctx, "oxide.chat.actions")
            }
            Some(Interaction::Disconnect) => h.disconnect(),
            Some(Interaction::Connect(c, resume)) => self.request_launch(*c, false, resume),
            Some(Interaction::New) => {
                h.disconnect();
                h.transcript = Default::default();
                h.attachments.clear();
                h.input.clear();
                h.problem.clear();
                h.focus = true;
                if h.extension_mode {
                    self.extensions
                        .send(json!({"op":"command","id":"oxide.chat.clear"}));
                }
            }
            Some(Interaction::Cancel) => {
                if h.extension_mode {
                    self.run_extension_command(&ctx, "oxide.chat.cancel");
                } else if h.pending {
                    h.disconnect();
                } else if let Some(c) = &mut h.client
                    && let Err(e) = c.cancel()
                {
                    h.problem = e;
                }
            }
            None => {}
        }
    }
}
