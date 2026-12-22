//! Decode the bytes at the active offset, never beyond the end of the source.
use super::*;

pub(super) fn values(bytes: &[u8], little: bool) -> Vec<(&'static str, String)> {
    let b = bytes.first().copied();
    let mut list = Vec::new();
    let mut row =
        |name, body: Option<String>| list.push((name, body.unwrap_or_else(|| "—".into())));
    row("Hex", b.map(|x| format!("0x{x:02X}")));
    row("Binary", b.map(|x| format!("{x:08b}")));
    row("Octal", b.map(|x| format!("{x:03o}")));
    row(
        "ASCII",
        b.map(|x| match x {
            0 => "NUL".into(),
            9 => "TAB".into(),
            10 => "LF".into(),
            13 => "CR".into(),
            32 => "Space".into(),
            127 => "DEL".into(),
            33..=126 => (x as char).to_string(),
            _ => "·".into(),
        }),
    );
    row("UTF-8", read_character(bytes));
    row("UInt8", b.map(|n| n.to_string()));
    row("Int8", b.map(|n| (n as i8).to_string()));
    macro_rules! field {
        ($label:literal,$ty:ty,$width:literal) => {
            row(
                $label,
                bytes
                    .get(..$width)
                    .and_then(|b| b.try_into().ok())
                    .map(|b| {
                        let n = if little {
                            <$ty>::from_le_bytes(b)
                        } else {
                            <$ty>::from_be_bytes(b)
                        };
                        format!("{n:?}")
                    }),
            );
        };
    }
    field!("UInt16", u16, 2);
    field!("Int16", i16, 2);
    field!("UInt32", u32, 4);
    field!("Int32", i32, 4);
    field!("UInt64", u64, 8);
    field!("Int64", i64, 8);
    field!("Float32", f32, 4);
    field!("Float64", f64, 8);
    let units = bytes.as_chunks::<2>().0.iter().take(2).map(|p| {
        if little {
            u16::from_le_bytes([p[0], p[1]])
        } else {
            u16::from_be_bytes([p[0], p[1]])
        }
    });
    row(
        "UTF-16",
        char::decode_utf16(units)
            .next()
            .and_then(Result::ok)
            .map(display),
    );
    list
}
fn display(c: char) -> String {
    if c.is_control() || c.is_whitespace() {
        format!("U+{:04X}", c as u32)
    } else {
        format!("{c}  U+{:04X}", c as u32)
    }
}
fn read_character(bytes: &[u8]) -> Option<String> {
    (1..=4)
        .find_map(|width| {
            std::str::from_utf8(bytes.get(..width)?)
                .ok()?
                .chars()
                .next()
        })
        .map(display)
}
pub(super) fn inspector(ui: &mut Ui, doc: &mut Document) {
    let pos = doc.position.head;
    if let Err(e) = doc.inspected.warm(&doc.source, pos, 8) {
        doc.message(e.to_string(), true);
        return;
    }
    let bytes = doc.inspected.slice(pos, 8);
    let width = ui.available_width();
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let (header, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
    ui.painter().text(
        header.left_center() + vec2(12., 0.),
        Align2::LEFT_CENTER,
        "Data Inspector",
        semibold(12.),
        colors().strong,
    );
    let close = Rect::from_center_size(header.right_center() - vec2(15., 0.), Vec2::splat(21.));
    let response = ui.interact(close, ui.id().with("close"), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(close, 3, colors().hover);
    }
    ui.painter().text(
        close.center(),
        Align2::CENTER_CENTER,
        icons::CLOSE,
        FontId::proportional(16.),
        colors().text,
    );
    if response.on_hover_text("Hide Data Inspector").clicked() {
        doc.inspector = false;
    }
    ScrollArea::vertical()
        .id_salt("inspect-bytes")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 5.;
                    ui.add(
                        Label::new(
                            RichText::new(format!("0x{pos:08X}"))
                                .font(FontId::monospace(15.))
                                .color(colors().editor_fg),
                        )
                        .truncate(),
                    );
                    if let Some(b) = bytes.first() {
                        let total = ui.available_width();
                        let (r, _) = ui.allocate_exact_size(vec2(total, 25.), Sense::hover());
                        let w = (total - 4.) / 8.;
                        for i in 0..8 {
                            let bit = (b >> (7 - i)) & 1;
                            let x = r.left() + w * i as f32 + if i >= 4 { 4. } else { 0. };
                            let box_ = Rect::from_min_size(
                                pos2(x, r.top()),
                                vec2((w - 2.).max(1.), r.height()),
                            );
                            let fill = if bit == 1 {
                                colors().select
                            } else {
                                colors().active
                            };
                            ui.painter().rect_filled(box_, 3, fill);
                            ui.painter().text(
                                box_.center(),
                                Align2::CENTER_CENTER,
                                if bit == 1 { "1" } else { "0" },
                                FontId::monospace(14.),
                                if bit == 1 {
                                    colors().strong
                                } else {
                                    colors().dim
                                },
                            );
                            ui.interact(box_, ui.id().with(("bit", i)), Sense::hover())
                                .on_hover_text(format!("Bit {} = {bit}", 7 - i));
                        }
                    }
                    ui.add_space(1.);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        if ui
                            .selectable_label(doc.little_endian, "Little Endian")
                            .clicked()
                        {
                            doc.little_endian = true;
                        }
                        if ui
                            .selectable_label(!doc.little_endian, "Big Endian")
                            .clicked()
                        {
                            doc.little_endian = false;
                        }
                    });
                    ui.separator();
                    ui.spacing_mut().item_spacing.y = 0.;
                    for (name, value) in values(bytes, doc.little_endian) {
                        let (r, response) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::click());
                        if response.hovered() {
                            ui.painter().rect_filled(r, 3, colors().hover);
                        }
                        let text = ui.painter().layout_no_wrap(
                            value.clone(),
                            FontId::monospace(12.),
                            colors().editor_fg,
                        );
                        let label = ui.painter().text(
                            r.left_center(),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(12.),
                            colors().dim,
                        );
                        let value_rect =
                            Rect::from_min_max(pos2(label.right() + 7., r.top()), r.max);
                        let x = (r.right() - text.size().x - 1.).max(value_rect.left());
                        ui.painter_at(value_rect).galley(
                            pos2(x, r.center().y - text.size().y * 0.5),
                            text,
                            colors().editor_fg,
                        );
                        if response
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(format!("Copy {name}  ·  {value}"))
                            .clicked()
                            && value != "—"
                        {
                            ui.ctx().copy_text(value);
                        }
                    }
                    ui.add_space(8.);
                    ui.separator();
                    ui.spacing_mut().item_spacing.y = 5.;
                    ui.label(
                        RichText::new("File Information")
                            .font(semibold(12.))
                            .color(colors().strong),
                    );
                    ui.add(
                        Label::new(RichText::new(&doc.source.label).color(colors().text))
                            .truncate(),
                    )
                    .on_hover_text(&doc.source.label);
                    ui.label(RichText::new(&doc.format).color(colors().dim).size(12.));
                    ui.label(
                        RichText::new(format!("{} bytes", doc.source.len))
                            .color(colors().dim)
                            .size(12.),
                    );
                    if let Some(dir) = &doc.directory
                        && let Some(n) = dir.selected
                        && let Some(entry) = dir.entries.get(n)
                    {
                        ui.label(
                            RichText::new(format!(
                                "{} · {} packed bytes",
                                entry.method, entry.compressed
                            ))
                            .size(12.)
                            .color(colors().dim),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{}   {:08X}",
                                if entry.partial() {
                                    "Listed CRC32"
                                } else {
                                    "CRC32"
                                },
                                entry.crc
                            ))
                            .font(FontId::monospace(12.))
                            .color(colors().text),
                        );
                    }
                });
        });
}
