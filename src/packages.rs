//! VS Code extension manifests, with local-only installation into Oxide.
//! Scanning does not run code or write to either editor's profile.
use crate::import;
use crate::marketplace::signature::{self, EntryHashes, SignedVsix};
#[path = "extension_dependency.rs"]
mod dependency;
pub(crate) use dependency::paused_by;
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

type Result<T> = std::result::Result<T, String>;
type Object = Map<String, Value>;
const MIB: u64 = 1024 * 1024;
const RECEIPT: &str = ".oxide-vsix";
fn receipt(id: &str, version: &str, signed: bool) -> String {
    if signed {
        format!("{id}\n{version}\n{}", signature::RECEIPT)
    } else {
        format!("{id}\n{version}")
    }
}

#[derive(Clone, Debug)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    pub version: String,
    pub path: PathBuf,
    pub main: Option<PathBuf>,
    pub icon: Option<Vec<u8>>,
    pub enabled: bool,
    /// Granted in this profile, waiting for required extensions to be available.
    pub(crate) paused: bool,
    pub owned: bool,
    /// Signature checked at installation. Edited files are not re-attested.
    pub signed: bool,
    pub commands: Vec<(String, String)>,
    pub activation: Vec<String>,
    pub languages: Vec<String>,
    pub features: Vec<String>,
    pub(crate) debuggers: Arc<[Value]>,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    pub dependencies: Vec<String>,
    pub pack: Vec<String>,
    pub engine: String,
    pub license: String,
    filenames: BTreeMap<String, String>,
    suffixes: BTreeMap<String, String>,
    snippets: Vec<SnippetFile>,
}

#[derive(Clone, Debug)]
struct SnippetFile {
    languages: Vec<String>,
    relative: String,
    data: Arc<OnceLock<Option<Object>>>,
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        Value::Null => &[],
        _ => std::slice::from_ref(v),
    }
}
fn strings(value: &Value) -> Vec<String> {
    items(value)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

// The same checks apply on all platforms, including Windows filenames in
// archives created on Unix. Reject device names, ADS and ambiguous aliases.
fn component(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with(['.', ' '])
        || s.chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    {
        return false;
    }
    let base = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "AUX" | "CON" | "PRN" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) && !base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|s| {
            s.chars().count() == 1
                && s.contains([
                    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                ])
        })
}

fn relative(name: &str) -> bool {
    name.len() <= 4096 && name.split('/').count() <= 64 && name.split('/').all(component)
}

fn asset(root: &Path, name: &str) -> Option<PathBuf> {
    let slashes = name.replace('\\', "/");
    let file = slashes.trim_start_matches("./");
    if !relative(file) {
        return None;
    }
    let path = root.join(file);
    (path.is_file()
        && path
            .canonicalize()
            .ok()?
            .starts_with(root.canonicalize().ok()?))
    .then_some(path)
}

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let f = File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut data = Vec::new();
    f.take(limit + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= limit).then_some(data)
}

fn png(root: &Path, name: &str) -> Option<Vec<u8>> {
    let data = read_limited(&asset(root, name)?, MIB)?;
    art_bytes(data)
}

pub(crate) fn art_bytes(data: Vec<u8>) -> Option<Vec<u8>> {
    if data.starts_with(&[0xff, 0xd8])
        || data.starts_with(b"RIFF")
        || (data.len() <= 192 * 1024
            && data
                .get(..data.len().min(1024))?
                .windows(4)
                .any(|s| s == b"<svg"))
    {
        return Some(data);
    }
    if data.get(..8)? != b"\x89PNG\r\n\x1a\n" || data.get(12..16)? != b"IHDR" {
        return None;
    }
    for offset in [16, 20] {
        let dim = u32::from_be_bytes(data.get(offset..offset + 4)?.try_into().ok()?);
        if !(1..=2048).contains(&dim) {
            return None;
        }
    }
    Some(data)
}

fn entrypoint(dir: &Path, main: &str) -> Option<PathBuf> {
    let name = main.trim_end_matches('/');
    [
        name.to_owned(),
        format!("{name}.js"),
        format!("{name}/index.js"),
    ]
    .iter()
    .filter_map(|s| asset(dir, s))
    .find(|p| {
        matches!(
            p.extension().and_then(|e| e.to_str()),
            Some("js" | "cjs" | "mjs")
        )
    })
}

pub(crate) fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

