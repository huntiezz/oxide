//! Native text model. Offsets and columns count Unicode scalar values, rows
//! start at zero and the rope contains LF line endings. Undo shares untouched
//! rope nodes. All the ranges in a multi-edit refer to the same input revision.
//!
//! Ported in part from Microsoft VS Code src/vs/editor/common/{model,cursor}
//! and contrib/linesOperations. Copyright (c) Microsoft Corporation.
//! Licensed under the MIT license. See LICENSE.txt in the project root.

use regex::{Regex, RegexBuilder};
use ropey::Rope;
use std::{borrow::Cow, collections::VecDeque, ops::Range};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
use unicode_width::UnicodeWidthChar;

const UNDO_LIMIT: usize = 512;
const CURSOR_LIMIT: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Cursor {
    pub anchor: usize,
    pub head: usize,
}

impl Cursor {
    pub fn at(pos: usize) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }
    pub fn start(self) -> usize {
        self.head.min(self.anchor)
    }
    pub fn end(self) -> usize {
        self.head.max(self.anchor)
    }
    pub fn is_empty(self) -> bool {
        self.head == self.anchor
    }
    fn range(self) -> Range<usize> {
        self.start()..self.end()
    }
    fn moved(self, head: usize, extend: bool) -> Self {
        Self {
            anchor: if extend { self.anchor } else { head },
            head,
        }
    }
    fn mapped(self, f: impl Fn(usize) -> usize) -> Self {
        Self {
            anchor: f(self.anchor),
            head: f(self.head),
        }
    }
}

/// Only allocated for a file open in both editor groups. Text, history and
/// diagnostics live once, but each group owns its selection and viewport.
#[derive(Clone)]
struct Companion {
    session:u64,
    right:bool,
    parked:Vec<Cursor>,
}

#[derive(Clone)]
struct Snapshot {
    companion:Option<Box<Companion>>,
    batch: Option<Batch>,
    rope: Rope,
    cursors: Vec<Cursor>,
    closers: Vec<(usize, usize)>,
    version: u64,
}

// cursorTypeEditOperations.ts splits typing at the *first* space.
// Typing "the cat" followed by undo leaves "the".
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Separate,
    Type,
    FirstSpace,
    Spaces,
    Backspace,
    Delete,
}

impl Group {
    fn joins(self, previous: Group) -> bool {
        self != Self::Separate
            && (self == previous
                || (previous == Self::FirstSpace && matches!(self, Self::Spaces | Self::Type)))
    }
}

/// The inclusive original rows touched by one edit transaction and the last
/// row occupied by the replacement. No text or additional rope is retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LineChange {
    pub first: usize,
    pub before: usize,
    pub after: usize,
    pub char_delta: isize,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) struct Batch {
    pub id: u64,
    pub count: usize,
}
#[derive(Clone)]
pub struct Buffer {
    batch: Option<Batch>,
    pub read_only: bool,
    pub rope: Rope,
    pub cursors: Vec<Cursor>,
    companion:Option<Box<Companion>>,
    pub crlf: bool,
    pub bom: bool,
    pub tab_size: usize,
    pub spaces: bool,
    /// Monotonic, including undo/redo. Use to invalidate derived data.
    pub revision: u64,
    // Short, opt-in layout invalidation history for folded and minimap views.
    line_changes: Option<VecDeque<LineChange>>,
    // Unlike revision, version is restored by undo/redo.
    version: u64,
    saved: (u64, bool, bool),
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    group: Group,
    columns: Vec<usize>,
    // (close, open) pairs sorted by their closing character offset.
    closers: Vec<(usize, usize)>,
    match_word: bool,
}

struct Edit {
    range: Range<usize>,
    text: String,
    // Filled when sorting edits. Coordinates in the output rope.
    result: Range<usize>,
    // Optional cursor placement inside inserted text (surround, newline).
    caret: Option<(usize, Cursor)>,
    auto_close: bool,
}
impl Edit {
    fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
            result: 0..0,
            caret: None,
            auto_close: false,
        }
    }
}

