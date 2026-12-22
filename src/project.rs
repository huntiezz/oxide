//! Project model, Quick Open, text search and Git integration.
//!
//! Scorer and ranking ported from Microsoft VS Code (5752945b),
//! src/vs/base/common/fuzzyScorer.ts, with cases from fuzzyScorer.test.ts.
//! Copyright (c) Microsoft Corporation. Licensed under MIT, see LICENSE.txt.

#[path = "workspace.rs"]
mod workspace;
pub use workspace::{Folder, Workspace};
#[path = "project_git.rs"]
pub(crate) mod git_service;

use ignore::{
    WalkBuilder,
    gitignore::{Gitignore, GitignoreBuilder},
};
use regex::{Regex, RegexBuilder};
use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

const MAX_INDEX_FILES: usize = 200_000;
const MAX_PATH_BYTES: usize = 64 * 1024 * 1024;
const MAX_GIT_OUTPUT: u64 = 16 * 1024 * 1024;
const MAX_PICK_QUERY: usize = 1024;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    /// Zero-based line and Unicode scalar columns. The end is exclusive.
    pub line: usize,
    pub column: usize,
    pub end_column: usize,
    pub text: String,
    line_hash: u64,
}

fn line_hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl Hit {
    pub fn matches_line(&self, text: &str) -> bool {
        line_hash(text) == self.line_hash
    }
}

#[derive(Clone, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub status: char,
    pub staged: bool,
    renamed_from: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct GitStatus {
    pub root: PathBuf,
    pub top_level: bool,
    pub graph: git_service::Graph,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub available: bool,
    pub branch: String,
    pub changes: Vec<Change>,
    decorations: HashMap<PathBuf, char>,
}

struct Job<T> {
    receiver: Receiver<T>,
    stop: Arc<AtomicBool>,
}

