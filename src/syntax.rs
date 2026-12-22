//! Let the GPU thread display new text immediately. Parse a rope snapshot on demand.
use crate::theme::{self, Compiled};
use eframe::egui::{Color32, Context};
use regex::Regex;
use ropey::Rope;
use std::{
    ops::Range,
    sync::{
        Arc, LazyLock,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};
use syntect::{
    highlighting::{HighlightIterator, HighlightState, Highlighter},
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
};

static SYNTAX: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
pub type Spans = Vec<(usize, Color32)>; // UTF-8 byte end, color
type ColoredLine<'a> = (&'a str, &'a [(usize, Color32)]);
#[derive(Clone, Default, PartialEq)]
pub struct LineStyles {
    pub spans: Spans,
    pub fonts: Vec<(Range<usize>, syntect::highlighting::FontStyle)>,
}
struct Job {
    semantic: Option<Arc<crate::semantic::Layer>>,
    ctx: Context,
    theme: Arc<Compiled>,
    rev: u64,
    rope: Rope,
    ext: String,
    rows: Range<usize>,
    // Sorted logical row indices when collapsed text creates gaps.
    index: Vec<usize>,
}
struct ResultSet {
    #[cfg(feature = "visual-tests")]
    semantic: bool,
    theme_id: u64,
    rev: u64,
    first: usize,
    lines: Vec<(String, LineStyles)>,
    pairs: Vec<(usize, usize)>,
    index: Vec<usize>,
}
impl ResultSet {
    fn line(&self, row: usize) -> Option<&(String, LineStyles)> {
        let i = if self.index.is_empty() {
            row.checked_sub(self.first)?
        } else {
            self.index.binary_search(&row).ok()?
        };
        self.lines.get(i)
    }
}
/// Projected row window, including pinned headers outside the scroll range.
pub(crate) struct Viewport<'a> {
    pub rows: Range<usize>,
    pub total: usize,
    pub generation: u64,
    pub pinned: &'a [usize],
}
struct Requested {
    revision: u64,
    rows: Range<usize>,
    generation: u64,
    pinned: Vec<usize>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Block,
    Class,
    Object,
    Parameters,
    Bindings,
    Imports,
    Expression,
}
#[derive(Default)]
struct Delimiters {
    open: Vec<(char, usize, Group)>,
    pairs: Vec<(usize, usize)>,
}