impl Package {
    pub(crate) fn parse(dir: &Path, owned: bool) -> Result<Self> {
        let manifest = asset(dir, "package.json").ok_or("Missing extension/package.json")?;
        let data = read_limited(&manifest, 4 * MIB).ok_or("Manifest is too large or unreadable")?;
        let m: Value = import::jsonc(std::str::from_utf8(&data).map_err(error)?)?;
        let get = |key: &str| m[key].as_str().unwrap_or("");
        let (publisher, slug, version) = (get("publisher"), get("name"), get("version"));
        let id = format!("{publisher}.{slug}").to_ascii_lowercase();
        if !identifier(publisher)
            || !identifier(slug)
            || !component(&id)
            || version.is_empty()
            || version.len() > 128
            || !version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        {
            return Err("Invalid extension publisher, name or version".into());
        }
        let nls = asset(dir, "package.nls.json")
            .and_then(|p| import::read(&p).ok())
            .unwrap_or_default();
        let label = |value: &Value| {
            let text = value
                .as_str()
                .or_else(|| value["value"].as_str())
                .unwrap_or("");
            text.strip_prefix('%')
                .and_then(|v| v.strip_suffix('%'))
                .and_then(|key| nls.get(key))
                .and_then(|v| v.as_str().or_else(|| v["message"].as_str()))
                .unwrap_or(text)
                .trim()
                .to_owned()
        };
        let name = label(&m["displayName"]);
        let c = &m["contributes"];
        let mut commands = Vec::new();
        for cmd in items(&c["commands"]) {
            let Some(command) = cmd["command"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let mut title = label(&cmd["title"]);
            if title.is_empty() {
                title = command.to_owned();
            }
            let category = label(&cmd["category"]);
            if !category.is_empty() {
                title = format!("{category}: {title}");
            }
            commands.push((command.to_owned(), title));
        }
        let mut languages = Vec::new();
        let mut filenames = BTreeMap::new();
        let mut suffixes = BTreeMap::new();
        for lang in items(&c["languages"]) {
            let Some(language) = lang["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
            else {
                continue;
            };
            languages.push(language.to_owned());
            for file in strings(&lang["filenames"]) {
                filenames.insert(file.to_lowercase(), language.to_owned());
            }
            for suffix in strings(&lang["extensions"]) {
                suffixes.insert(suffix.to_lowercase(), language.to_owned());
            }
        }
        let snippets = items(&c["snippets"])
            .iter()
            .filter_map(|v| {
                Some(SnippetFile {
                    languages: strings(&v["language"]),
                    relative: v["path"].as_str()?.to_owned(),
                    data: Arc::default(),
                })
            })
            .take(128)
            .collect();
        let signed = owned
            && read_limited(&dir.join(RECEIPT), 1024)
                .is_some_and(|data| data == receipt(&id, version, true).as_bytes());
        Ok(Self {
            id,
            name: if name.is_empty() {
                slug.to_owned()
            } else {
                name
            },
            publisher: publisher.to_owned(),
            version: version.to_owned(),
            description: label(&m["description"]),
            main: m["main"].as_str().and_then(|s| entrypoint(dir, s)),
            path: dir.to_owned(),
            owned,
            signed,
            enabled: false,
            paused: false,
            icon: m["icon"].as_str().and_then(|name| png(dir, name)),
            commands,
            debuggers: items(&c["debuggers"])
                .iter()
                .filter(|v| v.is_object())
                .take(128)
                .cloned()
                .collect(),
            languages,
            filenames,
            suffixes,
            snippets,
            activation: strings(&m["activationEvents"]),
            categories: strings(&m["categories"]),
            tags: strings(&m["keywords"]),
            dependencies: strings(&m["extensionDependencies"])
                .into_iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            pack: strings(&m["extensionPack"])
                .into_iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            engine: m["engines"]["vscode"].as_str().unwrap_or_default().into(),
            license: get("license").into(),
            features: c
                .as_object()
                .map(|t| t.keys().cloned().collect())
                .unwrap_or_default(),
        })
    }

    pub fn language_id(&self, path: &Path) -> Option<&str> {
        let name = path.file_name()?.to_str()?.to_lowercase();
        self.filenames
            .get(&name)
            .or_else(|| {
                name.match_indices('.')
                    .find_map(|(i, _)| self.suffixes.get(&name[i..]))
            })
            .map(String::as_str)
    }

    pub fn snippets(&self, language_id: &str) -> Vec<(String, String, String)> {
        let mut results = Vec::new();
        let mut size = 0;
        for file in &self.snippets {
            if !file.languages.is_empty()
                && !file.languages.iter().any(|s| s == language_id || s == "*")
            {
                continue;
            }
            let Some(obj) = file
                .data
                .get_or_init(|| import::read(&asset(&self.path, &file.relative)?).ok())
            else {
                continue;
            };
            if let Ok(entries) = import::collect(obj, Some(language_id)) {
                for (prefix, desc, body) in entries {
                    size += prefix.len() + desc.len() + body.len();
                    if results.len() >= 4096 || size > 8 * MIB as usize {
                        return results;
                    }
                    results.push((prefix, desc, body));
                }
            }
        }
        results
    }
}

// Keep per-extension grants separate from editor preferences. A second window
// saving stale settings must not accidentally enable executable code.
struct Store {
    oxide: PathBuf,
    vscode: PathBuf,
}

fn direct_child(parent: &Path, path: &Path) -> bool {
    if path.parent() != Some(parent) || !path.is_dir() {
        return false;
    }
    match (parent.canonicalize(), path.canonicalize()) {
        (Ok(root), Ok(child)) => {
            child.parent() == Some(&root) && child.file_name() == path.file_name()
        }
        _ => false,
    }
}

fn subdirs(parent: &Path) -> Vec<PathBuf> {
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| {
            f.file_type().is_ok_and(|t| t.is_dir())
                && !f.file_name().to_string_lossy().starts_with('.')
        })
        .map(|f| f.path())
        .collect()
}

fn vscode_dirs(parent: &Path) -> Vec<PathBuf> {
    if parent.as_os_str().is_empty(){return Vec::new();}
    let path = parent.join("extensions.json");
    if !path.exists() {
        return subdirs(parent);
    }
    // The index excludes older versions and uninstalled extensions which
    // VS Code sometimes leaves on disk until the next launch.
    let Some(index) =
        read_limited(&path, 8 * MIB).and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok())
    else {
        return Vec::new();
    };
    index
        .iter()
        .filter_map(|v| v["relativeLocation"].as_str())
        .filter(|s| component(s))
        .map(|s| parent.join(s))
        .collect()
}

