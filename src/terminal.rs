//! Integrated terminal. VT parsing, shell I/O and process lifetime stay off the UI thread.
//! ANSI defaults ported from Code - OSS, terminal/common/terminalColorRegistry.ts
//! Copyright (c) Microsoft Corporation. Licensed under the MIT license.

use crate::style::palette as colors;
use eframe::egui::{self, Color32, Context, Event, FontId, Key, Modifiers, Rect, Ui, Vec2, vec2};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};
use vt100::{Color, Parser, Screen};

const ANSI: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
    0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xe5e5e5,
];

fn color(c: Color, default: Color32, bright: bool) -> Color32 {
    match c {
        Color::Default => default,
        Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        Color::Idx(i @ 0..=15) => {
            let i = if bright && i < 8 { i + 8 } else { i };
            let [_, r, g, b] = ANSI[i as usize].to_be_bytes();
            Color32::from_rgb(r, g, b)
        }
        Color::Idx(i @ 16..=231) => {
            let n = i - 16;
            let level = |v| if v == 0 { 0 } else { 55 + 40 * v };
            Color32::from_rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        Color::Idx(i) => Color32::from_gray(8 + 10 * (i - 232)),
    }
}

// ConPTY requests the inherited cursor location at startup. Reply through
// the same writer queue as keyboard input, even when the panel is hidden.
struct Replies(Sender<Vec<u8>>);
impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut Screen,
        first: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        code: char,
    ) {
        if first.is_some() {
            return;
        }
        let param = params.first().and_then(|v| v.first()).copied().unwrap_or(0);
        let reply = match (code, param) {
            ('n', 6) => {
                let (r, c) = screen.cursor_position();
                format!("\x1b[{};{}R", r + 1, (c + 1).min(screen.size().1))
            }
            ('n', 5) => "\x1b[0n".into(),
            ('c', 0) => "\x1b[?1;2c".into(),
            _ => return,
        };
        let _ = self.0.send(reply.into_bytes());
    }
}

struct State {
    parser: Parser<Replies>,
    dirty: bool,
    exit: Option<String>,
    // Outer None means spawn is still pending. Some backends lack a PID.
    child_pid: Option<Option<u32>>,
}

type Shared = Arc<Mutex<State>>;

#[cfg(windows)]
fn shell(task: Option<&str>) -> CommandBuilder {
    let system =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()));
    let mut cmd =
        CommandBuilder::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    cmd.args(["-NoLogo", "-NoProfile"]);
    if let Some(task) = task {
        cmd.args(["-NoExit", "-Command", task]);
    }
    cmd.env("POWERSHELL_TELEMETRY_OPTOUT", "1");
    cmd
}

#[cfg(not(windows))]
fn shell(task: Option<&str>) -> CommandBuilder {
    unix_shell(std::env::var_os("SHELL").map(PathBuf::from), task)
}