fn lf(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn indentation(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

/// common/model/indentationGuesser.ts. A tab and four spaces replacing
/// each other is evidence for width 4, even when both share a prefix.
fn spaces_diff(a: &str, b: &str) -> Option<(usize, bool)> {
    let a_indent = &a[..indentation(a)];
    let b_indent = &b[..indentation(b)];
    let shared = a_indent
        .bytes()
        .zip(b_indent.bytes())
        .take_while(|(x, y)| x == y)
        .count();
    let count = |s: &str| {
        let s = &s[shared..];
        let tabs = s.bytes().filter(|&b| b == b'\t').count();
        (tabs == 0 || tabs == s.len()).then_some((tabs, s.len() - tabs))
    };
    let (a_tabs, a_spaces) = count(a_indent)?;
    let (b_tabs, b_spaces) = count(b_indent)?;
    let tabs = a_tabs.abs_diff(b_tabs);
    let spaces = a_spaces.abs_diff(b_spaces);
    if tabs != 0 {
        return spaces
            .is_multiple_of(tabs)
            .then_some((spaces / tabs, false));
    }
    let alignment = spaces > 0
        && b_spaces > 0
        && a.ends_with(',')
        && a.as_bytes().get(b_spaces - 1) == Some(&b' ')
        && b.as_bytes().get(b_spaces) != Some(&b' ');
    Some((spaces, alignment))
}

pub(crate) fn guess_indentation(
    text: &str,
    default_spaces: bool,
    default_size: usize,
) -> (bool, usize) {
    let (mut tab_lines, mut space_lines) = (0, 0);
    let mut scores = [0; 9];
    let mut prev = "";
    for line in text.split('\n').take(10_000) {
        let indent = indentation(line);
        if indent == line.len() {
            continue;
        }
        if line[..indent].contains('\t') {
            tab_lines += 1;
        } else if indent > 1 {
            space_lines += 1;
        }
        if let Some((diff, alignment)) = spaces_diff(prev, line) {
            if alignment && !(default_spaces && diff == default_size) {
                continue;
            }
            if diff < scores.len() {
                scores[diff] += 1;
            }
        }
        prev = line;
    }
    let spaces = if tab_lines == space_lines {
        default_spaces
    } else {
        tab_lines < space_lines
    };
    let mut size = default_size;
    if spaces {
        let mut best = 0;
        for i in [2, 4, 6, 8, 3, 5, 7] {
            if scores[i] > best {
                best = scores[i];
                size = i;
            }
        }
        if size == 4 && scores[2] > 0 && scores[2] * 3 >= scores[4] * 2 {
            size = 2;
        }
    }
    (spaces, size)
}

fn is_word(c: char) -> bool {
    !c.is_whitespace() && (!c.is_ascii_punctuation() || c == '_')
}
fn close_for(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '\'' | '"' | '`' => Some(c),
        _ => None,
    }
}

impl Buffer {
    pub fn new(input: &str) -> Self {
        let bom = input.starts_with('\u{feff}');
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        // Same majority rule as pieceTreeTextBufferBuilder.ts.
        let text = lf(input);
        let crlf = input.matches('\r').count() * 2 > text.matches('\n').count();
        let (spaces, tab_size) = guess_indentation(&text, true, 4);
        Self {
            read_only: false,
            rope: Rope::from_str(&text),
            cursors: vec![Cursor::at(0)],
            companion:None,
            crlf,
            bom,
            spaces,
            tab_size,
            revision: 0,
            line_changes: None,
            batch: None,
            version: 0,
            saved: (0, crlf, bom),
            undo: VecDeque::new(),
            redo: Vec::new(),
            group: Group::Separate,
            columns: Vec::new(),
            closers: Vec::new(),
            match_word: false,
        }
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }
    pub fn encoded(&self) -> String {
        let mut text = String::with_capacity(
            self.rope.len_bytes() + if self.crlf { self.lines() } else { 0 } + 3,
        );
        if self.bom {
            text.push('\u{feff}');
        }
        for chunk in self.rope.chunks() {
            if self.crlf {
                for part in chunk.split_inclusive('\n') {
                    if let Some(s) = part.strip_suffix('\n') {
                        text.push_str(s);
                        text.push_str("\r\n");
                    } else {
                        text.push_str(part);
                    }
                }
            } else {
                text.push_str(chunk);
            }
        }
        text
    }
    pub fn dirty(&self) -> bool {
        self.saved != (self.version, self.crlf, self.bom)
    }
    pub fn mark_saved(&mut self) {
        self.saved = (self.version, self.crlf, self.bom);
        self.group = Group::Separate;
    }
    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn lines(&self) -> usize {
        self.rope.len_lines()
    }
    pub(crate) fn track_lines(&mut self) {
        self.line_changes.get_or_insert_with(VecDeque::new);
    }
    /// A missing history forces callers to discard derived geometry. This
    /// occurs after undo, redo or a long interval between draws.
    pub(crate) fn changes_since(
        &self,
        revision: u64,
    ) -> Option<impl Iterator<Item = LineChange> + '_> {
        let count = usize::try_from(self.revision.checked_sub(revision)?).ok()?;
        let journal = self.line_changes.as_ref()?;
        let skip = journal.len().checked_sub(count)?;
        Some(journal.iter().skip(skip).copied())
    }
    fn start(&self, row: usize) -> usize {
        self.rope.line_to_char(row.min(self.lines()))
    }
    fn eol(&self, row: usize) -> usize {
        if row >= self.lines() - 1 {
            self.len()
        } else {
            self.start(row + 1) - 1
        }
    }
    pub fn line(&self, row: usize) -> String {
        self.rope.slice(self.start(row)..self.eol(row)).to_string()
    }
    pub fn row_col(&self, pos: usize) -> (usize, usize) {
        let pos = pos.min(self.len());
        let row = self.rope.char_to_line(pos);
        (row, pos - self.start(row))
    }
    pub fn pos(&self, row: usize, col: usize) -> usize {
        self.start(row).saturating_add(col).min(self.eol(row))
    }
    pub fn primary(&self) -> Cursor {
        self.cursors[0]
    }

    pub(crate) fn show_group(&mut self, right:bool) {
        use std::sync::atomic::{AtomicU64,Ordering};
        static NEXT:AtomicU64=AtomicU64::new(1);
        let other=self.companion.get_or_insert_with(|| Box::new(Companion{
            session:NEXT.fetch_add(1,Ordering::Relaxed), right, parked:self.cursors.clone(),
        }));
        if other.right!=right {
            std::mem::swap(&mut self.cursors,&mut other.parked);
            other.right=right;
        }
    }

    pub(crate) fn group_cursor(&self, right:bool) -> Cursor {
        match &self.companion {
            Some(other) if right!=other.right=>other.parked.first().copied().unwrap_or_default(),
            _=>self.primary()
        }
    }

    pub(crate) fn exit_group(&mut self) {
        self.companion=None;
        self.stop_group();
    }

    pub(crate) fn focus_group(&mut self) {
        self.stop_group();
        self.validate_pairs();
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            companion:self.companion.clone(),
            batch: self.batch,
            rope: self.rope.clone(),
            cursors: self.cursors.clone(),
            closers: self.closers.clone(),
            version: self.version,
        }
    }
    fn restore(&mut self, snapshot: Snapshot) {
        self.rope = snapshot.rope;
        self.cursors = snapshot.cursors;
        if let Some(current)=&mut self.companion {
            if let Some(mut other)=snapshot.companion.filter(|bank|bank.session==current.session) {
                if current.right!=other.right {
                    std::mem::swap(&mut self.cursors,&mut other.parked);
                }
                current.parked=other.parked;
            }else{
                // History from before this split cannot resurrect a closed
                // pane or leave a stale cursor past the end of the buffer.
                let end=self.rope.len_chars();
                for c in &mut current.parked{*c=c.mapped(|p|p.min(end));}
            }
        }
        self.closers = snapshot.closers;
        self.version = snapshot.version;
        self.batch = snapshot.batch;
        if let Some(changes) = &mut self.line_changes {
            changes.clear();
        }
        self.revision += 1;
        self.stop_group();
    }
    /// Link exactly one history edge across the affected workspace
    /// documents. Normal typing creates a new, ungrouped edge.
    pub(crate) fn tag_batch(&mut self, batch: Batch) {
        self.stop_group();
        self.batch = Some(batch);
    }
    pub(crate) fn pending_batch(&self, redo: bool) -> Option<Batch> {
        if self.read_only {
            return None;
        }
        if redo {
            self.redo.last()?.batch
        } else {
            self.undo.back()?;
            self.batch
        }
    }
    /// Install a snapshot prepared on a background reader. Preserve row and
    /// column in both groups, even if a shorter replacement drops whole rows.
    /// Keep one undo edge so a clean external rewrite can be inspected later.
    pub(crate) fn reload_saved(&mut self, next: Buffer) {
        let map=|pos| {
            let (row,col)=self.row_col(pos);
            next.pos(row.min(next.lines()-1),col)
        };
        let cursors=self.cursors.iter().map(|c|c.mapped(map)).collect();
        let other=self.companion.as_ref().map(|other|
            other.parked.iter().map(|c|c.mapped(map)).collect());
        // External snapshots can share no rope chunks, unlike normal typing.
        // Bound the old snapshots conservatively while always retaining the
        // immediate predecessor, including the text of an explicit revert.
        let mut bytes=self.rope.len_bytes();
        let retain=self.undo.iter().rev().take_while(|old|{
            bytes=bytes.saturating_add(old.rope.len_bytes());
            bytes<=64*1024*1024
        }).count().min(UNDO_LIMIT-1);
        self.undo.drain(..self.undo.len()-retain);
        self.undo.push_back(self.snapshot());
        self.redo.clear();
        self.revision+=1;
        self.version=self.revision;
        self.batch=None;
        self.stop_group();
        self.closers.clear();
        if let Some(history)=&mut self.line_changes {history.clear();}
        self.rope=next.rope;
        self.crlf=next.crlf;
        self.bom=next.bom;
        self.cursors=cursors;
        self.normalize();
        if let Some(parked)=other && let Some(companion)=&mut self.companion {
            companion.parked=parked;
            let right=companion.right;
            self.show_group(!right);
            self.normalize();
            self.show_group(right);
        }
        self.mark_saved();
    }

    pub fn undo(&mut self) {
        if !self.read_only
            && let Some(old) = self.undo.pop_back()
        {
            self.redo.push(self.snapshot());
            self.restore(old);
        }
    }
    pub fn redo(&mut self) {
        if !self.read_only
            && let Some(new) = self.redo.pop()
        {
            self.undo.push_back(self.snapshot());
            self.restore(new);
        }
    }
    fn stop_group(&mut self) {
        self.group = Group::Separate;
        self.columns.clear();
        self.match_word = false;
    }

    /// cursorCollection.ts merges empty cursors on the boundary of a
    /// selection but permits adjacent, non-empty ranges to coexist.
    fn normalize(&mut self) {
        self.validate_pairs();
        if self.cursors.len() <= 1 {
            return;
        }
        let mut sorted: Vec<_> = self.cursors.iter().copied().enumerate().collect();
        sorted.sort_unstable_by_key(|(_, c)| (c.start(), c.end()));
        let mut merged: Vec<(usize, Cursor)> = Vec::with_capacity(sorted.len());
        for (index, cursor) in sorted {
            if let Some((i, prev)) = merged.last_mut()
                && (cursor.start() < prev.end()
                    || (cursor.start() == prev.end() && (cursor.is_empty() || prev.is_empty())))
            {
                let (lo, hi) = (prev.start(), prev.end().max(cursor.end()));
                let direction = if index < *i || index == self.cursors.len() - 1 {
                    cursor
                } else {
                    *prev
                };
                *prev = if direction.head < direction.anchor {
                    Cursor {
                        anchor: hi,
                        head: lo,
                    }
                } else {
                    Cursor {
                        anchor: lo,
                        head: hi,
                    }
                };
                *i = index.min(*i);
            } else {
                merged.push((index, cursor));
            }
        }
        merged.sort_unstable_by_key(|(i, _)| *i);
        if merged.len() != self.cursors.len() {
            self.columns.clear();
        }
        self.cursors.clear();
        self.cursors
            .extend(merged.into_iter().map(|(_, c)| c).take(CURSOR_LIMIT));
    }

    fn validate_pairs(&mut self) {
        if self.closers.is_empty() {
            return;
        }
        // AutoClosedAction stops tracking a pair when the caret leaves it.
        // For multiple cursors, find an enclosed selection in document order.
        if self.cursors.len() == 1 {
            let c = self.primary();
            self.closers
                .retain(|&(end, start)| start < c.start() && c.end() <= end);
        } else {
            let mut sorted = self.cursors.clone();
            sorted.sort_unstable_by_key(|c| c.start());
            self.closers.retain(|&(end, start)| {
                let i = sorted.partition_point(|c| c.start() <= start);
                sorted.get(i).is_some_and(|c| c.end() <= end)
            });
        }
    }

    fn is_closer(&self, pos: usize) -> bool {
        self.closers
            .binary_search_by_key(&pos, |&(end, _)| end)
            .is_ok()
    }

    /// Batch edits in old coordinates and remap all cursors and auto-closed
    /// brackets together. Mapping is O(log edits) per tracked position.
    fn apply(&mut self, mut edits: Vec<Edit>, group: Group) {
        if self.read_only {
            return;
        }
        edits.retain(|e| !e.range.is_empty() || !e.text.is_empty());
        if edits.is_empty() {
            return;
        }
        edits.sort_by_key(|e| e.range.start);
        // Two cursors can request overlapping word or full-line deletions.
        edits.dedup_by(|right, left| {
            if right.range.start < left.range.end {
                debug_assert!(right.text.is_empty() && left.text.is_empty());
                left.range.end = left.range.end.max(right.range.end);
                true
            } else {
                false
            }
        });
        let (mut old, mut new) = (0, 0);
        for edit in &mut edits {
            let from = new + (edit.range.start - old);
            new = from + edit.text.chars().count();
            edit.result = from..new;
            old = edit.range.end;
        }
        if !group.joins(self.group) {
            if self.undo.len() == UNDO_LIMIT {
                self.undo.pop_front();
            }
            self.undo.push_back(self.snapshot());
        }
        self.redo.clear();
        self.revision += 1;
        self.version = self.revision;
        self.batch = None;
        self.stop_group();
        self.group = group;

        let prior = |pos| {
            edits
                .partition_point(|e| e.range.start <= pos)
                .checked_sub(1)
                .map(|i| &edits[i])
        };
        let remap =
            |pos| prior(pos).map_or(pos, |e| e.result.end + pos.saturating_sub(e.range.end));
        for c in &mut self.cursors {
            // Touching selections each collapse to their own replacement.
            *c = if let Some(e) = prior(c.start()).filter(|e| e.range == c.range()) {
                Cursor::at(e.result.end)
            } else {
                c.mapped(remap)
            };
        }
        if let Some(other)=&mut self.companion {
            for c in &mut other.parked {
                *c=c.mapped(remap);
            }
        }
        self.closers.retain_mut(|(end, start)| {
            let deleted = |p| prior(p).is_some_and(|e| p < e.range.end);
            if deleted(*start) || deleted(*end) {
                return false;
            }
            *start = remap(*start);
            *end = remap(*end);
            true
        });
        let lines = self.line_changes.as_ref().map(|_| {
            let first = self.rope.char_to_line(edits[0].range.start);
            let end = edits.last().unwrap().range.end;
            let before = if edits[0].range.start == end {
                first
            } else {
                self.rope.char_to_line(end)
            };
            (first, before, self.lines())
        });
        for e in edits.iter().rev() {
            if !e.range.is_empty() {
                self.rope.remove(e.range.clone());
            }
            if !e.text.is_empty() {
                self.rope.insert(e.range.start, &e.text);
            }
            if let Some((idx, cursor)) = e.caret {
                self.cursors[idx] = cursor.mapped(|p| e.result.start + p);
            }
            if e.auto_close {
                self.closers.push((e.result.end - 1, e.result.start));
            }
        }
        if let Some((first, before, total)) = lines {
            let after = before + self.lines() - total;
            let char_delta = new as isize - old as isize;
            let journal = self.line_changes.as_mut().unwrap();
            if journal.len() == 16 {
                journal.pop_front();
            }
            journal.push_back(LineChange {
                first,
                before,
                after,
                char_delta,
            });
        }
        self.closers.sort_unstable();
        self.normalize();
    }

    pub fn select(&mut self, anchor: usize, head: usize) {
        self.stop_group();
        self.cursors.truncate(1);
        self.cursors[0] = Cursor {
            anchor: anchor.min(self.len()),
            head: head.min(self.len()),
        };
        self.validate_pairs();
    }
    pub fn set_cursor(&mut self, pos: usize, extend: bool) {
        self.select(if extend { self.primary().anchor } else { pos }, pos);
    }
    pub fn add_cursor(&mut self, pos: usize) {
        self.stop_group();
        self.cursors.push(Cursor::at(pos.min(self.len())));
        self.normalize();
    }
    pub fn single_cursor(&mut self) {
        self.stop_group();
        self.cursors.truncate(1);
        self.validate_pairs();
    }
    pub fn select_all(&mut self) {
        self.select(0, self.len());
    }
    pub fn select_line(&mut self, row: usize) {
        self.select(self.start(row), self.start(row.saturating_add(1)));
    }
    pub fn select_word(&mut self, pos: usize) {
        let pos = pos.min(self.len());
        let word = self.rope.get_char(pos).is_some_and(is_word)
            || (pos > 0 && is_word(self.rope.char(pos - 1)));
        let Some(ch) = self
            .rope
            .get_char(pos)
            .filter(|c| *c != '\n')
            .or_else(|| word.then_some('a'))
        else {
            self.select(pos, pos);
            return;
        };
        let same = |c: &char| {
            *c != '\n' && is_word(*c) == word && (word || ch.is_whitespace() == c.is_whitespace())
        };
        let lo = pos - self.rope.chars_at(pos).reversed().take_while(same).count();
        let hi = pos + self.rope.chars_at(pos).take_while(same).count();
        self.select(lo, hi);
    }
    // cursorWordOperations.ts. Navigation may skip a single separator
    // (foo.bar). Deletion treats it as an independent word and never eats
    // the next identifier when joining two lines.
    fn word_step(&self, pos: usize, right: bool, delete: bool) -> usize {
        let mut chars = self.rope.chars_at(pos);
        if !right {
            chars.reverse();
        }
        let mut chars = chars.peekable();
        let mut n = 0;
        let crossed = chars.next_if_eq(&'\n').is_some();
        if crossed && delete && !right {
            return pos - 1;
        }
        if crossed {
            n += 1;
        }
        let space_start = n;
        while chars.next_if(|&c| c != '\n' && c.is_whitespace()).is_some() {
            n += 1;
        }
        let spaces = n - space_start;
        let target = |n| if right { pos + n } else { pos - n };
        if delete && (crossed || spaces > 1) {
            return target(n);
        }
        let Some(first) = chars.peek().copied().filter(|c| *c != '\n') else {
            return target(n);
        };
        let regular = is_word(first);
        let start = n;
        while chars
            .next_if(|&c| !c.is_whitespace() && is_word(c) == regular)
            .is_some()
        {
            n += 1;
        }
        if !delete && !regular && n - start == 1 && (right || self.cursors.len() == 1) {
            n += chars.take_while(|&c| is_word(c)).count();
        }
        target(n)
    }

    pub(crate) fn step(&self, pos: usize, right: bool, word: bool) -> usize {
        if word {
            return self.word_step(pos, right, false);
        }
        // Segment across rope nodes, even if an emoji sequence spans two chunks.
        let byte = self.rope.char_to_byte(pos);
        let mut gc = GraphemeCursor::new(byte, self.rope.len_bytes(), true);
        let mut offset = byte;
        loop {
            let (chunk, base, _, _) = self.rope.chunk_at_byte(offset);
            let result = if right {
                gc.next_boundary(chunk, base)
            } else {
                gc.prev_boundary(chunk, base)
            };
            match result {
                Ok(Some(i)) => return self.rope.byte_to_char(i),
                Ok(None) => return if right { self.len() } else { 0 },
                Err(GraphemeIncomplete::NextChunk) => offset = base + chunk.len(),
                Err(GraphemeIncomplete::PrevChunk) => offset = base - 1,
                Err(GraphemeIncomplete::PreContext(i)) => {
                    let (ctx, start, _, _) = self.rope.chunk_at_byte(i - 1);
                    gc.provide_context(&ctx[..i - start], start);
                }
                Err(GraphemeIncomplete::InvalidOffset) => unreachable!("invalid grapheme offset"),
            }
        }
    }
    fn move_each(&mut self, extend: bool, f: impl Fn(&Self, Cursor) -> usize) {
        self.stop_group();
        for i in 0..self.cursors.len() {
            let c = self.cursors[i];
            self.cursors[i] = c.moved(f(self, c), extend);
        }
        self.normalize();
    }
    pub fn move_left(&mut self, extend: bool, word: bool) {
        self.move_each(extend, |b, c| {
            if !extend && !c.is_empty() && !word {
                c.start()
            } else {
                b.step(c.head, false, word)
            }
        });
    }
    pub fn move_right(&mut self, extend: bool, word: bool) {
        self.move_each(extend, |b, c| {
            if !extend && !c.is_empty() && !word {
                c.end()
            } else {
                b.step(c.head, true, word)
            }
        });
    }
    pub fn home(&mut self, extend: bool) {
        self.move_each(extend, |b, c| {
            let row = b.rope.char_to_line(c.head);
            let line = b.line(row);
            let first = indentation(&line);
            let start = b.start(row);
            if c.head == start + first || first == line.len() {
                start
            } else {
                start + first
            }
        });
    }
    pub fn end(&mut self, extend: bool) {
        self.move_each(extend, |b, c| b.eol(b.rope.char_to_line(c.head)));
    }
    fn advance(&self, col: usize, ch: char) -> usize {
        let tab = self.tab_size.max(1);
        if ch == '\t' {
            col + tab - col % tab
        } else {
            col + ch.width().unwrap_or(0)
        }
    }
    fn visual_column(&self, pos: usize) -> usize {
        let from = self.start(self.rope.char_to_line(pos));
        self.rope
            .slice(from..pos)
            .chars()
            .fold(0, |x, c| self.advance(x, c))
    }
    fn at_column(&self, row: usize, col: usize) -> usize {
        let mut x = 0;
        let start = self.start(row);
        for (i, c) in self.rope.line(row).chars().enumerate() {
            let next = self.advance(x, c);
            if c == '\n' || next > col {
                return start + i;
            }
            x = next;
        }
        self.eol(row)
    }
    pub fn move_vertical(&mut self, delta: isize, extend: bool) {
        self.move_vertical_by(extend, |row| row.checked_add_signed(delta));
    }
    pub(crate) fn move_vertical_by(
        &mut self,
        extend: bool,
        target: impl Fn(usize) -> Option<usize>,
    ) {
        self.group = Group::Separate;
        self.match_word = false;
        if self.columns.len() != self.cursors.len() {
            self.columns = self
                .cursors
                .iter()
                .map(|c| self.visual_column(c.head))
                .collect();
        }
        for i in 0..self.cursors.len() {
            let c = self.cursors[i];
            let row = self.rope.char_to_line(c.head);
            let head = match target(row) {
                None => 0,
                Some(target) if target >= self.lines() => self.len(),
                Some(target) => self.at_column(target, self.columns[i]),
            };
            self.cursors[i] = c.moved(head, extend);
        }
        self.normalize();
    }
    /// Move selections away from newly folded text without making an edit.
    pub(crate) fn redirect_positions(&mut self, redirect: impl Fn(&Self, usize) -> usize) {
        let mut moved = false;
        for i in 0..self.cursors.len() {
            let c = self.cursors[i];
            let next = Cursor {
                anchor: redirect(self, c.anchor),
                head: redirect(self, c.head),
            };
            moved |= next.anchor != c.anchor || next.head != c.head;
            self.cursors[i] = next;
        }
        if moved {
            self.stop_group();
            self.normalize();
        }
    }
    pub fn add_vertical(&mut self, delta: isize) {
        self.add_vertical_by(|row| row.checked_add_signed(delta));
    }
    pub(crate) fn add_vertical_by(&mut self, target: impl Fn(usize) -> Option<usize>) {
        self.stop_group();
        let mut extra = vec![];
        for c in &self.cursors {
            let mut valid = true;
            let mut project = |pos| {
                let row = target(self.rope.char_to_line(pos));
                if let Some(row) = row.filter(|&row| row < self.lines()) {
                    self.at_column(row, self.visual_column(pos))
                } else {
                    valid = false;
                    pos
                }
            };
            let copy = Cursor {
                anchor: project(c.anchor),
                head: project(c.head),
            };
            if valid {
                extra.push(copy);
            }
        }
        self.cursors.extend(extra);
        self.normalize();
    }

    /// End each complete selected line at its EOL, but stop at the actual
    /// final selection column. A trailing newline does not add a cursor on
    /// the first unselected line.
    pub fn cursors_to_line_ends(&mut self) {
        let mut next = Vec::new();
        for cursor in self.cursors.iter().filter(|c| !c.is_empty()) {
            let first = self.rope.char_to_line(cursor.start());
            let (last, column) = self.row_col(cursor.end());
            for row in first..last {
                if next.len() == CURSOR_LIMIT {
                    break;
                }
                next.push(Cursor::at(self.eol(row)));
            }
            if next.len() == CURSOR_LIMIT {
                break;
            }
            if column > 0 {
                next.push(Cursor::at(cursor.end()));
            }
        }
        if !next.is_empty() {
            self.stop_group();
            self.cursors = next;
            self.normalize();
        }
    }

    /// Code - OSS Add Cursors to Top/Bottom projects the first selection's
    /// one-based UTF-16 columns onto every intervening line.
    pub fn cursors_to_edge(&mut self, bottom: bool) {
        let cursor = self.primary();
        let line = self.rope.char_to_line(cursor.start());
        let column = |at| {
            self.rope.char_to_utf16_cu(at)
                - self
                    .rope
                    .char_to_utf16_cu(self.start(self.rope.char_to_line(at)))
        };
        let anchor = column(cursor.start());
        let head = column(cursor.end());
        let count = (if bottom {
            self.lines() - line
        } else {
            line + 1
        })
        .min(CURSOR_LIMIT);
        let mut cursors = Vec::with_capacity(count);
        for i in 0..count {
            let row = if bottom { line + i } else { line - i };
            let start = self.start(row);
            let slice = self.rope.slice(start..self.eol(row));
            let offset =
                |units: usize| start + slice.utf16_cu_to_char(units.min(slice.len_utf16_cu()));
            cursors.push(Cursor {
                anchor: offset(anchor),
                head: offset(head),
            });
        }
        self.stop_group();
        self.cursors = cursors;
        self.normalize();
    }

    pub fn replace_range(&mut self, start: usize, end: usize, text: &str) {
        let from = start.min(end).min(self.len());
        let to = start.max(end).min(self.len());
        let text = lf(text);
        self.apply(vec![Edit::new(from..to, &*text)], Group::Separate);
        self.set_cursor(from + text.chars().count(), false);
    }
    pub fn replace_ranges(&mut self, mut edits: Vec<(Range<usize>, String)>) -> bool {
        if self.read_only {
            return false;
        }
        edits.sort_by_key(|(r, _)| (r.start, r.end));
        if edits
            .iter()
            .any(|(r, _)| r.start > r.end || r.end > self.len())
            || edits.windows(2).any(|p| p[0].0.end > p[1].0.start)
        {
            return false;
        }
        let edits = edits
            .into_iter()
            .map(|(r, s)| Edit::new(r, lf(&s)))
            .collect();
        self.apply(edits, Group::Separate);
        true
    }
    pub fn insert(&mut self, text: &str) {
        let text = lf(text);
        let edits = self
            .cursors
            .iter()
            .map(|c| Edit::new(c.range(), &*text))
            .collect();
        self.apply(edits, Group::Separate);
    }
    pub fn paste(&mut self, text: &str) {
        let text = lf(text);
        if self.cursors.len() > 1 {
            let lines = text.strip_suffix('\n').unwrap_or(&text).split('\n');
            if lines.clone().count() == self.cursors.len() {
                let mut cursors = self.cursors.clone();
                cursors.sort_by_key(|c| c.start());
                let edits = cursors
                    .into_iter()
                    .zip(lines)
                    .map(|(c, s)| Edit::new(c.range(), s))
                    .collect();
                self.apply(edits, Group::Separate);
                return;
            }
        }
        self.insert(&text);
    }
    pub fn type_text(&mut self, text: &str) {
        let mut chars = text.chars();
        let Some(ch) = chars.next() else {
            return;
        };
        if chars.next().is_some() || ch == '\r' || ch == '\n' {
            return self.insert(text);
        }
        let quote = matches!(ch, '\'' | '"' | '`');
        let previous = |pos: usize| pos.checked_sub(1).map(|p| self.rope.char(p));
        if self.cursors.iter().all(|c| {
            c.is_empty()
                && self.rope.get_char(c.head) == Some(ch)
                && self.is_closer(c.head)
                && !(quote && previous(c.head) == Some('\\'))
        }) {
            self.move_each(false, |_, c| c.head + 1);
            return;
        }
        let mut group = match ch {
            ' ' if matches!(self.group, Group::FirstSpace | Group::Spaces) => Group::Spaces,
            ' ' => Group::FirstSpace,
            _ => Group::Type,
        };
        let mut edits = Vec::with_capacity(self.cursors.len());
        for (i, c) in self.cursors.iter().copied().enumerate() {
            let mut e = Edit::new(c.range(), text);
            if let Some(close) = close_for(ch) {
                if !c.is_empty() {
                    let selected = self.rope.slice(c.range());
                    e.text = format!("{ch}{selected}{close}");
                    e.caret = Some((i, c.mapped(|p| 1 + p - c.start())));
                    group = Group::Separate;
                } else if self
                    .rope
                    .get_char(c.head)
                    .is_none_or(|x| x.is_whitespace() || ";:.,=)]}>".contains(x))
                    && !(quote && previous(c.head).is_some_and(|x| is_word(x) || x == '\\'))
                {
                    e.text.push(close);
                    e.caret = Some((i, Cursor::at(1)));
                    e.auto_close = true;
                    group = Group::Separate;
                }
            }
            edits.push(e);
        }
        self.apply(edits, group);
    }
    fn tab_text(&self, col: usize) -> String {
        let tab = self.tab_size.max(1);
        if self.spaces {
            " ".repeat(tab - col % tab)
        } else {
            "\t".to_owned()
        }
    }
    pub fn newline(&mut self) {
        let mut edits = vec![];
        for (i, c) in self.cursors.iter().copied().enumerate() {
            let (row, col) = self.row_col(c.start());
            let line = self.line(row);
            let indent = &line[..indentation(&line).min(col)];
            let open = c.start().checked_sub(1).map(|p| self.rope.char(p));
            let mut text = format!("\n{indent}");
            if let Some(ch) = open.filter(|x| "([{".contains(*x)) {
                text.push_str(&self.tab_text(0));
                if close_for(ch) == self.rope.get_char(c.end()) {
                    text.push('\n');
                    text.push_str(indent);
                }
            }
            let target = 1 + text[1..].split('\n').next().unwrap().len();
            let mut e = Edit::new(c.range(), text);
            e.caret = Some((i, Cursor::at(target)));
            edits.push(e);
        }
        self.apply(edits, Group::Separate);
    }
    fn remove(&mut self, right: bool, word: bool) {
        let mut group = if right {
            Group::Delete
        } else {
            Group::Backspace
        };
        let mut edits = vec![];
        for c in &self.cursors {
            let p = c.head;
            let mut range = c.range();
            if c.is_empty() {
                if !right
                    && p > 0
                    && self.is_closer(p)
                    && close_for(self.rope.char(p - 1)) == self.rope.get_char(p)
                {
                    range = p - 1..p + 1;
                    group = Group::Separate;
                } else {
                    let mut to = if word {
                        self.word_step(p, right, true)
                    } else {
                        self.step(p, right, false)
                    };
                    if !right && !word && p > 0 && self.rope.char(p - 1) == ' ' {
                        let (row, col) = self.row_col(p);
                        if col > 0
                            && self
                                .rope
                                .slice(p - col..p)
                                .chars()
                                .all(|ch| ch == ' ' || ch == '\t')
                        {
                            let tab = self.tab_size.max(1);
                            let stop = (self.visual_column(p) - 1) / tab * tab;
                            to = self.at_column(row, stop);
                        }
                    }
                    range = p.min(to)..p.max(to);
                }
            }
            if self.rope.char_to_line(range.start) != self.rope.char_to_line(range.end) {
                group = Group::Separate;
            }
            edits.push(Edit::new(range, ""));
        }
        self.apply(edits, group);
    }
    pub fn backspace(&mut self, word: bool) {
        self.remove(false, word);
    }
    pub fn delete(&mut self, word: bool) {
        self.remove(true, word);
    }

    pub fn selected_text(&self) -> String {
        self.rope.slice(self.primary().range()).to_string()
    }
    pub fn copy(&self) -> String {
        let mut cursors = self.cursors.clone();
        cursors.sort_by_key(|c| c.start());
        let mut parts = vec![];
        let mut last_line = None;
        for c in cursors {
            if c.is_empty() {
                let row = self.rope.char_to_line(c.head);
                if last_line != Some(row) {
                    parts.push(self.line(row));
                }
                last_line = Some(row);
            } else {
                parts.push(self.rope.slice(c.range()).to_string());
            }
        }
        let mut text = parts.join("\n");
        if self.cursors.iter().all(|c| c.is_empty()) {
            text.push('\n');
        }
        text
    }
    fn line_deletion(&self, first: usize, last: usize) -> Range<usize> {
        if last == self.lines() - 1 {
            self.start(first).saturating_sub(1)..self.len()
        } else {
            self.start(first)..self.start(last + 1)
        }
    }
    pub fn cut(&mut self) -> String {
        let text = self.copy();
        let mut edits = vec![];
        for c in &self.cursors {
            let row = self.rope.char_to_line(c.head);
            let range = if c.is_empty() {
                self.line_deletion(row, row)
            } else {
                c.range()
            };
            edits.push(Edit::new(range, ""));
        }
        self.apply(edits, Group::Separate);
        text
    }

    fn rows(&self, c: Cursor) -> (usize, usize) {
        let first = self.rope.char_to_line(c.start());
        let (last, col) = self.row_col(c.end());
        (first, last - usize::from(last > first && col == 0))
    }
    fn blocks(&self) -> Vec<(usize, usize)> {
        let mut blocks: Vec<_> = self.cursors.iter().map(|&c| self.rows(c)).collect();
        blocks.sort_unstable();
        blocks.dedup_by(|right, left| {
            if right.0 <= left.1 + 1 {
                left.1 = left.1.max(right.1);
                true
            } else {
                false
            }
        });
        blocks
    }
    pub fn indent(&mut self, outdent: bool) {
        let mut edits = vec![];
        if !outdent && self.cursors.iter().all(|c| c.is_empty()) {
            for c in &self.cursors {
                edits.push(Edit::new(
                    c.range(),
                    self.tab_text(self.visual_column(c.head)),
                ));
            }
        } else {
            for (first, last) in self.blocks() {
                for row in first..=last {
                    let start = self.start(row);
                    let line = self.line(row);
                    let n = indentation(&line);
                    if outdent && n > 0 {
                        let tab = self.tab_size.max(1);
                        let x = self.visual_column(start + n);
                        let stop = (x - 1) / tab * tab;
                        edits.push(Edit::new(self.at_column(row, stop)..start + n, ""));
                    } else if !outdent && !line.is_empty() {
                        edits.push(Edit::new(
                            start..start,
                            self.tab_text(self.visual_column(start + n)),
                        ));
                    }
                }
            }
        }
        self.apply(edits, Group::Separate);
    }
    pub fn toggle_comment(&mut self, prefix: &str) {
        let prefix = prefix.trim_end();
        if prefix.is_empty() {
            return;
        }
        let mut edits = vec![];
        for (first, last) in self.blocks() {
            let lines: Vec<_> = (first..=last)
                .map(|row| (self.start(row), self.line(row)))
                .filter(|(_, line)| first == last || !line.trim().is_empty())
                .collect();
            let remove = lines
                .iter()
                .all(|(_, line)| line[indentation(line)..].starts_with(prefix));
            let common = lines
                .iter()
                .map(|(_, line)| indentation(line))
                .min()
                .unwrap_or(0);
            for (start, line) in lines {
                if remove {
                    let indent = indentation(&line);
                    let space = line[indent + prefix.len()..].starts_with(' ');
                    let end = start + indent + prefix.chars().count() + usize::from(space);
                    edits.push(Edit::new(start + indent..end, ""));
                } else {
                    let at = start + common;
                    edits.push(Edit::new(at..at, format!("{prefix} ")));
                }
            }
        }
        self.apply(edits, Group::Separate);
    }
    pub fn delete_lines(&mut self) {
        let blocks = self.blocks();
        let mut removed = 0;
        let mut targets = vec![];
        let mut edits = vec![];
        for (first, last) in blocks {
            let col = self
                .cursors
                .iter()
                .find(|&&c| self.rows(c).0 == first)
                .map_or(0, |c| self.row_col(c.start()).1);
            targets.push((first - removed, col));
            removed += 1 + last - first;
            edits.push(Edit::new(self.line_deletion(first, last), ""));
        }
        self.apply(edits, Group::Separate);
        self.cursors = targets
            .into_iter()
            .map(|(row, col)| Cursor::at(self.pos(row.min(self.lines() - 1), col)))
            .collect();
        self.normalize();
    }
    pub fn move_lines(&mut self, down: bool) {
        self.shift_lines(down, false);
    }
    pub fn duplicate_lines(&mut self, down: bool) {
        self.shift_lines(down, true);
    }

    fn shift_lines(&mut self, down: bool, duplicate: bool) {
        let mut edits = vec![];
        let mut shifts = vec![];
        let mut inserted = 0;
        let blocks = self.blocks();
        for &(first, last) in &blocks {
            let (lo, hi) = (self.start(first), self.eol(last));
            let lines = self.rope.slice(lo..hi);
            let mut delta = 0;
            if duplicate {
                let height = last + 1 - first;
                delta = (inserted + if down { height } else { 0 }) as isize;
                inserted += height;
                edits.push(Edit::new(hi..hi, format!("\n{lines}")));
            } else if down && last + 1 < self.lines() {
                let next = self.line(last + 1);
                edits.push(Edit::new(
                    lo..self.eol(last + 1),
                    format!("{next}\n{lines}"),
                ));
                delta = 1;
            } else if !down && first > 0 {
                let prev = self.line(first - 1);
                edits.push(Edit::new(
                    self.start(first - 1)..hi,
                    format!("{lines}\n{prev}"),
                ));
                delta = -1;
            }
            shifts.push(delta);
        }
        if edits.is_empty() {
            return;
        }
        let mut targets = vec![];
        for &c in &self.cursors {
            let first = self.rows(c).0;
            let block = blocks.partition_point(|&(start, _)| start <= first) - 1;
            let shift = |p| {
                let (row, col) = self.row_col(p);
                (row.saturating_add_signed(shifts[block]), col)
            };
            targets.push((shift(c.anchor), shift(c.head)));
        }
        self.apply(edits, Group::Separate);
        self.cursors = targets
            .into_iter()
            .map(|((a, b), (x, y))| Cursor {
                anchor: self.pos(a, b),
                head: self.pos(x, y),
            })
            .collect();
        self.normalize();
    }

    pub(crate) fn pattern(query: &str, case: bool, regex: bool) -> Option<Regex> {
        if query.is_empty() {
            return None;
        }
        let pattern = if regex {
            query.to_owned()
        } else {
            regex::escape(&lf(query))
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!case)
            .multi_line(true)
            .build()
            .ok()
    }
    // textModelSearch.ts permits punctuation at either edge of a whole word.
    fn word_boundary(s: &str, m: regex::Match<'_>) -> bool {
        let before = s[..m.start()].chars().next_back();
        let after = s[m.end()..].chars().next();
        let left =
            !before.is_some_and(is_word) || m.as_str().chars().next().is_some_and(|c| !is_word(c));
        let right = !after.is_some_and(is_word)
            || m.as_str().chars().next_back().is_some_and(|c| !is_word(c));
        left && right
    }
    pub fn find_all(
        &self,
        query: &str,
        case: bool,
        whole_word: bool,
        regex: bool,
    ) -> Vec<Range<usize>> {
        let Some(pattern) = Self::pattern(query, case, regex) else {
            return vec![];
        };
        let text = self.text();
        let mut offset = 0;
        let mut chars = 0;
        pattern
            .find_iter(&text)
            .filter(|m| !whole_word || Self::word_boundary(&text, *m))
            .map(|m| {
                let start = chars + text[offset..m.start()].chars().count();
                chars = start + m.as_str().chars().count();
                offset = m.end();
                start..chars
            })
            .collect()
    }
    /// Validate that the selected match is still current, including regex
    /// anchors and word boundaries that depend on the surrounding text.
    pub fn replace_match(
        &mut self,
        range: Range<usize>,
        query: &str,
        replacement: &str,
        case: bool,
        regex: bool,
    ) -> bool {
        let Some(pattern) = Self::pattern(query, case, regex) else {
            return false;
        };
        if range.start > range.end || range.end > self.len() {
            return false;
        }
        let bytes = self.rope.char_to_byte(range.start)..self.rope.char_to_byte(range.end);
        let text = self.text();
        let Some(captures) = pattern.captures_at(&text, bytes.start) else {
            return false;
        };
        if captures.get(0).unwrap().range() != bytes {
            return false;
        }
        let mut value = String::new();
        if regex {
            expand_replacement(replacement, &captures, &mut value);
        } else {
            value.push_str(replacement);
        }
        self.replace_range(range.start, range.end, &value);
        true
    }

    pub fn replace_all(
        &mut self,
        query: &str,
        replacement: &str,
        case: bool,
        whole_word: bool,
        regex: bool,
    ) -> usize {
        let Some(pattern) = Self::pattern(query, case, regex) else {
            return 0;
        };
        let text = self.text();
        let mut edits = vec![];
        for captures in pattern.captures_iter(&text) {
            let m = captures.get(0).unwrap();
            if whole_word && !Self::word_boundary(&text, m) {
                continue;
            }
            let mut value = String::new();
            if regex {
                expand_replacement(replacement, &captures, &mut value);
            } else {
                value.push_str(replacement);
            }
            edits.push(Edit::new(
                self.rope.byte_to_char(m.start())..self.rope.byte_to_char(m.end()),
                lf(&value),
            ));
        }
        let count = edits.len();
        self.apply(edits, Group::Separate);
        count
    }
    fn prepare_occurrences(&mut self) -> String {
        if self.primary().is_empty() {
            self.select_word(self.primary().head);
            self.match_word = true;
        }
        self.group = Group::Separate;
        self.columns.clear();
        self.selected_text()
    }
    pub fn select_next(&mut self) {
        self.select_occurrence(false, false);
    }
    pub fn select_occurrence(&mut self, previous: bool, move_last: bool) {
        let first = self.primary().is_empty();
        let query = self.prepare_occurrences();
        if first || query.is_empty() || (!move_last && self.cursors.len() >= CURSOR_LIMIT) {
            return;
        }
        let matches = self.find_all(&query, true, self.match_word, false);
        let last = *self.cursors.last().unwrap();
        let mut taken: Vec<_> = self.cursors.iter().map(|c| c.range()).collect();
        taken.sort_by_key(|r| r.start);
        let free = |m: &&Range<usize>| {
            let i = taken.partition_point(|r| r.end <= m.start);
            taken.get(i).is_none_or(|r| r.start >= m.end)
        };
        let found = if previous {
            let index = matches.partition_point(|m| m.end <= last.start());
            matches[..index]
                .iter()
                .rev()
                .chain(matches[index..].iter().rev())
                .find(free)
        } else {
            let index = matches.partition_point(|m| m.start < last.end());
            matches[index..].iter().chain(&matches[..index]).find(free)
        };
        if let Some(m) = found {
            let cursor = Cursor {
                anchor: m.start,
                head: m.end,
            };
            if move_last {
                *self.cursors.last_mut().unwrap() = cursor;
            } else {
                self.cursors.push(cursor);
            }
        }
    }
    pub fn select_all_occurrences(&mut self) {
        let query = self.prepare_occurrences();
        let current = self.primary().range();
        let mut matches = self.find_all(&query, true, self.match_word, false);
        if matches.is_empty() {
            return;
        }
        if let Some(i) = matches.iter().position(|m| *m == current) {
            matches.rotate_left(i);
        }
        self.cursors = matches
            .into_iter()
            .take(CURSOR_LIMIT)
            .map(|m| Cursor {
                anchor: m.start,
                head: m.end,
            })
            .collect();
    }
}