impl<T: Send + 'static> Job<T> {
    fn run(worker: impl FnOnce(mpsc::Sender<T>, Arc<AtomicBool>) + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        // If a thread cannot be created, dropping the sender delivers the
        // same disconnected-worker error as an interrupted job.
        let _ = thread::Builder::new().spawn(move || worker(sender, cancel));
        Self { receiver, stop }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        // A fresh channel per job prevents late results from an old query
        // contaminating its replacement, even during rapid typing.
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum SearchUpdate {
    Batch(Vec<Hit>),
    Done(bool),
}

struct Picks {
    query: String,
    limit: usize,
    result: Vec<PathBuf>,
}

struct Index {
    paths: Vec<PathBuf>,
    relative: Vec<String>,
    limited: bool,
}

enum HistoryResult {
    Blame(String),
    Commits(Vec<(String, String)>),
}

pub struct Project {
    pub workspace: Workspace,
    /// First workspace root for services which need a default directory.
    pub root: PathBuf,
    pub allow_git: bool,
    pub has_folder: bool,
    pub files: Arc<Vec<PathBuf>>,
    pub indexing: bool,
    pub searching: bool,
    pub hits: Vec<Hit>,
    pub truncated: bool,
    pub error: Option<String>,
    pub git: GitStatus,
    more_git: Vec<GitStatus>,
    graph_filter: Option<bool>,
    pub(crate) git_receipt: Option<git_service::Receipt>,
    pub git_busy: bool,
    pub blame: Option<String>,
    pub history: Vec<(String, String)>,
    pub history_busy: bool,
    history_job: Option<Job<Result<HistoryResult, String>>>,
    relative: Vec<String>,
    index_job: Option<Job<Index>>,
    search_job: Option<Job<SearchUpdate>>,
    git_job: Option<Job<git_service::Update>>,
    pending_search: Option<Regex>,
    pending_git: bool,
    pub tree_generation: usize,
    tree: RefCell<HashMap<PathBuf, Vec<Entry>>>,
    picks: RefCell<Option<Picks>>,
}

// Windows directory junctions can redirect even when file_type does not
// report a symbolic link. Never traverse them or read their ignore files.
fn ordinary_directory(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_dir()
}

fn local_ignores(dir: &Path) -> Option<Gitignore> {
    let mut builder = None;
    let mut add = |path: PathBuf| {
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
        {
            let rules = builder.get_or_insert_with(|| GitignoreBuilder::new(dir));
            let _ = rules.add(path);
        }
    };
    let git = dir.join(".git");
    if ordinary_directory(&git) && ordinary_directory(&git.join("info")) {
        add(git.join("info/exclude"));
    }
    add(dir.join(".gitignore"));
    add(dir.join(".ignore"));
    builder?.build().ok()
}

/// Start each walk at its own root. The default matcher can read parent
/// files, linked .git directories and user settings. For a local workspace
/// use only regular ignore files beneath that root, including its own rules
/// when an explicitly added folder is nested inside an ignored directory.
fn walk(root: &Path, nested: HashSet<PathBuf>, branch: Option<PathBuf>) -> WalkBuilder {
    let mut walk = WalkBuilder::new(root);
    // WalkBuilder requires a Sync predicate even on its sequential, depth-first
    // iterator. Only retain rules from the currently visited ancestry.
    let mut ancestors = Vec::new();
    if let Some(rules) = local_ignores(root) {
        ancestors.push((0, rules));
    }
    let rules = Mutex::new(ancestors);
    walk.standard_filters(false)
        .follow_links(false)
        .filter_entry(move |e| {
            if e.depth() == 0 {
                return true;
            }
            if branch.as_ref().is_some_and(|dir| {
                e.path().parent() != Some(dir.as_path()) && !dir.starts_with(e.path())
            }) {
                return false;
            }
            if e.file_type().is_none_or(|t| t.is_symlink()) || nested.contains(e.path()) {
                return false;
            }
            if matches!(
                e.file_name().to_str(),
                Some(".git" | ".hg" | ".svn" | ".DS_Store" | "node_modules")
            ) {
                return false;
            }
            let is_dir = e.file_type().is_some_and(|kind| kind.is_dir());
            if cfg!(windows) && is_dir && !ordinary_directory(e.path()) {
                return false;
            }
            let mut active = rules.lock().expect("sequential directory walk");
            while active.last().is_some_and(|(level, _)| *level >= e.depth()) {
                active.pop();
            }
            for (_, matcher) in active.iter().rev() {
                let matched = matcher.matched(e.path(), is_dir);
                if matched.is_ignore() {
                    return false;
                }
                if matched.is_whitelist() {
                    break;
                }
            }
            if is_dir
                && branch.as_ref().is_none_or(|dir| dir.starts_with(e.path()))
                && let Some(local) = local_ignores(e.path())
            {
                active.push((e.depth(), local));
            }
            true
        });
    walk
}

impl Project {
    #[cfg(test)]
    pub fn new(root: PathBuf) -> Self {
        Self::open(root, true, true)
    }
    pub fn open(root: PathBuf, has_folder: bool, allow_git: bool) -> Self {
        Self::from_workspace(Workspace::single(root, has_folder), allow_git)
    }

    pub fn from_workspace(workspace: Workspace, allow_git: bool) -> Self {
        let has_folder = !workspace.folders.is_empty();
        let mut project = Self {
            has_folder,
            allow_git: has_folder && allow_git,
            root: workspace.primary().to_owned(),
            workspace,
            files: Arc::default(),
            indexing: false,
            searching: false,
            hits: Vec::new(),
            truncated: false,
            error: None,
            git: GitStatus::default(),
            more_git: Vec::new(),
            graph_filter: None,
            git_receipt: None,
            git_busy: false,
            blame: None,
            history: vec![],
            history_busy: false,
            history_job: None,
            relative: Vec::new(),
            index_job: None,
            search_job: None,
            git_job: None,
            pending_search: None,
            pending_git: false,
            tree_generation: 0,
            tree: RefCell::default(),
            picks: RefCell::default(),
        };
        project.refresh();
        project
    }

    pub fn folders(&self) -> &[Folder] {
        &self.workspace.folders
    }

    pub fn root_for(&self, path: &Path) -> Option<&Path> {
        self.workspace.root_for(path)
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.root_for(path).is_some()
    }

    pub fn relative_path(&self, path: &Path) -> PathBuf {
        self.workspace.relative_path(path)
    }

    pub fn resolve(&self, path: &Path) -> Option<PathBuf> {
        self.workspace.resolve(path)
    }

    pub fn refresh(&mut self) {
        static NEXT_TREE: AtomicUsize = AtomicUsize::new(1);
        self.tree_generation = NEXT_TREE.fetch_add(1, Ordering::Relaxed);
        if !self.has_folder {
            return;
        }
        self.tree.get_mut().clear();
        self.indexing = true;
        let workspace = self.workspace.clone();
        self.index_job = Some(Job::run(move |sender, stop| {
            let mut files = Vec::new();
            let mut relative = Vec::new();
            let mut bytes = 0usize;
            let mut limited = false;
            for folder in &workspace.folders {
                if !folder.available() {
                    continue;
                }
                let offset = files.len();
                let nested = workspace
                    .folders
                    .iter()
                    .filter_map(|f| f.nested_under(folder))
                    .collect();
                for entry in walk(&folder.path, nested, None).build().flatten() {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if entry.file_type().is_some_and(|kind| kind.is_file()) {
                        bytes = bytes
                            .saturating_add(entry.path().as_os_str().len())
                            .saturating_add(folder.name.len());
                        if files.len() == MAX_INDEX_FILES || bytes > MAX_PATH_BYTES {
                            limited = true;
                            break;
                        }
                        files.push(entry.into_path());
                    }
                }
                // Stable workspace order, deterministic order within a root.
                files[offset..].sort_unstable();
                relative.extend(files[offset..].iter().map(|path| {
                    workspace
                        .label_path(folder, path)
                        .to_string_lossy()
                        .into_owned()
                }));
                if limited {
                    break;
                }
            }
            let _ = sender.send(Index {
                paths: files,
                relative,
                limited,
            });
        }));
        self.refresh_git();
    }

    /// Drain ready messages without waiting for any worker or acquiring I/O locks.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(job) = &self.index_job {
            let result = job.receiver.try_recv();
            if !matches!(result, Err(TryRecvError::Empty)) {
                match result {
                    Ok(index) => {
                        if index.limited {
                            self.error = Some(format!(
                                "Index limited to {} files. Open a smaller folder to search all files.",
                                index.paths.len()
                            ));
                        }
                        self.files = Arc::new(index.paths);
                        self.relative = index.relative;
                        self.picks.get_mut().take();
                    }
                    Err(_) => self.error = Some("File indexing failed".into()),
                }
                self.index_job = None;
                self.indexing = false;
                changed = true;
                if let Some(pattern) = self.pending_search.take() {
                    self.start_search(pattern);
                }
            }
        }
        if let Some(job) = &self.search_job {
            loop {
                match job.receiver.try_recv() {
                    Ok(SearchUpdate::Batch(batch)) => {
                        self.hits.extend(batch);
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    finished => {
                        if let Ok(SearchUpdate::Done(truncated)) = finished {
                            self.truncated = truncated;
                        } else {
                            self.error = Some("Search worker exited unexpectedly".into());
                        }
                        self.search_job = None;
                        self.searching = false;
                        changed = true;
                        break;
                    }
                }
            }
        }
        if let Some(job) = &self.git_job {
            let result = job.receiver.try_recv();
            if !matches!(result, Err(TryRecvError::Empty)) {
                match result {
                    Ok(update) => {
                        self.git = update.primary;
                        self.more_git = update.others;
                        if let Some(receipt) = update.receipt {
                            self.git_receipt = Some(receipt);
                        }
                        if let Some(err) = update.error {
                            self.error = Some(err)
                        }
                    }
                    Err(_) => self.error = Some("Git worker exited unexpectedly".into()),
                }
                self.git_job = None;
                self.git_busy = false;
                changed = true;
                if std::mem::take(&mut self.pending_git) {
                    self.refresh_git();
                }
            }
        }
        if let Some(job) = &self.history_job {
            let result = job.receiver.try_recv();
            if !matches!(result, Err(TryRecvError::Empty)) {
                match result {
                    Ok(Ok(HistoryResult::Blame(line))) => self.blame = Some(line),
                    Ok(Ok(HistoryResult::Commits(commits))) => self.history = commits,
                    Ok(Err(err)) => self.error = Some(err),
                    Err(_) => self.error = Some("Git history worker exited unexpectedly".into()),
                }
                self.history_job = None;
                self.history_busy = false;
                changed = true;
            }
        }
        changed
    }

    pub fn children(&self, dir: &Path) -> Vec<Entry> {
        if !self.has_folder {
            return vec![];
        }
        let mut tree = self.tree.borrow_mut();
        if let Some(entries) = tree.get(dir) {
            return entries.clone();
        }
        let Some(root) = self.root_for(dir) else {
            return vec![];
        };
        let depth = dir.strip_prefix(root).unwrap_or(dir).components().count() + 1;
        let mut entries: Vec<_> = walk(root, HashSet::new(), Some(dir.to_owned()))
            .max_depth(Some(depth))
            .build()
            .flatten()
            .filter(|e| e.depth() == depth)
            .filter_map(|e| {
                let kind = e.file_type()?;
                (kind.is_dir() || kind.is_file()).then(|| Entry {
                    is_dir: kind.is_dir(),
                    path: e.into_path(),
                })
            })
            .take(20_000)
            .collect();
        entries.sort_by_cached_key(|e| {
            (
                !e.is_dir,
                e.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
        });
        tree.insert(dir.to_owned(), entries.clone());
        entries
    }

    pub fn pick(&self, query: &str, limit: usize) -> Vec<PathBuf> {
        if query.len() > MAX_PICK_QUERY || limit == 0 {
            return Vec::new();
        }
        let limit = limit.min(4096);
        if let Some(prev) = self.picks.borrow().as_ref()
            && prev.query == query
            && prev.limit == limit
        {
            return prev.result.clone();
        }
        let filter = Query::new(query);
        let result: Vec<PathBuf> = if filter.parts.is_empty() {
            self.files.iter().take(limit).cloned().collect()
        } else {
            let mut scores = Vec::new();
            let mut row = Vec::new();
            for (path, relative) in self.files.iter().zip(&self.relative) {
                if let Some(score) = filter.rank(relative, &mut row) {
                    scores.push((Reverse(score), relative.len(), path));
                }
            }
            if scores.len() > limit {
                scores.select_nth_unstable(limit);
                scores.truncate(limit);
            }
            scores.sort_unstable();
            scores
                .into_iter()
                .map(|(_, _, path)| path.clone())
                .collect()
        };
        *self.picks.borrow_mut() = Some(Picks {
            query: query.to_owned(),
            limit,
            result: result.clone(),
        });
        result
    }

    pub fn search(&mut self, query: &str, regex: bool, case_sensitive: bool, whole_word: bool) {
        if !self.has_folder {
            return;
        }
        self.cancel_search();
        self.hits.clear();
        self.truncated = false;
        self.error = None;
        if query.is_empty() {
            return;
        }
        if query.len() > 16 * 1024 {
            self.error = Some("Search queries are limited to 16 KiB.".into());
            return;
        }
        let mut source = if regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        if whole_word {
            source = format!(r"\b(?:{source})\b");
        }
        match RegexBuilder::new(&source)
            .case_insensitive(!case_sensitive)
            .build()
        {
            Err(error) => self.error = Some(error.to_string()),
            Ok(pattern) => {
                self.searching = true;
                if self.indexing {
                    self.pending_search = Some(pattern);
                } else {
                    self.start_search(pattern);
                }
            }
        }
    }

    fn start_search(&mut self, pattern: Regex) {
        let files = self.files.clone();
        let workspace = self.workspace.clone();
        self.search_job = Some(Job::run(move |sender, stop| {
            let mut batch = Vec::new();
            let mut count = 0;
            let mut contents = String::new();
            let mut last_update = std::time::Instant::now();
            for path in files.iter() {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                // A directory or file may have been replaced by a symlink
                // between indexing and a later text search.
                if workspace.root_for(path).is_none() || !read_text(path, &mut contents) {
                    continue;
                }
                for (line, text) in contents.lines().enumerate() {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let (mut last_byte, mut last_column) = (0, 0);
                    let mut fingerprint = None;
                    for m in pattern.find_iter(text) {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        if count == 10_000 {
                            let _ = sender.send(SearchUpdate::Batch(batch));
                            let _ = sender.send(SearchUpdate::Done(true));
                            return;
                        }
                        let column = last_column + text[last_byte..m.start()].chars().count();
                        let end_column = column + m.as_str().chars().count();
                        (last_byte, last_column) = (m.end(), end_column);
                        let from = text[..m.start()]
                            .char_indices()
                            .rev()
                            .nth(79)
                            .map_or(0, |(i, _)| i);
                        let preview = text[from..].chars().take(300).collect();
                        batch.push(Hit {
                            path: path.clone(),
                            line,
                            column,
                            end_column,
                            text: preview,
                            line_hash: *fingerprint.get_or_insert_with(|| line_hash(text)),
                        });
                        count += 1;
                        if batch.len() >= 128
                            && sender
                                .send(SearchUpdate::Batch(std::mem::take(&mut batch)))
                                .is_err()
                        {
                            return;
                        }
                    }
                }
                if !batch.is_empty() && last_update.elapsed().as_millis() >= 40 {
                    if sender
                        .send(SearchUpdate::Batch(std::mem::take(&mut batch)))
                        .is_err()
                    {
                        return;
                    }
                    last_update = std::time::Instant::now();
                }
            }
            let _ = sender.send(SearchUpdate::Batch(batch));
            let _ = sender.send(SearchUpdate::Done(false));
        }));
    }

    pub fn cancel_search(&mut self) {
        self.pending_search = None;
        self.search_job = None;
        self.searching = false;
    }
}

fn read_text(path: &Path, contents: &mut String) -> bool {
    const LIMIT: u64 = 16 * 1024 * 1024;
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    if file
        .metadata()
        .is_ok_and(|m| m.len() > LIMIT || !m.is_file())
    {
        return false;
    }
    contents.clear();
    if file.take(LIMIT + 1).read_to_string(contents).is_err()
        || contents.len() > LIMIT as usize
        || contents.contains('\0')
    {
        return false;
    }
    if contents.starts_with('\u{feff}') {
        contents.drain(..3);
    }
    true
}

// Quick Open. VS Code's score matrix only needs the previous diagonal and
// the current left cell when the caller doesn't need highlight positions.
// Reuse one row across every candidate to make space linear in path length.
type Row = Vec<(i32, i32)>;

fn folded(c: char) -> char {
    match c {
        '\\' => '/',
        c if c.is_ascii() => c.to_ascii_lowercase(),
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

fn char_score(q: char, ch: char, previous: Option<char>, run: i32) -> i32 {
    let position = match previous {
        None => 8,
        Some('/' | '\\') => 5,
        Some('_' | '-' | '.' | ' ' | '\'' | '"' | ':') => 4,
        Some(_) if ch.is_ascii_uppercase() && run == 0 => 2,
        _ => 0,
    };
    1 + i32::from(q == ch) + position + run.min(3) * 6 + (run - 3).max(0) * 3
}

fn score(query: &str, target: &str, exact: bool, row: &mut Row) -> Option<i32> {
    if query.len() > MAX_PICK_QUERY
        || target.len() > 128 * 1024
        || query.len().saturating_mul(target.len()) > 1024 * 1024
    {
        return None;
    }
    if query.is_empty() {
        return Some(0);
    }
    // Cheap subsequence rejection before evaluating the matrix.
    let mut chars = target.chars();
    for q in query.chars() {
        let q = folded(q);
        if !chars.any(|c| folded(c) == q) {
            return None;
        }
    }
    row.clear();
    row.resize(target.len(), (0, 0));
    let mut left = 0;
    for (i, q) in query.chars().enumerate() {
        left = 0;
        let mut diag = (0_i32, 0_i32);
        let mut previous = None;
        let low_q = folded(q);
        for (j, c) in target.char_indices() {
            let old = row[j];
            row[j] = (left, 0);
            if low_q == folded(c)
                && (i == 0 || diag.0 > 0)
                && (!exact || i > 0 || prefix(query, &target[j..]))
            {
                let value = diag.0.saturating_add(char_score(q, c, previous, diag.1));
                if value >= left {
                    left = value;
                    row[j] = (left, diag.1 + 1);
                }
            }
            diag = old;
            previous = Some(c);
        }
    }
    (left > 0).then_some(left)
}

pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    score(query, text, false, &mut Vec::new())
}

fn prefix(query: &str, target: &str) -> bool {
    let mut chars = target.chars();
    query
        .chars()
        .all(|q| chars.next().map(folded) == Some(folded(q)))
}

struct Query<'a> {
    original: &'a str,
    prefer_name: bool,
    parts: Vec<(String, bool)>,
}

impl<'a> Query<'a> {
    fn new(original: &'a str) -> Self {
        let parts = original
            .split_whitespace()
            .filter_map(|s| {
                let exact = s.starts_with('"') && s.ends_with('"');
                let mut word = s.replace(['*', '…', '"'], "");
                if word.len() > 1 && word.ends_with('#') {
                    word.pop();
                }
                (!word.is_empty()).then_some((word, exact))
            })
            .collect();
        Self {
            original,
            prefer_name: !original.contains(['/', '\\']),
            parts,
        }
    }

    fn rank(&self, path: &str, row: &mut Row) -> Option<i32> {
        if path.len() == self.original.len() && prefix(self.original, path) {
            return Some(1 << 18);
        }
        let name = path.rsplit(['/', '\\']).next()?;
        let mut sum = 0i32;
        for (q, exact) in &self.parts {
            let bonus = if self.prefer_name
                && let Some(base) = score(q, name, *exact, row)
            {
                let boost = if prefix(q, name) {
                    let len = name.chars().count();
                    (1 << 17) + ((q.chars().count() * 100 + len / 2) / len) as i32
                } else {
                    1 << 16
                };
                base.saturating_add(boost)
            } else {
                score(q, path, *exact, row)?
            };
            sum = sum.saturating_add(bonus);
        }
        Some(sum)
    }
}

// Use argv and literal pathspecs throughout. A filename such as [ab].txt
// must never select a.txt or b.txt when the user stages one file.
fn git_base(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-pager", "--no-optional-locks", "--literal-pathspecs"]);
    cmd
}

fn git(root: &Path) -> Command {
    let mut cmd = git_base(root);
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "submodule.recurse=false",
    ]);
    cmd
}

