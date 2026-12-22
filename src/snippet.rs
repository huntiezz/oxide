//! Local subset of VS Code's snippet grammar, adapted from
//! src/vs/editor/contrib/snippet/browser/{snippetParser,snippetSession}.ts.
//! Copyright (c) Microsoft Corporation. Licensed under MIT, see LICENSE.txt.
//! The catalog includes the 194 entries in extensions/*/snippets/*.code-snippets
//! at microsoft/vscode 5752945b2d8eb4caadb1b01aa3dfd02858643701. Body arrays
//! are joined by LF, names supply missing descriptions and the HTML document
//! uses "html" as its trigger. Rust, Go and Python entries are local additions.

use crate::buffer::{Buffer, Cursor};
use std::{collections::BTreeMap, ops::Range, path::Path, sync::LazyLock};

type Entry = (String, String, String);
static CATALOG: LazyLock<BTreeMap<String, Vec<Entry>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/snippets.json")).expect("embedded snippets")
});

pub fn suggestions(ext: &str, prefix: &str) -> Vec<Entry> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let name = match ext.as_str() {
        "bat" | "cmd" => "batchfile",
        "coffee" => "coffeescript",
        "h" => "c",
        "cc" | "cxx" | "hpp" | "hxx" => "cpp",
        "cs" => "csharp",
        "fs" | "fsi" | "fsx" => "fsharp",
        "htm" => "html",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "md" | "mdx" => "markdown",
        "rs" => "rust",
        "py" | "pyw" => "python",
        other => other,
    };
    let typed = prefix.to_lowercase();
    let mut list = Vec::new();
    if let Some(items) = CATALOG.get(name) {
        for (trigger, desc, body) in items {
            let lower = trigger.to_lowercase();
            if lower.starts_with(&typed) || lower.trim_start_matches('#').starts_with(&typed) {
                list.push((trigger.clone(), desc.clone(), body.clone()));
            }
        }
    }
    list.sort_by_key(|(trigger, _, _)| (!trigger.eq_ignore_ascii_case(prefix), trigger.len()));
    list
}

type Stops = BTreeMap<u32, Vec<Range<usize>>>;
const MAX_EXPANDED: usize = 1024 * 1024;
const MAX_TOKENS: usize = 1024;

#[derive(Default)]
struct Expansion {
    text: String,
    len: usize,
    defaults: BTreeMap<u32, String>,
    stops: Stops,
    variables: BTreeMap<&'static str, String>,
    aborted: bool,
}
impl Expansion {
    fn push(&mut self, s: &str) {
        if self.aborted || self.text.len() + s.len() > MAX_EXPANDED {
            self.aborted = true;
            return;
        }
        self.text.push_str(s);
        self.len += s.chars().count();
    }

    fn parse(&mut self, raw: &str, depth: usize) {
        if depth > 16 {
            self.aborted = true;
            return;
        }
        let mut rest = raw;
        while !self.aborted && !rest.is_empty() {
            let i = rest.find(['$', '\\']).unwrap_or(rest.len());
            self.push(&rest[..i]);
            rest = &rest[i..];
            if rest.is_empty() {
                break;
            }
            if let Some(after) = rest.strip_prefix('\\') {
                if after.starts_with(['$', '}', '\\']) {
                    self.push(&after[..1]);
                    rest = &after[1..];
                } else {
                    self.push("\\");
                    rest = after;
                }
                continue;
            }

            rest = &rest[1..];
            let token = if let Some(inner) = rest.strip_prefix('{') {
                let Some(end) = closing_brace(inner) else {
                    self.push("$");
                    self.push(rest);
                    return;
                };
                rest = &inner[end + 1..];
                &inner[..end]
            } else {
                let digit = rest.as_bytes().first().is_some_and(u8::is_ascii_digit);
                let n = rest
                    .bytes()
                    .take_while(|c| {
                        if digit {
                            c.is_ascii_digit()
                        } else {
                            c.is_ascii_alphanumeric() || *c == b'_'
                        }
                    })
                    .count();
                if n == 0 {
                    self.push("$");
                    continue;
                }
                let tok = &rest[..n];
                rest = &rest[n..];
                tok
            };
            let n = token.find([':', '|', '/']).unwrap_or(token.len());
            let (name, modifier) = token.split_at(n);
            if let Ok(index) = name.parse::<u32>() {
                let start = self.len;
                let byte = self.text.len();
                if let Some(val) = self.defaults.get(&index).cloned() {
                    self.push(&val);
                } else if let Some(def) = modifier.strip_prefix(':') {
                    self.parse(def, depth + 1);
                } else if let Some(choices) =
                    modifier.strip_prefix('|').and_then(|s| s.strip_suffix('|'))
                {
                    let mut escaped = false;
                    for c in choices.chars() {
                        if !escaped && c == ',' {
                            break;
                        }
                        if !escaped && c == '\\' {
                            escaped = true;
                            continue;
                        }
                        self.push(c.encode_utf8(&mut [0; 4]));
                        escaped = false;
                    }
                }
                if !modifier.is_empty() {
                    self.defaults
                        .entry(index)
                        .or_insert_with(|| self.text[byte..].to_string());
                }
                self.stops.entry(index).or_default().push(start..self.len);
            } else {
                let value = self.variables.get(name).cloned().unwrap_or_default();
                if value.is_empty()
                    && let Some(def) = modifier.strip_prefix(':')
                {
                    self.parse(def, depth + 1);
                } else if modifier == "/^/> /gm" {
                    self.push(&format!("> {}", value.replace('\n', "\n> ")));
                } else if self.variables.contains_key(name) {
                    self.push(&value);
                } else {
                    self.push("$");
                    self.push(name);
                }
            }
        }
    }
}

