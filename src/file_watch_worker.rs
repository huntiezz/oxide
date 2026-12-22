//! A single background coordinator owns the OS watches. Events are only hints.
//! Coalesce editor saves and rename pairs, then read the current file exactly
//! once. A slow metadata sweep also covers dropped watches and network drives.
use super::{
    Change, Revert, Scope, Target, Update,
    disk::{Raw, Stamp},
};
use eframe::egui::Context;
use notify::{
    Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{MetadataKind, ModifyKind, RenameMode},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_millis(115);
const SWEEP: Duration = Duration::from_millis(1800);
const PROJECT_DELAY: Duration = Duration::from_millis(320);

enum Signal {
    Configure(Arc<Scope>, bool, Option<Revert>),
    Event(notify::Result<Event>),
    Stop,
}
pub(super) struct Worker {
    tx: SyncSender<Signal>,
    pub rx: Receiver<Update>,
    stop: Arc<AtomicBool>,
}
impl Worker {
    pub fn spawn(ctx: &Context) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(512);
        // Keep the number of decoded, potentially large files in flight small.
        let (answer, out) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Self {
            tx: tx.clone(),
            rx: out,
            stop: stop.clone(),
        };
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("file watcher".into())
            .spawn(move || {
                let overflow = Arc::new(AtomicBool::new(false));
                let dropped = overflow.clone();
                let handler = move |event: notify::Result<Event>| {
                    if event
                        .as_ref()
                        .is_ok_and(|e| e.kind.is_access() && !e.need_rescan())
                    {
                        return;
                    }
                    if tx.try_send(Signal::Event(event)).is_err() {
                        dropped.store(true, Ordering::Release);
                    }
                };
                let watcher =
                    RecommendedWatcher::new(handler, Config::default().with_follow_symlinks(false))
                        .ok();
                let mut reader = Reader {
                    watcher,
                    ctx,
                    answer,
                    overflow,
                    stop,
                    roots: vec![],
                    observed: HashMap::new(),
                    files: HashMap::new(),
                    index: HashMap::new(),
                    tasks: HashMap::new(),
                    project: None,
                    rename: None,
                    sweep: Instant::now() + SWEEP,
                };
                reader.run(rx);
            })?;
        Ok(worker)
    }
    pub fn configure(
        &self,
        scope: Arc<Scope>,
        force: bool,
        revert: Option<Revert>,
    ) -> Result<(), TryRecvError> {
        self.tx
            .try_send(Signal::Configure(scope, force, revert))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => TryRecvError::Empty,
                mpsc::TrySendError::Disconnected(_) => TryRecvError::Disconnected,
            })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.tx.try_send(Signal::Stop);
    }
}

struct File {
    spec: Target,
    stamp: Option<Stamp>,
    missing: bool,
    moved: Option<PathBuf>,
}
struct Task {
    due: Instant,
    attempts: u8,
    revert: Option<Revert>,
}
struct ProjectChange {
    start: Instant,
    due: Instant,
    tree: bool,
}
struct Reader {
    watcher: Option<RecommendedWatcher>,
    ctx: Context,
    answer: SyncSender<Update>,
    overflow: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    roots: Vec<PathBuf>,
    observed: HashMap<PathBuf, RecursiveMode>,
    files: HashMap<u64, File>,
    index: HashMap<PathBuf, u64>,
    tasks: HashMap<u64, Task>,
    project: Option<ProjectChange>,
    rename: Option<(Instant, Option<usize>, PathBuf)>,
    sweep: Instant,
}

fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let mut path = path.to_owned();
        path.as_mut_os_string().make_ascii_lowercase();
        path
    }
    #[cfg(not(windows))]
    path.to_owned()
}

fn project_change(path: &Path, kind: EventKind) -> Option<bool> {
    let mut parts = path.iter();
    while let Some(part) = parts.next() {
        if part == ".git" {
            return match parts.next().and_then(|n| n.to_str()) {
                Some("index" | "HEAD" | "packed-refs" | "refs") => Some(false),
                _ => None,
            };
        }
        if matches!(
            part.to_str(),
            Some("target" | "node_modules" | ".venv" | "__pycache__" | ".hg" | ".svn")
        ) {
            return None;
        }
    }
    Some(matches!(
        kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Any
    ))
}

impl Reader {
    fn emit(&self, result: Update) {
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        if self.answer.send(result).is_ok() {
            self.ctx.request_repaint();
        }
    }

