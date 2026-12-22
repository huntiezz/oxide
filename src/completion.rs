//! Decode provider edits against the exact document used for the request.
//! All downstream offsets are Rope character indices in that original snapshot.
use super::Completion;
use ropey::Rope;
use serde_json::{Value, json};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_EXTRA: usize = 1024 * 1024;
type Changes = Vec<(Range<usize>, String)>;

#[derive(Clone, Debug)]
pub(crate) struct Origin {
    pub path: PathBuf,
    pub revision: u64,
    pub head: usize,
    pub host: Option<u32>,
}
#[derive(Clone, Debug)]
pub(crate) enum Command {
    Extension(u64),
    TriggerSuggest,
    ParameterHints,
    Server(Value),
}
/// Only immutable presentation fields are resolved lazily. Include edits and
/// commands in the original proposal, so accepting before a slow reply and
/// accepting after it always perform the same transaction.
#[derive(Clone, Debug, Default)]
pub(crate) struct Detail {
    pub display: String,
    pub documentation: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    TypeScript {
        name: String,
        row: usize,
        column: usize,
    },
    LanguageServer(Value),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Resolver {
    pub ticket: u64,
    pub target: Arc<Target>,
}
impl Resolver {
    pub fn new(target: Target) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            target: Arc::new(target),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub origin: Arc<Origin>,
    pub replace: Option<Range<usize>>,
    pub insert_end: Option<usize>,
    pub additional: Changes,
    pub command: Option<Command>,
    pub preselect: bool,
    pub filter: Option<String>,
    pub resolve: Option<Resolver>,
    pub indent: Option<bool>,
    // Unresolved TypeScript auto imports must never appear in the widget.
    pub pending_import: Option<Value>,
}

/// Exact and prefix matches retain the provider's sort order. For
/// subsequences prefer camel-case boundaries and consecutive characters.
/// The caller supplies a lower-case query.
pub(crate) fn quality(query: &str, candidate: &str) -> Option<(u8, i32)> {
    if query.is_empty() {
        return Some((1, 0));
    }
    let candidate = candidate.trim_start_matches('#');
    if candidate.len() > 4096 || query.len() > 512 {
        return None;
    }
    if let Some(part) = candidate.get(..query.len())
        && part.eq_ignore_ascii_case(query)
    {
        return Some((u8::from(query.len() != candidate.len()), 0));
    }
    if !candidate.is_ascii() {
        let folded = candidate.to_lowercase();
        if folded.starts_with(query) {
            return Some((u8::from(query != folded), 0));
        }
    }
    let initial = query.chars().next()?;
    let mut previous = None;
    let mut strong = false;
    for c in candidate.chars() {
        if same(c, initial)
            && (previous.is_none_or(|p: char| !p.is_alphanumeric())
                || c.is_uppercase() && previous.is_some_and(char::is_lowercase))
        {
            strong = true;
            break;
        }
        previous = Some(c);
    }
    if !strong && query.chars().nth(1).is_none() {
        return None;
    }
    let score = if query.len().saturating_mul(candidate.len()) <= 2048 {
        crate::project::fuzzy_score(query, candidate)?
    } else {
        // Keep pathological provider labels linear on the UI thread.
        let mut chars = candidate.chars();
        if !query.chars().all(|q| chars.any(|c| same(c, q))) {
            return None;
        }
        0
    };
    Some((if strong { 2 } else { 3 }, -score))
}
fn same(a: char, b: char) -> bool {
    a.eq_ignore_ascii_case(&b)
        || (!a.is_ascii() || !b.is_ascii()) && a.to_lowercase().next() == b.to_lowercase().next()
}

/// Convert case-insensitive matches to byte ranges in the original label.
/// The label may contain characters whose lower-case expansion has a
/// different byte length. Never index it using the normalized query.
pub(crate) fn highlights(query: &str, label: &str) -> Vec<Range<usize>> {
    if query.is_empty() || query.len() > 512 || label.len() > 4096 {
        return Vec::new();
    }
    let positions = |prefer_boundary: bool| {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let mut start = 0;
        for q in query.chars() {
            let mut first = None;
            let mut previous = None;
            for (relative, c) in label[start..].char_indices() {
                if same(c, q) {
                    let pos = (start + relative, c);
                    first.get_or_insert(pos);
                    if !prefer_boundary
                        || relative == 0
                        || previous.is_some_and(|p: char| {
                            !p.is_alphanumeric() || p.is_lowercase() && c.is_uppercase()
                        })
                    {
                        first = Some(pos);
                        break;
                    }
                }
                previous = Some(c);
            }
            let (at, ch) = first?;
            start = at + ch.len_utf8();
            if let Some(last) = ranges.last_mut()
                && last.end == at
            {
                last.end = start;
            } else {
                ranges.push(at..start);
            }
        }
        Some(ranges)
    };
    positions(true)
        .or_else(|| positions(false))
        .unwrap_or_default()
}

fn index(v: &Value) -> Option<usize> {
    usize::try_from(v.as_u64()?).ok()
}

pub(crate) fn offset(rope: &Rope, v: &Value) -> Option<usize> {
    let n = index(v)?;
    if n > rope.len_utf16_cu() {
        return None;
    }
    let c = rope.utf16_cu_to_char(n);
    (rope.char_to_utf16_cu(c) == n).then_some(c)
}
pub(crate) fn point(rope: &Rope, v: &Value, ts: bool) -> Option<usize> {
    let row = index(&v["line"])?.checked_sub(usize::from(ts))?;
    let col = if ts {
        index(&v["offset"])?.checked_sub(1)?
    } else {
        index(&v["character"])?
    };
    at_utf16(rope, row, col)
}
pub(crate) fn at_utf16(rope: &Rope, row: usize, col: usize) -> Option<usize> {
    let line = rope.get_line(row)?;
    let len = line
        .len_chars()
        .saturating_sub(usize::from(row + 1 < rope.len_lines()));
    if col > line.char_to_utf16_cu(len) {
        return None;
    }
    let c = line.utf16_cu_to_char(col);
    (line.char_to_utf16_cu(c) == col).then(|| rope.line_to_char(row) + c)
}
pub(crate) fn span(rope: &Rope, v: &Value, ts: bool) -> Option<Range<usize>> {
    let start = point(rope, &v["start"], ts)?;
    let end = point(rope, &v["end"], ts)?;
    (start <= end).then_some(start..end)
}

pub(crate) fn normalized(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    }
}
fn extra(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    (s.len() <= MAX_EXTRA && !s.contains('\0')).then(|| normalized(s))
}

