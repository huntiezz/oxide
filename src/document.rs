use crate::buffer::Buffer;
use crate::editor::View;
use crate::syntax::Syntax;
use crate::file_watch::{Disk, Raw};
#[cfg(test)]
use std::fs;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
}
impl Encoding {
    pub fn label(self, bom: bool) -> &'static str {
        match self {
            Self::Utf8 if bom => "UTF-8 with BOM",
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }
    pub(crate) fn decode(bytes: Vec<u8>) -> io::Result<(Self, String)> {
        let mode = if bytes.starts_with(&[0xff, 0xfe]) {
            Self::Utf16Le
        } else if bytes.starts_with(&[0xfe, 0xff]) {
            Self::Utf16Be
        } else {
            Self::Utf8
        };
        let text = match mode {
            Self::Utf8 => String::from_utf8(bytes)
                .map_err(|_| io::Error::other("Choose a UTF-8 or BOM-marked UTF-16 text file."))?,
            _ => {
                if !bytes.len().is_multiple_of(2) {
                    return Err(io::Error::other("Incomplete UTF-16 code unit."));
                }
                // Keep the decoded BOM. Buffer consumes it and records the
                // original presence, just like UTF-8 with BOM.
                let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
                    let bytes = [pair[0], pair[1]];
                    if mode == Self::Utf16Le {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    }
                });
                char::decode_utf16(units)
                    .collect::<Result<String, _>>()
                    .map_err(|_| io::Error::other("Invalid UTF-16 sequence."))?
            }
        };
        if text.contains('\0') {
            return Err(io::Error::other("This file contains binary data."));
        }
        Ok((mode, text))
    }
    pub(crate) fn write(self, to: &mut impl Write, text: &str) -> io::Result<()> {
        if self == Self::Utf8 {
            return to.write_all(text.as_bytes());
        }
        let mut bytes = Vec::with_capacity(16 * 1024);
        for unit in text.encode_utf16() {
            let pair = if self == Self::Utf16Le {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            bytes.extend_from_slice(&pair);
            if bytes.len() >= 16 * 1024 {
                to.write_all(&bytes)?;
                bytes.clear();
            }
        }
        to.write_all(&bytes)
    }
}