impl Store {
    fn local() -> Result<Self> {
        let profile = crate::cli::profile();
        // An explicitly provided extension root must work without an OS user
        // profile, including portable sessions and headless package checks.
        if let Some(oxide) = profile.packages() {
            return Ok(Self { oxide, vscode: PathBuf::new() });
        }
        let home = directories::BaseDirs::new().ok_or("User data folder unavailable")?;
        Ok(Self {
            oxide: home.data_local_dir().join("Oxide/extensions"),
            vscode: if profile.isolated() {
                PathBuf::new()
            } else {
                home.home_dir().join(".vscode/extensions")
            },
        })
    }

    fn discover(&self) -> Vec<Package> {
        let mut packages = BTreeMap::new();
        for (root, dirs, owned) in [
            (&self.vscode, vscode_dirs(&self.vscode), false),
            (&self.oxide, subdirs(&self.oxide), true),
        ] {
            for dir in dirs {
                if !direct_child(root, &dir) {
                    continue;
                }
                let Ok(mut package) = Package::parse(&dir, owned) else {
                    continue;
                };
                if owned && !self.installed(&package) {
                    continue;
                }
                package.enabled = read_limited(&self.state(&package), 16 * 1024)
                    .is_some_and(|s| s == Self::grant(&package));
                packages.insert(package.id.clone(), package);
            }
        }
        let mut packages: Vec<_> = packages.into_values().collect();
        packages.sort_by_cached_key(|pkg| pkg.name.to_lowercase());
        packages
    }

    fn installed(&self, pkg: &Package) -> bool {
        pkg.owned
            && pkg.path == self.oxide.join(&pkg.id)
            && direct_child(&self.oxide, &pkg.path)
            && read_limited(&pkg.path.join(RECEIPT), 1024)
                .is_some_and(|b| b == receipt(&pkg.id, &pkg.version, pkg.signed).as_bytes())
    }

    fn state(&self, pkg: &Package) -> PathBuf {
        let source = if pkg.owned { "oxide" } else { "vscode" };
        self.oxide
            .join(".enabled")
            .join(format!("{source}-{}.json", pkg.id))
    }

    fn grant(pkg: &Package) -> Vec<u8> {
        serde_json::to_vec(&(&pkg.id, &pkg.version, pkg.path.to_string_lossy()))
            .expect("serialize strings")
    }