pub(crate) struct Snapshot<'a> {
    pub rope: &'a Rope,
    pub origin: Arc<Origin>,
}
impl<'a> Snapshot<'a> {
    pub fn native(
        rope: &'a Rope,
        path: &Path,
        revision: u64,
        row: usize,
        col: usize,
    ) -> Option<Self> {
        let line = rope.get_line(row)?;
        if col
            > line
                .len_chars()
                .saturating_sub(usize::from(row + 1 < rope.len_lines()))
        {
            return None;
        }
        Some(Self {
            rope,
            origin: Arc::new(Origin {
                path: path.to_owned(),
                revision,
                head: rope.line_to_char(row) + col,
                host: None,
            }),
        })
    }
    pub fn extension(rope: &'a Rope, path: &Path, revision: u64, head: usize, host: u32) -> Self {
        Self {
            rope,
            origin: Arc::new(Origin {
                path: path.to_owned(),
                revision,
                head,
                host: Some(host),
            }),
        }
    }
    fn plan(&self, v: &Value) -> Plan {
        Plan {
            origin: self.origin.clone(),
            replace: None,
            insert_end: None,
            additional: Vec::new(),
            command: None,
            preselect: v["preselect"] == true || v["isRecommended"] == true,
            filter: v["filterText"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 4096)
                .map(str::to_owned),
            indent: None,
            pending_import: None,
            resolve: None,
        }
    }

