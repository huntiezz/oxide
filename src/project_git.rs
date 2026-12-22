//! Git service. I/O and index writes run outside the frame loop. Each
//! operation is pinned to one trusted workspace root and one reviewed state.
use super::*;
use std::io::Write;

#[derive(Clone, Debug)]
pub(crate) struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub author: String,
    pub time: u64,
    pub refs: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    pub commits: Vec<Commit>,
    pub branches: Vec<String>,
    pub head: Option<String>,
    pub all_branches: bool,
    pub error: Option<String>,
    index: Option<Arc<Vec<u8>>>,
}

#[derive(Debug)]
pub(crate) enum Receipt {
    Commit(PathBuf, String),
    Init(PathBuf),
    Switch(String),
}

pub(super) struct Update {
    pub(super) primary: GitStatus,
    pub(super) others: Vec<GitStatus>,
    pub(super) receipt: Option<Receipt>,
    pub(super) error: Option<String>,
}

const LIMIT: usize = 256;

fn valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn log(root: &Path, all_branches: bool) -> Result<Vec<Commit>, String> {
    let mut cmd = git(root);
    cmd.args([
        "log",
        "-z",
        "--no-color",
        "--no-notes",
        "--date-order",
        "--decorate=short",
        "--no-show-signature",
        "--format=%H%x00%P%x00%s%x00%an%x00%at%x00%D",
    ]);
    cmd.arg(format!("--max-count={LIMIT}"));
    if all_branches {
        cmd.arg("--all");
    }
    cmd.arg("--");
    let bytes = git_read(&mut cmd, false)?;
    let fields: Vec<_> = bytes.split(|&b| b == 0).collect();
    let mut commits = Vec::new();
    for [id, parents, subject, author, time, refs] in fields.as_chunks::<6>().0 {
        let text = |b: &[u8]| {
            String::from_utf8_lossy(b)
                .chars()
                .filter(|c| !c.is_control())
                .take(1024)
                .collect::<String>()
        };
        let id = text(id);
        if !valid_oid(&id) {
            return Err("Invalid commit identifier in Git output".into());
        }
        commits.push(Commit {
            id,
            parents: text(parents)
                .split_whitespace()
                .filter(|v| valid_oid(v))
                .map(str::to_owned)
                .collect(),
            subject: text(subject),
            author: text(author),
            time: text(time).parse().unwrap_or_default(),
            refs: text(refs)
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_start_matches("HEAD -> ").to_owned())
                .collect(),
        });
    }
    Ok(commits)
}

fn index_delta(root: &Path) -> Result<Vec<u8>, String> {
    // Captures the full staged path set, modes and object ids. Reject commits
    // if anything was added, removed or restaged after the last refresh.
    git_read(
        git(root).args([
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--ignore-submodules=none",
            "--no-ext-diff",
            "--no-textconv",
            "-z",
            "--",
        ]),
        false,
    )
}
/// A commit may include index entries omitted by the display parser (for
/// example a non-UTF-8 path or a submodule). Require a literal one-to-one
/// match before exposing the index snapshot to the commit command.
fn reviewed_index(status: &GitStatus, bytes: &[u8]) -> Result<(), String> {
    let hidden = "The index contains changes that cannot be displayed. Review the staged files in Git before committing.";
    let mut visible = HashSet::new();
    for change in status.changes.iter().filter(|c| c.staged) {
        for p in std::iter::once(&change.path).chain(change.renamed_from.iter()) {
            visible.insert(relative_file(&status.root, p)?);
        }
    }
    if bytes.is_empty() || !bytes.ends_with(&[0]) {
        return Err(hidden.into());
    }
    let mut fields = bytes[..bytes.len() - 1].split(|b| *b == 0);
    while let Some(header) = fields.next() {
        let path = fields
            .next()
            .and_then(|b| std::str::from_utf8(b).ok())
            .ok_or(hidden)?;
        if !header.starts_with(b":") || !visible.remove(path) {
            return Err(hidden.into());
        }
    }
    if visible.is_empty() {
        Ok(())
    } else {
        Err(hidden.into())
    }
}