// Keep both status on a very large worktree and a diff of a generated file
// from exhausting memory. Only read stdout up to the cap, then reap Git.
fn git_read(cmd: &mut Command, allow_differences: bool) -> Result<Vec<u8>, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Git: {e}"))?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("Missing Git output"))
        .and_then(|pipe| pipe.take(MAX_GIT_OUTPUT + 1).read_to_end(&mut bytes));
    if result.is_err() || bytes.len() as u64 > MAX_GIT_OUTPUT {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Cannot display Git output. The preview limit is 16 MiB.".into());
    }
    let status = child.wait().map_err(|e| format!("Git: {e}"))?;
    if status.success() || (allow_differences && status.code() == Some(1)) {
        Ok(bytes)
    } else {
        Err(format!("Git could not read this working tree ({status})."))
    }
}

fn checked(output: std::io::Result<Output>) -> Result<Vec<u8>, String> {
    let output = output.map_err(|e| format!("Git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn parse_git_status(root: &Path, prefix: &str, bytes: &[u8]) -> GitStatus {
    let mut status = GitStatus {
        root: root.to_owned(),
        top_level: prefix.is_empty(),
        available: true,
        ..Default::default()
    };
    let mut records = bytes.split(|&b| b == 0);
    if let Some(header) = records.next() {
        let branch = String::from_utf8_lossy(header);
        if let Some((_, tail)) = branch.split_once("...") {
            let (upstream, counts) = tail.split_once(" [").unwrap_or((tail, ""));
            status.upstream = Some(upstream.to_owned());
            for v in counts.trim_end_matches(']').split(", ") {
                if let Some(n) = v.strip_prefix("ahead ") {
                    status.ahead = n.parse().unwrap_or_default()
                }
                if let Some(n) = v.strip_prefix("behind ") {
                    status.behind = n.parse().unwrap_or_default()
                }
            }
        }
        status.branch = branch
            .trim_start_matches("## ")
            .trim_start_matches("No commits yet on ")
            .trim_start_matches("Initial commit on ")
            .split("...")
            .next()
            .unwrap_or_default()
            .into();
    }
    let path_for = |bytes: &[u8]| {
        // Avoid ever producing a lossy name for a staging operation.
        let name = std::str::from_utf8(bytes).ok()?.strip_prefix(prefix)?;
        if name.is_empty()
            || !Path::new(name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        Some(root.join(name))
    };
    while let Some(record) = records.next() {
        let &[x, y, b' ', ref name @ ..] = record else {
            continue;
        };
        let original = if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            records.next().and_then(path_for)
        } else {
            None
        };
        let Some(path) = path_for(name) else {
            continue;
        };
        // Split a tracked file with both staged and unstaged edits into
        // two entries. Conflicts and untracked files are single entries.
        if x == b'?' || x == b'U' || y == b'U' || matches!((x, y), (b'A', b'A') | (b'D', b'D')) {
            status.changes.push(Change {
                path,
                status: if x == b'?' { '?' } else { 'U' },
                staged: false,
                renamed_from: None,
            });
            continue;
        }
        for (code, staged) in [(x, true), (y, false)] {
            if code != b' ' && code != b'!' {
                status.changes.push(Change {
                    path: path.clone(),
                    status: code as char,
                    staged,
                    renamed_from: if code == b'R' { original.clone() } else { None },
                });
            }
        }
    }
    status.changes.sort_by_key(|e| !e.staged);
    // Lookups run for every visible file and editor tab. Build this once
    // on the Git worker, preferring the working tree over the index.
    for c in &status.changes {
        status.decorations.insert(c.path.clone(), c.status);
        if let Some(parent) = c.path.parent() {
            for folder in parent
                .ancestors()
                .take_while(|d| *d != root && d.starts_with(root))
            {
                if let Some(old) = status.decorations.get(folder)
                    && *old == c.status
                {
                    break;
                }
                status
                    .decorations
                    .entry(folder.to_owned())
                    .and_modify(|old| {
                        if *old != 'U' {
                            *old = if c.status == 'U' { 'U' } else { 'M' };
                        }
                    })
                    .or_insert(c.status);
            }
        }
    }
    status
}

fn git_status(root: &Path) -> Result<GitStatus, String> {
    let prefix = match git(root).args(["rev-parse", "--show-prefix"]).output() {
        Ok(output) if output.status.success() => output.stdout,
        _ => return Ok(GitStatus::default()), // Git absent or plain folder
    };
    let prefix = String::from_utf8(prefix).map_err(|e| e.to_string())?;
    let bytes = git_read(
        git(root).args([
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--",
            ".",
        ]),
        false,
    )?;
    if bytes.iter().filter(|&&b| b == 0).count() > 50_001 {
        return Err("Over 50,000 Git status records. Open a smaller folder.".into());
    }
    Ok(parse_git_status(
        root,
        prefix.trim_end_matches(['\r', '\n']),
        &bytes,
    ))
}

impl Project {
    fn validate_git_path(&self, path: &Path) -> Result<(), String> {
        if self.allow_git && self.has_folder && self.root_for(path).is_some() {
            Ok(())
        } else {
            Err("Select a file within a trusted workspace folder.".into())
        }
    }

    fn change(&self, path: &Path, staged: bool) -> Result<&Change, String> {
        self.validate_git_path(path)?;
        let change = self
            .repository_for(path)
            .ok_or("Select a file in a Git repository.")?
            .changes
            .iter()
            .find(|c| c.path == path && c.staged == staged)
            .ok_or("Git change no longer available. Refresh source control.")?;
        if let Some(old) = &change.renamed_from {
            self.validate_git_path(old)?;
        }
        Ok(change)
    }

    pub fn blame_line(&mut self, path: &Path, line: usize) {
        self.request_history(path, Some(line));
    }

    pub fn history_for(&mut self, path: &Path) {
        self.request_history(path, None);
    }

    fn request_history(&mut self, path: &Path, line: Option<usize>) {
        if !self.allow_git || !self.has_folder {
            return;
        }

        self.blame = None;
        self.history.clear();
        if let Err(message) = self.validate_git_path(path) {
            self.history_job = None;
            self.history_busy = false;
            self.error = Some(message);
            return;
        }
        self.error = None;
        self.history_busy = true;
        let Some(root) = self.root_for(path).map(Path::to_owned) else {
            self.history_busy = false;
            return;
        };
        let path = path.to_owned();
        self.history_job = Some(Job::run(move |sender, stop| {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let _ = sender.send(read_history(&root, &path, line));
        }));
    }

    pub fn revision(&self, path: &Path, short_hash: &str) -> Result<String, String> {
        if !self.allow_git || !self.has_folder {
            return Err("Trust a project folder to use Git".into());
        }

        self.validate_git_path(path)?;
        if !(4..=64).contains(&short_hash.len())
            || !short_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Invalid commit identifier".into());
        }
        let root = self
            .root_for(path)
            .ok_or("Select a file in this workspace.")?;
        let name = relative_file(root, path)?;
        let spec = format!("{short_hash}:./{name}");
        let data = git_read(git(root).args(["cat-file", "blob", &spec]), false)?;
        if data.contains(&0) {
            return Err("Cannot display a binary revision".into());
        }
        String::from_utf8(data).map_err(|_| "Revision is not UTF-8".to_owned())
    }

    #[cfg(test)]
    pub fn diff(&self, path: &Path, staged: bool) -> Result<String, String> {
        let change = self.change(path, staged)?;
        let root = self.repository_for(path).ok_or("Select a repository.")?;
        git_service::change_patch(&root.root, change)
    }
}

fn relative_file(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "Choose a file in this workspace")?;
    let mut parts = Vec::new();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err("Invalid Git path".into());
        };
        parts.push(name.to_str().ok_or("Git path is not UTF-8")?);
    }
    if parts.is_empty() {
        return Err("Choose a file".into());
    }
    Ok(parts.join("/"))
}

