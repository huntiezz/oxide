//! Document folds are inclusive logical row ranges. Only their interiors
//! disappear. Layout, hit-testing and scrollbars use a reversible projection
//! over the outermost collapsed regions, so untouched text stays in the rope.
//! Based on the indentation and marker behavior of Code - OSS (MIT),
//! src/vs/editor/contrib/folding/browser/indentRangeProvider.ts.
use crate::buffer::{Buffer, LineChange};
use eframe::egui::Context;
use ropey::Rope;
use std::{
    cmp::Reverse,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};

const MAX_REGIONS: usize = 20_000;
const MAX_PENDING: usize = 512;
const DEBOUNCE: f64 = 0.16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Indent,
    Brace,
    Imports,
    Comment,
    Heading,
    Marker,
    Manual,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region {
    first: usize,
    last: usize,
    kind: Kind,
}
impl Region {
    fn rebase(&mut self, delta: LineChange) -> bool {
        if self.last < delta.first {
            return true;
        }
        if self.first > delta.before {
            self.first = self.first - delta.before + delta.after;
            self.last = self.last - delta.before + delta.after;
            return true;
        }
        // A manual fold is user-owned and can expand or contract with
        // edits inside it without changing either endpoint's identity.
        if self.kind == Kind::Manual && delta.first >= self.first && delta.before <= self.last {
            self.last = self.last - delta.before + delta.after;
            return self.last > self.first;
        }
        // A changed hidden region must be revealed before the next paint.
        // Ordinary typing on an unchanged header can leave the fold closed.
        delta.first == self.first && delta.before == self.first && delta.after == self.first
    }
}
#[derive(Debug)]
struct Block {
    region: Region,
    parent: Option<usize>,
    depth: usize,
}
#[derive(Default)]
struct Scanner {
    regions: Vec<Region>,
    indents: Vec<(usize, usize)>,
    braces: Vec<(char, usize)>,
    markers: Vec<usize>,
    headings: Vec<(usize, usize)>,
    fence: Option<(char, usize, usize)>,
    comment: Option<(&'static str, usize)>,
    run: Option<(Kind, usize, usize)>,
}
impl Scanner {
    fn push(&mut self, first: usize, last: usize, kind: Kind) {
        if first < last && self.regions.len() < MAX_REGIONS * 2 {
            self.regions.push(Region { first, last, kind });
        }
    }
    fn finish_run(&mut self, at: usize) {
        if let Some((kind, _, start)) = self.run.take() {
            self.push(start, at.saturating_sub(1), kind);
        }
    }
    fn marker(s: &str) -> Option<bool> {
        let mut line = s;
        for prefix in ["//", "--", "/*", "<!--", ";"] {
            if let Some(body) = s.strip_prefix(prefix) {
                line = body.trim_start();
                break;
            }
        }
        if let Some(rest) = line.strip_prefix('#') {
            line = rest.trim_start();
        } else if line == s {
            return None;
        }
        let token = line.split(|c: char| !c.is_ascii_alphabetic()).next()?;
        if token.eq_ignore_ascii_case("region") {
            Some(true)
        } else if token.eq_ignore_ascii_case("endregion") {
            Some(false)
        } else {
            None
        }
    }
    fn markdown(&mut self, s: &str, n: usize) {
        let Some(first) = s.chars().next() else {
            return;
        };
        if let Some((ch, count, at)) = self.fence {
            if ch == first
                && s.chars().take_while(|c| *c == ch).count() >= count
                && s.trim_matches(ch).trim().is_empty()
            {
                self.push(at, n, Kind::Brace);
                self.fence = None;
            }
        } else if matches!(first, '~' | '\u{0060}') {
            let count = s.chars().take_while(|c| *c == first).count();
            if count >= 3 {
                self.fence = Some((first, count, n));
            }
        } else if first == '#' {
            let depth = s.bytes().take_while(|c| *c == b'#').count();
            if depth > 6 || !s[depth..].starts_with(char::is_whitespace) {
                return;
            }
            while self
                .headings
                .last()
                .is_some_and(|(level, _)| *level >= depth)
            {
                let (_, start) = self.headings.pop().unwrap();
                self.push(start, n.saturating_sub(1), Kind::Heading);
            }
            self.headings.push((depth, n));
        }
    }
    fn indent(&mut self, indent: usize, n: usize, previous: Option<(usize, usize)>, offside: bool) {
        while self
            .indents
            .last()
            .is_some_and(|(level, _)| indent <= *level)
        {
            let (_, start) = self.indents.pop().unwrap();
            let last = if offside {
                previous.map_or(start, |(_, n)| n)
            } else {
                n.saturating_sub(1)
            };
            self.push(start, last, Kind::Indent);
        }
        if let Some((prev, row)) = previous
            && indent > prev
            && self.indents.len() < MAX_PENDING
        {
            self.indents.push((prev, row));
        }
    }
    fn code(&mut self, s: &str, indent: usize, n: usize, hash_comments: bool, luau: bool) {
        if let Some((end, start)) = self.comment {
            if s.contains(end) {
                self.push(start, n, Kind::Comment);
                self.comment = None;
            }
            return;
        }
        if let Some(start) = Self::marker(s) {
            self.finish_run(n);
            if start {
                if self.markers.len() < MAX_PENDING {
                    self.markers.push(n);
                }
            } else if let Some(first) = self.markers.pop() {
                self.push(first, n, Kind::Marker);
            }
            return;
        }
        for (start, end) in [("/*", "*/"), ("<!--", "-->"), ("--[[", "]]")] {
            if let Some(tail) = s.strip_prefix(start)
                && !tail.contains(end)
            {
                self.finish_run(n);
                self.comment = Some((end, n));
                return;
            }
        }
        let kind = if s.starts_with("//")
            || (hash_comments && s.starts_with('#'))
            || (luau && s.starts_with("--"))
        {
            Some(Kind::Comment)
        } else if ["import ", "use ", "pub use ", "#include ", "from "]
            .iter()
            .any(|prefix| s.starts_with(prefix))
        {
            Some(Kind::Imports)
        } else {
            None
        };
        if !self
            .run
            .is_some_and(|(k, level, _)| Some(k) == kind && level == indent)
        {
            self.finish_run(n);
            if let Some(k) = kind {
                self.run = Some((k, indent, n));
            }
        }
        if kind == Some(Kind::Comment) {
            return;
        }
        // Unindented brace bodies are legal Rust and JavaScript. Match only
        // standalone edge delimiters to avoid folding arbitrary string data.
        if let Some(&(end, start)) = self.braces.last()
            && s.starts_with(end)
        {
            self.braces.pop();
            self.push(start, n.saturating_sub(1), Kind::Brace);
        }
        if self.braces.len() < MAX_PENDING {
            let close = match s.as_bytes().last() {
                Some(b'{') => '}',
                Some(b'[') => ']',
                Some(b'(') => ')',
                _ => return,
            };
            self.braces.push((close, n));
        }
    }
}
fn scan(rope: &Rope, tab: usize, ext: &str) -> Vec<Block> {
    scan_until(rope, tab, ext, &AtomicBool::new(false))
}
fn scan_until(rope: &Rope, tab: usize, ext: &str, cancelled: &AtomicBool) -> Vec<Block> {
    let offside = matches!(
        ext,
        "py" | "pyi" | "yaml" | "yml" | "coffee" | "pug" | "fs" | "fsx" | "nim" | "r"
    );
    let hash_comments = offside || matches!(ext, "sh" | "fish" | "toml" | "pl" | "rb" | "ps1");
    let md = matches!(ext, "md" | "mdx" | "markdown");
    let luau = matches!(ext, "luau" | "lua");
    let tab = tab.max(1);
    let mut previous = None;
    let mut scanner = Scanner::default();
    for (n, line) in rope.lines().enumerate() {
        if n.is_multiple_of(256) && cancelled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        if scanner.regions.len() >= MAX_REGIONS * 2 {
            break;
        }
        let owned;
        let s = if line.len_bytes() > 8192 {
            // The first columns suffice for indentation. Ignore any opening
            // brace that might be cut off by the truncated prefix.
            owned = line
                .chars()
                .take(512)
                .chain(std::iter::once('x'))
                .collect::<String>();
            &owned
        } else if let Some(s) = line.as_str() {
            s
        } else {
            owned = line.to_string();
            &owned
        };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            scanner.finish_run(n);
            continue;
        }
        let indent = s
            .bytes()
            .take_while(|c| matches!(c, b' ' | b'\t'))
            .fold(0, |x, c| x + if c == b'\t' { tab - x % tab } else { 1 });
        if md {
            scanner.markdown(trimmed, n);
        } else {
            scanner.indent(indent, n, previous, offside);
            scanner.code(trimmed, indent, n, hash_comments, luau);
        }
        previous = Some((indent, n));
    }
    let count = rope.len_lines();
    scanner.finish_run(count);
    let last = previous.map_or(0, |(_, n)| n);
    for (_, first) in std::mem::take(&mut scanner.indents) {
        scanner.push(first, last, Kind::Indent);
    }
    for (_, first) in std::mem::take(&mut scanner.headings) {
        scanner.push(first, last, Kind::Heading);
    }
    if let Some((_, first)) = scanner.comment {
        scanner.push(first, last, Kind::Comment);
    }
    scanner
        .regions
        .sort_unstable_by_key(|r| (r.first, Reverse(r.kind), Reverse(r.last)));
    normalize(scanner.regions)
}