// The default syntect grammar recognizes JavaScript. Supplement it with
// TypeScript declaration and type contexts, using the active theme's scopes.
// Positions in each span are UTF-8 bytes. Pairs use rope character offsets.
impl Delimiters {
    fn paint(
        &mut self,
        s: &str,
        line_start: usize,
        style: &[Color32],
        opaque: &[bool],
        ext: &str,
        theme: &Compiled,
    ) -> Spans {
        use Group::*;
        let js = matches!(ext, "ts" | "js" | "mts" | "cts" | "mjs" | "cjs");
        let code = &theme.code;
        let base = theme.colors.editor_fg;
        let mut spans: Spans = Vec::new();
        let mut chars = s.char_indices().peekable();
        let mut pos = line_start;
        let (mut previous, mut before) = ("", "");
        let mut object_key = false;
        let mut class = false;
        let mut importing = false;
        while let Some((i, ch)) = chars.next() {
            let mut end = i + ch.len_utf8();
            let fg = style[i];
            let context = self.open.last().map(|&(_, _, g)| g);
            let mut key = false;
            let col = if opaque[i] {
                fg
            } else if ch.is_whitespace() {
                spans.last().map_or(fg, |(_, c)| *c)
            } else if matches!(ch, '(' | '[' | '{') {
                let depth = self.open.len();
                let group = match ch {
                    '(' if before == "function"
                        || previous == "constructor"
                        || context == Some(Class)
                        || s[end..]
                            .split_once(')')
                            .is_some_and(|(_, tail)| tail.trim_start().starts_with("=>")) =>
                    {
                        Parameters
                    }
                    '{' if class => {
                        class = false;
                        Class
                    }
                    '{' if importing => Imports,
                    '{' | '[' if matches!(previous, "let" | "const" | "var") => Bindings,
                    '{' if matches!(previous, "return" | "=" | "(" | "[" | "," | ":") => Object,
                    '{' => Block,
                    _ => Expression,
                };
                self.open.push((ch, pos, group));
                code.brackets[depth % code.brackets.len()]
            } else if matches!(ch, ')' | ']' | '}') {
                if let Some(&(open, at, _)) = self.open.last()
                    && matches!((open, ch), ('(', ')') | ('[', ']') | ('{', '}'))
                {
                    self.open.pop();
                    self.pairs.push((at, pos));
                }
                code.brackets[self.open.len() % code.brackets.len()]
            } else if is_id(ch) {
                while let Some(&(j, c)) = chars.peek() {
                    if !is_id(c) || opaque[j] {
                        break;
                    }
                    end = j + c.len_utf8();
                    chars.next();
                }
                let word = &s[i..end];
                let tail = s[end..].trim_start();
                if js {
                    match word {
                        _ if ch.is_numeric() => code.number,
                        _ if previous == "." => {
                            if tail.starts_with('(') {
                                code.method
                            } else {
                                code.variable
                            }
                        }
                        "import" | "export" => {
                            importing = word == "import";
                            code.flow
                        }
                        "break" | "continue" | "return" | "for" | "while" | "do" | "if"
                        | "else" | "in" | "await" | "yield" | "throw" | "case" | "catch"
                        | "try" | "finally" | "switch" | "from" | "of" | "default" => code.flow,
                        "interface" | "class" => {
                            class = true;
                            code.keyword
                        }
                        "function" | "constructor" | "const" | "let" | "var" | "enum" | "type"
                        | "namespace" | "get" | "set" => code.keyword,
                        "public" | "private" | "protected" | "static" | "readonly" | "abstract"
                        | "async" | "declare" | "override" | "extends" | "implements" | "new"
                        | "as" => code.modifier,
                        "this" | "super" => code.this,
                        "true" | "false" | "null" | "undefined" => code.literal,
                        "string" | "boolean" | "number" | "any" | "unknown" | "never" | "void"
                        | "object" | "symbol" | "bigint" => code.type_name,
                        _ if context == Some(Imports) => code.variable,
                        _ if previous == "const" || context == Some(Bindings) => code.constant,
                        _ if matches!(
                            previous,
                            "class"
                                | "interface"
                                | "enum"
                                | "type"
                                | "as"
                                | "new"
                                | "extends"
                                | "implements"
                        ) || (previous == ":" && context != Some(Object)) =>
                        {
                            code.type_name
                        }
                        _ if tail.starts_with('(') || before == "function" && previous == "*" => {
                            code.method
                        }
                        _ if context == Some(Parameters) || tail.starts_with("=>") => {
                            code.parameter
                        }
                        _ if context == Some(Class) && tail.starts_with([':', '=', ';', '?']) => {
                            code.parameter
                        }
                        _ if context == Some(Object) && tail.starts_with(':') => {
                            key = true;
                            code.property
                        }
                        _ => code.variable,
                    }
                } else if ext == "rs" && fg == base {
                    match word {
                        "break" | "continue" | "return" | "match" | "for" | "while" | "loop"
                        | "if" | "else" | "in" | "await" => code.flow,
                        "let" | "fn" | "struct" | "impl" | "enum" | "mut" | "mod" | "pub"
                        | "use" | "self" | "Self" | "false" | "true" => code.keyword,
                        _ if ch.is_numeric() => fg,
                        _ if ch.is_uppercase() => code.type_name,
                        _ if tail.starts_with(['(', '!']) => code.method,
                        _ => code.variable,
                    }
                } else {
                    fg
                }
            } else if js {
                match ch {
                    '=' if s[end..].starts_with('>') => {
                        chars.next();
                        end += 1;
                        code.keyword
                    }
                    ':' if object_key => code.property,
                    ':' | '=' | '+' | '-' | '*' | '/' | '%' | '!' | '<' | '>' | '&' | '|' | '?'
                    | '^' | '~' => code.operator,
                    _ if matches!(
                        context,
                        Some(Block | Object | Bindings | Imports | Expression)
                    ) =>
                    {
                        code.variable
                    }
                    _ => base,
                }
            } else {
                fg
            };
            if !ch.is_whitespace() && !opaque[i] {
                before = previous;
                previous = &s[i..end];
                object_key = key;
            }
            if let Some(last) = spans.last_mut()
                && last.1 == col
            {
                last.0 = end;
            } else {
                spans.push((end, col));
            }
            pos += s[i..end].chars().count();
        }
        spans
    }
}