fn read_history(root: &Path, path: &Path, line: Option<usize>) -> Result<HistoryResult, String> {
    let file = relative_file(root, path)?;
    let mut cmd = git(root);
    if let Some(line) = line {
        let n = line.checked_add(1).ok_or("Invalid line number")?;
        cmd.args([
            "blame",
            "--line-porcelain",
            "--no-ext-diff",
            "--no-textconv",
            "-L",
            &format!("{n},{n}"),
            "--",
            &file,
        ]);
        let output = git_read(&mut cmd, false)?;
        let data = String::from_utf8_lossy(&output);
        let hash = data
            .split_whitespace()
            .next()
            .and_then(|s| s.get(..8))
            .ok_or("No commit for this line")?;
        let author = data
            .lines()
            .find_map(|s| s.strip_prefix("author "))
            .unwrap_or("Unknown");
        let summary = data
            .lines()
            .find_map(|s| s.strip_prefix("summary "))
            .unwrap_or("");
        return Ok(HistoryResult::Blame(format!(
            "{hash}  {author} · {summary}"
        )));
    }
    cmd.args([
        "log",
        "--no-ext-diff",
        "--no-textconv",
        "--no-show-signature",
        "--no-color",
        "-n",
        "50",
        "--format=%h%x00%an%x00%s",
        "--",
        &file,
    ]);
    let output = git_read(&mut cmd, false)?;
    let commits = String::from_utf8_lossy(&output)
        .lines()
        .filter_map(|line| {
            let (hash, rest) = line.split_once('\0')?;
            let (author, subject) = rest.split_once('\0')?;
            Some((hash.to_owned(), format!("{subject} · {author}")))
        })
        .collect();
    Ok(HistoryResult::Commits(commits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn wait(p: &mut Project) {
        let started = Instant::now();
        while p.indexing || p.git_busy || p.searching || p.history_busy {
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "project job timed out"
            );
            p.poll();
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn multi_root_explorer_search_quick_open_and_folder_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let web = tmp.path().join("web");
        let api = tmp.path().join("api");
        for root in [&web, &api] {
            fs::create_dir_all(root.join("src")).unwrap();
            fs::write(root.join(".gitignore"), "*.bak\n").unwrap();
            fs::write(root.join("src/shared.ts"), "needle").unwrap();
            fs::write(root.join("src/tmp.bak"), "needle").unwrap();
        }
        let file = tmp.path().join("pair.code-workspace");
        fs::write(
            &file,
            r#"{"folders":[{"path":"web"},{"path":"api","name":"Server"}]}"#,
        )
        .unwrap();
        let mut p = Project::from_workspace(Workspace::open(&file).unwrap(), false);
        p.search("needle", false, false, false);
        wait(&mut p);
        assert!(p.error.is_none());
        assert_eq!(p.root, web);
        assert_eq!(p.folders().len(), 2);
        let web_file = web.join("src/shared.ts");
        let api_file = api.join("src/shared.ts");
        assert_eq!(p.hits.len(), 2);
        assert_eq!(p.hits[0].path, web_file);
        assert_eq!(p.hits[1].path, api_file);
        assert!(p.contains(&api_file));
        assert_eq!(p.root_for(&api_file), Some(api.as_path()));
        assert_eq!(
            p.relative_path(&api_file),
            Path::new("Server/src/shared.ts")
        );
        assert_eq!(
            p.resolve(Path::new("Server/src/shared.ts")),
            Some(api_file.clone())
        );
        assert_eq!(
            p.pick("Server/src/shared.ts", 4),
            std::slice::from_ref(&api_file)
        );
        assert_eq!(p.children(&web.join("src")).len(), 1);
        assert_eq!(p.children(&api.join("src"))[0].path, api_file);
        assert!(p.children(tmp.path()).is_empty());
        assert!(!p.allow_git && !p.git_busy);
        // Restricted roots cannot start Git. Once trusted, both folders
        // are valid, but history must still reject paths outside the workspace.
        p.history_for(&api_file);
        assert!(!p.history_busy && p.history_job.is_none());
        p.allow_git = true;
        assert!(p.validate_git_path(&api_file).is_ok());
        let outside = tmp.path().join("shared.ts");
        p.history_for(&outside);
        assert!(!p.history_busy && p.history_job.is_none());
        assert!(
            p.error
                .as_deref()
                .is_some_and(|s| s.contains("trusted workspace folder"))
        );
        assert!(p.revision(&outside, "aa1234").is_err());
        let mut workspace = p.workspace.clone();
        workspace.remove_folder(0).unwrap();
        p = Project::from_workspace(workspace, false);
        p.search("needle", false, true, true);
        wait(&mut p);
        assert!(!p.contains(&web_file) && p.children(&web).is_empty());
        assert_eq!(p.root, api);
        assert_eq!(p.relative_path(&api_file), Path::new("src/shared.ts"));
        assert_eq!(p.hits.len(), 1);
        assert_eq!(p.hits[0].path, api_file);
        let mut workspace = p.workspace.clone();
        workspace.remove_folder(0).unwrap();
        p = Project::from_workspace(workspace, true);
        p.search("needle", false, false, false);
        assert!(!p.has_folder && !p.allow_git && !p.searching && !p.indexing);
        assert!(p.hits.is_empty() && p.files.is_empty() && p.children(&api).is_empty());
    }

    #[test]
    fn explicitly_nested_roots_have_independent_ignores_and_no_duplicate_hits() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path();
        fs::write(parent.join(".gitignore"), "private/\n*.txt\n").unwrap();
        let mut ws = Workspace::single(parent.to_owned(), true);
        let mut expected = Vec::new();
        for name in ["shared", "private"] {
            let child = parent.join(name);
            fs::create_dir(&child).unwrap();
            fs::write(child.join("readme.txt"), "find").unwrap();
            fs::write(child.join("index.ts"), "find").unwrap();
            expected.push(child.join("index.ts"));
            expected.push(child.join("readme.txt"));
            ws.add_folder(child).unwrap();
        }
        let mut p = Project::from_workspace(ws, false);
        p.search("find", false, true, false);
        wait(&mut p);
        assert_eq!(
            p.hits.iter().map(|h| &h.path).collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
        for path in expected {
            let folder = path.parent().unwrap();
            assert_eq!(p.root_for(&path), Some(folder));
            assert_eq!(p.children(folder).len(), 2);
        }
    }

    #[test]
    fn ignore_files_are_local_and_nested_rules_do_not_leak_to_siblings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::create_dir(root.join("a")).unwrap();
        fs::create_dir(root.join("b")).unwrap();
        fs::write(tmp.path().join(".gitignore"), "*.rs\n").unwrap();
        fs::write(root.join(".git/info/exclude"), "*.tmp\n").unwrap();
        fs::write(root.join(".gitignore"), "*.txt\n").unwrap();
        fs::write(root.join("a/.gitignore"), "!keep.txt\n*.rs\n").unwrap();
        fs::write(root.join("b/.ignore"), "*.log\n").unwrap();
        for folder in ["a", "b"] {
            for file in ["temp.tmp", "keep.txt", "debug.log", "lib.rs"] {
                fs::write(root.join(folder).join(file), "target").unwrap();
            }
        }
        let mut p = Project::open(root.clone(), true, false);
        p.search("target", false, false, false);
        wait(&mut p);
        assert_eq!(p.hits.len(), 3);
        assert_eq!(p.hits[0].path, root.join("a/debug.log"));
        assert_eq!(p.hits[1].path, root.join("a/keep.txt"));
        assert_eq!(p.hits[2].path, root.join("b/lib.rs"));
        assert_eq!(p.children(&root.join("a")).len(), 3);
        assert_eq!(p.children(&root.join("b")).len(), 2);
    }

    #[test]
    fn search_rechecks_containment_after_a_directory_becomes_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let source = root.join("src");
        let external = tmp.path().join("other");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(&external).unwrap();
        fs::write(source.join("test.rs"), "original").unwrap();
        fs::write(external.join("test.rs"), "outside").unwrap();
        let mut p = Project::open(root.clone(), true, false);
        wait(&mut p);
        assert_eq!(p.files.len(), 1);
        fs::rename(&source, root.join("moved")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, &source).unwrap();
        #[cfg(windows)]
        if let Err(e) = std::os::windows::fs::symlink_dir(&external, &source) {
            // Developer Mode or the create-symbolic-link privilege is required.
            if e.raw_os_error() == Some(1314) {
                return;
            }
            panic!("Could not create fixture directory link: {e}");
        }
        assert!(!p.contains(&source.join("test.rs")));
        assert!(!p.contains(&source.join("new.txt")));
        assert!(p.children(&source).is_empty());
        assert!(p.resolve(Path::new("src/test.rs")).is_none());
        p.search("outside", false, false, false);
        wait(&mut p);
        assert!(p.hits.is_empty());
        p.refresh();
        wait(&mut p);
        assert_eq!(&*p.files, &[root.join("moved/test.rs")]);
    }

    // VS Code fuzzyScorer.test.ts, including its equivalent separator
    // and Unicode lowercase-expansion regression cases.
    #[test]
    fn fuzzy_scorer_upstream_examples() {
        assert_eq!(
            fuzzy_score(&"x".repeat(100_000), &"x".repeat(100_000)),
            None
        );
        assert_eq!(fuzzy_score("a/b", r"a\b"), Some(36));
        assert_eq!(fuzzy_score(r"a\b", "a/b"), Some(36));
        assert_eq!(fuzzy_score("İ", "i"), Some(9));
        assert_eq!(fuzzy_score("ac", "abc"), Some(12));
        let order = [
            "HelLo-World",
            "hello-world",
            "HW",
            "hw",
            "H",
            "h",
            "W",
            "Ld",
            "ld",
            "w",
            "L",
            "l",
            "4",
        ];
        let scores = order.map(|query| fuzzy_score(query, "HelLo-World"));
        assert!(
            scores.windows(2).all(|pair| pair[0] >= pair[1]),
            "{scores:?}"
        );
        assert_eq!(fuzzy_score("4", "HelLo-World"), None);
        assert_eq!(fuzzy_score("⚡β", "⚡xΒ"), Some(11));
    }

    #[test]
    fn quick_open_ranking_and_query_pieces() {
        let rank = |q, item| Query::new(q).rank(item, &mut Vec::new());
        assert!(rank("window", "src/window.ts") > rank("window", "src/windowActions.ts"));
        assert!(rank("win", "src/window.ts") > rank("win", "src/someWindow.ts"));
        assert!(rank("win", "src/someWindow.ts") > rank("win", "window/actions.ts"));
        assert!(
            rank("src/window.ts", r"src\window.ts")
                > rank("src/window.ts", "src/windows/window.ts")
        );
        assert!(rank("w*.ts# src", "src/window.ts").is_some());
        assert!(rank("w.ts test", "src/window.ts").is_none());
        assert!(rank("\"w.ts\"", "src/wind.ts").is_none());
        assert!(rank("\"w.ts\"", "src/window.ts").is_some());
    }

    #[test]
    fn indexed_search_and_explorer_respect_ignores() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join(".gitignore"), "*.bak\n").unwrap();
        fs::write(root.join("src/old.bak"), "find").unwrap();
        fs::write(root.join("binary"), b"\0find").unwrap();
        fs::write(
            root.join("src/window.rs"),
            "\u{feff}find\r\n💥 FIND finder find\r\n",
        )
        .unwrap();
        let mut p = Project::open(root.to_path_buf(), true, false);
        // This starts while indexing and is superseded by a new query.
        p.search("old", false, false, false);
        p.search(r"fi.d", true, false, true);
        wait(&mut p);
        assert_eq!(p.files.len(), 3);
        assert!(p.pick(&"x".repeat(50_000), usize::MAX).is_empty());
        assert!(p.pick("win", 0).is_empty());
        assert_eq!(p.pick("win", usize::MAX).len(), 1);
        assert!(p.children(root).first().unwrap().is_dir);
        assert_eq!(p.children(&root.join("src")).len(), 1);
        assert_eq!(p.pick("win", 1), [root.join("src/window.rs")]);
        assert!(p.pick("old", 1).is_empty());
        let positions: Vec<_> = p
            .hits
            .iter()
            .map(|h| (h.line, h.column, h.end_column))
            .collect();
        assert_eq!(positions, [(0, 0, 4), (1, 2, 6), (1, 14, 18)]);
        p.search("find", false, true, true);
        wait(&mut p);
        assert_eq!(p.hits.len(), 2);
        p.search(".", true, false, false);
        p.cancel_search();
        p.poll();
        assert!(!p.searching && p.hits.is_empty());
        p.search("(", true, false, false);
        assert!(p.error.is_some() && !p.searching);
        fs::write(root.join("src/win2.rs"), "hi").unwrap();
        p.refresh();
        wait(&mut p);
        assert_eq!(p.children(&root.join("src")).len(), 2);
        assert_eq!(p.pick("win", 2).len(), 2);
    }

    #[test]
    fn search_limit_and_replacement() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("many.txt"), "a".repeat(12_000)).unwrap();
        let mut p = Project::open(dir.path().to_owned(), true, false);
        p.search("a", false, true, false);
        wait(&mut p);
        assert!(p.truncated);
        assert_eq!(p.hits.len(), 10_000);
        p.search("a", false, true, false);
        p.search("b", false, true, false);
        wait(&mut p);
        assert!(p.hits.is_empty() && !p.truncated);
    }

    #[test]
    fn git_status_split_edits_renames_and_subdirectories() {
        let root = Path::new("workspace");
        let records = b"## feat...origin/feat [ahead 1]\0MM src/foo.rs\0R  src/new.rs\0src/old.rs\0?? src/A B.txt\0UU src/conflict.rs\0 M other.rs\0";
        let status = parse_git_status(root, "src/", records);
        assert_eq!(status.branch, "feat");
        assert_eq!(status.changes.len(), 5);
        assert!(status.changes[0].staged && status.changes[1].staged);
        assert_eq!(status.changes[1].renamed_from, Some(root.join("old.rs")));
        assert_eq!(status.changes[2].path, root.join("foo.rs"));
        assert!(!status.changes[2].staged);
        assert_eq!(status.changes[3].path, root.join("A B.txt"));
        assert_eq!(status.changes[4].status, 'U');
    }

    #[test]
    fn file_history_and_blame_in_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if git(root).arg("--version").output().is_err() {
            return;
        }
        checked(git(root).arg("init").output()).unwrap();
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        let file = src.join("my [file].rs");
        fs::write(&file, "one\ntwo\n").unwrap();
        checked(git(root).args(["add", "--", "."]).output()).unwrap();
        checked(
            git(root)
                .args([
                    "-c",
                    "user.name=Test Writer",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "--no-gpg-sign",
                    "-m",
                    "Initial version",
                ])
                .output(),
        )
        .unwrap();
        let mut p = Project::new(src);
        p.blame_line(&file, 1);
        wait(&mut p);
        assert!(
            p.blame
                .as_deref()
                .is_some_and(|s| s.contains("Test Writer · Initial version")),
            "{:?}",
            p.error
        );
        p.history_for(&file);
        assert!(p.blame.is_none() && p.history_busy);
        wait(&mut p);
        assert_eq!(p.history.len(), 1);
        assert_eq!(p.history[0].1, "Initial version · Test Writer");
        fs::write(&file, "changed").unwrap();
        assert_eq!(
            p.revision(&file, &p.history[0].0)
                .unwrap()
                .replace("\r\n", "\n"),
            "one\ntwo\n"
        );
        assert!(p.revision(&file, "--help").is_err());
        assert!(p.revision(&p.root.join("../x"), "1234567").is_err());
    }

    #[test]
    fn git_round_trip_literal_path_and_unborn_head() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if git(root).arg("--version").output().is_err() {
            return;
        }
        checked(git(root).args(["init", "--initial-branch=main"]).output()).unwrap();
        // The repository asks Git to invoke external tools. A raw diff
        // must still succeed even if those tools are unavailable.
        fs::write(root.join(".gitattributes"), "*.txt diff=project-tool\n").unwrap();
        for key in [
            "core.fsmonitor",
            "diff.external",
            "diff.project-tool.textconv",
            "diff.project-tool.command",
        ] {
            checked(
                git(root)
                    .args(["config", "--local", key, "oxide-missing-project-tool"])
                    .output(),
            )
            .unwrap();
        }
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        let file = src.join("[ab].txt");
        fs::write(&file, "first line\n").unwrap();
        fs::write(src.join("a.txt"), "sibling\n").unwrap();
        let mut p = Project::new(src);
        wait(&mut p);
        assert!(p.git.available);
        assert_eq!(p.git.branch, "main");
        assert_eq!(p.git.changes.len(), 2);
        assert!(p.diff(&file, false).unwrap().contains("+first line"));
        p.stage(&file, true);
        wait(&mut p);
        assert_eq!(p.error, None);
        assert!(p.git.changes[0].staged && !p.git.changes[1].staged);
        assert!(p.diff(&file, true).unwrap().contains("+first line"));
        fs::write(&file, "modified\n").unwrap();
        p.refresh_git();
        wait(&mut p);
        assert!(p.diff(&file, false).unwrap().contains("+modified"));
        p.stage(&file, false);
        wait(&mut p);
        assert_eq!(p.error, None);
        assert!(p.git.changes.iter().all(|c| !c.staged));
        assert_eq!(fs::read_to_string(&file).unwrap(), "modified\n");
    }
}
