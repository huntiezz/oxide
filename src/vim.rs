//! Local modal editing. Key events are used for navigation/escape and
//! text events for printable commands, preserving keyboard layout and case.
use crate::buffer::Buffer;
use eframe::egui::{Event, Key};
use std::ops::Range;

#[derive(Default, Debug, Clone, Copy)]
enum Mode {
    #[default]
    Normal,
    Insert,
    Visual {
        anchor: usize,
        head: usize,
        line: bool,
    },
}

#[derive(Default, Clone, Copy)]
enum Pending {
    #[default]
    None,
    G,
    Find(char),
    Object(bool),
    Replace,
}

#[derive(Default)]
pub struct Vim {
    mode: Mode,
    operator: Option<char>,
    pending: Pending,
    count: usize,
    before: usize,
    column: Option<usize>,
    last_find: Option<(char, char)>,
    register: Option<(String, bool)>,
}

fn first(b: &Buffer, row: usize) -> usize {
    let line = b.rope.line(row);
    let col = line.chars().position(|c| !c.is_whitespace()).unwrap_or(0);
    b.pos(row, col)
}

fn eol(b: &Buffer, row: usize) -> usize {
    b.pos(row, usize::MAX)
}
fn next(b: &Buffer, p: usize) -> usize {
    b.step(p, true, false)
}
fn prev(b: &Buffer, p: usize) -> usize {
    b.step(p, false, false)
}
fn normal_pos(b: &Buffer, p: usize) -> usize {
    let p = p.min(b.len());
    let (row, col) = b.row_col(p);
    if col > 0 && p == eol(b, row) {
        prev(b, p)
    } else {
        p
    }
}

fn word_class(b: &Buffer, p: usize, big: bool) -> u8 {
    match b.rope.get_char(p) {
        None => 0,
        Some(c) if c.is_whitespace() => 0,
        Some(c) if big || c == '_' || !c.is_ascii_punctuation() => 1,
        _ => 2,
    }
}

fn word_motion(b: &Buffer, mut p: usize, ch: char) -> usize {
    let class = |p| word_class(b, p, ch.is_uppercase());
    match ch.to_ascii_lowercase() {
        'b' => {
            p = prev(b, p);
            while p > 0 && class(p) == 0 {
                p = prev(b, p);
            }
            while p > 0 && class(prev(b, p)) == class(p) {
                p = prev(b, p);
            }
        }
        'e' => {
            p = next(b, p);
            while p < b.len() && class(p) == 0 {
                p = next(b, p);
            }
            while next(b, p) < b.len() && class(next(b, p)) == class(p) {
                p = next(b, p);
            }
        }
        _ => {
            let start = class(p);
            while p < b.len() && class(p) == start {
                p = next(b, p);
            }
            while p < b.len() && class(p) == 0 {
                p = next(b, p);
            }
        }
    }
    p
}

fn find_char(b: &Buffer, mut p: usize, count: usize, command: char, ch: char) -> Option<usize> {
    let right = command.is_lowercase();
    let row = b.row_col(p).0;
    let (lo, hi) = (b.pos(row, 0), eol(b, row));
    for _ in 0..count {
        loop {
            if (!right && p == lo) || (right && p >= hi) {
                return None;
            }
            p = b.step(p, right, false);
            if p == hi {
                return None;
            }
            if b.rope.char(p) == ch {
                break;
            }
        }
    }
    Some(match command {
        't' => prev(b, p),
        'T' => next(b, p),
        _ => p,
    })
}

fn object(b: &Buffer, p: usize, around: bool, ch: char) -> Option<Range<usize>> {
    if matches!(ch, 'w' | 'W') {
        let class = |p| word_class(b, p, ch == 'W');
        let mut start = p;
        while start > 0 && class(prev(b, start)) == class(p) {
            start = prev(b, start);
        }
        let mut end = p;
        while end < b.len() && class(end) == class(p) {
            end = next(b, end);
        }
        if around {
            let before = end;
            while end < b.len() && matches!(b.rope.char(end), ' ' | '\t') {
                end += 1;
            }
            if end == before {
                while start > 0 && matches!(b.rope.char(start - 1), ' ' | '\t') {
                    start -= 1;
                }
            }
        }
        return Some(start..end);
    }
    let (open, close) = match ch {
        '(' | ')' | 'b' => ('(', ')'),
        '{' | '}' | 'B' => ('{', '}'),
        '[' | ']' => ('[', ']'),
        '<' | '>' => ('<', '>'),
        '"' | '\'' | '`' => (ch, ch),
        _ => return None,
    };
    let mut stack = vec![];
    for (i, c) in b.rope.chars().enumerate() {
        if open == close && c == '\n' {
            stack.clear();
        }
        if c == close && !stack.is_empty() {
            let start = stack.pop().unwrap();
            if start <= p && p <= i {
                return Some(if around { start..i + 1 } else { start + 1..i });
            }
        } else if c == open {
            stack.push(i);
        }
    }
    None
}