    fn set_enabled(&self, pkg: &Package, enable: bool) -> Result<()> {
        let present = if pkg.owned {
            self.installed(pkg)
        } else {
            direct_child(&self.vscode, &pkg.path)
        };
        if !present {
            return Err("Extension folder changed. Refresh the Extensions view.".into());
        }
        let current = Package::parse(&pkg.path, pkg.owned)?;
        if current.id != pkg.id || current.version != pkg.version || current.main != pkg.main {
            return Err("Extension changed. Refresh the Extensions view.".into());
        }
        let path = self.state(pkg);
        if enable {
            let folder = path.parent().unwrap();
            fs::create_dir_all(folder).map_err(error)?;
            if !direct_child(&self.oxide, folder) {
                return Err("Invalid enablement directory".into());
            }
            let mut file = tempfile::NamedTempFile::new_in(folder).map_err(error)?;
            file.write_all(&Self::grant(pkg)).map_err(error)?;
            file.persist(path).map_err(error)?;
            Ok(())
        } else {
            self.forget(&path)
        }
    }

    fn forget(&self, path: &Path) -> Result<()> {
        if !path.try_exists().map_err(error)? {
            return Ok(());
        }
        if !direct_child(&self.oxide, path.parent().unwrap()) {
            return Err("Invalid enablement directory".into());
        }
        fs::remove_file(path).map_err(error)
    }

    fn stage(
        &self,
        archive: impl Archive,
        expected: Option<(&str, &str)>,
    ) -> Result<(tempfile::TempDir, Package)> {
        fs::create_dir_all(&self.oxide).map_err(error)?;
        let staging = tempfile::tempdir_in(&self.oxide).map_err(error)?;
        let signed = archive.unpack(staging.path())?;
        let mut pkg = Package::parse(staging.path(), true)?;
        if expected.is_some_and(|(id, version)| pkg.id != id || pkg.version != version) {
            return Err("Downloaded VSIX does not match the selected extension and version".into());
        }
        File::create_new(staging.path().join(RECEIPT))
            .and_then(|mut file| file.write_all(receipt(&pkg.id, &pkg.version, signed).as_bytes()))
            .map_err(error)?;
        pkg.signed = signed;
        Ok((staging, pkg))
    }

    fn prepare_local(&self, path: &Path) -> Result<PreparedVsix> {
        let (staging, package) = self.stage(path, None)?;
        let dest = self.oxide.join(&package.id);
        let previous = if dest.try_exists().map_err(error)? {
            if !direct_child(&self.oxide, &dest) {
                return Err("The existing package is not an Oxide installation.".into());
            }
            let old = Package::parse(&dest, true)?;
            if old.id != package.id || !self.installed(&old) {
                return Err("The existing package is not an Oxide installation.".into());
            }
            if old.version == package.version {
                return Err(format!("{} v{} is already installed.", package.name, package.version));
            }
            Some(old)
        } else {
            None
        };
        Ok(PreparedVsix { staging, package, previous })
    }

    fn install(&self, archive: impl Archive, expected: Option<(&str, &str)>) -> Result<Package> {
        let (staging, pkg) = self.stage(archive, expected)?;
        self.publish_install(staging, pkg)
    }

    fn publish_install(&self, staging: tempfile::TempDir, pkg: Package) -> Result<Package> {
        let dest = self.oxide.join(&pkg.id);
        if dest.try_exists().map_err(error)? {
            return Err(format!(
                "{} is already installed. Uninstall it before replacing it.",
                pkg.name
            ));
        }
        // A reinstallation, even of the same version, requires a fresh grant.
        self.forget(&self.state(&pkg))?;
        fs::rename(staging.path(), &dest).map_err(error)?;
        Package::parse(&dest, true)
    }

    fn update(
        &self,
        archive: impl Archive,
        id: &str,
        version: &str,
        old: &Package,
    ) -> Result<Package> {
        if !self.installed(old) || old.id != id || old.version == version {
            return Err("Choose a different version of the same Oxide extension.".into());
        }
        let (stage, _) = self.stage(archive, Some((id, version)))?;
        self.publish_update(stage, id, version, old)
    }

    fn publish_update(
        &self,
        stage: tempfile::TempDir,
        id: &str,
        version: &str,
        old: &Package,
    ) -> Result<Package> {
        // All moves stay on the same filesystem. Keep the prior directory and
        // its version-specific grant until the new package is in place.
        let rollback = tempfile::tempdir_in(&self.oxide).map_err(error)?;
        let previous = rollback.path().join("previous");
        let dest = &old.path;
        if !self.installed(old) {
            return Err("Extension changed during update. Refresh the Extensions view.".into());
        }
        fs::rename(dest, &previous).map_err(error)?;
        let mut moved = false;
        let published = (|| {
            let current = Package::parse(&previous, true)?;
            if current.id != id || current.version != old.version {
                return Err("Installed extension changed during update".into());
            }
            fs::rename(stage.path(), dest).map_err(error)?;
            moved = true;
            let new = Package::parse(dest, true)?;
            if new.id != id || new.version != version || !self.installed(&new) {
                return Err("Updated package failed validation".into());
            }
            self.forget(&self.state(old))?;
            Ok(new)
        })();
        if let Err(reason) = &published {
            let restored = if moved {
                fs::rename(dest, stage.path())
            } else {
                Ok(())
            }
            .and_then(|()| fs::rename(&previous, dest));
            if let Err(e) = restored {
                let _ = rollback.keep();
                return Err(format!(
                    "{reason}. Could not restore the previous version ({e}). Saved at {}",
                    previous.display()
                ));
            }
        }
        published
    }

