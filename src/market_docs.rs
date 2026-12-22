//! Parse package documentation once in the background. Markdown stays
//! inert. No external images, tracking badges, commands or embedded HTML.
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug)]
pub enum Block {
    Heading(usize, String),
    Paragraph(String),
    Bullet(String),
    Quote(String),
    Code(String),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Break,
    Rule,
}

#[derive(Default, Debug)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub trimmed: bool,
}

fn plain(text: &str) -> String {
    static LINKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"!?\[([^\]\n]*)\]\([^)\n]+\)").unwrap());
    static TAGS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</?(?:a|br|div|p|img|b|i|span|code|sup|pre|font|kbd|details|summary|strong|em|picture|source|center)(?:\s+[^>]*)?/?>").unwrap()
    });
    let src = LINKS.replace_all(text, "$1");
    TAGS.replace_all(&src, "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}
fn cells(text: &str) -> Vec<String> {
    let s = text.trim().trim_matches('|');
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut escaped = false;
    for ch in s.chars() {
        if escaped {
            if ch != '|' {
                cell.push('\\');
            }
            cell.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' && row.len() < 7 {
            row.push(plain(cell.trim()));
            cell.clear();
        } else {
            cell.push(ch);
        }
    }
    if escaped {
        cell.push('\\');
    }
    row.push(plain(cell.trim()));
    row
}
fn separator(line: &str) -> bool {
    let mut count = 0;
    for part in line.trim().trim_matches('|').split('|') {
        let dashes = part.trim().trim_matches(':');
        if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
            return false;
        }
        count += 1;
    }
    (2..=8).contains(&count)
}
impl Document {
    pub fn parse(source: String) -> Self {
        const MAX_LINES: usize = 1600;
        const MAX_LINE: usize = 8192;
        let mut blocks = Vec::new();
        let mut trimmed = false;
        let mut lines = source.lines().take(MAX_LINES + 1).enumerate().peekable();
        let mut code = String::new();
        let mut fence = None;
        while let Some((n, line)) = lines.next() {
            if n == MAX_LINES {
                trimmed = true;
                break;
            }
            let line = if line.len() > MAX_LINE {
                trimmed = true;
                &line[..line.floor_char_boundary(MAX_LINE)]
            } else {
                line
            };
            let text = line.trim();
            if let Some(marker) = fence {
                if text.starts_with(marker) {
                    if !code.is_empty() {
                        blocks.push(Block::Code(std::mem::take(&mut code)));
                    }
                    fence = None;
                } else if code.len() < 65536 {
                    code.push_str(line);
                    code.push('\n');
                } else {
                    trimmed = true;
                }
                continue;
            }
            if text.starts_with("\u{0060}\u{0060}\u{0060}") || text.starts_with("~~~") {
                fence = Some(&text[..3]);
                continue;
            }
            if text.is_empty() {
                if !blocks.is_empty() && !matches!(blocks.last(), Some(Block::Break)) {
                    blocks.push(Block::Break);
                }
                continue;
            }
            if text.starts_with("![") || text.starts_with("[![") || text.starts_with("<!--") {
                continue;
            }
            if matches!(text, "---" | "___" | "***") {
                blocks.push(Block::Rule);
                continue;
            }
            if text.contains('|') && lines.peek().is_some_and(|(_, next)| separator(next)) {
                lines.next();
                let headers = cells(text);
                let mut rows = Vec::new();
                while lines.peek().is_some_and(|(n, row)| {
                    *n < MAX_LINES && row.contains('|') && !row.trim().is_empty()
                }) {
                    let (_, row) = lines.next().unwrap();
                    if row.len() > MAX_LINE {
                        trimmed = true;
                        continue;
                    }
                    let mut parts = cells(row);
                    parts.resize(headers.len(), String::new());
                    rows.push(parts);
                }
                blocks.push(Block::Table { headers, rows });
                continue;
            }
            let level = text.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&level) && text[level..].starts_with(' ') {
                blocks.push(Block::Heading(level, plain(text[level..].trim())));
            } else if let Some(item) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
                blocks.push(Block::Bullet(plain(item)));
            } else if let Some(quote) = text.strip_prefix('>') {
                blocks.push(Block::Quote(plain(quote.trim())));
            } else {
                let value = plain(text);
                if !value.trim().is_empty() {
                    blocks.push(Block::Paragraph(value));
                }
            }
        }
        if !code.is_empty() {
            blocks.push(Block::Code(code));
        }
        Self { blocks, trimmed }
    }
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headings_and_tables_are_parsed_without_any_resource_load() {
        let d=Document::parse("# Demo\n![badge](https://example.test/t.gif)\n| Name | Details |\n|:-|---:|\n| x | a \\| b |\n| [Link](command:a) | <b>safe</b> |".into());
        assert_eq!(d.blocks.len(), 2);
        let Block::Table { headers, rows } = &d.blocks[1] else {
            panic!("missing table")
        };
        assert_eq!(headers, &["Name", "Details"]);
        assert_eq!(rows, &[vec!["x", "a | b"], vec!["Link", "safe"]]);
    }
    #[test]
    fn bounded_code_and_tables_keep_unicode_boundaries() {
        let source = format!(
            "{}\n~~~ts\n  x()\n~~~\n{}",
            "x".repeat(8191) + "🦀",
            "line\n".repeat(1700)
        );
        let d = Document::parse(source);
        assert!(d.trimmed && d.blocks.len() <= 1600);
        assert!(matches!(&d.blocks[1],Block::Code(s)if s=="  x()\n"));
    }
}
