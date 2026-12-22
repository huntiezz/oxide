//! On-disk identities are independent of editor revisions. They describe the
//! original bytes, including BOM and mixed line endings before normalization.
use crate::{buffer::Buffer, document::Encoding};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

const MAX_FILE: u64 = 128 * 1024 * 1024;
type Hash = [u8; 32];

fn next_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
impl Stamp {
    pub fn replaced_by(self, new: Self) -> bool {
        #[cfg(unix)]
        {
            (self.identity.0, self.identity.1) != (new.identity.0, new.identity.1)
        }
        #[cfg(not(unix))]
        {
            self.created != new.created
        }
    }
    pub fn from(meta: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) enum Problem {
    #[default]
    Clear,
    Changed,
    Missing(Option<PathBuf>),
    Failed(String),
}

#[derive(Clone)]
pub(crate) struct Disk {
    pub(super) key: u64,
    pub(super) digest: Hash,
    pub(super) canonical: Option<PathBuf>,
    pub(super) problem: Problem,
}

impl Disk {
    pub fn new(utf8: &str) -> Self {
        Self::known(Sha256::digest(utf8.as_bytes()).into(), None)
    }
    fn known(digest: Hash, canonical: Option<PathBuf>) -> Self {
        Self {
            key: next_key(),
            digest,
            canonical,
            problem: Problem::Clear,
        }
    }
    pub fn missing(&self) -> bool {
        matches!(self.problem, Problem::Missing(_))
    }
    pub fn check(&self, path: &Path) -> io::Result<()> {
        let (digest, _, _) = read_checked(path, self.canonical.as_deref(), None)?;
        if digest != self.digest {
            return Err(conflict(
                "File changed on disk. Compare with Saved or use Save As.",
            ));
        }
        Ok(())
    }
    pub fn written(path: &Path, digest: Hash) -> Self {
        Self::known(digest, path.canonicalize().ok())
    }
    pub fn retain_path(&self, digest: Hash) -> Self {
        Self::known(digest, self.canonical.clone())
    }
    pub fn write(to: &mut impl Write, encoding: Encoding, text: &str) -> io::Result<Hash> {
        let mut writer = HashWriter {
            to,
            hash: Sha256::new(),
        };
        encoding.write(&mut writer, text)?;
        Ok(writer.hash.finalize().into())
    }
}

struct HashWriter<'a, W: Write + ?Sized> {
    to: &'a mut W,
    hash: Sha256,
}
impl<W: Write + ?Sized> Write for HashWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.to.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

fn conflict(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

pub(crate) struct Raw {
    pub bytes: Vec<u8>,
    pub(super) digest: Hash,
    pub(super) canonical: PathBuf,
    pub(super) stamp: Stamp,
}

/// Compute the digest while reading. Save conflict checks can stream to a
/// sink, avoiding a second document-sized allocation. Verify the stamp last
/// so a long digest pass cannot leave a stale snapshot ready to publish.
fn read_checked(
    path: &Path,
    expected: Option<&Path>,
    collect: Option<&mut Vec<u8>>,
) -> io::Result<(Hash, PathBuf, Stamp)> {
    let canonical = path.canonicalize()?;
    if expected.is_some_and(|p| p != canonical) {
        return Err(conflict(
            "The file target changed. Reopen it to review the new location.",
        ));
    }
    let meta = canonical.metadata()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(io::Error::other("Choose a text file up to 128 MiB"));
    }
    let file = File::open(&canonical)?;
    let stamp = Stamp::from(&file.metadata()?);
    let mut discard = io::sink();
    let to: &mut dyn Write = match collect {
        Some(data) => {
            data.reserve_exact(meta.len() as usize);
            data
        }
        None => &mut discard,
    };
    let mut writer = HashWriter {
        to,
        hash: Sha256::new(),
    };
    let size = io::copy(&mut (&file).take(MAX_FILE + 1), &mut writer)?;
    let digest = writer.hash.finalize().into();
    if size > MAX_FILE {
        return Err(io::Error::other("Choose a text file up to 128 MiB"));
    }
    if stamp.len != size
        || stamp != Stamp::from(&file.metadata()?)
        || stamp != Stamp::from(&canonical.metadata()?)
        || path.canonicalize()? != canonical
    {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "File changed while being read.",
        ));
    }
    Ok((digest, canonical, stamp))
}

impl Raw {
    /// Reject watched symlinks retargeted since the initial open.
    pub fn read(path: &Path, expected: Option<&Path>) -> io::Result<Self> {
        let mut bytes = Vec::new();
        let (digest, canonical, stamp) = read_checked(path, expected, Some(&mut bytes))?;
        Ok(Self {
            digest,
            bytes,
            canonical,
            stamp,
        })
    }
    pub fn load(self) -> io::Result<Loaded> {
        let (encoding, text) = Encoding::decode(self.bytes)?;
        Ok(Loaded {
            disk: Disk::known(self.digest, Some(self.canonical)),
            encoding,
            buffer: Buffer::new(&text),
        })
    }
}

pub(crate) struct Loaded {
    pub disk: Disk,
    pub encoding: Encoding,
    pub buffer: Buffer,
}
