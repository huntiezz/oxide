//! Search a private VT snapshot on a background worker. Keep the shell's
//! scroll position intact until the user actually chooses a result.
use super::{Cell, Shared, colors};
use crate::{icons as i, style::btn};
use eframe::egui::{self, *};
use regex::RegexBuilder;
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use vt100::Screen;

const LIMIT: usize = 10_000;
const MAX_LINE: usize = 128 * 1024;
const DEBOUNCE: Duration = Duration::from_millis(70);

#[derive(Clone, Default, PartialEq, Eq)]
struct Query {
    text: String,
    case: bool,
    whole: bool,
    regex: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    begin: Cell,
    end: Cell,
}
#[derive(Default)]
struct Results {
    items: Vec<Hit>,
    clipped: bool,
    history: usize,
    rows: u16,
}
impl Results {
    fn centered(&self, index: usize) -> Option<usize> {
        let row = usize::from(self.items.get(index)?.begin.0);
        Some(
            self.history
                .saturating_sub(row.saturating_sub(usize::from(self.rows) / 2)),
        )
    }
}

pub(super) fn history_size(screen: &mut Screen) -> usize {
    let old = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let history = screen.scrollback();
    screen.set_scrollback(old);
    history
}

pub(super) fn all_text(screen: &mut Screen) -> String {
    let original = screen.scrollback();
    let history = history_size(screen);
    let (rows, cols) = screen.size();
    let mut output = String::new();
    if rows == 0 {
        return output;
    }
    let mut top = 0;
    while top < history + usize::from(rows) {
        let offset = history.saturating_sub(top);
        screen.set_scrollback(offset);
        let first = top - (history - offset);
        for (row, text) in screen.rows(0, cols).enumerate().skip(first) {
            output.push_str(&text);
            if !screen.row_wrapped(row as u16) {
                output.push('\n');
            }
        }
        top += usize::from(rows) - first;
    }
    screen.set_scrollback(original);
    output.truncate(output.trim_end_matches('\n').len());
    output
}

impl Query {
    fn scan(&self, screen: &mut Screen) -> Result<Results, String> {
        let saved = screen.scrollback();
        let history = history_size(screen);
        let (rows, cols) = screen.size();
        let mut results = Results {
            history,
            rows,
            ..Default::default()
        };
        if self.text.is_empty() || rows == 0 || cols == 0 {
            return Ok(results);
        }
        let mut pattern = if self.regex {
            self.text.clone()
        } else {
            regex::escape(&self.text)
        };
        if self.whole {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!self.case)
            .nest_limit(48)
            .size_limit(1024 * 1024)
            .dfa_size_limit(1024 * 1024)
            .build()
            .map_err(|e| e.to_string())?;
        let mut matches = VecDeque::new();
        // One entry per cell records the UTF-8 start and display width. A
        // full-width glyph and its continuation occupy one search position.
        let mut map: Vec<(usize, Cell, u16)> = Vec::new();
        let mut text = String::new();
        let mut top = 0usize;
        let total = history + usize::from(rows);
        while top < total {
            let offset = history.saturating_sub(top);
            screen.set_scrollback(offset);
            let page_start = history - offset;
            let first = top - page_start;
            for row in first as u16..rows {
                for col in 0..cols {
                    let Some(cell) = screen.cell(row, col) else {
                        continue;
                    };
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    let width = if cell.is_wide() { 2 } else { 1 };
                    map.push((text.len(), (top as u16, col), width));
                    if cell.has_contents() {
                        text.push_str(cell.contents());
                    } else {
                        text.push(' ');
                    }
                }
                top += 1;
                if screen.row_wrapped(row) && top < total && text.len() < MAX_LINE {
                    continue;
                }
                for found in regex
                    .find_iter(text.trim_end_matches(' '))
                    .filter(|m| !m.is_empty())
                {
                    let start = map
                        .partition_point(|(offset, _, _)| *offset <= found.start())
                        .saturating_sub(1);
                    let end = map
                        .partition_point(|(offset, _, _)| *offset < found.end())
                        .saturating_sub(1);
                    let (_, begin, _) = map[start];
                    let (_, (row, col), width) = map[end];
                    if matches.len() >= LIMIT {
                        matches.pop_front();
                        results.clipped = true;
                    }
                    matches.push_back(Hit {
                        begin,
                        end: (row, (col + width).min(cols)),
                    });
                }
                map.clear();
                text.clear();
            }
        }
        screen.set_scrollback(saved);
        results.items = matches.into();
        Ok(results)
    }
}