    pub fn lsp(&self, entry: &Value, defaults: &Value) -> Option<Box<Plan>> {
        let mut plan = self.plan(entry);
        let explicit = entry.get("textEdit");
        if let Some(edit) = explicit
            && edit["newText"].as_str().is_none()
        {
            return None;
        }
        let range = explicit
            .map(|e| e.get("range").unwrap_or(e))
            .or_else(|| defaults.get("editRange"));
        if let Some(r) = range {
            if r.get("insert").is_some() || r.get("replace").is_some() {
                let insert = span(self.rope, &r["insert"], false)?;
                let replace = span(self.rope, &r["replace"], false)?;
                if insert.start != replace.start {
                    return None;
                }
                plan.replace = Some(replace);
                plan.insert_end = Some(insert.end);
            } else {
                plan.replace = Some(span(self.rope, r, false)?);
            }
        }
        if let Some(edits) = entry.get("additionalTextEdits") {
            for change in edits.as_array()? {
                plan.additional.push((
                    span(self.rope, &change["range"], false)?,
                    extra(&change["newText"])?,
                ));
            }
        }
        plan.indent = match entry
            .get("insertTextMode")
            .unwrap_or(&defaults["insertTextMode"])
            .as_u64()
        {
            Some(1) => Some(false),
            Some(2) => Some(true),
            _ => None,
        };
        if let Some(command) = entry.get("command")
            && let Some(id) = command["command"].as_str()
        {
            plan.command = match id {
                "editor.action.triggerSuggest" => Some(Command::TriggerSuggest),
                "editor.action.triggerParameterHints" => Some(Command::ParameterHints),
                _ if id.len() <= 512
                    && !id.is_empty()
                    && (command["arguments"].is_array() || command.get("arguments").is_none()) =>
                {
                    let mut params = json!({"command":id});
                    if let Some(args) = command.get("arguments") {
                        params["arguments"] = args.clone();
                    }
                    (params.to_string().len() <= MAX_EXTRA).then_some(Command::Server(params))
                }
                _ => None,
            };
        }
        plan.checked(self.rope)
    }

    /// Monaco compares each item against the text it would replace up
    /// to the caret. At `target.|name` the default span starts at the
    /// caret, whereas a bracket accessor also matches the preceding dot.
    /// When no default span exists the dot is shared by every member.
    pub fn matches_accessor(&self, entry: &Value, body: &Value) -> bool {
        let Some(explicit) = entry.get("replacementSpan") else {
            return false;
        };
        let head = self.origin.head;
        head != 0
            && body["isMemberCompletion"] == true
            && span(self.rope, &body["optionalReplacementSpan"], true)
                .is_some_and(|r| r.start == head)
            && span(self.rope, explicit, true).is_some_and(|r| {
                r.start < head
                    && r.end >= head
                    && self
                        .rope
                        .slice(r.start..head)
                        .chars()
                        .take(128)
                        .find(|c| !matches!(c, '?' | ' ' | '\t'))
                        == Some('.')
            })
    }

    pub fn typescript(&self, entry: &Value, body: &Value) -> Option<Box<Plan>> {
        let mut plan = self.plan(entry);
        if let Some(explicit) = entry.get("replacementSpan") {
            plan.replace = Some(span(self.rope, explicit, true)?);
        } else if let Some(optional) = body.get("optionalReplacementSpan") {
            plan.replace = Some(span(self.rope, optional, true)?);
            plan.insert_end = Some(self.origin.head);
        }
        if entry["hasAction"] == true {
            let source = entry["source"].as_str()?;
            let mut query = json!({"name":entry["name"],"source":source});
            if let Some(data) = entry.get("data") {
                query["data"] = data.clone();
            }
            plan.pending_import = Some(query);
        }
        plan.checked(self.rope)
    }

    pub fn host(&self, entry: &Value) -> Option<Completion> {
        let mut plan = self.plan(entry);
        if entry.get("start").is_some()
            || entry.get("end").is_some()
            || entry.get("insertEnd").is_some()
        {
            plan.replace =
                Some(offset(self.rope, &entry["start"])?..offset(self.rope, &entry["end"])?);
            if let Some(end) = entry.get("insertEnd") {
                plan.insert_end = Some(offset(self.rope, end)?);
            }
        }
        if let Some(changes) = entry.get("additionalEdits") {
            for e in changes.as_array()? {
                plan.additional.push((
                    offset(self.rope, &e["start"])?..offset(self.rope, &e["end"])?,
                    extra(&e["text"])?,
                ));
            }
        }
        if let Some(key) = entry.get("acceptKey") {
            let n = key
                .as_u64()
                .filter(|n| (1..=9_007_199_254_740_991).contains(n))?;
            plan.command = Some(Command::Extension(n));
        }
        let label = entry["label"].as_str()?;
        let insert = entry["insert"].as_str().unwrap_or(label);
        if label.is_empty() || label.len() > 4096 || insert.len() > 65536 || insert.contains('\0') {
            return None;
        }
        Some(Completion {
            label: label.into(),
            insert: normalized(insert),
            detail: super::brief(entry["detail"].as_str().unwrap_or(""), 512),
            documentation: super::brief(entry["documentation"].as_str().unwrap_or(""), 4096),
            snippet: entry["snippet"] == true,
            kind: entry["kind"]
                .as_u64()
                .filter(|n| (1..=25).contains(n))
                .unwrap_or(1) as u32,
            edit: Some(plan.checked(self.rope)?),
        })
    }
}

