//! Optional Code – OSS workbench. Install only the immutable build selected
//! by this editor version, after an explicit user action. Extraction runs in
//! private staging. It never writes into an existing installation.
use super::*;
use crate::style::palette as colors;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};

type Result<T> = std::result::Result<T, String>;
const MIB: u64 = 1024 * 1024;
const EXPANDED_LIMIT: u64 = 1800 * MIB;
const UPSTREAM: &str = "5333c1dd678257d8b3d71cbd683e0923ad2d3d0d";
const RELEASES: &str = "https://github.com/huntiezz/oxide/releases";
#[cfg(target_os = "windows")]
pub const PROGRAM: &str = "workbench/Oxide Workbench.exe";
#[cfg(target_os = "macos")]
pub const PROGRAM: &str = "workbench/Oxide Workbench.app/Contents/MacOS/Oxide Workbench";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const PROGRAM: &str = "workbench/oxide-workbench";

#[derive(Deserialize, Clone)]
struct Release {
    file: String,
    size: u64,
    sha256: String,
}
static BUILDS: LazyLock<HashMap<String, Release>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/workbench.json"))
        .expect("pinned Workbench releases")
});
fn platform() -> Option<String> {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!("{os}-{arch}"))
}
fn release() -> Option<&'static Release> {
    BUILDS.get(&platform()?)
}
fn root() -> Option<PathBuf> {
    let profile = crate::cli::profile().config()?;
    Some(profile.join("runtimes"))
}
fn target(dir: &Path, r: &Release) -> PathBuf {
    dir.join(format!(
        "workbench-{}-{}",
        env!("CARGO_PKG_VERSION"),
        &r.sha256[..12]
    ))
}
pub(super) fn managed() -> Option<PathBuf> {
    let base = target(&root()?, release()?);
    lsp::installed_file(&base, PROGRAM)
}

#[derive(Default)]
struct Progress {
    stop: AtomicBool,
    read: AtomicU64,
    unpacked: AtomicU64,
    total: AtomicU64,
}
impl Progress {
    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            Err("Installation cancelled.".to_owned())
        } else {
            Ok(())
        }
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(result, "{b:02x}");
    }
    result
}
fn read_verified(
    r: &Release,
    mut input: impl Read,
    file: &mut File,
    progress: &Progress,
) -> Result<()> {
    let mut sha = Sha256::new();
    let mut total = 0;
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        progress.check()?;
        let n = input.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > r.size {
            return Err("Workbench archive exceeds its published size.".into());
        }
        file.write_all(&buf[..n]).map_err(err)?;
        sha.update(&buf[..n]);
        progress.read.store(total, Ordering::Relaxed);
    }
    if total != r.size || hex(&sha.finalize()) != r.sha256 {
        return Err("The archive does not match the SHA-256 checksum for this version.".into());
    }
    file.rewind().map_err(err)
}

fn download(r: &Release, file: &mut File, progress: &Progress) -> Result<()> {
    let mut url = url::Url::parse(&format!(
        "{RELEASES}/download/v{}/{}",
        env!("CARGO_PKG_VERSION"),
        r.file
    ))
    .map_err(err)?;
    let http = crate::marketplace::agent(600);
    for _ in 0..5 {
        progress.check()?;
        let response = http
            .get(url.as_str())
            .call()
            .map_err(|_| "Could not connect to GitHub Releases.")?;
        if response.status().is_redirection() {
            let dest = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| url.join(s).ok())
                .ok_or("Missing release redirect URL.")?;
            if !matches!(
                dest.host_str(),
                Some(
                    "github.com"
                        | "release-assets.githubusercontent.com"
                        | "objects.githubusercontent.com"
                )
            ) || dest.scheme() != "https"
                || dest.port().is_some()
                || !dest.username().is_empty()
                || dest.password().is_some()
            {
                return Err("Unexpected release download destination.".into());
            }
            url = dest;
            continue;
        }
        if response.status().as_u16() != 200 {
            return Err(format!(
                "GitHub Releases returned HTTP {}. You can also install from a downloaded ZIP.",
                response.status().as_u16()
            ));
        }
        return read_verified(r, response.into_body().into_reader(), file, progress);
    }
    Err("Too many release redirects.".into())
}

