//! Parse desktop arguments before any GUI, files, extensions or tools start.
//! The process-wide location is set once, before the event loop creates workers.
use super::{marketplace, packages, widgets};
use std::ffi::OsString;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const HELP: &str = r#"Oxide — native Rust editor

Usage
  oxide [options] [files, folders or a .code-workspace file]
  oxide --diff <old> <new>
  oxide --install-extension <publisher.name[@version] or local.vsix>

Editor
  -n, --new-window                   Start a separate editor process
  -w, --wait                         Wait for this window to close
  -g, --goto <path:line[:column]>    Open at a one-based position
  -d, --diff <old> <new>             Compare two files in a read-only view
  --file-uri <uri>                   Open a local file URI
  --folder-uri <uri>                 Open a local folder URI
  --skip-add-to-recently-opened      Keep this workspace out of recent items
  -                                  Read UTF-8 input into an unsaved document
  --                                 Treat subsequent arguments as paths

Profiles and extensions
  --user-data-dir <path>             Use an isolated preferences and extension root
  --extensions-dir <path>            Use a separate extension folder
  --profile <name>                   Open a named, isolated profile
  --disable-extensions               Keep extensions inactive in this window
  --disable-extension <id>           Keep a specific extension inactive
  --list-extensions                  Print extension ids
  --show-versions                    Include installed versions in the list
  --category <category>              Filter the list by manifest category
  --locate-extension <id>            Print the installation path
  --install-extension <id|path>      Install a signed Open VSX package or a VSIX
  --force                            Replace a different installed registry version
  --uninstall-extension <id>         Remove an Oxide-owned extension
  --update-extensions                Update owned packages from the registry
  --disable-telemetry                Accepted for compatibility, always off

Diagnostics
  -v, --version                      Print version and target
  -h, --help                         Print this help
  --benchmark <new report.json>      Measure typing and close without saving edits

New and updated extensions stay disabled until approved in the editor."#;

#[derive(Default, Debug)]
pub(super) struct Profile {
    pub data: Option<PathBuf>,
    pub extensions: Option<PathBuf>,
    pub skip_recent: bool,
    name: Option<String>,
    disable_all: bool,
    disabled: Vec<String>,
}
impl Profile {
    pub fn isolated(&self) -> bool {
        self.data.is_some() || self.name.is_some() || self.extensions.is_some()
    }
    pub fn config(&self) -> Option<PathBuf> {
        let base = self.data.as_ref().map(|p| p.join("User")).or_else(|| {
            directories::ProjectDirs::from("", "Oxide", "Oxide")
                .map(|p| p.config_local_dir().to_owned())
        })?;
        Some(match &self.name {
            Some(name) => base.join("profiles").join(name),
            None => base,
        })
    }
    pub fn packages(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.extensions {
            return Some(dir.clone());
        }
        if self.name.is_some() {
            return self.config().map(|dir| dir.join("extensions"));
        }
        self.data.as_ref().map(|root| root.join("extensions"))
    }
    pub fn disabled(&self, id: &str) -> bool {
        self.disable_all
            || self
                .disabled
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(id))
    }
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}
static PROFILE: OnceLock<Profile> = OnceLock::new();
pub(super) fn profile() -> &'static Profile {
    PROFILE.get_or_init(Profile::default)
}

#[derive(Debug)]
enum Request {
    Install(OsString),
    Uninstall(String),
    Locate(String),
    List,
    Update,
    Help,
    Version,
}
#[derive(Default, Debug)]
pub(super) struct Launch {
    pub folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub location: Option<(usize, usize)>,
    pub benchmark: Option<PathBuf>,
    pub compare: Option<PathBuf>,
    pub input: Option<String>,
    stdin: bool,
    profile: Profile,
    requests: Vec<Request>,
    versions: bool,
    force: bool,
    category: Option<String>,
}

fn absolute(path: &OsString) -> Result<PathBuf, String> {
    if path.is_empty() {
        return Err("Expected a non-empty path".into());
    }
    std::path::absolute(path).map_err(|e| e.to_string())
}
fn argument(value: Option<OsString>, opt: &str) -> Result<OsString, String> {
    value
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{opt} needs a value"))
}
fn string(value: OsString) -> Result<String, String> {
    value
        .into_string()
        .map_err(|_| "Expected a Unicode option value".to_owned())
}
fn profile_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    let reserved = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if name.is_empty()
        || name.len() > 96
        || name.starts_with('.')
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        || matches!(reserved.as_str(), "CON" | "AUX" | "PRN" | "NUL")
        || (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && reserved
                .get(3..)
                .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit())
    {
        Err("Choose a profile name without path separators or reserved characters".into())
    } else {
        Ok(name.to_owned())
    }
}
fn identifier(raw: &str) -> Result<String, String> {
    let id = raw.trim().to_ascii_lowercase();
    let query = marketplace::Query::parse(&format!("@id:{id}"));
    if query.exact.as_deref() == Some(&id) && query.error.is_none() {
        Ok(id)
    } else {
        Err("Expected an extension id in publisher.name form".into())
    }
}

