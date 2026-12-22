//! Integrated terminal. VT parsing, shell I/O and process lifetime stay off the UI thread.
//! ANSI defaults ported from Code - OSS, terminal/common/terminalColorRegistry.ts
//! Copyright (c) Microsoft Corporation. Licensed under the MIT license.

#[path = "terminal_profiles.rs"]
mod profiles;
#[path = "terminal_search.rs"]
mod search;
#[path = "terminal_ui.rs"]
mod ui;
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
pub(crate) use ui::menu_control;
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
    version: u64,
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
                data.version = data.version.wrapping_add(1);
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
                    state.version = state.version.wrapping_add(1);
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
    history: usize,
    version: u64,
    cursor_text: String,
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
        self.cursor_text.clear();
        if let Some((r, c)) = self.cursor
            && let Some(cell) = screen.cell(r, c)
        {
            self.cursor_text.push_str(cell.contents());
        }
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

struct TaskHandle {
    id: u64,
    label: String,
    started: bool,
}
type TaskEvent = (u64, String, Option<Option<u32>>);

struct Session {
    id: egui::Id,
    group: egui::Id,
    weight: f32,
    search: search::Search,
    restore_focus: bool,
    task: Option<TaskHandle>,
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
        let name = if task.is_some() {
            "Terminal task"
        } else if cfg!(windows) {
            "powershell"
        } else {
            "Shell"
        };
        let label = name.to_owned();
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
            version: 0,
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
        let id = fresh_id();
        Self {
            id,
            group: id,
            weight: 1.,
            search: Default::default(),
            restore_focus: false,
            task: None,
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
                self.view.history = search::history_size(state.parser.screen_mut());
                self.view.version = state.version;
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
                    .chars()
                    .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                    .collect::<String>();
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
    pending: Vec<(PathBuf, String, String)>,
    sequence: u64,
    task_log: Vec<TaskEvent>,
    focus_next: bool,
}

fn fresh_id() -> egui::Id {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    egui::Id::new((
        "terminal-pane",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    ))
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
        configure_environment: impl FnOnce(&mut CommandBuilder),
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
        let mut cmd = if let Some((exe, args)) = command {
            let mut cmd = CommandBuilder::new(exe);
            cmd.args(args);
            cmd
        } else {
            shell(None)
        };
        configure_environment(&mut cmd);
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
        self.sessions
            .get(self.active)
            .is_some_and(|s| ctx.memory(|m| m.has_focus(s.id)) || s.search.focused(ctx, s.id))
    }

