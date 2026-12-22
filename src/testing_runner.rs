//! Direct-argv test launches and bounded streaming of TAP / libtest results.
use super::discovery::{Case, Runner, Unit};
use super::*;
use crate::child_tree::Tree;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;

#[derive(Clone, Debug)]
pub(super) struct Task {
    pub unit: Unit,
    pub selected: Vec<Case>,
    pub all: bool,
    pub coverage: bool,
}
impl Task {
    pub fn node_options(&self) -> Vec<String> {
        let mut flags = vec![
            "--test".into(),
            "--test-isolation=none".into(),
            "--test-reporter=tap".into(),
        ];
        if self.coverage {
            flags.push("--experimental-test-coverage".into());
        }
        if !self.all {
            let patterns = self
                .selected
                .iter()
                .map(|test| escape_name(&test.name))
                .collect::<Vec<_>>()
                .join("|");
            flags.push(format!("--test-name-pattern=^(?:{patterns})$"));
        }
        flags
    }
    fn argv(&self) -> Vec<OsString> {
        match &self.unit.runner {
            Runner::Node => {
                let mut args: Vec<OsString> = self
                    .node_options()
                    .into_iter()
                    .map(OsString::from)
                    .collect();
                args.push("--".into());
                args.push(self.unit.file.as_os_str().to_owned());
                args
            }
            Runner::Cargo { manifest, target } => {
                let mut args: Vec<OsString> = vec![
                    "test".into(),
                    "--color".into(),
                    "never".into(),
                    "--manifest-path".into(),
                    manifest.as_os_str().to_owned(),
                ];
                args.extend(target.iter().map(OsString::from));
                args.push("--".into());
                args.push("--exact".into());
                if !self.all && self.selected.iter().any(|test| test.ignored) {
                    args.push("--include-ignored".into());
                }
                args.extend(self.selected.iter().map(|test| OsString::from(&test.name)));
                args
            }
        }
    }
    fn program(&self) -> Result<PathBuf, String> {
        let root = &self.unit.root;
        if !discovery::inside(&self.unit.file, root) || !self.unit.file.is_file() {
            return Err("The test file moved outside the trusted workspace. Refresh tests.".into());
        }
        match &self.unit.runner {
            Runner::Node => {
                #[cfg(test)]
                if let Some(exe) = std::env::var_os("OXIDE_TEST_NODE")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute() && p.is_file())
                {
                    return Ok(exe);
                }
                crate::lsp::node()
                    .filter(|file| file.is_absolute() && file.is_file())
                    .ok_or("Install Node.js 24 or use the bundled Oxide runtime.".into())
            }
            Runner::Cargo { manifest, .. } => {
                if !discovery::inside(manifest, root) || !manifest.is_file() {
                    return Err("The Cargo manifest moved outside the trusted workspace.".into());
                }
                let name = format!("cargo{}", std::env::consts::EXE_SUFFIX);
                let root = root.canonicalize().map_err(|e| e.to_string())?;
                let cwd = std::env::current_dir()
                    .ok()
                    .and_then(|path| path.canonicalize().ok());
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                    .filter(|dir| dir.is_absolute())
                    .map(|dir| dir.join(&name))
                    .find(|p| {
                        p.is_file()
                            && p.canonicalize().is_ok_and(|f| {
                                !f.starts_with(&root) && f.parent() != cwd.as_deref()
                            })
                    })
                    .ok_or("Install Cargo and ensure it is available on PATH.".into())
            }
        }
    }
}
fn escape_name(name: &str) -> String {
    let mut pattern = String::new();
    for ch in name.chars() {
        if r"\^$.*+?()[]{}|/".contains(ch) {
            pattern.push('\\')
        }
        pattern.push(ch);
    }
    pattern
}