pub struct Doc {
    pub(crate) binary: Option<Box<crate::binary::Document>>,
    pub listed: bool,
    pub title: String,
    pub decorations: Vec<crate::decorations::Set>,
    pub decoration_revision: u64,
    /// URI identities never pass through the local file loader.
    pub uri: Option<String>,
    pub language_id: Option<String>,
    pub path: Option<PathBuf>,
    pub ext: String,
    pub b: Buffer,
    pub view: View,
    pub(crate) group: crate::groups::Slot,
    pub(crate) navigation: crate::breadcrumbs::Index,
    pub syntax: Syntax,
    pub encoding: Encoding,
    saved: Option<(bool, bool, Encoding)>,
    pub(crate) disk: Option<Disk>,
}
impl Doc {
    pub fn new(title: String, text: &str, path: Option<PathBuf>) -> Self {
        let b = Buffer::new(text);
        let ext = extension(&title);
        let saved = path
            .as_ref()
            .map(|_| (b.bom, b.crlf, Encoding::Utf8));
        Self {
            binary: None,
            disk: path.as_ref().map(|_|Disk::new(text)),
            listed: true,
            title,
            decorations: vec![],
            decoration_revision: 0,
            uri: None,
            language_id: None,
            path,
            ext,
            b,
            view: View::default(),
            group: Default::default(),
            navigation: Default::default(),
            syntax: Syntax::default(),
            encoding: Encoding::Utf8,
            saved,
        }
    }
    pub fn untitled(number: usize) -> Self {
        let title = format!("Untitled-{number}");
        let mut doc = Self::new(title.clone(), "", None);
        doc.uri = Some(format!("untitled:{title}"));
        doc
    }
    pub fn host_path(&self) -> Option<&Path> {
        if self.binary.is_some(){ return None; }
        self.path
            .as_deref()
            .or_else(|| self.uri.as_deref().map(Path::new))
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(doc)=crate::binary::open_doc(path,false)? { return Ok(doc); }
        let loaded=match Raw::read(path,None)?.load() {
            Ok(loaded)=>loaded,
            Err(error)=>return crate::binary::open_doc(path,true)?.ok_or(error),
        };
        let mut doc=Self::new(name(path),"",None);
        doc.b=loaded.buffer;
        doc.encoding=loaded.encoding;
        doc.path=Some(path.to_owned());
        doc.accept_disk(loaded.disk);
        Ok(doc)
    }
    pub fn dirty(&self) -> bool {
        self.content_dirty() || self.disk.as_ref().is_some_and(Disk::missing)
    }
    pub(crate) fn content_dirty(&self) -> bool {
        self.b.dirty() || self.saved.as_ref().is_some_and(|(bom,crlf,encoding)|{
            *bom!=self.b.bom || *crlf!=self.b.crlf || *encoding!=self.encoding
        })
    }
    pub(crate) fn accept_disk(&mut self, disk: Disk) {
        self.disk=Some(disk);
        self.b.mark_saved();
        self.saved=Some((self.b.bom,self.b.crlf,self.encoding));
    }
    pub(crate) fn accept_saved(&mut self) {
        let hash=Disk::write(&mut io::sink(),self.encoding,&self.b.encoded()).expect("hashing never fails");
        let disk=match self.disk.as_ref(){
            Some(old)=>old.retain_path(hash),
            None=>Disk::written(self.path.as_deref().unwrap_or(Path::new("")),hash),
        };
        self.accept_disk(disk);
    }
    pub fn write(&mut self, path: &Path, overwrite: bool) -> io::Result<()> {
        if self.binary.is_some() {return Err(io::Error::other("Read-only binary. Use Save Selection to create a copy."));}
        let same = self.path.as_deref() == Some(path);
        // A refactor can propose a new file without writing it. A file
        // created externally while the preview was open must win the race.
        let new_document = same && self.saved.is_none() && !overwrite;
        let target = if !new_document && path.exists() {
            path.canonicalize()?
        } else {
            path.to_owned()
        };
        let mut tmp = tempfile::NamedTempFile::new_in(target.parent().unwrap_or(Path::new(".")))?;
        if self.encoding != Encoding::Utf8 && !self.b.bom {
            return Err(io::Error::other("UTF-16 requires a byte order mark."));
        }
        let digest=Disk::write(&mut tmp,self.encoding,&self.b.encoded())?;
        if let Ok(meta) = target.metadata() {
            let perm = meta.permissions();
            if perm.readonly() {
                return Err(io::Error::other("File is read-only"));
            }
            tmp.as_file().set_permissions(perm)?;
        }
        tmp.as_file().sync_all()?;
        // Do the content check immediately before publication, not before a
        // potentially slow encode and fsync. Compare the original bytes so
        // a change in just BOM, encoding or mixed line endings is not lost.
        if same && !overwrite && !new_document {
            let disk=self.disk.as_ref().ok_or_else(||io::Error::other("Missing file snapshot."))?;
            disk.check(path)?;
            if path.canonicalize()?!=target {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists,"File target changed during save."));
            }
        }
        if new_document {
            tmp.persist_noclobber(&target).map_err(|e| e.error)?;
        } else {
            tmp.persist(&target).map_err(|e| e.error)?;
        }
        self.accept_disk(Disk::written(path,digest));
        self.uri = None;
        if !same {
            self.language_id = None;
            self.navigation = Default::default();
        }
        self.b.read_only = false;
        self.path = Some(path.to_owned());
        self.title = name(path);
        if !same {
            self.ext = extension(&self.title);
            self.syntax = Syntax::default();
        }
        Ok(())
    }
    pub fn go(&mut self, row: usize, col: usize) {
        let pos = self.b.pos(row.min(self.b.lines() - 1), col);
        self.b.set_cursor(pos, false);
        self.view.reveal = true;
    }
    pub fn jump_to(&mut self, row: usize, col: usize, end: usize) {
        self.go(row, col);
        let dest = self.b.pos(row.min(self.b.lines() - 1), end);
        self.b.set_cursor(dest, true);
    }
    pub fn comment(&self) -> &'static str {
        match self.ext.as_str() {
            "py" | "sh" | "ps1" | "toml" | "yml" | "yaml" | "rb" | "r" | "pl" => "#",
            "sql" | "lua" | "luau" | "hs" => "--",
            _ => "//",
        }
    }
    pub(crate) fn service_language(&self)->String {
        match self.ext.as_str() {
                "jsonc" | "less" | "scss" => self.ext.clone(),
                "htm" => "html".into(),
                "tsx" => "typescriptreact".into(),
                "jsx" => "javascriptreact".into(),
                "cs" => "csharp".into(),
                "cpp" | "h" => "cpp".into(),
                _ => self.language().to_ascii_lowercase(),
            }
    }
    pub fn language(&self) -> &str {
        if let Some(id) = &self.language_id {
            return crate::languages::by_id(id).map_or(id.as_str(), |m| m.label());
        }
        if let Some(mode) = crate::languages::by_extension(&self.ext) {
            return mode.label();
        }
        match self.ext.as_str() {
            "rs" => "Rust",
            "luau" => "Luau",
            "lua" => "Lua",
            "ts" | "mts" | "cts" => "TypeScript",
            "tsx" => "TypeScript React",
            "js" | "mjs" | "cjs" => "JavaScript",
            "jsx" => "JavaScript React",
            "json" => "JSON",
            "jsonc" => "JSON with Comments",
            "xml" => "XML",
            "scss" => "SCSS",
            "less" => "Less",
            "kt" => "Kotlin",
            "php" => "PHP",
            "dart" => "Dart",
            "swift" => "Swift",
            "diff" => "Diff",
            "csv" => "CSV",
            "dockerfile" => "Docker",
            "bat" | "cmd" => "Batch",
            "ini" => "Ini",
            "zig" => "Zig",
            "vue" => "Vue",
            "svelte" => "Svelte",
            "graphql" => "GraphQL",
            "r" => "R",
            "hbs" => "Handlebars",
            "go" => "Go",
            "py" => "Python",
            "java" => "Java",
            "cs" => "C#",
            "c" => "C",
            "cpp" | "h" | "hpp" => "C++",
            "sh" => "Shell Script",
            "md" => "Markdown",
            "toml" => "TOML",
            "html" | "htm" => "HTML",
            "css" => "CSS",
            "rb" => "Ruby",
            "yml" | "yaml" => "YAML",
            "sql" => "SQL",
            "ps1" => "PowerShell",
            "" | "txt" => "Plain Text",
            s => s,
        }
    }
}
pub(crate) fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proposed_file_never_overwrites_a_concurrent_creation() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Timeline.ts");
        let mut doc = Doc::new(name(&p), "", None);
        doc.path = Some(p.clone());
        doc.b.insert("export class Timeline {}");
        fs::write(&p, "concurrent edit").unwrap();
        assert_eq!(
            doc.write(&p, false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(doc.b.dirty());
        assert_eq!(fs::read_to_string(&p).unwrap(), "concurrent edit");
        let other = dir.path().join("NewTimeline.ts");
        doc.path = Some(other.clone());
        doc.write(&other, false).unwrap();
        assert_eq!(
            fs::read_to_string(&other).unwrap(),
            "export class Timeline {}"
        );
        assert!(!doc.b.dirty());
    }
    #[test]
    fn conflict() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("one.rs");
        fs::write(&p, "\u{feff}one\r\ntwo\r\n").unwrap();
        let mut doc = Doc::open(&p).unwrap();
        doc.b.insert("!");
        doc.write(&p, false).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "\u{feff}!one\r\ntwo\r\n");
        fs::write(&p, "external").unwrap();
        assert!(doc.write(&p, false).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "external");
    }
}

