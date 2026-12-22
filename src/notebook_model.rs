//! Lossless notebook edits. Keep original JSON fragments rather than serializing
//! the whole file, preserving unrelated metadata, outputs and cell formatting.
use super::*;
use serde::de::IgnoredAny;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_CELLS: usize = 2048;
pub(super) const MAX_SOURCE: usize = 1024 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Code,
    Markdown,
    Raw,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Markdown => "markdown",
            Self::Raw => "raw",
        }
    }
}

pub(super) fn lines(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(values) => {
            let mut out = String::new();
            for v in values {
                out.push_str(v.as_str()?);
            }
            Some(out)
        }
        _ => None,
    }
}
pub(super) fn string_list(text: &str) -> Value {
    Value::Array(
        text.split_inclusive('\n')
            .map(|s| Value::String(s.into()))
            .collect(),
    )
}

fn blank(raw: &str, i: &mut usize) {
    while raw
        .as_bytes()
        .get(*i)
        .is_some_and(|c| c.is_ascii_whitespace())
    {
        *i += 1;
    }
}
fn value_span(raw: &str, i: &mut usize) -> Option<Range<usize>> {
    blank(raw, i);
    let at = *i;
    let mut de = serde_json::Deserializer::from_str(raw.get(at..)?).into_iter::<IgnoredAny>();
    de.next()?.ok()?;
    *i += de.byte_offset();
    Some(at..*i)
}
fn field(raw: &str, name: &str) -> Option<Range<usize>> {
    let mut i = 0;
    blank(raw, &mut i);
    if raw.as_bytes().get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let mut result = None;
    loop {
        blank(raw, &mut i);
        if raw.as_bytes().get(i) == Some(&b'}') {
            break;
        }
        let key = value_span(raw, &mut i)?;
        let key: String = serde_json::from_str(&raw[key]).ok()?;
        blank(raw, &mut i);
        if raw.as_bytes().get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        let range = value_span(raw, &mut i)?;
        if key == name {
            // Duplicate fields are ambiguous in an editor, leave them to text mode.
            if result.is_some() {
                return None;
            }
            result = Some(range);
        }
        blank(raw, &mut i);
        if raw.as_bytes().get(i) != Some(&b',') {
            break;
        }
        i += 1;
    }
    result
}
fn array(raw: &str, span: Range<usize>) -> Option<Vec<Range<usize>>> {
    if raw.as_bytes().get(span.start) != Some(&b'[') {
        return None;
    }
    let mut i = span.start + 1;
    let mut ranges = Vec::new();
    loop {
        blank(raw, &mut i);
        if raw.as_bytes().get(i) == Some(&b']') {
            break;
        }
        if ranges.len() >= MAX_CELLS {
            return None;
        }
        ranges.push(value_span(raw, &mut i)?);
        blank(raw, &mut i);
        if raw.as_bytes().get(i) != Some(&b',') {
            break;
        }
        i += 1;
    }
    Some(ranges)
}