    fn uninstall(&self, pkg: &Package) -> Result<()> {
        if !self.installed(pkg) {
            return Err("Only extensions installed by Oxide can be removed here.".into());
        }
        self.forget(&self.state(pkg))?;
        fs::remove_dir_all(&pkg.path).map_err(error)
    }
}

/// Keep a staged local archive across the replacement decision. The file
/// originally selected by the user is never reopened after confirmation.
pub(crate) struct PreparedVsix {
    staging: tempfile::TempDir,
    pub(crate) package: Package,
    pub(crate) previous: Option<Package>,
}

impl PreparedVsix {
    pub(crate) fn prepare(path: &Path) -> Result<Self> {
        Store::local()?.prepare_local(path)
    }

    pub(crate) fn publish(self) -> Result<Package> {
        self.publish_into(&Store::local()?)
    }

    fn publish_into(self, store: &Store) -> Result<Package> {
        let Self { staging, package, previous } = self;
        if !direct_child(&store.oxide, staging.path()) {
            return Err("The extension storage directory changed during review.".into());
        }
        let current = Package::parse(staging.path(), true)?;
        if current.id != package.id
            || current.version != package.version
            || current.signed != package.signed
            || current.main != package.main
        {
            return Err("The staged VSIX changed during review.".into());
        }
        match previous {
            Some(old) => store.publish_update(staging, &package.id, &package.version, &old),
            None => store.publish_install(staging, package),
        }
    }
}

/// Registry entry points accept only SignedVsix. A local file is explicitly
/// chosen by the user. If it has an Open VSX sidecar, verification is mandatory.
trait Archive {
    fn unpack(self, dir: &Path) -> Result<bool>;
}
impl Archive for SignedVsix {
    fn unpack(self, dir: &Path) -> Result<bool> {
        let (data, hashes) = self.into_parts();
        let mut zip = zip::ZipArchive::new(data).map_err(error)?;
        extract(&mut zip, dir, Some(hashes))?;
        Ok(true)
    }
}
impl<P: AsRef<Path> + ?Sized> Archive for &P {
    fn unpack(self, dir: &Path) -> Result<bool> {
        let path = self.as_ref();
        let file = File::open(path).map_err(error)?;
        let info = file.metadata().map_err(error)?;
        if !info.is_file() || info.len() > 256 * MIB {
            return Err("Choose a VSIX file up to 256 MiB".into());
        }
        let proof = path.with_extension("sigzip");
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("vsix"))
        {
            match fs::symlink_metadata(&proof) {
                Ok(meta) if meta.is_file() && !meta.is_symlink() => {
                    let proof = File::open(proof).map_err(error)?;
                    return SignedVsix::local(file, proof)?.unpack(dir);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => {
                    return Err("Cannot read the Open VSX signature file next to this VSIX.".into());
                }
            }
        }
        let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(error)?;
        extract(&mut zip, dir, None)?;
        Ok(false)
    }
}
fn extract<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    dir: &Path,
    mut hashes: Option<EntryHashes>,
) -> Result<()> {
    const TOTAL: u64 = 512 * MIB;
    if archive.len() > 50_000
        || archive
            .decompressed_size()
            .is_some_and(|v| v > u128::from(TOTAL))
        || archive.has_overlapping_entries().map_err(error)?
    {
        return Err(
            "Overlapping entries or VSIX exceeds 50,000 entries or 512 MiB extracted".into(),
        );
    }
    let mut budget = TOTAL;
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(error)?;
        let name = entry.name().map_err(error)?.to_string();
        let name = name.strip_suffix('/').unwrap_or(&name);
        if !relative(name) || entry.is_symlink() || entry.encrypted() {
            return Err("Unsafe or encrypted VSIX entry".into());
        }
        if entry.is_dir() {
            continue;
        }
        let size = entry.size();
        if size > 256 * MIB || size > budget {
            return Err("VSIX entry exceeds the extraction limit".into());
        }
        let Some(rel) = name.strip_prefix("extension/") else {
            if let Some(hashes) = &mut hashes {
                let n = hashes.copy(name, entry.take(size + 1), io::sink())?;
                if n != size {
                    return Err("Invalid VSIX entry length".into());
                }
                budget -= n;
            }
            continue;
        };
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).map_err(error)?;
        let mut output = File::create_new(path).map_err(error)?;
        #[cfg(unix)]
        let executable = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
        let actual = if let Some(hashes) = &mut hashes {
            hashes.copy(name, entry.take(size + 1), &mut output)?
        } else {
            io::copy(&mut entry.take(size + 1), &mut output).map_err(error)?
        };
        if actual != size {
            return Err("Invalid VSIX entry length".into());
        }
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            // Preserve executability for bundled tools without copying special
            // permission bits, write access or loosening a strict user umask.
            let mode = output.metadata().map_err(error)?.permissions().mode();
            let exec = (mode & 0o444) >> 2;
            output
                .set_permissions(fs::Permissions::from_mode((mode & 0o644) | exec))
                .map_err(error)?;
        }
        budget -= actual;
    }
    if let Some(hashes) = hashes {
        hashes.finish()?;
    }
    Ok(())
}