#[cfg(not(windows))]
fn unix_shell(preferred: Option<PathBuf>, task: Option<&str>) -> CommandBuilder {
    use std::os::unix::fs::PermissionsExt;
    let defaults = if cfg!(target_os = "macos") {
        ["/bin/zsh", "/bin/bash"]
    } else {
        ["/bin/bash", "/bin/zsh"]
    };
    let path = preferred
        .into_iter()
        .chain(defaults.map(PathBuf::from))
        .find(|path| {
            // Task arguments are quoted by tasks.rs for POSIX shells. An
            // interactive shell such as fish can still be the user's default.
            let name = path.file_name().and_then(|s| s.to_str());
            (task.is_none() || matches!(name, Some("sh" | "bash" | "zsh" | "dash" | "ksh")))
                && path.is_absolute()
                && path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    let mut cmd = CommandBuilder::new(path);
    if let Some(task) = task {
        cmd.args(["-c", task]);
    } else if cfg!(target_os = "macos") {
        cmd.arg("-l");
    }
    cmd
}

struct Worker {
    shared: Shared,
    ctx: Context,
    input: Receiver<Vec<u8>>,
    sizes: Receiver<PtySize>,
}

impl Worker {
    fn serve(self, size: PtySize, dir: PathBuf, mut cmd: CommandBuilder) -> Result<String, String> {
        if !dir.is_dir() {
            return Err(format!("Missing working directory {}", dir.display()));
        }
        cmd.cwd(dir);
        cmd.env("DO_NOT_TRACK", "1");
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| e.to_string())?;
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let ctx = self.ctx.clone();
        let state = self.shared.clone();
        thread::spawn(move || {
            let mut chunk = [0; 8192];
            while let Ok(n) = reader.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let mut data = state.lock().unwrap();
                data.parser.process(&chunk[..n]);
                let notify = !std::mem::replace(&mut data.dirty, true);
                drop(data);
                if notify {
                    ctx.request_repaint();
                }
            }
        });
        thread::spawn(move || {
            for bytes in self.input {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        self.shared.lock().unwrap().child_pid = Some(child.process_id());
        self.ctx.request_repaint();
        drop(pair.slave);
        loop {
            match self.sizes.recv_timeout(Duration::from_millis(200)) {
                Ok(mut next) => {
                    for latest in self.sizes.try_iter() {
                        next = latest;
                    }
                    let mut state = self.shared.lock().unwrap();
                    state.parser.screen_mut().set_size(next.rows, next.cols);
                    state.dirty = true;
                    drop(state);
                    self.ctx.request_repaint();
                    let _ = pair.master.resize(next);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok("Terminal closed".into());
                }
                Err(RecvTimeoutError::Timeout) => (),
            }
            if let Some(exit) = child.try_wait().map_err(|e| e.to_string())? {
                return Ok(format!("Process exited with code {}", exit.exit_code()));
            }
        }
    }
}

#[derive(Default)]
struct View {
    colors: Option<(Color32, Color32)>,
    runs: Vec<Run>,
    cursor: Option<(u16, u16)>,
    offset: usize,
    bracketed: bool,
    application: bool,
    exit: Option<String>,
}

struct Run {
    row: u16,
    start: u16,
    end: u16,
    fg: Color32,
    bg: Color32,
    underline: bool,
    text: String,
}

impl View {
    fn update(&mut self, screen: &Screen) {
        self.runs.clear();
        self.colors = Some((colors().terminal_bg, colors().terminal_fg));
        self.offset = screen.scrollback();
        self.bracketed = screen.bracketed_paste();
        self.application = screen.application_cursor();
        self.cursor = (!screen.hide_cursor() && self.offset == 0).then(|| screen.cursor_position());
        let (rows, cols) = screen.size();
        for row in 0..rows {
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut fg = color(cell.fgcolor(), colors().terminal_fg, cell.bold());
                let mut bg = color(cell.bgcolor(), colors().terminal_bg, false);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg = fg.gamma_multiply(0.65);
                }
                let underline = cell.underline();
                let text = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                if text == " " && bg == colors().terminal_bg && !underline {
                    continue;
                }
                let end = col + if cell.is_wide() { 2 } else { 1 };
                if let Some(last) = self.runs.last_mut()
                    && (last.row, last.end, last.fg, last.bg, last.underline)
                        == (row, col, fg, bg, underline)
                    && !cell.is_wide()
                    && last.text.is_ascii()
                    && text.is_ascii()
                {
                    last.text.push_str(text);
                    last.end = end;
                } else {
                    self.runs.push(Run {
                        row,
                        start: col,
                        end,
                        fg,
                        bg,
                        underline,
                        text: text.into(),
                    });
                }
            }
        }
    }
}

type Cell = (u16, u16);

struct Session {
    extension_id: Option<String>,
    label: String,
    shared: Shared,
    input: Sender<Vec<u8>>,
    sizes: Sender<PtySize>,
    size: PtySize,
    view: View,
    selection: Option<(Cell, Cell)>,
    wheel: f32,
    paste: Option<String>,
}

impl Session {
    fn start(ctx: Context, size: PtySize, dir: PathBuf, task: Option<String>) -> Self {
        let name = if cfg!(windows) { "PowerShell" } else { "Shell" };
        let label = task.as_deref().unwrap_or(name).chars().take(42).collect();
        Self::launch(ctx, size, dir, label, shell(task.as_deref()))
    }
    fn launch(
        ctx: Context,
        size: PtySize,
        dir: PathBuf,
        label: String,
        command: CommandBuilder,
    ) -> Self {
        let (input, editor) = mpsc::channel();
        let (sizes, resize) = mpsc::channel();
        let shared = Arc::new(Mutex::new(State {
            parser: Parser::new_with_callbacks(size.rows, size.cols, 4096, Replies(input.clone())),
            dirty: true,
            exit: None,
            child_pid: None,
        }));
        let worker = Worker {
            shared: shared.clone(),
            ctx: ctx.clone(),
            input: editor,
            sizes: resize,
        };
        let state = shared.clone();
        thread::spawn(move || {
            let status = worker
                .serve(size, dir, command)
                .unwrap_or_else(|e| format!("Terminal error: {e}"));
            state.lock().unwrap().exit = Some(status);
            ctx.request_repaint();
        });
        Self {
            extension_id: None,
            label,
            shared,
            input,
            sizes,
            size,
            view: View::default(),
            selection: None,
            wheel: 0.0,
            paste: None,
        }
    }

    fn resize(&mut self, size: PtySize) {
        if size != self.size {
            self.size = size;
            self.selection = None;
            let _ = self.sizes.send(size);
        }
    }

    fn refresh(&mut self, ctx: &Context) {
        // Contention with the parser never delays an editor frame.
        if let Ok(mut state) = self.shared.try_lock() {
            if state.dirty || self.view.colors != Some((colors().terminal_bg, colors().terminal_fg))
            {
                self.view.update(state.parser.screen());
                state.dirty = false;
            }
            self.view.exit.clone_from(&state.exit);
        } else {
            ctx.request_repaint();
        }
    }

    fn scroll(&mut self, lines: isize) {
        let mut state = self.shared.lock().unwrap();
        let screen = state.parser.screen_mut();
        let offset = screen.scrollback().saturating_add_signed(lines);
        screen.set_scrollback(offset);
        state.dirty = true;
        self.selection = None;
    }

    fn write(&mut self, bytes: Vec<u8>) {
        self.selection = None;
        if self.view.offset > 0 {
            self.scroll(isize::MIN);
        }
        let _ = self.input.send(bytes);
    }

    fn copy(&mut self, ctx: &Context) {
        let state = self.shared.lock().unwrap();
        let screen = state.parser.screen();
        let text = if let Some((a, b)) = self.selection.take() {
            let (r, c) = a.min(b);
            let (end, last) = a.max(b);
            screen.contents_between(r, c.min(screen.size().1), end, last.min(screen.size().1))
        } else {
            screen.contents()
        };
        drop(state);
        ctx.copy_text(text);
    }

    fn read_key(&mut self, ctx: &Context, event: Event) {
        match event {
            Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) => {
                self.write(text.into_bytes())
            }
            Event::Paste(text) => {
                let text = text
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace(['\x1b', '\0'], "");
                if text.contains('\n') {
                    self.paste = Some(text);
                } else {
                    self.write(paste_bytes(text, self.view.bracketed));
                }
            }
            Event::Copy if self.selection.is_some() || ctx.input(|i| i.modifiers.shift) => {
                self.copy(ctx)
            }
            Event::Copy => self.write(vec![3]),
            Event::Cut => self.write(vec![24]),
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => match key {
                Key::PageUp if modifiers.shift => self.scroll(self.size.rows as isize),
                Key::PageDown if modifiers.shift => self.scroll(-(self.size.rows as isize)),
                Key::Escape if self.selection.is_some() => self.selection = None,
                _ => {
                    if let Some(bytes) = key_bytes(key, modifiers, self.view.application) {
                        self.write(bytes);
                    }
                }
            },
            _ => (),
        }
    }
}

