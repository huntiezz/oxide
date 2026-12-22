//! Small passive presentation model for the live CommonMark source.
//! Offsets are byte indices in the exact buffer revision being displayed.
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
pub(super) const SIZE: usize = 2 * 1024 * 1024;
const EVENT_LIMIT: usize = 65536;
const BLOCK_LIMIT: usize = 8192;
const INLINE_LIMIT: usize = 64 * 1024;
const TABLE_LIMIT: usize = 4096;
const LIMIT: &str =
    "The document is too complex to preview. Open the source to read the entire file.";
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<Arc<str>>,
}
pub(super) struct Run {
    pub style: Style,
    pub range: Range<usize>,
}
#[derive(Default)]
pub(super) struct Rich {
    pub text: String,
    pub runs: Vec<Run>,
}
impl Rich {
    fn append(&mut self, raw: &str, style: &Style) -> Result<(), String> {
        if self.text.len().saturating_add(raw.len()) > INLINE_LIMIT {
            return Err(LIMIT.into());
        }
        let start = self.text.len();
        self.text.push_str(raw);
        if let Some(last) = self.runs.last_mut()
            && &last.style == style
        {
            last.range.end = self.text.len()
        } else if !raw.is_empty() {
            self.runs.push(Run {
                style: style.clone(),
                range: start..self.text.len(),
            });
        }
        Ok(())
    }
}
pub(super) struct Table {
    pub align: Vec<Alignment>,
    pub rows: Vec<Vec<Rich>>,
}
pub(super) enum Kind {
    Body(Rich),
    Heading(usize, Rich),
    Code(String, String),
    Rule,
    Picture(String, String),
    Table(Table),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Task {
    pub byte: usize,
    pub checked: bool,
}
pub(super) struct Block {
    pub start: usize,
    pub list: usize,
    pub marker: Option<String>,
    pub task: Option<Task>,
    pub quote: usize,
    pub kind: Kind,
}
#[derive(Default)]
pub(super) struct Page {
    pub blocks: Vec<Block>,
    pub anchors: HashMap<String, usize>,
}
pub(super) fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if c.is_whitespace() {
            out.push('-');
        }
    }
    out
}
#[derive(Default)]
struct Model {
    start: Option<usize>,
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    task: Option<Task>,
    quote: usize,
    body: Rich,
    style: Style,
    stack: Vec<Style>,
    heading: Option<(usize, Option<String>)>,
    code: Option<(String, String)>,
    picture: Option<(String, String)>,
    table: Option<Table>,
    cells: usize,
    html: bool,
    page: Page,
    slugs: HashMap<String, usize>,
}
impl Model {
    fn push(&mut self, kind: Kind, at: usize) {
        self.page.blocks.push(Block {
            start: self.start.take().unwrap_or(at),
            list: self.lists.len(),
            marker: self.marker.take(),
            task: self.task.take(),
            quote: self.quote,
            kind,
        });
    }
    fn flush(&mut self, at: usize) {
        let body = std::mem::take(&mut self.body);
        if let Some((depth, id)) = self.heading.take() {
            let id = id.unwrap_or_else(|| slug(&body.text));
            let count = self.slugs.entry(id.clone()).or_default();
            let mut key = if *count > 0 {
                format!("{id}-{count}")
            } else {
                id.clone()
            };
            while self.page.anchors.contains_key(&key) {
                *count += 1;
                key = format!("{id}-{count}");
            }
            *count += 1;
            self.page.anchors.insert(key, self.page.blocks.len());
            self.push(Kind::Heading(depth, body), at);
        } else if !body.text.trim().is_empty() {
            self.push(Kind::Body(body), at);
        }
    }
    fn styled(&mut self, f: impl FnOnce(&mut Style)) {
        self.stack.push(self.style.clone());
        f(&mut self.style);
    }
    fn text(&mut self, s: &str, at: usize) -> Result<(), String> {
        self.start.get_or_insert(at);
        if let Some((_, body)) = self.code.as_mut().or(self.picture.as_mut()) {
            if body.len().saturating_add(s.len()) > INLINE_LIMIT {
                return Err(LIMIT.into());
            }
            body.push_str(s);
        } else {
            self.body.append(s, &self.style)?;
        }
        Ok(())
    }
    fn start(&mut self, tag: Tag<'_>, at: usize) {
        match tag {
            Tag::Heading { level, id, .. } => {
                self.flush(at);
                self.start = Some(at);
                self.heading = Some((level as usize, id.map(|i| i.into_string())));
            }
            Tag::Paragraph => {
                self.start.get_or_insert(at);
            }
            Tag::List(from) => {
                self.flush(at);
                self.lists.push(from);
            }
            Tag::Item => {
                self.flush(at);
                self.start = Some(at);
                self.marker = Some(if let Some(Some(n)) = self.lists.last_mut() {
                    let s = format!("{n}.");
                    *n = n.saturating_add(1);
                    s
                } else if self.lists.len() > 1 {
                    "◦".into()
                } else {
                    "•".into()
                });
            }
            Tag::CodeBlock(form) => {
                self.flush(at);
                self.start = Some(at);
                let lang = match form {
                    CodeBlockKind::Fenced(s) => s
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase(),
                    _ => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::Image { dest_url, .. } => {
                self.flush(at);
                self.start = Some(at);
                self.picture = Some((destination(&dest_url), String::new()));
            }
            Tag::BlockQuote(kind) => {
                self.flush(at);
                self.quote += 1;
                if let Some(kind) = kind {
                    let label = match kind {
                        BlockQuoteKind::Note => "Note",
                        BlockQuoteKind::Tip => "Tip",
                        BlockQuoteKind::Important => "Important",
                        BlockQuoteKind::Caution => "Caution",
                        BlockQuoteKind::Warning => "Warning",
                    };
                    let _ = self.body.append(
                        label,
                        &Style {
                            bold: true,
                            ..Default::default()
                        },
                    );
                    self.flush(at);
                }
            }
            Tag::Link { dest_url, .. } => {
                self.styled(|s| s.link = Some(destination(&dest_url).into()))
            }
            Tag::Emphasis => self.styled(|s| s.italic = true),
            Tag::Strong => self.styled(|s| s.bold = true),
            Tag::Strikethrough => self.styled(|s| s.strike = true),
            Tag::Table(align) => {
                self.flush(at);
                self.start = Some(at);
                self.table = Some(Table {
                    align,
                    rows: Vec::new(),
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(Vec::new());
                }
            }
            Tag::HtmlBlock => {
                self.flush(at);
                self.html = true;
            }
            Tag::FootnoteDefinition(id) => {
                self.flush(at);
                self.start = Some(at);
                self.marker = Some(format!("[{id}]"));
                self.page
                    .anchors
                    .insert(format!("fn-{}", slug(&id)), self.page.blocks.len());
            }
            _ => {}
        }
    }
    fn end(&mut self, tag: TagEnd, at: usize) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::FootnoteDefinition => self.flush(at),
            TagEnd::Item => {
                self.flush(at);
                self.marker = None;
                self.task = None;
            }
            TagEnd::List(_) => {
                self.flush(at);
                self.lists.pop();
            }
            TagEnd::CodeBlock => {
                if let Some((lang, mut body)) = self.code.take() {
                    if body.ends_with('\n') {
                        body.pop();
                    }
                    self.push(Kind::Code(lang, body), at);
                }
            }
            TagEnd::Image => {
                if let Some((dest, alt)) = self.picture.take() {
                    self.push(Kind::Picture(dest, alt), at);
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush(at);
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                self.style = self.stack.pop().unwrap_or_default()
            }
            TagEnd::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                    self.cells += 1;
                    row.push(std::mem::take(&mut self.body));
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.push(Kind::Table(table), at);
                }
            }
            TagEnd::HtmlBlock => {
                self.html = false;
                self.start = None;
            }
            _ => {}
        }
    }
}