impl Plan {
    fn checked(mut self, rope: &Rope) -> Option<Box<Self>> {
        let head = self.origin.head;
        if let Some(range) = &self.replace {
            let insertion = self.insert_end.unwrap_or(range.end);
            if range.start > head
                || head > insertion
                || insertion > range.end
                || range.end > rope.len_chars()
                || rope.char_to_line(range.start) != rope.char_to_line(range.end)
            {
                return None;
            }
        }
        let range = self.replace.clone().unwrap_or(head..head);
        validate(&mut self.additional, &range, rope.len_chars())?;
        Some(Box::new(self))
    }

    // Only the same file's edits can form one undoable completion. TypeScript
    // package-install commands and other-file changes are never run implicitly.
    pub fn resolve_import(&mut self, rope: &Rope, detail: &Value) -> Option<()> {
        let actions = detail["codeActions"].as_array()?;
        let [action] = actions.as_slice() else {
            return None;
        };
        if action
            .get("commands")
            .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
        {
            return None;
        }
        let mut edits = Vec::new();
        for change in action["changes"].as_array()? {
            let path = Path::new(change["fileName"].as_str()?);
            if change["isNewFile"] == true || !super::providers::same_path(path, &self.origin.path)
            {
                return None;
            }
            for e in change["textChanges"].as_array()? {
                edits.push((span(rope, e, true)?, extra(&e["newText"])?));
            }
        }
        if edits.is_empty() {
            return None;
        }
        validate(
            &mut edits,
            &self
                .replace
                .clone()
                .unwrap_or(self.origin.head..self.origin.head),
            rope.len_chars(),
        )?;
        self.additional = edits;
        self.pending_import = None;
        Some(())
    }
}