fn paste_bytes(text: String, bracketed: bool) -> Vec<u8> {
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace('\n', "\r").into_bytes()
    }
}

fn key_bytes(key: Key, mods: Modifiers, application: bool) -> Option<Vec<u8>> {
    use Key::*;
    if mods.ctrl && !mods.alt && (A..=Z).contains(&key) {
        return Some(vec![key as u8 - A as u8 + 1]);
    }
    let modifier = 1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8;
    let value = match key {
        Enter => "\r",
        Tab if mods.shift => "\x1b[Z",
        Tab => "\t",
        Backspace if mods.ctrl => "\x17",
        Backspace => "\x7f",
        Escape => "\x1b",
        Space if mods.ctrl => "\x00",
        ArrowUp | ArrowDown | ArrowLeft | ArrowRight | Home | End => {
            let ch = match key {
                ArrowUp => 'A',
                ArrowDown => 'B',
                ArrowRight => 'C',
                ArrowLeft => 'D',
                Home => 'H',
                _ => 'F',
            };
            return Some(
                if modifier > 1 {
                    format!("\x1b[1;{modifier}{ch}")
                } else if application {
                    format!("\x1bO{ch}")
                } else {
                    format!("\x1b[{ch}")
                }
                .into_bytes(),
            );
        }
        Insert => "\x1b[2~",
        Delete => "\x1b[3~",
        PageUp => "\x1b[5~",
        PageDown => "\x1b[6~",
        F1 => "\x1bOP",
        F2 => "\x1bOQ",
        F3 => "\x1bOR",
        F4 => "\x1bOS",
        F5 => "\x1b[15~",
        F6 => "\x1b[17~",
        F7 => "\x1b[18~",
        F8 => "\x1b[19~",
        F9 => "\x1b[20~",
        F10 => "\x1b[21~",
        F11 => "\x1b[23~",
        F12 => "\x1b[24~",
        _ => return None,
    };
    Some(value.as_bytes().to_vec())
}

