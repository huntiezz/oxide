//! Render inert, pre-parsed Markdown in the native extension editor.
use super::*;
use marketplace::docs::{Block, Document};
fn rich_text(source: &str, mut bold: bool, default: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut code = false;
    for segment in source.split("**") {
        for text in segment.split('\u{0060}') {
            let style = TextFormat {
                font_id: if code {
                    FontId::monospace(12.)
                } else if bold {
                    semibold(13.)
                } else {
                    FontId::proportional(13.)
                },
                color: if bold { colors().strong } else { default },
                background: if code {
                    colors().active
                } else {
                    Color32::TRANSPARENT
                },
                line_height: Some(20.),
                ..Default::default()
            };
            job.append(text, 0., style);
            code = !code;
        }
        code = !code;
        bold = !bold;
    }
    job
}
fn table(ui: &mut Ui, headers: &[String], rows: &[Vec<String>]) {
    let c = colors();
    let width = ui.available_width();
    let cols = headers.len();
    let narrow = width < 420. && cols > 2;
    let first = if cols == 2 { 0.33 } else { 1. / cols as f32 };
    ui.spacing_mut().item_spacing.y = 0.;
    let visible = ui
        .data(|d| d.get_temp::<usize>(ui.id().with("table-limit")))
        .unwrap_or(48);
    for (n, row) in std::iter::once(headers)
        .chain(rows.iter().take(visible).map(Vec::as_slice))
        .enumerate()
    {
        let heading = n == 0;
        if narrow && heading {
            continue;
        }
        let mut layout = Vec::new();
        let mut offset = 0.;
        let mut height = 28f32;
        for (i, cell) in row.iter().enumerate() {
            let column = if narrow {
                width
            } else if i == 0 {
                width * first
            } else {
                width * (1. - first) / (cols - 1).max(1) as f32
            };
            let text = if narrow {
                format!("**{}**  {}", headers[i], cell)
            } else {
                cell.clone()
            };
            let mut job = rich_text(&text, heading, c.text);
            job.wrap.max_width = (column - 18.).max(20.);
            let galley = ui.painter().layout_job(job);
            if narrow {
                layout.push((vec2(8., offset + 5.), galley.clone()));
                offset += galley.size().y;
                height = offset + 10.;
            } else {
                height = height.max(galley.size().y + 10.);
                layout.push((vec2(offset + 8., 5.), galley));
                offset += column;
            }
        }
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        if ui.is_rect_visible(r) {
            let p = ui.painter_at(r);
            if heading || n % 2 == 0 {
                p.rect_filled(r, 0, if heading { c.active } else { c.panel });
            }
            p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1f32, c.rule));
            for (offset, galley) in layout {
                p.galley(r.min + offset, galley, c.text);
            }
        }
    }
    if rows.len() > visible {
        ui.add_space(6.);
        if ui
            .link(format!("Show more rows ({})", rows.len() - visible))
            .clicked()
        {
            let id = ui.id().with("table-limit");
            ui.data_mut(|d| d.insert_temp(id, visible + 48));
        }
    }
    ui.add_space(7.);
}
pub(super) fn render_readme(ui: &mut Ui, source: &Document) {
    let c = colors();
    ui.spacing_mut().item_spacing.y = 4.;
    if source.is_empty() {
        ui.weak("No displayable documentation in this release.");
        return;
    }
    let id = ui.id().with("doc-limit");
    let visible = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(180);
    for (n, block) in source.blocks.iter().take(visible).enumerate() {
        match block {
            Block::Break => ui.add_space(5.),
            Block::Rule => {
                ui.separator();
            }
            Block::Heading(level, text) => {
                ui.add_space(6.);
                let font = semibold(match level {
                    1 => 24.,
                    2 => 19.,
                    _ => 15.,
                });
                ui.add(
                    Label::new(RichText::new(text).font(font).color(c.strong))
                        .wrap()
                        .selectable(true),
                );
                if *level <= 2 {
                    ui.separator();
                }
                ui.add_space(3.);
            }
            Block::Paragraph(text) => {
                ui.add(
                    Label::new(rich_text(text, false, c.text))
                        .wrap()
                        .selectable(true),
                );
            }
            Block::Quote(text) => {
                egui::Frame::NONE
                    .fill(c.panel)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            Label::new(rich_text(text, false, c.dim))
                                .wrap()
                                .selectable(true),
                        );
                    });
            }
            Block::Bullet(text) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(3.);
                    ui.label("•");
                    ui.add(
                        Label::new(rich_text(text, false, c.text))
                            .wrap()
                            .selectable(true),
                    );
                });
            }
            Block::Code(text) => {
                egui::Frame::NONE
                    .fill(c.panel)
                    .corner_radius(5)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ScrollArea::both()
                            .id_salt(("doc-code", n))
                            .max_height(280.)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(
                                    Label::new(
                                        RichText::new(text.trim_end_matches('\n'))
                                            .monospace()
                                            .size(13.),
                                    )
                                    .extend()
                                    .selectable(true),
                                );
                            });
                    });
            }
            Block::Table { headers, rows } => {
                ui.push_id(("table", n), |ui| table(ui, headers, rows));
            }
        }
    }
    if source.blocks.len() > visible {
        ui.add_space(10.);
        if secondary(ui, "Show More") {
            ui.data_mut(|d| d.insert_temp(id, visible + 180));
        }
    } else if source.trimmed {
        ui.weak("Only part of this long document is shown.");
    }
}