impl Launch {
    fn push(&mut self, path: PathBuf) {
        if path.is_dir() || super::workspace_actions::is_workspace_file(&path) {
            self.folders.push(path);
        } else {
            self.files.push(path);
            self.location = None;
        }
    }

    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut result = Self::default();
        let mut args = args.into_iter();
        while let Some(value) = args.next() {
            if value == "--" {
                for file in args {
                    result.push(absolute(&file)?);
                }
                break;
            }
            let Some(flag) = value.to_str().filter(|s| s.starts_with('-')) else {
                result.push(absolute(&value)?);
                continue;
            };
            let (opt, mut inline) = match flag.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => {
                    (flag, Some(OsString::from(value)))
                }
                _ => (flag, None),
            };
            let mut take = || argument(inline.take().or_else(|| args.next()), opt);
            match opt {
                "--help" | "-h" => result.requests.push(Request::Help),
                "--version" | "-v" => result.requests.push(Request::Version),
                "--new-window" | "-n" | "--wait" | "-w" | "--disable-telemetry" => {}
                "--skip-add-to-recently-opened" => result.profile.skip_recent = true,
                "--user-data-dir" => result.profile.data = Some(absolute(&take()?)?),
                "--extensions-dir" => result.profile.extensions = Some(absolute(&take()?)?),
                "--profile" => result.profile.name = Some(profile_name(&string(take()?)?)?),
                "--disable-extensions" => result.profile.disable_all = true,
                "--disable-extension" => {
                    result.profile.disabled.push(identifier(&string(take()?)?)?)
                }
                "--install-extension" => result.requests.push(Request::Install(take()?)),
                "--uninstall-extension" => result
                    .requests
                    .push(Request::Uninstall(identifier(&string(take()?)?)?)),
                "--locate-extension" => result
                    .requests
                    .push(Request::Locate(identifier(&string(take()?)?)?)),
                "--update-extensions" => result.requests.push(Request::Update),
                "--list-extensions" => result.requests.push(Request::List),
                "--category" => result.category = Some(string(take()?)?),
                "--force" => result.force = true,
                "--show-versions" => result.versions = true,
                "--goto" | "-g" => {
                    let arg = string(take()?)?;
                    let (file, location) = widgets::file_location(&arg);
                    if file.is_empty() {
                        return Err("Expected a path for --goto".into());
                    }
                    result.push(absolute(&OsString::from(file))?);
                    result.location = location;
                }
                "--diff" | "-d" => {
                    let before = absolute(&take()?)?;
                    let after = absolute(&take()?)?;
                    if !before.is_file() || !after.is_file() {
                        return Err("Choose two existing files for --diff".into());
                    }
                    result.compare = Some(before);
                    result.files.push(after);
                }
                "--folder-uri" | "--file-uri" => {
                    let address = url::Url::parse(&string(take()?)?).map_err(|e| e.to_string())?;
                    if address.host_str().is_some_and(|host| host != "localhost") {
                        return Err("Only local file URIs can be opened".into());
                    }
                    let file = address.to_file_path().map_err(|_| "Expected a file URI")?;
                    if opt == "--folder-uri" && !file.is_dir() {
                        return Err("Folder URI must point to a directory".into());
                    }
                    result.push(file);
                }
                "--benchmark" => result.benchmark = Some(absolute(&take()?)?),
                "-" => result.stdin = true,
                _ => return Err(format!("Unknown option {opt}. See oxide --help.")),
            }
            if inline.is_some() {
                return Err(format!("{opt} does not take a value"));
            }
        }
        if result
            .requests
            .iter()
            .any(|r| matches!(r, Request::Help | Request::Version))
            && result.requests.len() != 1
        {
            return Err("Use --help or --version separately from extension commands".into());
        }
        if result.benchmark.as_ref().is_some_and(|p| p.exists()) {
            return Err("Use a new report path for --benchmark".into());
        }
        let workspace_count = result.folders.iter().filter(|p| !p.is_dir()).count();
        if workspace_count > 0 && result.folders.len() > 1 {
            return Err("Open one saved workspace at a time.".into());
        }
        if result.compare.is_some() && (result.files.len() != 1 || result.stdin) {
            return Err("Use --diff with exactly two paths.".into());
        }
        if result.requests.is_empty()
            && (result.force || result.versions || result.category.is_some())
        {
            return Err("An extension option needs a matching extension command.".into());
        }
        if !result.requests.is_empty()
            && (result.stdin
                || result.benchmark.is_some()
                || !result.files.is_empty()
                || !result.folders.is_empty())
        {
            return Err(
                "Use extension and information commands separately from opening files.".into(),
            );
        }
        Ok(result)
    }

    fn command(&self, request: &Request) -> Result<(), String> {
        match request {
            Request::Help => println!("{HELP}"),
            Request::Version => println!(
                "Oxide {}\n{} {}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
            Request::List => {
                let mut packages = packages::discover();
                packages.sort_by(|a, b| a.id.cmp(&b.id));
                for item in packages {
                    if self.category.as_ref().is_some_and(|filter| {
                        !item
                            .categories
                            .iter()
                            .any(|tag| tag.eq_ignore_ascii_case(filter))
                    }) {
                        continue;
                    }
                    if self.versions {
                        println!("{}@{}", item.id, item.version);
                    } else {
                        println!("{}", item.id);
                    }
                }
            }
            Request::Locate(id) => println!("{}", installed(id)?.path.display()),
            Request::Install(arg) => {
                let path = Path::new(arg);
                if path.is_file()
                    || path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("vsix"))
                {
                    report_install(packages::install(path)?);
                } else {
                    let spec = arg
                        .to_str()
                        .ok_or("Expected an extension id or a VSIX path")?;
                    let (id, version) = spec
                        .split_once('@')
                        .map(|(id, v)| (id, Some(v)))
                        .unwrap_or((spec, None));
                    let id = identifier(id)?;
                    let proposed = listing(&id, version)?;
                    if let Ok(existing) = installed(&id)
                        && existing.owned
                    {
                        if existing.version == proposed.version {
                            println!("Already installed {}@{}", id, existing.version);
                            return Ok(());
                        }
                        if !self.force {
                            return Err(format!(
                                "{}@{} is installed. Use --force to switch to {}.",
                                id, existing.version, proposed.version
                            ));
                        }
                        report_install(marketplace::update(&proposed, &existing)?);
                    } else {
                        report_install(marketplace::install(&proposed)?);
                    }
                }
            }
            Request::Uninstall(id) => {
                let package = installed(id)?;
                if !package.owned {
                    return Err(format!("{id} is managed outside Oxide."));
                }
                packages::uninstall(&package)?;
                println!("Uninstalled {id}");
            }
            Request::Update => {
                let mut failures = 0;
                for pkg in packages::discover()
                    .into_iter()
                    .filter(|p| p.owned && p.signed)
                {
                    let result = listing(&pkg.id, None).and_then(|next| {
                        if newer(&next.version, &pkg.version) {
                            report_install(marketplace::update(&next, &pkg)?);
                        }
                        Ok(())
                    });
                    if let Err(message) = result {
                        eprintln!("{}: {message}", pkg.id);
                        failures += 1;
                    }
                }
                if failures > 0 {
                    return Err(format!("{failures} extension update(s) failed."));
                }
            }
        }
        Ok(())
    }
}