fn normalize(ranges: impl IntoIterator<Item = Region>) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut parent = None::<usize>;
    for region in ranges {
        if blocks
            .last()
            .is_some_and(|b| b.region.first == region.first)
        {
            continue;
        }
        while let Some(i) = parent
            && blocks[i].region.last < region.first
        {
            parent = blocks[i].parent;
        }
        // Folding ranges must be disjoint or nested.
        if parent.is_some_and(|i| blocks[i].region.last < region.last) {
            continue;
        }
        let depth = parent.map_or(1, |i| blocks[i].depth + 1);
        if depth > MAX_PENDING {
            continue;
        }
        blocks.push(Block {
            region,
            parent,
            depth,
        });
        parent = Some(blocks.len() - 1);
        if blocks.len() >= MAX_REGIONS {
            break;
        }
    }
    blocks
}

/// Retain all providers' disjoint or nested regions. A user-created
/// fold takes precedence over any provider range it crosses, including
/// one that starts earlier in the file. The stack is bounded by the
/// number of regions, never by the line count.
fn merge_manual(providers: Vec<Block>, mut manual: Vec<Region>) -> Vec<Block> {
    if manual.is_empty() {
        return providers;
    }
    manual.extend(providers.into_iter().map(|b| b.region));
    manual.sort_by_key(|r| (r.first, Reverse(r.kind)));
    let mut stack: Vec<usize> = Vec::new();
    let mut out: Vec<Region> = Vec::new();
    for r in manual {
        if out.last().is_some_and(|p| p.first == r.first) {
            continue;
        }
        while stack.last().is_some_and(|&i| out[i].last < r.first) {
            stack.pop();
        }
        if r.kind == Kind::Manual {
            while stack.last().is_some_and(|&i| out[i].last < r.last) {
                let i = stack.pop().unwrap();
                out[i].last = out[i].first;
            }
        } else if stack.last().is_some_and(|&i| out[i].last < r.last) {
            continue;
        }
        stack.push(out.len());
        out.push(r);
    }
    normalize(out.into_iter().filter(|r| r.first < r.last))
}

