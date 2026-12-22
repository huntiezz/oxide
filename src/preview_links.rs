//! Resolve Markdown destinations as an in-document anchor, a bounded local
//! file, or an explicit browser click. No renderer performs HTTP requests.
use super::*;
use std::path::Component;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Destination {
    Anchor(String),
    Local {
        path: PathBuf,
        root: PathBuf,
        fragment: String,
    },
    Browser(String),
    Disabled,
}
#[derive(Default)]
pub(super) struct Base {
    root: PathBuf,
    directory: PathBuf,
}
fn decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let a = (bytes.next()? as char).to_digit(16)?;
            let b = (bytes.next()? as char).to_digit(16)?;
            out.push((a * 16 + b) as u8);
        } else {
            out.push(b);
        }
    }
    let text = String::from_utf8(out).ok()?;
    (!text.chars().any(|c| c.is_control())).then_some(text)
}
pub(super) fn remote(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        {
            return true;
        }
    }
    path.as_os_str().to_string_lossy().starts_with("//")
}
impl Base {
    pub fn new(project: &Project, path: Option<&Path>) -> Self {
        let Some(path) = path.filter(|p| p.is_absolute() && !remote(p)) else {
            return Self::default();
        };
        let Some(parent) = path.parent() else {
            return Self::default();
        };
        let root = project
            .folders()
            .iter()
            .map(|f| f.path.as_path())
            .filter(|root| parent.starts_with(root))
            .max_by_key(|r| r.components().count())
            .unwrap_or(parent);
        Self {
            root: root.to_owned(),
            directory: parent.to_owned(),
        }
    }
    pub fn resolve(&self, url: &str) -> Destination {
        if url.is_empty()
            || url.len() > 4096
            || url.starts_with(['/', '\\'])
            || url.chars().any(|c| c.is_control())
        {
            return Destination::Disabled;
        }
        if let Ok(url) = url::Url::parse(url) {
            if matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
            {
                return Destination::Browser(url.to_string());
            }
            return Destination::Disabled;
        }
        let (raw, anchor) = url.split_once('#').unwrap_or((url, ""));
        let Some(fragment) = decode(anchor) else {
            return Destination::Disabled;
        };
        if raw.is_empty() {
            return Destination::Anchor(fragment);
        }
        if self.directory.as_os_str().is_empty() {
            return Destination::Disabled;
        }
        let Some(path) = decode(raw.split('?').next().unwrap_or("")) else {
            return Destination::Disabled;
        };
        if path.contains(['\\', ':']) || path.starts_with('/') || path.is_empty() {
            return Destination::Disabled;
        }
        let mut out = self.directory.clone();
        for part in Path::new(&path).components() {
            match part {
                Component::Normal(name) if !name.to_string_lossy().ends_with([' ', '.']) => {
                    out.push(name)
                }
                Component::CurDir => {}
                Component::ParentDir if out != self.root => {
                    out.pop();
                }
                _ => return Destination::Disabled,
            }
        }
        if !out.starts_with(&self.root) || out == self.root {
            return Destination::Disabled;
        }
        Destination::Local {
            path: out,
            root: self.root.clone(),
            fragment,
        }
    }
}

/// Refuse directory junctions and links before canonicalization so displaying
/// an image cannot traverse a network share or read out of a workspace.
pub(super) fn local_file(path: &Path, root: &Path) -> std::io::Result<()> {
    let denied =
        || std::io::Error::other("Only regular files inside this workspace are supported.");
    if !path.is_absolute() || !root.is_absolute() || remote(path) || remote(root) {
        return Err(denied());
    }
    let relative = path.strip_prefix(root).map_err(|_| denied())?;
    let mut current = root.to_owned();
    for piece in std::iter::once(None).chain(relative.components().map(Some)) {
        if let Some(part) = piece {
            match part {
                Component::Normal(name) => current.push(name),
                _ => return Err(denied()),
            }
        }
        let info = current.symlink_metadata()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 {
                return Err(denied());
            }
        }
        if info.file_type().is_symlink() {
            return Err(denied());
        }
    }
    if !path.is_file() || !path.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(denied());
    }
    Ok(())
}