fn protected(stack: &ScopeStack) -> bool {
    static TOKENS: LazyLock<[Scope; 4]> = LazyLock::new(|| {
        [
            "comment",
            "string",
            "constant.character.escape",
            "meta.interpolation",
        ]
        .map(|s| Scope::new(s).unwrap())
    });
    for &scope in stack.as_slice().iter().rev() {
        if TOKENS[3].is_prefix_of(scope) {
            return false;
        }
        if TOKENS[..3].iter().any(|s| s.is_prefix_of(scope)) {
            return true;
        }
    }
    false
}

/// Reuse the editor's syntax and role coloring in hover declarations.
/// Bounded to short labels. The widget caches the result per theme.
pub(crate) fn inline(ctx: &Context, text: &str, ext: &str) -> Vec<LineStyles> {
    if text.len() > 4096 || text.lines().count() > 16 {
        return Vec::new();
    }
    let rope = Rope::from_str(text);
    let rows = 0..rope.len_lines();
    let job = Job {
        semantic: None,
        ctx: ctx.clone(),
        theme: theme::current(),
        rev: 0,
        rope,
        ext: ext.to_owned(),
        rows,
        index: vec![],
    };
    highlight(&job)
        .lines
        .into_iter()
        .map(|(_, styles)| styles)
        .collect()
}