fn portable(name: &str) -> Result<PathBuf> {
    let clean = name.strip_suffix('/').unwrap_or(name);
    if !clean.starts_with("workbench/")
        || clean.len() > 1024
        || clean.contains(['\\', ':', '\0'])
        || clean
            .split('/')
            .any(|s| matches!(s, "" | "." | "..") || s.ends_with(['.', ' ']))
    {
        return Err("Invalid Workbench archive path.".into());
    }
    Ok(clean.into())
}

#[cfg(unix)]
fn finish_mode(p: &Path, mode: Option<u32>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let permission = if mode.unwrap_or(0) & 0o111 != 0 {
        0o755
    } else {
        0o644
    };
    fs::set_permissions(p, fs::Permissions::from_mode(permission)).map_err(err)
}

#[cfg(target_os = "macos")]
fn link_valid(path: &Path, dest: &str, root: &Path) -> bool {
    use std::path::Component;
    let Some(mut here) = path.parent().map(Path::to_owned) else {
        return false;
    };
    if dest.len() > 1024 || dest.is_empty() {
        return false;
    }
    for part in Path::new(dest).components() {
        match part {
            Component::Normal(name) => here.push(name),
            Component::CurDir => {}
            Component::ParentDir if here != root => {
                here.pop();
            }
            _ => return false,
        }
    }
    here.starts_with(root)
}

fn unpack(file: File, stage: &Path, progress: &Progress) -> Result<()> {
    let mut archive = zip::ZipArchive::new(file).map_err(err)?;
    if archive.is_empty() || archive.len() > 20000 {
        return Err("Unexpected Workbench file count.".into());
    }
    let mut seen = HashSet::with_capacity(archive.len());
    let mut total = 0u64;
    let mut entries = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let f = archive.by_index(i).map_err(err)?;
        let name = portable(&f.name().map_err(err)?)?;
        if !seen.insert(name.to_string_lossy().to_lowercase()) {
            return Err("Duplicate Workbench file.".into());
        }
        total = total
            .checked_add(f.size())
            .filter(|n| *n <= EXPANDED_LIMIT)
            .ok_or("Expanded Workbench is too large.")?;
        entries.push((i, stage.join(name)));
    }
    progress.total.store(total.max(1), Ordering::Relaxed);
    let mut block = vec![0u8; 128 * 1024];
    let mut done = 0u64;
    #[cfg(target_os = "macos")]
    let mut links = Vec::new();
    for (i, p) in entries {
        progress.check()?;
        let mut f = archive.by_index(i).map_err(err)?;
        if f.is_dir() {
            fs::create_dir_all(&p).map_err(err)?;
            continue;
        }
        fs::create_dir_all(p.parent().ok_or("Missing parent")?).map_err(err)?;
        if f.is_symlink() {
            #[cfg(not(target_os = "macos"))]
            return Err("Unexpected Workbench link.".into());
            #[cfg(target_os = "macos")]
            {
                if f.size() > 1024 {
                    return Err("Excessive Workbench link size.".into());
                }
                let mut dest = String::new();
                f.take(1025).read_to_string(&mut dest).map_err(err)?;
                if !link_valid(&p, &dest, &stage.join("workbench")) {
                    return Err("Invalid Workbench link.".into());
                }
                links.push((p, dest));
                continue;
            }
        }
        let mut output = File::create_new(&p).map_err(err)?;
        let mut left = f.size();
        loop {
            progress.check()?;
            let n = f.read(&mut block).map_err(err)?;
            if n == 0 {
                break;
            }
            left = left
                .checked_sub(n as u64)
                .ok_or("Mismatched Workbench entry.")?;
            output.write_all(&block[..n]).map_err(err)?;
            done += n as u64;
            progress.unpacked.store(done, Ordering::Relaxed);
        }
        if left != 0 {
            return Err("Incomplete Workbench entry.".into());
        }
        drop(output);
        #[cfg(unix)]
        finish_mode(&p, f.unix_mode())?;
    }
    #[cfg(target_os = "macos")]
    {
        // Relative framework links are created only after all regular files.
        for (p, dest) in &links {
            std::os::unix::fs::symlink(dest, p).map_err(err)?;
        }
        let root = stage.join("workbench").canonicalize().map_err(err)?;
        for (p, _) in &links {
            if !p.canonicalize().map_err(err)?.starts_with(&root) {
                return Err("External Workbench framework.".into());
            }
        }
    }
    let product = if cfg!(target_os = "macos") {
        "workbench/Oxide Workbench.app/Contents/Resources/app/product.json"
    } else {
        "workbench/resources/app/product.json"
    };
    let meta: serde_json::Value =
        serde_json::from_reader(File::open(stage.join(product)).map_err(err)?.take(4 * MIB))
            .map_err(err)?;
    if meta["commit"] != UPSTREAM
        || meta["applicationName"] != "oxide-workbench"
        || !stage.join(PROGRAM).is_file()
    {
        return Err("Incompatible Workbench distribution.".into());
    }
    progress.check()
}