fn head(root: &Path) -> Option<String> {
    let out = git_read(git(root).args(["rev-parse", "--verify", "HEAD"]), false).ok()?;
    let id = String::from_utf8(out).ok()?.trim().to_owned();
    valid_oid(&id).then_some(id)
}
fn graph(status: &GitStatus, all_branches: bool) -> Graph {
    let root = &status.root;
    let mut g = Graph {
        head: head(root),
        all_branches,
        ..Default::default()
    };
    if g.head.is_some() || all_branches {
        match log(root, all_branches) {
            Ok(ls) => g.commits = ls,
            Err(e) => g.error = Some(e),
        }
    }
    if let Ok(bytes) = git_read(
        git(root).args([
            "for-each-ref",
            "--format=%(refname:strip=2)",
            "--sort=-committerdate",
            "--count=2048",
            "refs/heads",
        ]),
        false,
    ) {
        g.branches = bytes
            .split(|&b| b == b'\n')
            .filter_map(|line| std::str::from_utf8(line).ok())
            .map(|s| s.trim_end_matches('\r'))
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .map(str::to_owned)
            .collect();
    }
    if status.top_level && status.changes.iter().any(|c| c.staged) {
        match index_delta(root).and_then(|index| {
            reviewed_index(status, &index)?;
            Ok(index)
        }) {
            Ok(index) => g.index = Some(Arc::new(index)),
            Err(reason) => g.error = Some(reason),
        }
    }
    g
}

#[derive(Debug)]
enum Work {
    Refresh,
    Stage(Vec<Change>, bool),
    Commit {
        body: String,
        branch: String,
        at: Option<String>,
        index: Arc<Vec<u8>>,
    },
    Init,
    Switch {
        branch: String,
        create: bool,
        at: Option<String>,
        from: String,
    },
}

fn repository(folder: &Folder) -> Result<GitStatus, String> {
    if !folder.available() {
        return Err("The workspace folder has moved. Reopen it before using Git.".into());
    }
    git_status(&folder.path)
}
fn root_only(status: &GitStatus) -> Result<(), String> {
    if !status.available || !status.top_level {
        Err("Open the top-level repository folder to use this action.".into())
    } else {
        Ok(())
    }
}

/// Unlike background reads, explicit commits and checkouts must respect the
/// repository's own hooks. Never silently commit with hooks disabled.
fn explicit(root: &Path) -> Command {
    let mut cmd = git_base(root);
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "submodule.recurse=false",
    ]);
    cmd
}

fn stage_batch(folder: &Folder, changes: Vec<Change>, staged: bool) -> Result<(), String> {
    let root = &folder.path;
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for c in &changes {
        for path in std::iter::once(&c.path).chain(c.renamed_from.iter()) {
            if !folder.contains(path) {
                return Err("A Git path is outside the trusted workspace.".into());
            }
            if path.is_dir() {
                return Err(
                    "A Git path is now a directory. Refresh before updating the index.".into(),
                );
            }
            let rel = relative_file(root, path)?;
            if seen.insert(rel.clone()) {
                paths.push(rel)
            }
        }
    }
    if paths.is_empty() {
        return Err("There are no changes to stage.".into());
    }
    let mut cmd = git(root);
    cmd.args(if staged {
        &["add"][..]
    } else {
        &["reset", "-q"][..]
    });
    // One literal name per NUL record works for newlines, leading dashes,
    // shell metacharacters and large changesets over the argv size limit.
    cmd.args(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    let mut data = paths.join("\0").into_bytes();
    data.push(0);
    run_input(&mut cmd, data)
}

fn run_input(cmd: &mut Command, bytes: Vec<u8>) -> Result<(), String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Git: {e}"))?;
    let stdin = child.stdin.take();
    let writer = std::thread::spawn(move || stdin.unwrap().write_all(&bytes));
    let mut err = Vec::new();
    let mut pipe = child.stderr.take().unwrap();
    let _ = pipe.by_ref().take(16384).read_to_end(&mut err);
    let _ = std::io::copy(&mut pipe, &mut std::io::sink());
    let status = child.wait().map_err(|e| format!("Git: {e}"))?;
    let wrote = writer.join().is_ok_and(|r| r.is_ok());
    if !status.success() {
        let msg = String::from_utf8_lossy(&err);
        return Err(if msg.trim().is_empty() {
            format!("Git failed ({status})")
        } else {
            msg.trim().chars().take(1200).collect()
        });
    }
    if !wrote {
        return Err("Git did not accept the complete input. Refresh to check the result.".into());
    }
    Ok(())
}