    /// Run an explicit task in a fresh shell, never in a user's partial input.
    pub fn run(&mut self, cwd: &Path, command: &str) {
        self.run_task(cwd, command, "Terminal task");
    }
    pub(crate) fn run_task(&mut self, cwd: &Path, command: &str, label: &str) {
        if self.pending.len() + self.sessions.len() >= 64 {
            return;
        }
        let mut label: String = label
            .chars()
            .filter(|ch| !ch.is_control())
            .take(120)
            .collect();
        if label.trim().is_empty() {
            label = "Terminal task".into();
        }
        self.pending
            .push((cwd.to_path_buf(), command.to_string(), label));
        self.focus();
    }
    /// Task labels are supplied separately so no command arguments or terminal
    /// output reach the Output panel. A missing inner code means cancellation.
    pub(crate) fn task_events(&mut self) -> Vec<TaskEvent> {
        let mut events = std::mem::take(&mut self.task_log);
        for session in &mut self.sessions {
            if let Some(task) = session.task.as_mut()
                && let Ok(state) = session.shared.try_lock()
            {
                if state.child_pid.is_some() && !task.started {
                    events.push((task.id, task.label.clone(), None));
                    task.started = true;
                }
                if let Some(status) = &state.exit {
                    let code = status
                        .strip_prefix("Process exited with code ")
                        .and_then(|v| v.parse().ok());
                    events.push((task.id, task.label.clone(), Some(code)));
                    session.task = None;
                }
            }
        }
        events
    }
    fn launch_tasks(&mut self, ctx: &Context, size: PtySize) {
        for (dir, command, label) in self.pending.drain(..) {
            #[cfg(windows)]
            let cmd = {
                let mut cmd = shell(None);
                cmd.args(["-Command", command.as_str()]);
                cmd
            };
            #[cfg(not(windows))]
            let cmd = shell(Some(&command));
            self.sequence = self.sequence.wrapping_add(1);
            let mut session = Session::launch(ctx.clone(), size, dir, label.clone(), cmd);
            session.task = Some(TaskHandle {
                id: self.sequence,
                label,
                started: false,
            });
            self.active = self.sessions.len();
            self.sessions.push(session);
        }
    }
    fn close_session(&mut self, index: usize) {
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        if let Some(task) = &session.task {
            let state = session.shared.try_lock().ok();
            if !task.started && state.as_ref().is_some_and(|s| s.child_pid.is_some()) {
                self.task_log.push((task.id, task.label.clone(), None));
            }
            let code = state.as_ref().and_then(|s| {
                s.exit
                    .as_ref()?
                    .strip_prefix("Process exited with code ")?
                    .parse()
                    .ok()
            });
            self.task_log
                .push((task.id, task.label.clone(), Some(code)));
        }
        let old_group = session.group;
        let active_closed = self.active == index;
        if let Some(id) = self.sessions.remove(index).extension_id {
            self.closed.push(id);
        }
        if self.active > index {
            self.active -= 1;
        }
        if active_closed
            && let Some(sibling) = self
                .sessions
                .iter()
                .enumerate()
                .filter(|(_, t)| t.group == old_group)
                .min_by_key(|(i, _)| i.abs_diff(index))
                .map(|(i, _)| i)
        {
            self.active = sibling;
        }
        self.active = self.active.min(self.sessions.len().saturating_sub(1));
    }
}

impl Session {
    fn paint(&self, painter: &egui::Painter, grid: Rect, cell: Vec2, font: &FontId, focused: bool) {
        let at = |r: u16, c: u16| grid.min + vec2(c as f32 * cell.x, r as f32 * cell.y);
        for run in &self.view.runs {
            if run.bg != colors().terminal_bg {
                let rect = Rect::from_min_max(at(run.row, run.start), at(run.row + 1, run.end));
                painter.rect_filled(rect, 0., run.bg);
            }
        }
        self.search
            .paint(painter, grid, cell, self.view.offset, self.view.version);
        if let Some((a, b)) = self.selection {
            let ((r1, c1), (r2, c2)) = (a.min(b), a.max(b));
            for r in r1..=r2 {
                let start = if r == r1 { c1 } else { 0 };
                let end = if r == r2 { c2 } else { self.size.cols };
                painter.rect_filled(
                    Rect::from_min_max(at(r, start), at(r + 1, end)),
                    0.,
                    colors().select.gamma_multiply(0.65),
                );
            }
        }
        for run in &self.view.runs {
            let rect = Rect::from_min_max(at(run.row, run.start), at(run.row + 1, run.end));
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
                let cursor = Rect::from_min_size(pos, cell);
                painter.rect_filled(cursor, 0., colors().terminal_fg);
                if !self.view.cursor_text.is_empty() {
                    painter.text(
                        cursor.left_center(),
                        egui::Align2::LEFT_CENTER,
                        &self.view.cursor_text,
                        font.clone(),
                        colors().terminal_bg,
                    );
                }
            } else {
                painter.rect_stroke(
                    Rect::from_min_size(pos, cell),
                    0.,
                    (1., colors().terminal_fg),
                    egui::StrokeKind::Inside,
                );
            }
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
    pub(crate) fn kill_active(&mut self) -> bool {
        if self.active < self.sessions.len() {
            self.close_session(self.active);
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