fn install(dir: &Path, r: &Release, source: Option<&Path>, progress: &Progress) -> Result<PathBuf> {
    let dest = target(dir, r);
    if dest.try_exists().map_err(err)? {
        return Err("This Workbench version already exists. The folder was left untouched.".into());
    }
    fs::create_dir_all(dir).map_err(err)?;
    let mut file = tempfile::tempfile_in(dir).map_err(err)?;
    if let Some(path) = source {
        let input = File::open(path).map_err(err)?;
        if !input.metadata().map_err(err)?.is_file() {
            return Err("Choose a regular ZIP file.".into());
        }
        read_verified(r, input, &mut file, progress)?;
    } else {
        download(r, &mut file, progress)?;
    }
    progress.check()?;
    let staging = tempfile::Builder::new()
        .prefix(".oxide-workbench-")
        .tempdir_in(dir)
        .map_err(err)?;
    let stage = staging.path().join("package");
    unpack(file, &stage, progress)?;
    progress.check()?;
    if dest.try_exists().map_err(err)? {
        return Err("This Workbench version is already present.".into());
    }
    fs::rename(&stage, &dest).map_err(err)?;
    Ok(dest.join(PROGRAM))
}

struct Job {
    progress: Arc<Progress>,
    reply: mpsc::Receiver<Result<PathBuf>>,
    local: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.progress.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct Setup {
    pub open: bool,
    job: Option<Job>,
    error: Option<String>,
    ready: bool,
}
enum Intent {
    Close,
    Online,
    Local,
    Open,
    Cancel,
    Website,
}

impl Setup {
    fn start(&mut self, ctx: &Context, file: Option<PathBuf>) {
        let Some((r, dir)) = release().cloned().zip(root()) else {
            self.error = Some("The local application folder is unavailable.".to_owned());
            return;
        };
        let progress = Arc::new(Progress::default());
        let copy = progress.clone();
        let repaint = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let local = file.is_some();
        let launched = std::thread::Builder::new()
            .name("workbench-setup".into())
            .spawn(move || {
                let result = install(&dir, &r, file.as_deref(), &copy);
                let _ = tx.send(result);
                repaint.request_repaint();
            });
        if let Err(e) = launched {
            self.error = Some(e.to_string());
            return;
        }
        self.error = None;
        self.job = Some(Job {
            progress,
            reply: rx,
            local,
        });
    }

    fn poll(&mut self) -> Option<Result<PathBuf>> {
        let job = self.job.as_mut()?;
        let result = match job.reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The Workbench installer stopped.".to_owned())
            }
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        self.job = None;
        self.ready = result.is_ok();
        self.error = result.as_ref().err().cloned();
        Some(result)
    }

