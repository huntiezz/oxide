//! Expanded conversations render local text and extension artwork only.
use super::*;

fn note_body(note: &Note) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let c = colors();
    let mut code = false;
    for (i, line) in note.body.lines().enumerate() {
        if note.markdown && line.trim_start().starts_with("\x60\x60\x60") {
            code = !code;
            continue;
        }
        let color = if code && line.starts_with('+') {
            c.green
        } else if code && line.starts_with('-') {
            c.red
        } else {
            c.text
        };
        let font = if code {
            FontId::monospace(13.)
        } else {
            FontId::proportional(13.)
        };
        let mut format = TextFormat::simple(font, color);
        if i > 0 && !job.text.is_empty() {
            job.append("\n", 0., format.clone());
        }
        if note.markdown && !code {
            for (ix, part) in line.split('\x60').enumerate() {
                format.font_id = if ix % 2 == 1 {
                    FontId::monospace(13.)
                } else {
                    FontId::proportional(13.)
                };
                format.background = if ix % 2 == 1 {
                    c.active
                } else {
                    Color32::TRANSPARENT
                };
                job.append(part, 0., format.clone());
            }
        } else {
            job.append(line, 0., format);
        }
    }
    job
}
impl Draw<'_> {
    pub(super) fn details(&mut self, ui: &mut Ui, t: &Thread) {
        let c = colors();
        ui.push_id(("conversation", t.key), |ui| {
            Frame::NONE
                .inner_margin(Margin {
                    left: 34,
                    right: 18,
                    top: 4,
                    bottom: 9,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let border = if t.state == Some(0) { c.focus } else { c.line };
                    Frame::NONE
                        .fill(c.bg)
                        .corner_radius(5)
                        .stroke(Stroke::new(1f32, border))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing = vec2(4., 5.);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.;
                                let title = if t.label.is_empty() {
                                    &t.controller
                                } else {
                                    &t.label
                                };
                                let width = (ui.available_width() - 92.).max(40.);
                                ui.allocate_ui_with_layout(
                                    vec2(width, 22.),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(width);
                                        ui.add(
                                            Label::new(
                                                RichText::new(title)
                                                    .font(semibold(13.))
                                                    .color(c.strong),
                                            )
                                            .truncate(),
                                        );
                                        let range = t.location();
                                        if !range.is_empty() && ui.available_width() > 66. {
                                            ui.label(RichText::new(range).size(12.).color(c.dim));
                                        }
                                    },
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if btn(ui, i::CLOSE, "Close Conversation") {
                                        self.collapse(ui, t);
                                    }
                                    if btn(ui, &symbol("go-to-file", "↗"), "Go to Source") {
                                        self.request(t, "open");
                                    }
                                    if !t.actions.is_empty() {
                                        ui.menu_button(i::ELLIPSIS, |ui| {
                                            for cmd in &t.actions {
                                                if ui
                                                    .add_enabled(
                                                        cmd.enabled,
                                                        Button::new(&cmd.title),
                                                    )
                                                    .clicked()
                                                {
                                                    self.invoke(t, cmd.key, None);
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                });
                            });
                            for note in &t.comments {
                                ui.separator();
                                let rendered = ui.push_id(note.key, |ui| {
                                    self.note_title(ui, t, note);
                                    if note.editing && !note.truncated {
                                        self.composer(ui, t, Some(note));
                                    } else {
                                        ui.add(Label::new(note_body(note)).wrap().selectable(true));
                                        if note.truncated {
                                            ui.label(
                                                RichText::new(
                                                    "This comment exceeds the preview limit.",
                                                )
                                                .size(12.)
                                                .color(c.dim),
                                            );
                                        }
                                    }
                                    if !note.reactions.is_empty() {
                                        self.reactions(ui, t, note);
                                    }
                                });
                                if self.display.focus_note == Some((t.key, note.key)) {
                                    self.display.focus_note = None;
                                    rendered.response.scroll_to_me(Some(Align::Center));
                                }
                            }
                            if t.count > t.comments.len() {
                                ui.label(
                                    RichText::new(format!(
                                        "Showing {} of {} comments",
                                        t.comments.len(),
                                        t.count
                                    ))
                                    .size(12.)
                                    .color(c.dim),
                                );
                            }
                            if !t.reply.is_empty() && !t.comments.iter().any(|n| n.editing) {
                                ui.separator();
                                self.composer(ui, t, None);
                            }
                        });
                });
        });
    }
    fn note_title(&mut self, ui: &mut Ui, t: &Thread, note: &Note) {
        let c = colors();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
        let p = ui.painter_at(r);
        let y = r.center().y;
        if !note
            .author_icon
            .paint(&p, self.images, pos2(r.left() + 9., y), 18., c.text, false)
        {
            p.text(
                pos2(r.left() + 9., y),
                Align2::CENTER_CENTER,
                symbol("account", "●"),
                FontId::proportional(16.),
                c.dim,
            );
        }
        let mut right = r.right() - 1.;
        if !note.editing {
            for action in note.actions.iter().rev() {
                if right < r.left() + 94. {
                    break;
                }
                let rect = Rect::from_center_size(pos2(right - 11., y), Vec2::splat(21.));
                let b = action_at(
                    ui,
                    self.images,
                    rect,
                    ui.id().with(action.key),
                    action,
                    i::ELLIPSIS,
                );
                if b.clicked() {
                    self.invoke(t, action.key, None);
                }
                right -= 23.;
            }
        }
        let mut x = r.left() + 24.;
        draw(&p, &mut x, y, right, &note.author, 13., c.strong);
        if let Some(stamp) = note.timestamp {
            draw(&p, &mut x, y, right, &relative(stamp), 12., c.dim);
        }
        draw(&p, &mut x, y, right, &note.label, 12., c.dim);
        if note.draft {
            draw(&p, &mut x, y, right, "Pending", 12., c.orange);
        }
    }
    fn reactions(&mut self, ui: &mut Ui, t: &Thread, note: &Note) {
        let c = colors();
        ui.horizontal_wrapped(|ui| {
            for reaction in &note.reactions {
                let icon = reaction.icon.present();
                let text = if icon {
                    reaction.count.to_string()
                } else {
                    format!("{} {}", reaction.title, reaction.count)
                };
                let galley = ui
                    .painter()
                    .layout_no_wrap(text, FontId::proportional(12.), c.text);
                let width = (galley.size().x + 13. + if icon { 18. } else { 0. }).clamp(34., 124.);
                let (r, b) = ui.allocate_exact_size(
                    vec2(width, 22.),
                    if reaction.enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let (hover, press) = button_motion(ui, &b);
                let color = if reaction.selected {
                    c.focus
                } else {
                    c.input_edge
                };
                let p = ui.painter_at(r);
                p.rect(
                    r.shrink(0.5 + press),
                    5,
                    if reaction.selected {
                        c.list_selected
                    } else {
                        c.input_bg.lerp_to_gamma(c.hover, hover)
                    },
                    Stroke::new(1f32, color),
                    StrokeKind::Inside,
                );
                let center = r.left_center() + vec2(6., 0.);
                let left = if icon
                    && reaction.icon.paint(
                        &p,
                        self.images,
                        center + vec2(8., 0.),
                        16.,
                        c.text,
                        false,
                    ) {
                    18.
                } else {
                    0.
                };
                p.galley(center + vec2(left, -galley.size().y * 0.5), galley, c.text);
                if b.clicked() {
                    self.invoke(t, reaction.key, None);
                }
                let info = if reaction.authors.is_empty() {
                    reaction.title.clone()
                } else {
                    format!("{} · {}", reaction.title, reaction.authors.join(", "))
                };
                b.on_hover_text(info);
            }
        });
    }
    fn composer(&mut self, ui: &mut Ui, t: &Thread, note: Option<&Note>) {
        let c = colors();
        let key = (t.key, note.map_or(0, |n| n.key));
        let id = input_id(key.0, key.1);
        let enabled = !self.display.busy.contains(&t.key);
        let focus = ui.memory(|m| m.has_focus(id));
        let submit =
            enabled && focus && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let cancel =
            enabled && focus && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let actions = note.map_or(t.reply.as_slice(), |note| note.actions.as_slice());
        let value = self
            .display
            .drafts
            .entry(key)
            .or_insert_with(|| note.map(|n| n.body.clone()).unwrap_or_default());
        let hint = if !t.placeholder.is_empty() {
            t.placeholder.as_str()
        } else if t.temporary {
            "Add a comment"
        } else {
            "Write a reply"
        };
        Frame::NONE
            .fill(c.input_bg)
            .stroke(Stroke::new(
                1f32,
                if focus { c.focus } else { c.input_edge },
            ))
            .corner_radius(4)
            .inner_margin(Margin::symmetric(7, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let edit = TextEdit::multiline(value)
                    .id(id)
                    .frame(false)
                    .margin(Margin::ZERO)
                    .font(FontId::proportional(13.))
                    .text_color(c.text)
                    .char_limit(16384)
                    .hint_text(RichText::new(hint).color(c.dim))
                    .desired_rows(2)
                    .desired_width(ui.available_width());
                let response = ui.add_enabled(enabled, edit);
                if self.display.focus_input == Some(key) && enabled {
                    self.display.focus_input = None;
                    response.request_focus();
                    response.scroll_to_me(Some(Align::Center));
                }
                if response.gained_focus() || response.changed() {
                    // The submit row must stay reachable when expanding a reply near
                    // the bottom of a small dock. Long edits keep the caret in view.
                    let mut area = response.rect;
                    if area.height() + 38. < ui.clip_rect().height() {
                        area.max.y += 38.;
                        ui.scroll_to_rect(area, None);
                    }
                }
                retain_focus(ui, id, false);
            });
        let mut clicked = None;
        let empty = value.trim().is_empty();
        let allowed = enabled && value.encode_utf16().count() <= 16384;
        let primary = if note.is_some() {
            actions.iter().rposition(|cmd| cmd.enabled)
        } else {
            actions.iter().position(|cmd| cmd.enabled)
        };
        ui.horizontal_wrapped(|ui| {
            for (index, cmd) in actions.iter().enumerate() {
                let active = allowed && if empty { cmd.empty } else { cmd.enabled };
                let main = Some(index) == primary;
                let b = ui
                    .add_enabled_ui(active, |ui| {
                        action_button(ui, &prompt::label(&cmd.title), main)
                    })
                    .inner;
                if active && (b.clicked() || submit && main) {
                    clicked = Some(cmd.key);
                }
            }
            if !allowed && enabled {
                ui.label(
                    RichText::new("Shorten this comment to submit.")
                        .size(12.)
                        .color(c.orange),
                );
            } else if !enabled {
                ui.spinner();
            } else if focus && ui.available_width() > 100. {
                let hint = if cfg!(target_os = "macos") {
                    "⌘Enter to submit"
                } else {
                    "Ctrl+Enter to submit"
                };
                ui.label(RichText::new(hint).size(12.).color(c.dim));
            }
        });
        if cancel {
            if note.is_some()
                && allowed
                && let Some(cmd) = actions.iter().find(|cmd| {
                    cmd.title.eq_ignore_ascii_case("Cancel")
                        && if empty { cmd.empty } else { cmd.enabled }
                })
            {
                clicked = Some(cmd.key);
            } else {
                self.collapse(ui, t);
                return;
            }
        }
        if let Some(key) = clicked {
            let text = value.clone();
            self.invoke(t, key, Some(&text));
        }
    }
}
