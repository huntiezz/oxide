//! Local VS Code workspaces. Keep the original JSONC outside the folders
//! array, including comments, settings, recommendations, tasks and launches.
use serde_json::{Map, Value};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const MAX_FOLDERS: usize = 256;
const MAX_DOCUMENT: usize = 4 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug)]
pub struct Folder {
    pub name: String,
    pub path: PathBuf,
    // Pin the original target so retargeting a link does not replace a
    // previously trusted directory with another location.
    canonical: Option<PathBuf>,
    entry: Map<String, Value>,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub file: Option<PathBuf>,
    pub folders: Vec<Folder>,
    fallback: PathBuf,
    source: Option<Arc<str>>,
    area: Option<Range<usize>>,
    dirty: bool,
}

fn absolute(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            #[cfg(windows)]
            Component::Prefix(prefix) => {
                if let std::path::Prefix::VerbatimDisk(letter) = prefix.kind() {
                    result.push(format!("{}:", char::from(letter)));
                } else {
                    result.push(prefix.as_os_str());
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

fn valid_name(name: &str) -> Result<()> {
    if name.trim().is_empty()
        || name.len() > 512
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err("Choose a nonempty folder name without path separators.".into());
    }
    Ok(())
}

fn local_path(path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    let text = path.as_os_str().to_string_lossy();
    if text.contains("://") || text.contains('\0') {
        return false;
    }
    #[cfg(not(windows))]
    if text.starts_with("//") || text.starts_with("\\\\") {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !path.is_absolute() && path.has_root() {
            return false;
        }
        for component in path.components() {
            match component {
                Component::Prefix(p)
                    if !path.is_absolute()
                        || !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
                {
                    return false;
                }
                Component::Normal(name) if name.as_encoded_bytes().contains(&b':') => return false,
                _ => {}
            }
        }
    }
    true
}

impl Folder {
    pub fn new(path: PathBuf, name: Option<String>) -> Result<Self> {
        if !path.is_absolute() || !local_path(&path) {
            return Err("Workspace folders must be local absolute paths.".into());
        }
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("Cannot open {}. {error}", path.display()))?;
        let path = absolute(&path);
        if !path.is_dir() || path.canonicalize().ok().as_ref() != Some(&canonical) {
            return Err(format!("Not a workspace directory: {}", path.display()));
        }
        let mut entry = Map::new();
        if let Some(name) = name {
            valid_name(&name)?;
            entry.insert("name".into(), Value::String(name));
        }
        let mut folder = Self {
            name: String::new(),
            path,
            canonical: Some(canonical),
            entry,
        };
        folder.name = folder.label();
        Ok(folder)
    }

    fn from_entry(base: &Path, item: &Value) -> Result<Self> {
        let entry = item
            .as_object()
            .ok_or("Expected a workspace folder object.")?;
        let path = match (entry.get("path"), entry.get("uri")) {
            (Some(Value::String(path)), None) if local_path(Path::new(path)) => base.join(path),
            (None, Some(Value::String(uri))) => {
                let url = url::Url::parse(uri).map_err(|_| "Invalid workspace folder URI.")?;
                if url.scheme() != "file"
                    || url.host_str().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                {
                    return Err("Only local file URIs are supported for workspace folders.".into());
                }
                url.to_file_path()
                    .map_err(|_| "Invalid local workspace folder URI.")?
            }
            _ => return Err("Each folder needs one local path or file URI.".into()),
        };
        let name = match entry.get("name") {
            None => None,
            Some(Value::String(name)) => Some(name.clone()),
            Some(_) => return Err("Expected a string for the workspace folder name.".into()),
        };
        let mut folder = Self::new(path, name)?;
        folder.entry = entry.clone();
        Ok(folder)
    }

    fn label(&self) -> String {
        self.entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                self.path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .filter(|s| valid_name(s).is_ok())
            .unwrap_or_else(|| "Workspace".into())
    }

    pub(super) fn available(&self) -> bool {
        self.canonical.as_ref().is_some_and(|original| {
            self.path.is_dir() && self.path.canonicalize().is_ok_and(|now| now == *original)
        })
    }

    pub(super) fn nested_under(&self, parent: &Self) -> Option<PathBuf> {
        let relative = self
            .canonical
            .as_ref()?
            .strip_prefix(parent.canonical.as_ref()?)
            .ok()?;
        (!relative.as_os_str().is_empty()).then(|| parent.path.join(relative))
    }

    /// Check existing paths and prospective files whose closest parent is
    /// inside the original directory. Never accept a broken final symlink.
    pub(super) fn contains(&self, path: &Path) -> bool {
        let Some(anchor) = &self.canonical else {
            return false;
        };
        let Ok(relative) = path.strip_prefix(&self.path) else {
            return false;
        };
        if relative.components().any(|c| {
            !matches!(c, Component::Normal(name)
            if !cfg!(windows) || !name.as_encoded_bytes().contains(&b':'))
        }) {
            return false;
        }
        let mut existing = path;
        loop {
            match existing.canonicalize() {
                Ok(found) => {
                    return found.starts_with(anchor) && (existing == path || existing.is_dir());
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        && existing != self.path
                        && existing.symlink_metadata().is_err() => {}
                Err(_) => return false,
            }
            let Some(parent) = existing.parent() else {
                return false;
            };
            existing = parent;
        }
    }
}

fn read_document(file: &Path) -> Result<String> {
    if !fs::metadata(file).map_err(|e| e.to_string())?.is_file() {
        return Err("Choose a regular workspace file.".into());
    }
    let source = File::open(file).map_err(|e| e.to_string())?;
    let metadata = source.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_DOCUMENT as u64 {
        return Err("Choose a workspace file up to 4 MiB.".into());
    }
    let mut text = String::new();
    source
        .take(MAX_DOCUMENT as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > MAX_DOCUMENT {
        return Err("The workspace exceeds 4 MiB.".into());
    }
    Ok(text)
}

// JSONC validation is handled by import::jsonc. Here we only need the
// source span of the top-level folders array, not a second JSON parser.
fn folder_area(source: &str) -> Result<Range<usize>> {
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    let mut key = false;
    let mut opening = None;
    let mut found = None;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let first = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                if i >= bytes.len() {
                    return Err("Invalid workspace string.".into());
                }
                if depth == 1 {
                    key = serde_json::from_str::<String>(&source[first..=i])
                        .is_ok_and(|text| text == "folders");
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                    i += 1;
                }
                i += 1;
            }
            b'[' | b'{' => {
                if depth == 1 && key {
                    if found.is_some() || bytes[i] != b'[' {
                        return Err("Expected one top-level folders array.".into());
                    }
                    opening = Some(i);
                    key = false;
                }
                depth += 1;
            }
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 1
                    && let Some(start) = opening.take()
                {
                    found = Some(start..i + 1);
                }
            }
            b',' if depth == 1 => key = false,
            _ => {}
        }
        i += 1;
    }
    found.ok_or_else(|| "Expected a top-level folders array.".into())
}

