//! Block layout for Markdown. Cache shaped text by document version,
//! available width and color theme. Only visible blocks are painted.
use super::document::{Block, Kind, Rich, Table, Task};
use super::*;
use egui::text::{CCursor, LayoutJob, TextFormat};
use pulldown_cmark::Alignment;
use std::sync::Arc;
type Text = Arc<egui::Galley>;
const BODY: f32 = 14.;
const LINE: f32 = 22.4;
const TABLE: f32 = 33.5;

pub(super) enum Hit {
    Link(String),
    Toggle(Task),
    Source(usize),
}
#[derive(Default)]
pub(super) struct Memo {
    pub height: Option<f32>,
    text: Option<Text>,
    table: Option<Matrix>,
}
struct Matrix {
    widths: Vec<f32>,
    rows: Vec<Vec<Text>>,
}

fn size(level: usize) -> f32 {
    match level {
        1 => 28.,
        2 => 21.,
        3 => 17.5,
        4 => 16.,
        5 => 14.,
        6 => 12.,
        _ => BODY,
    }
}
fn code_only(body: &Rich) -> bool {
    matches!(body.runs.as_slice(),[r] if r.style.code)
}
fn shape(ui: &Ui, body: &Rich, width: f32, level: usize) -> Text {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(8.);
    let font = size(level);
    let line = if (1..=6).contains(&level) {
        font * 1.25
    } else {
        LINE
    };
    for run in &body.runs {
        let style = &run.style;
        let inline_code = style.code && !code_only(body);
        let mut fmt = TextFormat {
            font_id: if style.code {
                FontId::monospace(font.max(11.))
            } else if level != 0 || style.bold {
                semibold(font)
            } else {
                FontId::proportional(font)
            },
            color: if style.link.is_some() {
                colors().link
            } else if style.code {
                colors().dim
            } else {
                colors().editor_fg
            },
            italics: style.italic,
            line_height: Some(if style.code && !inline_code {
                18.
            } else {
                line
            }),
            valign: Align::Center,
            ..Default::default()
        };
        if style.strike {
            fmt.strikethrough = Stroke::new(1f32, fmt.color);
        }
        if inline_code {
            fmt.background = colors().current_line;
        }
        job.append(&body.text[run.range.clone()], 0., fmt);
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

fn code(ui: &Ui, lang: &str, body: &str) -> Text {
    let ext = match lang {
        "rust" => "rs",
        "javascript" => "js",
        "typescript" => "ts",
        "python" => "py",
        "csharp" => "cs",
        "shell" => "sh",
        "markdown" => "md",
        _ => lang,
    };
    let mut job = LayoutJob::default();
    let mut fmt = TextFormat {
        font_id: FontId::monospace(14.),
        line_height: Some(19.),
        color: colors().editor_fg,
        ..Default::default()
    };
    if matches!(ext, "js" | "ts" | "jsx" | "tsx" | "json" | "jsonc") && body.len() <= 16 * 1024 {
        // Markdown webviews use a separate code palette from editor tokens.
        static JS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r##"(?P<comment>//[^\n]*|(?s:/\*.*?\*/))|(?P<string>"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|`(?:[^`\\]|\\.)*`)|(?P<keyword>\b(?:as|async|await|break|case|catch|class|const|continue|debugger|default|delete|do|else|enum|export|extends|false|finally|for|from|function|if|implements|import|in|instanceof|interface|let|new|null|of|private|public|return|static|super|switch|this|throw|true|try|type|typeof|undefined|var|void|while|yield)\b)|(?P<number>\b(?:0x[0-9a-fA-F]+|[0-9]+(?:\.[0-9]+)?)\b)|(?P<property>\b[A-Za-z_$][\w$]*:)"##).unwrap()
        });
        let mut cursor = 0;
        for token in JS.captures_iter(body) {
            let span = token.get(0).unwrap();
            fmt.color = colors().editor_fg;
            if cursor < span.start() {
                job.append(&body[cursor..span.start()], 0., fmt.clone());
            }
            fmt.color = if token.name("comment").is_some() {
                colors().green
            } else if token.name("string").is_some() {
                if colors().dark {
                    Color32::from_rgb(206, 145, 120)
                } else {
                    Color32::from_rgb(163, 21, 21)
                }
            } else if token.name("number").is_some() {
                if colors().dark {
                    Color32::from_rgb(181, 206, 168)
                } else {
                    Color32::from_rgb(9, 134, 88)
                }
            } else if token.name("property").is_some() {
                if colors().dark {
                    Color32::from_rgb(156, 220, 254)
                } else {
                    Color32::from_rgb(4, 81, 165)
                }
            } else if colors().dark {
                Color32::from_rgb(86, 156, 214)
            } else {
                Color32::from_rgb(0, 0, 255)
            };
            job.append(span.as_str(), 0., fmt.clone());
            cursor = span.end();
        }
        if cursor < body.len() {
            fmt.color = colors().editor_fg;
            job.append(&body[cursor..], 0., fmt);
        }
        return ui.fonts_mut(|f| f.layout_job(job));
    }
    let styles = crate::syntax::inline(ui.ctx(), body, ext);
    for (row, line) in body.split_inclusive('\n').enumerate() {
        let mut start = 0;
        if let Some(styles) = styles.get(row) {
            for &(end, fg) in &styles.spans {
                let end = end.min(line.len());
                if end > start && line.is_char_boundary(end) {
                    fmt.color = fg;
                    job.append(&line[start..end], 0., fmt.clone());
                    start = end;
                }
            }
        }
        if start < line.len() {
            fmt.color = colors().editor_fg;
            job.append(&line[start..], 0., fmt.clone());
        }
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

fn shape_table(ui: &Ui, table: &Table) -> Matrix {
    let mut widths = vec![0f32; table.align.len()];
    let rows = table
        .rows
        .iter()
        .enumerate()
        .map(|(y, row)| {
            row.iter()
                .enumerate()
                .map(|(x, body)| {
                    let g = shape(ui, body, 900., if y == 0 { 7 } else { 0 });
                    if let Some(w) = widths.get_mut(x) {
                        *w = w.max(g.size().x + if code_only(body) { 26. } else { 20. });
                    }
                    g
                })
                .collect()
        })
        .collect();
    Matrix { widths, rows }
}

fn display(ui: &mut Ui, at: Pos2, text: &Text, body: Option<&Rich>, block: &Block) -> Option<Hit> {
    let rect = Rect::from_min_size(at, text.size());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let response = ui.put(
        rect,
        Label::new(text.clone())
            .selectable(true)
            .sense(Sense::click_and_drag()),
    );
    let source = response
        .double_clicked()
        .then_some(Hit::Source(block.start));
    let Some(body) = body else {
        return source;
    };
    let p = response.hover_pos()?;
    if let Some(task) = block.task
        && p.x <= at.x + 21.
    {
        if response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Toggle task in Markdown source")
            .clicked()
        {
            return Some(Hit::Toggle(task));
        }
        return None;
    }
    let raw_pos = p - at - vec2(2., 0.);
    let cursor = text.cursor_from_pos(raw_pos);
    let Some((i, _)) = body.text.char_indices().nth(cursor.index) else {
        return source;
    };
    let Some(run) = body.runs.iter().find(|r| r.range.contains(&i)) else {
        return source;
    };
    let Some(dest) = run.style.link.as_ref() else {
        return source;
    };
    let start = body.text[..run.range.start].chars().count();
    let end = body.text[..run.range.end].chars().count();
    let a = text.pos_from_cursor(CCursor::new(start));
    let b = text.pos_from_cursor(CCursor::new(end));
    if (a.center().y - b.center().y).abs() < 2. {
        ui.painter().hline(
            (at.x + a.left())..=(at.x + b.left()),
            at.y + a.bottom() - 2.,
            Stroke::new(1f32, colors().link),
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(dest.as_ref())
        .clicked()
        .then(|| Hit::Link(dest.to_string()))
}

fn gap(prev: Option<&Block>, b: &Block) -> f32 {
    let Some(prev) = prev else {
        return 16.;
    };
    if matches!(b.kind, Kind::Heading(..)) {
        26.
    } else if b.list > 0 && prev.list > 0 {
        0.
    } else if matches!(prev.kind, Kind::Heading(..)) {
        16.
    } else if matches!(prev.kind, Kind::Table(_)) {
        8.
    } else if matches!(prev.kind, Kind::Picture(..)) {
        22.
    } else if prev.list > 0 {
        11.
    } else {
        14.
    }
}

pub(super) fn space(prev: Option<&Block>, block: &Block) -> f32 {
    gap(prev, block)
}
pub(super) fn estimate(b: &Block) -> f32 {
    match &b.kind {
        Kind::Code(_, body) => 34. + body.lines().count().max(1) as f32 * 19.5,
        Kind::Heading(depth, _) => size(*depth) * 1.25 + 7.,
        Kind::Table(table) => TABLE * table.rows.len() as f32,
        Kind::Rule => 2.,
        Kind::Picture(..) => 48.,
        Kind::Body(_) => LINE,
    }
}

fn extent(ui: &mut Ui, w: f32, h: f32) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(w.max(1.), h.max(1.)), Sense::hover());
    r
}
fn block_bg() -> Color32 {
    if colors().dark {
        colors().bg.lerp_to_gamma(Color32::WHITE, 0.075)
    } else {
        colors().bg.lerp_to_gamma(Color32::BLACK, 0.055)
    }
}
pub(super) fn row(
    ui: &mut Ui,
    block: &Block,
    memo: &mut Memo,
    width: f32,
    index: usize,
) -> Option<Hit> {
    let quote = block.quote.min(6) as f32;
    let list = block.list.min(10) as f32;
    let indent = 40. * list + quote * 15.;
    let inner = (width - indent).max(18.);
    let mut hit = None;
    match &block.kind {
        Kind::Body(body) | Kind::Heading(_, body) => {
            let depth = match &block.kind {
                Kind::Heading(depth, _) => *depth,
                _ => 0,
            };
            let text = memo
                .text
                .get_or_insert_with(|| shape(ui, body, inner, depth));
            let underline = depth == 1 || depth == 2;
            let h = text.size().y
                + match depth {
                    1 => 7.,
                    2 => 6.,
                    _ => 0.,
                };
            let r = extent(ui, width, h);
            if quote > 0. {
                ui.painter().rect_filled(r, 2, block_bg());
                for q in 0..quote as usize {
                    ui.painter().rect_filled(
                        Rect::from_min_size(r.min + vec2(q as f32 * 15., 0.), vec2(5., h)),
                        1,
                        colors().line,
                    );
                }
            }
            if let Some(marker) = &block.marker {
                ui.painter().text(
                    r.min + vec2(indent - 11., LINE * 0.5),
                    Align2::RIGHT_CENTER,
                    marker,
                    FontId::proportional(14.),
                    colors().editor_fg,
                );
            }
            if underline {
                ui.painter().hline(
                    r.x_range(),
                    r.bottom() - 0.5,
                    Stroke::new(1f32, colors().line.lerp_to_gamma(colors().text, 0.13)),
                );
            }
            let mut child = ui.new_child(UiBuilder::new().id_salt(("text", index)).max_rect(r));
            hit = display(
                &mut child,
                r.min
                    + vec2(
                        indent,
                        match depth {
                            1 => -3.,
                            2 => -2.,
                            _ => 1.,
                        },
                    ),
                text,
                Some(body),
                block,
            );
        }
        Kind::Code(lang, body) => {
            let text = memo.text.get_or_insert_with(|| code(ui, lang, body));
            let r = extent(ui, width, text.size().y.max(19.) + 37.);
            let r = Rect::from_min_max(pos2(r.left() + indent, r.top()), r.max);
            ui.painter().rect(
                r,
                3,
                block_bg(),
                Stroke::new(1f32, colors().line),
                StrokeKind::Inside,
            );
            let content = r.shrink(17.).translate(vec2(0., 4.));
            let mut child =
                ui.new_child(UiBuilder::new().id_salt(("code", index)).max_rect(content));
            child.set_clip_rect(content.intersect(ui.clip_rect()));
            ScrollArea::horizontal()
                .id_salt("fence")
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    let rect = extent(ui, text.size().x, text.size().y);
                    hit = display(ui, rect.min, text, None, block);
                });
            if ui.rect_contains_pointer(r) {
                let button =
                    Rect::from_center_size(r.right_top() + vec2(-18., 16.), Vec2::splat(22.));
                let response =
                    ui.interact(button, ui.id().with(("copy-code", index)), Sense::click());
                ui.painter().rect_filled(
                    button,
                    4,
                    if response.hovered() {
                        colors().hover
                    } else {
                        block_bg()
                    },
                );
                ui.painter().text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    "\u{ebcc}",
                    FontId::proportional(16.),
                    colors().text,
                );
                if response
                    .on_hover_text("Copy code")
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    ui.ctx().copy_text(body.clone());
                }
            }
        }
        Kind::Rule => {
            let r = extent(ui, width, 2.);
            ui.painter().rect_filled(r, 0, colors().line);
        }
        Kind::Table(table) => {
            let matrix = memo.table.get_or_insert_with(|| shape_table(ui, table));
            let total = matrix.widths.iter().sum::<f32>();
            let heights = matrix
                .rows
                .iter()
                .map(|row| row.iter().fold(TABLE, |n, txt| n.max(txt.size().y + 11.)))
                .collect::<Vec<_>>();
            let area = extent(ui, width, heights.iter().sum());
            let mut child = ui.new_child(UiBuilder::new().id_salt(("table", index)).max_rect(area));
            child.set_clip_rect(area.intersect(ui.clip_rect()));
            ScrollArea::horizontal()
                .id_salt("cells")
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    for (y, (row, h)) in matrix.rows.iter().zip(heights).enumerate() {
                        let r = extent(ui, total, h);
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let mut x = r.left();
                        let mut cells = ui.new_child(UiBuilder::new().id_salt(y).max_rect(r));
                        for (col, (text, w)) in row.iter().zip(&matrix.widths).enumerate() {
                            let pos = match table.align.get(col) {
                                Some(Alignment::Right) => x + w - text.size().x - 10.,
                                Some(Alignment::Center) => x + (w - text.size().x) * 0.5,
                                _ => x + 10.,
                            };
                            let inline = table.rows[y].get(col).is_some_and(code_only);
                            let at = pos2(
                                pos + if inline { 3. } else { 0. },
                                r.center().y - text.size().y * 0.5 + if inline { 2. } else { 0. },
                            );
                            if inline {
                                let code = Rect::from_center_size(
                                    pos2(at.x + text.size().x * 0.5, r.center().y),
                                    vec2(text.size().x + 6., 19.),
                                );
                                ui.painter().rect_filled(code, 4, block_bg());
                            }
                            if let Some(res) =
                                display(&mut cells, at, text, table.rows[y].get(col), block)
                            {
                                hit = Some(res);
                            }
                            x += w;
                        }
                        if y + 1 < matrix.rows.len() {
                            let c = if y == 0 {
                                colors().editor_fg
                            } else {
                                colors().line.lerp_to_gamma(colors().text, 0.13)
                            };
                            ui.painter()
                                .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1f32, c));
                        }
                    }
                });
        }
        Kind::Picture(..) => {}
    }
    hit
}