fn apply(folder: &Folder, job: Work) -> Result<Option<Receipt>, String> {
    let root = &folder.path;
    if !folder.available() {
        return Err("Reopen the workspace before using Git.".into());
    }
    match job {
        Work::Refresh => Ok(None),
        Work::Stage(changes, staged) => {
            stage_batch(folder, changes, staged)?;
            Ok(None)
        }
        Work::Init => {
            if repository(folder)?.available
                || root.join(".git").try_exists().map_err(|e| e.to_string())?
            {
                return Err(
                    "This folder is already in a repository or has an existing .git entry.".into(),
                );
            }
            checked(git(root).arg("init").stdin(Stdio::null()).output())?;
            Ok(Some(Receipt::Init(root.clone())))
        }
        Work::Commit {
            body,
            branch,
            at,
            index,
        } => {
            let now = repository(folder)?;
            root_only(&now)?;
            if now.branch != branch
                || head(root) != at
                || index.is_empty()
                || index_delta(root)? != *index
            {
                return Err("The branch or staged content changed. Review the refreshed changes before committing.".into());
            }
            reviewed_index(&now, &index)?;
            if now.changes.iter().any(|c| c.status == 'U') {
                return Err("Resolve conflicts before committing.".into());
            }
            if body.trim().is_empty() || body.len() > 1_048_576 || body.contains('\0') {
                return Err("Enter a nonempty commit message up to 1 MiB.".into());
            }
            run_input(
                explicit(root).args(["commit", "--file=-", "--cleanup=whitespace"]),
                body.as_bytes().to_vec(),
            )?;
            Ok(Some(Receipt::Commit(root.clone(), body)))
        }
        Work::Switch {
            branch,
            create,
            at,
            from,
        } => {
            let now = repository(folder)?;
            root_only(&now)?;
            if now.branch != from || head(root) != at || !now.changes.is_empty() {
                return Err("The active branch changed or contains uncommitted changes. Refresh before switching.".into());
            }
            if branch.starts_with('-')
                || branch.is_empty()
                || branch.len() > 1024
                || branch.contains(['\0', '\n', '\r'])
                || branch.contains("@{")
                || !git(root)
                    .args(["check-ref-format", "--branch", &branch])
                    .output()
                    .is_ok_and(|o| o.status.success())
            {
                return Err("Enter a valid local branch name.".into());
            }
            let mut cmd = explicit(root);
            cmd.args(["switch", "--no-guess"]);
            if create {
                cmd.arg("-c");
            }
            cmd.arg(&branch);
            run_input(&mut cmd, Vec::new())?;
            Ok(Some(Receipt::Switch(branch)))
        }
    }
}

impl Project {
    pub(crate) fn repositories(&self) -> impl Iterator<Item = &GitStatus> {
        std::iter::once(&self.git)
            .chain(&self.more_git)
            .filter(|s| s.available)
    }
    pub(crate) fn repository_for(&self, path: &Path) -> Option<&GitStatus> {
        self.repositories()
            .filter(|s| path.starts_with(&s.root))
            .max_by_key(|s| s.root.as_os_str().len())
    }
    pub(crate) fn git_decoration(&self, path: &Path) -> Option<char> {
        if !self.allow_git {
            return None;
        }
        self.repository_for(path)?.decorations.get(path).copied()
    }
    pub(crate) fn git_count(&self) -> usize {
        self.repositories().map(|s| s.changes.len()).sum()
    }
    pub(crate) fn show_graph(&mut self, all: bool) {
        if self.graph_filter != Some(all) {
            self.graph_filter = Some(all);
            self.refresh_git();
        }
    }