fn relative_to(base: &Path, path: &Path) -> PathBuf {
    let shared = base
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        return path.to_owned();
    }
    let mut result = PathBuf::new();
    for _ in base.components().skip(shared) {
        result.push("..");
    }
    result.extend(path.components().skip(shared));
    if result.as_os_str().is_empty() {
        result.push(".");
    }
    result
}

impl Workspace {
    pub fn single(root: PathBuf, has_folder: bool) -> Self {
        let root = absolute(&root);
        let mut workspace = Self {
            folders: Vec::new(),
            file: None,
            fallback: root.clone(),
            source: None,
            area: None,
            dirty: false,
        };
        if has_folder {
            let folder = Folder::new(root.clone(), None).unwrap_or_else(|_| {
                let mut missing = Folder {
                    name: String::new(),
                    path: root,
                    canonical: None,
                    entry: Map::new(),
                };
                missing.name = missing.label();
                missing
            });
            workspace.folders.push(folder);
        }
        workspace
    }

    pub fn open(path: &Path) -> Result<Self> {
        let file = absolute(path);
        if !local_path(path) || !local_path(&file) {
            return Err("Choose a local workspace file.".into());
        }
        let base = file
            .parent()
            .ok_or("Missing workspace directory.")?
            .to_owned();
        let source = read_document(&file)?;
        let document: Value = crate::import::jsonc(&source)?;
        let items = document
            .get("folders")
            .and_then(Value::as_array)
            .ok_or("A .code-workspace file must contain a folders array.")?;
        if items.len() > MAX_FOLDERS {
            return Err(format!("A workspace supports up to {MAX_FOLDERS} folders."));
        }
        let mut folders = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            folders.push(
                Folder::from_entry(&base, item)
                    .map_err(|error| format!("Workspace folder {}. {error}", index + 1))?,
            );
        }
        Self::validate(&mut folders)?;
        Ok(Self {
            file: Some(file),
            folders,
            fallback: base,
            area: Some(folder_area(&source)?),
            source: Some(source.into()),
            dirty: false,
        })
    }

    pub fn primary(&self) -> &Path {
        self.folders.first().map_or(&self.fallback, |f| &f.path)
    }

    // Labels are for display and Quick Open only. Duplicate basenames are
    // disambiguated without changing user-supplied names in the document.
    fn validate(folders: &mut [Folder]) -> Result<()> {
        let mut paths = HashSet::new();
        let mut names = HashSet::new();
        for folder in folders {
            if !folder.available() {
                return Err(format!(
                    "Folder unavailable or changed: {}",
                    folder.path.display()
                ));
            }
            if !paths.insert(folder.canonical.clone()) {
                return Err(format!(
                    "Folder already in this workspace: {}",
                    folder.path.display()
                ));
            }
            let label = folder.label();
            let mut name = label.clone();
            let mut count = 1;
            while !names.insert(name.to_lowercase()) {
                count += 1;
                name = format!("{label} ({count})");
            }
            folder.name = name;
        }
        Ok(())
    }

    pub fn add_folder(&mut self, path: PathBuf) -> Result<()> {
        let folder = Folder::new(path, None)?;
        self.replace_folders(self.folders.len(), 0, vec![folder])
    }

    pub fn remove_folder(&mut self, index: usize) -> Result<()> {
        self.replace_folders(index, 1, vec![])
    }

    pub fn move_folder(&mut self, from: usize, to: usize) -> Result<()> {
        let count = self.folders.len();
        if from >= count || to >= count {
            return Err("Invalid workspace folder index.".into());
        }
        if from == to {
            return Ok(());
        }
        let mut updated = self.folders.clone();
        let item = updated.remove(from);
        updated.insert(to, item);
        self.replace_folders(0, count, updated)
    }

    pub fn rename_folder(&mut self, index: usize, name: String) -> Result<()> {
        let mut folder = self
            .folders
            .get(index)
            .ok_or("Invalid workspace folder index.")?
            .clone();
        if name.trim().is_empty() {
            folder.entry.remove("name");
        } else {
            valid_name(&name)?;
            folder.entry.insert("name".into(), Value::String(name));
        }
        self.replace_folders(index, 1, vec![folder])
    }

    /// Validate the complete prospective set first. A failed
    /// updateWorkspaceFolders request cannot partially remove roots.
    pub fn replace_folders(
        &mut self,
        start: usize,
        delete_count: usize,
        added: Vec<Folder>,
    ) -> Result<()> {
        let end = start
            .checked_add(delete_count)
            .filter(|&end| end <= self.folders.len())
            .ok_or("Invalid workspace folder range.")?;
        if (self.folders.len() - delete_count).saturating_add(added.len()) > MAX_FOLDERS {
            return Err(format!("A workspace supports up to {MAX_FOLDERS} folders."));
        }
        let mut updated = self.folders.clone();
        updated.splice(start..end, added);
        Self::validate(&mut updated)?;
        self.folders = updated;
        self.dirty = true;
        Ok(())
    }

    pub fn save(&mut self) -> Result<()> {
        let path = self
            .file
            .clone()
            .ok_or("Save this workspace to a .code-workspace file first.")?;
        self.save_as(&path)
    }

    /// Rebase relative folder paths when the workspace file moves. Only
    /// replace the folders array so unrelated JSONC stays byte-for-byte intact.
    pub fn save_as(&mut self, destination: &Path) -> Result<()> {
        if !local_path(destination) {
            return Err("Choose a local .code-workspace file.".into());
        }
        let mut file = absolute(destination);
        if file.extension().is_none() {
            file.set_extension("code-workspace");
        }
        if !local_path(&file)
            || !file
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("code-workspace"))
        {
            return Err("Choose a local .code-workspace file.".into());
        }
        let base = file
            .parent()
            .ok_or("Missing workspace directory.")?
            .to_owned();
        let same = self.file.as_deref() == Some(&file);
        if same && !self.dirty {
            return Ok(());
        }
        let previous = match file.symlink_metadata() {
            Ok(meta) if meta.is_file() && !meta.permissions().readonly() => {
                Some(meta.permissions())
            }
            Ok(_) => {
                return Err("Choose a writable workspace file, not a link or directory.".into());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !same => None,
            Err(e) => return Err(e.to_string()),
        };
        let source = self
            .source
            .as_deref()
            .unwrap_or("{\n  \"folders\": []\n}\n");
        let area = match &self.area {
            Some(area) => area.clone(),
            None => folder_area(source)?,
        };
        let line = source[..area.start].rsplit('\n').next().unwrap_or_default();
        let indent: String = line
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect();
        let unit = if indent.contains('\t') { "\t" } else { "  " };
        let newline = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut content = source[..area.start].to_owned();
        content.push('[');
        for (index, folder) in self.folders.iter().enumerate() {
            if !folder.available() {
                return Err(format!(
                    "Folder unavailable or changed: {}",
                    folder.path.display()
                ));
            }
            let mut item = folder.entry.clone();
            if !item.contains_key("uri") {
                let relative = relative_to(&base, &folder.path);
                let path = relative
                    .to_str()
                    .ok_or("Workspace paths must be valid Unicode.")?;
                #[cfg(windows)]
                let path = path.replace('\\', "/");
                item.insert("path".into(), Value::String(path.to_owned()));
            }
            if index != 0 {
                content.push(',');
            }
            content.push_str(newline);
            content.push_str(&indent);
            content.push_str(unit);
            content.push_str(&serde_json::to_string(&item).map_err(|e| e.to_string())?);
        }
        if !self.folders.is_empty() {
            content.push_str(newline);
            content.push_str(&indent);
        }
        content.push(']');
        let new_area = area.start..content.len();
        content.push_str(&source[area.end..]);
        if content.len() > MAX_DOCUMENT {
            return Err("This workspace would exceed 4 MiB.".into());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&base).map_err(|e| e.to_string())?;
        tmp.write_all(content.as_bytes())
            .map_err(|e| e.to_string())?;
        if let Some(permissions) = previous.as_ref() {
            tmp.as_file()
                .set_permissions(permissions.clone())
                .map_err(|e| e.to_string())?;
        }
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        if same && read_document(&file)? != source {
            return Err("This workspace changed on disk. Reopen it before editing folders.".into());
        }
        if previous.is_some() {
            tmp.persist(&file).map_err(|e| e.to_string())?;
        } else {
            tmp.persist_noclobber(&file).map_err(|e| e.to_string())?;
        }
        self.source = Some(content.into());
        self.area = Some(new_area);
        self.file = Some(file);
        self.fallback = base;
        self.dirty = false;
        Ok(())
    }

    fn folder_for(&self, path: &Path) -> Option<&Folder> {
        self.folders
            .iter()
            .filter(|f| path.starts_with(&f.path))
            .max_by_key(|f| f.path.as_os_str().len())
    }

    pub fn root_for(&self, path: &Path) -> Option<&Path> {
        self.folder_for(path)
            .filter(|f| f.contains(path))
            .map(|f| f.path.as_path())
    }

    /// Display only. Unlike root_for, this avoids filesystem IO in the paint loop.
    pub fn relative_path(&self, path: &Path) -> PathBuf {
        let Some(folder) = self.folder_for(path) else {
            return path.to_owned();
        };
        self.label_path(folder, path)
    }

    pub(super) fn label_path(&self, folder: &Folder, path: &Path) -> PathBuf {
        let relative = path.strip_prefix(&folder.path).unwrap_or(path);
        if self.folders.len() > 1 {
            Path::new(&folder.name).join(relative)
        } else {
            relative.to_owned()
        }
    }

    /// Resolve a Quick Open label, absolute path, or unambiguous existing
    /// relative path. Parent traversal never crosses into a neighboring root.
    pub fn resolve(&self, path: &Path) -> Option<PathBuf> {
        if path.is_absolute() {
            return self.root_for(path).map(|_| path.to_owned());
        }
        let mut components = path.components();
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return None;
        }
        if let Some(Component::Normal(first)) = components.next()
            && let Some(folder) = self.folders.iter().find(|f| first == f.name.as_str())
            && self.folders.len() > 1
        {
            let path = folder.path.join(components.as_path());
            return folder.contains(&path).then_some(path);
        }
        let mut found = self.folders.iter().filter_map(|folder| {
            let candidate = folder.path.join(path);
            (folder.contains(&candidate) && candidate.exists()).then_some(candidate)
        });
        let value = found.next()?;
        found.next().is_none().then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(base: &Path, name: &str) -> PathBuf {
        let path = base.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn jsonc_round_trip_rebases_paths_and_keeps_settings_and_unknown_properties() {
        let tmp = tempfile::tempdir().unwrap();
        let configs = directory(tmp.path(), "web");
        let ui = directory(&configs, "frontend");
        let server = directory(tmp.path(), "server");
        let file = configs.join("tools.code-workspace");
        let source = format!(
            "\u{feff}{}\r\n",
            r#"{
    // Do not touch these values, or the nested "folders" entry.
    "settings": { "folders": [ "]" ], "editor.fontSize": 17, "url": "https://example.invalid/", },
    "folders" /* [unused] */: [
        { "path":"./frontend", "name":"UI", "custom": ["escaped \" ] }", 2], },
        { "path":"../server" },
    ],
    "tasks": {"tasks": []},
    "launch": { "configurations": [] },
    "extensions": { "recommendations": ["mock.extension"] },
}"#
            .replace('\n', "\r\n")
        );
        fs::write(&file, &source).unwrap();
        let mut ws = Workspace::open(&file).unwrap();
        assert_eq!(ws.primary(), ui);
        assert_eq!(ws.folders[0].name, "UI");
        assert_eq!(ws.folders[1].path, server);
        ws.save().unwrap();
        assert_eq!(read_document(&file).unwrap(), source);
        ws.move_folder(1, 0).unwrap();
        ws.rename_folder(0, "API".into()).unwrap();
        ws.save().unwrap();
        let saved = read_document(&file).unwrap();
        let area = folder_area(&source).unwrap();
        assert!(saved.starts_with(&source[..area.start]));
        assert!(saved.ends_with(&source[area.end..]));
        let json: Value = crate::import::jsonc(&saved).unwrap();
        assert_eq!(json["folders"][0]["name"], "API");
        assert_eq!(json["folders"][0]["path"], "../server");
        assert_eq!(json["folders"][1]["custom"][0], "escaped \" ] }");
        assert_eq!(json["folders"][1]["path"], "frontend");
        let new_base = directory(tmp.path(), "other/deep");
        ws.save_as(&new_base.join("copy")).unwrap();
        let out = new_base.join("copy.code-workspace");
        assert_eq!(ws.file.as_ref(), Some(&out));
        let copy = Workspace::open(&out).unwrap();
        assert_eq!(copy.folders[1].path, ui);
        assert_eq!(copy.folders[0].path, server);
        let copy_json: Value = crate::import::jsonc(&read_document(&out).unwrap()).unwrap();
        assert_eq!(copy_json["folders"][1]["path"], "../../web/frontend");
        assert_eq!(read_document(&file).unwrap(), saved);
    }

    #[test]
    fn edits_validate_the_whole_set_before_replacing_any_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let one = directory(tmp.path(), "one");
        let two = directory(tmp.path(), "two");
        let three = directory(tmp.path(), "three");
        let mut ws = Workspace::single(one.clone(), true);
        assert!(ws.save().is_err());
        ws.add_folder(two.clone()).unwrap();
        assert!(ws.add_folder(tmp.path().join("one/../two")).is_err());
        assert!(ws.add_folder(tmp.path().join("missing")).is_err());
        assert!(ws.rename_folder(1, "bad/name".into()).is_err());
        assert!(ws.move_folder(1, 2).is_err());
        assert!(ws.replace_folders(1, usize::MAX, vec![]).is_err());
        let custom = Folder::new(three.clone(), Some("Repo".to_owned())).unwrap();
        let dup = Folder::new(two, Some("Alias".to_owned())).unwrap();
        assert!(ws.replace_folders(0, 1, vec![custom.clone(), dup]).is_err());
        assert_eq!(ws.folders.len(), 2);
        assert_eq!(ws.primary(), one);
        assert_eq!(ws.folders[1].name, "two");
        ws.replace_folders(0, 2, vec![custom]).unwrap();
        assert_eq!(ws.primary(), three);
        assert_eq!(ws.folders[0].name, "Repo");
        ws.rename_folder(0, String::new()).unwrap();
        assert_eq!(ws.folders[0].name, "three");
        ws.remove_folder(0).unwrap();
        let empty = tmp.path().join("empty.code-workspace");
        ws.save_as(&empty).unwrap();
        let mut opened = Workspace::open(&empty).unwrap();
        assert!(opened.folders.is_empty());
        assert!(opened.root_for(&one).is_none());
        opened.add_folder(one.clone()).unwrap();
        opened.save().unwrap();
        assert_eq!(Workspace::open(&empty).unwrap().primary(), one);
    }

    #[test]
    fn accept_local_file_uris_and_refuse_invalid_workspace_documents() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("uri.code-workspace");
        let project = directory(tmp.path(), "a project");
        let uri = url::Url::from_directory_path(&project).unwrap().to_string();
        let json = serde_json::json!({"folders": [{"uri": &uri}]});
        fs::write(&file, json.to_string()).unwrap();
        let mut ws = Workspace::open(&file).unwrap();
        assert_eq!(ws.primary(), project);
        ws.rename_folder(0, "Project".into()).unwrap();
        ws.save().unwrap();
        let updated: Value = crate::import::jsonc(&read_document(&file).unwrap()).unwrap();
        assert_eq!(updated["folders"][0]["uri"], uri);
        assert!(updated["folders"][0].get("path").is_none());
        for invalid in [
            "{}",
            r#"{"folders": [42]}"#,
            r#"{"folders": [],"folders":[]}"#,
            r#"{"folders": [{"path":"."},{"path":"a project/.."}]}"#,
            r#"{"folders": [{"path":"missing"}]}"#,
            r#"{"folders": [{"uri":"file://server.invalid/file"}]}"#,
            r#"{"folders": [{"uri":"vscode-remote://ssh-remote+host/project"}]}"#,
            r#"{"folders": [{"path":"//server.invalid/share"}]}"#,
            r#"{"folders": [{"path":".","uri":"file:///"}]}"#,
            r#"{"folders": [{"path":"","name":"Bad"}]}"#,
        ] {
            fs::write(&file, invalid).unwrap();
            assert!(Workspace::open(&file).is_err(), "{invalid}");
        }
        let large = File::create(&file).unwrap();
        large.set_len(MAX_DOCUMENT as u64 + 1).unwrap();
        assert!(Workspace::open(&file).is_err());
    }

    #[test]
    fn saving_refuses_to_overwrite_an_external_settings_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("pair.code-workspace");
        let mut ws = Workspace::single(tmp.path().to_owned(), true);
        ws.save_as(&file).unwrap();
        let external = r#"{"folders":[{"path":"."}],"settings":{"editor.lineNumbers":"relative"}}"#;
        fs::write(&file, external).unwrap();
        ws.rename_folder(0, "Updated".into()).unwrap();
        assert!(ws.save().is_err());
        assert_eq!(read_document(&file).unwrap(), external);
    }

    #[test]
    fn duplicate_names_disambiguate_and_only_resolve_within_their_original_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let a = directory(tmp.path(), "one/src");
        let b = directory(tmp.path(), "two/src");
        let mut ws = Workspace::single(a.clone(), true);
        ws.add_folder(b.clone()).unwrap();
        let first = a.join("shared.ts");
        let second = b.join("shared.ts");
        let unique = b.join("test.ts");
        for file in [&first, &second, &unique] {
            fs::write(file, "x").unwrap();
        }
        assert_eq!(ws.folders[1].name, "src (2)");
        assert_eq!(ws.relative_path(&second), Path::new("src (2)/shared.ts"));
        assert_eq!(ws.resolve(Path::new("src/shared.ts")), Some(first.clone()));
        assert_eq!(ws.resolve(Path::new("src (2)/shared.ts")), Some(second));
        assert_eq!(ws.resolve(Path::new("shared.ts")), None);
        assert_eq!(ws.resolve(Path::new("test.ts")), Some(unique));
        assert_eq!(
            ws.resolve(Path::new("src (2)/new/doc.txt")),
            Some(b.join("new/doc.txt"))
        );
        assert!(ws.resolve(Path::new("src/../../two/src/test.ts")).is_none());
        assert!(ws.root_for(&first.join("new.txt")).is_none());
        assert!(ws.root_for(&a.join("../src/shared.ts")).is_none());
        assert!(ws.root_for(tmp.path()).is_none());
        assert!(ws.resolve(tmp.path()).is_none());
        #[cfg(windows)]
        {
            assert_eq!(
                Folder::new(a.canonicalize().unwrap(), None).unwrap().path,
                a
            );
            assert!(ws.root_for(&a.join("shared.ts:hidden")).is_none());
        }
    }
}
