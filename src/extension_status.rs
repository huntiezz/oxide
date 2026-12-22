//! Native extension status bar buttons. Commands stay in the host so a
//! workspace URI or complex argument never needs to round trip through JSON.
use super::*;

pub(super) struct Item {
    key: u64,
    enabled: bool,
    right: bool,
    name: String,
    tooltip: String,
    text: String,
    icon: Option<(char, bool)>,
    color: Value,
    background: String,
}

fn line(v: &Value, max: usize) -> String {
    v.as_str()
        .unwrap_or("")
        .chars()
        .take(max)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn parse_item(v: &Value) -> Option<Item> {
    let key = v["key"].as_u64()?;
    let raw = line(&v["text"], 256);
    let mut text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let mut icon = None;
    if let Some((id, tail)) = text.strip_prefix("$(").and_then(|s| s.split_once(')'))
        && let Some(ch) = codicon(id)
    {
        icon = Some((ch, id.ends_with("~spin")));
        text = tail.trim_start();
    }
    let text = prompt::label(text);
    let name = line(&v["name"], 128);
    let owner = line(&v["extension"], 128);
    let mut tooltip = prompt::label(
        &v["tooltip"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(2048)
            .collect::<String>(),
    );
    if tooltip.is_empty() {
        tooltip = if name.is_empty() {
            text.clone()
        } else {
            name.clone()
        };
    }
    if !owner.is_empty() {
        if !tooltip.is_empty() {
            tooltip.push('\n');
        }
        tooltip.push_str(&owner);
    }
    Some(Item {
        key,
        enabled: v["enabled"] == true,
        right: v["right"] == true,
        name,
        tooltip,
        text,
        icon,
        color: Value::String(line(&v["color"], 64)),
        background: line(&v["background"], 48),
    })
}

pub(super) fn parse(msg: &Value) -> Vec<Item> {
    if let Some(entries) = msg["items"].as_array() {
        let mut keys = std::collections::HashSet::new();
        return entries
            .iter()
            .take(100)
            .filter_map(parse_item)
            .filter(|v| keys.insert(v.key))
            .collect();
    }
    parse_item(&json!({"key":0,"text":msg["text"]}))
        .into_iter()
        .collect()
}

impl Item {
    fn paint(&self, ui: &mut Ui, area: &mut Rect, tint: Color32, motion: bool) -> Option<u64> {
        let c = crate::style::palette();
        let bg = match self.background.as_str() {
            "statusBarItem.errorBackground" => Some(c.red),
            "statusBarItem.warningBackground" => Some(c.orange),
            _ => None,
        };
        let fg = if let Some(bg) = bg {
            let lum = 0.2126 * bg.r() as f32 + 0.7152 * bg.g() as f32 + 0.0722 * bg.b() as f32;
            if lum > 133. {
                Color32::BLACK
            } else {
                Color32::WHITE
            }
        } else {
            crate::decorations::color(&self.color).unwrap_or(tint)
        };
        let text = ui
            .painter()
            .layout_no_wrap(self.text.clone(), FontId::proportional(12.), fg);
        let icon_width = if self.icon.is_none() {
            0.
        } else if self.text.is_empty() {
            14.
        } else {
            18.
        };
        let width = (if self.text.is_empty() {
            0.
        } else {
            text.size().x
        }) + icon_width
            + 16.;
        if area.width() < width + 8. {
            return None;
        }
        let x = if self.right {
            area.max.x -= width;
            area.max.x
        } else {
            area.min.x += width;
            area.min.x - width
        };
        let rect = Rect::from_center_size(pos2(x + width / 2., area.center().y), vec2(width, 24.));
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui.interact(rect, ui.id().with(("extension-status", self.key)), sense);
        let label = if self.name.is_empty() {
            self.text.as_str()
        } else {
            self.name.as_str()
        };
        resp.widget_info(|| {
            WidgetInfo::labeled(
                if self.enabled {
                    WidgetType::Button
                } else {
                    WidgetType::Label
                },
                true,
                label,
            )
        });
        let (hover, press) = if self.enabled {
            crate::style::button_motion(ui, &resp)
        } else {
            (0., 0.)
        };
        if let Some(bg) = bg {
            ui.painter().rect_filled(rect, 4, bg);
        }
        if hover > 0. {
            ui.painter()
                .rect_filled(rect.shrink(press), 4, c.hover.gamma_multiply(hover));
        }
        let center = rect.center().y + press * 0.6;
        if let Some((ch, spin)) = self.icon {
            let g = ui
                .painter()
                .layout_no_wrap(ch.to_string(), FontId::proportional(14.), fg);
            let mut shape =
                egui::epaint::TextShape::new(pos2(x + 15., center) - g.size() * 0.5, g, fg);
            if spin && motion && ui.is_rect_visible(rect) && ui.input(|input| input.focused) {
                let angle = ui.input(|input| (input.time.rem_euclid(1.5) / 1.5) as f32)
                    * std::f32::consts::TAU;
                shape = shape.with_angle_and_anchor(angle, Align2::CENTER_CENTER);
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f32(1. / 120.));
            }
            ui.painter().add(shape);
        }
        if !self.text.is_empty() {
            ui.painter().galley(
                pos2(x + 8. + icon_width, center - text.size().y * 0.5),
                text,
                fg,
            );
        }
        let resp = if self.enabled {
            resp.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            resp
        };
        let clicked = resp.clicked();
        if !self.tooltip.is_empty() {
            resp.on_hover_text(&self.tooltip);
        }
        (self.enabled && clicked).then_some(self.key)
    }
}
fn paint(
    items: &[Item],
    ui: &mut Ui,
    mut area: Rect,
    tint: Color32,
    motion: bool,
) -> (Rect, Option<u64>) {
    let mut clicked = None;
    // The host sends descending priority. On both sides higher priority is
    // further left, so lay right-aligned entries out from the back.
    for item in items
        .iter()
        .filter(|v| !v.right)
        .chain(items.iter().rev().filter(|v| v.right))
    {
        if area.width() < 24. {
            break;
        }
        if let Some(key) = item.paint(ui, &mut area, tint, motion) {
            clicked = Some(key);
        }
    }
    (area, clicked)
}
impl Manager {
    pub(crate) fn paint_status(
        &self,
        ui: &mut Ui,
        area: Rect,
        tint: Color32,
        motion: bool,
    ) -> Rect {
        let (free, clicked) = paint(&self.status, ui, area, tint, motion);
        if let Some(key) = clicked {
            self.send(json!({"op":"statusCommand","key":key}));
        }
        free
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icons_actions_and_alignment_survive_keyboard_and_pointer_updates() {
        let items = parse(&json!({"items":[
            {"key":1,"name":"Build","text":"$(sync~spin) Build","tooltip":"$(tools) Compile","extension":"fixture.build","enabled":true,"color":"#08B7FF"},
            {"key":2,"right":true,"text":"First","background":"statusBarItem.warningBackground"},
            {"key":3,"right":true,"text":"Last","enabled":true},
            {"key":4,"text":"   "},
            {"key":3,"text":"Duplicate"}
        ]}));
        assert_eq!(items.len(), 3);
        assert!(items[0].icon.is_some_and(|(_, spin)| spin));
        assert_eq!(items[0].text, "Build");
        assert!(items[0].tooltip.ends_with("Compile\nfixture.build"));
        let ctx = Context::default();
        let frame = |width: f32, pointer: Option<(f32, bool)>| {
            let mut result = (Rect::NOTHING, None);
            let area = Rect::from_min_size(Pos2::ZERO, vec2(width, 32.));
            let events = if let Some((x, pressed)) = pointer {
                let pos = pos2(x, 16.);
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]
            } else {
                vec![]
            };
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(area),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            result = paint(&items, ui, area, Color32::WHITE, false);
                        });
                },
            );
            let labels = out
                .shapes
                .into_iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = s.shape {
                        Some((
                            t.galley.text().to_owned(),
                            t.visual_bounding_rect().center().x,
                        ))
                    } else {
                        None
                    }
                })
                .collect::<HashMap<String, f32>>();
            (result, labels)
        };
        let ((free, _), labels) = frame(540., None);
        assert!(labels["Build"] < free.left());
        assert!(free.right() < labels["First"] && labels["First"] < labels["Last"]);
        for (title, key) in [("Build", Some(1)), ("First", None), ("Last", Some(3))] {
            let x = labels[title];
            assert_eq!(frame(540., Some((x, true))).0.1, None);
            assert_eq!(frame(540., Some((x, false))).0.1, key);
        }
        let ((free, clicked), labels) = frame(20., None);
        assert!(labels.is_empty() && clicked.is_none());
        assert_eq!(free.width(), 20.);
        let legacy = parse(&json!({"text":"old"}));
        assert_eq!(legacy.len(), 1);
        assert!(!legacy[0].enabled);
    }
}