    fn git_work(&mut self, root: Option<&Path>, job: Work) -> Result<(), String> {
        if !self.allow_git || !self.has_folder {
            return Err("Trust this workspace before using Git.".into());
        }
        if self.git_busy {
            if matches!(job, Work::Refresh) {
                self.pending_git = true;
                return Ok(());
            }
            return Err("Wait for Git to finish before making another change.".into());
        }
        let folders = self.folders().to_vec();
        let target = if let Some(root) = root {
            Some(
                folders
                    .iter()
                    .position(|f| f.path == root)
                    .ok_or("Select a trusted workspace folder.")?,
            )
        } else {
            None
        };
        let all = self.graph_filter;
        self.git_busy = true;
        self.git_job = Some(Job::run(move |sender, stop| {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let mut update = Update {
                primary: GitStatus::default(),
                others: Vec::new(),
                receipt: None,
                error: None,
            };
            if let Some(ix) = target {
                match apply(&folders[ix], job) {
                    Ok(r) => update.receipt = r,
                    Err(e) => update.error = Some(e),
                }
            }
            for (ix, folder) in folders.iter().enumerate() {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                if !folder.available() {
                    continue;
                }
                let mut status = match repository(folder) {
                    Ok(status) => status,
                    Err(e) => {
                        update.error.get_or_insert(e);
                        continue;
                    }
                };
                if !status.available {
                    continue;
                }
                if let Some(filter) = all {
                    status.graph = graph(&status, filter);
                }
                if ix == 0 {
                    update.primary = status;
                } else {
                    update.others.push(status);
                }
            }
            let _ = sender.send(update);
        }));
        Ok(())
    }

    pub fn refresh_git(&mut self) {
        if self.allow_git && self.has_folder {
            let _ = self.git_work(None, Work::Refresh);
        }
    }

    pub(crate) fn init_repository(&mut self, root: &Path) -> Result<(), String> {
        self.git_work(Some(root), Work::Init)
    }

    pub(crate) fn commit_staged(&mut self, root: &Path, body: String) -> Result<(), String> {
        let status = self.exact_status(root)?;
        root_only(status)?;
        let index = status
            .graph
            .index
            .clone()
            .filter(|b| !b.is_empty())
            .ok_or("Review and stage at least one change first.")?;
        let job = Work::Commit {
            body,
            branch: status.branch.clone(),
            at: status.graph.head.clone(),
            index,
        };
        self.git_work(Some(root), job)
    }

    pub(crate) fn switch_branch(
        &mut self,
        root: &Path,
        branch: String,
        create: bool,
    ) -> Result<(), String> {
        let status = self.exact_status(root)?;
        root_only(status)?;
        if !create && !status.graph.branches.contains(&branch) {
            return Err("Choose an existing local branch.".into());
        }
        let job = Work::Switch {
            branch,
            create,
            at: status.graph.head.clone(),
            from: status.branch.clone(),
        };
        self.git_work(Some(root), job)
    }

    fn exact_status(&self, root: &Path) -> Result<&GitStatus, String> {
        self.repositories()
            .find(|r| r.root == root)
            .ok_or_else(|| "Refresh source control and select a repository.".into())
    }

    pub(crate) fn stage_all(&mut self, root: &Path, stage: bool) -> Result<(), String> {
        let status = self.exact_status(root)?;
        let changes = status
            .changes
            .iter()
            .filter(|c| c.staged != stage)
            .cloned()
            .collect::<Vec<_>>();
        if changes.iter().any(|c| c.status == 'U') {
            return Err("Review and stage each conflict separately.".into());
        }
        self.git_work(Some(root), Work::Stage(changes, stage))
    }

    pub fn stage(&mut self, path: &Path, stage: bool) {
        let mut run = || -> Result<(), String> {
            let c = self.change(path, !stage)?.clone();
            let root = self
                .root_for(path)
                .ok_or("Select a file in a trusted workspace folder.")?
                .to_owned();
            self.git_work(Some(&root), Work::Stage(vec![c], stage))
        };
        if let Err(e) = run() {
            self.error = Some(e)
        }
    }
}