#[derive(Default)]
pub struct TerminalPanel {
    sessions: Vec<Session>,
    closed: Vec<String>,
    active: usize,
    pending: Vec<(PathBuf, String)>,
    focus_next: bool,
}

fn terminal_id() -> egui::Id {
    egui::Id::new("integrated-terminal")
}

impl TerminalPanel {
    pub fn focus(&mut self) {
        self.focus_next = true;
    }

    pub fn start_extension(
        &mut self,
        ctx: &Context,
        id: String,
        label: String,
        cwd: PathBuf,
        command: Option<(PathBuf, Vec<String>)>,
    ) -> bool {
        if self.sessions.len() >= 64 || self.extension_tab(&id).is_some() {
            return false;
        }
        let size = self.sessions.get(self.active).map_or(
            PtySize {
                rows: 24,
                cols: 100,
                pixel_width: 8,
                pixel_height: 18,
            },
            |t| t.size,
        );
        let cmd = if let Some((exe, args)) = command {
            let mut cmd = CommandBuilder::new(exe);
            cmd.args(args);
            cmd
        } else {
            shell(None)
        };
        let mut session = Session::launch(ctx.clone(), size, cwd, label, cmd);
        session.extension_id = Some(id);
        self.sessions.push(session);
        true
    }
    pub fn extension_tab(&self, id: &str) -> Option<usize> {
        self.sessions
            .iter()
            .position(|tab| tab.extension_id.as_deref() == Some(id))
    }
    pub fn extension_child(&self, id: &str) -> Option<Option<u32>> {
        let session = self.sessions.get(self.extension_tab(id)?)?;
        session.shared.try_lock().ok()?.child_pid
    }
    pub fn active_extension(&self) -> Option<(&str, u16, u16)> {
        let session = self.sessions.get(self.active)?;
        Some((
            session.extension_id.as_deref()?,
            session.size.cols,
            session.size.rows,
        ))
    }
    pub fn show_extension(&mut self, n: usize, focus: bool) {
        self.active = n;
        if focus {
            self.focus();
        }
    }
    pub fn is_active(&self, n: usize) -> bool {
        self.active == n
    }
    pub fn send_extension(&mut self, n: usize, mut text: String, newline: bool) {
        if newline {
            text.push('\r');
        }
        self.sessions[n].write(text.into_bytes());
    }
    pub fn dispose_extension(&mut self, n: usize) -> bool {
        self.sessions.remove(n);
        if self.active > n {
            self.active -= 1;
        }
        self.active = self.active.min(self.sessions.len().saturating_sub(1));
        self.sessions.is_empty()
    }
    pub fn detach_extensions(&mut self) {
        self.closed.clear();
        for session in &mut self.sessions {
            session.extension_id = None;
        }
    }
    pub fn extension_exits(&mut self) -> Vec<(String, Option<u32>)> {
        let mut exits: Vec<_> = self.closed.drain(..).map(|id| (id, None)).collect();
        for tab in &mut self.sessions {
            if tab.extension_id.is_some()
                && let Ok(state) = tab.shared.try_lock()
                && let Some(s) = state.exit.as_deref()
                && let Some(id) = tab.extension_id.take()
            {
                let code = s
                    .strip_prefix("Process exited with code ")
                    .and_then(|n| n.parse().ok());
                exits.push((id, code));
            }
        }
        exits
    }
    pub fn has_focus(&self, ctx: &Context) -> bool {
        ctx.memory(|m| m.has_focus(terminal_id()))
    }

