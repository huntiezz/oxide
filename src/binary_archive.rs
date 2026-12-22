//! ZIP inspection is optional. Validate central-directory bounds first,
//! then read one explicitly selected member into a bounded memory source.
use super::data::{Control, Reader, ResultKind, Source};
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::io::{BufReader, Read};
use zip::{CompressionMethod, ZipArchive};
const MAX_ENTRIES: u64 = 20_000;
const MAX_DIRECTORY: u64 = 12 * 1024 * 1024;
const MAX_MEMBER: u64 = 16 * 1024 * 1024;
// Limit both output and input, including a stream producing little or no
// output. The ZIP parser is seekable and reads directory entries separately.
const MAX_INDEX_READS: u64 = 32 * 1024 * 1024;
const PARTIAL: u64 = 1024 * 1024;
const MAX_NAMES: usize = 4 * 1024 * 1024;
const BAD: &str = "Invalid ZIP directory. The raw bytes are still available.";
type Zip<'a> = ZipArchive<BufReader<Reader<'a>>>;

fn number<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], String> {
    bytes
        .get(at..at + N)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| BAD.to_owned())
}
fn zip<'a>(
    source: &Source,
    control: &'a Control,
    budget: &'a Cell<u64>,
) -> Result<Zip<'a>, String> {
    control.check()?;
    let tail = source.len.saturating_sub(65_557);
    let bytes = source.read(tail, 65_557).map_err(|e| e.to_string())?;
    if bytes.len() < 22 {
        return Err(BAD.into());
    }
    let start = (0..=bytes.len() - 22)
        .rev()
        .find(|&at| {
            bytes[at..].starts_with(b"PK\x05\x06")
                && at + 22 + u16::from_le_bytes([bytes[at + 20], bytes[at + 21]]) as usize
                    == bytes.len()
        })
        .ok_or(BAD)?;
    let record = &bytes[start..];
    if record[4..8] != [0; 4] || record[8..10] != record[10..12] {
        return Err("Multi-volume ZIP inspection is unavailable.".into());
    }
    let mut count = u16::from_le_bytes(number(record, 10)?) as u64;
    let mut size = u32::from_le_bytes(number(record, 12)?) as u64;
    let mut offset = u32::from_le_bytes(number(record, 16)?) as u64;
    let end = tail + start as u64;
    if count == 65535 || size == u32::MAX as u64 || offset == u32::MAX as u64 {
        let locator = source
            .read(end.checked_sub(20).ok_or(BAD)?, 20)
            .map_err(|e| e.to_string())?;
        if !locator.starts_with(b"PK\x06\x07") || u32::from_le_bytes(number(&locator, 16)?) != 1 {
            return Err(BAD.into());
        }
        let at = u64::from_le_bytes(number(&locator, 8)?);
        let rec = source.read(at, 56).map_err(|e| e.to_string())?;
        if !rec.starts_with(b"PK\x06\x06")
            || rec.len() != 56
            || rec[16..24] != [0; 8]
            || rec[24..32] != rec[32..40]
        {
            return Err(BAD.into());
        }
        count = u64::from_le_bytes(number(&rec, 32)?);
        size = u64::from_le_bytes(number(&rec, 40)?);
        offset = u64::from_le_bytes(number(&rec, 48)?);
    }
    if count > MAX_ENTRIES || size > MAX_DIRECTORY {
        return Err("ZIP directory exceeds the 20,000 member or 12 MiB preview limit.".into());
    }
    if count * 46 > size || offset.checked_add(size).is_none_or(|n| n > end) {
        return Err(BAD.into());
    }
    let zip = ZipArchive::new(source.reader(control, budget))
        .map_err(|e| format!("Cannot inspect this ZIP. {e}"))?;
    if zip.len() as u64 != count {
        return Err("Ambiguous or incomplete ZIP directory.".into());
    }
    Ok(zip)
}
pub(super) fn allowed(name: &str) -> bool {
    if name.len() > 512
        || name.starts_with('/')
        || name.contains(['\\', ':'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return false;
    }
    let mut components = name.strip_suffix('/').unwrap_or(name).split('/');
    components.clone().count() <= 40
        && components.all(|part| {
            !matches!(part, "" | "." | "..") && !part.ends_with(['.', ' ']) && part.len() <= 255
        })
}
#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub index: usize,
    pub name: String,
    pub bytes: u64,
    pub compressed: u64,
    pub method: String,
    pub crc: u32,
    pub folder: bool,
    pub blocked: Option<&'static str>,
}
impl Entry {
    pub fn partial(&self) -> bool {
        self.blocked.is_none() && !self.folder && self.bytes > MAX_MEMBER
    }
}
pub(super) enum Row {
    Folder(String),
    File(usize),
}
pub(super) struct Archive {
    pub entries: Vec<Entry>,
    pub prefix: String,
    pub filter: String,
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
    pub blocked: usize,
}
fn entry(archive: &Zip<'_>, i: usize) -> Result<Entry, String> {
    let z = archive.by_index_data(i).map_err(|e| e.to_string())?;
    let name = z.name().ok().map_or_else(
        || String::from_utf8_lossy(z.name_raw()).to_string(),
        |n| n.into_owned(),
    );
    let bytes = z.size();
    let compressed = z.compressed_size();
    let method = z.compression();
    let blocked = if !allowed(&name) || z.enclosed_name().is_none() {
        Some("Unsafe path")
    } else if z.is_symlink()
        || z.unix_mode()
            .is_some_and(|flags| !matches!(flags & 0o170000, 0 | 0o100000 | 0o040000))
    {
        Some("Link or special member")
    } else if z.encrypted() {
        Some("Encrypted member")
    } else if !matches!(
        method,
        CompressionMethod::Stored | CompressionMethod::Deflated
    ) {
        Some("Unsupported compression")
    } else if bytes <= MAX_MEMBER && compressed > MAX_MEMBER + 1024 * 1024 {
        Some("Oversized compressed payload")
    } else if bytes > 1024 * 1024 && bytes > compressed.saturating_mul(200) {
        Some("Expansion ratio exceeds 200x")
    } else {
        None
    };
    Ok(Entry {
        index: i,
        name,
        bytes,
        compressed,
        method: format!("{method:?}"),
        crc: z.crc32(),
        folder: z.is_dir(),
        blocked,
    })
}
impl Archive {
    pub fn load(source: &Source, control: &Control) -> Result<ResultKind, String> {
        let budget = Cell::new(MAX_INDEX_READS);
        let archive = zip(source, control, &budget)?;
        let mut entries = Vec::with_capacity(archive.len());
        let mut names = HashSet::new();
        let mut total = 0;
        for i in 0..archive.len() {
            control.check()?;
            let mut item = entry(&archive, i)?;
            total += item.name.len();
            if total > MAX_NAMES {
                return Err("ZIP member names exceed the 4 MiB display limit.".into());
            }
            if !names.insert(item.name.clone()) {
                item.blocked = Some("Duplicate member name");
            }
            entries.push(item);
        }
        let blocked = entries.iter().filter(|e| e.blocked.is_some()).count();
        let mut result = Self {
            entries,
            prefix: String::new(),
            filter: String::new(),
            rows: Vec::new(),
            selected: None,
            blocked,
        };
        result.rebuild();
        Ok(ResultKind::Directory(result))
    }
    pub fn rebuild(&mut self) {
        let q = self.filter.trim().to_lowercase();
        let mut folders = BTreeMap::new();
        let mut files = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if e.blocked.is_some() && !allowed(&e.name) {
                continue;
            }
            if !q.is_empty() {
                if !e.folder && e.name.to_lowercase().contains(&q) {
                    files.push(i);
                }
                continue;
            }
            let Some(rest) = e.name.strip_prefix(&self.prefix) else {
                continue;
            };
            if rest.is_empty() {
                continue;
            }
            if let Some((folder, _)) = rest.split_once('/') {
                folders.insert(
                    (folder.to_lowercase(), folder),
                    format!("{}{folder}/", self.prefix),
                );
            } else if !e.folder {
                files.push(i);
            }
        }
        files.sort_by_cached_key(|&i| self.entries[i].name.to_lowercase());
        self.rows = folders
            .into_values()
            .map(Row::Folder)
            .chain(files.into_iter().map(Row::File))
            .collect();
    }
    pub fn up(&mut self) {
        self.prefix = self
            .prefix
            .trim_end_matches('/')
            .rsplit_once('/')
            .map_or_else(String::new, |(p, _)| format!("{p}/"));
        self.filter.clear();
        self.rebuild();
    }
}
pub(super) fn preview(
    source: &Source,
    expected: &Entry,
    control: &Control,
) -> Result<ResultKind, String> {
    if let Some(reason) = expected.blocked {
        return Err(reason.into());
    }
    control.check()?;
    let budget = Cell::new(MAX_INDEX_READS);
    let mut archive = zip(source, control, &budget)?;
    let current = entry(&archive, expected.index)?;
    if current.blocked.is_some()
        || current.folder
        || current.bytes != expected.bytes
        || current.name != expected.name
        || current.crc != expected.crc
        || current.compressed != expected.compressed
        || current.method != expected.method
    {
        return Err("Archive changed. Reload the file.".into());
    }
    // Do not drain large streams to reach their CRC. Label their bounded
    // prefixes distinctly and allow export of visible bytes only.
    let partial = current.partial();
    let target = if partial { PARTIAL } else { current.bytes };
    budget.set(if partial {
        PARTIAL * 2
    } else {
        MAX_MEMBER + 2 * 1024 * 1024
    });
    let mut member = archive
        .by_index(expected.index)
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::with_capacity(target as usize);
    let mut block = [0u8; 32768];
    loop {
        control.check()?;
        let wanted = if partial {
            (target as usize - bytes.len()).min(block.len())
        } else {
            block.len()
        };
        if wanted == 0 {
            break;
        }
        let n = member
            .read(&mut block[..wanted])
            .map_err(|e| format!("Could not verify ZIP member. {e}"))?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > target as usize {
            return Err("Member exceeds declared size.".into());
        }
        bytes.extend_from_slice(&block[..n]);
    }
    if bytes.len() as u64 != target {
        return Err("Incomplete ZIP member.".into());
    }
    Ok(ResultKind::Member(
        current.index,
        Source::member(bytes, current.name),
    ))
}