pub fn discover() -> Vec<Package> {
    let mut installed=Store::local().map(|s| s.discover()).unwrap_or_default();
    for package in &mut installed{
        if crate::cli::profile().disabled(&package.id){package.enabled=false;}
    }
    dependency::apply(&mut installed);
    installed
}

pub fn set_enabled(pkg: &Package, enabled: bool) -> Result<()> {
    if enabled && crate::cli::profile().disabled(&pkg.id){
        return Err("Extensions disabled by the command line stay inactive in this window.".into());
    }
    Store::local()?.set_enabled(pkg, enabled)
}

pub fn install(path: &Path) -> Result<Package> {
    Store::local()?.install(path, None)
}

pub(crate) fn install_listing(file: SignedVsix, id: &str, version: &str) -> Result<Package> {
    Store::local()?.install(file, Some((id, version)))
}

pub(crate) fn update_listing(
    file: SignedVsix,
    id: &str,
    version: &str,
    old: &Package,
) -> Result<Package> {
    Store::local()?.update(file, id, version, old)
}

/// Read local Markdown only. The caller treats links and images as text.
pub fn readme(pkg: &Package) -> Option<String> {
    markdown(
        pkg,
        &["README.md", "Readme.md", "readme.md", "README", "README.MD"],
    )
}

pub fn changelog(pkg: &Package) -> Option<String> {
    markdown(
        pkg,
        &[
            "CHANGELOG.md",
            "Changelog.md",
            "changelog.md",
            "CHANGELOG.MD",
            "CHANGELOG",
        ],
    )
}

fn markdown(pkg: &Package, names: &[&str]) -> Option<String> {
    let path = names.iter().find_map(|s| asset(&pkg.path, s))?;
    let bytes = read_limited(&path, 256 * 1024)?;
    String::from_utf8(bytes)
        .ok()
        .map(|s| s.trim_start_matches('\u{feff}').to_owned())
}

#[cfg(test)]
pub(crate) fn install_fixture(
    temp: &Path,
    file: SignedVsix,
    id: &str,
    version: &str,
) -> Result<Package> {
    Store {
        oxide: temp.join("extensions"),
        vscode: temp.join(".vscode/extensions"),
    }
    .install(file, Some((id, version)))
}

