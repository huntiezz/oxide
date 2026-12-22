//! Extension message actions preserve the identity of the extension's
//! original JS objects. Only labels and an opaque request key cross the pipe.
use super::*;
use std::collections::VecDeque;

struct Button {
    title: String,
    close: bool,
}
struct Message {
    key: u64,
    owner: String,
    text: String,
    detail: String,
    level: String,
    actions: Vec<Button>,
    modal: bool,
    started: Instant,
    response: Option<Option<usize>>,
}
fn safe(value: &Value, limit: usize) -> String {
    controls::escape_bidi(
        &value
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .take(limit)
            .collect::<String>(),
    )
}
impl Message {
    fn parse(value: &Value) -> Option<Self> {
        let items = value["actions"].as_array()?;
        if items.len() > 128 {
            return None;
        }
        let mut actions = Vec::new();
        for item in items {
            let title = safe(&item["title"], 2048).replace(['\n', '\t'], " ");
            if title.trim().is_empty() {
                return None;
            }
            actions.push(Button {
                title,
                close: item["close"] == true,
            });
        }
        let modal = value["modal"] == true;
        if !modal && actions.is_empty() {
            return None;
        }
        Some(Self {
            key: value["key"].as_u64()?,
            owner: safe(&value["extension"], 256).replace(['\n', '\t'], " "),
            text: safe(&value["text"], 8192),
            detail: safe(&value["detail"], 32768),
            level: safe(&value["level"], 12),
            actions,
            modal,
            started: Instant::now(),
            response: None,
        })
    }
    fn close_index(&self) -> Option<usize> {
        if self.modal {
            self.actions.iter().rposition(|button| button.close)
        } else {
            None
        }
    }
    fn content(&mut self, ui: &mut Ui, width: f32) {
        ui.set_width(width);
        let c = colors();
        ui.spacing_mut().item_spacing = vec2(8., 9.);
        let (symbol, color) = match self.level.as_str() {
            "warn" => ("warning", c.orange),
            "error" => ("error", c.red),
            _ => ("info", c.link),
        };
        ui.horizontal(|ui| {
            if let Some(icon) = codicon(symbol) {
                ui.label(RichText::new(icon.to_string()).size(17.).color(color));
            }
            ui.add_sized(
                vec2((ui.available_width() - 35.).max(40.), 22.),
                Label::new(RichText::new(&self.owner).font(semibold(12.)).color(c.dim)).truncate(),
            )
            .on_hover_text(&self.owner);
            if btn(ui, icons::CLOSE, "Dismiss") {
                self.response = Some(self.close_index());
            }
        });
        let max_height = (ui.ctx().content_rect().height() - 190.)
            .clamp(72., if self.modal { 420. } else { 185. });
        ScrollArea::vertical()
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let title = if self.modal {
                    RichText::new(&self.text).font(semibold(16.))
                } else {
                    RichText::new(&self.text).size(13.)
                };
                ui.add(Label::new(title.color(c.strong)).wrap().selectable(true));
                if self.modal && !self.detail.is_empty() {
                    ui.add(
                        Label::new(RichText::new(&self.detail).size(13.).color(c.text))
                            .wrap()
                            .selectable(true),
                    );
                }
            });
        let cancel = self.close_index();
        let mut primary = true;
        ScrollArea::vertical()
            .id_salt("actions")
            .max_height(122.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(7., 6.);
                    for (n, item) in self.actions.iter().enumerate() {
                        if Some(n) == cancel {
                            continue;
                        }
                        if draw_button(ui, &item.title, primary, width) {
                            self.response = Some(Some(n));
                        }
                        primary = false;
                    }
                    if self.modal {
                        let label = cancel.map(|i| self.actions[i].title.as_str()).unwrap_or(
                            if self.actions.is_empty() {
                                "OK"
                            } else {
                                "Cancel"
                            },
                        );
                        if draw_button(ui, label, primary, width) {
                            self.response = Some(cancel);
                        }
                    }
                });
            });
    }
    fn render(&mut self, ctx: &Context) {
        let max = if self.modal { 500. } else { 424. };
        let width = (ctx.content_rect().width() - 72.).clamp(182., max);
        let frame = egui::Frame::popup(&ctx.style())
            .fill(colors().quick_bg)
            .stroke(Stroke::new(1f32, colors().input_edge))
            .inner_margin(16)
            .corner_radius(8);
        let id = Id::new(("extension-message", self.key));
        if self.modal {
            let response = egui::Modal::new(id)
                .frame(frame)
                .show(ctx, |ui| self.content(ui, width));
            if response.should_close() {
                self.response = Some(self.close_index());
            }
        } else {
            egui::Area::new(id)
                .order(Order::Foreground)
                .anchor(Align2::RIGHT_BOTTOM, vec2(-14., -44.))
                .movable(false)
                .show(ctx, |ui| frame.show(ui, |ui| self.content(ui, width)));
        }
    }
}
fn draw_button(ui: &mut Ui, label: &str, primary: bool, width: f32) -> bool {
    let c = colors();
    let w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(13.), c.text)
        .size()
        .x
        + 22.;
    if w + 12. <= width {
        return action_button(ui, label, primary).clicked();
    }
    let fg = if primary { c.button_fg } else { c.strong };
    let label = RichText::new(label).size(13.).color(fg);
    ui.add_sized(
        vec2((width - 18.).max(100.), 26.),
        egui::Button::new(label)
            .wrap()
            .fill(if primary { c.blue } else { c.active })
            .corner_radius(4),
    )
    .clicked()
}

