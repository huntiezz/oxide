//! Explicit format requests only. Use existing StyLua releases, never a
//! package manager shim, project executable or bundled JS downloader.
use super::*;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const ID: &str = "johnnymorganz.stylua";
const LIMIT: usize = 2 * 1024 * 1024;
type Output = Result<String, String>;

struct Request {
    package: PathBuf,
    root: PathBuf,
    index: usize,
    path: PathBuf,
    revision: u64,
    source: ropey::Rope,
    response: Receiver<Output>,
}

#[derive(Default)]
pub struct State(Option<Request>);

fn release(cache: &Path) -> Option<PathBuf> {
    let exe = format!("stylua{}", std::env::consts::EXE_SUFFIX);
    fs::read_dir(cache)
        .ok()?
        .flatten()
        .take(256)
        .filter_map(|entry| {
            let version = entry.file_name().to_str()?.to_owned();
            let [major, minor, patch]: [&str; 3] =
                version.split('.').collect::<Vec<_>>().try_into().ok()?;
            let key = (
                major.parse::<u32>().ok()?,
                minor.parse::<u32>().ok()?,
                patch.parse::<u32>().ok()?,
            );
            let path = lsp::installed_file(cache, &format!("{version}/{exe}"))?;
            Some((key, path))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, path)| path)
}

fn executable() -> Option<PathBuf> {
    let dirs = directories::BaseDirs::new()?;
    let exe = format!("stylua{}", std::env::consts::EXE_SUFFIX);
    let cache = dirs.config_dir().join("Code/User/globalStorage").join(ID);
    lsp::installed_file(&cache, &exe)
        .or_else(|| {
            [".rokit", ".aftman"].into_iter().find_map(|manager| {
                let tools = dirs.home_dir().join(manager).join("tool-storage");
                ["johnnymorganz/stylua", "JohnnyMorganz/StyLua"]
                    .iter()
                    .find_map(|repo| release(&tools.join(repo)))
            })
        })
        .or_else(|| lsp::installed_file(&dirs.home_dir().join(".cargo/bin"), &exe))
        .or_else(|| {
            ["/opt/homebrew", "/usr/local", "/usr"]
                .into_iter()
                .find_map(|prefix| lsp::installed_file(Path::new(prefix), "bin/stylua"))
        })
}

fn run(exe: &Path, root: &Path, path: &Path, source: String) -> Output {
    if !matches!((root.canonicalize(),path.canonicalize()),(Ok(base),Ok(file)) if file.starts_with(&base))
    {
        return Err("File is outside the trusted workspace.".into());
    }
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .args(["--respect-ignores", "--verify", "--stdin-filepath"])
        .arg(path)
        .arg("-")
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let blank = source.trim().is_empty();
    let writer = thread::spawn(move || stdin.write_all(source.as_bytes()));
    let result = child.wait_with_output().map_err(|e| e.to_string())?;
    let wrote = writer.join().is_ok_and(|r| r.is_ok());
    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);
        return Err(error.trim().chars().take(512).collect());
    }
    let formatted = String::from_utf8(result.stdout).map_err(|e| e.to_string())?;
    if !wrote || formatted.contains('\0') || (!blank && formatted.trim().is_empty()) {
        return Err("No formatted output. Check .styluaignore.".into());
    }
    Ok(formatted.replace("\r\n", "\n"))
}