pub(super) struct Cell {
    pub id: String,
    pub kind: Kind,
    pub data: Value,
    pub text: String,
    pub revision: u64,
    pub elapsed: Option<Duration>,
    pub success: Option<bool>,
    pub collapsed: bool,
    pub hide_output: bool,
    original: String,
    dirty: bool,
    source_span: Option<SourceSpan>,
    source_patch: Option<Range<usize>>,
}
// A cell may contain multi-megabyte embedded images. Editing its source must
// not parse the output bundle or send those bytes back through the undo stack.
struct SourceSpan {
    bytes: Range<usize>,
    chars: Range<usize>,
}
impl SourceSpan {
    fn locate(raw: &str) -> Option<Self> {
        let bytes = field(raw, "source")?;
        let start = raw[..bytes.start].chars().count();
        let end = start + raw[bytes.clone()].chars().count();
        Some(Self {
            bytes,
            chars: start..end,
        })
    }
}
impl Cell {
    fn parse(raw: &str, id: String) -> Result<Self, &'static str> {
        let data: Value = serde_json::from_str(raw).map_err(|_| "Invalid notebook cell.")?;
        let kind = match data.get("cell_type").and_then(Value::as_str) {
            Some("code") => Kind::Code,
            Some("markdown") => Kind::Markdown,
            Some("raw") => Kind::Raw,
            _ => return Err("Unsupported notebook cell type."),
        };
        let text =
            lines(&data["source"]).ok_or("Cell source must be a string or a list of strings.")?;
        if text.len() > MAX_SOURCE {
            return Err("This notebook contains a cell larger than 1 MiB.");
        }
        let source_span = SourceSpan::locate(raw).ok_or("Ambiguous cell source.")?;
        let collapsed = data.pointer("/metadata/jupyter/source_hidden") == Some(&Value::Bool(true));
        let hide_output =
            data.pointer("/metadata/jupyter/outputs_hidden") == Some(&Value::Bool(true));
        Ok(Self {
            id,
            kind,
            data,
            text,
            original: raw.to_owned(),
            source_span: Some(source_span),
            source_patch: None,
            revision: 0,
            dirty: false,
            elapsed: None,
            success: None,
            collapsed,
            hide_output,
        })
    }
    fn new(id: String, kind: Kind, minor: u64) -> Self {
        let mut data = json!({"cell_type":kind.label(),"metadata":{},"source":[]});
        if minor >= 5 {
            data["id"] = Value::String(id.clone());
        }
        if kind == Kind::Code {
            data["outputs"] = json!([]);
            data["execution_count"] = Value::Null;
        }
        Self::parse(&data.to_string(), id).expect("new notebook cell")
    }
    fn modify(&mut self, field_name: &str, value: Value) {
        if self.data.get(field_name) == Some(&value) {
            return;
        }
        if field_name == "source" {
            if self.source_span.is_none() {
                self.source_span = SourceSpan::locate(&self.original);
            }
            if let Some(span) = self.source_span.as_mut() {
                if !self.dirty {
                    self.source_patch = Some(span.chars.clone());
                }
                let encoded = value.to_string();
                self.original.replace_range(span.bytes.clone(), &encoded);
                span.bytes.end = span.bytes.start + encoded.len();
                span.chars.end = span.chars.start + encoded.chars().count();
                self.data[field_name] = value;
                self.revision = self.revision.wrapping_add(1);
                self.dirty = true;
                return;
            }
        }
        self.source_span = None;
        self.source_patch = None;
        if let Some(span) = field(&self.original, field_name) {
            self.original.replace_range(span, &value.to_string());
            self.data[field_name] = value;
        } else {
            self.data[field_name] = value;
            self.original = self.data.to_string();
        }
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
    }
    pub fn edited(&mut self) {
        let source = if self.data["source"].is_string() {
            Value::String(self.text.clone())
        } else {
            string_list(&self.text)
        };
        self.modify("source", source);
        self.success = None;
    }
    pub fn output(&mut self, outputs: Vec<Value>, count: Option<u64>) {
        if self.kind == Kind::Code {
            self.modify("outputs", Value::Array(outputs));
            self.modify("execution_count", json!(count));
            self.hide_output = false;
        }
    }
    pub fn clear(&mut self) {
        self.output(vec![], None);
        self.elapsed = None;
        self.success = None;
    }
    pub fn switch(&mut self, kind: Kind) -> Result<(), &'static str> {
        if self.kind == kind {
            return Ok(());
        }
        if kind == Kind::Code
            && self
                .data
                .get("attachments")
                .is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
        {
            return Err("A Markdown cell with attachments cannot become a code cell.");
        }
        if self.kind == Kind::Code
            && self.data["outputs"]
                .as_array()
                .is_some_and(|o| !o.is_empty())
        {
            return Err("Clear the cell outputs before converting it to Markdown.");
        }
        let obj = self.data.as_object_mut().unwrap();
        if kind == Kind::Code {
            obj.remove("attachments");
            obj.insert("outputs".into(), json!([]));
            obj.insert("execution_count".into(), Value::Null);
        } else {
            obj.remove("outputs");
            obj.remove("execution_count");
        }
        obj.insert("cell_type".into(), json!(kind.label()));
        self.kind = kind;
        self.original = self.data.to_string();
        self.source_span = None;
        self.source_patch = None;
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
        self.elapsed = None;
        self.success = None;
        Ok(())
    }
    pub fn language<'a>(&'a self, default: &'a str) -> &'a str {
        match self.kind {
            Kind::Markdown => "markdown",
            Kind::Raw => "raw",
            Kind::Code => self
                .data
                .pointer("/metadata/vscode/languageId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(default),
        }
    }
}