pub(crate) struct Preview {
    folder: Folder,
    item: Target,
}
enum Target {
    Revision(String),
    Change(Change, bool),
}
pub(crate) enum Content {
    Patch(String, String),
    Pair {
        path: PathBuf,
        old: String,
        new: String,
        staged: bool,
    },
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.contains(&0) {
        return Err("Use Open Patch for binary changes.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Use Open Patch for a non-UTF-8 file.".into())
}
impl Preview {
    pub(crate) fn load(self) -> Result<Content, String> {
        let root = &self.folder.path;
        if !self.folder.available() {
            return Err("The repository folder changed.".into());
        }
        match self.item {
            Target::Revision(id) => {
                let data = git_read(
                    git(root).args([
                        "show",
                        "--no-color",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--no-show-signature",
                        "--no-notes",
                        "--format=fuller",
                        "--stat",
                        "--patch",
                        &id,
                        "--",
                        ".",
                    ]),
                    false,
                )?;
                Ok(Content::Patch(
                    format!("{}.diff", &id[..8]),
                    String::from_utf8_lossy(&data).into_owned(),
                ))
            }
            Target::Change(c, patch) => {
                let path = &c.path;
                let before = c.renamed_from.as_ref().unwrap_or(path);
                if !self.folder.contains(path) || !self.folder.contains(before) {
                    return Err("File no longer belongs to this workspace folder.".into());
                }
                if patch || c.status == 'U' {
                    let data = change_patch(root, &c)?;
                    let title = path.file_name().unwrap_or_default().to_string_lossy();
                    return Ok(Content::Patch(format!("{title}.diff"), data));
                }
                let blob = |which: &str, file: &Path| {
                    let spec = format!("{which}:./{}", relative_file(root, file)?);
                    text(git_read(
                        git(root).args(["cat-file", "blob", &spec]),
                        false,
                    )?)
                };
                let old = match c.status {
                    '?' | 'A' | 'C' => String::new(),
                    _ if c.staged => blob("HEAD", before)?,
                    _ => blob("", before)?,
                };
                let new = match c.status {
                    'D' => String::new(),
                    _ if c.staged => blob("", path)?,
                    _ => {
                        if !path.is_file() {
                            return Err("Use Open Patch to review this type of change.".into());
                        }
                        let mut data = Vec::new();
                        File::open(path)
                            .and_then(|f| f.take(MAX_GIT_OUTPUT + 1).read_to_end(&mut data))
                            .map_err(|e| e.to_string())?;
                        if data.len() as u64 > MAX_GIT_OUTPUT {
                            return Err("The Git preview limit is 16 MiB.".into());
                        }
                        text(data)?
                    }
                };
                Ok(Content::Pair {
                    path: c.path,
                    old,
                    new,
                    staged: c.staged,
                })
            }
        }
    }
}

pub(super) fn change_patch(root: &Path, change: &Change) -> Result<String, String> {
    let mut cmd = git(root);
    cmd.args([
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--ignore-submodules=all",
    ]);
    if change.status == '?' {
        cmd.args(["--no-index", "--", "/dev/null"])
            .arg(relative_file(root, &change.path)?);
        return git_read(&mut cmd, true).map(|d| String::from_utf8_lossy(&d).into_owned());
    }
    if change.staged {
        cmd.arg("--cached");
    }
    cmd.arg("--").arg(&change.path);
    if let Some(old) = &change.renamed_from {
        cmd.arg(old);
    }
    git_read(&mut cmd, false).map(|d| String::from_utf8_lossy(&d).into_owned())
}

impl Project {
    fn preview_folder(&self, root: &Path) -> Result<Folder, String> {
        if !self.allow_git || !self.has_folder {
            return Err("Trust this workspace before using Git.".into());
        }
        self.folders()
            .iter()
            .find(|f| f.path == root)
            .cloned()
            .ok_or_else(|| "The repository is outside this workspace.".into())
    }
    pub(crate) fn preview_change(
        &self,
        path: &Path,
        staged: bool,
        patch: bool,
    ) -> Result<Preview, String> {
        let change = self.change(path, staged)?.clone();
        let root = self.repository_for(path).ok_or("Select a repository.")?;
        Ok(Preview {
            folder: self.preview_folder(&root.root)?,
            item: Target::Change(change, patch),
        })
    }
    pub(crate) fn preview_commit(&self, root: &Path, id: &str) -> Result<Preview, String> {
        let repo = self.exact_status(root)?;
        if !valid_oid(id) || !repo.graph.commits.iter().any(|c| c.id == id) {
            return Err("Refresh the graph before opening that revision.".into());
        }
        Ok(Preview {
            folder: self.preview_folder(root)?,
            item: Target::Revision(id.to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn wait(p: &mut Project) {
        let start = Instant::now();
        while p.git_busy || p.indexing || p.history_busy {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "Git worker timeout"
            );
            p.poll();
            thread::sleep(Duration::from_millis(6));
        }
    }

    fn git_run(path: &Path, args: &[&str]) {
        checked(git(path).args(args).output()).unwrap();
    }
    fn init(path: &Path) {
        git_run(path, &["init", "--initial-branch=main"]);
        identify(path);
    }
    fn identify(path: &Path) {
        let hooks = path.join(".git").join("empty-hooks");
        fs::create_dir_all(&hooks).unwrap();
        for (key, value) in [
            ("user.email", "oxide-test@example.invalid"),
            ("user.name", "Test Author"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.hooksPath", hooks.to_str().unwrap()),
        ] {
            git_run(path, &["config", "--local", key, value]);
        }
    }

    #[test]
    fn commits_require_complete_representable_staged_entries_even_for_renames() {
        let root = Path::new("workspace");
        let s = parse_git_status(
            root,
            "",
            b"## main\0R  after.txt\0before.txt\0M  hello world\0M  \xff\0",
        );
        let visible = b":mode D\0before.txt\0:mode A\0after.txt\0:mode M\0hello world\0";
        reviewed_index(&s, visible).unwrap();
        for extra in [
            b":mode M\0\xff\0" as &[u8],
            b":mode M\0submodule\0",
            b":mode A\0after.txt\0",
            b":mode A\0",
        ] {
            assert!(reviewed_index(&s, &[visible.as_slice(), extra].concat()).is_err());
        }
        assert!(reviewed_index(&s, b":mode A\0after.txt\0:mode M\0hello world\0").is_err());
    }

    #[test]
    fn restricted_workspaces_never_create_repositories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut p = Project::open(root.to_owned(), true, false);
        p.show_graph(true);
        assert!(p.init_repository(root).is_err());
        assert!(!root.join(".git").exists());
        assert!(p.preview_commit(root, &"a".repeat(40)).is_err());
        assert!(!p.git_busy);
    }

    #[test]
    fn create_review_and_commit_then_switch_guarding_changes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        if git(root).arg("--version").output().is_err() {
            return;
        }
        let mut p = Project::new(root.to_owned());
        p.show_graph(false);
        wait(&mut p);
        p.init_repository(root).unwrap();
        wait(&mut p);
        assert!(matches!(p.git_receipt.take(),Some(Receipt::Init(r)) if r == root));
        identify(root);
        let path = root.join("[sample].txt");
        fs::write(&path, "hello\n").unwrap();
        p.refresh_git();
        wait(&mut p);
        p.stage_all(root, true).unwrap();
        wait(&mut p);
        assert_eq!(p.git_count(), 1);
        let pair = p
            .preview_change(&path, true, false)
            .unwrap()
            .load()
            .unwrap();
        assert!(
            matches!(pair, Content::Pair{old,new,staged:true,..} if old.is_empty() && new=="hello\n")
        );
        let initial = p.git.branch.clone();
        p.commit_staged(root, "First change".into()).unwrap();
        wait(&mut p);
        assert_eq!(p.error, None);
        assert!(
            matches!(p.git_receipt.take(),Some(Receipt::Commit(r,s)) if r==root && s=="First change")
        );
        let head = p.git.graph.commits.first().unwrap();
        assert_eq!(head.subject, "First change");
        assert_eq!(head.author, "Test Author");
        assert_eq!(p.git.graph.head.as_ref(), Some(&head.id));
        assert!(
            matches!(p.preview_commit(root,&head.id).unwrap().load().unwrap(),Content::Patch(_,text) if text.contains("+hello"))
        );
        assert!(p.preview_commit(root, "--help").is_err());
        p.switch_branch(root, "test/preview".into(), true).unwrap();
        wait(&mut p);
        assert!(matches!(p.git_receipt.take(),Some(Receipt::Switch(s)) if s=="test/preview"));
        fs::write(&path, "hello\nchanged\n").unwrap();
        p.switch_branch(root, initial.clone(), false).unwrap();
        wait(&mut p);
        assert!(p.error.take().is_some());
        assert_eq!(p.git.branch, "test/preview");
        let pair = p
            .preview_change(&path, false, false)
            .unwrap()
            .load()
            .unwrap();
        assert!(
            matches!(pair,Content::Pair{old,new,staged:false,..} if old=="hello\n" && new=="hello\nchanged\n")
        );
        p.stage(&path, true);
        wait(&mut p);
        fs::write(&path, "different\n").unwrap();
        git_run(root, &["add", "--", "[sample].txt"]);
        p.commit_staged(root, "Outdated review".into()).unwrap();
        wait(&mut p);
        assert!(p.error.take().is_some());
        assert_eq!(p.git.graph.commits.len(), 1);
        p.commit_staged(root, "Second".into()).unwrap();
        wait(&mut p);
        assert_eq!(p.error, None);
        p.switch_branch(root, initial, false).unwrap();
        wait(&mut p);
        assert_eq!(fs::read_to_string(path).unwrap(), "hello\n");
        assert_eq!(p.git.graph.commits.len(), 1);
        p.show_graph(true);
        wait(&mut p);
        assert_eq!(p.git.graph.commits.len(), 2);
    }

    #[test]
    fn same_relative_file_in_two_repositories_has_independent_history() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        if git(root).arg("--version").output().is_err() {
            return;
        }
        for branch in ["one", "two"] {
            let folder = root.join(branch);
            fs::create_dir(&folder).unwrap();
            init(&folder);
            fs::write(folder.join("shared.ts"), branch).unwrap();
            git_run(&folder, &["add", "--", "shared.ts"]);
            git_run(&folder, &["commit", "--no-gpg-sign", "-m", branch]);
        }
        let workspace = root.join("pair.code-workspace");
        fs::write(&workspace, r#"{"folders":[{"path":"one"},{"path":"two"}]}"#).unwrap();
        let mut p = Project::from_workspace(Workspace::open(&workspace).unwrap(), true);
        wait(&mut p);
        for branch in ["two", "one"] {
            let path = root.join(branch).join("shared.ts");
            p.history_for(&path);
            wait(&mut p);
            assert_eq!(p.history.len(), 1);
            assert_eq!(p.history[0].1, format!("{branch} · Test Author"));
            assert_eq!(p.revision(&path, &p.history[0].0).unwrap(), branch);
        }
    }

    #[test]
    fn stage_only_the_selected_root_and_reject_paths_replaced_with_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        if git(root).arg("--version").output().is_err() {
            return;
        }
        let a = root.join("one");
        let b = root.join("two");
        for folder in [&a, &b] {
            fs::create_dir(folder).unwrap();
            init(folder);
            fs::write(folder.join("file"), "test").unwrap();
        }
        let workspace = root.join("demo.code-workspace");
        fs::write(&workspace, r#"{"folders":[{"path":"one"},{"path":"two"}]}"#).unwrap();
        let mut p = Project::from_workspace(Workspace::open(&workspace).unwrap(), true);
        wait(&mut p);
        assert_eq!(p.repositories().count(), 2);
        p.stage_all(&b, true).unwrap();
        wait(&mut p);
        assert!(!p.git.changes[0].staged);
        assert!(p.more_git[0].changes[0].staged);
        let path = a.join("file");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("nested"), "new document").unwrap();
        p.stage(&path, true);
        wait(&mut p);
        assert!(p.error.is_some());
        assert!(p.git.changes.iter().all(|c| !c.staged));
        assert_eq!(p.git_count(), 2);
    }
}
