//! Native binary inspection. Opening an executable never launches it. The
//! editor owns an empty read-only text buffer and a separately paged byte source.
use super::*;
use std::io::{self, Read};
use std::ops::Range;
#[path = "binary_archive.rs"]
mod archive;
#[path = "binary_commands.rs"]
mod commands;
#[path = "binary_io.rs"]
mod data;
#[path = "binary_grid.rs"]
mod grid;
#[path = "binary_inspector.rs"]
mod inspector;
#[cfg(test)]
#[path = "binary_tests.rs"]
mod tests;
#[path = "binary_view.rs"]
mod view;
#[cfg(feature = "visual-tests")]
#[path = "binary_visual.rs"]
mod visual;
use archive::Archive;
use data::{Job, Page, ResultKind, Source};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
enum Mode {
    #[default]
    Hex,
    Bits,
    Text,
}
impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Hex => "Hex",
            Self::Bits => "Binary",
            Self::Text => "Text",
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Position {
    first: u64,
    anchor: u64,
    head: u64,
    ascii: bool,
    reveal: bool,
}
impl Position {
    fn range(&self, len: u64) -> Range<u64> {
        self.anchor.min(self.head).min(len)..self.anchor.max(self.head).saturating_add(1).min(len)
    }
    fn select(&mut self, offset: u64, len: u64, extend: bool) {
        self.head = offset.min(len.saturating_sub(1));
        if !extend {
            self.anchor = self.head;
        }
        self.reveal = true;
    }
    fn scroll_to_selection(&mut self, cols: u64, rows: u64) {
        if !self.reveal {
            return;
        }
        let active = self.head / cols;
        let first = self.first / cols;
        let next = if active < first {
            active.saturating_sub(2)
        } else if active >= first.saturating_add(rows) {
            active.saturating_sub(rows.saturating_sub(3))
        } else {
            first
        };
        self.first = next.saturating_mul(cols);
        self.reveal = false;
    }
}
#[derive(Default)]
struct Query {
    show: bool,
    focus: bool,
    text: String,
    mode: Mode,
    ignore_case: bool,
    previous: Option<(String, Mode, bool, u64)>,
}
pub(crate) struct Document {
    source: Source,
    container: Option<(Source, Position, String)>,
    pub(crate) archive: bool,
    archive_view: bool,
    directory: Option<Archive>,
    position: Position,
    mode: Mode,
    page: Page,
    inspected: Page,
    inspector: bool,
    little_endian: bool,
    cols: u64,
    rows: u64,
    wheel: f32,
    goto: Option<String>,
    focus_goto: bool,
    find: Query,
    job: Option<Job>,
    message: Option<(String, bool)>,
    format: String,
    #[cfg(feature = "visual-tests")]
    fixture: Option<tempfile::TempDir>,
}
fn describe(src: &Source, head: &[u8]) -> String {
    let filetype = if head.starts_with(b"MZ") {
        let pe = head
            .get(60..64)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .filter(|&n| n <= 1024 * 1024)
            .and_then(|n| src.read(n as u64, 26).ok())
            .filter(|p| p.starts_with(b"PE\0\0") && p.len() >= 26);
        if let Some(pe) = pe {
            let cpu = match u16::from_le_bytes([pe[4], pe[5]]) {
                0x8664 => "x64",
                0x014c => "x86",
                0xaa64 => "ARM64",
                0x01c4 => "ARM",
                _ => "PE",
            };
            let kind = if pe[23] & 0x20 != 0 { "DLL" } else { "EXE" };
            return format!(
                "Windows {kind} · {cpu} · {} sections",
                u16::from_le_bytes([pe[6], pe[7]])
            );
        }
        "DOS executable"
    } else if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        "ZIP archive"
    } else if head.starts_with(b"\x7fELF") {
        "ELF"
    } else if head.starts_with(b"\0asm") {
        "WebAssembly"
    } else if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        "PNG image"
    } else if head.starts_with(b"\xff\xd8\xff") {
        "JPEG image"
    } else if head.starts_with(b"\x1f\x8b") {
        "GZIP archive"
    } else if head.starts_with(b"%PDF-") {
        "PDF document"
    } else if head.starts_with(b"SQLite format 3") {
        "SQLite database"
    } else if head.is_empty() {
        "Empty file"
    } else {
        "Binary data"
    };
    filetype.to_owned()
}
fn archive_type(ext: &str, head: &[u8]) -> bool {
    matches!(
        ext,
        "zip"
            | "jar"
            | "apk"
            | "vsix"
            | "xpi"
            | "docx"
            | "pptx"
            | "xlsx"
            | "whl"
            | "nupkg"
            | "epub"
    ) || head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"PK\x05\x06")
}
fn binary(ext: &str, head: &[u8], len: u64) -> bool {
    if len > 128 * 1024 * 1024
        || archive_type(ext, head)
        || matches!(
            ext,
            "exe"
                | "dll"
                | "pdb"
                | "bin"
                | "so"
                | "o"
                | "lib"
                | "dylib"
                | "wasm"
                | "gz"
                | "xz"
                | "7z"
                | "rar"
                | "tar"
                | "iso"
                | "class"
                | "pyc"
                | "msi"
                | "pdf"
                | "sqlite"
                | "sqlite3"
                | "png"
                | "jpeg"
                | "jpg"
                | "jpe"
                | "webp"
                | "gif"
                | "ico"
                | "bmp"
                | "ttf"
                | "woff"
                | "woff2"
                | "mp3"
                | "mp4"
                | "wav"
        )
    {
        return true;
    }
    let utf16 = head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]);
    !utf16
        && (head.contains(&0)
            || std::str::from_utf8(head)
                .is_err_and(|e| e.error_len().is_some() || head.len() as u64 == len))
}
pub(crate) fn open_doc(path: &Path, force: bool) -> io::Result<Option<Doc>> {
    if !path.metadata()?.is_file() {
        return Err(io::Error::other("Choose a regular file."));
    }
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut preview = [0u8; 8192];
    let size = file.read(&mut preview)?;
    let head = &preview[..size];
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !force && !binary(&ext, head, len) {
        return Ok(None);
    }
    let mut doc = Doc::new(name(path), "", None);
    doc.path = Some(path.to_owned());
    doc.b.read_only = true;
    if !force && crate::preview::bitmap(&ext) {
        doc.view.preview = Some(crate::preview::State::picture());
    }
    let src = Source::file(file, len, name(path));
    let format = describe(&src, head);
    doc.binary = Some(Box::new(Document::new(
        src,
        archive_type(&ext, head),
        format,
    )));
    Ok(Some(doc))
}
impl Document {
    /// Keep a cloned handle to the exact file generation selected by the user.
    pub(crate) fn image_reader(
        &self,
        limit: usize,
    ) -> Box<dyn FnOnce() -> io::Result<Vec<u8>> + Send> {
        let src = self.source.clone();
        Box::new(move || {
            if src.len > limit as u64 {
                return Err(io::Error::other("Image exceeds the preview size limit."));
            }
            src.read(0, limit)
        })
    }
    fn new(source: Source, archive: bool, format: String) -> Self {
        Self {
            source,
            archive,
            format,
            container: None,
            archive_view: false,
            directory: None,
            position: Default::default(),
            mode: Mode::Hex,
            page: Page::default(),
            inspected: Page::default(),
            inspector: true,
            little_endian: true,
            cols: 16,
            rows: 24,
            wheel: 0.,
            goto: None,
            focus_goto: false,
            find: Default::default(),
            job: None,
            message: None,
            #[cfg(feature = "visual-tests")]
            fixture: None,
        }
    }
    fn partial_size(&self) -> Option<u64> {
        let dir = self.directory.as_ref()?;
        let e = dir.entries.get(dir.selected?)?;
        (self.container.is_some() && e.partial()).then_some(e.bytes)
    }
    fn range(&self) -> Range<u64> {
        self.position.range(self.source.len)
    }
    fn message(&mut self, t: impl Into<String>, error: bool) {
        self.message = Some((t.into(), error));
    }
    fn change_mode(&mut self, mode: Mode) {
        if mode == Mode::Text {
            self.position.ascii = true;
            return;
        }
        self.mode = mode;
        self.position.ascii = false;
        self.position.reveal = true;
    }
    fn toggle_archive(&mut self, value: bool) {
        self.archive_view = value && self.archive;
        if !self.archive_view {
            if let Some((src, pos, kind)) = self.container.take() {
                self.source = src;
                self.position = pos;
                self.format = kind;
                self.clear_pages();
            }
            if let Some(archive) = &mut self.directory {
                archive.selected = None;
            }
            if self
                .job
                .as_ref()
                .is_some_and(|job| matches!(job.label, "Reading ZIP" | "Opening member"))
            {
                self.job = None;
            }
        }
    }
    fn clear_pages(&mut self) {
        self.page = Page::default();
        self.inspected = Page::default();
        self.find.previous = None;
        self.message = None;
    }
    fn inspect(&mut self, ctx: &Context) {
        if !self.archive || self.job.is_some() || self.directory.is_some() {
            return;
        }
        let src = self.source.clone();
        match Job::start(ctx, "Reading ZIP", 0, move |gate| Archive::load(&src, gate)) {
            Ok(job) => self.job = Some(job),
            Err(e) => {
                self.archive_view = false;
                self.message(e, true);
            }
        }
    }
    fn member(&mut self, ctx: &Context, index: usize) {
        if self.job.is_some() {
            return;
        }
        let Some(directory) = self.directory.as_mut() else {
            return;
        };
        let Some(entry) = directory.entries.get(index).cloned() else {
            return;
        };
        if let Some(reason) = entry.blocked {
            self.message(reason, true);
            return;
        }
        let src = self
            .container
            .as_ref()
            .map_or_else(|| self.source.clone(), |(s, _, _)| s.clone());
        match Job::start(ctx, "Opening member", 0, move |gate| {
            archive::preview(&src, &entry, gate)
        }) {
            Ok(job) => self.job = Some(job),
            Err(e) => self.message(e, true),
        }
    }
    fn poll(&mut self, ctx: &Context) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let Some(reply) = job.poll() else {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        let op = job.label;
        self.job = None;
        match reply {
            Err(e) => {
                if op == "Reading ZIP" {
                    self.archive_view = false;
                }
                self.message(e, true);
            }
            Ok(ResultKind::Directory(dir)) => {
                self.directory = Some(dir);
                self.message = None;
            }
            Ok(ResultKind::Member(index, source)) => {
                if let Some(dir) = self.directory.as_mut() {
                    dir.selected = Some(index);
                }
                let format = source
                    .read(0, 128)
                    .map_or_else(|_| "Binary data".to_owned(), |h| describe(&source, &h));
                let old = std::mem::replace(&mut self.source, source);
                let old_format = std::mem::replace(&mut self.format, format);
                if self.container.is_none() {
                    self.container = Some((old, self.position, old_format));
                }
                self.position = Default::default();
                self.clear_pages();
            }
            Ok(ResultKind::Found(Some(pos), size, wrapped)) => {
                self.position.select(pos, self.source.len, false);
                self.position.anchor = pos + (size as u64 - 1);
                self.find.previous = Some((
                    self.find.text.clone(),
                    self.find.mode,
                    self.find.ignore_case,
                    pos,
                ));
                self.message(
                    format!(
                        "Match at 0x{pos:X}{}",
                        if wrapped { " · wrapped" } else { "" }
                    ),
                    false,
                );
            }
            Ok(ResultKind::Found(None, ..)) => self.message("No matching bytes.", false),
            Ok(ResultKind::Saved(size)) => self.message(format!("Saved {size} bytes."), false),
        }
    }
    fn jump(&mut self, input: &str) {
        match data::jump(input, self.position.head, self.source.len) {
            Ok(pos) => {
                self.position.select(pos, self.source.len, false);
                self.goto = None;
                self.message = None;
            }
            Err(e) => self.message(e, true),
        }
    }
    fn search(&mut self, ctx: &Context, reverse: bool) {
        if self.job.as_ref().is_some_and(|j| j.label != "Finding") {
            return;
        }
        self.job = None;
        let needle = match data::pattern(&self.find.text, self.find.mode) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.message(e, true);
                return;
            }
        };
        let pos = self.position.head;
        let repeat = self
            .find
            .previous
            .as_ref()
            .is_some_and(|(text, mode, case, at)| {
                *at == pos
                    && *mode == self.find.mode
                    && *case == self.find.ignore_case
                    && text == &self.find.text
            });
        let start = if !repeat {
            pos
        } else if reverse {
            if pos == 0 { self.source.len } else { pos - 1 }
        } else {
            pos + 1
        };
        let sensitive = self.find.mode != Mode::Text || !self.find.ignore_case;
        let source = self.source.clone();
        self.message = None;
        match Job::start(ctx, "Finding", source.len, move |gate| {
            data::search(&source, &needle, start, reverse, sensitive, gate)
        }) {
            Ok(job) => self.job = Some(job),
            Err(e) => self.message(e, true),
        }
    }
    fn copy(&mut self, ctx: &Context, mode: Mode) {
        let range = self.range();
        let size = range.end - range.start;
        if size == 0 {
            self.message("Select bytes to copy.", true);
            return;
        }
        if size > data::CLIPBOARD_LIMIT {
            self.message("Copy up to 1 MiB at once, or choose Save Selection.", true);
            return;
        }
        match self.source.read(range.start, size as usize) {
            Ok(bytes) => {
                ctx.copy_text(data::copy(&bytes, mode));
                self.message(format!("Copied {size} bytes as {}.", mode.label()), false);
            }
            Err(e) => self.message(e.to_string(), true),
        }
    }
    fn export(&mut self, ctx: &Context, output: PathBuf) {
        if self.job.is_some() {
            self.message("Wait for the current byte operation to finish.", true);
            return;
        }
        let range = self.range();
        let source = self.source.clone();
        match Job::start(ctx, "Saving", range.end - range.start, move |gate| {
            data::save(&source, range, &output, gate)
        }) {
            Ok(job) => self.job = Some(job),
            Err(e) => self.message(e, true),
        }
    }
    fn cancel(&mut self) {
        if self.job.as_ref().is_some_and(|j| j.label == "Reading ZIP") {
            self.archive_view = false;
        }
        self.job = None;
        self.message("Cancelled.", false);
    }
}