fn closing_brace(s: &str) -> Option<usize> {
    let mut depth = 0;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' if depth == 0 => return Some(i),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

pub(crate) struct Placement {
    pub range: Range<usize>,
    pub shifted: usize,
    pub extra: Vec<(Range<usize>, String)>,
    pub indent: bool,
}

pub struct Session {
    stops: Vec<Vec<Range<usize>>>,
    at: usize,
    len: usize,
}
impl Session {
    #[cfg(test)]
    pub fn insert(b: &mut Buffer, raw: &str, title: &str) -> Option<Session> {
        Self::insert_inner(b, raw, title, true)
    }
    pub fn insert_exact(b: &mut Buffer, raw: &str, title: &str) -> Option<Session> {
        Self::insert_inner(b, raw, title, false)
    }
    fn insert_inner(
        b: &mut Buffer,
        raw: &str,
        title: &str,
        replace_prefix: bool,
    ) -> Option<Session> {
        let c = b.primary();
        let mut start = c.start();
        if replace_prefix && c.is_empty() {
            while start > 0 && c.start() - start < 256 {
                let ch = b.rope.char(start - 1);
                if !ch.is_alphanumeric() && !matches!(ch, '_' | '$') {
                    break;
                }
                start -= 1;
            }
            if raw.starts_with('#') && start > 0 && b.rope.char(start - 1) == '#' {
                start -= 1;
            }
        }
        Self::insert_at(
            b,
            raw,
            title,
            Placement {
                range: start..c.end(),
                shifted: start,
                extra: Vec::new(),
                indent: true,
            },
        )
    }

    pub(crate) fn preview(
        b: &Buffer,
        raw: &str,
        title: &str,
        range: Range<usize>,
    ) -> Option<String> {
        let placement = Placement {
            shifted: range.start,
            range,
            extra: Vec::new(),
            indent: false,
        };
        Self::expand(b, raw, title, &placement).map(|result| result.text)
    }

    fn expand(b: &Buffer, raw: &str, title: &str, placement: &Placement) -> Option<Expansion> {
        let c = b.primary();
        let start = placement.range.start;
        if b.read_only || start > placement.range.end || placement.range.end > b.len() {
            return None;
        }
        if raw.len() > 65536
            || raw.matches('$').count() > MAX_TOKENS
            || b.rope.slice(c.start()..c.end()).len_bytes() > MAX_EXPANDED
            || title.len() > 65536
        {
            return None;
        }
        let (row, col) = b.row_col(start);
        if b.rope.line(row).len_bytes() > MAX_EXPANDED {
            return None;
        }
        let line = b.line(row);
        let indent: String = line
            .chars()
            .take(if placement.indent { col } else { 0 })
            .take_while(|ch| matches!(ch, ' ' | '\t'))
            .collect();
        let tab = if placement.indent && b.spaces {
            " ".repeat(b.tab_size.clamp(1, 32))
        } else {
            "\t".into()
        };
        let projected = raw.len()
            + raw.matches('\n').count() * indent.len()
            + raw.matches('\t').count() * (tab.len() - 1);
        if projected > MAX_EXPANDED {
            return None;
        }
        let raw = raw
            .replace("\r\n", "\n")
            .replace('\t', &tab)
            .replace('\n', &format!("\n{indent}"));
        let path = Path::new(title);
        let mut expansion = Expansion::default();
        expansion.variables.extend([
            (
                "TM_FILENAME",
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
            (
                "TM_FILENAME_BASE",
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("TM_FILEPATH", title.to_owned()),
            (
                "TM_DIRECTORY",
                path.parent()
                    .unwrap_or(Path::new(""))
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("TM_SELECTED_TEXT", b.selected_text()),
            ("TM_CURRENT_LINE", line),
            (
                "TM_CURRENT_WORD",
                b.rope.slice(placement.range.clone()).to_string(),
            ),
            ("TM_LINE_INDEX", row.to_string()),
            ("TM_LINE_NUMBER", (row + 1).to_string()),
        ]);
        expansion.parse(&raw, 0);
        if expansion.aborted {
            return None;
        }
        Some(expansion)
    }

    pub(crate) fn insert_at(
        b: &mut Buffer,
        raw: &str,
        title: &str,
        mut placement: Placement,
    ) -> Option<Session> {
        let expansion = Self::expand(b, raw, title, &placement)?;
        let end = expansion.len;
        let mut stops = expansion.stops;
        let final_stop = stops
            .remove(&0)
            .and_then(|rs| rs.into_iter().next())
            .unwrap_or(end..end);
        let mut stops: Vec<_> = stops.into_values().collect();
        stops.push(vec![final_stop]);
        for group in &mut stops {
            for r in group.iter_mut() {
                r.start += placement.shifted;
                r.end += placement.shifted;
            }
            group.sort_by_key(|r| r.start);
            group.dedup();
            // A malformed self-referencing field can yield overlapping
            // mirrors. Reject it before creating any editor selections.
            if group.windows(2).any(|p| p[0].end > p[1].start) {
                return None;
            }
        }
        placement.extra.push((placement.range, expansion.text));
        if !b.replace_ranges(placement.extra) {
            return None;
        }
        let session = Self {
            stops,
            at: 0,
            len: b.len(),
        };
        session.focus(b);
        (session.stops.len() > 1).then_some(session)
    }

    fn focus(&self, b: &mut Buffer) {
        let stops = &self.stops[self.at];
        b.select(stops[0].start, stops[0].end);
        b.cursors.extend(stops[1..].iter().map(|r| Cursor {
            anchor: r.start,
            head: r.end,
        }));
    }

    // Mirrors are real editor selections. Rebase the remaining tab stops
    // by the character delta at each mirror before changing focus.
    pub fn advance(&mut self, b: &mut Buffer, backwards: bool) -> bool {
        let active = self.stops[self.at].clone();
        let count = active.len() as isize;
        let delta = b.len() as isize - self.len as isize;
        if active.len() != b.cursors.len() || delta % count != 0 {
            return false;
        }
        let shift = delta / count;
        for (i, (r, c)) in active.iter().zip(&b.cursors).enumerate() {
            let start = r.start.saturating_add_signed(shift * i as isize);
            let end = r.end.saturating_add_signed(shift * (i + 1) as isize);
            if c.start() < start || c.end() > end {
                return false;
            }
        }
        if shift != 0 {
            let final_group = self.stops.len() - 1;
            for (i, group) in self.stops.iter_mut().enumerate() {
                group.retain_mut(|r| {
                    let before = active.partition_point(|a| {
                        a.end < r.start || (a.end == r.start && (!a.is_empty() || i > self.at))
                    });
                    let through = active.partition_point(|a| {
                        a.end < r.end || (a.end == r.end && (!a.is_empty() || i >= self.at))
                    });
                    if let Some(a) = active.get(before)
                        && i != self.at
                        && a.start <= r.start
                        && r.end <= a.end
                        && !a.is_empty()
                    {
                        if i != final_group {
                            return false;
                        }
                        let end = a.end.saturating_add_signed(shift * (before + 1) as isize);
                        *r = end..end;
                        return true;
                    }
                    r.start = r.start.saturating_add_signed(shift * before as isize);
                    r.end = r.end.saturating_add_signed(shift * through as isize);
                    r.start <= r.end && r.end <= b.len()
                });
            }
        }
        self.len = b.len();
        if backwards {
            self.at = (0..self.at)
                .rev()
                .find(|&i| !self.stops[i].is_empty())
                .unwrap_or(self.at);
        } else {
            let Some(i) = (self.at + 1..self.stops.len()).find(|&i| !self.stops[i].is_empty())
            else {
                return false;
            };
            self.at = i;
        }
        if self.stops[self.at].is_empty()
            || self.stops[self.at]
                .windows(2)
                .any(|p| p[0].end > p[1].start)
        {
            return false;
        }
        self.focus(b);
        self.at + 1 < self.stops.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn javascript_for_loop_mirrors_survive_length_changes() {
        let mut b = Buffer::new("    for");
        b.set_cursor(b.len(), false);
        let raw = &suggestions("js", "for")[0].2;
        let mut session = Session::insert(&mut b, raw, "index.js").unwrap();
        assert_eq!(b.selected_text(), "index");
        assert_eq!(b.cursors.len(), 4);
        b.type_text("i");
        assert!(session.advance(&mut b, false));
        assert_eq!(b.selected_text(), "array");
        assert_eq!(b.cursors.len(), 2);
        b.insert("elements");
        assert!(session.advance(&mut b, true));
        assert_eq!(b.selected_text(), "i");
        assert!(session.advance(&mut b, false));
        assert_eq!(b.selected_text(), "elements");
        assert!(session.advance(&mut b, false));
        assert_eq!(b.selected_text(), "element");
        assert!(!session.advance(&mut b, false));
        assert_eq!(b.row_col(b.primary().head), (2, 8));
        assert_eq!(
            b.text(),
            "    for (let i = 0; i < elements.length; i++) {\n        const element = elements[i];\n        \n    }"
        );
    }
    #[test]
    fn empty_stops_and_variables() {
        let mut b = Buffer::new("");
        let mut s = Session::insert(&mut b, "${TM_FILENAME_BASE}($1) $2$0", "café.rs").unwrap();
        assert_eq!(b.text(), "café() ");
        b.insert("élément");
        assert!(s.advance(&mut b, false));
        assert_eq!(b.primary().head, b.len());
        b.type_text("✓");
        assert!(!s.advance(&mut b, false));
        assert_eq!(b.primary().head, b.len());
        assert_eq!(b.text(), "café(élément) ✓");
        assert!(Session::insert(&mut b, "$0", "file.rs").is_none());
    }
    #[test]
    fn selection_vars_choice_and_fallback() {
        let mut b = Buffer::new("hello");
        b.select_all();
        let raw = &suggestions("md", "bold")[0].2;
        let mut s = Session::insert(&mut b, raw, "page.md").unwrap();
        assert_eq!(b.text(), "**hello**");
        assert_eq!(b.selected_text(), "hello");
        assert!(!s.advance(&mut b, false));
        let mut b = Buffer::new("");
        Session::insert(&mut b, "${TM_SELECTED_TEXT:${1|three,four|}}: $1", "").unwrap();
        assert_eq!(b.text(), "three: three");
        assert_eq!(b.cursors.len(), 2);
    }
    #[test]
    fn limits_expansion_without_editing() {
        let mut b = Buffer::new("source");
        b.select_all();
        let mut raw = String::from("${1:word}");
        for i in 2..40 {
            raw.push_str(&format!("${{{}:{}}}", i, format!("${}", i - 1).repeat(2)));
        }
        assert!(Session::insert(&mut b, &raw, "foo").is_none());
        assert!(Session::insert(&mut b, "${1:word ${1:again}}", "foo").is_none());
        assert_eq!(b.text(), "source");
        assert_eq!(b.revision, 0);
    }

    #[test]
    fn every_shipped_snippet_expands_and_finishes() {
        assert_eq!(CATALOG.values().map(Vec::len).sum::<usize>(), 214);
        for entries in CATALOG.values() {
            for (_, _, raw) in entries {
                let mut b = Buffer::new("");
                if let Some(mut s) = Session::insert(&mut b, raw, "demo.rs") {
                    let mut tabs = 0;
                    while s.advance(&mut b, false) {
                        tabs += 1;
                        assert!(tabs < 50);
                    }
                }
                assert!(b.primary().end() <= b.len());
                assert!(
                    !b.text().contains("${") || raw.contains(r"\${"),
                    "snippet {raw} expanded to {}",
                    b.text()
                );
            }
        }
    }
}