struct Reply {
    query: Query,
    version: u64,
    result: Result<Results, String>,
}

#[derive(Default)]
pub(super) struct Search {
    pub open: bool,
    focus_next: bool,
    query: Query,
    changed: Option<Instant>,
    pending: Option<Receiver<Reply>>,
    version: u64,
    results: Results,
    index: usize,
    error: Option<String>,
    needs_reveal: bool,
}

impl Search {
    #[cfg(feature = "visual-tests")]
    pub(super) fn capture_ready(&self) -> bool {
        !self.open
            || self.changed.is_none() && self.pending.is_none() && !self.results.items.is_empty()
    }
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.results.items.len()
    }

    fn invalidate(&mut self) {
        self.error = None;
        self.results = Results::default();
        self.index = 0;
        self.changed = Some(Instant::now());
        self.needs_reveal = true;
    }
    pub fn start(&mut self, selection: Option<String>) {
        if let Some(text) = selection
            .filter(|text| !text.is_empty() && !text.contains(['\n', '\r']) && text.len() <= 1024)
        {
            self.query.text = text;
        }
        self.open = true;
        self.focus_next = true;
        self.invalidate();
    }

    pub fn focused(&self, ctx: &Context, id: Id) -> bool {
        self.open && (self.focus_next || ctx.memory(|m| m.has_focus(id.with("query"))))
    }

    pub fn advance(&mut self, back: bool) {
        let size = self.results.items.len();
        if size != 0 {
            self.index = if back {
                (self.index + size - 1) % size
            } else {
                (self.index + 1) % size
            };
            self.needs_reveal = true;
        }
    }

    pub fn poll(&mut self, ctx: &Context, shared: &Shared, version: u64) -> Option<usize> {
        if !self.open {
            return None;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(reply) => {
                    self.pending = None;
                    if reply.query == self.query {
                        self.version = reply.version;
                        match reply.result {
                            Ok(results) => {
                                self.index = if self.needs_reveal {
                                    results.items.len().saturating_sub(1)
                                } else {
                                    self.index.min(results.items.len().saturating_sub(1))
                                };
                                self.results = results;
                                self.error = None;
                            }
                            Err(e) => {
                                self.error = Some(e);
                                self.results = Results::default();
                                self.needs_reveal = false;
                            }
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.error = Some("The terminal search worker stopped.".into());
                    self.version = version;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.query.text.is_empty() {
            self.changed = None;
            self.version = version;
            return None;
        }
        // Throttle rapidly-changing output. An already-running search finishes
        // before starting another, so typing cannot queue unbounded snapshots.
        if self.version != version && self.changed.is_none() && self.pending.is_none() {
            self.changed = Some(Instant::now());
        }
        if self.pending.is_none()
            && let Some(since) = self.changed
        {
            if since.elapsed() < DEBOUNCE {
                ctx.request_repaint_after(DEBOUNCE.saturating_sub(since.elapsed()));
            } else {
                self.changed = None;
                let shared = shared.clone();
                let query = self.query.clone();
                let ctx = ctx.clone();
                let (tx, rx) = mpsc::channel();
                let spawned = std::thread::Builder::new()
                    .name("oxide-terminal-search".into())
                    .spawn(move || {
                        let (mut screen, version) = {
                            let Ok(state) = shared.lock() else { return };
                            (state.parser.screen().clone(), state.version)
                        };
                        let result = query.scan(&mut screen);
                        let _ = tx.send(Reply {
                            query,
                            version,
                            result,
                        });
                        ctx.request_repaint();
                    });
                if let Err(e) = spawned {
                    self.error = Some(e.to_string());
                    self.version = version;
                } else {
                    self.pending = Some(rx);
                }
            }
        }
        if self.needs_reveal && !self.results.items.is_empty() {
            self.needs_reveal = false;
            return self.results.centered(self.index);
        }
        None
    }
    pub fn paint(&self, p: &Painter, grid: Rect, cell: Vec2, offset: usize, version: u64) {
        if !self.open || self.version != version || self.results.items.is_empty() {
            return;
        }
        let first = self.results.history.saturating_sub(offset) as u16;
        let last = first + self.results.rows;
        let items = &self.results.items;
        let skip = items.partition_point(|item| item.end.0 < first);
        for (index, hit) in items
            .iter()
            .enumerate()
            .skip(skip)
            .take_while(|(_, h)| h.begin.0 < last)
        {
            let current = index == self.index;
            for row in hit.begin.0.max(first)..=hit.end.0.min(last - 1) {
                let y = grid.top() + f32::from(row - first) * cell.y;
                let left = if row == hit.begin.0 {
                    grid.left() + f32::from(hit.begin.1) * cell.x
                } else {
                    grid.left()
                };
                let right = if row == hit.end.0 {
                    grid.left() + f32::from(hit.end.1) * cell.x
                } else {
                    grid.right()
                };
                let rect = Rect::from_min_max(pos2(left, y), pos2(right, y + cell.y));
                let color = if current {
                    colors().find_match
                } else {
                    colors().selection_highlight
                };
                p.rect_filled(
                    rect,
                    1,
                    color.gamma_multiply(if current { 0.72 } else { 0.55 }),
                );
                if current {
                    p.rect_stroke(
                        rect,
                        1,
                        Stroke::new(1f32, colors().focus),
                        StrokeKind::Inside,
                    );
                }
            }
        }
    }
    /// Return true if the find widget closed and keyboard focus should be
    /// restored to the owning terminal.
    pub fn ui(&mut self, ctx: &Context, id: Id, rect: Rect) -> bool {
        if !self.open {
            return false;
        }
        let width = (rect.width() - 20.).clamp(125., 392.);
        let mut close = false;
        let mut change = false;
        let mut navigate = None;
        let input = id.with("query");
        let focused = self.focused(ctx, id);
        if focused {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                close = true;
            }
            for (mods, back) in [(Modifiers::SHIFT, true), (Modifiers::NONE, false)] {
                if ctx
                    .input_mut(|i| i.consume_key(mods, Key::Enter) || i.consume_key(mods, Key::F3))
                {
                    navigate = Some(back);
                }
            }
        }
        Area::new(id.with("search"))
            .fixed_pos(pos2(
                (rect.right() - width - 13.).max(rect.left()),
                rect.top() + 1.,
            ))
            .order(Order::Foreground)
            .movable(false)
            .constrain_to(rect)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(colors().menu)
                    .stroke(Stroke::new(1f32, colors().surface_edge))
                    .inner_margin(5)
                    .corner_radius(4)
                    .show(ui, |ui| {
                        ui.set_width((width - 12.).max(60.));
                        ui.spacing_mut().item_spacing = vec2(1., 2.);
                        ui.horizontal(|ui| {
                            let wide = width >= 305.;
                            let roomy = width >= 195.;
                            let controls = if wide {
                                220.
                            } else if roomy {
                                84.
                            } else {
                                30.
                            };
                            let mut output = TextEdit::singleline(&mut self.query.text)
                                .id(input)
                                .hint_text("Find")
                                .desired_width((width - controls).max(46.))
                                .char_limit(1024)
                                .show(ui);
                            change = output.response.changed();
                            if self.focus_next {
                                output.response.request_focus();
                                let range = egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(self.query.text.chars().count()),
                                );
                                output.state.cursor.set_char_range(Some(range));
                                output.state.store(ctx, input);
                                self.focus_next = false;
                            }
                            if wide {
                                for (flag, icon, title) in [
                                    (&mut self.query.case, i::CASE_SENSITIVE, "Match Case"),
                                    (&mut self.query.whole, i::WHOLE_WORD, "Match Whole Word"),
                                    (&mut self.query.regex, i::REGEX, "Use Regular Expression"),
                                ] {
                                    if ui
                                        .add_sized(
                                            [23., 22.],
                                            Button::new(RichText::new(icon).size(16.))
                                                .selected(*flag)
                                                .frame(*flag),
                                        )
                                        .on_hover_text(title)
                                        .clicked()
                                    {
                                        *flag = !*flag;
                                        change = true;
                                        self.focus_next = true;
                                    }
                                }
                                let count = self.results.items.len();
                                let text = if self.query.text.is_empty() {
                                    String::new()
                                } else if self.pending.is_some() || self.changed.is_some() {
                                    "…".into()
                                } else if count == 0 {
                                    "No results".into()
                                } else {
                                    format!(
                                        "{}/{}{}",
                                        self.index + 1,
                                        count,
                                        if self.results.clipped { "+" } else { "" }
                                    )
                                };
                                ui.add_sized(
                                    [55., 20.],
                                    Label::new(RichText::new(text).size(11.).color(colors().dim))
                                        .truncate(),
                                );
                            }
                            if roomy {
                                if btn(ui, i::CHEVRON_UP, "Previous Match (Shift+Enter)") {
                                    navigate = Some(true);
                                }
                                if btn(ui, i::CHEVRON_DOWN, "Next Match (Enter)") {
                                    navigate = Some(false);
                                }
                            }
                            if btn(ui, i::CLOSE, "Close (Escape)") {
                                close = true;
                            }
                        });
                        if let Some(error) = &self.error {
                            ui.add(
                                Label::new(
                                    RichText::new("Invalid search pattern").color(colors().red),
                                )
                                .truncate(),
                            )
                            .on_hover_text(error);
                        }
                    });
            });
        if ctx.memory(|m| m.has_focus(input)) {
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    input,
                    EventFilter {
                        escape: true,
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
        }
        if change {
            self.invalidate();
            ctx.request_repaint();
        }
        if let Some(back) = navigate {
            self.advance(back);
            ctx.request_repaint();
        }
        if close {
            self.open = false;
            self.focus_next = false;
            self.pending = None;
            self.results = Results::default();
            ctx.request_repaint();
        }
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scan(rows: u16, cols: u16, output: &str, needle: &str) -> Results {
        let mut parser = vt100::Parser::new(rows, cols, 100);
        parser.process(output.as_bytes());
        let query = Query {
            text: needle.to_owned(),
            ..Default::default()
        };
        let results = query.scan(parser.screen_mut()).unwrap();
        assert_eq!(parser.screen().scrollback(), 0);
        results
    }
    #[test]
    fn search_maps_wide_characters_and_wraps_back_to_cells() {
        let hits = scan(3, 8, "🦀rg alpha", "RG ALPHA");
        assert_eq!(
            hits.items,
            [Hit {
                begin: (0, 2),
                end: (1, 2)
            }]
        );
    }
    #[test]
    fn scrollback_pages_are_searched_once_even_on_partial_pages() {
        let hits = scan(
            3,
            20,
            "one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\nseven",
            "e",
        );
        assert_eq!(hits.history, 4);
        assert_eq!(hits.items.len(), 6);
        assert_eq!(hits.centered(0), Some(4));
        assert_eq!(hits.centered(5), Some(0));
    }
    #[test]
    fn match_case_words_and_regex_use_the_same_search_path() {
        let mut p = vt100::Parser::new(3, 40, 4);
        p.process(b"apple APPLE apples apple1 pear42");
        let mut q = Query {
            text: "apple".into(),
            ..Default::default()
        };
        assert_eq!(q.scan(p.screen_mut()).unwrap().items.len(), 4);
        q.whole = true;
        assert_eq!(q.scan(p.screen_mut()).unwrap().items.len(), 2);
        q.case = true;
        assert_eq!(q.scan(p.screen_mut()).unwrap().items.len(), 1);
        q.regex = true;
        q.text = r"pear\d+".into();
        assert_eq!(q.scan(p.screen_mut()).unwrap().items.len(), 1);
        q.text = "(".into();
        assert!(q.scan(p.screen_mut()).is_err());
    }
    #[test]
    fn copying_history_preserves_soft_wraps_and_scroll_position() {
        let mut p = vt100::Parser::new(3, 5, 50);
        p.process(b"abcdefghij\r\nsecond\r\nabc\r\nlast");
        p.screen_mut().set_scrollback(2);
        let saved = p.screen().scrollback();
        assert_eq!(all_text(p.screen_mut()), "abcdefghij\nsecond\nabc\nlast");
        assert_eq!(p.screen().scrollback(), saved);
    }
}