#[derive(Default)]
pub(super) struct Messages(VecDeque<Message>);
impl Messages {
    pub(super) fn modal(&self) -> bool {
        self.0.front().is_some_and(|m| m.modal)
    }
}
impl Manager {
    pub(super) fn enqueue_message(&mut self, value: &Value) {
        if let Some(message) = Message::parse(value)
            && self.messages.0.len() < 12
            && !self.messages.0.iter().any(|m| m.key == message.key)
        {
            if message.modal {
                let pos = self
                    .messages
                    .0
                    .iter()
                    .position(|m| !m.modal)
                    .unwrap_or(self.messages.0.len());
                self.messages.0.insert(pos, message);
            } else {
                self.messages.0.push_back(message);
            }
        } else if let Some(key) = value["key"].as_u64() {
            self.send(json!({"op":"reply","key":key,"value":null}));
        }
    }
    pub(super) fn invalidate_messages(&mut self) {
        for msg in std::mem::take(&mut self.messages.0) {
            self.send(json!({"op":"reply","key":msg.key,"value":null}));
        }
    }
    pub(crate) fn has_message_priority(&self) -> bool {
        self.messages.modal() || self.prompt.is_none() && !self.messages.0.is_empty()
    }
    pub(crate) fn message_ui(&mut self, ctx: &Context) {
        let Some(msg) = self.messages.0.front_mut() else {
            return;
        };
        let Some(host) = self.host.as_ref() else {
            self.messages = Default::default();
            return;
        };
        let remaining = Duration::from_secs(105).saturating_sub(msg.started.elapsed());
        if remaining.is_zero() {
            msg.response = Some(None);
        } else if msg.response.is_none() {
            msg.render(ctx);
            ctx.request_repaint_after(remaining);
        }
        if let Some(result) = msg.response {
            if host.send(json!({"op":"reply","key":msg.key,"value":result})) {
                let modal = msg.modal;
                self.messages.0.pop_front();
                if modal {
                    clear_focus(ctx);
                }
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(12));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(ctx: &Context, app: &mut App, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
        let full = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 500.))),
                focused: true,
                events,
                ..Default::default()
            },
            |ctx| app.extension_dialogs(ctx),
        );
        full.shapes
            .into_iter()
            .filter_map(|s| {
                if let Shape::Text(t) = s.shape {
                    Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                } else {
                    None
                }
            })
            .collect()
    }
    #[test]
    fn native_messages_prioritize_modals_and_require_an_explicit_action() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![], None);
        app.trusted = true;
        app.extensions = Manager::default();
        let (tx, recv) = mpsc::sync_channel(10);
        let (_send, rx) = mpsc::channel();
        app.extensions.host = Some(Host {
            tx: Some(tx),
            rx,
            child: None,
            dir: None,
        });
        let toast = json!({"op":"messageAction","key":3,"level":"info","extension":"sample.preview","text":"Ready","actions":[{"title":"Open Preview"}]});
        app.extension_event(&toast);
        assert!(!app.extensions.modal());
        let modal = json!({"op":"messageAction","key":4,"level":"warn","extension":"sample.preview","modal":true,"text":"Replace this file?",
            "detail":"Review the selected changes.","actions":[{"title":"Save"},{"title":"Keep Editing","close":true}]});
        app.extension_event(&modal);
        assert!(app.extensions.modal());
        frame(&ctx, &mut app, vec![]);
        let labels = frame(&ctx, &mut app, vec![]);
        for title in [
            "Replace this file?",
            "sample.preview",
            "Review the selected changes.",
            "Save",
            "Keep Editing",
        ] {
            assert!(
                labels.iter().any(|(s, r)| s == title
                    && r.left() > 0.
                    && r.right() < 760.
                    && r.bottom() < 500.),
                "{title} missing in {labels:?}"
            );
        }
        assert!(!labels.iter().any(|(s, _)| s == "Open Preview"));
        assert!(recv.try_recv().is_err());
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"reply","key":4,"value":1})
        );
        assert!(!app.extensions.modal());
        frame(&ctx, &mut app, vec![]);
        let labels = frame(&ctx, &mut app, vec![]);
        let pos = labels
            .iter()
            .find(|(s, _)| s == "Open Preview")
            .unwrap_or_else(|| panic!("{labels:?}"))
            .1
            .center();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"reply","key":3,"value":0})
        );
        assert!(!app.extensions.has_message_priority());
        app.extension_event(&modal);
        app.extensions.invalidate_messages();
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"reply","key":4,"value":null})
        );
    }
}