fn newer(candidate: &str, current: &str) -> bool {
    let (Ok(next), Ok(installed)) = (
        semver::Version::parse(candidate),
        semver::Version::parse(current),
    ) else {
        return false;
    };
    next.cmp_precedence(&installed).is_gt() && (next.pre.is_empty() || !installed.pre.is_empty())
}
fn installed(id: &str) -> Result<packages::Package, String> {
    packages::discover()
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| format!("{id} is not installed"))
}
fn listing(id: &str, version: Option<&str>) -> Result<marketplace::Listing, String> {
    let query = marketplace::Query::parse(&format!("@id:{id}"));
    let item = marketplace::search_page(&query, 0)?
        .items
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| format!("{id} is unavailable on Open VSX"))?;
    match version {
        None => Ok(item),
        Some(v) => item
            .versioned(v)
            .ok_or_else(|| "Invalid extension version".into()),
    }
}
fn report_install(item: packages::Package) {
    println!(
        "Installed {}@{} ({}). Review and enable it in Extensions.",
        item.id,
        item.version,
        if item.signed {
            "signature verified"
        } else {
            "unsigned local file"
        }
    );
}

// A Windows release uses the GUI subsystem. Reattach to the invoking shell
// for command output without opening a console when the user clicks the icon.
#[cfg(all(windows, not(debug_assertions)))]
fn console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(pid: u32) -> i32;
    }
    // SAFETY: ATTACH_PARENT_PROCESS is a reserved DWORD, no borrowed memory.
    unsafe {
        let _ = AttachConsole(u32::MAX);
    }
}
#[cfg(not(all(windows, not(debug_assertions))))]
fn console() {}

