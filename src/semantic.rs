//! Semantic classifications from TypeScript, LSP and extension providers.
//! Providers return UTF-16 offsets. Conversion and painting run on the
//! existing syntax worker. Edits invalidate pending replies immediately.
use crate::{App, syntax::LineStyles, theme};
use eframe::egui::{Color32, Context};
use ropey::Rope;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use syntect::highlighting::FontStyle;

const MAX_UNITS: usize = 100_000;
const MAX_TOKENS: usize = 50_000;
// The first twelve types and six modifiers share tsserver's 2020 encoding.
const KINDS: &[&str] = &[
    "class",
    "enum",
    "interface",
    "namespace",
    "typeParameter",
    "type",
    "parameter",
    "variable",
    "enumMember",
    "property",
    "function",
    "method",
    "struct",
    "event",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "regexp",
    "operator",
    "decorator",
    "label",
    "lifetime",
    "builtinType",
    "typeAlias",
    "trait",
    "union",
    "unresolvedReference",
    "derive",
    "deriveHelper",
    "attribute",
    "const",
    "selfKeyword",
    "selfTypeKeyword",
    "toolModule",
];
const MODIFIERS: &[&str] = &[
    "declaration",
    "static",
    "async",
    "readonly",
    "defaultLibrary",
    "local",
    "definition",
    "deprecated",
    "abstract",
    "modification",
    "documentation",
    "mutable",
    "unsafe",
    "public",
    "attribute",
    "constant",
    "injected",
    "library",
    "trait",
    "reference",
    "controlFlow",
    "consuming",
    "callable",
    "crateRoot",
    "intraDocLink",
    "associated",
    "generic",
    "macro",
    "procMacro",
];
fn kind(name: &str) -> Option<u8> {
    let name = if name == "member" { "method" } else { name };
    KINDS.iter().position(|k| *k == name).map(|k| k as u8)
}
fn modifier(name: &str) -> Option<u32> {
    MODIFIERS.iter().position(|k| *k == name).map(|k| 1u32 << k)
}