    fn panel(&self, ctx: &Context) -> Option<Intent> {
        let mut action = None;
        let modal=egui::Modal::new(Id::new("workbench-setup")).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-70.).clamp(216.,488.));
            ui.spacing_mut().item_spacing=vec2(8.,10.);
            ui.horizontal(|ui|{
                ui.label(RichText::new(icons::EXTENSIONS).color(colors().link).size(20.));
                ui.label(RichText::new("Oxide Workbench").font(semibold(16.)));
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    if btn(ui,icons::CLOSE,"Close"){action=Some(Intent::Close);}
                });
            });
            ui.separator();
            if self.ready {
                ui.label("The download matched its release checksum. Workbench is ready to open.");
                ui.label(RichText::new("Opens the saved files from this window in a separate Code – OSS profile.").color(colors().dim));
                ui.horizontal_wrapped(|ui|{
                    if action_button(ui,"Open Workbench",true).clicked(){action=Some(Intent::Open);}
                    if action_button(ui,"Close",false).clicked(){action=Some(Intent::Close);}
                });
                return;
            }
            if let Some(job)=&self.job{
                let p=&job.progress;
                let total=p.total.load(Ordering::Relaxed);
                let bytes=p.read.load(Ordering::Relaxed);
                let (title,done,size)=if total==0{
                    (if job.local{"Verifying ZIP"}else{"Downloading and verifying"},bytes,release().map_or(1,|r|r.size))
                }else{("Installing Workbench",p.unpacked.load(Ordering::Relaxed),total)};
                let cancelling=p.stop.load(Ordering::Relaxed);
                ui.label(if cancelling{"Cancelling installation…"}else{title});
                ui.add(egui::ProgressBar::new((done as f32/size as f32).clamp(0.,1.))
                    .text(format!("{} / {} MB",done/1_000_000,size/1_000_000)).desired_width(ui.available_width()));
                ui.horizontal_wrapped(|ui|{
                    if action_button(ui,"Continue in Background",true).clicked(){action=Some(Intent::Close);}
                    if !cancelling && action_button(ui,"Cancel",false).clicked(){action=Some(Intent::Cancel);}
                });
                return;
            }
            ui.label("Use extensions that need the upstream VS Code APIs, webviews and debugger. Workbench runs Code – OSS 1.151.1 in a separate desktop window and profile.");
            if let Some(r)=release(){
                ui.label(RichText::new(format!("{}  ·  {} MB",r.file,r.size/1_000_000)).font(semibold(13.)));
                ui.label(RichText::new("Downloads from GitHub Releases. Oxide verifies the pinned SHA-256 checksum before installing.").color(colors().dim));
                if cfg!(target_os="macos"){ui.label("This build is ad hoc signed and has no Apple notarization.");}
                if cfg!(windows){ui.label("The Windows build is unsigned.");}
            }else{
                ui.label("This platform requires manual installation. Place the extracted workbench folder next to Oxide.");
            }
            if let Some(error)=&self.error{ui.label(RichText::new(error).color(colors().orange));}
            ui.horizontal_wrapped(|ui|{
                if release().is_some(){
                    if action_button(ui,"Download and Install",true).clicked(){action=Some(Intent::Online);}
                    if action_button(ui,"Install from ZIP…",false).clicked(){action=Some(Intent::Local);}
                }
                if action_button(ui,"View Releases",release().is_none()).clicked(){action=Some(Intent::Website);}
            });
        });
        if modal.should_close() {
            Some(Intent::Close)
        } else {
            action
        }
    }
}
impl App {
    pub(super) fn workbench_setup(&mut self, ctx: &Context) {
        if let Some(result) = self.workbench.poll()
            && !self.workbench.open
        {
            match result {
                Ok(_) => self
                    .notice("Oxide Workbench is installed. Run Extensions: Open Oxide Workbench."),
                Err(e) => self.notice(e),
            }
        }
        if !self.workbench.open {
            return;
        }
        if self.workbench.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(70));
        }
        match self.workbench.panel(ctx) {
            Some(Intent::Close) => self.workbench.open = false,
            Some(Intent::Open) => {
                self.workbench.open = false;
                self.extension_workbench(ctx);
            }
            Some(Intent::Online) => self.workbench.start(ctx, None),
            Some(Intent::Local) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Oxide Workbench ZIP", &["zip"])
                    .pick_file()
                {
                    self.workbench.start(ctx, Some(path));
                }
            }
            Some(Intent::Cancel) => {
                if let Some(job) = &self.workbench.job {
                    job.progress.stop.store(true, Ordering::Relaxed);
                }
            }
            Some(Intent::Website) => {
                ctx.open_url(egui::OpenUrl::new_tab(format!("{RELEASES}/latest")))
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::{SimpleFileOptions, ZipWriter};
    fn fixture(dir: &Path) -> (Release, PathBuf) {
        let file = dir.join("package.zip");
        let mut zip = ZipWriter::new_stream(File::create(&file).unwrap());
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let product = if cfg!(target_os = "macos") {
            "workbench/Oxide Workbench.app/Contents/Resources/app/product.json"
        } else {
            "workbench/resources/app/product.json"
        };
        zip.start_file(product, opts).unwrap();
        zip.write_all(
            serde_json::json!({"commit":UPSTREAM,"applicationName":"oxide-workbench"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        zip.start_file(PROGRAM, opts.unix_permissions(0o755))
            .unwrap();
        zip.write_all(b"fixture only").unwrap();
        zip.finish().unwrap();
        let data = fs::read(&file).unwrap();
        (
            Release {
                file: "package.zip".into(),
                size: data.len() as u64,
                sha256: hex(&Sha256::digest(data)),
            },
            file,
        )
    }

    #[test]
    fn install_checks_size_digest_and_identity_before_preserving_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let (r, file) = fixture(dir.path());
        let base = dir.path().join("profiles/my profile/runtimes");
        let mut wrong = r.clone();
        wrong.sha256 = "0".repeat(64);
        assert!(
            install(&base, &wrong, Some(&file), &Progress::default())
                .unwrap_err()
                .contains("checksum")
        );
        wrong = r.clone();
        wrong.size -= 1;
        assert!(install(&base, &wrong, Some(&file), &Progress::default()).is_err());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        let p = Progress::default();
        p.stop.store(true, Ordering::Relaxed);
        assert!(
            install(&base, &r, Some(&file), &p)
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(!target(&base, &r).exists());
        let exe = install(&base, &r, Some(&file), &Progress::default()).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"fixture only");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        fs::write(&exe, "local copy").unwrap();
        assert!(install(&base, &r, Some(&file), &Progress::default()).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"local copy");
    }

    #[test]
    fn archive_roots_and_metadata_are_platform_specific() {
        for raw in [
            "../other",
            "workbench/../other",
            "/workbench/other",
            "workbench/a:b",
            "folder/file",
            "workbench//x",
            "workbench/a./b",
            "workbench/f\\b",
        ] {
            assert!(portable(raw).is_err(), "{raw}");
        }
        for (target, r) in &*BUILDS {
            assert_eq!(r.file, format!("Oxide-Workbench-{target}.zip"));
            assert!(r.size > 100 * MIB && r.size < 500 * MIB);
            assert_eq!(r.sha256.len(), 64);
            assert!(r.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    #[ignore = "requires the published GitHub release and network access"]
    fn live_pinned_workbench_download() {
        let dir = tempfile::tempdir().unwrap();
        let package = release().expect("No Workbench package for this platform.");
        let progress = Progress::default();
        let program = install(dir.path(), package, None, &progress).unwrap();
        assert_eq!(program, target(dir.path(), package).join(PROGRAM));
        assert!(program.is_file());
        assert_eq!(progress.read.load(Ordering::Relaxed), package.size);
        assert!(progress.unpacked.load(Ordering::Relaxed) > 450 * MIB);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "requires the matching pinned Oxide Workbench ZIP on disk"]
    fn real_workbench_install() {
        let dir = tempfile::tempdir().unwrap();
        let archive = PathBuf::from(std::env::var_os("OXIDE_TEST_WORKBENCH_ZIP").unwrap());
        let release = release().unwrap();
        let p = Progress::default();
        let installed = install(dir.path(), release, Some(&archive), &p).unwrap();
        assert!(installed.is_file());
        assert!(p.unpacked.load(Ordering::Relaxed) > 450 * MIB);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