fn destination(url: &str) -> String {
    if url.len() > 4096 || url.chars().any(|c| c.is_control()) {
        String::new()
    } else {
        url.into()
    }
}

pub(super) fn parse(text: &str) -> Result<Page, String> {
    if text.len() > SIZE {
        return Err("Markdown preview is limited to 2 MiB.".into());
    }
    let flags = Options::ENABLE_GFM
        | Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_FOOTNOTES;
    let mut p = Model::default();
    let mut depth = 0usize;
    for (count, (event, range)) in Parser::new_ext(text, flags).into_offset_iter().enumerate() {
        if count >= EVENT_LIMIT
            || p.page.blocks.len() >= BLOCK_LIMIT
            || p.cells >= TABLE_LIMIT
            || depth > 96
        {
            return Err(LIMIT.into());
        }
        let at = range.start;
        match event {
            Event::Start(tag) => {
                depth += 1;
                p.start(tag, at);
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                p.end(tag, at);
            }
            Event::Text(s) | Event::InlineMath(s) | Event::DisplayMath(s) => {
                if !p.html {
                    p.text(&s, at)?;
                }
            }
            Event::Code(s) => {
                let old = p.style.code;
                p.style.code = true;
                p.text(&s, at)?;
                p.style.code = old;
            }
            Event::Rule => {
                p.flush(at);
                p.push(Kind::Rule, at);
            }
            Event::SoftBreak => p.text(" ", at)?,
            Event::HardBreak => p.text("\n", at)?,
            Event::TaskListMarker(checked) => {
                if matches!(text.get(at..at + 3), Some("[ ]" | "[x]" | "[X]")) {
                    p.task = Some(Task {
                        byte: at + 1,
                        checked,
                    });
                }
                p.text(if checked { "[x] " } else { "[ ] " }, at)?;
            }
            Event::FootnoteReference(label) => {
                p.styled(|s| s.link = Some(format!("#fn-{}", slug(&label)).into()));
                p.text(&format!("[{label}]"), at)?;
                p.style = p.stack.pop().unwrap_or_default();
            }
            Event::InlineHtml(s)
                if matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "<br>" | "<br/>" | "<br />"
                ) =>
            {
                p.text("\n", at)?
            }
            // No embedded browser, JavaScript, forms, external CSS, data URIs
            // or iframe content is attached to this document.
            Event::Html(_) | Event::InlineHtml(_) => {}
        }
    }
    p.flush(text.len());
    Ok(p.page)
}