fn highlight(job: &Job) -> ResultSet {
    let ext = match job.ext.as_str() {
        "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => "js",
        "luau" => "lua",
        "jsonc" => "json",
        "toml" => "ini",
        s => s,
    };
    let syntax = SYNTAX
        .find_syntax_by_extension(ext)
        .unwrap_or_else(|| SYNTAX.find_syntax_plain_text());
    let hl = Highlighter::new(&job.theme.syntax);
    let mut state = HighlightState::new(&hl, ScopeStack::new());
    let mut parser = ParseState::new(syntax);
    let mut lines = Vec::new();
    let mut brackets = Delimiters::default();
    let mut mask = Vec::new();
    let mut style = Vec::new();
    let dense = job.index.is_empty();
    let range = if dense {
        job.rows.start.saturating_sub(40)..job.rows.end
    } else {
        0..job.index.len()
    };
    for slot in range {
        let row = if dense { slot } else { job.index[slot] };
        let slice = job.rope.line(row);
        let mut s = if slice.len_bytes() <= 4096 {
            slice.to_string()
        } else {
            String::new()
        };
        let mut line_styles = LineStyles::default();
        if let Ok(ops) = parser.parse_line(&s, &SYNTAX) {
            // Derive protected ranges from actual grammar scopes. A string and
            // an identifier can legitimately share one theme color.
            mask.clear();
            let mut path = state.path.clone();
            for (end, op) in &ops {
                if *end > mask.len() {
                    mask.resize(*end, protected(&path));
                }
                let _ = path.apply(op);
            }
            mask.resize(s.len(), protected(&path));
            style.clear();
            for (fmt, part) in HighlightIterator::new(&mut state, &ops, &s, &hl) {
                let c = fmt.foreground;
                let col = if c.a == 255 {
                    Color32::from_rgb(c.r, c.g, c.b)
                } else {
                    job.theme
                        .colors
                        .bg
                        .blend(Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a))
                };
                if !fmt.font_style.is_empty() {
                    let end = style.len() + part.len();
                    if let Some((range, previous)) = line_styles.fonts.last_mut()
                        && range.end == style.len()
                        && *previous == fmt.font_style
                    {
                        range.end = end;
                    } else {
                        line_styles.fonts.push((style.len()..end, fmt.font_style));
                    }
                }
                style.resize(style.len() + part.len(), col);
            }
            style.resize(s.len(), job.theme.colors.editor_fg);
            line_styles.spans = brackets.paint(
                &s,
                job.rope.line_to_char(row),
                &style,
                &mask,
                &job.ext,
                &job.theme,
            );
            if let Some(layer) = &job.semantic {
                layer.paint(row, &s, job.rev, &mut line_styles, &job.theme);
            }
        }
        if s.ends_with('\n') {
            s.pop();
        }
        if !dense || row >= job.rows.start {
            lines.push((s, line_styles));
        }
    }
    ResultSet {
        #[cfg(feature = "visual-tests")]
        semantic: job
            .semantic
            .as_ref()
            .is_some_and(|layer| layer.semantic_count() > 0),
        theme_id: job.theme.id,
        rev: job.rev,
        first: job.rows.start,
        lines,
        pairs: brackets.pairs,
        index: job.index.clone(),
    }
}
#[derive(Default)]
pub struct Syntax {
    semantic: Option<Arc<crate::semantic::Layer>>,
    extension: String,
    generation: u64,
    theme_id: u64,
    tx: Option<Sender<Job>>,
    rx: Option<Receiver<ResultSet>>,
    requested: Option<Requested>,
    cache: Option<ResultSet>,
}
impl Syntax {
    #[cfg(feature = "visual-tests")]
    pub(crate) fn semantic_ready(&self, revision: u64) -> bool {
        self.current(revision).is_some_and(|r| r.semantic)
    }
    #[cfg(test)]
    pub(crate) fn semantic_count(&self) -> usize {
        self.semantic
            .as_ref()
            .map_or(0, |layer| layer.semantic_count())
    }
    pub(crate) fn set_semantic(&mut self, layer: Option<crate::semantic::Layer>) {
        if layer.is_some() || self.semantic.is_some() {
            self.semantic = layer.map(Arc::new);
            self.requested = None;
        }
    }
    pub fn update(&mut self, ctx: &Context, rope: &Rope, rev: u64, ext: &str, rows: Range<usize>) {
        self.update_viewport(
            ctx,
            rope,
            rev,
            ext,
            Viewport {
                rows,
                total: rope.len_lines(),
                generation: 0,
                pinned: &[],
            },
            |row| row,
        );
    }
    pub(crate) fn update_viewport(
        &mut self,
        ctx: &Context,
        rope: &Rope,
        rev: u64,
        ext: &str,
        view: Viewport<'_>,
        logical: impl Fn(usize) -> usize,
    ) {
        let theme_id = theme::current_id();
        if self.extension != ext {
            self.suspend();
            self.cache = None;
            ext.clone_into(&mut self.extension);
        }
        if self.theme_id != theme_id {
            self.theme_id = theme_id;
            self.cache = None;
            self.requested = None;
        }
        if ext.is_empty() || ext == "txt" || ext == "diff" {
            return;
        }
        if let Some(rx) = &self.rx {
            for done in rx.try_iter() {
                if done.rev <= rev && done.theme_id == theme_id {
                    self.generation = self.generation.wrapping_add(1);
                    self.cache = Some(done)
                }
            }
        }
        if let Some(old) = &self.requested
            && old.revision == rev
            && old.generation == view.generation
            && old.pinned == view.pinned
            && old.rows.start <= view.rows.start
            && old.rows.end >= view.rows.end
        {
            return;
        }
        let rows = view.rows.start.saturating_sub(15)..(view.rows.end + 20).min(view.total);
        let mut index = Vec::new();
        if view.generation != 0 || !view.pinned.is_empty() {
            // Never parse a collapsed million-line region just to reach
            // the next visible row. Context above the viewport is bounded.
            index.extend((rows.start.saturating_sub(40)..rows.end).map(logical));
            if let Some(first) = index.first().copied() {
                let extra: Vec<_> = view.pinned.iter().copied().filter(|n| *n < first).collect();
                if !extra.is_empty() {
                    index.splice(..0, extra);
                }
            }
        }
        self.requested = Some(Requested {
            revision: rev,
            rows: rows.clone(),
            generation: view.generation,
            pinned: view.pinned.to_vec(),
        });
        let job = Job {
            semantic: self.semantic.clone(),
            ctx: ctx.clone(),
            theme: theme::current(),
            rope: rope.clone(),
            rev,
            ext: ext.to_owned(),
            rows,
            index,
        };
        if self.tx.is_none() {
            let (send, recv) = mpsc::channel::<Job>();
            let (out, rx) = mpsc::channel();
            self.tx = Some(send);
            self.rx = Some(rx);
            thread::spawn(move || {
                while let Ok(mut job) = recv.recv() {
                    for last in recv.try_iter() {
                        job = last;
                    }
                    if out.send(highlight(&job)).is_err() {
                        break;
                    }
                    job.ctx.request_repaint();
                }
            });
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }
    pub fn spans(&self, row: usize, text: &str) -> &[(usize, Color32)] {
        &self.styles(row, text).spans
    }
    pub fn styles(&self, row: usize, text: &str) -> &LineStyles {
        static EMPTY: LineStyles = LineStyles {
            spans: Vec::new(),
            fonts: Vec::new(),
        };
        if let Some(cache) = &self.cache
            && cache.theme_id == theme::current_id()
            && let Some((s, styles)) = cache.line(row)
            && s == text
        {
            return styles;
        }
        &EMPTY
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    fn current(&self, revision: u64) -> Option<&ResultSet> {
        self.cache
            .as_ref()
            .filter(|c| c.theme_id == theme::current_id() && c.rev == revision)
    }
    pub(crate) fn colored_rows(&self, rev: u64) -> impl Iterator<Item = usize> + '_ {
        self.current(rev).into_iter().flat_map(|result| {
            (0..result.lines.len())
                .map(move |i| result.index.get(i).copied().unwrap_or(result.first + i))
        })
    }
    pub fn cached_line(&self, n: usize, rev: u64) -> Option<ColoredLine<'_>> {
        let cache = self.current(rev)?;
        let (text, styles) = cache.line(n)?;
        Some((text, &styles.spans))
    }
    pub fn enclosing(&self, head: usize, rev: u64) -> Option<(usize, usize)> {
        self.current(rev)?
            .pairs
            .iter()
            .copied()
            .filter(|&(a, b)| a <= head && head <= b + 1)
            .min_by_key(|&(a, b)| (a != head && b != head, b - a))
    }
    pub fn suspend(&mut self) {
        self.semantic = None;
        self.tx = None;
        self.rx = None;
        self.requested = None;
    }
}

static DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"^\s*(?:(?:pub(?:\(.*?\))?|export|public|private|internal|static|abstract|async|unsafe|const|default|final|protected|open|override)\s+)*(fn|def|function|struct|class|type|interface|enum|trait|impl|mod|namespace|func|let|var|const|#{1,6})\s+([\w.$:<>\-]+)"#
).unwrap()
});
pub fn symbols(rope: &Rope) -> Vec<(usize, String, String)> {
    rope.lines()
        .enumerate()
        .take(50000)
        .filter_map(|(i, line)| {
            if line.len_bytes() > 1500 {
                return None;
            }
            let text = line.to_string();
            let m = DECL.captures(&text)?;
            Some((i, m[1].to_owned(), m[2].to_owned()))
        })
        .take(3000)
        .collect()
}
pub fn prefix(rope: &Rope, head: usize) -> String {
    let mut start = head;
    while start > 0 && head - start < 80 && is_id(rope.char(start - 1)) {
        start -= 1
    }
    rope.slice(start..head).to_string()
}
fn is_id(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}
pub fn completions(rope: &Rope, head: usize, prefix: &str) -> Vec<String> {
    let s = rope
        .slice(head.saturating_sub(16384)..(head + 16384).min(rope.len_chars()))
        .to_string();
    let mut results: Vec<_> = s
        .split(|c| !is_id(c))
        .filter(|s| {
            s.starts_with(prefix)
                && s.len() > prefix.len()
                && s.len() < 100
                && !s.starts_with(char::is_numeric)
        })
        .collect();
    results.sort_unstable();
    results.dedup();
    results.into_iter().take(32).map(str::to_owned).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn theme() {
        let rope = Rope::from_str("fn main() {\n    // hello\n}\n");
        assert_eq!(symbols(&rope)[0].2, "main");
        let s = highlight(&Job {
            semantic: None,
            ctx: Context::default(),
            theme: theme::default_theme().clone(),
            rev: 0,
            rope,
            ext: "rs".into(),
            rows: 0..3,
            index: vec![],
        });
        assert!(s.lines[0].1.spans.len() > 1);
        assert!(
            s.lines[1]
                .1
                .spans
                .iter()
                .any(|(_, c)| *c == Color32::from_rgb(139, 148, 158))
        );
    }

    #[test]
    fn typescript_roles_and_nested_pairs_are_independent_of_delimiters_in_strings() {
        let source = "export function jump(steps: number) {\n    const count = 3;\n    return scale(\"[)]\", (steps + count)); // {\n}\n";
        let job = Job {
            semantic: None,
            ctx: Context::default(),
            theme: theme::default_theme().clone(),
            rev: 11,
            rope: Rope::from_str(source),
            ext: "ts".into(),
            rows: 0..4,
            index: vec![],
        };
        let result = highlight(&job);
        let at = |line: usize, needle: &str| {
            let (s, styles) = &result.lines[line];
            let i = s.find(needle).unwrap();
            styles.spans.iter().find(|(end, _)| *end > i).unwrap().1
        };
        let code = &job.theme.code;
        assert_eq!(at(0, "export"), code.flow);
        assert_eq!(at(0, "function"), code.keyword);
        assert_eq!(at(0, "jump"), code.method);
        assert_eq!(at(0, "steps"), code.parameter);
        assert_eq!(at(0, "number"), code.type_name);
        assert_eq!(at(1, "count"), code.constant);
        assert_eq!(at(1, "3"), code.number);
        assert_eq!(at(2, "[)]"), code.string);
        assert_eq!(at(2, "//"), code.comment);
        assert_eq!(result.pairs.len(), 4);
        let syntax = Syntax {
            cache: Some(result),
            ..Default::default()
        };
        let head = source.find('+').unwrap();
        let (a, b) = syntax.enclosing(head, 11).unwrap();
        assert_eq!(&source[a..=b], "(steps + count)");
        assert!(syntax.enclosing(head, 12).is_none());
    }

    #[test]
    fn sparse_highlighting_skips_large_collapsed_ranges_and_keeps_sticky_headers() {
        let ctx = Context::default();
        let rope = Rope::from_str(&format!(
            "fn outer() {{\n{}}}\n",
            "    call();\n".repeat(50_000)
        ));
        let (tx, worker) = mpsc::channel();
        let mut syntax = Syntax {
            extension: "rs".into(),
            tx: Some(tx),
            ..Default::default()
        };
        let view = Viewport {
            rows: 100..115,
            total: 200,
            generation: 2,
            pinned: &[0, 3],
        };
        syntax.update_viewport(&ctx, &rope, 4, "rs", view, |r| {
            if r < 105 { r } else { r + 49_800 }
        });
        let job = worker.try_recv().unwrap();
        assert_eq!(job.index.len(), 92);
        assert!(job.index.windows(2).all(|pair| pair[0] < pair[1]));
        let result = highlight(&job);
        assert_eq!(result.line(0).unwrap().0, "fn outer() {");
        assert!(result.line(3).is_some());
        assert!(result.line(104).is_some());
        assert!(result.line(105).is_none());
        assert!(result.line(25_000).is_none());
        assert_eq!(result.line(49_905).unwrap().0, "    call();");
    }

    #[test]
    fn syntax_ignores_old_theme_jobs_and_resets_after_a_language_change() {
        let ctx = Context::default();
        let rope = Rope::from_str("const π = 3;");
        let job = Job {
            semantic: None,
            ctx: ctx.clone(),
            theme: theme::current(),
            rev: 1,
            rope: rope.clone(),
            ext: "ts".into(),
            rows: 0..1,
            index: vec![],
        };
        let mut stale = highlight(&job);
        stale.theme_id = 0;
        let (sender, rx) = mpsc::channel();
        let (tx, worker) = mpsc::channel();
        sender.send(stale).ok().unwrap();
        let mut syntax = Syntax {
            extension: "ts".into(),
            rx: Some(rx),
            tx: Some(tx),
            ..Default::default()
        };
        syntax.update(&ctx, &rope, 1, "ts", 0..1);
        assert!(syntax.cache.is_none());
        let current = worker.try_recv().unwrap();
        assert_eq!(current.theme.id, theme::current_id());
        sender.send(highlight(&current)).ok().unwrap();
        syntax.update(&ctx, &rope, 1, "ts", 0..1);
        assert!(!syntax.spans(0, "const π = 3;").is_empty());
        syntax.update(&ctx, &rope, 1, "txt", 0..1);
        assert!(syntax.spans(0, "const π = 3;").is_empty());
    }
}