#[derive(Clone, Default, Debug)]
pub(super) struct Outcome {
    pub status: Status,
    pub message: Option<String>,
    pub duration: Option<f64>,
}
impl Outcome {
    fn with(status: Status) -> Self {
        Self {
            status,
            ..Default::default()
        }
    }
}
#[derive(Default)]
pub(super) struct Batch {
    pub changes: HashMap<(u64, u64), Outcome>,
    pub output: String,
    pub done: bool,
}
impl Batch {
    fn append(&mut self, text: &str) {
        self.output.push_str(text);
        if self.output.len() > 256 * 1024 {
            let mut first = self.output.len() - 192 * 1024;
            while !self.output.is_char_boundary(first) {
                first += 1;
            }
            self.output.drain(..first);
        }
    }
}

pub(super) struct Run {
    output: Arc<Mutex<Batch>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Run {
    pub fn take(&self) -> Option<Batch> {
        let stopped = self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished());
        if stopped && self.output.is_poisoned() {
            return Some(Batch {
                done: true,
                output: "Test runner stopped unexpectedly.\n".into(),
                ..Default::default()
            });
        }
        let mut batch = self.output.try_lock().ok()?;
        if stopped && !batch.done {
            batch.done = true;
            batch.append("Test runner stopped unexpectedly.\n");
        }
        Some(std::mem::take(&mut *batch))
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        self.cancel();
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
pub(super) fn start(ctx: &Context, tasks: Vec<Task>) -> Result<Run, String> {
    let output = Arc::new(Mutex::new(Batch::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let event = output.clone();
    let cancelled = stop.clone();
    let ctx = ctx.clone();
    let worker = thread::Builder::new()
        .name("oxide-tests".into())
        .spawn(move || {
            for task in tasks {
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                let provider = task.unit.provider();
                let start = Instant::now();
                let mut parsed = Reporter::new(&task);
                if let Ok(mut batch) = event.lock() {
                    batch.append(&format!(
                        "\n▶ {}\n",
                        task.unit
                            .file
                            .strip_prefix(&task.unit.root)
                            .unwrap_or(&task.unit.file)
                            .display()
                    ));
                    batch
                        .changes
                        .insert((provider, task.unit.key), Outcome::with(Status::Running));
                }
                ctx.request_repaint();
                let result = run(&task, &cancelled, &mut parsed, &event, &ctx);
                let cancelled = cancelled.load(Ordering::Acquire);
                if let Ok(mut batch) = event.lock() {
                    parsed.finish(result, cancelled, start.elapsed(), &mut batch);
                }
                ctx.request_repaint();
            }
            if let Ok(mut batch) = event.lock() {
                if cancelled.load(Ordering::Acquire) {
                    batch.append("\nTest run cancelled.\n");
                }
                batch.done = true;
            }
            ctx.request_repaint();
        })
        .map_err(|e| format!("Cannot start the test runner. {e}"))?;
    Ok(Run {
        output,
        stop,
        worker: Some(worker),
    })
}

fn stream(
    pipe: impl Read + Send + 'static,
    stdout: bool,
    tx: mpsc::SyncSender<(bool, String)>,
) -> std::io::Result<()> {
    thread::Builder::new()
        .name("oxide-test-output".into())
        .spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                let Ok(size) = reader.by_ref().take(16384).read_until(b'\n', &mut bytes) else {
                    break;
                };
                if size == 0
                    || tx
                        .send((stdout, String::from_utf8_lossy(&bytes).into_owned()))
                        .is_err()
                {
                    break;
                }
            }
        })?;
    Ok(())
}
fn run(
    task: &Task,
    cancel: &AtomicBool,
    parsed: &mut Reporter<'_>,
    event: &Mutex<Batch>,
    ctx: &Context,
) -> Result<bool, String> {
    let program = task.program()?;
    let args = task.argv();
    if args.iter().map(|arg| arg.len() + 1).sum::<usize>() > 28_000 {
        return Err(
            "Selection too large for one test command. Run a smaller group of tests.".into(),
        );
    }
    let mut command = Command::new(program);
    #[cfg(test)]
    if matches!(task.unit.runner, Runner::Cargo { .. }) {
        command.env("CARGO_TARGET_DIR", task.unit.root.join("target"));
    }
    command
        .args(&args)
        .current_dir(&task.unit.root)
        .env("NO_COLOR", "1")
        .env("DO_NOT_TRACK", "1")
        .env("NO_TELEMETRY", "1")
        .env("OTEL_SDK_DISABLED", "true")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::child_tree::isolate(&mut command);
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start the test command. {e}"))?;
    let tree = Tree::new(&child);
    let response = (|| -> std::io::Result<bool> {
        let (tx, rx) = mpsc::sync_channel(48);
        stream(
            child
                .stdout
                .take()
                .ok_or_else(|| std::io::Error::other("Missing test output"))?,
            true,
            tx.clone(),
        )?;
        stream(
            child
                .stderr
                .take()
                .ok_or_else(|| std::io::Error::other("Missing test diagnostics"))?,
            false,
            tx,
        )?;
        let mut exit = None;
        let mut last_update = Instant::now();
        loop {
            if cancel.load(Ordering::Acquire) {
                return Ok(false);
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok((stdout, line)) => {
                    if let Ok(mut batch) = event.lock() {
                        batch.append(&line);
                        if stdout {
                            parsed.line(line.trim_end_matches(['\n', '\r']), &mut batch);
                        }
                    }
                    if last_update.elapsed() >= Duration::from_millis(33) {
                        ctx.request_repaint();
                        last_update = Instant::now();
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(status) = child.try_wait()? {
                        return Ok(status.success());
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if exit.is_none()
                && let Some(status) = child.try_wait()?
            {
                exit = Some((Instant::now(), status.success()));
            }
            if let Some((at, success)) = exit
                && at.elapsed() > Duration::from_millis(500)
            {
                return Ok(success);
            }
        }
    })();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        tree.stop(&mut child);
        let _ = child.wait();
    }
    response.map_err(|e| format!("Test process error. {e}"))
}

struct Reporter<'a> {
    task: &'a Task,
    by_name: HashMap<&'a str, VecDeque<u64>>,
    outcomes: HashMap<u64, Outcome>,
    trail: Vec<String>,
    active: Option<u64>,
    diagnostics: Option<u64>,
}
impl<'a> Reporter<'a> {
    fn new(task: &'a Task) -> Self {
        let mut by_name = HashMap::<&str, VecDeque<u64>>::new();
        for case in &task.selected {
            by_name.entry(&case.name).or_default().push_back(case.key);
        }
        Self {
            task,
            by_name,
            outcomes: HashMap::new(),
            trail: Vec::new(),
            active: None,
            diagnostics: None,
        }
    }
    fn update(&mut self, name: &str, status: Status, batch: &mut Batch) {
        self.active = None;
        let Some(next) = self.by_name.get_mut(name) else {
            return;
        };
        let key = if status.active() {
            next.front().copied()
        } else {
            next.pop_front()
        };
        if let Some(key) = key {
            let outcome = Outcome::with(status);
            self.outcomes.insert(key, outcome.clone());
            batch
                .changes
                .insert((self.task.unit.provider(), key), outcome);
            self.active = Some(key);
        }
    }
    fn note(&mut self, line: &str) {
        if let Some(key) = self.diagnostics
            && let Some(result) = self.outcomes.get_mut(&key)
            && result.status.failed()
        {
            let message = result.message.get_or_insert_with(String::new);
            if message.len() < 12 * 1024 {
                message.push_str(line);
                message.push('\n');
            }
        }
    }
    fn line(&mut self, line: &str, batch: &mut Batch) {
        match self.task.unit.runner {
            Runner::Node => self.tap(line, batch),
            Runner::Cargo { .. } => self.rust(line, batch),
        }
    }
    fn tap(&mut self, line: &str, batch: &mut Batch) {
        let s = line.trim_start();
        let depth = ((line.len() - s.len()) / 4).min(16);
        if let Some(label) = s.strip_prefix("# Subtest: ") {
            self.trail.truncate(depth);
            self.trail.push(label.replace("\\#", "#"));
            self.diagnostics = None;
            let name = self.trail.join(" ");
            self.update(&name, Status::Running, batch);
            return;
        }
        let failed = s.starts_with("not ok ");
        if let Some(rest) = s.strip_prefix("ok ").or_else(|| s.strip_prefix("not ok ")) {
            let Some((_, label)) = rest.split_once(" - ") else {
                return;
            };
            let (label, status) = if let Some((label, _)) = label
                .split_once(" # SKIP")
                .or_else(|| label.split_once(" # TODO"))
            {
                (label, Status::Skipped)
            } else if failed {
                (label, Status::Failed)
            } else {
                (label, Status::Passed)
            };
            self.trail.truncate(depth);
            self.trail.push(label.replace("\\#", "#"));
            let name = self.trail.join(" ");
            self.update(&name, status, batch);
            self.diagnostics = self.active.filter(|_| status.failed());
            return;
        }
        if let Some(ms) = s.strip_prefix("duration_ms: ")
            && let Ok(ms) = ms.parse::<f64>()
            && ms.is_finite()
            && ms >= 0.
            && let Some(key) = self.active
            && let Some(outcome) = self.outcomes.get_mut(&key)
        {
            outcome.duration = Some(ms);
            return;
        }
        if s == "..." || s.starts_with("# tests ") {
            self.diagnostics = None;
            self.active = None;
        } else if !s.starts_with("---") && !s.starts_with("type: ") {
            self.note(line);
        }
    }
    fn rust(&mut self, line: &str, batch: &mut Batch) {
        if let Some(rest) = line.strip_prefix("test ")
            && let Some((name, result)) = rest.rsplit_once(" ... ")
        {
            let status = match result.split_whitespace().next() {
                Some("ok") => Status::Passed,
                Some("FAILED") => Status::Failed,
                Some("ignored" | "ignored,") => Status::Skipped,
                _ => return,
            };
            self.update(name, status, batch);
        } else if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|s| s.strip_suffix(" stdout ----"))
        {
            self.diagnostics = self
                .task
                .selected
                .iter()
                .find(|test| test.name == name)
                .map(|test| test.key);
        } else if line == "failures:" || line.starts_with("test result:") {
            self.diagnostics = None;
        } else {
            self.note(line);
        }
    }
    fn finish(
        mut self,
        result: Result<bool, String>,
        cancelled: bool,
        elapsed: Duration,
        batch: &mut Batch,
    ) {
        let provider = self.task.unit.provider();
        let success = matches!(result, Ok(true));
        let error = result.err();
        if let Some(message) = &error {
            batch.append(message);
            batch.append("\n");
        }
        let mut missing = false;
        for case in &self.task.selected {
            let mut state = self.outcomes.remove(&case.key).unwrap_or_default();
            if state.status == Status::Unset || state.status.active() {
                if cancelled || (case.ignored && self.task.all) {
                    state = Outcome::with(Status::Skipped);
                } else {
                    state = Outcome::with(Status::Errored);
                    state.message=error.clone().or_else(||Some("The runner did not report this test. Refresh tests and check the output.".into()));
                    missing = true;
                }
            }
            batch.changes.insert((provider, case.key), state);
        }
        let status = if cancelled {
            Status::Skipped
        } else if error.is_some() || missing {
            Status::Errored
        } else if success {
            Status::Passed
        } else {
            Status::Failed
        };
        batch.changes.insert(
            (provider, self.task.unit.key),
            Outcome {
                status,
                duration: Some(elapsed.as_secs_f64() * 1000.),
                message: error,
            },
        );
    }
}