pub(super) struct Document {
    pub cells: Vec<Cell>,
    pub language: String,
    pub metadata: Value,
    pub minor: u64,
    pub revision: u64,
    start: usize,
    end: usize,
    separator: String,
    structural: bool,
    reflow: bool,
    lengths: Vec<usize>,
}
fn identifier(seen: &HashSet<String>) -> String {
    loop {
        let id = format!("ox-{:012x}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
        if !seen.contains(&id) {
            return id;
        }
    }
}
impl Document {
    pub fn parse(doc: &Doc) -> Result<Self, &'static str> {
        if doc.b.rope.len_bytes() > MAX_BYTES {
            return Err("Notebooks larger than 16 MiB open as text.");
        }
        let raw = doc.b.text();
        let data: Value = serde_json::from_str(&raw).map_err(|_| "Invalid notebook JSON.")?;
        if data["nbformat"] != 4 {
            return Err("The notebook editor supports nbformat 4.");
        }
        let minor = data["nbformat_minor"].as_u64().unwrap_or(0);
        let mut meta = data.get("metadata").cloned().unwrap_or_else(|| json!({}));
        if meta.is_null() {
            meta = json!({});
        }
        let language = meta
            .pointer("/language_info/name")
            .or_else(|| meta.pointer("/kernelspec/language"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if meta
                    .pointer("/kernelspec/name")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.starts_with("python"))
                {
                    "python"
                } else {
                    "plaintext"
                }
            })
            .to_lowercase();
        let span = field(&raw, "cells").ok_or("Missing or ambiguous notebook cells.")?;
        let ranges = array(&raw, span.clone()).ok_or("Expected up to 2048 cells.")?;
        let raw_start = ranges.first().map_or(span.start + 1, |r| r.start);
        let raw_end = ranges.last().map_or(raw_start, |r| r.end);
        let separator = if ranges.len() > 1 {
            raw[ranges[0].end..ranges[1].start].to_owned()
        } else if raw[span.start..raw_start].contains('\n') {
            format!(",{}", &raw[span.start + 1..raw_start])
        } else {
            ", ".to_owned()
        };
        // Offsets below assume a uniform joiner. Fall back to a single array
        // edit on the first change if a file mixes styles between cells.
        let uneven = ranges
            .windows(2)
            .any(|p| raw[p[0].end..p[1].start] != separator);
        let oversized = separator.len() > 256;
        let separator = if oversized {
            ", ".to_owned()
        } else {
            separator
        };
        let mut seen = HashSet::new();
        let mut cells = Vec::new();
        let mut lengths = Vec::new();
        for (i, r) in ranges.into_iter().enumerate() {
            let val = &data["cells"][i];
            let id = val["id"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 64
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                })
                .filter(|s| !seen.contains(*s))
                .map(str::to_owned)
                .unwrap_or_else(|| identifier(&seen));
            seen.insert(id.clone());
            let body = &raw[r];
            lengths.push(body.chars().count());
            cells.push(Cell::parse(body, id)?);
        }
        Ok(Self {
            cells,
            language,
            metadata: meta,
            minor,
            revision: doc.b.revision,
            start: raw[..raw_start].chars().count(),
            end: raw[..raw_end].chars().count(),
            separator,
            structural: false,
            reflow: uneven || oversized,
            lengths,
        })
    }
    pub fn insert(&mut self, index: usize, kind: Kind) -> Result<usize, &'static str> {
        if self.cells.len() >= MAX_CELLS {
            return Err("This notebook has reached the cell limit.");
        }
        let seen = self.cells.iter().map(|c| c.id.clone()).collect();
        let cell = Cell::new(identifier(&seen), kind, self.minor);
        let ix = index.min(self.cells.len());
        self.cells.insert(ix, cell);
        self.structural = true;
        Ok(ix)
    }
    pub fn remove(&mut self, index: usize) {
        if index < self.cells.len() {
            self.cells.remove(index);
            self.structural = true;
        }
    }
    pub fn move_to(&mut self, from: usize, to: usize) {
        if from != to && from < self.cells.len() && to < self.cells.len() {
            let cell = self.cells.remove(from);
            self.cells.insert(to, cell);
            self.structural = true;
        }
    }
    pub fn commit(&mut self, doc: &mut Doc) -> Result<bool, &'static str> {
        let changed = self.structural || self.cells.iter().any(|c| c.dirty);
        if !changed {
            return Ok(false);
        }
        if self
            .cells
            .iter()
            .any(|c| c.dirty && c.text.len() > MAX_SOURCE)
        {
            return Err("Cell sources must be no larger than 1 MiB.");
        }
        if doc.b.read_only {
            return Err("This notebook is read-only.");
        }
        if doc.b.revision != self.revision {
            return Err("The notebook changed. Run the command again.");
        }
        let mut edits = Vec::new();
        let mut length = 0;
        let gap = self.separator.chars().count();
        if self.structural || self.reflow {
            let joined = self
                .cells
                .iter()
                .map(|c| c.original.as_str())
                .collect::<Vec<_>>()
                .join(&self.separator);
            edits.push((self.start..self.end, joined));
            self.lengths = self
                .cells
                .iter()
                .map(|c| c.original.chars().count())
                .collect();
            length =
                self.lengths.iter().sum::<usize>() + gap * self.lengths.len().saturating_sub(1);
        } else {
            let mut offset = self.start;
            for (cell, chars) in self.cells.iter().zip(&mut self.lengths) {
                let end = offset + *chars;
                if let (Some(old), Some(current)) = (&cell.source_patch, &cell.source_span) {
                    edits.push((
                        offset + old.start..offset + old.end,
                        cell.original[current.bytes.clone()].to_owned(),
                    ));
                    *chars = *chars - old.len() + current.chars.len();
                } else if cell.dirty {
                    edits.push((offset..end, cell.original.clone()));
                    *chars = cell.original.chars().count();
                }
                length += *chars;
                offset = end + gap;
            }
            length += gap * self.cells.len().saturating_sub(1);
        }
        let mut next_bytes = doc.b.rope.len_bytes();
        for (range, s) in &edits {
            next_bytes =
                next_bytes.saturating_sub(doc.b.rope.slice(range.clone()).len_bytes()) + s.len();
        }
        if next_bytes > MAX_BYTES {
            return Err("Change exceeds the 16 MiB notebook limit.");
        }
        if !doc.b.replace_ranges(edits) {
            return Err("Could not update the notebook.");
        }
        self.end = self.start + length;
        for cell in &mut self.cells {
            cell.dirty = false;
            cell.source_patch = None;
        }
        self.structural = false;
        self.reflow = false;
        self.revision = doc.b.revision;
        Ok(true)
    }
}