pub fn uninstall(pkg: &Package) -> Result<()> {
    Store::local()?.uninstall(pkg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::{SimpleFileOptions, ZipWriter};
    const MANIFEST: &str = r#"{
        "publisher":"Demo","name":"support","displayName":"%name%",
        "description":"Test","version":"1.0.0","main":"./out/main",
        "activationEvents":["onLanguage:example"],
        "contributes":{
            "commands":[{"command":"demo.test","category":"Test","title":"%run%"}],
            "languages":[{"id":"example","extensions":[".ex"],"filenames":["DemoFile"]},{"id":"extra","extensions":[".test.ex"]}],
            "snippets":[{"language":"example","path":"snippets/any.json"}]
        }
    }"#;

    fn scratch() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            oxide: dir.path().join("Oxide/extensions"),
            vscode: dir.path().join(".vscode/extensions"),
        };
        (dir, store)
    }

    fn vsix(dir: &Path, extra: Option<&str>) -> PathBuf {
        archive(dir, extra, MANIFEST)
    }
    #[test]
    fn existing_signature_sidecar_cannot_fall_back_to_unsigned_install() {
        let (dir, store) = scratch();
        let file = vsix(dir.path(), None);
        fs::write(file.with_extension("sigzip"), b"unexpected proof").unwrap();
        assert!(store.install(&file, None).is_err());
        assert!(store.discover().is_empty());
        fs::remove_file(file.with_extension("sigzip")).unwrap();
        let package = store.install(&file, None).unwrap();
        assert!(!package.enabled && !package.signed);
    }

    fn archive(dir: &Path, extra: Option<&str>, manifest: &str) -> PathBuf {
        let path = dir.join("demo.vsix");
        let mut zip = ZipWriter::new_stream(File::create(&path).unwrap());
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in [
            ("extension.vsixmanifest", "metadata"),
            ("extension/package.json", manifest),
            ("extension/README.md", "# Demo\n"),
            ("extension/out/main.js", "throw new Error('do not run');"),
            (
                "extension/package.nls.json",
                r#"{"name":"Sample","run":{"message":"Run"}}"#,
            ),
            (
                "extension/snippets/any.json",
                r#"{"sample":{"prefix":["demo","d"],"body":["test","$1"],}}"#,
            ),
        ] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        match extra {
            Some("symlink") => zip.add_symlink("extension/escaped", "../", opts).unwrap(),
            Some(name) => {
                zip.start_file(name, opts).unwrap();
                zip.write_all(b"payload").unwrap();
            }
            _ => {}
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn streamed_vsix_is_disabled_until_granted_and_removable() {
        let (dir, store) = scratch();
        let path = vsix(dir.path(), None);
        assert!(
            store
                .install(&path, Some(("different.extension", "1.0.0")))
                .is_err()
        );
        assert!(
            store
                .install(&path, Some(("demo.support", "2.0.0")))
                .is_err()
        );
        assert!(store.discover().is_empty());
        let pkg = store
            .install(&path, Some(("demo.support", "1.0.0")))
            .unwrap();
        assert_eq!(pkg.id, "demo.support");
        assert_eq!(pkg.name, "Sample");
        assert_eq!(pkg.main, Some(pkg.path.join("out/main.js")));
        assert_eq!(pkg.commands[0].1, "Test: Run");
        assert_eq!(pkg.activation, ["onLanguage:example"]);
        assert_eq!(pkg.language_id(Path::new("source.TEST.ex")), Some("extra"));
        assert_eq!(pkg.language_id(Path::new("DemoFile")), Some("example"));
        assert_eq!(pkg.snippets("example")[0].2, "test\n$1");
        assert!(pkg.snippets("extra").is_empty());
        assert!(pkg.owned && !pkg.enabled && !store.discover()[0].enabled);
        assert!(store.install(&path, None).is_err());
        store.set_enabled(&pkg, true).unwrap();
        assert!(store.discover()[0].enabled);
        store.set_enabled(&pkg, false).unwrap();
        assert!(!store.discover()[0].enabled);
        store.set_enabled(&pkg, true).unwrap();
        store.uninstall(&pkg).unwrap();
        assert!(store.discover().is_empty());
        store.install(&path, None).unwrap();
        assert!(!store.discover()[0].enabled);
    }

    #[test]
    fn local_review_keeps_existing_files_until_confirmed_and_uses_the_staged_version() {
        let (dir, store) = scratch();
        let file = vsix(dir.path(), None);
        let fresh = store.prepare_local(&file).unwrap();
        assert!(fresh.previous.is_none() && store.discover().is_empty());
        let installed = fresh.publish_into(&store).unwrap();
        store.set_enabled(&installed, true).unwrap();
        assert!(store.prepare_local(&file).is_err());
        let second = archive(dir.path(), None, &MANIFEST.replace("1.0.0", "2.0.0"));
        let pending = store.prepare_local(&second).unwrap();
        assert_eq!(pending.previous.as_ref().unwrap().version, "1.0.0");
        assert_eq!(pending.package.version, "2.0.0");
        let staged = pending.staging.path().to_owned();
        drop(pending);
        assert!(!staged.exists());
        let current = store.discover().pop().unwrap();
        assert!(current.enabled && current.version == "1.0.0");
        let approved = store.prepare_local(&second).unwrap();
        archive(dir.path(), None, &MANIFEST.replace("1.0.0", "3.0.0"));
        let new = approved.publish_into(&store).unwrap();
        assert_eq!(new.version, "2.0.0");
        assert!(!store.discover().pop().unwrap().enabled);
    }

    #[test]
    fn local_review_rejects_stale_package_identity() {
        let (dir, store) = scratch();
        let file = vsix(dir.path(), None);
        let pending = store.prepare_local(&file).unwrap();
        fs::write(
            pending.staging.path().join("package.json"),
            MANIFEST.replace("1.0.0", "2.0.0"),
        )
        .unwrap();
        assert!(pending.publish_into(&store).is_err());
        assert!(store.discover().is_empty());
    }

    #[test]
    fn update_requires_the_selected_version_and_revokes_the_previous_grant() {
        let (dir, store) = scratch();
        let old = store.install(&vsix(dir.path(), None), None).unwrap();
        assert_eq!(readme(&old).as_deref(), Some("# Demo\n"));
        fs::write(old.path.join("README.md"), vec![b'a'; 256 * 1024 + 1]).unwrap();
        assert!(readme(&old).is_none());
        store.set_enabled(&old, true).unwrap();
        let path = archive(dir.path(), None, &MANIFEST.replace("1.0.0", "2.0.0"));
        assert!(store.update(&path, &old.id, "2.0.1", &old).is_err());
        assert!(store.update(&path, &old.id, "1.0.0", &old).is_err());
        assert!(
            store
                .update(&path, "different.publisher", "2.0.0", &old)
                .is_err()
        );
        let current = store.discover().pop().unwrap();
        assert!(current.enabled && current.version == "1.0.0");
        let new = store.update(&path, &old.id, "2.0.0", &old).unwrap();
        assert!(new.owned && !new.enabled && new.version == "2.0.0");
        assert!(!store.state(&old).exists());
        assert!(!store.discover()[0].enabled);
        assert_eq!(readme(&new).as_deref(), Some("# Demo\n"));
        assert!(store.update(&path, &old.id, "2.0.0", &old).is_err());
    }

    #[test]
    fn failed_grant_removal_rolls_back_both_files_and_receipt() {
        let (dir, store) = scratch();
        let old = store.install(&vsix(dir.path(), None), None).unwrap();
        let path = archive(dir.path(), None, &MANIFEST.replace("1.0.0", "2.0.0"));
        // A directory in place of the grant forces a post-swap I/O failure.
        fs::create_dir_all(store.state(&old)).unwrap();
        assert!(store.update(&path, &old.id, "2.0.0", &old).is_err());
        assert!(store.installed(&old));
        assert_eq!(store.discover()[0].version, "1.0.0");
    }

    #[test]
    fn vscode_index_is_read_only_and_approval_is_specific_to_a_version() {
        let (_dir, store) = scratch();
        let active = store.vscode.join("active");
        let old = store.vscode.join("old");
        fs::create_dir_all(&active).unwrap();
        fs::create_dir_all(&old).unwrap();
        let f = active.join("package.json");
        fs::write(&f, MANIFEST).unwrap();
        fs::write(
            old.join("package.json"),
            MANIFEST.replace("support", "ignored"),
        )
        .unwrap();
        fs::write(
            store.vscode.join("extensions.json"),
            r#"[{"relativeLocation":"active"},{"relativeLocation":"../outside"}]"#,
        )
        .unwrap();
        let all = store.discover();
        assert_eq!(all.len(), 1);
        assert!(!all[0].owned && !store.oxide.exists());
        assert!(store.uninstall(&all[0]).is_err());
        store.set_enabled(&all[0], true).unwrap();
        assert!(store.discover()[0].enabled);
        assert_eq!(fs::read_to_string(&f).unwrap(), MANIFEST);
        fs::write(&f, MANIFEST.replace("1.0.0", "1.1.0")).unwrap();
        assert!(!store.discover()[0].enabled);
        assert!(store.set_enabled(&all[0], true).is_err());
    }

    #[test]
    fn rejects_unsafe_vsix_members_without_publishing_a_partial_install() {
        let (dir, store) = scratch();
        for unsafe_path in [
            "../other",
            "out/../../other",
            "bad.js:stream",
            "CON.txt",
            "../",
            "c:/file",
            "/other",
            "foo./x",
            "a\\..\\x",
            "nul",
        ] {
            assert!(!relative(unsafe_path), "{unsafe_path}");
        }
        for name in [
            "extension/../other",
            "extension/CON.txt",
            "extension/.oxide-vsix",
            "symlink",
        ] {
            assert!(
                store.install(&vsix(dir.path(), Some(name)), None).is_err(),
                "{name}"
            );
            assert!(store.discover().is_empty());
            assert!(!store.oxide.join("other").exists());
        }
    }
}