pub(crate) fn validate(changes: &mut Changes, main: &Range<usize>, len: usize) -> Option<usize> {
    if main.start > main.end || main.end > len || changes.len() > 256 {
        return None;
    }
    changes.sort_by_key(|(r, _)| (r.start, r.end));
    let mut previous: Option<&Range<usize>> = None;
    let mut after = main.start;
    let mut size = 0;
    for (range, text) in changes.iter() {
        size += text.len();
        if size > MAX_EXTRA
            || range.start > range.end
            || range.end > len
            || text.contains('\0')
            || previous.is_some_and(|p| {
                p.end > range.start || (p.start == range.start && p.is_empty() && range.is_empty())
            })
            || (main.is_empty() && range.is_empty() && range.start == main.start)
        {
            return None;
        }
        if range.end <= main.start {
            after = after
                .checked_sub(range.len())?
                .checked_add(text.chars().count())?;
        } else if range.start < main.end {
            return None;
        }
        previous = Some(range);
    }
    Some(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_ranges_use_original_unicode_labels_and_real_boundaries() {
        assert_eq!(
            highlights("gcp", "getComputedProperty"),
            vec![0..1, 3..4, 11..12]
        );
        assert_eq!(highlights("iβ", "İnterΒeta"), vec![0..2, 6..8]);
        assert!(highlights("zzz", "zip").is_empty());
        assert_eq!(quality("str", "String"), Some((1, 0)));
        assert!(quality("sb", "StringBuilder").is_some());
        assert!(quality("f", "name_first").is_some());
        assert!(quality("r", "String").is_none());
    }
    fn spec() -> Value {
        json!({"insert":{"start":{"line":0,"character":2},"end":{"line":0,"character":4}},
        "replace":{"start":{"line":0,"character":2},"end":{"line":0,"character":8}}})
    }

    #[test]
    fn lsp_defaults_and_explicit_edits_preserve_ranges() {
        let rope = Rope::from_str("🙂abTail\nold");
        let at = Snapshot::native(&rope, Path::new("x.rs"), 54, 0, 3).unwrap();
        let defaults = json!({"editRange":spec(),"insertTextMode":1});
        let item = json!({"additionalTextEdits":[{"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":3}},"newText":"ok\r\n"}],
            "command":{"command":"editor.action.triggerSuggest"}});
        let plan = at.lsp(&item, &defaults).unwrap();
        assert_eq!(plan.replace, Some(1..7));
        assert_eq!(plan.insert_end, Some(3));
        assert_eq!(plan.indent, Some(false));
        assert_eq!(plan.additional, [(8..11, "ok\n".to_string())]);
        assert!(matches!(plan.command, Some(Command::TriggerSuggest)));
        let mut bad = spec();
        bad["replace"]["start"]["character"] = json!(1);
        assert!(at.lsp(&item, &json!({"editRange":bad})).is_none());
        bad = spec();
        bad["insert"]["end"]["character"] = json!(3);
        assert!(at.lsp(&item, &json!({"editRange":bad})).is_none());
        bad = spec();
        bad["replace"]["end"] = json!({"line":1,"character":1});
        assert!(at.lsp(&item, &json!({"editRange":bad})).is_none());
        let overlap = json!({"additionalTextEdits":[{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":4}},"newText":"x"}]});
        assert!(at.lsp(&overlap, &defaults).is_none());
    }
    #[test]
    fn extension_items_require_valid_utf16_and_nonoverlapping_edits() {
        let rope = Rope::from_str("🙂abTail");
        let at = Snapshot::extension(&rope, Path::new("x.js"), 42, 3, 121);
        let mut entry = json!({"label":"abc","start":2,"insertEnd":4,"end":8,
            "acceptKey":17,"additionalEdits":[{"start":0,"end":0,"text":"\r\n"}]});
        let plan = at.host(&entry).unwrap().edit.unwrap();
        assert_eq!(plan.origin.host, Some(121));
        assert_eq!(plan.replace, Some(1..7));
        assert_eq!(plan.additional, [(0..0, "\n".to_string())]);
        assert!(matches!(plan.command, Some(Command::Extension(17))));
        for field in ["start", "end", "insertEnd"] {
            let mut bad = entry.clone();
            bad[field] = json!(1);
            assert!(at.host(&bad).is_none());
        }
        entry["additionalEdits"][0]["end"] = json!(1);
        assert!(at.host(&entry).is_none());
        entry["additionalEdits"] =
            json!([{"start":0,"end":0,"text":"new"},{"start":0,"end":0,"text":"conflict"}]);
        assert!(at.host(&entry).is_none());
    }
    #[test]
    fn only_same_file_import_edits_are_allowed() {
        let path = Path::new("active.ts");
        let rope = Rope::from_str("🙂abTail");
        let at = Snapshot::native(&rope, path, 1, 0, 3).unwrap();
        let entry = json!({"name":"abc","source":"./lib","hasAction":true});
        let body = json!({"optionalReplacementSpan":{"start":{"line":1,"offset":3},"end":{"line":1,"offset":9}}});
        let mut plan = at.typescript(&entry, &body).unwrap();
        assert_eq!(plan.replace, Some(1..7));
        assert_eq!(plan.insert_end, Some(3));
        let mut detail = json!({"codeActions":[{"changes":[{"fileName":"other.ts",
            "textChanges":[{"start":{"line":1,"offset":1},"end":{"line":1,"offset":1},"newText":"import x;\n"}]}]}]});
        assert!(plan.resolve_import(&rope, &detail).is_none());
        detail["codeActions"][0]["changes"][0]["fileName"] = json!(path);
        detail["codeActions"][0]["commands"] = json!([{"type":"install package"}]);
        assert!(plan.resolve_import(&rope, &detail).is_none());
        detail["codeActions"][0]["commands"] = json!([]);
        plan.resolve_import(&rope, &detail).unwrap();
        assert_eq!(plan.additional, [(0..0, "import x;\n".to_string())]);
        assert!(plan.pending_import.is_none());
    }
}