    /// Run an explicit task in a fresh shell, never in a user's partial input.
    pub fn run(&mut self, cwd: &Path, command: &str) {
        self.pending.push((cwd.to_owned(), command.to_string()));
        self.focus();
    }

    pub fn show(&mut self, ui: &mut Ui, cwd: &Path) {
        let ctx = ui.ctx().clone();
        let rect = ui.available_rect_before_wrap();
        ui.allocate_space(rect.size());
        let response = ui
            .interact(rect, terminal_id(), egui::Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Text);
        if std::mem::take(&mut self.focus_next) || response.clicked() || response.drag_started() {
            response.request_focus();
        }
        let focused = response.has_focus();
        if focused {
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    terminal_id(),
                    egui::EventFilter {
                        tab: true,
                        vertical_arrows: true,
                        horizontal_arrows: true,
                        escape: true,
                    },
                )
            });
        }
        let font = FontId::monospace(14.0);
        let cell =
            ui.fonts_mut(|f| vec2(f.glyph_width(&font, 'M'), f.row_height(&font).ceil() + 2.0));
        let grid = rect.shrink2(vec2(12., 6.));
        let size = PtySize {
            cols: (grid.width() / cell.x).clamp(2., 640.) as u16,
            rows: (grid.height() / cell.y).clamp(1., 240.) as u16,
            pixel_width: cell.x as u16,
            pixel_height: cell.y as u16,
        };
        for (dir, task) in self.pending.drain(..) {
            self.active = self.sessions.len();
            self.sessions
                .push(Session::start(ctx.clone(), size, dir, Some(task)));
        }
        if self.sessions.is_empty() {
            self.sessions
                .push(Session::start(ctx.clone(), size, cwd.to_owned(), None));
            self.active = 0;
        }
        let session = &mut self.sessions[self.active];
        session.resize(size);
        if response.hovered() {
            session.wheel += ctx.input(|i| i.smooth_scroll_delta.y) / cell.y;
            let lines = session.wheel.trunc() as isize;
            if lines != 0 {
                session.scroll(lines);
                session.wheel -= lines as f32;
            }
        }
        let to_cell = |point: egui::Pos2| -> Cell {
            let p = point - grid.min;
            (
                ((p.y / cell.y).floor() as u16).min(size.rows - 1),
                ((p.x / cell.x).round() as u16).min(size.cols),
            )
        };
        if response.clicked() {
            session.selection = None;
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let Some(origin) = ctx.input(|i| i.pointer.press_origin())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let (a, b) = (to_cell(origin), to_cell(pos));
            session.selection = (a != b).then_some((a, b));
        }
        if response.triple_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let (r, _) = to_cell(pos);
            session.selection = Some(((r, 0), (r, size.cols)));
        }
        if focused && session.paste.is_none() && !response.context_menu_opened() {
            for event in ctx.input(|i| i.events.clone()) {
                session.read_key(&ctx, event);
                if session.paste.is_some() {
                    break;
                }
            }
        }
        if let Some(text) = &session.paste {
            let modal = egui::Modal::new(terminal_id().with("paste")).show(&ctx, |ui| {
                ui.set_width(410.);
                ui.heading("Paste multiple lines into the terminal?");
                ui.label("The shell may run each line immediately.");
                ui.monospace(text.chars().take(240).collect::<String>());
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                    ui.button("Paste").clicked()
                })
                .inner
            });
            if modal.inner {
                let accepted = session.paste.take().unwrap();
                session.write(paste_bytes(accepted, session.view.bracketed));
                self.focus_next = true;
            } else if modal.should_close() {
                session.paste = None;
                self.focus_next = true;
            }
        }
        session.refresh(&ctx);
        ui.painter().rect_filled(rect, 0., colors().terminal_bg);
        session.paint(&ui.painter_at(rect), grid, cell, &font, focused);
        let restart =
            session.view.exit.is_some() && focused && ctx.input(|i| i.key_pressed(Key::Enter));
        let mut create = false;
        let mut kill = false;
        let mut select = None;
        response.context_menu(|ui| {
            if ui.button("Copy").clicked() {
                self.sessions[self.active].copy(&ctx);
                ui.close();
            }
            if ui.button("Paste").clicked() {
                self.focus_next = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.close();
            }
            ui.separator();
            for (i, tab) in self.sessions.iter().enumerate() {
                if ui
                    .selectable_label(i == self.active, format!("{}  {}", i + 1, tab.label))
                    .clicked()
                {
                    select = Some(i);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("New Terminal").clicked() {
                create = true;
                ui.close();
            }
            if ui.button("Kill Terminal").clicked() {
                kill = true;
                ui.close();
            }
        });
        if restart || kill {
            if let Some(id) = self.sessions.remove(self.active).extension_id {
                self.closed.push(id);
            }
            self.active = self.active.saturating_sub(1);
        }
        if restart || create {
            self.active = self.sessions.len();
            self.sessions
                .push(Session::start(ctx.clone(), size, cwd.to_owned(), None));
        }
        if let Some(index) = select {
            self.active = index;
        }
        if restart || create || kill || select.is_some() {
            self.focus();
            ctx.request_repaint();
        }
    }
}

