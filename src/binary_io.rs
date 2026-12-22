//! Paged reads and streaming operations over files or bounded ZIP previews.
//! All byte coordinates stay u64, including the scroll position.
use super::*;
use std::cell::Cell;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::thread;

const PAGE: u64 = 64 * 1024;
const BLOCK: usize = 256 * 1024;
pub(super) const CLIPBOARD_LIMIT: u64 = 1024 * 1024;
const MAX_PATTERN: usize = 4096;

#[derive(Clone)]
enum Content {
    File(Arc<Mutex<fs::File>>),
    Memory(Arc<[u8]>),
}
#[derive(Clone)]
pub(super) struct Source {
    data: Content,
    pub len: u64,
    pub label: String,
}
impl Source {
    pub fn file(file: fs::File, len: u64, label: String) -> Self {
        Self {
            data: Content::File(Arc::new(Mutex::new(file))),
            len,
            label,
        }
    }
    pub fn member(data: Vec<u8>, label: String) -> Self {
        Self {
            len: data.len() as u64,
            data: Content::Memory(data.into()),
            label,
        }
    }
    fn read_into(&self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        if offset > self.len || bytes.len() as u64 > self.len - offset {
            return Err(io::Error::other("Byte range outside file."));
        }
        match &self.data {
            Content::File(f) => {
                let mut file = f
                    .lock()
                    .map_err(|_| io::Error::other("The file reader closed."))?;
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(bytes).map_err(|e| {
                    if e.kind() == io::ErrorKind::UnexpectedEof {
                        io::Error::other("File size changed. Reload this view.")
                    } else {
                        e
                    }
                })
            }
            Content::Memory(data) => {
                let start = offset as usize;
                bytes.copy_from_slice(&data[start..start + bytes.len()]);
                Ok(())
            }
        }
    }
    pub fn read(&self, offset: u64, count: usize) -> io::Result<Vec<u8>> {
        let mut bytes =
            vec![0; count.min(self.len.saturating_sub(offset).min(usize::MAX as u64) as usize)];
        self.read_into(offset, &mut bytes)?;
        Ok(bytes)
    }
    pub fn reader<'a>(&self, control: &'a Control, budget: &'a Cell<u64>) -> BufReader<Reader<'a>> {
        BufReader::with_capacity(
            PAGE as usize,
            Reader {
                control,
                budget,
                source: self.clone(),
                offset: 0,
            },
        )
    }
}
pub(super) struct Reader<'a> {
    control: &'a Control,
    budget: &'a Cell<u64>,
    source: Source,
    offset: u64,
}
impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.offset >= self.source.len || buf.is_empty() {
            return Ok(0);
        }
        if self.control.cancelled() {
            return Err(io::Error::other("Cancelled"));
        }
        let remaining = self.budget.get();
        if remaining == 0 {
            return Err(io::Error::other("ZIP preview input limit reached."));
        }
        let n = (self.source.len - self.offset)
            .min(buf.len() as u64)
            .min(remaining) as usize;
        self.budget.set(remaining - n as u64);
        self.source.read_into(self.offset, &mut buf[..n])?;
        self.offset += n as u64;
        Ok(n)
    }
}
impl Seek for Reader<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.offset = match pos {
            SeekFrom::Start(i) => Some(i),
            SeekFrom::Current(i) => self.offset.checked_add_signed(i),
            SeekFrom::End(i) => self.source.len.checked_add_signed(i),
        }
        .ok_or_else(|| io::Error::other("Invalid archive position."))?;
        Ok(self.offset)
    }
}