#[cfg(test)]
mod codec_tests {
    use super::*;
    #[test]
    fn utf16_preserves_order_crlf_astral_characters_and_detects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Café.txt");
        let text = "λ 🖋\r\n文件\r\n";
        let mut doc = Doc::new("x.txt".into(), text, None);
        let mut expected = text.to_owned();
        for mode in [Encoding::Utf16Le, Encoding::Utf16Be] {
            doc.b.bom = true;
            doc.encoding = mode;
            doc.write(&file, false).unwrap();
            let raw = fs::read(&file).unwrap();
            assert_eq!(raw.len(), 2 + 2 * expected.encode_utf16().count());
            let mut other = Doc::open(&file).unwrap();
            assert_eq!(other.encoding, mode);
            assert!(other.b.bom && other.b.crlf && !other.dirty());
            assert_eq!(other.b.text(), expected.replace("\r\n", "\n"));
            other.b.insert("😃");
            expected.insert(0, '😃');
            other.write(&file, false).unwrap();
            assert_eq!(
                doc.write(&file, false).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            let mut changed = raw;
            changed.pop();
            assert!(Encoding::decode(changed).is_err());
            doc = other;
        }
        doc.b.bom = false;
        doc.encoding = Encoding::Utf8;
        assert!(doc.dirty());
        doc.write(&file, false).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), format!("😃😃{text}"));
        assert!(!doc.dirty());
    }
    #[test]
    fn malformed_surrogates_and_binary_data_do_not_turn_into_text() {
        for invalid in [
            vec![0xff, 0xfe, 0, 0xd8],
            vec![0xfe, 0xff, 0xdc, 0],
            vec![0xff, 0xfe, 0, 0],
            vec![0x0],
            vec![0x80],
        ] {
            assert!(Encoding::decode(invalid).is_err());
        }
    }
}