impl Session {
    fn paint(&self, painter: &egui::Painter, grid: Rect, cell: Vec2, font: &FontId, focused: bool) {
        let at = |r: u16, c: u16| grid.min + vec2(c as f32 * cell.x, r as f32 * cell.y);
        for run in &self.view.runs {
            let rect = Rect::from_min_max(at(run.row, run.start), at(run.row + 1, run.end));
            if run.bg != colors().terminal_bg {
                painter.rect_filled(rect, 0., run.bg);
            }
            painter.text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                &run.text,
                font.clone(),
                run.fg,
            );
            if run.underline {
                painter.hline(rect.x_range(), rect.bottom() - 1., (1., run.fg));
            }
        }
        if let Some((a, b)) = self.selection {
            let ((r1, c1), (r2, c2)) = (a.min(b), a.max(b));
            for r in r1..=r2 {
                let start = if r == r1 { c1 } else { 0 };
                let end = if r == r2 { c2 } else { self.size.cols };
                painter.rect_filled(
                    Rect::from_min_max(at(r, start), at(r + 1, end)),
                    0.,
                    Color32::from_rgba_unmultiplied(55, 126, 201, 108),
                );
            }
        }
        if let Some(status) = &self.view.exit {
            let message = format!("{status}   •   Press Enter to open a new shell");
            let footer = Rect::from_min_max(at(self.size.rows - 1, 0), grid.max);
            painter.rect_filled(footer, 0., colors().terminal_bg);
            painter.text(
                footer.left_center(),
                egui::Align2::LEFT_CENTER,
                message,
                font.clone(),
                colors().terminal_fg,
            );
        } else if let Some((r, c)) = self.view.cursor {
            let pos = at(r, c.min(self.size.cols - 1));
            if focused {
                painter.rect_filled(
                    Rect::from_min_size(pos, vec2(2., cell.y)),
                    0.,
                    colors().terminal_fg,
                );
            } else {
                painter.rect_stroke(
                    Rect::from_min_size(pos, cell),
                    0.,
                    (1., Color32::GRAY),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if self.view.offset > 0 {
            painter.text(
                grid.right_top(),
                egui::Align2::RIGHT_TOP,
                format!("↑ {}", self.view.offset),
                FontId::monospace(12.),
                Color32::LIGHT_BLUE,
            );
        }
    }
}

impl TerminalPanel {
    pub(crate) fn new_shell(&mut self, ctx: &Context, cwd: &Path) {
        if self.sessions.len() >= 64 {
            return;
        }
        let size = self.sessions.get(self.active).map_or(
            PtySize {
                rows: 24,
                cols: 100,
                pixel_width: 8,
                pixel_height: 18,
            },
            |t| t.size,
        );
        self.active = self.sessions.len();
        self.sessions
            .push(Session::start(ctx.clone(), size, cwd.to_owned(), None));
        self.focus();
    }
    pub(crate) fn pick_session(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.sessions.get(self.active) else {
            return;
        };
        let name = current.label.chars().take(24).collect::<String>();
        ui.menu_button(format!("{}  {name}", crate::icons::TERMINAL), |ui| {
            ui.set_min_width(160.);
            for (ix, session) in self.sessions.iter().enumerate() {
                if ui
                    .selectable_label(ix == self.active, format!("{}  {}", ix + 1, session.label))
                    .clicked()
                {
                    self.active = ix;
                    self.focus_next = true;
                    ui.close();
                }
            }
        });
    }
    pub(crate) fn kill_active(&mut self) -> bool {
        if self.active < self.sessions.len() {
            let session = self.sessions.remove(self.active);
            if let Some(id) = session.extension_id {
                self.closed.push(id);
            }
            self.active = self.active.saturating_sub(1);
            self.focus();
        }
        self.sessions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_query_across_chunks() {
        let (tx, rx) = mpsc::channel();
        let mut parser = Parser::new_with_callbacks(4, 20, 0, Replies(tx));
        parser.process(b"abc\x1b[6");
        parser.process(b"n");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;4R");
    }

    #[test]
    fn colored_output_and_scrollback() {
        let mut p = Parser::new(2, 20, 30);
        p.process(b"first\r\n\x1b[31mred\r\nlast");
        let mut v = View::default();
        v.update(p.screen());
        assert_eq!(v.runs[0].text, "red");
        assert_eq!(v.runs[0].fg, Color32::from_rgb(205, 49, 49));
        p.screen_mut().set_scrollback(1);
        v.update(p.screen());
        assert_eq!(v.runs[0].text, "first");
        assert_eq!(v.cursor, None);
    }

    #[test]
    fn keyboard_and_paste_modes() {
        assert_eq!(key_bytes(Key::C, Modifiers::CTRL, false).unwrap(), [3]);
        assert_eq!(
            key_bytes(Key::ArrowUp, Modifiers::NONE, true).unwrap(),
            b"\x1bOA"
        );
        assert_eq!(
            paste_bytes("one\ntwo".into(), true),
            b"\x1b[200~one\ntwo\x1b[201~"
        );
        assert_eq!(paste_bytes("one\ntwo".into(), false), b"one\rtwo");
    }

    #[cfg(windows)]
    #[test]
    fn powershell_pty_can_run_a_task_and_accept_input() {
        let ctx = Context::default();
        let mut session = Session::start(
            ctx.clone(),
            PtySize::default(),
            std::env::current_dir().unwrap(),
            Some("Write-Output (30+12)".into()),
        );
        let start = std::time::Instant::now();
        let mut sent = false;
        loop {
            let text = session.shared.lock().unwrap().parser.screen().contents();
            if !sent && text.contains("42") {
                session.write(b"Write-Output (300+21)\r".to_vec());
                sent = true;
            }
            if sent && text.contains("321") {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "PTY output: {text:?}"
            );
            thread::sleep(Duration::from_millis(35));
        }
    }

    #[cfg(unix)]
    #[test]
    fn terminal_uses_absolute_shell_and_preserves_task_arguments() {
        let task = "printf '%s' 'a b'";
        let invalid = unix_shell(Some(PathBuf::from("bash")), Some(task));
        let argv = invalid.get_argv();
        assert!(Path::new(&argv[0]).is_absolute());
        assert_eq!(argv[1], "-c");
        assert_eq!(argv[2], task);
        assert_eq!(argv.len(), 3);
        let shell = unix_shell(Some("/bin/sh".into()), None);
        assert_eq!(shell.get_argv()[0], "/bin/sh");
    }
}