impl Vim {
    pub fn label(&self) -> &'static str {
        match self.mode {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual { line: true, .. } => "VISUAL LINE",
            Mode::Visual { .. } => "VISUAL",
        }
    }
    pub fn reset(&mut self) {
        self.mode = Mode::Normal;
        self.column = None;
        self.clear();
    }
    fn clear(&mut self) {
        self.pending = Pending::None;
        self.operator = None;
        self.before = 0;
        self.count = 0;
    }
    fn limit(&self) -> usize {
        self.before
            .max(1)
            .saturating_mul(self.count.max(1))
            .min(10_000)
    }
    fn head(&self, b: &Buffer) -> usize {
        match self.mode {
            Mode::Visual { head, .. } => head.min(b.len()),
            _ => normal_pos(b, b.primary().head),
        }
    }
    fn normal(&mut self, b: &mut Buffer, p: usize) {
        self.reset();
        b.set_cursor(normal_pos(b, p), false);
    }
    fn insert(&mut self, b: &mut Buffer, p: usize) {
        self.reset();
        self.mode = Mode::Insert;
        b.set_cursor(p, false);
    }
    fn visual(&mut self, b: &mut Buffer, anchor: usize, head: usize, line: bool) {
        let anchor = anchor.min(b.len());
        let head = normal_pos(b, head);
        self.mode = Mode::Visual { anchor, head, line };
        let (a, h) = (b.row_col(anchor).0, b.row_col(head).0);
        if line {
            if head >= anchor {
                b.select(b.pos(a, 0), b.pos(h + 1, 0));
            } else {
                b.select(b.pos(a + 1, 0), b.pos(h, 0));
            }
        } else if head >= anchor {
            b.select(anchor, next(b, head));
        } else {
            b.select(next(b, anchor), head);
        }
    }

    pub fn handle(&mut self, b: &mut Buffer, event: &Event) -> bool {
        match event {
            Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            } => {
                let mut p = self.head(b);
                if matches!(self.mode, Mode::Insert) {
                    let head = b.primary().head;
                    p = if b.row_col(head).1 > 0 {
                        prev(b, head)
                    } else {
                        head
                    };
                }
                self.normal(b, p);
                true
            }
            _ if matches!(self.mode, Mode::Insert) => false,
            Event::Key {
                key: Key::R,
                pressed: true,
                modifiers,
                ..
            } if modifiers.ctrl && !modifiers.shift => {
                b.redo();
                self.normal(b, b.primary().head);
                true
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.command && !modifiers.alt && !modifiers.ctrl => {
                let ch = match key {
                    Key::ArrowUp => 'k',
                    Key::ArrowDown => 'j',
                    Key::ArrowRight => 'l',
                    Key::ArrowLeft | Key::Backspace => 'h',
                    Key::Home => '0',
                    Key::End => '$',
                    Key::Delete => 'x',
                    Key::Enter => '+',
                    Key::Tab => return true,
                    _ => return false,
                };
                self.command(b, ch);
                true
            }
            Event::Text(text) => {
                if text == "/" && matches!(self.pending, Pending::None) {
                    return false;
                }
                for ch in text.chars() {
                    if matches!(self.mode, Mode::Insert) {
                        b.type_text(&ch.to_string());
                    } else {
                        self.command(b, ch);
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn operate(&mut self, b: &mut Buffer, op: char, range: Range<usize>, line: bool) {
        let p = self.head(b);
        let mut r = range;
        let lo = b.row_col(r.start).0;
        if line {
            let hi = b.row_col(r.end).0;
            r = b.pos(lo, 0)..eol(b, hi);
        }
        self.reset();
        if matches!(op, '<' | '>') {
            b.select(r.start, r.end);
            b.indent(op == '<');
            self.normal(b, first(b, lo));
            return;
        }
        if r.is_empty() && !line && op != 'c' {
            self.normal(b, p);
            return;
        }
        let selected = b.rope.slice(r.clone()).to_string();
        self.register = Some((selected, line));
        if op == 'y' {
            self.normal(b, if line { p } else { r.start });
            return;
        }
        if line && op == 'd' {
            if r.end < b.len() {
                r.end += 1;
            } else {
                r.start = r.start.saturating_sub(1);
            }
        }
        let replacement = if op == 'c' && line {
            b.rope
                .slice(r.clone())
                .chars()
                .take_while(|c| matches!(c, ' ' | '\t'))
                .collect::<String>()
        } else {
            String::new()
        };
        b.replace_range(r.start, r.end, &replacement);
        if op == 'c' {
            self.insert(b, r.start + replacement.len());
        } else if line {
            self.normal(b, first(b, lo.min(b.lines() - 1)));
        } else {
            self.normal(b, r.start);
        }
    }

    fn move_to(&mut self, b: &mut Buffer, target: usize, inclusive: bool, line: bool) {
        let p = self.head(b);
        let target = target.min(b.len());
        if let Some(op) = self.operator {
            let end = if inclusive && !line {
                next(b, p.max(target))
            } else {
                p.max(target)
            };
            self.operate(b, op, p.min(target)..end, line);
        } else if let Mode::Visual { anchor, line, .. } = self.mode {
            self.visual(b, anchor, target, line);
        } else {
            b.set_cursor(normal_pos(b, target), false);
        }
        self.clear();
    }

    fn paste(&mut self, b: &mut Buffer, before: bool, n: usize) {
        let Some((text, line)) = &self.register else {
            self.clear();
            return;
        };
        let p = self.head(b);
        let row = b.row_col(p).0;
        let count = n.min((64 * 1024 * 1024 / (text.len() + 1)).max(1));
        if matches!(self.mode, Mode::Visual { .. }) {
            let s = if *line {
                format!("{text}\n")
            } else {
                text.clone()
            };
            let r = b.primary();
            b.replace_range(r.start(), r.end(), &s.repeat(count));
            self.normal(b, r.start());
        } else if *line {
            let at = if before { b.pos(row, 0) } else { eol(b, row) };
            let s = if before {
                format!("{text}\n")
            } else {
                format!("\n{text}")
            };
            b.replace_range(at, at, &s.repeat(count));
            self.normal(b, first(b, row + usize::from(!before)));
        } else {
            let at = if before {
                p
            } else {
                next(b, p).min(eol(b, row))
            };
            b.replace_range(at, at, &text.repeat(count));
            self.normal(b, prev(b, b.primary().head));
        }
    }

    fn command(&mut self, b: &mut Buffer, ch: char) {
        let p = self.head(b);
        let (row, col) = b.row_col(p);
        let n = self.limit();
        let bottom = (row + n - 1).min(b.lines() - 1);
        let explicit = self.before > 0 || self.count > 0;
        match std::mem::take(&mut self.pending) {
            Pending::G => {
                if ch == 'g' {
                    self.move_to(b, first(b, (n - 1).min(b.lines() - 1)), false, true);
                } else {
                    self.clear();
                }
                return;
            }
            Pending::Find(mode) => {
                self.last_find = Some((mode, ch));
                if let Some(q) = find_char(b, p, n, mode, ch) {
                    self.move_to(b, q, mode.is_lowercase(), false);
                } else {
                    self.clear();
                }
                return;
            }
            Pending::Object(around) => {
                if let Some(range) = object(b, p, around, ch) {
                    if let Some(op) = self.operator {
                        self.operate(b, op, range, false);
                    } else {
                        self.visual(b, range.start, prev(b, range.end), false);
                    }
                }
                self.clear();
                return;
            }
            Pending::Replace => {
                let mut end = p;
                let hi = eol(b, row);
                for _ in 0..n {
                    if end == hi {
                        self.clear();
                        return;
                    }
                    end = next(b, end);
                }
                b.replace_range(p, end, &ch.to_string().repeat(n));
                self.normal(b, p + n - 1);
                return;
            }
            Pending::None => {}
        }
        if ch.is_ascii_digit() && (ch != '0' || self.count != 0) {
            self.count = (10 * self.count + (ch as usize - '0' as usize)).min(10_000);
            return;
        }
        if !matches!(ch, 'j' | 'k') {
            self.column = None;
        }
        let visual = matches!(self.mode, Mode::Visual { .. });
        if matches!(ch, 'i' | 'a') && (self.operator.is_some() || visual) {
            self.pending = Pending::Object(ch == 'a');
            return;
        }
        if matches!(ch, 'd' | 'c' | 'y' | '>' | '<') || (visual && ch == 'x') {
            let op = if ch == 'x' { 'd' } else { ch };
            if let Mode::Visual { anchor, head, line } = self.mode {
                let r = if line {
                    anchor.min(head)..anchor.max(head)
                } else {
                    b.primary().start()..b.primary().end()
                };
                self.operate(b, op, r, line);
            } else if self.operator == Some(op) {
                self.operate(b, op, p..eol(b, bottom), true);
            } else if self.operator.is_none() {
                self.operator = Some(op);
                self.before = self.count;
                self.count = 0;
            } else {
                self.clear();
            }
            return;
        }
        match ch {
            'g' => self.pending = Pending::G,
            'G' => {
                let row = if explicit {
                    (n - 1).min(b.lines() - 1)
                } else {
                    b.lines() - 1
                };
                self.move_to(b, first(b, row), false, true);
            }
            'h' | 'l' | ' ' => {
                let right = ch != 'h';
                let (lo, hi) = (b.pos(row, 0), eol(b, row));
                let mut q = p;
                for _ in 0..n {
                    let step = b.step(q, right, false).clamp(lo, hi);
                    if q == step {
                        break;
                    }
                    q = step;
                }
                self.move_to(b, q, false, false);
            }
            'j' | 'k' | '+' | '-' => {
                let row = if matches!(ch, 'k' | '-') {
                    row.saturating_sub(n)
                } else {
                    (row + n).min(b.lines() - 1)
                };
                let target = if matches!(ch, '+' | '-') {
                    first(b, row)
                } else {
                    b.pos(row, *self.column.get_or_insert(col))
                };
                self.move_to(b, target, false, true);
            }
            '0' => self.move_to(b, b.pos(row, 0), false, false),
            '^' | '_' => self.move_to(b, first(b, row), false, false),
            '$' => self.move_to(b, eol(b, bottom), false, false),
            'w' | 'W' | 'e' | 'E' | 'b' | 'B' => {
                let mut q = p;
                let change_word = self.operator == Some('c')
                    && matches!(ch, 'w' | 'W')
                    && word_class(b, p, false) != 0;
                for _ in 0..n {
                    let step = word_motion(b, q, ch);
                    if step == q {
                        break;
                    }
                    q = step;
                }
                if change_word {
                    while q > p && word_class(b, prev(b, q), false) == 0 {
                        q = prev(b, q);
                    }
                }
                self.move_to(b, q, matches!(ch, 'e' | 'E'), false);
            }
            'f' | 'F' | 't' | 'T' => self.pending = Pending::Find(ch),
            ';' | ',' => {
                if let Some((mut op, c)) = self.last_find {
                    if ch == ',' {
                        op = match op {
                            'f' => 'F',
                            'F' => 'f',
                            't' => 'T',
                            _ => 't',
                        };
                    }
                    if let Some(q) = find_char(b, p, n, op, c) {
                        self.move_to(b, q, op.is_lowercase(), false);
                    }
                }
                self.clear();
            }
            '{' | '}' => {
                let down = ch == '}';
                let mut q = row;
                for _ in 0..n {
                    let mut content = false;
                    while (down && q + 1 < b.lines()) || (!down && q > 0) {
                        if b.pos(q, 0) < eol(b, q) {
                            content = true;
                        }
                        q = if down { q + 1 } else { q - 1 };
                        if content && b.pos(q, 0) == eol(b, q) {
                            break;
                        }
                    }
                }
                self.move_to(b, b.pos(q, 0), false, false);
            }
            '%' => {
                let ch = b.rope.get_char(p).unwrap_or(' ');
                if "()[]{}".contains(ch)
                    && let Some(r) = object(b, p, true, ch)
                {
                    self.move_to(
                        b,
                        if r.start == p { r.end - 1 } else { r.start },
                        true,
                        false,
                    );
                }
                self.clear();
            }
            _ if self.operator.is_some() => self.clear(),
            'i' => self.insert(b, p),
            'I' => self.insert(b, first(b, row)),
            'a' => self.insert(b, next(b, p).min(eol(b, row))),
            'A' => self.insert(b, eol(b, row)),
            'o' | 'O' => {
                if let Mode::Visual { anchor, head, line } = self.mode {
                    self.visual(b, head, anchor, line);
                } else {
                    let indent: String = b
                        .rope
                        .line(row)
                        .chars()
                        .take_while(|c| matches!(c, ' ' | '\t'))
                        .collect();
                    if ch == 'o' {
                        let at = eol(b, row);
                        b.replace_range(at, at, &format!("\n{indent}"));
                        self.insert(b, at + 1 + indent.len());
                    } else {
                        let at = b.pos(row, 0);
                        b.replace_range(at, at, &format!("{indent}\n"));
                        self.insert(b, at + indent.len());
                    }
                }
            }
            'v' | 'V' => {
                let line = ch == 'V';
                if let Mode::Visual {
                    anchor,
                    line: current,
                    ..
                } = self.mode
                {
                    if current == line {
                        self.normal(b, p);
                    } else {
                        self.visual(b, anchor, p, line);
                    }
                } else {
                    self.visual(b, p, p, line);
                }
                self.clear();
            }
            'D' | 'C' => self.operate(b, ch.to_ascii_lowercase(), p..eol(b, bottom), false),
            'Y' | 'S' => self.operate(
                b,
                if ch == 'Y' { 'y' } else { 'c' },
                p..eol(b, bottom),
                true,
            ),
            'x' | 'X' | 's' => {
                let mut end = p;
                let (lo, hi) = (b.pos(row, 0), eol(b, row));
                for _ in 0..n {
                    let step = b.step(end, ch != 'X', false).clamp(lo, hi);
                    if step == end {
                        break;
                    }
                    end = step;
                }
                self.operate(
                    b,
                    if ch == 's' { 'c' } else { 'd' },
                    p.min(end)..p.max(end),
                    false,
                );
            }
            'r' => self.pending = Pending::Replace,
            'p' | 'P' => self.paste(b, ch == 'P', n),
            'u' => {
                for _ in 0..n {
                    b.undo();
                }
                self.normal(b, b.primary().head);
            }
            'J' => {
                let last = (row + n.max(2) - 1).min(b.lines() - 1);
                if last > row {
                    let at = eol(b, row);
                    let mut text = b.line(row);
                    for i in row + 1..=last {
                        let line = b.line(i);
                        let part = line.trim_start();
                        if !text.is_empty()
                            && !text.ends_with(char::is_whitespace)
                            && !part.is_empty()
                        {
                            text.push(' ');
                        }
                        text.push_str(part);
                    }
                    b.replace_range(b.pos(row, 0), eol(b, last), &text);
                    self.normal(b, at);
                }
                self.clear();
            }
            '~' => {
                let mut end = p;
                for _ in 0..n {
                    if end == eol(b, row) {
                        break;
                    }
                    end = next(b, end);
                }
                let mut text = String::new();
                for c in b.rope.slice(p..end).chars() {
                    if c.is_lowercase() {
                        text.extend(c.to_uppercase());
                    } else {
                        text.extend(c.to_lowercase());
                    }
                }
                b.replace_range(p, end, &text);
                self.normal(b, b.primary().head);
            }
            _ => self.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(text: &str, commands: &str) -> (Vim, Buffer) {
        let mut b = Buffer::new(text);
        let mut v = Vim::default();
        for ch in commands.chars() {
            if !v.handle(&mut b, &Event::Text(ch.to_string())) {
                b.type_text(&ch.to_string());
            }
        }
        (v, b)
    }
    #[test]
    fn motion_counts_and_change() {
        let (v, b) = run("one two three four", "2dwcwX");
        assert_eq!(b.text(), "X four");
        assert_eq!(v.label(), "INSERT");
        assert_eq!(run("a b c d e", "2d2w").1.text(), "e");
        assert_eq!(run("a b c", "wdiw").1.text(), "a  c");
    }
    #[test]
    fn text_objects_and_visual() {
        assert_eq!(run("foo(bar(z))", "f(ci(X").1.text(), "foo(X)");
        assert_eq!(run("abcde", "lvld").1.text(), "ade");
        assert_eq!(run("ab\ncd\nef", "Vjd").1.text(), "ef");
        assert_eq!(run("foo bar", "viwd").1.text(), " bar");
        assert_eq!(run("fn(a, b)", "df,").1.text(), " b)");
    }
    #[test]
    fn line_register_and_undo() {
        assert_eq!(run("a\nb\nc", "jyyP").1.text(), "a\nb\nb\nc");
        assert_eq!(run("a\nb\nc", "2ddp").1.text(), "c\na\nb");
        assert_eq!(run("a\nb\nc", "Gddu").1.text(), "a\nb\nc");
        assert_eq!(run("a\nb\nc", "Gdgg").1.text(), "");
        assert_eq!(run("a\nb\nc", "2Gdd").1.text(), "a\nc");
    }
    #[test]
    fn escape_insert_and_redo() {
        let (mut v, mut b) = run("abc", "Aß");
        let key = |key, modifiers| Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        };
        assert!(v.handle(&mut b, &key(Key::Escape, Default::default())));
        assert_eq!(v.label(), "NORMAL");
        assert_eq!(b.primary().head, 3);
        v.command(&mut b, 'u');
        assert_eq!(b.text(), "abc");
        assert!(v.handle(&mut b, &key(Key::R, eframe::egui::Modifiers::CTRL)));
        assert_eq!(b.text(), "abcß");
        assert!(!v.handle(&mut b, &Event::Text("/".into())));
    }
}
