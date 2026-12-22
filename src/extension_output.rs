//! Extension Output and Debug Console. Registration contains only metadata.
//! The selected channel streams its bounded buffer while this panel is visible.
use super::*;
use std::collections::BTreeMap;
use std::ops::Range;
#[path = "extension_output_header.rs"]
mod header;
pub(super) use header::Native;

const MAX_BYTES: usize = 512 * 1024;
const LEVELS: [&str; 6] = ["Off", "Trace", "Debug", "Info", "Warning", "Error"];
struct Channel {
    name: String,
    owner: String,
    language: String,
    debug: bool,
    log: bool,
    level: usize,
    terminal: bool,
    writable: bool,
}
#[derive(Default)]
pub(super) struct State {
    channels: BTreeMap<u64, Channel>,
    selected: Option<u64>,
    watching: Option<u64>,
    dimensions: Option<(u16, u16)>,
    output: Lines,
    filter: String,
    locked: bool,
    debug: Option<(String, String)>,
    expression: String,
    history: Vec<String>,
    history_at: Option<usize>,
    draft: String,
}
#[derive(Default)]
struct Lines {
    text: String,
    rows: Vec<Range<usize>>,
    stale: bool,
    last_filter: String,
    escape: Escape,
    carriage: bool,
    truncated: bool,
}
#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Control,
    Sequence,
    Title,
    TitleEnd,
}
impl Lines {
    fn append(&mut self, chunk: &str) {
        // Output is inert text. Ignore terminal controls, including split
        // CSI colours, OSC titles and hyperlinks, across chunk boundaries.
        for ch in chunk.chars() {
            match self.escape {
                Escape::Control => {
                    self.escape = match ch {
                        '[' => Escape::Sequence,
                        ']' => Escape::Title,
                        _ => Escape::Text,
                    };
                    continue;
                }
                Escape::Sequence => {
                    if ('@'..='~').contains(&ch) {
                        self.escape = Escape::Text;
                    }
                    continue;
                }
                Escape::Title | Escape::TitleEnd => {
                    self.escape = match ch {
                        '\u{7}' => Escape::Text,
                        '\u{1b}' => Escape::TitleEnd,
                        '\\' if matches!(self.escape, Escape::TitleEnd) => Escape::Text,
                        _ => Escape::Title,
                    };
                    continue;
                }
                Escape::Text => {}
            }
            if self.carriage && ch != '\n' {
                self.text
                    .truncate(self.text.rfind('\n').map_or(0, |i| i + 1));
            }
            self.carriage = false;
            match ch {
                '\u{1b}' => self.escape = Escape::Control,
                '\r' => self.carriage = true,
                '\n' => self.text.push('\n'),
                '\t' => self.text.push_str("    "),
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
                    self.text.extend(ch.escape_unicode())
                }
                _ if !ch.is_control() => self.text.push(ch),
                _ => {}
            }
        }
        if self.text.len() > MAX_BYTES {
            let mut start = self.text.len() - MAX_BYTES;
            while !self.text.is_char_boundary(start) {
                start += 1;
            }
            if let Some(end) = self.text[start..].find('\n').filter(|&n| n < 8192) {
                start += end + 1;
            }
            self.text.drain(..start);
            self.truncated = true;
        }
        self.stale = true;
    }
    fn refresh(&mut self, filter: &str) {
        if !self.stale && self.last_filter == filter {
            return;
        }
        self.last_filter.clear();
        self.last_filter.push_str(filter);
        self.rows.clear();
        let lower = filter.trim().to_lowercase();
        let mut include = Vec::new();
        let mut exclude = Vec::new();
        let mut quote = false;
        let mut start = 0;
        for (index, ch) in lower
            .char_indices()
            .chain(std::iter::once((lower.len(), ',')))
        {
            if ch == '"' {
                quote = !quote;
            }
            let legacy_exclusion = ch == '!' && index > 0 && lower.as_bytes()[index - 1] == b' ';
            if index != lower.len() && (quote || (ch != ',' && !legacy_exclusion)) {
                continue;
            }
            let mut term = lower[start..index].trim();
            let negative = term.starts_with('!');
            if negative {
                term = term[1..].trim_start();
            }
            if let Some(quoted) = term.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                term = quoted;
            }
            if term.starts_with("\\!") {
                term = &term[1..];
            }
            if !term.is_empty() {
                if negative {
                    exclude.push(term);
                } else {
                    include.push(term);
                }
            }
            start = if legacy_exclusion { index } else { index + 1 };
        }
        let mut start = 0;
        for line in self.text.split_inclusive('\n') {
            let trimmed = line.strip_suffix('\n').unwrap_or(line);
            let visible = (include.is_empty() && exclude.is_empty()) || {
                let text = trimmed.to_lowercase();
                (include.is_empty() || include.iter().any(|term| text.contains(*term)))
                    && !exclude.iter().any(|term| text.contains(*term))
            };
            if visible {
                self.rows.push(start..start + trimmed.len());
            }
            start += line.len();
        }
        self.stale = false;
    }
    fn copy(&self) -> String {
        let mut out = String::new();
        for r in &self.rows {
            out.push_str(&self.text[r.clone()]);
            if r.end < self.text.len() {
                out.push('\n');
            }
        }
        out
    }
}
fn clean(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(180)
        .collect()
}
fn severity(text: &str) -> Color32 {
    let c = colors();
    let line = text
        .chars()
        .take(56)
        .collect::<String>()
        .to_ascii_lowercase();
    if line.contains("[error]")
        || line.starts_with("error:")
        || line.starts_with("evaluation failed:")
    {
        c.red
    } else if line.contains("[warn]") || line.starts_with("warning:") {
        c.orange
    } else if line.contains("[debug]") || line.contains("[trace]") {
        c.dim
    } else if line.starts_with("> ") {
        c.link
    } else {
        c.editor_fg
    }
}
impl State {
    fn current(&self, debug: bool) -> Option<u64> {
        if debug {
            self.channels
                .iter()
                .find_map(|(&id, c)| c.debug.then_some(id))
        } else {
            self.selected
                .filter(|id| self.channels.get(id).is_some_and(|c| !c.debug))
        }
    }
    fn message(&mut self, v: &Value) -> Option<(bool, bool, bool)> {
        let action = v["action"].as_str()?;
        if action == "session" {
            self.debug = v["session"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .map(|id| (id.to_owned(), clean(&v["name"])));
            self.history.clear();
            self.history_at = None;
            self.expression.clear();
            self.draft.clear();
            return None;
        }
        let id = v["id"].as_u64()?;
        match action {
            "add" if self.channels.len() < 256 && !self.channels.contains_key(&id) => {
                let name = clean(&v["name"]);
                if name.is_empty() {
                    return None;
                }
                self.channels.insert(
                    id,
                    Channel {
                        name,
                        owner: clean(&v["extension"]),
                        language: clean(&v["language"]),
                        debug: v["debug"] == true,
                        log: v["log"] == true,
                        level: v["level"].as_u64().unwrap_or(3).min(5) as usize,
                        terminal: v["terminal"] == true,
                        writable: v["writable"] == true,
                    },
                );
            }
            "rename" => {
                let name = clean(&v["name"]);
                if !name.is_empty() {
                    self.channels.get_mut(&id)?.name = name;
                }
            }
            "remove" => {
                self.channels.remove(&id);
                if self.selected == Some(id) {
                    self.selected = None;
                    self.filter.clear();
                    self.locked = false;
                }
                if self.watching == Some(id) {
                    self.watching = None;
                    self.output = Default::default();
                }
            }
            "show" | "hide" => {
                let debug = self.channels.get(&id)?.debug;
                if action == "show" && !debug {
                    if self.selected != Some(id) {
                        self.filter.clear();
                        self.locked = false;
                    }
                    self.selected = Some(id);
                }
                if self.current(debug) == Some(id) {
                    return Some((action == "show", debug, v["preserveFocus"] == true));
                }
            }
            "reset" | "append" if self.watching == Some(id) => {
                if action == "reset" {
                    self.output = Default::default();
                }
                self.output.append(v["text"].as_str()?);
            }
            "level" => {
                if let Some(level) = v["level"].as_u64().filter(|n| *n < 6) {
                    self.channels.get_mut(&id)?.level = level as usize;
                }
            }
            _ => {}
        }
        None
    }
    fn watch(&mut self, host: &Host, id: Option<u64>) -> bool {
        if self.watching != id {
            if !host.send(json!({"op":"outputControl","action":"watch","id":id})) {
                return false;
            }
            self.watching = id;
            self.dimensions = None;
            self.history.clear();
            self.history_at = None;
            self.expression.clear();
            self.draft.clear();
            self.output = Default::default();
        }
        true
    }
    fn command(&self, host: &Host, action: &str, mut fields: Value) -> bool {
        let Some(id) = self.watching else {
            return false;
        };
        fields["op"] = json!("outputControl");
        fields["id"] = json!(id);
        fields["action"] = json!(action);
        host.send(fields)
    }
    fn debug_toolbar(&mut self, ui: &mut Ui, host: &Host, focus: bool) {
        let Some(channel) = self.current(true).and_then(|id| self.channels.get(&id)) else {
            return;
        };
        let name = self
            .debug
            .as_ref()
            .map(|(_, n)| n)
            .unwrap_or(&channel.name)
            .clone();
        ui.spacing_mut().item_spacing = vec2(4., 2.);
        ui.horizontal(|ui| {
            let width = (ui.available_width() * 0.31).clamp(72., 220.);
            ui.add_sized(
                vec2(width, 22.),
                Label::new(RichText::new(name).font(semibold(12.))).truncate(),
            );
            if ui.available_width() > 150. {
                let filter = ui.add_sized(
                    vec2((ui.available_width() - 91.).max(40.), 23.),
                    TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter")
                        .char_limit(4096)
                        .font(FontId::proportional(12.))
                        .margin(Margin::symmetric(7, 3)),
                );
                if focus {
                    filter.request_focus();
                }
                if (filter.has_focus() || filter.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Escape))
                {
                    self.filter.clear();
                }
            }
            if btn(ui, icons::CLEAR_ALL, "Clear Console") {
                self.command(host, "clear", json!({}));
            }
            if btn(ui, icons::COPY, "Copy Visible Output") {
                self.output.refresh(&self.filter);
                ui.ctx().copy_text(self.output.copy());
            }
            if btn(
                ui,
                if self.locked { "\u{eb74}" } else { "\u{ea75}" },
                if self.locked {
                    "Resume Scrolling"
                } else {
                    "Toggle Scroll Lock"
                },
            ) {
                self.locked = !self.locked;
            }
        });
    }
    fn move_history(&mut self, direction: isize) {
        let len = self.history.len();
        if len == 0 {
            return;
        }
        let current = self.history_at.unwrap_or(len);
        if current == len {
            self.draft = self.expression.clone();
        }
        let next = current.saturating_add_signed(direction).min(len);
        self.history_at = (next < len).then_some(next);
        self.expression = self.history.get(next).unwrap_or(&self.draft).clone();
    }
    fn evaluator(&mut self, ui: &mut Ui, host: &Host, debug: bool, focus: bool) {
        let session = self.debug.as_ref().map(|(id, _)| id.clone());
        let hint = if debug {
            "Evaluate in the active debug session"
        } else {
            "Send a line to the extension terminal"
        };
        let tip = if debug {
            "Evaluate (Enter)"
        } else {
            "Send (Enter)"
        };
        ui.horizontal(|ui| {
            let id = ui.id().with(("extension-input", self.watching, &session));
            let enter = ui.memory(|m| m.has_focus(id))
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
            if debug && ui.memory(|m| m.has_focus(id)) {
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                    self.move_history(-1);
                }
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                    self.move_history(1);
                }
            }
            ui.label(
                RichText::new(icons::CHEVRON_RIGHT)
                    .color(colors().link)
                    .size(16.),
            );
            let input = ui.add_sized(
                vec2((ui.available_width() - 30.).max(50.), 25.),
                TextEdit::singleline(&mut self.expression)
                    .id(id)
                    .hint_text(hint)
                    .font(FontId::monospace(13.))
                    .char_limit(65536)
                    .margin(Margin::symmetric(6, 4)),
            );
            if input.changed() {
                self.history_at = None;
            }
            if focus {
                input.request_focus();
            }
            if btn(ui, "\u{ec0f}", tip) || enter {
                if !debug {
                    if !self.expression.chars().any(char::is_control)
                        && self.command(host, "terminalInput", json!({"text":self.expression}))
                    {
                        self.expression.clear();
                        input.request_focus();
                    }
                    return;
                }
                if self.expression.trim().is_empty()
                    || !self.command(
                        host,
                        "evaluate",
                        json!({"expression":self.expression,"session":session}),
                    )
                {
                    return;
                }
                if self.history.last() != Some(&self.expression) {
                    self.history.push(std::mem::take(&mut self.expression));
                    if self.history.len() > 60 {
                        self.history.remove(0);
                    }
                } else {
                    self.expression.clear();
                }
                self.history_at = None;
                self.draft.clear();
                input.request_focus();
            }
        });
    }
    fn body(
        &mut self,
        ui: &mut Ui,
        native: &mut Native,
        height: f32,
        debug: bool,
        size: f32,
        focus: bool,
    ) {
        let built_in = !debug && self.selected.is_none();
        let id = if built_in {
            native.id()
        } else {
            Id::new(("output-body", self.watching))
        };
        let lines = if built_in {
            native.lines()
        } else {
            &mut self.output
        };
        lines.refresh(&self.filter);
        let line_height = (size * 1.36).round().max(15.);
        if lines.rows.is_empty() {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
            if response.clicked() || focus {
                response.request_focus();
            }
            let message = if !self.filter.is_empty() {
                Some("No matching output.")
            } else if debug && self.debug.is_none() {
                Some("Start an extension debug session to use the console.")
            } else {
                None
            };
            if let Some(message) = message {
                ui.painter_at(rect).text(
                    rect.min,
                    Align2::LEFT_TOP,
                    message,
                    FontId::proportional(13.),
                    colors().dim,
                );
            } else if response.has_focus() || focus {
                ui.painter_at(rect).vline(
                    rect.left() + 1.,
                    rect.top()..=rect.top() + line_height,
                    Stroke::new(1.5f32, colors().editor_fg),
                );
            }
            return;
        }
        let text = &lines.text;
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::both()
            .id_salt(id)
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .stick_to_bottom(!self.locked)
            .show_rows(ui, line_height, lines.rows.len(), |ui, range| {
                for index in range {
                    let line = &text[lines.rows[index].clone()];
                    let line = if line.len() > 8192 {
                        let mut end = 8192;
                        while !line.is_char_boundary(end) {
                            end -= 1;
                        }
                        &line[..end]
                    } else {
                        line
                    };
                    let label = RichText::new(line)
                        .font(FontId::monospace(size))
                        .line_height(Some(line_height))
                        .color(severity(line));
                    ui.add(Label::new(label).extend().selectable(true));
                }
            });
    }
}
impl App {
    pub(super) fn receive_output(&mut self, v: &Value) {
        if self.trusted
            && self.extensions.running()
            && let Some((show, debug, keep_focus)) = self.extensions.output.message(v)
        {
            self.extension_output_visibility(show, debug, keep_focus);
        }
    }
    pub(super) fn release_output(&mut self) {
        if (!self.terminal_open
            || !matches!(self.panel.tab, panel::Tab::Debug | panel::Tab::Output))
            && let Some(host) = self.extensions.host.as_ref()
        {
            self.extensions.output.watch(host, None);
        }
    }
    pub(crate) fn extension_output_ui(&mut self, ui: &mut Ui, debug: bool) {
        let focus = std::mem::take(&mut self.panel.focus);
        let state = &mut self.extensions.output;
        egui::Frame::NONE
            .inner_margin(if debug {
                Margin::symmetric(9, 4)
            } else {
                Margin {
                    left: 20,
                    right: 4,
                    top: 3,
                    bottom: 0,
                }
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.;
                let host = self.extensions.host.as_ref().filter(|_| self.trusted);
                if host.is_none() {
                    state.selected = None;
                }
                let current = state.current(debug);
                if debug && (current.is_none() || host.is_none()) {
                    ui.weak("Start an extension debug session to use the console.");
                    return;
                }
                let evaluate = debug && state.debug.is_some()
                    || current
                        .and_then(|id| state.channels.get(&id))
                        .is_some_and(|c| c.terminal && c.writable);
                if let Some(host) = host {
                    if debug {
                        state.debug_toolbar(ui, host, focus && !evaluate);
                    }
                    if !state.watch(host, current) {
                        ui.ctx().request_repaint_after(Duration::from_millis(16));
                        return;
                    }
                }
                let height = (ui.available_height() - if evaluate { 31. } else { 0. }).max(18.);
                let size = self.prefs.size.clamp(9., 42.);
                if state
                    .watching
                    .and_then(|id| state.channels.get(&id))
                    .is_some_and(|c| c.terminal)
                    && let Some(host) = host
                {
                    let cell = ui
                        .painter()
                        .layout_no_wrap(
                            "M".to_string(),
                            FontId::monospace(size),
                            colors().editor_fg,
                        )
                        .size()
                        .x
                        .max(1.);
                    let cols = ((ui.available_width() / cell).floor() as u16).max(1);
                    let rows = ((height / (size * 1.36).round().max(15.)).floor() as u16).max(1);
                    if state.dimensions != Some((cols, rows))
                        && state.command(host, "terminalSize", json!({"columns":cols,"rows":rows}))
                    {
                        state.dimensions = Some((cols, rows));
                    }
                }
                ui.scope(|ui| {
                    state.body(
                        ui,
                        &mut self.extensions.native_output,
                        height,
                        debug,
                        size,
                        focus && !evaluate,
                    )
                });
                if evaluate && let Some(host) = host {
                    state.evaluator(ui, host, debug, focus);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inert_log_handles_split_ansi_unicode_crlf_and_negative_filters() {
        let mut lines = Lines::default();
        for part in [
            "\x1b[3",
            "1mred\x1b[0m\r",
            "\n",
            "10%\r25%\r100%\n",
            "\x1b]8;;https://hidden",
            "\x07link\x1b]8;;\x1b",
            "\\\n[info] 🥝one\n[info] 🥝two",
        ] {
            lines.append(part);
        }
        lines.refresh("");
        assert_eq!(lines.copy(), "red\n100%\nlink\n[info] 🥝one\n[info] 🥝two");
        lines.stale = true;
        lines.refresh("INFO !one");
        assert_eq!(lines.copy(), "[info] 🥝two");
        lines.append(&"🪴".repeat(MAX_BYTES / 4));
        lines.refresh("");
        assert!(lines.truncated && lines.text.len() <= MAX_BYTES);
        assert!(lines.copy().starts_with('🪴'));
    }
    #[test]
    fn debug_history_restores_draft_and_resets_on_session_change() {
        let mut state = State {
            expression: "temporary".into(),
            history: vec!["x".into(), "y".into()],
            ..Default::default()
        };
        state.move_history(-1);
        assert_eq!(state.expression, "y");
        state.move_history(-1);
        assert_eq!(state.expression, "x");
        state.move_history(1);
        state.move_history(1);
        assert_eq!(state.expression, "temporary");
        state.message(&json!({"action":"session","session":"next","name":"another"}));
        assert!(state.history.is_empty() && state.expression.is_empty());
    }
    fn panel(ctx: &Context, app: &mut App, debug: bool, width: f32) -> Vec<(String, Rect)> {
        let full = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 270.))),
                focused: true,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if !debug {
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 27.),
                            Layout::right_to_left(Align::Center),
                            |ui| app.extension_output_actions(ui),
                        );
                    }
                    app.extension_output_ui(ui, debug)
                });
            },
        );
        full.shapes
            .into_iter()
            .filter_map(|s| {
                if let Shape::Text(t) = s.shape {
                    Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                } else {
                    None
                }
            })
            .collect()
    }
    #[test]
    fn output_panel_watches_one_visible_channel_and_ignores_stale_data() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![], None);
        app.trusted = true;
        let (tx, recv) = mpsc::sync_channel(12);
        let (_send, rx) = mpsc::channel();
        app.extensions.host = Some(Host {
            tx: Some(tx),
            rx,
            child: None,
            dir: None,
        });
        let read = || recv.try_recv().unwrap().0;
        app.receive_output(&json!({"id":1,"action":"add","name":"Debug Console","debug":true}));
        app.receive_output(&json!({"id":2,"action":"add","name":"Server","log":true}));
        app.receive_output(&json!({"id":2,"action":"show","preserveFocus":true}));
        assert_eq!(app.panel.tab, panel::Tab::Output);
        assert!(app.terminal_open && !app.panel.focus);
        panel(&ctx, &mut app, false, 900.);
        assert_eq!(
            read(),
            json!({"op":"outputControl","action":"watch","id":2})
        );
        app.receive_output(&json!({"id":2,"action":"reset","text":"hello world\nresult: ok"}));
        app.receive_output(&json!({"id":1,"action":"append","text":"stale"}));
        let labels = panel(&ctx, &mut app, false, 900.);
        for line in ["hello world", "result: ok", "Server"] {
            let rect = labels
                .iter()
                .find(|(s, _)| s == line)
                .unwrap_or_else(|| panic!("Missing {line} in {labels:?}"))
                .1;
            assert!(
                rect.left() >= 0.
                    && rect.right() < 900.
                    && rect.top() >= 0.
                    && rect.bottom() < 270.,
                "{line}: {rect:?}"
            );
        }
        assert!(!app.extensions.output.output.text.contains("stale"));
        app.receive_output(&json!({"id":1,"action":"show","preserveFocus":false}));
        app.receive_output(&json!({"action":"session","session":"test","name":"Live session"}));
        assert_eq!(app.panel.tab, panel::Tab::Debug);
        assert!(app.panel.focus);
        panel(&ctx, &mut app, true, 510.);
        assert_eq!(read()["id"], 1);
        app.receive_output(&json!({"id":1,"action":"reset","text":"Debug line\n"}));
        let labels = panel(&ctx, &mut app, true, 510.);
        assert!(
            labels
                .iter()
                .any(|(s, r)| s == "Debug line" && r.left() >= 0.)
        );
        assert!(
            labels
                .iter()
                .any(|(s, r)| s.contains("Evaluate") && r.bottom() < 270.),
            "{labels:?}"
        );
        app.receive_output(&json!({"id":2,"action":"hide"}));
        assert!(app.terminal_open);
        app.receive_output(&json!({"id":1,"action":"hide"}));
        assert!(!app.terminal_open);
        app.release_output();
        assert_eq!(
            read(),
            json!({"op":"outputControl","action":"watch","id":null})
        );
        app.receive_output(
            &json!({"id":3,"action":"add","name":"Tool","terminal":true,"writable":true}),
        );
        app.receive_output(&json!({"id":3,"action":"show"}));
        let labels = panel(&ctx, &mut app, false, 590.);
        assert!(
            labels
                .iter()
                .any(|(s, r)| s.contains("Send a line") && r.bottom() < 270.),
            "{labels:?}"
        );
        assert_eq!(read()["id"], 3);
        let size = read();
        assert_eq!(size["action"], "terminalSize");
        assert!(size["columns"].as_u64().unwrap() > 30);
        panel(&ctx, &mut app, false, 590.);
        assert!(recv.try_recv().is_err());
        panel(&ctx, &mut app, false, 850.);
        assert_eq!(read()["action"], "terminalSize");
    }
}