    fn set_watches(&mut self) {
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };
        let mut want = HashMap::new();
        // Only trusted roots are watched recursively. A standalone file or
        // a file in a restricted window is watched as that single path.
        for root in &self.roots {
            if !self
                .roots
                .iter()
                .any(|other| other != root && root.starts_with(other))
            {
                want.insert(root.clone(), RecursiveMode::Recursive);
            }
        }
        for f in self.files.values() {
            if !self.roots.iter().any(|root| f.spec.path.starts_with(root)) {
                want.insert(f.spec.path.clone(), RecursiveMode::NonRecursive);
            }
        }
        self.observed.retain(|path, mode| {
            if want.get(path) == Some(mode) {
                return true;
            }
            let _ = watcher.unwatch(path);
            false
        });
        for (path, mode) in want {
            if !self.observed.contains_key(&path) && watcher.watch(&path, mode).is_ok() {
                self.observed.insert(path, mode);
            }
        }
    }

    fn configure(&mut self, scope: &Scope, force: bool, revert: Option<Revert>) {
        let keep: HashSet<_> = scope.files.iter().map(|f| f.key).collect();
        self.files.retain(|k, _| keep.contains(k));
        self.tasks.retain(|k, _| keep.contains(k));
        if self.roots != scope.roots {
            self.project = None;
            self.rename = None;
            self.roots.clone_from(&scope.roots);
        }
        self.index.clear();
        let now = Instant::now();
        for spec in &scope.files {
            self.index.insert(path_key(&spec.path), spec.key);
            let fresh = self
                .files
                .get(&spec.key)
                .is_none_or(|f| f.spec.path != spec.path);
            if fresh {
                self.files.insert(
                    spec.key,
                    File {
                        spec: spec.clone(),
                        stamp: None,
                        missing: false,
                        moved: None,
                    },
                );
            }
            let Some(file) = self.files.get_mut(&spec.key) else {
                continue;
            };
            let recover = spec.recover && !file.spec.recover;
            file.spec.recover = spec.recover;
            let discard = revert.filter(|action| action.key == spec.key);
            if fresh || force || recover || discard.is_some() {
                self.queue(spec.key, now, discard);
            }
        }
        self.set_watches();
    }

    fn queue(&mut self, key: u64, due: Instant, revert: Option<Revert>) {
        let task = self.tasks.entry(key).or_insert(Task {
            due,
            attempts: 0,
            revert,
        });
        // A refresh or watcher event cannot discard an explicit revert.
        if revert.is_some() {
            task.revert = revert;
        }
        task.due = due;
    }

    fn touch_workspace(&mut self, now: Instant, tree: bool) {
        if self.roots.is_empty() {
            return;
        }
        let notification = self.project.get_or_insert(ProjectChange {
            start: now,
            due: now,
            tree,
        });
        notification.tree |= tree;
        notification.due =
            (now + PROJECT_DELAY).min(notification.start + Duration::from_millis(1500));
    }

    fn rescan(&mut self) {
        let now = Instant::now();
        for key in self.files.keys().copied().collect::<Vec<_>>() {
            self.queue(key, now + QUIET, None);
        }
        self.touch_workspace(now, true);
    }

    fn moved(&mut self, from: &Path, to: &Path) {
        if !self.roots.iter().any(|root| to.starts_with(root)) {
            return;
        }
        if let Some(key) = self.index.get(&path_key(from))
            && let Some(file) = self.files.get_mut(key)
        {
            file.moved = Some(to.to_owned());
        }
    }

    fn event(&mut self, event: Event) {
        if event.need_rescan() {
            self.rescan();
            return;
        }
        if matches!(
            event.kind,
            EventKind::Access(_)
                | EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime))
        ) {
            return;
        }
        let now = Instant::now();
        if let EventKind::Modify(ModifyKind::Name(mode)) = event.kind {
            match (mode, event.paths.as_slice()) {
                (RenameMode::Both, [from, to, ..]) => self.moved(from, to),
                (RenameMode::From, [path, ..]) => {
                    self.rename = Some((now, event.tracker(), path.clone()))
                }
                (RenameMode::To, [path, ..]) => {
                    if let Some((time, tracker, prior)) = self.rename.take()
                        && now.duration_since(time) < QUIET
                        && tracker == event.tracker()
                    {
                        self.moved(&prior, path);
                    }
                }
                _ => {}
            }
        }
        for path in &event.paths {
            if let Some(key) = self.index.get(&path_key(path)).copied() {
                self.queue(key, now + QUIET, None);
            }
            let relative = self.roots.iter().find_map(|r| path.strip_prefix(r).ok());
            if let Some(tree) = relative.and_then(|p| project_change(p, event.kind)) {
                self.touch_workspace(now, tree);
            }
        }
    }

    fn sweep(&mut self, now: Instant) {
        self.sweep = now + SWEEP;
        let mut pending = Vec::new();
        for (key, f) in &self.files {
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            if self.tasks.contains_key(key) {
                continue;
            }
            let changed = match f.spec.path.metadata() {
                Ok(meta) => f.missing || f.stamp != Some(Stamp::from(&meta)),
                Err(e) => !f.missing || e.kind() != io::ErrorKind::NotFound,
            };
            if changed {
                pending.push(*key);
            }
        }
        for key in pending {
            self.queue(key, now + QUIET, None);
        }
    }

    fn read(&mut self, key: u64, mut task: Task) {
        let Some(file) = self.files.get_mut(&key) else {
            return;
        };
        let mut rearm = false;
        let next = match Raw::read(&file.spec.path, file.spec.canonical.as_deref()) {
            Ok(raw) => {
                rearm = file.missing || file.stamp.is_some_and(|old| old.replaced_by(raw.stamp));
                file.stamp = Some(raw.stamp);
                file.missing = false;
                file.moved = None;
                if task.revert.is_none() && raw.digest == file.spec.digest {
                    if file.spec.canonical.is_none() {
                        file.spec.canonical = Some(raw.canonical.clone());
                    }
                    Change::Verified(raw.canonical)
                } else {
                    match raw.load() {
                        Ok(loaded) => Change::Loaded(Box::new(loaded)),
                        Err(error) => Change::Failed(error.to_string()),
                    }
                }
            }
            Err(error) => {
                if task.attempts < 2
                    && matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::PermissionDenied
                            | io::ErrorKind::NotFound
                    )
                {
                    task.due = Instant::now() + QUIET;
                    task.attempts += 1;
                    self.tasks.insert(key, task);
                    return;
                }
                if error.kind() == io::ErrorKind::NotFound {
                    file.stamp = None;
                    file.missing = true;
                    Change::Missing(file.moved.clone())
                } else {
                    Change::Failed(error.to_string())
                }
            }
        };
        let path = file.spec.path.clone();
        // Direct watches can follow the old inode after an atomic save.
        // Reinstall only that file's watch, keeping a restricted window's
        // parent directory and sibling files outside the watched scope.
        if rearm
            && !self.roots.iter().any(|root| path.starts_with(root))
            && let Some(watcher) = self.watcher.as_mut()
        {
            if self.observed.remove(&path).is_some() {
                let _ = watcher.unwatch(&path);
            }
            if watcher.watch(&path, RecursiveMode::NonRecursive).is_ok() {
                self.observed
                    .insert(path.clone(), RecursiveMode::NonRecursive);
            }
        }
        self.emit(Update::File(key, path, task.revert, next));
    }

    fn run(&mut self, rx: Receiver<Signal>) {
        while !self.stop.load(Ordering::Acquire) {
            let now = Instant::now();
            if self.overflow.swap(false, Ordering::AcqRel) {
                self.rescan();
            }
            if now >= self.sweep {
                self.sweep(now);
            }
            if self.project.as_ref().is_some_and(|p| p.due <= now)
                && let Some(p) = self.project.take()
            {
                self.emit(Update::Workspace(p.tree));
            }
            let mut deadline = self.sweep;
            if let Some(project) = &self.project {
                deadline = deadline.min(project.due);
            }
            let next = self
                .tasks
                .iter()
                .min_by_key(|(_, t)| t.due)
                .map(|(key, t)| (*key, t.due));
            if let Some((key, due)) = next {
                if due <= now {
                    if let Some(task) = self.tasks.remove(&key) {
                        self.read(key, task);
                    }
                    continue;
                }
                deadline = deadline.min(due);
            }
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Signal::Configure(scope, force, revert)) => {
                    self.configure(&scope, force, revert)
                }
                Ok(Signal::Event(Ok(event))) => self.event(event),
                Ok(Signal::Event(Err(_))) => self.rescan(),
                Ok(Signal::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}
