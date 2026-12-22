//! Cells use the editor's syntax palette. Rich output is strictly local:
//! a passive subset of Markdown, plain text, or bounded bitmap data.
use super::*;
use crate::marketplace::docs::{Block, Document as Markdown};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use egui::text::{LayoutJob, TextFormat};
use regex::Regex;
use std::io::Cursor;
use std::sync::LazyLock;

#[derive(Default)]
pub(super) struct Syntax {
    text: String,
    language: String,
    theme: u64,
    styles: Vec<crate::syntax::LineStyles>,
}
pub(super) fn line_height(font: f32) -> f32 {
    (font * 1.36).round().max(15.)
}
impl Syntax {
    pub fn layout(
        &mut self,
        ui: &Ui,
        body: &str,
        lang: &str,
        font: f32,
        width: f32,
    ) -> std::sync::Arc<egui::Galley> {
        let ext = match lang.to_ascii_lowercase().as_str() {
            "python" | "python3" => "py",
            "typescript" => "ts",
            "javascript" => "js",
            "markdown" => "md",
            "rust" => "rs",
            _ => lang,
        };
        let theme = crate::theme::current_id();
        if self.theme != theme || self.text != body || self.language != lang {
            self.styles = crate::syntax::inline(ui.ctx(), body, ext);
            self.text.clear();
            self.text.push_str(body);
            self.language = lang.to_owned();
            self.theme = theme;
        }
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        let mut format = TextFormat {
            font_id: FontId::monospace(font),
            line_height: Some(line_height(font)),
            color: colors().editor_fg,
            ..Default::default()
        };
        for (row, line) in body.split_inclusive('\n').enumerate() {
            let mut start = 0;
            if let Some(styles) = self.styles.get(row) {
                for &(end, fg) in &styles.spans {
                    let end = end.min(line.len());
                    if start < end && line.is_char_boundary(end) {
                        format.color = fg;
                        job.append(&line[start..end], 0., format.clone());
                        start = end;
                    }
                }
            }
            if start < line.len() {
                format.color = colors().editor_fg;
                job.append(&line[start..], 0., format.clone());
            }
        }
        if body.is_empty() {
            job.append("", 0., format);
        }
        ui.fonts_mut(|f| f.layout_job(job))
    }
}
fn inline(s: &str, size: f32, height: f32, fg: Color32) -> LayoutJob {
    static MARKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(\*\*[^*\n]+\*\*|__[^_\n]+__|`[^`\n]+`|\*[^*\n]+\*)").unwrap()
    });
    let mut job = LayoutJob::default();
    let plain = TextFormat {
        font_id: FontId::proportional(size),
        color: fg,
        line_height: Some(height),
        valign: Align::Center,
        ..Default::default()
    };
    let mut end = 0;
    for m in MARKS.find_iter(s).take(512) {
        if m.start() > end {
            job.append(&s[end..m.start()], 0., plain.clone());
        }
        let v = m.as_str();
        let mut fmt = plain.clone();
        let bold = v.starts_with("**") || v.starts_with("__");
        if bold {
            fmt.font_id = semibold(size);
        } else if v.starts_with('`') {
            fmt.font_id = FontId::monospace((size - 1.).max(11.));
            fmt.background = colors().active;
        } else {
            fmt.italics = true;
        }
        let offset = if bold { 2 } else { 1 };
        job.append(&v[offset..v.len() - offset], 0., fmt);
        end = m.end();
    }
    if end < s.len() {
        job.append(&s[end..], 0., plain);
    }
    job
}
pub(super) fn markdown(ui: &mut Ui, source: &Markdown, font: f32) {
    let size = (font * 1.2).round().max(13.);
    let height = (size * 1.47).round();
    let text = colors().text.lerp_to_gamma(colors().bg, 0.07);
    let mut after_heading = false;
    for block in &source.blocks {
        match block {
            Block::Heading(level, title) => {
                let scale = match level {
                    1 => 2.30,
                    2 => 2.0,
                    3 => 1.55,
                    4 => 1.32,
                    _ => 1.12,
                };
                let title_size = (size * scale).round();
                let title_height = (title_size * if *level == 2 { 1.38 } else { 1.50 }).round();
                if *level == 1 {
                    ui.add_space(2.);
                }
                if *level == 2 {
                    ui.add_space(-3.);
                }
                ui.add(
                    Label::new(inline(title, title_size, title_height, text))
                        .wrap()
                        .selectable(true),
                );
                after_heading = true;
                if *level == 1 {
                    ui.add_space(-2.);
                }
                if *level == 2 {
                    ui.add_space(5.);
                }
            }
            Block::Break => {
                ui.add_space(if after_heading {
                    height * 0.8
                } else {
                    height * 0.5
                });
                after_heading = false;
            }
            Block::Rule => {
                ui.separator();
            }
            Block::Paragraph(s) | Block::Quote(s) | Block::Bullet(s) => {
                ui.add_space(1.);
                let mut value = s.clone();
                if matches!(block, Block::Bullet(_)) {
                    value.insert_str(0, "•   ");
                }
                if matches!(block, Block::Quote(_)) {
                    value.insert_str(0, "│  ");
                }
                ui.add(
                    Label::new(inline(&value, size, height, text))
                        .wrap()
                        .selectable(true),
                );
                after_heading = false;
                ui.add_space(-1.);
            }
            Block::Code(s) => {
                Frame::NONE
                    .fill(colors().panel)
                    .inner_margin(Margin::same(9))
                    .corner_radius(3)
                    .show(ui, |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(s)
                                    .font(FontId::monospace(font))
                                    .color(colors().editor_fg),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            }
            Block::Table { headers, rows } => {
                let cols = headers.len().clamp(1, 16);
                let width = ui.available_width() / cols as f32;
                for (idx, row) in std::iter::once(headers).chain(rows).enumerate() {
                    ui.horizontal_top(|ui| {
                        for item in row.iter().take(cols) {
                            let label = if idx == 0 {
                                RichText::new(item).font(semibold(size - 1.))
                            } else {
                                RichText::new(item).size(size - 1.)
                            };
                            ui.add_sized(vec2(width, height), Label::new(label).wrap());
                        }
                    });
                    ui.separator();
                }
            }
        }
    }
    if source.blocks.is_empty() {
        ui.weak("Double-click to edit this Markdown cell.");
    }
    if source.trimmed {
        ui.weak("Long Markdown preview shortened.");
    }
}
pub(super) fn parse(text: &str) -> Markdown {
    Markdown::parse(text[..text.floor_char_boundary(128 * 1024)].to_owned())
}
pub(super) enum Piece {
    Text(String, bool),
    Bitmap(TextureHandle),
    Markdown(Markdown),
    Omitted(&'static str),
}
fn bitmap(ctx: &Context, mime: &str, data: &Value) -> Option<TextureHandle> {
    let s = model::lines(data)?;
    if s.len() > 3 * 1024 * 1024 {
        return None;
    }
    let bytes = STANDARD.decode(s.trim()).ok()?;
    let format = match mime {
        "image/png" => image::ImageFormat::Png,
        "image/jpeg" => image::ImageFormat::Jpeg,
        "image/webp" => image::ImageFormat::WebP,
        _ => return None,
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let pixels = reader.decode().ok()?.to_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    if size[0] * size[1] > 2_000_000 {
        return None;
    }
    let img = ColorImage::from_rgba_unmultiplied(size, pixels.as_raw());
    Some(ctx.load_texture("notebook-output", img, TextureOptions::LINEAR))
}
pub(super) fn pieces(ctx: &Context, outputs: &[Value]) -> Vec<Piece> {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    let mut pieces = Vec::new();
    let mut chars = 0;
    let mut images = 0;
    for value in outputs {
        if pieces.len() >= 64 || chars >= 128 * 1024 {
            pieces.push(Piece::Omitted(
                "Preview shortened. The saved output is unchanged.",
            ));
            break;
        }
        let data = &value["data"];
        if let Some((mime, value)) = ["image/png", "image/jpeg", "image/webp"]
            .iter()
            .find_map(|&mime| data.get(mime).map(|v| (mime, v)))
            && images < 3
            && let Some(bitmap) = bitmap(ctx, mime, value)
        {
            pieces.push(Piece::Bitmap(bitmap));
            images += 1;
            continue;
        }
        if let Some(md) = model::lines(&data["text/markdown"]) {
            chars += md.len();
            pieces.push(Piece::Markdown(parse(&md)));
            continue;
        }
        let is_error = value["output_type"] == "error" || value["name"] == "stderr";
        let text = if value["output_type"] == "error" {
            let stack = value["traceback"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            if stack.is_empty() {
                format!(
                    "{}: {}",
                    value["ename"].as_str().unwrap_or("Error"),
                    value["evalue"].as_str().unwrap_or("")
                )
            } else {
                stack
            }
        } else if let Some(s) =
            model::lines(&value["text"]).or_else(|| model::lines(&data["text/plain"]))
        {
            s
        } else if let Some(json) = data.get("application/json") {
            serde_json::to_string_pretty(json).unwrap_or_default()
        } else {
            pieces.push(Piece::Omitted(
                "Rich output preserved. No active content is loaded.",
            ));
            continue;
        };
        let end = text.floor_char_boundary((128 * 1024 - chars).min(text.len()));
        let plain = ANSI.replace_all(&text[..end], "");
        let s = plain
            .trim_end_matches(['\r', '\n'])
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect::<String>();
        chars += end;
        pieces.push(Piece::Text(s, is_error));
        if end < text.len() {
            pieces.push(Piece::Omitted(
                "Preview shortened. The saved output is unchanged.",
            ));
            break;
        }
    }
    pieces
}
pub(super) fn output(ui: &mut Ui, pieces: &[Piece], size: f32) {
    for piece in pieces {
        match piece {
            Piece::Text(s, error) => {
                let fmt = TextFormat {
                    font_id: FontId::monospace(size),
                    line_height: Some(line_height(size)),
                    color: if *error { colors().red } else { colors().text },
                    ..Default::default()
                };
                let mut job = LayoutJob::default();
                job.append(s, 0., fmt);
                ui.add(Label::new(job).wrap().selectable(true));
            }
            Piece::Bitmap(handle) => {
                let native = handle.size_vec2();
                let scale = (ui.available_width() / native.x)
                    .min(1.)
                    .min(480. / native.y);
                ui.add(egui::Image::new((handle.id(), native * scale)));
            }
            Piece::Markdown(md) => markdown(ui, md, size),
            Piece::Omitted(s) => {
                ui.weak(*s);
            }
        }
    }
}
