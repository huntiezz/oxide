//! Python kernel supervisor. The approved executable gets a fixed argv,
//! cell text travels through stdin, and each notebook owns its child tree.
use super::*;
use crate::child_tree::{Tree, isolate};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;

const BRIDGE: &str = include_str!("../assets/notebook-kernel.py");
const MESSAGE_LIMIT: usize = 2 * 1024 * 1024;

pub(super) fn executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            && !path
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps"))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
}
pub(super) fn interpreters(root: &Path) -> Vec<PathBuf> {
    // Looking for an executable is deliberately distinct from launching Python.
    let mut found = Vec::new();
    #[cfg(test)]
    if let Some(p) = std::env::var_os("OXIDE_TEST_JUPYTER") {
        found.push(p.into());
    }
    for venv in [".venv", "venv"] {
        let path = if cfg!(windows) {
            "Scripts/python.exe"
        } else {
            "bin/python"
        };
        found.push(root.join(venv).join(path));
    }
    if let Some(env) = std::env::var_os("VIRTUAL_ENV") {
        found.push(PathBuf::from(env).join(if cfg!(windows) {
            "Scripts/python.exe"
        } else {
            "bin/python"
        }));
    }
    let root = root.canonicalize().ok();
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).take(128) {
        if !dir.is_absolute() || root.as_deref().is_none_or(|r| dir.starts_with(r)) {
            continue;
        }
        for name in if cfg!(windows) {
            ["python.exe", "python3.exe"]
        } else {
            ["python3", "python"]
        } {
            found.push(dir.join(name));
        }
    }
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(base).join("Programs/Python");
        for version in (9..=16).rev() {
            found.push(base.join(format!("Python3{version}/python.exe")));
        }
    }
    let mut unique = HashSet::new();
    found.retain(|p| unique.insert(p.clone()) && executable(p));
    found.truncate(20);
    found
}

type Reply = Result<Value, String>;
pub(super) struct Session {
    tx: mpsc::SyncSender<Vec<u8>>,
    rx: mpsc::Receiver<Reply>,
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    pub ready: bool,
}
impl Session {
    pub fn spawn(ctx: &Context, interpreter: &Path, cwd: &Path) -> Result<Self, String> {
        if !executable(interpreter) || !cwd.is_absolute() || !cwd.is_dir() {
            return Err(
                "The selected Python executable or working directory is unavailable.".to_owned(),
            );
        }
        let (tx, requests) = mpsc::sync_channel::<Vec<u8>>(1);
        let (events, rx) = mpsc::sync_channel::<Reply>(8);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let interpreter = interpreter.to_owned();
        let cwd = cwd.to_owned();
        let ctx = ctx.clone();
        let worker = thread::Builder::new()
            .name("notebook-kernel".into())
            .spawn(move || {
                if let Err(e) = serve(&ctx, &interpreter, &cwd, requests, &events, &stop) {
                    let _ = events.try_send(Err(e));
                    ctx.request_repaint();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            rx,
            cancel,
            worker: Some(worker),
            ready: false,
        })
    }
    pub fn send(&self, msg: &Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
        if bytes.len() > model::MAX_BYTES {
            return Err("Run a smaller group of cells.".to_owned());
        }
        bytes.push(b'\n');
        self.tx
            .try_send(bytes)
            .map_err(|_| "The Python kernel is unavailable.".into())
    }
    pub fn receive(&mut self) -> Option<Reply> {
        match self.rx.try_recv() {
            Ok(reply) => {
                if reply.as_ref().is_ok_and(|v| v["action"] == "ready") {
                    self.ready = true;
                }
                Some(reply)
            }
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("The Python kernel exited.".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let until = Instant::now() + Duration::from_secs(2);
            while !worker.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(4));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

fn relay(ctx: &Context, stdout: impl Read, events: &mpsc::SyncSender<Reply>, cancel: &AtomicBool) {
    let mut input = BufReader::new(stdout);
    while !cancel.load(Ordering::Acquire) {
        let mut buf = Vec::new();
        let Ok(n) = input
            .by_ref()
            .take((MESSAGE_LIMIT + 1) as u64)
            .read_until(b'\n', &mut buf)
        else {
            break;
        };
        if n == 0 {
            break;
        }
        let mut event = if n > MESSAGE_LIMIT || !buf.ends_with(b"\n") {
            Err("The kernel sent an oversized message.".to_owned())
        } else {
            serde_json::from_slice::<Value>(&buf)
                .map_err(|_| "The kernel returned an invalid response.".into())
        };
        let invalid = event.is_err();
        while !cancel.load(Ordering::Acquire) {
            match events.try_send(event) {
                Ok(()) => {
                    ctx.request_repaint();
                    break;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return,
                Err(mpsc::TrySendError::Full(pending)) => {
                    event = pending;
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        if invalid {
            break;
        }
    }
}

fn serve(
    ctx: &Context,
    python: &Path,
    cwd: &Path,
    requests: mpsc::Receiver<Vec<u8>>,
    events: &mpsc::SyncSender<Reply>,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let dir = tempfile::Builder::new()
        .prefix("oxide-jupyter-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(python);
    command
        .current_dir(cwd)
        .args(["-I", "-u", "-c", BRIDGE])
        .env("JUPYTER_RUNTIME_DIR", dir.path())
        .env("JUPYTER_CONFIG_DIR", dir.path())
        .env("IPYTHONDIR", dir.path())
        .env("JUPYTER_NO_CONFIG", "1")
        .env("DO_NOT_TRACK", "1")
        .env("NO_TELEMETRY", "1")
        .env("OTEL_SDK_DISABLED", "true")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONSTARTUP")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    isolate(&mut command);
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start the Python kernel. {e}"))?;
    let tree = Tree::new(&child);
    let status = (|| {
        if !tree.attached() {
            return Err("Could not isolate the Python kernel process.".to_owned());
        }
        let mut stdin = child.stdin.take().ok_or("Missing kernel input.")?;
        let stdout = child.stdout.take().ok_or("Missing kernel output.")?;
        let ctx = ctx.clone();
        let sink = events.clone();
        let stop = cancel.clone();
        let reader = thread::Builder::new()
            .name("notebook-reader".into())
            .spawn(move || {
                relay(&ctx, stdout, &sink, &stop);
            })
            .map_err(|e| e.to_string())?;
        let stop = cancel.clone();
        let writer = thread::Builder::new()
            .name("notebook-writer".into())
            .spawn(move || {
                if stdin.write_all(b"start\n").is_err() {
                    return;
                }
                while !stop.load(Ordering::Acquire) {
                    match requests.recv_timeout(Duration::from_millis(80)) {
                        Ok(bytes) => {
                            if stdin.write_all(&bytes).is_err() {
                                break;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        while !cancel.load(Ordering::Acquire) {
            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                break;
            }
            if writer.is_finished() || reader.is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    })();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        tree.stop(&mut child);
        let _ = child.wait();
    }
    ctx.request_repaint();
    status
}