pub(crate) fn capabilities() -> Value {
    json!({
        "requests":{"full":true,"range":true},
        "tokenTypes":KINDS,"tokenModifiers":MODIFIERS,
        "formats":["relative"],"overlappingTokenSupport":false,
        "multilineTokenSupport":false,"augmentsSyntaxTokens":true,
        "dynamicRegistration":false,"serverCancelSupport":false
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Legend {
    kinds: Vec<Option<u8>>,
    modifiers: Vec<u32>,
    full: bool,
    range: bool,
}
impl Legend {
    fn parse(value: &Value) -> Option<Self> {
        let kinds = value["tokenTypes"].as_array()?;
        let modifiers = value["tokenModifiers"].as_array()?;
        if kinds.len() > 256 || modifiers.len() > 32 {
            return None;
        }
        Some(Self {
            kinds: kinds.iter().map(|k| k.as_str().and_then(kind)).collect(),
            modifiers: modifiers
                .iter()
                .map(|m| m.as_str().and_then(modifier).unwrap_or(0))
                .collect(),
            full: true,
            range: true,
        })
    }
    pub(crate) fn server(cap: &Value) -> Option<Self> {
        let mut legend = Self::parse(&cap["legend"])?;
        legend.full = cap["full"] == true || cap["full"].is_object();
        legend.range = cap["range"] == true || cap["range"].is_object();
        (legend.full || legend.range).then_some(legend)
    }
    pub(crate) fn query(&self, uri: &str, request: Request) -> Option<(&'static str, Value)> {
        let text = json!({"uri":uri});
        if request.full && self.full {
            Some((
                "textDocument/semanticTokens/full",
                json!({"textDocument":text}),
            ))
        } else if self.range {
            Some((
                "textDocument/semanticTokens/range",
                json!({
                    "textDocument":text,
                    "range":{"start":{"line":request.first,"character":0},
                        "end":{"line":request.last,"character":request.column}}
                }),
            ))
        } else {
            None
        }
    }
    fn flags(&self, mut mask: u32) -> u32 {
        let mut result = 0;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            result |= self.modifiers.get(bit).copied().unwrap_or(0);
            mask &= mask - 1;
        }
        result
    }
}

#[derive(Debug)]
pub(crate) struct Data {
    // None selects the TypeScript absolute UTF-16 triple format.
    legend: Option<Legend>,
    words: Vec<u32>,
}
impl Data {
    fn bounded(words: &Value, stride: usize) -> Option<Vec<u32>> {
        let raw = words.as_array()?;
        if raw.len() > MAX_TOKENS * stride || !raw.len().is_multiple_of(stride) {
            return None;
        }
        raw.iter()
            .map(|v| u32::try_from(v.as_u64()?).ok())
            .collect()
    }
    pub(crate) fn typescript(body: &Value) -> Option<Self> {
        Some(Self {
            legend: None,
            words: Self::bounded(&body["spans"], 3)?,
        })
    }
    pub(crate) fn lsp(legend: &Legend, result: &Value) -> Option<Self> {
        Some(Self {
            legend: Some(legend.clone()),
            words: Self::bounded(&result["data"], 5)?,
        })
    }
    pub(crate) fn extension(result: &Value) -> Option<Self> {
        Self::lsp(&Legend::parse(&result["legend"])?, result)
    }
    fn decode(&self, text: &Rope) -> Option<Vec<Token>> {
        let mut tokens =
            Vec::with_capacity(self.words.len() / if self.legend.is_some() { 5 } else { 3 });
        let mut previous = 0;
        let mut add = |start: usize, len: u32, kind: Option<u8>, mods: u32| {
            let end = start.checked_add(len as usize)?;
            if start < previous || start == end || end > text.len_utf16_cu() {
                return None;
            }
            previous = end;
            let (a, b) = (text.utf16_cu_to_char(start), text.utf16_cu_to_char(end));
            if text.char_to_utf16_cu(a) != start || text.char_to_utf16_cu(b) != end {
                return None;
            }
            let row = text.char_to_line(a);
            if row != text.char_to_line(b) {
                return None;
            }
            let base = text.line_to_byte(row);
            if let Some(kind) = kind {
                tokens.push(Token {
                    row: row as u32,
                    start: (text.char_to_byte(a) - base) as u32,
                    end: (text.char_to_byte(b) - base) as u32,
                    kind,
                    mods,
                });
            }
            Some(())
        };
        if let Some(legend) = &self.legend {
            let mut row = 0usize;
            let mut col = 0usize;
            for &[dy, dx, len, k, m] in self.words.as_chunks::<5>().0 {
                if dy != 0 {
                    col = 0;
                    row = row.checked_add(dy as usize)?;
                }
                col = col.checked_add(dx as usize)?;
                let begin = text.try_line_to_char(row).ok()?;
                let start = text.char_to_utf16_cu(begin).checked_add(col)?;
                if start > text.len_utf16_cu()
                    || text.char_to_line(text.utf16_cu_to_char(start)) != row
                {
                    return None;
                }
                add(start, len, *legend.kinds.get(k as usize)?, legend.flags(m))?;
            }
        } else {
            for &[start, len, classification] in self.words.as_chunks::<3>().0 {
                let t = classification >> 8;
                if !(1..=12).contains(&t) {
                    continue;
                }
                add(
                    start as usize,
                    len,
                    Some((t - 1) as u8),
                    classification & 0x3f,
                )?;
            }
        }
        Some(tokens)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub ticket: u64,
    pub revision: u64,
    pub start: usize,
    pub end: usize,
    pub full: bool,
    first: usize,
    last: usize,
    column: usize,
}
impl Request {
    fn for_view(rope: &Rope, revision: u64, rows: Range<usize>) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let full = rope.len_utf16_cu() <= MAX_UNITS;
        let n = rope.len_lines();
        let mut first = if full {
            0
        } else {
            rows.start.saturating_sub(40).min(n - 1)
        };
        let mut last = if full {
            n - 1
        } else {
            rows.end.saturating_add(60).min(n - 1)
        };
        let mut start = rope.char_to_utf16_cu(rope.line_to_char(first));
        let mut end = rope.char_to_utf16_cu(rope.line_to_char(last + 1));
        if end.saturating_sub(start) > MAX_UNITS {
            first = rows.start.min(n - 1);
            last = rows.end.saturating_sub(1).min(n - 1);
            start = rope.char_to_utf16_cu(rope.line_to_char(first));
            end = rope.char_to_utf16_cu(rope.line_to_char(last + 1));
        }
        if end <= start || end - start > MAX_UNITS {
            return None;
        }
        let column =
            end - rope.char_to_utf16_cu(rope.line_to_char(last)) - usize::from(last + 1 < n);
        Some(Self {
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            revision,
            start,
            end,
            full,
            first,
            last,
            column,
        })
    }
    pub(crate) fn extension_event(self) -> Value {
        let mut event = json!({"op":"semanticTokens","ticket":self.ticket});
        if !self.full {
            event["start"] = json!(self.start);
            event["end"] = json!(self.end);
        }
        event
    }
}

#[derive(Debug)]
struct Token {
    row: u32,
    start: u32,
    end: u32,
    kind: u8,
    mods: u32,
}

pub(crate) struct Layer {
    source: Rope,
    language: String,
    revision: u64,
    data: Data,
    parsed: OnceLock<Vec<Token>>,
}
impl Layer {
    #[cfg(any(test, feature = "visual-tests"))]
    pub(crate) fn semantic_count(&self) -> usize {
        self.parsed.get().map_or(0, Vec::len)
    }
    fn tokens(&self) -> &[Token] {
        self.parsed
            .get_or_init(|| self.data.decode(&self.source).unwrap_or_default())
    }
    pub(crate) fn paint(
        &self,
        row: usize,
        text: &str,
        rev: u64,
        styles: &mut LineStyles,
        theme: &theme::Compiled,
    ) {
        let Some(rules) = &theme.semantic else { return };
        if text.is_empty() {
            return;
        }
        let all = self.tokens();
        let first = all.partition_point(|t| (t.row as usize) < row);
        if all.get(first).is_none_or(|t| t.row as usize != row) {
            return;
        }
        if rev != self.revision && !self.source.get_line(row).is_some_and(|s| s == text) {
            return;
        }
        let mut spans = Vec::with_capacity(styles.spans.len());
        let mut fonts = None;
        let mut old = styles.spans.iter().copied().peekable();
        let mut through = 0;
        let push = |spans: &mut Vec<(usize, Color32)>, end, color| {
            if let Some(last) = spans.last_mut()
                && last.1 == color
            {
                last.0 = end;
            } else {
                spans.push((end, color));
            }
        };
        for token in all[first..].iter().take_while(|t| t.row as usize == row) {
            let range = token.start as usize..token.end as usize;
            let patch = rules.resolve(token, &self.language);
            if !patch.set.is_empty() || !patch.clear.is_empty() {
                let flags = fonts.get_or_insert_with(|| {
                    let mut flags = vec![FontStyle::empty(); text.len()];
                    for (r, style) in &styles.fonts {
                        if let Some(run) = flags.get_mut(r.clone()) {
                            run.fill(*style);
                        }
                    }
                    flags
                });
                for flag in &mut flags[range.clone()] {
                    *flag = (*flag & !patch.clear) | patch.set;
                }
            }
            let Some(color) = patch.color else { continue };
            while let Some(&(end, c)) = old.peek() {
                if through < range.start && end > through {
                    push(&mut spans, end.min(range.start), c);
                }
                through = through.max(end.min(range.start));
                if end > range.end {
                    break;
                }
                old.next();
            }
            through = range.end;
            push(&mut spans, through, color);
        }
        for (end, c) in old {
            if end > through {
                push(&mut spans, end, c);
            }
        }
        styles.spans = spans;
        if let Some(flags) = fonts {
            styles.fonts.clear();
            let mut start = 0;
            for run in flags.chunk_by(|a, b| a == b) {
                let end = start + run.len();
                if !run[0].is_empty() {
                    styles.fonts.push((start..end, run[0]));
                }
                start = end;
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Patch {
    pub color: Option<Color32>,
    set: FontStyle,
    clear: FontStyle,
}

impl Patch {
    pub(crate) fn from_theme(value: &Value, color: Option<Color32>) -> Self {
        let mut patch = Self {
            color,
            ..Self::default()
        };
        for (name, flag) in [
            ("bold", FontStyle::BOLD),
            ("italic", FontStyle::ITALIC),
            ("underline", FontStyle::UNDERLINE),
        ] {
            let enabled = value["fontStyle"]
                .as_str()
                .map(|s| s.split_ascii_whitespace().any(|w| w == name))
                .or_else(|| value[name].as_bool());
            match enabled {
                Some(true) => patch.set |= flag,
                Some(false) => patch.clear |= flag,
                None => {}
            }
        }
        patch
    }
    fn overlay(&mut self, other: Self) {
        self.color = other.color.or(self.color);
        self.set = (self.set & !other.clear) | other.set;
        self.clear = (self.clear & !other.set) | other.clear;
    }
}

struct Rule {
    kind: Option<u8>,
    mods: u32,
    lang: Option<String>,
    patch: Patch,
}
impl Rule {
    fn parse(name: &str, patch: Patch) -> Option<Self> {
        let (key, lang) = name
            .split_once(':')
            .map_or((name, None), |(key, lang)| (key, Some(lang.to_owned())));
        let mut parts = key.split('.');
        let kind = match parts.next()? {
            "*" => None,
            k => Some(kind(k)?),
        };
        let mut mods = 0;
        for m in parts {
            mods |= modifier(m)?;
        }
        Some(Self {
            kind,
            mods,
            lang,
            patch,
        })
    }
    fn score(&self) -> u32 {
        100 * u32::from(self.kind.is_some())
            + 10 * u32::from(self.lang.is_some())
            + self.mods.count_ones()
    }
}
pub(crate) struct Rules {
    rules: Vec<Vec<Rule>>,
}
impl Rules {
    pub(crate) fn new(
        overrides: HashMap<String, Patch>,
        background: Color32,
        scope_color: impl Fn(&[&str]) -> Option<Color32>,
    ) -> Self {
        // Standard workbench semantic token defaults probe TextMate scopes
        // in order. If a theme has no match, keep its existing lexical run.
        let defaults: [(&str, &[&str]); 38] = [
            ("class", &["entity.name.type.class", "support.class"]),
            ("enum", &["entity.name.type.enum"]),
            ("interface", &["entity.name.type.interface"]),
            ("namespace", &["entity.name.namespace"]),
            ("typeParameter", &["entity.name.type.parameter"]),
            ("type", &["entity.name.type", "support.type"]),
            ("parameter", &["variable.parameter"]),
            (
                "variable",
                &["variable.other.readwrite", "entity.name.variable"],
            ),
            ("enumMember", &["variable.other.enummember"]),
            ("property", &["variable.other.property"]),
            ("function", &["entity.name.function", "support.function"]),
            (
                "method",
                &["entity.name.function.member", "support.function"],
            ),
            ("struct", &["entity.name.type.struct"]),
            ("event", &["variable.other.event"]),
            ("macro", &["entity.name.function.preprocessor"]),
            ("keyword", &["keyword.control"]),
            ("comment", &["comment"]),
            ("string", &["string"]),
            ("number", &["constant.numeric"]),
            ("regexp", &["constant.regexp"]),
            ("operator", &["keyword.operator"]),
            (
                "decorator",
                &["entity.name.decorator", "entity.name.function"],
            ),
            ("modifier", &["storage.modifier"]),
            ("builtinType", &["support.type"]),
            ("typeAlias", &["entity.name.type"]),
            ("trait", &["entity.name.type.trait"]),
            ("union", &["entity.name.type.union"]),
            ("const", &["variable.other.constant"]),
            ("variable.readonly", &["variable.other.constant"]),
            ("property.readonly", &["variable.other.constant.property"]),
            ("type.defaultLibrary", &["support.type"]),
            ("class.defaultLibrary", &["support.class"]),
            ("interface.defaultLibrary", &["support.class"]),
            (
                "variable.defaultLibrary",
                &["support.variable", "support.other.variable"],
            ),
            ("variable.defaultLibrary.readonly", &["support.constant"]),
            ("property.defaultLibrary", &["support.variable.property"]),
            (
                "property.defaultLibrary.readonly",
                &["support.constant.property"],
            ),
            ("function.defaultLibrary", &["support.function"]),
        ];
        let mut ordered: Vec<_> = defaults
            .into_iter()
            .filter_map(|(name, scopes)| {
                let patch = Patch {
                    color: Some(scope_color(scopes)?),
                    ..Patch::default()
                };
                Some((0, name.to_owned(), Rule::parse(name, patch)?))
            })
            .collect();
        for (name, mut patch) in overrides {
            patch.color = patch.color.map(|c| background.blend(c));
            if let Some(rule) = Rule::parse(&name, patch) {
                ordered.push((1 + rule.score(), name, rule));
            }
        }
        // Keep defaultLibrary/readonly specializations after plain defaults.
        ordered.sort_by(|a, b| {
            a.0.cmp(&b.0).then_with(|| {
                if a.0 == 0 {
                    a.2.mods.count_ones().cmp(&b.2.mods.count_ones())
                } else {
                    a.1.cmp(&b.1)
                }
            })
        });
        let mut rules: Vec<Vec<_>> = (0..KINDS.len()).map(|_| vec![]).collect();
        for (_, _, rule) in ordered {
            if let Some(k) = rule.kind {
                rules[k as usize].push(rule);
            } else {
                for items in &mut rules {
                    items.push(Rule {
                        kind: None,
                        mods: rule.mods,
                        lang: rule.lang.clone(),
                        patch: rule.patch,
                    });
                }
            }
        }
        Self { rules }
    }
    fn resolve(&self, token: &Token, language: &str) -> Patch {
        let mut result = Patch::default();
        for rule in &self.rules[token.kind as usize] {
            if token.mods & rule.mods == rule.mods
                && rule.lang.as_deref().is_none_or(|lang| lang == language)
            {
                result.overlay(rule.patch);
            }
        }
        result
    }
}

pub(crate) struct Flight {
    path: PathBuf,
    request: Request,
    active: (bool, bool),
    native_empty: bool,
    host_empty: bool,
    host_won: bool,
}
impl Flight {
    pub(crate) fn extension_request(&self, path: &Path, ticket: u64) -> Option<Request> {
        (self.path == path && self.active.1 && self.request.ticket == ticket)
            .then_some(self.request)
    }
}

impl App {
    pub(crate) fn query_tokens(&mut self, ctx: &Context) {
        if self.welcome
            || self.review.is_some()
            || self.multiple.is_some()
            || self.extensions.selected.is_some()
        {
            return;
        }
        let doc = self.doc();
        if doc.b.rope.len_bytes() > 2 * 1024 * 1024 || doc.b.rope.len_chars() == 0 {
            return;
        }
        let Some(path) = doc.host_path() else { return };
        let revision = doc.b.revision;
        let native =
            self.language.supports(&doc.ext) && self.language.synced.get(path) == Some(&revision);
        let host = self.trusted && self.extensions.running();
        if !native && !host || theme::current().semantic.is_none() {
            return;
        }
        let view = doc
            .view
            .semantic_rows(doc.b.row_col(doc.b.primary().head).0);
        if self.language.semantic.as_ref().is_some_and(|flight| {
            flight.path == path
                && flight.request.revision == revision
                && flight.active == (native, host)
                && (flight.request.full
                    || flight.request.first <= view.start && flight.request.last + 1 >= view.end)
        }) {
            return;
        }
        let quiet = ctx.input(|i| i.time) - doc.view.input_time;
        if quiet < 0.24 {
            ctx.request_repaint_after(Duration::from_secs_f64((0.25 - quiet).clamp(0.01, 0.25)));
            return;
        }
        let Some(request) = Request::for_view(&doc.b.rope, revision, view) else {
            return;
        };
        let path = path.to_owned();
        if native && let Some(client) = &mut self.language.client {
            client.semantic(&path, request);
        }
        let sent = host && self.request_extension_tokens(request);
        self.language.semantic = Some(Flight {
            path,
            request,
            active: (native, host),
            native_empty: !native,
            host_empty: !sent,
            host_won: false,
        });
    }

    pub(crate) fn receive_tokens(
        &mut self,
        path: &Path,
        request: Request,
        data: Option<Data>,
        extension: bool,
    ) {
        let ix = self.current();
        let doc = &mut self.docs[ix];
        let Some(flight) = &mut self.language.semantic else {
            return;
        };
        if flight.path != path
            || flight.request != request
            || doc.b.revision != request.revision
            || doc.host_path() != Some(path)
            || flight.host_won
        {
            return;
        }
        let Some(data) = data else {
            if extension {
                flight.host_empty = true;
            } else {
                flight.native_empty = true;
            }
            if flight.native_empty && flight.host_empty {
                doc.syntax.set_semantic(None);
            }
            return;
        };
        flight.host_won = extension;
        if data.words.is_empty() {
            doc.syntax.set_semantic(None);
            return;
        }
        let layer = Layer {
            source: doc.b.rope.clone(),
            language: self.extensions.language(doc),
            revision: request.revision,
            data,
            parsed: OnceLock::new(),
        };
        doc.syntax.set_semantic(Some(layer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "🙂 item = foo()\nnext";
    fn legend() -> Value {
        json!({"tokenTypes":["function","variable","class","unknown"], "tokenModifiers":["readonly","declaration"]})
    }
    fn example() -> Data {
        Data::extension(&json!({"legend":legend(),"data":[0,3,4,1,3, 0,7,3,0,0, 1,0,4,2,0]}))
            .unwrap()
    }
    #[test]
    fn ts_absolute_and_lsp_relative_utf16_share_byte_spans() {
        let rope = Rope::from_str(SAMPLE);
        let ts = Data::typescript(&json!({"spans":[3,4,(8<<8)|9, 10,3,11<<8, 16,4,1<<8]})).unwrap();
        for data in [ts, example()] {
            let tokens = data.decode(&rope).unwrap();
            let roles: Vec<_> = tokens
                .iter()
                .map(|t| (t.row, t.start, t.end, KINDS[t.kind as usize], t.mods))
                .collect();
            assert_eq!(
                roles,
                [
                    (0, 5, 9, "variable", 9),
                    (0, 12, 15, "function", 0),
                    (1, 0, 4, "class", 0)
                ]
            );
        }
        let custom =
            Data::extension(&json!({"legend":legend(),"data":[0,3,4,3,0, 0,7,3,0,0]})).unwrap();
        let tokens = custom.decode(&rope).unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].start, 12);
    }

    #[test]
    fn reject_bad_positions_half_surrogates_and_overlapping_or_truncated_data() {
        let rope = Rope::from_str(SAMPLE);
        for words in [
            json!([0, 1, 1, 1, 0]),
            json!([0, 0, 1, 1, 0]),
            json!([0, 3, 4, 1, 0, 0, 1, 2, 0, 0]),
            json!([0, 0, 0, 1, 0]),
            json!([2, 0, 1, 1, 0]),
            json!([0, 17, 1, 1, 0]),
            json!([0, 2, 1, 4, 0]),
            json!([0, 0, 1, 1]),
            json!([0, 0, 4294967296u64, 1, 0]),
            json!([0, -1, 1, 1, 0]),
        ] {
            let data = Data::extension(&json!({"legend":legend(),"data":words}));
            assert!(data.and_then(|d| d.decode(&rope)).is_none());
        }
    }

    #[test]
    fn scope_rules_merge_modifiers_language_and_explicit_font_overrides() {
        let red = Color32::RED;
        let blue = Color32::BLUE;
        let style = |value, color| Patch::from_theme(&value, color);
        let rules = Rules::new(
            HashMap::from([
                (
                    "*.declaration".to_owned(),
                    style(json!({"bold":true}), Some(red)),
                ),
                (
                    "variable.readonly".to_owned(),
                    style(json!({"italic":true}), Some(blue)),
                ),
                (
                    "variable.readonly:typescript".to_owned(),
                    style(json!({"bold":false}), Some(Color32::GREEN)),
                ),
            ]),
            Color32::BLACK,
            |_| None,
        );
        let item = &example().decode(&Rope::from_str(SAMPLE)).unwrap()[0];
        let ts = rules.resolve(item, "typescript");
        let js = rules.resolve(item, "javascript");
        assert_eq!(ts.color, Some(Color32::GREEN));
        assert_eq!(js.color, Some(blue));
        assert_eq!(ts.set, FontStyle::ITALIC);
        assert_eq!(ts.clear, FontStyle::BOLD);
        assert_eq!(js.set, FontStyle::BOLD | FontStyle::ITALIC);
    }

    #[test]
    fn overlays_merge_runs_without_touching_unrelated_syntax_or_stale_lines() {
        let layer = Layer {
            source: Rope::from_str(SAMPLE),
            language: "typescript".into(),
            revision: 3,
            data: example(),
            parsed: OnceLock::new(),
        };
        let theme = theme::default_theme();
        let mut styles = LineStyles {
            spans: vec![(7, Color32::RED), (17, Color32::WHITE)],
            fonts: vec![],
        };
        let original = styles.clone();
        layer.paint(0, "🙂 name = bar()\n", 4, &mut styles, theme);
        assert!(styles == original);
        layer.paint(0, "🙂 item = foo()\n", 4, &mut styles, theme);
        assert_eq!(
            styles.spans,
            vec![
                (5, Color32::RED),
                (9, theme.code.constant),
                (12, Color32::WHITE),
                (15, theme.code.method),
                (17, Color32::WHITE)
            ]
        );
    }

    #[test]
    fn range_servers_receive_one_bounded_viewport_with_an_exact_last_column() {
        let cap = json!({"legend":legend(),"range":true,"full":false});
        let server = Legend::server(&cap).unwrap();
        let small = Request::for_view(&Rope::from_str("🙂\na"), 4, 0..2).unwrap();
        let (_, v) = server.query("file:///sample.ts", small).unwrap();
        assert_eq!(v["range"]["end"], json!({"line":1,"character":1}));
        assert!(small.extension_event().get("start").is_none());
        let rope = Rope::from_str(&"abcd🙂\n".repeat(25_000));
        let req = Request::for_view(&rope, 1, 1_000..1_040).unwrap();
        assert_eq!((req.first, req.last, req.column), (960, 1100, 6));
        assert_eq!((req.start, req.end), (960 * 7, 1101 * 7));
        assert!(!req.full);
        assert_eq!(req.extension_event()["start"], 960 * 7);
        let only_full = Legend::server(&json!({"legend":legend(),"full":{"delta":true}})).unwrap();
        assert!(only_full.query("file:///sample.ts", req).is_none());
        assert_eq!(
            only_full.query("file:///sample.ts", small).unwrap().0,
            "textDocument/semanticTokens/full"
        );
    }
}