#[derive(Default)]
pub(super) struct Page {
    start: u64,
    pub data: Vec<u8>,
}
impl Page {
    pub fn warm(&mut self, source: &Source, offset: u64, count: usize) -> io::Result<()> {
        let n = (count as u64).min(source.len.saturating_sub(offset));
        if offset >= self.start
            && offset.saturating_add(n) <= self.start.saturating_add(self.data.len() as u64)
        {
            return Ok(());
        }
        let start = offset / PAGE * PAGE;
        let size = (n + (offset - start)).clamp(2 * PAGE, 4 * PAGE);
        self.data = source.read(start, size as usize)?;
        self.start = start;
        Ok(())
    }
    pub fn slice(&self, offset: u64, count: usize) -> &[u8] {
        let Some(start) = offset
            .checked_sub(self.start)
            .and_then(|n| usize::try_from(n).ok())
        else {
            return &[];
        };
        let end = start.saturating_add(count).min(self.data.len());
        self.data.get(start..end).unwrap_or_default()
    }
}
pub(super) fn jump(raw: &str, selection: u64, len: u64) -> Result<u64, String> {
    if len == 0 {
        return Err("The file is empty.".into());
    }
    let mut s = raw.trim();
    let relative = s.starts_with(['-', '+']);
    let back = s.starts_with('-');
    if relative {
        s = &s[1..];
    }
    let mut number = s.replace(['_', ' ', ','], "").to_ascii_lowercase();
    let radix = if number.starts_with("0x") {
        number.drain(..2);
        16
    } else if number.starts_with("0b") {
        number.drain(..2);
        2
    } else if number.ends_with('h') {
        number.pop();
        16
    } else if number.chars().any(|c| matches!(c, 'a'..='f')) {
        16
    } else {
        10
    };
    let n = u64::from_str_radix(&number, radix).map_err(|_| {
        "Enter a decimal, 0x hex, 0b binary, or signed relative offset.".to_string()
    })?;
    let pos = if back {
        selection.checked_sub(n)
    } else if relative {
        selection.checked_add(n)
    } else {
        Some(n)
    };
    pos.filter(|p| *p < len)
        .ok_or_else(|| format!("Offset must be between 0 and 0x{:X}.", len - 1))
}
pub(super) fn pattern(raw: &str, mode: Mode) -> Result<Vec<u8>, String> {
    let bytes = if mode == Mode::Text {
        raw.as_bytes().to_vec()
    } else {
        let (prefix, digits, radix) = if mode == Mode::Bits {
            ("0b", 8, 2)
        } else {
            ("0x", 2, 16)
        };
        let mut joined = String::new();
        for word in raw.split(|c: char| c.is_whitespace() || matches!(c, ',' | '-' | '_' | ':')) {
            let part = word.to_ascii_lowercase();
            joined.push_str(part.strip_prefix(prefix).unwrap_or(&part));
        }
        if !joined.is_ascii() || !joined.len().is_multiple_of(digits) {
            return Err("Enter complete bytes.".into());
        }
        joined
            .as_bytes()
            .chunks_exact(digits)
            .map(|w| {
                u8::from_str_radix(std::str::from_utf8(w).unwrap_or(""), radix)
                    .map_err(|_| format!("Invalid {} byte.", mode.label()))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    if bytes.is_empty() {
        return Err("Enter a search term.".into());
    }
    if bytes.len() > MAX_PATTERN {
        return Err("Search terms are limited to 4096 bytes.".into());
    }
    Ok(bytes)
}
pub(super) fn copy(bytes: &[u8], mode: Mode) -> String {
    use std::fmt::Write as _;
    if mode == Mode::Text {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut out = String::with_capacity(bytes.len() * if mode == Mode::Bits { 9 } else { 3 });
    for (i, b) in bytes.iter().enumerate() {
        if i != 0 {
            out.push(' ');
        }
        if mode == Mode::Hex {
            let _ = write!(out, "{b:02X}");
        } else {
            let _ = write!(out, "{b:08b}");
        }
    }
    out
}
pub(super) enum ResultKind {
    Found(Option<u64>, usize, bool),
    Saved(u64),
    Directory(super::archive::Archive),
    Member(usize, Source),
}
#[derive(Default)]
pub(super) struct Control {
    cancel: AtomicBool,
    progress: AtomicU64,
}
impl Control {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn check(&self) -> Result<(), String> {
        if self.cancelled() {
            Err("Cancelled".into())
        } else {
            Ok(())
        }
    }
}
pub(super) struct Job {
    control: Arc<Control>,
    receive: mpsc::Receiver<Result<ResultKind, String>>,
    pub label: &'static str,
    pub total: u64,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.control.cancel.store(true, Ordering::Release);
    }
}
impl Job {
    pub fn start(
        ctx: &Context,
        label: &'static str,
        total: u64,
        work: impl FnOnce(&Control) -> Result<ResultKind, String> + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, receive) = mpsc::sync_channel(1);
        let control = Arc::new(Control::default());
        let gate = control.clone();
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("binary-reader".into())
            .spawn(move || {
                let reply = work(&gate);
                let _ = tx.send(reply);
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            control,
            receive,
            label,
            total,
        })
    }
    pub fn poll(&self) -> Option<Result<ResultKind, String>> {
        match self.receive.try_recv() {
            Ok(reply) => Some(reply),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Byte reader stopped.".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
    pub fn progress(&self) -> u64 {
        self.control.progress.load(Ordering::Relaxed)
    }
}

// Linear streaming search, in either direction. A match can straddle read
// chunks, including a match beginning at the very last valid file position.
pub(super) fn search(
    source: &Source,
    needle: &[u8],
    start: u64,
    reverse: bool,
    case_sensitive: bool,
    control: &Control,
) -> Result<ResultKind, String> {
    let size = needle.len();
    let end = source.len.saturating_sub(size as u64);
    if size == 0 || size as u64 > source.len {
        return Ok(ResultKind::Found(None, size, false));
    }
    let start = start.min(end + 1);
    let normalize = |b: u8| {
        if case_sensitive {
            b
        } else {
            b.to_ascii_lowercase()
        }
    };
    let mut pat = needle.iter().copied().map(normalize).collect::<Vec<_>>();
    if reverse {
        pat.reverse();
    }
    let mut skip = vec![0usize; size];
    for i in 1..size {
        let mut at = skip[i - 1];
        while at > 0 && pat[at] != pat[i] {
            at = skip[at - 1];
        }
        skip[i] = at + usize::from(pat[at] == pat[i]);
    }
    let split = if reverse {
        start.saturating_add(1).min(end + 1)
    } else {
        start
    };
    let segments = if reverse {
        [0..split, split..end + 1]
    } else {
        [split..end + 1, 0..split]
    };
    let mut chunk = vec![0u8; BLOCK];
    for (pass, range) in segments.into_iter().enumerate() {
        if range.is_empty() {
            continue;
        }
        let (mut lo, mut hi) = (range.start, range.end + (size as u64 - 1));
        let mut n = 0usize;
        while lo < hi {
            control.check()?;
            let amount = (hi - lo).min(BLOCK as u64) as usize;
            let at = if reverse { hi - amount as u64 } else { lo };
            source
                .read_into(at, &mut chunk[..amount])
                .map_err(|e| e.to_string())?;
            if !reverse && n == 0 && case_sensitive && !chunk[..amount].contains(&pat[0]) {
                lo += amount as u64;
                control.progress.fetch_add(amount as u64, Ordering::Relaxed);
                continue;
            }
            for j in 0..amount {
                let i = if reverse { amount - 1 - j } else { j };
                let b = normalize(chunk[i]);
                while n > 0 && pat[n] != b {
                    n = skip[n - 1];
                }
                if b == pat[n] {
                    n += 1;
                }
                if n == size {
                    let pos = if reverse {
                        at + i as u64
                    } else {
                        at + i as u64 + 1 - size as u64
                    };
                    return Ok(ResultKind::Found(Some(pos), size, pass != 0));
                }
            }
            if reverse {
                hi -= amount as u64;
            } else {
                lo += amount as u64;
            }
            control.progress.fetch_add(amount as u64, Ordering::Relaxed);
        }
    }
    Ok(ResultKind::Found(None, size, false))
}

pub(super) fn save(
    source: &Source,
    range: std::ops::Range<u64>,
    path: &Path,
    control: &Control,
) -> Result<ResultKind, String> {
    let parent = path
        .parent()
        .filter(|p| p.is_dir())
        .ok_or("Choose a local directory.")?;
    if range.is_empty() || range.end > source.len {
        return Err("Select a byte range first.".into());
    }
    if path.exists() {
        return Err("Choose a new file name. Existing files are never overwritten.".into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    let mut chunk = vec![0u8; BLOCK];
    let mut offset = range.start;
    while offset < range.end {
        control.check()?;
        let amount = (range.end - offset).min(BLOCK as u64) as usize;
        source
            .read_into(offset, &mut chunk[..amount])
            .map_err(|e| e.to_string())?;
        temp.write_all(&chunk[..amount])
            .map_err(|e| e.to_string())?;
        offset += amount as u64;
        control
            .progress
            .store(offset - range.start, Ordering::Relaxed);
    }
    temp.flush().map_err(|e| e.to_string())?;
    control.check()?;
    temp.persist_noclobber(path)
        .map_err(|e| e.error.to_string())?;
    Ok(ResultKind::Saved(range.end - range.start))
}