/// VS Code contrib/find/browser/replacePattern.ts. "$1x" is capture one
/// followed by x, unlike the longest-name substitution in Regex::replace.
pub(crate) fn expand_replacement(
    template: &str,
    captures: &regex::Captures<'_>,
    output: &mut String,
) {
    let mut chars = template.chars().peekable();
    let mut cases = VecDeque::new();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('\\', Some(escape @ ('\\' | 't' | 'n' | 'l' | 'L' | 'u' | 'U'))) => {
                chars.next();
                match escape {
                    '\\' => output.push('\\'),
                    't' => output.push('\t'),
                    'n' => output.push('\n'),
                    _ => cases.push_back(escape),
                }
            }
            ('$', Some('$')) => {
                chars.next();
                output.push('$');
            }
            ('$', Some(digit @ ('0'..='9' | '&'))) => {
                let mut index = digit.to_digit(10).unwrap_or(0) as usize;
                if index >= captures.len() {
                    output.push('$');
                    continue;
                }
                chars.next();
                if index != 0
                    && let Some(n) = chars.peek().and_then(|d| d.to_digit(10))
                {
                    let double = 10 * index + n as usize;
                    if double < captures.len() {
                        chars.next();
                        index = double;
                    }
                }
                let capture = captures.get(index).map_or("", |m| m.as_str());
                if cases.is_empty() {
                    output.push_str(capture);
                } else {
                    for ch in capture.chars() {
                        match cases.front() {
                            Some('u' | 'U') => output.extend(ch.to_uppercase()),
                            Some('l' | 'L') => output.extend(ch.to_lowercase()),
                            _ => output.push(ch),
                        }
                        if matches!(cases.front(), Some('u' | 'l')) {
                            cases.pop_front();
                        }
                    }
                    cases.clear();
                }
            }
            _ => output.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_model_from_string() {
        // editor/test/common/model/textModel.test.ts
        let b = Buffer::new("Hello,\r\ndear friend\nHow\rare\r\nyou?");
        assert!(b.crlf);
        assert_eq!(b.text(), "Hello,\ndear friend\nHow\nare\nyou?");
        assert_eq!(b.lines(), 5);
        let text = "\u{feff}Zürich\r\n東京\r\n";
        let b = Buffer::new(text);
        assert_eq!(b.encoded(), text);
        assert_eq!(b.line(1), "東京");
        assert_eq!(b.line(2), "");
        assert_eq!(b.pos(0, usize::MAX), 6);
        assert_eq!(b.pos(usize::MAX, 0), b.len());
        assert_eq!(b.row_col(8), (1, 1));
        assert_eq!(b.row_col(b.len()), (2, 0));
    }
    #[test]
    fn guess_tabs_spaces_and_alignment() {
        // Adapted from textModel.test.ts testGuessIndentation.
        assert_eq!(guess_indentation("x\nx\nx", false, 7), (false, 7));
        assert_eq!(guess_indentation("\tx\nx\nx", true, 4), (false, 4));
        assert_eq!(guess_indentation("  x\nx\nx", false, 4), (true, 2));
        let mixed = "\tx\n  x\n\tx\n  x";
        assert_eq!(guess_indentation(mixed, false, 4), (false, 4));
        assert_eq!(guess_indentation(mixed, true, 4), (true, 2));
        assert_eq!(
            guess_indentation("const a = 1,\n      b = 2;", true, 4),
            (true, 4)
        );
        assert_eq!(
            guess_indentation("x\n    a\nx\n    b\n      c\n    d", true, 4),
            (true, 2)
        );
    }
    #[test]
    fn moves_over_extended_graphemes_and_rope_chunks() {
        let text = "a".repeat(12_000);
        let cluster = "🚴🏾‍♀️";
        let mut b = Buffer::new(&format!("{text}{}e\u{301}", cluster.repeat(90)));
        b.set_cursor(text.len(), false);
        for n in 1..=90 {
            b.move_right(false, false);
            assert_eq!(b.primary().head, text.len() + n * cluster.chars().count());
        }
        b.move_right(false, false);
        assert_eq!(b.primary().head, b.len());
        b.backspace(false);
        for _ in 1..=90 {
            b.backspace(false);
        }
        assert_eq!(b.text(), text);
    }
    #[test]
    fn line_end_multicursors_respect_selection_boundaries_and_empty_lines() {
        let mut b = Buffer::new("one\n\nthree\nlast");
        b.select(8, 2);
        b.cursors_to_line_ends();
        assert_eq!(b.cursors, [Cursor::at(3), Cursor::at(4), Cursor::at(8)]);
        b.insert("!");
        assert_eq!(b.text(), "one!\n!\nthr!ee\nlast");
        b.undo();
        b.select(0, b.start(3));
        b.cursors_to_line_ends();
        assert_eq!(b.cursors, [Cursor::at(3), Cursor::at(4), Cursor::at(10)]);
        b.set_cursor(2, false);
        b.cursors_to_line_ends();
        assert_eq!(b.cursors, [Cursor::at(2)]);
    }

    #[test]
    fn edge_cursors_project_utf16_columns_without_splitting_surrogate_pairs() {
        let mut b = Buffer::new("abcd\n\u{1f642}xyz\nab\n\u{1f642}yz\n\n");
        b.select(6, 7);
        b.cursors_to_edge(false);
        assert_eq!(b.cursors[0].range(), 6..7);
        assert_eq!(b.cursors[1].range(), 2..3);
        b.single_cursor();
        b.cursors_to_edge(true);
        assert_eq!(b.cursors.len(), 5);
        assert_eq!(b.cursors[1].range(), 12..12);
        assert_eq!(b.cursors[2].range(), 14..15);
        assert_eq!(b.cursors[4], Cursor::at(b.len()));
        b.set_cursor(1, false);
        b.cursors_to_edge(true);
        assert_eq!(b.cursors[1], Cursor::at(5));
        assert_eq!(b.cursors[3], Cursor::at(13));
        let mut large = Buffer::new(&"a\n".repeat(CURSOR_LIMIT + 100));
        large.cursors_to_edge(true);
        assert_eq!(large.cursors.len(), CURSOR_LIMIT);
    }

    #[test]
    fn previous_and_move_last_wrap_skip_taken_and_keep_word_matching() {
        let mut b = Buffer::new("a alias a a a");
        b.select_occurrence(true, false);
        assert_eq!(b.primary().range(), 0..1);
        b.select_occurrence(true, false);
        assert_eq!(b.cursors[1].range(), 12..13);
        b.select_occurrence(false, true);
        assert_eq!(b.cursors[1].range(), 8..9);
        b.select_occurrence(false, false);
        assert_eq!(b.cursors[2].range(), 10..11);
        b.select_occurrence(true, true);
        assert_eq!(b.cursors[2].range(), 12..13);
        b.select_occurrence(true, false);
        assert_eq!(b.cursors[3].range(), 10..11);
        b.select_next();
        assert_eq!(b.cursors.len(), 4);
        b.insert("x");
        assert_eq!(b.text(), "x alias x x x");
        b.undo();
        assert_eq!(b.text(), "a alias a a a");
        assert_eq!(b.cursors.len(), 4);
    }

    #[test]
    fn cursor_collection_and_multi_paste() {
        let mut b = Buffer::new("abc\ndef");
        b.set_cursor(5, false);
        b.add_cursor(1);
        b.add_cursor(1);
        assert_eq!(b.cursors.len(), 2);
        b.paste("α\r\nβ\r\n");
        assert_eq!(b.text(), "aαbc\ndβef");
        assert_eq!(b.primary(), Cursor::at(7));
        b.undo();
        assert_eq!(b.text(), "abc\ndef");
        assert_eq!(b.primary(), Cursor::at(5));
        assert!(!b.dirty());
        b.redo();
        assert!(b.dirty());
        b.mark_saved();
        b.undo();
        assert!(b.dirty());
        b.redo();
        assert!(!b.dirty());
        b.undo();
        b.type_text("z");
        b.redo();
        assert_eq!(b.text(), "azbc\ndzef");
    }
    #[test]
    fn adjacent_selections_are_distinct() {
        let mut b = Buffer::new("xxxx");
        b.select(1, 2);
        b.select_all_occurrences();
        assert_eq!(b.cursors.len(), 4);
        b.type_text("a");
        b.type_text("b");
        assert_eq!(b.text(), "abababab");
        assert_eq!(b.primary(), Cursor::at(4));
        b.undo();
        assert_eq!(b.text(), "xxxx");
    }
    #[test]
    fn typing_undo_and_save_boundaries() {
        let mut b = Buffer::new("");
        for ch in ["a", "b", " ", "c", "d"] {
            b.type_text(ch);
        }
        b.undo();
        assert_eq!(b.text(), "ab");
        b.redo();
        b.mark_saved();
        b.type_text("e");
        b.undo();
        assert_eq!(b.text(), "ab cd");
        assert!(!b.dirty());
    }
    #[test]
    fn autoclose_only_tracks_inserted_delimiters() {
        let mut b = Buffer::new("()");
        b.set_cursor(1, false);
        b.backspace(false);
        assert_eq!(b.text(), ")");
        let mut b = Buffer::new("");
        b.type_text("{");
        b.type_text("(");
        b.backspace(false);
        assert_eq!(b.text(), "{}");
        b.newline();
        assert_eq!(b.text(), "{\n    \n}");
        assert_eq!(b.row_col(b.primary().head), (1, 4));
        b.backspace(false);
        assert_eq!(b.text(), "{\n\n}");
        b.set_cursor(b.len() - 1, false);
        b.type_text("}");
        assert_eq!(b.primary().head, b.len());
        assert_eq!(b.text(), "{\n\n}");
        b.select(1, 0);
        b.type_text("\"");
        assert_eq!(b.selected_text(), "{");
        assert_eq!(b.primary(), Cursor { anchor: 2, head: 1 });
    }
    #[test]
    fn word_select_and_replace() {
        let mut b = Buffer::new("ab aba abb ab");
        b.set_cursor(1, false);
        b.select_next();
        b.select_next();
        b.select_next();
        assert_eq!(b.cursors.len(), 2);
        b.type_text("á");
        assert_eq!(b.text(), "á aba abb á");
        b.undo();
        assert_eq!(b.replace_all("a(b+)", "$1o", true, false, true), 4);
        assert_eq!(b.text(), "bo boa bbo bo");
        b.undo();
        assert_eq!(b.text(), "ab aba abb ab");
        assert!(b.find_all("(", false, false, true).is_empty());
    }
    #[test]
    fn word_navigation_and_deletion_use_different_stops() {
        let mut b = Buffer::new("one.two   three\n    four");
        b.move_right(false, true);
        assert_eq!(b.primary().head, 3);
        b.move_right(false, true);
        assert_eq!(b.primary().head, 7);
        b.delete(true);
        assert_eq!(b.text(), "one.twothree\n    four");
        b.end(false);
        b.delete(true);
        assert_eq!(b.text(), "one.twothreefour");
        b.set_cursor(4, false);
        b.backspace(true);
        assert_eq!(b.text(), "onetwothreefour");
    }

    #[test]
    fn leaving_the_pair_cancels_special_backspace() {
        let mut b = Buffer::new("");
        b.type_text("(");
        b.move_right(false, false);
        b.move_left(false, false);
        b.backspace(false);
        assert_eq!(b.text(), ")");
    }
    #[test]
    fn single_replace_validates_anchors_and_expands_captures() {
        let mut b = Buffer::new("one foo\nfooß\nfoo");
        assert!(!b.replace_match(4..7, "^foo", "bar", true, true));
        assert!(b.replace_match(8..12, "^(foo)(ß)", r"\u$1\U$2\t$$ $&", true, true));
        assert_eq!(b.text(), "one foo\nFooSS\t$ fooß\nfoo");
        b.undo();
        assert!(b.replace_match(4..7, "FOO", "$0", false, false));
        assert_eq!(b.text(), "one $0\nfooß\nfoo");
    }
    #[test]
    fn simultaneous_edits_are_validated_first() {
        let mut b = Buffer::new("aβcde");
        assert!(!b.replace_ranges(vec![(0..2, "p".into()), (1..3, "q".into())]));
        assert_eq!(b.revision, 0);
        assert!(b.replace_ranges(vec![(4..5, "δ".into()), (0..2, "p".into())]));
        assert_eq!(b.text(), "pcdδ");
        b.undo();
        assert_eq!(b.text(), "aβcde");
    }
    #[test]
    fn lines_indent_and_comment() {
        let mut b = Buffer::new("a\n  b\n  c\nd");
        b.select(2, 10);
        b.indent(false);
        assert_eq!(b.text(), "a\n    b\n    c\nd");
        b.toggle_comment("//");
        assert_eq!(b.text(), "a\n    // b\n    // c\nd");
        b.toggle_comment("//");
        b.indent(true);
        assert_eq!(b.text(), "a\n  b\n  c\nd");
        b.move_lines(false);
        assert_eq!(b.text(), "  b\n  c\na\nd");
        b.duplicate_lines(true);
        assert_eq!(b.text(), "  b\n  c\n  b\n  c\na\nd");
        b.delete_lines();
        assert_eq!(b.text(), "  b\n  c\na\nd");
        b.set_cursor(b.len(), false);
        assert_eq!(b.cut(), "d\n");
        assert_eq!(b.text(), "  b\n  c\na");
    }
    #[test]
    fn vertical_movement_preserves_columns() {
        let mut b = Buffer::new("    a\nx\n\tb");
        b.home(false);
        assert_eq!(b.primary().head, 4);
        b.move_vertical(1, false);
        assert_eq!(b.row_col(b.primary().head), (1, 1));
        b.move_vertical(1, false);
        assert_eq!(b.row_col(b.primary().head), (2, 1));
        b.end(false);
        b.add_vertical(-1);
        b.insert("!");
        assert_eq!(b.text(), "    a\nx!\n\tb!");
    }
}