pub(super) fn start(args: impl IntoIterator<Item = OsString>) -> Result<Option<Launch>, String> {
    let mut launch = Launch::parse(args)?;
    if !launch.requests.is_empty() || launch.stdin {
        console();
    }
    PROFILE
        .set(std::mem::take(&mut launch.profile))
        .map_err(|_| "Profile already initialized")?;
    if !launch.requests.is_empty() {
        for command in &launch.requests {
            launch.command(command)?;
        }
        return Ok(None);
    }
    if launch.stdin {
        let input = std::io::stdin();
        if input.is_terminal() {
            return Err("Use a pipe to provide standard input".into());
        }
        let mut bytes = Vec::new();
        const LIMIT: u64 = 64 * 1024 * 1024;
        input
            .lock()
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err("Standard input exceeds 64 MiB.".into());
        }
        launch.input = Some(String::from_utf8(bytes).map_err(|_| "Standard input must be UTF-8")?);
    }
    Ok(Some(launch))
}
pub(super) fn fail(error: &str) -> ! {
    console();
    eprintln!("oxide: {error}");
    std::process::exit(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(values: &[&str]) -> Result<Launch, String> {
        Launch::parse(values.iter().map(OsString::from))
    }
    #[test]
    fn editor_locations_separators_and_profiles() {
        let l = parse(&[
            "-n",
            "--profile",
            "Dev work",
            "--user-data-dir",
            "example",
            "-g",
            "sample.ts:18:4",
        ])
        .unwrap();
        assert_eq!(l.location, Some((17, 3)));
        assert!(l.files[0].ends_with("sample.ts"));
        assert!(
            l.profile
                .packages()
                .unwrap()
                .ends_with("example/User/profiles/Dev work/extensions")
        );
        let l = parse(&["--", "--profile"]).unwrap();
        assert_eq!(l.files.len(), 1);
        assert!(l.files[0].ends_with("--profile"));
        assert!(l.profile.name().is_none());
    }
    #[test]
    fn no_profile_can_escape_a_directory() {
        for bad in [
            "..", ".", "../dev", r"x\y", ":test", "~:", "COM3", "NUL", " ", "dev.",
        ] {
            assert!(parse(&["--profile", bad]).is_err(), "accepted {bad}");
        }
        assert!(parse(&["--profile=Dev-01"]).is_ok());
    }
    #[test]
    fn invalid_commands_are_rejected_before_extensions_change() {
        for flags in [
            &["--list-extensions", "file.rs"],
            &["--install-extension", ""],
            &["--uninstall-extension", "../dev"],
            &["--file-uri", "https://example.org"],
            &["--diff", "missing"],
        ] {
            assert!(parse(flags).is_err(), "accepted {flags:?}");
        }
        let l = parse(&[
            "--list-extensions",
            "--show-versions",
            "--disable-extension",
            "one.Test",
        ])
        .unwrap();
        assert!(l.versions);
        assert!(l.profile.disabled("one.test"));
        assert!(!l.profile.disabled("two.test"));
        assert!(!l.profile.isolated());
    }
    #[test]
    fn upgrades_preserve_newer_installs_and_stable_release_channels() {
        assert!(!newer("1.8.0", "1.10.0"));
        assert!(!newer("1.9.0-beta.3", "1.8.0"));
        assert!(newer("1.10.0", "1.8.2"));
        assert!(newer("1.10.0", "1.10.0-rc.2"));
        assert!(!newer("1.9.0+build.2", "1.9.0+build.1"));
        assert!(!newer("unknown", "1.2.3"));
        assert!(parse(&["--help", "--uninstall-extension", "a.b"]).is_err());
    }
    #[test]
    fn file_uris_and_missing_argument_handling() {
        let dir = tempfile::tempdir().unwrap();
        let uri = url::Url::from_directory_path(dir.path()).unwrap();
        let l = parse(&["--folder-uri", uri.as_str()]).unwrap();
        assert_eq!(l.folders, vec![dir.path()]);
        assert!(parse(&["--goto"]).is_err());
        assert!(parse(&["--no-such-option"]).is_err());
        assert!(parse(&["--user-data-dir="]).is_err());
    }
}