impl App {
    pub fn stylua_format(&mut self, ctx: &Context) -> bool {
        if !luau::supports(&self.doc().ext) || !self.has_folder || !self.trusted_file() {
            return false;
        }
        let Some(package) = self.extensions.enabled_dir(ID) else {
            return false;
        };
        let Some(exe) = executable() else {
            return false;
        };
        let doc = self.doc();
        if doc.b.rope.len_bytes() > LIMIT {
            self.notice("StyLua supports buffers up to 2 MiB.");
            return true;
        }
        let Some(path) = doc.path.clone() else {
            return false;
        };
        let root = self.project.root.clone();
        let source = doc.b.rope.clone();
        let (tx, response) = mpsc::channel();
        self.stylua.0 = Some(Request {
            package,
            root: root.clone(),
            path: path.clone(),
            index: self.current(),
            revision: doc.b.revision,
            source: source.clone(),
            response,
        });
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(run(&exe, &root, &path, source.to_string()));
            ctx.request_repaint();
        });
        true
    }

    pub fn poll_stylua(&mut self) {
        let Some(request) = self.stylua.0.as_ref() else {
            return;
        };
        let result = match request.response.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Formatter stopped.".into()),
        };
        let request = self.stylua.0.take().unwrap();
        let d = self.doc();
        if !self.has_folder
            || !self.trusted_file()
            || self.project.root != request.root
            || self.extensions.enabled_dir(ID) != Some(request.package)
            || self.current() != request.index
            || d.path.as_ref() != Some(&request.path)
            || d.b.revision != request.revision
            || d.b.rope != request.source
        {
            return;
        }
        match result {
            Err(e) => self.notice(format!("StyLua · {e}")),
            Ok(text) if d.b.rope == text.as_str() => self.notice("No formatting changes"),
            Ok(text) => {
                let d = self.doc_mut();
                let (row, col) = d.b.row_col(d.b.primary().head);
                d.b.replace_range(0, d.b.len(), &text);
                d.go(row, col);
                self.snippet = None;
                self.suggest = Default::default();
                self.notice("Formatted with StyLua");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_versioned_release_without_running_a_shim() {
        let root = tempfile::tempdir().unwrap();
        let exe = format!("stylua{}", std::env::consts::EXE_SUFFIX);
        fs::write(root.path().join(&exe), "").unwrap();
        assert!(release(root.path()).is_none());
        for folder in ["1.0.0", "2.7.0", "2.10.0", "9.0.0-rc"] {
            let dir = root.path().join(folder);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(&exe), "").unwrap();
        }
        assert_eq!(
            release(root.path()),
            Some(root.path().join("2.10.0").join(exe))
        );
    }

    #[test]
    fn format_is_undoable_and_drops_stale_or_disabled_responses() {
        let project = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"publisher":"JohnnyMorganz","name":"stylua","version":"1.0.0"}"#,
        )
        .unwrap();
        let mut package = packages::Package::parse(dir.path(), false).unwrap();
        package.enabled = true;
        let path = project.path().join("example.luau");
        fs::write(&path, "").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, project.path().to_owned(), vec![path.clone()], None);
        app.extensions.packages.push(package);
        app.trusted = false;
        assert!(!app.stylua_format(&ctx));
        app.trusted = true;
        app.doc_mut().b.insert("local a=1");
        let queue = |app: &mut App| {
            let (tx, response) = mpsc::channel();
            let d = app.doc();
            app.stylua.0 = Some(Request {
                package: dir.path().to_owned(),
                root: project.path().to_owned(),
                path: path.clone(),
                index: app.current(),
                revision: d.b.revision,
                source: d.b.rope.clone(),
                response,
            });
            tx.send(Ok("local a = 1\n".into())).unwrap();
        };
        queue(&mut app);
        app.extensions.packages[0].enabled = false;
        app.poll_stylua();
        assert_eq!(app.doc().b.text(), "local a=1");
        app.extensions.packages[0].enabled = true;
        queue(&mut app);
        app.doc_mut().b.insert("2");
        app.poll_stylua();
        assert_eq!(app.doc().b.text(), "local a=12");
        app.doc_mut().b.replace_range(0, 10, "local a=1");
        queue(&mut app);
        app.poll_stylua();
        assert_eq!(app.doc().b.text(), "local a = 1\n");
        assert_eq!(fs::read_to_string(path).unwrap(), "");
        app.doc_mut().b.undo();
        assert_eq!(app.doc().b.text(), "local a=1");
    }
}