/// Compact selected spans so multi-cursor commands stay O(n log n) in
/// the number of folds and selections, even with nested ranges.
fn spans(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut result: Vec<(usize, usize)> = Vec::new();
    for (first, last) in ranges {
        if let Some(span) = result.last_mut()
            && span.1 >= first
        {
            span.1 = span.1.max(last);
        } else {
            result.push((first, last));
        }
    }
    result
}
fn intersects(ranges: &[(usize, usize)], r: Region) -> bool {
    let i = ranges.partition_point(|&(_, end)| end < r.first);
    ranges.get(i).is_some_and(|&(start, _)| start <= r.last)
}

#[derive(Default)]
struct Projection {
    // Includes nested collapsed regions so opening a parent preserves its children.
    closed: Vec<Region>,
    outer: Vec<Hidden>,
    generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hidden {
    header: usize,
    last: usize,
    visual: usize,
    total: usize,
}
impl Projection {
    fn rebuild(&mut self) {
        if self.outer.is_empty() && self.closed.is_empty() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.outer.clear();
        let mut total = 0;
        for r in &self.closed {
            if self.outer.last().is_some_and(|outer| r.first <= outer.last) {
                continue;
            }
            let visual = r.first - total;
            total += r.last - r.first;
            self.outer.push(Hidden {
                header: r.first,
                last: r.last,
                visual,
                total,
            });
        }
    }
    fn hidden(&self, row: usize) -> Option<Hidden> {
        self.outer
            .get(self.outer.partition_point(|h| h.last < row))
            .copied()
            .filter(|h| h.header < row)
    }
    fn visual(&self, row: usize) -> usize {
        let i = self.outer.partition_point(|h| h.header < row);
        if i == 0 {
            return row;
        }
        let h = self.outer[i - 1];
        if row <= h.last {
            h.visual
        } else {
            row - h.total
        }
    }
    fn logical(&self, row: usize) -> usize {
        let i = self.outer.partition_point(|h| h.visual < row);
        if i == 0 {
            row
        } else {
            row.saturating_add(self.outer[i - 1].total)
        }
    }
    fn count(&self, lines: usize) -> usize {
        lines
            .saturating_sub(self.outer.last().map_or(0, |h| h.total))
            .max(1)
    }
    fn closed_at(&self, header: usize) -> bool {
        self.closed
            .binary_search_by_key(&header, |r| r.first)
            .is_ok()
    }
    fn open_for(&mut self, row: usize) -> bool {
        if self.hidden(row).is_none() {
            return false;
        }
        self.closed.retain(|r| !(r.first < row && row <= r.last));
        self.rebuild();
        true
    }
    fn avoid_hidden(&self, b: &mut Buffer, right: bool) {
        if self.outer.is_empty() {
            return;
        }
        b.redirect_positions(|b, pos| {
            let row = b.rope.char_to_line(pos);
            let Some(h) = self.hidden(row) else {
                return pos;
            };
            if right && h.last + 1 < b.lines() {
                b.pos(h.last + 1, 0)
            } else {
                b.pos(h.header, usize::MAX)
            }
        });
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) enum Op {
    Fold,
    Unfold,
    Toggle,
    All(bool),
    Recursive(bool),
    Regions(bool),
    Comments,
    Level(usize),
    ToggleRecursive,
    Except(bool),
    Imports,
    Manual(bool),
    Parent,
    Previous,
    Next,
}
struct ScanJob {
    revision: u64,
    receiver: Receiver<Vec<Block>>,
    cancelled: Arc<AtomicBool>,
}
impl Drop for ScanJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}
#[derive(Default)]
pub(super) struct Model {
    blocks: Vec<Block>,
    projection: Projection,
    revision: Option<u64>,
    tab: usize,
    extension: String,
    next_scan: Option<f64>,
    worker: Option<ScanJob>,
    pending: Option<(u64, Op)>,
    pub fade: f32,
}
impl Model {
    fn rebase(&mut self, b: &Buffer, rev: u64) {
        let Some(changes) = b.changes_since(rev) else {
            self.blocks.clear();
            self.projection.closed.clear();
            self.projection.rebuild();
            return;
        };
        let mut normalize_needed = false;
        for d in changes {
            if d.first == d.before && d.first == d.after {
                // A normal keystroke has no line delta. Keep existing columns
                // until the debounce fires and only clear folds hiding it.
                self.projection.open_for(d.first);
                continue;
            }
            self.blocks.retain_mut(|block| block.region.rebase(d));
            self.projection.closed.retain_mut(|r| r.rebase(d));
            self.projection.rebuild();
            normalize_needed = true;
        }
        if normalize_needed {
            self.blocks = normalize(
                std::mem::take(&mut self.blocks)
                    .into_iter()
                    .map(|b| b.region),
            );
        }
    }
    fn install(&mut self, blocks: Vec<Block>) {
        let manual = self
            .blocks
            .iter()
            .map(|b| b.region)
            .filter(|r| r.kind == Kind::Manual)
            .collect();
        self.replace_blocks(merge_manual(blocks, manual));
    }
    fn replace_blocks(&mut self, blocks: Vec<Block>) {
        let size = self.projection.closed.len();
        self.projection.closed.retain_mut(|r| {
            let Ok(i) = blocks.binary_search_by_key(&r.first, |b| b.region.first) else {
                return false;
            };
            if blocks[i].region.last != r.last {
                return false;
            }
            *r = blocks[i].region;
            true
        });
        if self.projection.closed.len() != size {
            self.projection.rebuild();
        }
        self.blocks = blocks;
    }
    fn schedule(&mut self, ctx: &Context, b: &mut Buffer, ext: &str, immediate: bool) {
        let now = ctx.input(|i| i.time);
        if self.extension != ext || self.tab != b.tab_size {
            self.extension = ext.into();
            self.tab = b.tab_size;
            self.pending = None;
            self.worker = None;
            self.next_scan = Some(now);
        }
        if self.revision != Some(b.revision) {
            if let Some(old) = self.revision {
                self.rebase(b, old);
            }
            self.next_scan = Some(if self.revision.is_some() {
                now + DEBOUNCE
            } else {
                now
            });
            self.revision = Some(b.revision);
            self.pending = None;
            b.track_lines();
        }
        if let Some(job) = &self.worker {
            let rev = job.revision;
            if rev != b.revision {
                job.cancelled.store(true, Ordering::Relaxed);
            }
            match job.receiver.try_recv() {
                Ok(blocks) => {
                    self.worker = None;
                    if rev == b.revision {
                        self.install(blocks);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                }
                Err(TryRecvError::Empty) => return,
            }
        }
        let Some(next) = self.next_scan else {
            return;
        };
        if now < next && !immediate {
            ctx.request_repaint_after(Duration::from_secs_f64(next - now));
            return;
        }
        self.next_scan = None;
        if b.lines() <= 256 && b.rope.len_bytes() <= 24576 {
            self.install(scan(&b.rope, b.tab_size, ext));
            return;
        }
        let snapshot = b.rope.clone();
        let tab = b.tab_size;
        let ext = ext.to_owned();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.worker = Some(ScanJob {
            revision: b.revision,
            receiver: rx,
            cancelled: cancelled.clone(),
        });
        std::thread::spawn(move || {
            let _ = tx.send(scan_until(&snapshot, tab, &ext, &cancelled));
            ctx.request_repaint();
        });
    }
    pub(super) fn update(&mut self, ctx: &Context, b: &mut Buffer, ext: &str) {
        self.schedule(ctx, b, ext, false);
        if self.worker.is_none()
            && self.next_scan.is_none()
            && let Some((rev, op)) = self.pending.take()
            && rev == b.revision
        {
            self.execute(b, op);
        }
    }
    fn header(&self, n: usize) -> Option<usize> {
        self.blocks
            .binary_search_by_key(&n, |b| b.region.first)
            .ok()
    }
    fn containing(&self, n: usize) -> Option<usize> {
        let mut index = self
            .blocks
            .partition_point(|b| b.region.first <= n)
            .checked_sub(1)?;
        while self.blocks[index].region.last < n {
            index = self.blocks[index].parent?;
        }
        Some(index)
    }
    pub(super) fn scope_headers(&self, row: usize) -> Vec<usize> {
        let mut headers = Vec::new();
        let mut index = self.containing(row);
        while let Some(i) = index {
            let block = &self.blocks[i];
            if !matches!(
                block.region.kind,
                Kind::Comment | Kind::Imports | Kind::Manual
            ) {
                headers.push(block.region.first);
                if headers.len() == 24 {
                    break;
                }
            }
            index = block.parent;
        }
        headers.reverse();
        headers
    }
    pub(super) fn command(&mut self, ctx: &Context, b: &mut Buffer, ext: &str, op: Op) {
        self.schedule(ctx, b, ext, true);
        if self.worker.is_some() && !matches!(op, Op::All(false) | Op::Manual(_)) {
            self.pending = Some((b.revision, op));
        } else {
            self.pending = None;
            self.execute(b, op);
        }
    }

    fn destination(&self, row: usize, op: Op) -> Option<usize> {
        let index = match op {
            Op::Parent => {
                let i = self.containing(row)?;
                if self.blocks[i].region.first == row {
                    self.blocks[i].parent?
                } else {
                    i
                }
            }
            Op::Next | Op::Previous => {
                if let Some(i) = self.header(row) {
                    let block = &self.blocks[i];
                    let next = if matches!(op, Op::Next) {
                        self.blocks
                            .partition_point(|b| b.region.first <= block.region.last)
                    } else {
                        let mut prior = i.checked_sub(1)?;
                        while self.blocks[prior].depth > block.depth {
                            prior = self.blocks[prior].parent?;
                        }
                        prior
                    };
                    if self.blocks.get(next)?.parent != block.parent {
                        return None;
                    }
                    next
                } else {
                    let i = self.blocks.partition_point(|b| b.region.first < row);
                    if matches!(op, Op::Next) {
                        i
                    } else {
                        i.checked_sub(1)?
                    }
                }
            }
            _ => return None,
        };
        Some(self.blocks.get(index)?.region.first)
    }

    fn create_manual(&mut self, b: &mut Buffer) {
        let manual = b
            .cursors
            .iter()
            .filter_map(|cursor| {
                let first = b.rope.char_to_line(cursor.start());
                let (mut last, col) = b.row_col(cursor.end());
                if col == 0 {
                    last = last.saturating_sub(1);
                }
                (first < last).then_some(Region {
                    first,
                    last,
                    kind: Kind::Manual,
                })
            })
            .collect::<Vec<_>>();
        let Some(head) = manual.last().map(|r| r.first) else {
            return;
        };
        let merged = merge_manual(std::mem::take(&mut self.blocks), manual.clone());
        self.replace_blocks(merged);
        self.projection
            .closed
            .extend(manual.into_iter().filter(|r| {
                self.blocks
                    .binary_search_by_key(&r.first, |b| b.region.first)
                    .is_ok_and(|i| self.blocks[i].region == *r)
            }));
        self.projection.closed.sort_unstable_by_key(|r| r.first);
        self.projection.closed.dedup_by_key(|r| r.first);
        self.projection.rebuild();
        b.set_cursor(b.pos(head, 0), false);
    }

    fn remove_manual(&mut self, b: &Buffer) {
        let mut selected = Vec::new();
        let mut points = Vec::new();
        let mut remove_all = false;
        for cursor in &b.cursors {
            let first = b.rope.char_to_line(cursor.start());
            if cursor.is_empty() {
                let mut target = self.containing(first);
                while let Some(i) = target
                    && self.blocks[i].region.kind != Kind::Manual
                {
                    target = self.blocks[i].parent;
                }
                if let Some(i) = target {
                    points.push(self.blocks[i].region.first);
                } else {
                    remove_all = true;
                    break;
                }
            } else {
                selected.push((first, b.rope.char_to_line(cursor.end())));
            }
        }
        points.sort_unstable();
        let selected = spans(selected);
        let retained = std::mem::take(&mut self.blocks)
            .into_iter()
            .map(|b| b.region)
            .filter(|r| {
                r.kind != Kind::Manual
                    || !(remove_all
                        || points.binary_search(&r.first).is_ok()
                        || intersects(&selected, *r))
            });
        self.replace_blocks(normalize(retained));
        // A removed manual range may have superseded a provider's range.
        self.next_scan = Some(0.);
    }

    fn execute(&mut self, b: &mut Buffer, op: Op) {
        match op {
            Op::Parent | Op::Next | Op::Previous => {
                let row = b.rope.char_to_line(b.primary().start());
                if let Some(dest) = self.destination(row, op) {
                    self.projection.open_for(dest);
                    b.set_cursor(b.pos(dest, 0), false);
                }
            }
            Op::Manual(true) => self.create_manual(b),
            Op::Manual(false) => self.remove_manual(b),
            _ => {
                let mut rows: Vec<_> = b
                    .cursors
                    .iter()
                    .map(|c| b.rope.char_to_line(c.start()))
                    .collect();
                rows.sort_unstable();
                rows.dedup();
                self.apply(&rows, op);
            }
        }
        self.projection.avoid_hidden(b, false);
    }

    pub(super) fn toggle(&mut self, b: &mut Buffer, row: usize, recursive: bool) {
        if self.header(row).is_none() {
            return;
        }
        self.apply(
            &[row],
            if recursive {
                Op::ToggleRecursive
            } else {
                Op::Toggle
            },
        );
        self.projection.avoid_hidden(b, false);
    }

    fn apply(&mut self, rows: &[usize], op: Op) {
        let all = &self.blocks;
        let mut closed = self.projection.closed.iter().peekable();
        let mut states = Vec::with_capacity(all.len());
        for block in all {
            states.push(closed.next_if(|r| r.first == block.region.first).is_some());
        }
        let targets = || rows.iter().filter_map(|&row| self.containing(row));
        match op {
            Op::All(fold) => states.fill(fold),
            Op::Fold | Op::Unfold | Op::Toggle => {
                for mut i in targets() {
                    let fold = matches!(op, Op::Fold)
                        || (matches!(op, Op::Toggle) && !self.closed_at(all[i].region.first));
                    loop {
                        if self.closed_at(all[i].region.first) != fold {
                            states[i] = fold;
                            break;
                        }
                        let Some(parent) = all[i].parent else {
                            break;
                        };
                        i = parent;
                    }
                }
            }
            Op::Recursive(_) | Op::ToggleRecursive => {
                let mut end = 0;
                for i in targets() {
                    if i < end {
                        continue;
                    }
                    let r = all[i].region;
                    end = all.partition_point(|b| b.region.first <= r.last);
                    let fold = if let Op::Recursive(fold) = op {
                        fold
                    } else {
                        !self.closed_at(r.first)
                    };
                    states[i..end].fill(fold);
                }
            }
            Op::Except(fold) => {
                let protected = spans(
                    targets()
                        .map(|i| (all[i].region.first, all[i].region.last))
                        .collect(),
                );
                for (block, state) in all.iter().zip(states.iter_mut()) {
                    if !intersects(&protected, block.region) {
                        *state = fold;
                    }
                }
            }
            Op::Comments | Op::Regions(_) | Op::Level(_) | Op::Imports => {
                for (block, state) in all.iter().zip(states.iter_mut()) {
                    let r = block.region;
                    match op {
                        Op::Level(n) if block.depth == n => {
                            let i = rows.partition_point(|&row| row < r.first);
                            if rows.get(i).is_none_or(|&row| row > r.last) {
                                *state = true;
                            }
                        }
                        Op::Comments if r.kind == Kind::Comment => *state = true,
                        Op::Regions(fold) if r.kind == Kind::Marker => *state = fold,
                        Op::Imports if r.kind == Kind::Imports => *state = !*state,
                        _ => {}
                    }
                }
            }
            _ => return,
        }
        self.projection.closed.clear();
        self.projection.closed.extend(
            all.iter()
                .zip(states)
                .filter_map(|(b, closed)| closed.then_some(b.region)),
        );
        self.projection.rebuild();
    }
    pub(super) fn logical(&self, visual: usize) -> usize {
        self.projection.logical(visual)
    }
    pub(super) fn visual(&self, row: usize) -> usize {
        self.projection.visual(row)
    }
    pub(super) fn total(&self, lines: usize) -> usize {
        self.projection.count(lines)
    }
    pub(super) fn folded(&self) -> bool {
        !self.projection.outer.is_empty()
    }
    pub(super) fn generation(&self) -> u64 {
        self.projection.generation
    }
    pub(super) fn closed_at(&self, row: usize) -> bool {
        self.projection.closed_at(row)
    }
    pub(super) fn foldable(&self, row: usize) -> bool {
        self.header(row).is_some()
    }
    pub(super) fn reveal(&mut self, row: usize) {
        self.projection.open_for(row);
    }
    pub(super) fn add_vertical(&self, b: &mut Buffer, delta: isize) {
        if !self.folded() || self.revision != Some(b.revision) {
            b.add_vertical(delta);
            return;
        }
        b.add_vertical_by(|row| {
            self.visual(row)
                .checked_add_signed(delta)
                .map(|r| self.logical(r))
        });
    }

    pub(super) fn reveal_cursors(&mut self, b: &Buffer) {
        if !self.folded() {
            return;
        }
        let mut rows: Vec<_> = b
            .cursors
            .iter()
            .flat_map(|c| [c.anchor, c.head])
            .map(|pos| b.rope.char_to_line(pos))
            .collect();
        rows.sort_unstable();
        rows.dedup();
        let before = self.projection.closed.len();
        self.projection.closed.retain(|region| {
            let index = rows.partition_point(|&row| row <= region.first);
            rows.get(index).is_none_or(|&r| r > region.last)
        });
        if self.projection.closed.len() != before {
            self.projection.rebuild();
        }
    }

    pub(super) fn navigate_vertical(&self, b: &mut Buffer, delta: isize, extend: bool) {
        if !self.folded() || self.revision != Some(b.revision) {
            b.move_vertical(delta, extend);
            return;
        }
        b.move_vertical_by(extend, |r| {
            let target = self.visual(r).checked_add_signed(delta)?;
            Some(self.logical(target))
        });
        // The last logical line can itself be folded. Never leave a
        // selection endpoint inside a hidden range on PageDown.
        self.projection.avoid_hidden(b, false);
    }
    pub(super) fn navigate_horizontal(
        &self,
        b: &mut Buffer,
        right: bool,
        extend: bool,
        word: bool,
    ) {
        if right {
            b.move_right(extend, word);
        } else {
            b.move_left(extend, word);
        }
        if self.revision == Some(b.revision) {
            self.projection.avoid_hidden(b, right);
        }
    }
    /// The start of each slot may cover the next header before that
    /// header crosses the viewport edge. The final header slides out as
    /// the last visible line of its scope passes behind it.
    pub(super) fn sticky_rows(&self, top: usize, fraction: f32, limit: usize) -> (Vec<usize>, f32) {
        let mut out = Vec::new();
        if (top == 0 && fraction == 0.) || limit == 0 {
            return (out, 0.);
        }
        let mut previous = None;
        for slot in 0..limit {
            let row = self.logical(top + slot);
            let mut cursor = self.containing(row);
            let mut pick = None;
            while let Some(i) = cursor {
                if cursor == previous {
                    break;
                }
                let block = &self.blocks[i];
                let region = block.region;
                if (region.first < row || fraction > 0.) && !self.closed_at(region.first) {
                    pick = Some(i);
                }
                cursor = block.parent;
            }
            if cursor != previous {
                break;
            }
            let Some(i) = pick else {
                break;
            };
            let region = self.blocks[i].region;
            out.push(region.first);
            if self.visual(region.last) == top + slot {
                return (out, fraction);
            }
            previous = Some(i);
        }
        (out, 0.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn blocks(text: &str, ext: &str) -> Vec<(usize, usize, Kind, usize)> {
        scan(&Rope::from_str(text), 4, ext)
            .iter()
            .map(|b| (b.region.first, b.region.last, b.region.kind, b.depth))
            .collect()
    }
    #[test]
    fn indent_markers_and_comment_folds_are_laminar() {
        assert_eq!(
            blocks("fn main(){\n    if ok {\n        run()\n    }\n}\n", "rs"),
            [(0, 3, Kind::Brace, 1), (1, 2, Kind::Brace, 2)]
        );
        assert_eq!(blocks("foo {\nbar\n}\n", "rs"), [(0, 1, Kind::Brace, 1)]);
        assert_eq!(
            blocks("if n:\n\tif x:\n\t\tpass\n\nfinish()\n", "py"),
            [(0, 2, Kind::Indent, 1), (1, 2, Kind::Indent, 2)]
        );
        assert_eq!(
            blocks(
                "// #region data\nimport x;\nimport y;\n// #endregion\n// line\n// line\n\n// hi",
                "ts"
            ),
            [
                (0, 3, Kind::Marker, 1),
                (1, 2, Kind::Imports, 2),
                (4, 5, Kind::Comment, 1)
            ]
        );
        assert_eq!(
            blocks("/* doc\n * text\n */\nlet x=2;", "js"),
            [(0, 2, Kind::Comment, 1)]
        );
    }
    #[test]
    fn markdown_headings_ignore_code_fences() {
        assert_eq!(
            blocks(
                "# One\nintro\n## Two\n~~~sh\n# code\n~~~\n# Three\ncontent\n",
                "md"
            ),
            [
                (0, 5, Kind::Heading, 1),
                (2, 5, Kind::Heading, 2),
                (3, 5, Kind::Brace, 3),
                (6, 7, Kind::Heading, 1)
            ]
        );
    }
    fn fixture() -> (Model, Buffer, Context) {
        let mut b = Buffer::new(
            "fn outer() {\n    if ready {\n        work();\n    }\n}\nfn next() {\n    work();\n}\n",
        );
        let ctx = Context::default();
        let mut model = Model::default();
        model.update(&ctx, &mut b, "rs");
        (model, b, ctx)
    }
    #[test]
    fn nested_and_adjacent_ranges_roundtrip_and_preserve_children() {
        let (mut model, mut b, ctx) = fixture();
        model.command(&ctx, &mut b, "rs", Op::All(true));
        assert_eq!(model.total(b.lines()), 5);
        assert!(model.closed_at(1));
        assert_eq!(
            (0..5).map(|v| model.logical(v)).collect::<Vec<_>>(),
            [0, 4, 5, 7, 8]
        );
        assert_eq!(
            (0..9).map(|r| model.visual(r)).collect::<Vec<_>>(),
            [0, 0, 0, 0, 1, 2, 2, 3, 4]
        );
        model.toggle(&mut b, 0, false);
        assert_eq!(model.visual(2), 1);
        model.navigate_vertical(&mut b, 1, false);
        assert_eq!(b.row_col(b.primary().head).0, 1);
        model.navigate_vertical(&mut b, 1, false);
        assert_eq!(b.row_col(b.primary().head).0, 3);
        model.navigate_horizontal(&mut b, false, false, false);
        assert_eq!(b.primary().head, b.pos(1, usize::MAX));
        model.navigate_horizontal(&mut b, true, false, false);
        assert_eq!(b.primary().head, b.pos(3, 0));
        model.reveal(2);
        assert!(!model.closed_at(1));
        assert!(model.closed_at(5));
        assert_eq!(model.scope_headers(2), [0, 1]);
        assert_eq!(model.sticky_rows(0, 0., 5), (vec![], 0.));
        assert_eq!(model.sticky_rows(1, 0., 5), (vec![0, 1], 0.));
        assert_eq!(model.sticky_rows(1, 0.75, 5), (vec![0, 1], 0.75));
        assert_eq!(model.sticky_rows(2, 0., 5), (vec![0], 0.));
        assert_eq!(model.sticky_rows(3, 0.25, 5), (vec![0], 0.25));
        assert_eq!(model.sticky_rows(4, 0., 5), (vec![], 0.));
    }
    #[test]
    fn positions_rebase_and_overflow_falls_back_to_revealing_everything() {
        let (mut model, mut b, ctx) = fixture();
        model.toggle(&mut b, 5, false);
        b.insert("// heading\n");
        model.update(&ctx, &mut b, "rs");
        assert!(model.closed_at(6));
        let p = b.pos(2, 0);
        b.set_cursor(p, false);
        b.insert("x");
        model.update(&ctx, &mut b, "rs");
        assert!(model.closed_at(6));
        for _ in 0..17 {
            b.insert("x");
        }
        model.update(&ctx, &mut b, "rs");
        assert!(!model.folded());
        assert_eq!(model.total(b.lines()), b.lines());
    }
    #[test]
    fn manual_ranges_override_crossing_provider_ranges_then_restore_them() {
        let (mut model, mut b, ctx) = fixture();
        let initial = b.text();
        b.select(b.pos(2, 2), b.pos(6, 0));
        model.command(&ctx, &mut b, "rs", Op::Manual(true));
        assert_eq!(b.primary().head, b.pos(2, 0));
        assert_eq!(
            model.projection.closed,
            [Region {
                first: 2,
                last: 5,
                kind: Kind::Manual
            }]
        );
        assert!(!model.foldable(0) && !model.foldable(1) && !model.foldable(5));
        assert_eq!(model.logical(3), 6);
        model.command(&ctx, &mut b, "rs", Op::All(false));
        model.command(&ctx, &mut b, "rs", Op::Manual(false));
        model.update(&ctx, &mut b, "rs");
        assert!(!model.foldable(2));
        assert!(model.foldable(0) && model.foldable(1) && model.foldable(5));
        assert!(!model.folded());
        assert_eq!(b.text(), initial);
        assert!(!b.dirty());
    }

    #[test]
    fn manual_ranges_remain_nested_during_edits_and_support_selective_removal() {
        let ctx = Context::default();
        let mut b = Buffer::new("zero\none\ntwo\nthree\nfour\nfive\nsix\nseven");
        let mut m = Model::default();
        for (start, end) in [(1, 4), (2, 3), (5, 6)] {
            b.select(b.pos(start, 0), b.pos(end, 1));
            m.command(&ctx, &mut b, "txt", Op::Manual(true));
            m.command(&ctx, &mut b, "txt", Op::All(false));
        }
        let ranges = |m: &Model| {
            m.blocks
                .iter()
                .map(|b| (b.region.first, b.region.last))
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges(&m), [(1, 4), (2, 3), (5, 6)]);
        b.replace_range(0, 0, "new\n");
        m.command(&ctx, &mut b, "txt", Op::All(false));
        assert_eq!(ranges(&m), [(2, 5), (3, 4), (6, 7)]);
        b.replace_range(b.pos(3, 2), b.pos(3, 2), "\nmore");
        m.command(&ctx, &mut b, "txt", Op::All(false));
        assert_eq!(ranges(&m), [(2, 6), (3, 5), (7, 8)]);
        b.set_cursor(b.pos(4, 1), false);
        m.command(&ctx, &mut b, "txt", Op::Manual(false));
        assert_eq!(ranges(&m), [(2, 6), (7, 8)]);
        b.select(b.pos(1, 2), b.pos(2, 1));
        m.command(&ctx, &mut b, "txt", Op::Manual(false));
        assert_eq!(ranges(&m), [(7, 8)]);
        b.set_cursor(0, false);
        m.command(&ctx, &mut b, "txt", Op::Manual(false));
        assert!(ranges(&m).is_empty());
    }

    #[test]
    fn navigation_moves_to_siblings_or_nearest_header_and_skips_descendants() {
        let (mut model, mut b, ctx) = fixture();
        assert_eq!(model.destination(0, Op::Next), Some(5));
        assert_eq!(model.destination(0, Op::Previous), None);
        assert_eq!(model.destination(5, Op::Previous), Some(0));
        assert_eq!(model.destination(1, Op::Next), None);
        assert_eq!(model.destination(1, Op::Previous), None);
        assert_eq!(model.destination(4, Op::Previous), Some(1));
        assert_eq!(model.destination(2, Op::Parent), Some(1));
        assert_eq!(model.destination(1, Op::Parent), Some(0));
        assert_eq!(model.destination(0, Op::Parent), None);
        model.command(&ctx, &mut b, "rs", Op::All(true));
        b.set_cursor(b.pos(4, 1), false);
        model.command(&ctx, &mut b, "rs", Op::Previous);
        assert_eq!(b.primary().head, b.pos(1, 0));
        assert!(!model.closed_at(0));
        assert!(model.closed_at(1) && model.closed_at(5));
    }

    #[test]
    fn except_keeps_selected_scopes_and_import_toggle_preserves_mixed_state() {
        let (mut model, mut b, ctx) = fixture();
        b.set_cursor(b.pos(1, 3), false);
        model.command(&ctx, &mut b, "rs", Op::Except(true));
        assert!(!model.closed_at(0) && !model.closed_at(1) && model.closed_at(5));
        model.command(&ctx, &mut b, "rs", Op::ToggleRecursive);
        assert!(model.closed_at(1));
        model.command(&ctx, &mut b, "rs", Op::Except(false));
        assert!(!model.closed_at(5) && model.closed_at(1));
        model.command(&ctx, &mut b, "rs", Op::ToggleRecursive);
        b.add_cursor(b.pos(5, 2));
        model.command(&ctx, &mut b, "rs", Op::Fold);
        assert!(model.closed_at(1) && model.closed_at(5) && !model.closed_at(0));
        model.command(&ctx, &mut b, "rs", Op::Unfold);
        model.command(&ctx, &mut b, "rs", Op::Except(true));
        assert!(!model.folded());
        let mut b = Buffer::new("import a;\nimport b;\nfn();\nimport c;\nimport d;\n");
        let mut model = Model::default();
        model.command(&ctx, &mut b, "ts", Op::Fold);
        model.command(&ctx, &mut b, "ts", Op::Imports);
        assert!(!model.closed_at(0) && model.closed_at(3));
        model.command(&ctx, &mut b, "ts", Op::Imports);
        assert!(model.closed_at(0) && !model.closed_at(3));
    }

    #[test]
    fn folded_edits_and_reveals_never_drop_text() {
        let (mut model, mut b, ctx) = fixture();
        let text = b.text();
        b.set_cursor(b.pos(2, 3), false);
        model.command(&ctx, &mut b, "rs", Op::Fold);
        assert!(model.closed_at(1));
        assert_eq!(b.primary().head, b.pos(1, usize::MAX));
        model.command(&ctx, &mut b, "rs", Op::Fold);
        assert!(model.closed_at(0));
        assert_eq!(b.primary().head, b.pos(0, usize::MAX));
        model.command(&ctx, &mut b, "rs", Op::Recursive(false));
        assert!(!model.folded());
        assert_eq!(b.text(), text);
        assert!(!b.dirty());
        model.toggle(&mut b, 1, false);
        b.replace_range(b.pos(2, 8), b.pos(2, 12), "renamed");
        model.update(&ctx, &mut b, "rs");
        assert!(!model.folded());
        assert!(b.text().contains("renamed();"));
    }
}
