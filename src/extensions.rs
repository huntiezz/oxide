//! Native extension manager. Manifest reads and package I/O are separate from
//! executing code. The optional child only sees explicitly enabled packages.
use super::*;
#[path = "market_state.rs"]
mod browser;
#[path = "extension_controls.rs"]
mod controls;
#[path = "extension_documents.rs"]
mod documents;
#[path = "extension_install.rs"]
mod install;
#[path = "extension_messages.rs"]
mod messages;
pub(crate) use install::{dependency_notice, missing_ids};
#[path = "extension_output.rs"]
mod output;
#[path = "extension_prompt.rs"]
mod prompt;
#[path="extension_secrets.rs"]
mod secrets;
#[path = "extension_status.rs"]
mod status;
#[path = "extension_theme.rs"]
mod theme_bridge;
#[path = "extension_views.rs"]
mod views;
pub use browser::Tab;
pub(crate) use views::comments::gutter::{CommentGutter,CommentMarker};
use documents::Payload;
use packages::Package;
pub use prompt::codicon;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
};

const BRIDGE: &str = include_str!("../assets/extension-host.cjs");
pub fn use_node(p: &Package) -> bool {
    p.main.is_some() && p.id != luau::ID && p.id != "johnnymorganz.stylua"
}
const LIMIT: usize = 2 * 1024 * 1024;
type Reply = Result<(Vec<Package>, String), String>;
type SearchResult = Result<marketplace::Page, String>;
type SyncKey = (PathBuf, u64, usize, usize, bool);

pub enum Decision {
    Enable(Package),
    Disable(Package),
    Remove(Package),
    Update(Package, Box<marketplace::Listing>),
}
#[derive(Default)]
pub struct Manager {
    pub packages: Vec<Package>,
    pub bindings: Vec<extension_keys::Binding>,
    rules: Vec<extension_keys::Manifest>,
    controls: controls::State,
    secrets: secrets::Broker,
    installation: install::State,
    messages: messages::Messages,
    pub query: String,
    pub selected: Option<String>,
    pub browser: browser::Browser,
    pub focus: bool,
    pub decision: Option<Decision>,
    prompt: Option<prompt::Prompt>,
    output: output::State,
    views: views::State,
    native_output: output::Native,
    pub icons: HashMap<String, TextureHandle>,
    pub diags: HashMap<PathBuf, Vec<lsp::Diagnostic>>,
    pub results: Vec<marketplace::Listing>,
    pub searched: Option<String>,
    pub has_more: bool,
    pub total: usize,
    next_page: Option<usize>,
    pub hint: String,
    status: Vec<status::Item>,
    job: Option<Receiver<Reply>>,
    search: Option<Receiver<SearchResult>>,
    image_jobs: Vec<Receiver<(String, ColorImage)>>,
    icon_generation: std::sync::Arc<()>,
    started: bool,
    failed: bool,
    commands: Vec<(String, String)>,
    host: Option<Host>,
    sent: Option<SyncKey>,
    force_sync: bool,
    tabs: documents::State,
    pub(crate) ready: bool,
}

struct Host {
    tx: Option<SyncSender<(Value, Payload)>>,
    rx: Receiver<Value>,
    child: Option<Child>,
    dir: Option<tempfile::TempDir>,
}
impl Host {
    #[cfg(test)]
    fn start(
        ctx: &Context,
        root: &Path,
        storage: &Path,
        enabled: Vec<Value>,
    ) -> Result<Self, String> {
        Self::start_workspace(
            ctx,
            &project::Workspace::single(root.to_owned(), true),
            storage,
            enabled,
            Value::Null,
        )
    }
    fn start_workspace(
        ctx: &Context,
        workspace: &project::Workspace,
        storage: &Path,
        enabled: Vec<Value>,
        theme: Value,
    ) -> Result<Self, String> {
        let root = workspace.primary();
        let descriptor = workspace_actions::descriptor(workspace);
        let node = lsp::node().ok_or("Install Node.js to run JavaScript extensions.")?;
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let file = dir.path().join("extension-host.cjs");
        fs::write(&file, BRIDGE).map_err(|e| e.to_string())?;
        for (name, source) in [
            (
                "extension-links.cjs",
                include_str!("../assets/extension-links.cjs"),
            ),
            (
                "extension-secrets.cjs",
                include_str!("../assets/extension-secrets.cjs"),
            ),
            (
                "extension-output.cjs",
                include_str!("../assets/extension-output.cjs"),
            ),
            (
                "extension-quick-input.cjs",
                include_str!("../assets/extension-quick-input.cjs"),
            ),
            (
                "extension-testing.cjs",
                include_str!("../assets/extension-testing.cjs"),
            ),
            (
                "extension-scm.cjs",
                include_str!("../assets/extension-scm.cjs"),
            ),
            (
                "extension-notebooks.cjs",
                include_str!("../assets/extension-notebooks.cjs"),
            ),
            (
                "extension-views.cjs",
                include_str!("../assets/extension-views.cjs"),
            ),
            (
                "extension-test-bridge.cjs",
                include_str!("../assets/extension-test-bridge.cjs"),
            ),
            (
                "extension-webview.cjs",
                include_str!("../assets/extension-webview.cjs"),
            ),
            (
                "extension-debug.cjs",
                include_str!("../assets/extension-debug.cjs"),
            ),
            (
                "extension-chat-edits.cjs",
                include_str!("../assets/extension-chat-edits.cjs"),
            ),
            (
                "extension-comments.cjs",
                include_str!("../assets/extension-comments.cjs"),
            ),
            (
                "extension-comment-gutter.cjs",
                include_str!("../assets/extension-comment-gutter.cjs"),
            ),
            (
                "extension-chat.cjs",
                include_str!("../assets/extension-chat.cjs"),
            ),
            (
                "extension-environment.cjs",
                include_str!("../assets/extension-environment.cjs"),
            ),
            (
                "extension-tasks.cjs",
                include_str!("../assets/extension-tasks.cjs"),
            ),
            (
                "extension-types.cjs",
                include_str!("../assets/extension-types.cjs"),
            ),
            (
                "extension-workspace.cjs",
                include_str!("../assets/extension-workspace.cjs"),
            ),
            (
                "extension-schemas.cjs",
                include_str!("../assets/extension-schemas.cjs"),
            ),
            (
                "extension-providers.cjs",
                include_str!("../assets/extension-providers.cjs"),
            ),
        ] {
            fs::write(dir.path().join(name), source).map_err(|e| e.to_string())?;
        }
        let product = json!({"nameShort":"Oxide","nameLong":"Oxide","applicationName":"oxide",
            "version":"1.151.1","oxideVersion":env!("CARGO_PKG_VERSION"),"enableTelemetry":false});
        fs::write(dir.path().join("product.json"), product.to_string())
            .map_err(|e| e.to_string())?;
        let mut command = Command::new(node);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .arg(file)
            .current_dir(dir.path())
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .env("DO_NOT_TRACK", "1")
            .env("VSCODE_TELEMETRY_LEVEL", "off")
            .env("OTEL_SDK_DISABLED", "true")
            .env("NO_TELEMETRY", "1")
            .env("DISABLE_TELEMETRY", "1")
            .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
            .env("NPM_CONFIG_FUND", "false")
            .env("NPM_CONFIG_AUDIT", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Extension host failed to launch. {e}"))?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (writer, queue) = mpsc::sync_channel::<(Value, Payload)>(32);
        let (events, rx) = mpsc::sync_channel(256);
        thread::spawn(move || {
            for (mut msg, text) in queue {
                // Rope snapshots share their backing tree. Materialize and serialize
                // only in the pipe writer so typing never flattens a document.
                text.serialize_into(&mut msg);
                if serde_json::to_writer(&mut input, &msg).is_err()
                    || input.write_all(b"\n").is_err()
                    || input.flush().is_err()
                {
                    break;
                }
            }
        });
        let context = ctx.clone();
        thread::spawn(move || {
            let mut line = Vec::new();
            loop {
                line.clear();
                if !matches!(
                    output
                        .by_ref()
                        .take(8 * 1024 * 1024)
                        .read_until(b'\n', &mut line),
                    Ok(1..)
                ) || !line.ends_with(b"\n")
                {
                    break;
                }
                if let Ok(value) = serde_json::from_slice::<Value>(&line) {
                    if events.send(value).is_err() {
                        break;
                    }
                    context.request_repaint();
                }
            }
            drop(events);
            context.request_repaint();
        });
        let host = Self {
            tx: Some(writer),
            rx,
            child: Some(child),
            dir: Some(dir),
        };
        let shell = if cfg!(windows) {
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                .join("System32/WindowsPowerShell/v1.0/powershell.exe")
        } else {
            std::env::var_os("SHELL")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| PathBuf::from("/bin/sh"))
        };
        host.send(json!({"op":"start","extensions":enabled,"storage":storage,"root":root,"document":null,"prompts":true,"theme":theme,
            "folders":descriptor["folders"],"workspaceFile":descriptor["workspaceFile"],
            "portable":false,"newInstall":Settings::path().is_some_and(|p|!p.exists()),"language":"en","shell":shell,
            "features":["tabs","tabGroups","document","workspaceEdits","editAck","saveAs","dialogs","clipboard","decorations","terminals","taskApproval","windowState","fileDecorations","contexts","reveal","webviewPreview","external","chat","workspaceFolders","quickInput","documentLanguage","output","terminalState","statusBar","colorTheme","signatureHelp","semanticTokens","documentHighlights","inlayHints","codeLenses","inlineCompletions","inlineFeedback","showReferences","messageActions","testing","treeViews","notebooks","scm","terminalEnv","comments","commentGutter","secretStorage"]}));
        Ok(host)
    }
    fn send(&self, event: Value) -> bool {
        self.enqueue(event, Payload::Empty)
    }
    fn enqueue(&self, event: Value, text: Payload) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.try_send((event, text)).is_ok())
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(mut child) = self.child.take() {
            let dir = self.dir.take();
            thread::spawn(move || {
                for _ in 0..15 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                let _ = child.kill();
                let _ = child.wait();
                drop(dir);
            });
        }
    }
}

impl Manager {
    #[cfg(test)]
    pub(crate) fn start_test_host(
        &mut self,
        ctx: &Context,
        root: &Path,
        storage: &Path,
        entries: Vec<Value>,
    ) {
        self.secrets=secrets::Broker::session(storage,&entries);
        self.host = Some(Host::start(ctx, root, storage, entries).unwrap());
    }

    fn host_entries(&self) -> Vec<Value> {
        if !self.packages.iter().any(|p| p.enabled && use_node(p)) {
            return vec![];
        }
        self.packages
            .iter()
            .filter(|p| p.enabled)
            .map(
                |p| json!({"dir":p.path,"id":p.id,"version":p.version,"manifestOnly":!use_node(p),"signed":p.signed}),
            )
            .collect()
    }
    /// Only enabled manifests are available to the workbench. Callers must
    /// additionally check workspace trust and confirm execution with the user.
    pub(crate) fn debugger_contributions(&self) -> Vec<(PathBuf, Value)> {
        self.packages
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| {
                p.debuggers
                    .iter()
                    .cloned()
                    .map(move |d| (p.path.clone(), d))
            })
            .collect()
    }
    pub fn enabled_dir(&self, id: &str) -> Option<PathBuf> {
        self.packages
            .iter()
            .find(|p| p.enabled && p.id == id)
            .map(|p| p.path.clone())
    }
    pub fn modal(&self) -> bool {
        self.prompt.is_some()
            || self.decision.is_some()
            || self.controls.modal()
            || self.installation.modal()
            || self.messages.modal()
    }
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.installation.preparing()
    }
    pub fn cancel_search(&mut self) {
        self.browser.cancel();
        self.searched = None;
        self.search = None;
        self.results.clear();
        self.has_more = false;
        self.total = 0;
        self.next_page = None;
        self.image_jobs.clear();
        self.icon_generation = Default::default();
        let selected = self
            .browser
            .remote
            .as_ref()
            .map(|p| format!("market/{}", p.id));
        self.icons
            .retain(|name, _| !name.starts_with("market/") || Some(name) == selected.as_ref());
    }
    fn fetch_icons(&mut self, ctx: &Context, items: &[marketplace::Listing]) {
        // One short queue per worker bounds simultaneous downloads. When the
        // query changes, dropping the receivers cancels the outstanding queue.
        self.image_jobs.clear();
        self.icon_generation = Default::default();
        for n in 0..3 {
            let current = std::sync::Arc::downgrade(&self.icon_generation);
            let task: Vec<_> = items.iter().skip(n).step_by(3).cloned().collect();
            let (send, recv) = mpsc::sync_channel(2);
            self.image_jobs.push(recv);
            let repaint = ctx.clone();
            thread::spawn(move || {
                for item in task {
                    if current.upgrade().is_none() {
                        break;
                    }
                    let Some(data) = marketplace::icon(&item) else {
                        continue;
                    };
                    let Some(icon) = crate::art::decode(&data, 128) else {
                        continue;
                    };
                    if send.send((format!("market/{}", item.id), icon)).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
            });
        }
    }
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }
    pub(crate) fn invalidate_document(&mut self) {
        self.force_sync |= self.sent.is_some();
        self.sent = None;
    }
    pub fn update_roots(&mut self, workspace: &project::Workspace) {
        self.invalidate_controls(workspace);
        self.invalidate_messages();
        self.tabs = Default::default();
        self.invalidate_document();
        self.diags.retain(|p, _| workspace.root_for(p).is_some());
        self.send(workspace_actions::descriptor(workspace));
    }
    pub fn stop(&mut self) {
        self.host = None;
        self.sent = None;
        self.force_sync = false;
        self.tabs = Default::default();
        self.controls = Default::default();
        self.secrets=Default::default();
        self.refresh_bindings();
        self.ready = false;
        self.commands.clear();
        self.prompt = None;
        self.messages = Default::default();
        self.output = Default::default();
        self.views = Default::default();
        self.diags.clear();
        self.failed = false;
        self.status.clear();
    }
    fn submit(
        &mut self,
        ctx: &Context,
        task: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.busy() || self.installation.modal() {
            return;
        }
        self.started = true;
        let context = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.hint.clear();
        thread::spawn(move || {
            let reply = task().map(|message| (packages::discover(), message));
            let _ = tx.send(reply);
            context.request_repaint();
        });
    }
    pub fn refresh(&mut self, ctx: &Context) {
        self.submit(ctx, || Ok(String::new()));
    }
    pub fn install_listing(&mut self, ctx: &Context, item: marketplace::Listing) {
        if let Some(old) = self.packages.iter().find(|p| p.id == item.id && p.owned) {
            self.decision = Some(Decision::Update(old.clone(), Box::new(item)));
            return;
        }
        self.submit(ctx, move || {
            marketplace::install(&item)
                .map(|p| format!("Installed {}. Select Enable to use it.", p.name))
        });
    }
    pub fn replace(&mut self, ctx: &Context, old: Package, item: marketplace::Listing) {
        self.stop();
        self.submit(ctx, move || {
            marketplace::update(&item, &old).map(|p| {
                format!(
                    "Updated {} to {}. Select Enable to use it.",
                    p.name, p.version
                )
            })
        });
    }
    pub fn toggle(&mut self, ctx: &Context, p: Package, enabled: bool) {
        self.stop();
        self.submit(ctx, move || {
            packages::set_enabled(&p, enabled).map(|()| {
                format!(
                    "{} {}",
                    if enabled { "Enabled" } else { "Disabled" },
                    p.name
                )
            })
        });
    }
    pub fn remove(&mut self, ctx: &Context, p: Package) {
        self.stop();
        self.submit(ctx, move || {
            packages::uninstall(&p).map(|()| format!("Uninstalled {}", p.name))
        });
    }
    pub fn search_market(&mut self, ctx: &Context, more: bool) {
        let query = self.query.trim().to_owned();
        if !more {
            self.cancel_search();
            self.has_more = false;
        }
        let offset = if more {
            let Some(offset) = self.next_page else {
                return;
            };
            offset
        } else {
            0
        };
        let parsed = marketplace::Query::parse(&query);
        if parsed.local() {
            return;
        }
        if let Some(error) = parsed.error {
            self.hint = error.into();
            return;
        }
        self.searched = Some(query.clone());
        self.hint.clear();
        let context = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.search = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(marketplace::search_page(&parsed, offset));
            context.request_repaint();
        });
    }
    pub fn offers(&self, id: &str) -> bool {
        self.running() && self.commands.iter().any(|(key, _)| key == id)
    }
    pub(crate) fn has_tests(&self) -> bool {
        self.commands
            .iter()
            .any(|(id, _)| id == "oxide.testing.open")
            || self.packages.iter().any(|pkg| {
                pkg.enabled && use_node(pkg) && pkg.activation.iter().any(|event| event == "onTest")
            })
    }
    pub fn commands(&self) -> Vec<(String, String)> {
        let mut items = self.commands.clone();
        for p in self.packages.iter().filter(|p| p.enabled && use_node(p)) {
            for (id, title) in &p.commands {
                if !items.iter().any(|(i, _)| i == id) {
                    items.push((id.clone(), title.clone()))
                }
            }
        }
        items
    }
    pub fn language(&self, doc: &Doc) -> String {
        if let Some(id) = &doc.language_id {
            return id.clone();
        }
        let id = doc.path.as_deref().and_then(|path| {
            self.packages
                .iter()
                .filter(|p| p.enabled)
                .find_map(|p| p.language_id(path))
        });
        id.unwrap_or_else(|| import::language(&doc.ext)).to_owned()
    }
    pub fn snippets(&self, doc: &Doc, prefix: &str) -> Vec<(String, String, String)> {
        if !self
            .packages
            .iter()
            .any(|p| p.enabled && p.features.iter().any(|f| f == "snippets"))
        {
            return Vec::new();
        }
        let lang = self.language(doc);
        let lower = prefix.to_lowercase();
        self.packages
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| p.snippets(&lang))
            .filter(|s| s.0.to_lowercase().starts_with(&lower))
            .take(250)
            .collect()
    }
    pub fn send(&self, msg: Value) -> bool {
        self.host.as_ref().is_some_and(|h| h.send(msg))
    }
    pub fn saved(&self, path: &Path) {
        if self.tabs.known(path) {
            self.send(json!({"op":"save","path":path}));
        }
    }
    pub(crate) fn completion_host(&self) -> Option<u32> {
        self.host.as_ref()?.child.as_ref().map(Child::id)
    }
    pub fn running(&self) -> bool {
        self.host.is_some()
    }
}

fn offset(rope: &ropey::Rope, v: &Value) -> Option<usize> {
    let n = usize::try_from(v.as_u64()?).ok()?;
    if n > rope.len_utf16_cu() {
        return None;
    }
    let c = rope.utf16_cu_to_char(n);
    (rope.char_to_utf16_cu(c) == n).then_some(c)
}
fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

impl App {
    pub fn extension_tick(&mut self, ctx: &Context) {
        let mgr = &mut self.extensions;
        if !mgr.started && !cfg!(test) {
            mgr.refresh(ctx)
        }
        self.poll_marketplace(ctx);
        self.extension_host_tick(ctx);
        self.host_controls_tick(ctx);
        self.native_output_tick();
        self.extension_view_tick(ctx);
        self.extension_scm_tick(ctx);
        self.extension_comments_tick(ctx);
    }
    pub fn poll_marketplace(&mut self, ctx: &Context) {
        let mgr = &mut self.extensions;
        mgr.poll_install(ctx);
        mgr.automatic_search(
            ctx,
            self.sidebar && self.side == Side::Extensions && !self.zen && !mgr.modal(),
        );
        mgr.browser.poll(mgr.selected.as_deref());
        if let Some(search) = &mgr.search {
            let res = search.try_recv();
            if !matches!(res, Err(TryRecvError::Empty)) {
                mgr.search = None;
                match res {
                    Ok(Ok(page)) => {
                        mgr.total = page.total;
                        mgr.next_page = page.next;
                        mgr.has_more = page.next.is_some();
                        let items = page
                            .items
                            .into_iter()
                            .filter(|item| !mgr.results.iter().any(|e| e.id == item.id))
                            .collect::<Vec<_>>();
                        mgr.fetch_icons(ctx, &items);
                        mgr.results.extend(items);
                        if let Some(id) = mgr.browser.reveal.take()
                            && mgr.results.iter().any(|entry| entry.id == id)
                        {
                            mgr.select_entry(ctx, &id, true);
                        }
                    }
                    Ok(Err(err)) => mgr.hint = err,
                    _ => mgr.hint = "Search worker stopped".into(),
                }
            }
        }
        for worker in &mgr.image_jobs {
            while let Ok((id, image)) = worker.try_recv() {
                mgr.icons.insert(
                    id.clone(),
                    ctx.load_texture(id, image, TextureOptions::LINEAR),
                );
            }
        }
    }
    fn extension_host_tick(&mut self, ctx: &Context) {
        let mgr = &mut self.extensions;
        if let Some(job) = &mgr.job {
            let res = job.try_recv();
            if !matches!(res, Err(TryRecvError::Empty)) {
                mgr.job = None;
                match res {
                    Ok(Ok((list, msg))) => {
                        mgr.stop();
                        mgr.rules = list
                            .iter()
                            .filter(|p| p.enabled && use_node(p))
                            .filter_map(extension_keys::Manifest::from_package)
                            .collect();
                        mgr.refresh_bindings();
                        mgr.packages = list;
                        mgr.after_change(ctx);
                        mgr.hint = msg;
                        self.reset_tools();
                    }
                    Ok(Err(err)) => mgr.hint = err,
                    _ => mgr.hint = "Extension worker stopped".into(),
                }
            }
        }
        let active =
            self.trusted && self.has_folder && (self.doc().path.is_none() || self.trusted_file());
        let mgr = &mut self.extensions;
        if !active {
            if mgr.running() {
                mgr.stop()
            }
            return;
        }
        if !mgr.running() && !mgr.failed && !mgr.busy() {
            let wanted = mgr.host_entries();
            if !wanted.is_empty()
                && let Some(base) =
                    Settings::path().and_then(|p| p.parent().map(|p| p.join("extension-storage")))
            {
                let secrets=secrets::Broker::session(&base,&wanted);
                match Host::start_workspace(
                    ctx,
                    &self.project.workspace,
                    &base,
                    wanted,
                    self.extension_theme(),
                ) {
                    Ok(host) => {
                        self.extensions.host = Some(host);
                        self.extensions.secrets=secrets;
                        self.extensions.controls.theme = Some(self.extension_theme_key());
                    }
                    Err(msg) => {
                        self.extensions.failed = true;
                        self.extensions.hint = msg.clone();
                        self.notice(msg);
                    }
                }
            }
        }
        self.sync_extensions();
        for _ in 0..64 {
            let Some(host) = self.extensions.host.as_ref() else {
                break;
            };
            match host.rx.try_recv() {
                Ok(value) => self.extension_event(&value),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.extensions.stop();
                    self.extensions.failed = true;
                    self.notice(
                        "Extension host exited. Use Extensions: Restart Extension Host to retry.",
                    );
                    return;
                }
            }
        }
        if self.extensions.running() {
            ctx.request_repaint()
        }
    }
    pub fn run_extension_command(&mut self, ctx: &Context, id: &str) {
        if !self.trusted || !self.has_folder {
            self.trust_dialog = true;
            return;
        }
        self.sync_extensions();
        if !self.extensions.send(json!({"op":"command","id":id})) {
            self.notice("Extension host unavailable. Check Extensions for details.");
        }
        ctx.request_repaint();
    }
    pub(crate) fn completion_accepted(&mut self, host: u32, key: u64) -> bool {
        if self.extensions.completion_host() != Some(host) || !self.extension_document_visible() {
            return false;
        }
        self.sync_extensions();
        let d = self.doc();
        self.extensions
            .sent
            .as_ref()
            .is_some_and(|(path, v, _, h, _)| {
                d.host_path() == Some(path.as_path())
                    && *v == d.b.revision
                    && *h == d.b.primary().head
            })
            && self
                .extensions
                .send(json!({"op":"completionAccepted","key":key}))
    }
    pub(crate) fn request_inline_extension(&mut self, request: crate::inline::Request) -> bool {
        if !self.extensions.running() || !self.extension_document_visible() || !self.trusted {
            return false;
        }
        self.sync_extensions();
        let d=self.doc();
        self.extensions.sent.as_ref().is_some_and(|(path,v,_,h,_)| {
            d.host_path()==Some(path.as_path()) && *v==request.origin.1 && *h==request.origin.2
        }) && self.extensions.send(request.extension_event())
    }
    pub(crate) fn request_annotation(&mut self, request: crate::annotations::Request) -> bool {
        if !self.extensions.running() || !self.extension_document_visible() || !self.trusted {
            return false;
        }
        self.sync_extensions();
        let d=self.doc();
        self.extensions.sent.as_ref().is_some_and(|(path,v,_,_,_)| {
            d.host_path()==Some(path.as_path()) && *v==request.revision
        }) && self.extensions.send(request.event())
    }
    pub(crate) fn invoke_extension_lens(&mut self, host:u32,key:u64)->bool {
        if !self.extension_document_visible() || self.extensions.completion_host()!=Some(host) || !self.trusted {return false;}
        self.sync_extensions();
        let Some(path)=self.doc().host_path() else{return false};
        self.extensions.send(json!({"op":"invokeLens","path":path,"version":self.doc().b.revision,"key":key}))
    }
    pub(crate) fn request_extension_tokens(&mut self, request: crate::semantic::Request) -> bool {
        if !self.extensions.running() || !self.extension_document_visible() {
            return false;
        }
        self.sync_extensions();
        let d = self.doc();
        self.extensions
            .sent
            .as_ref()
            .is_some_and(|(path, v, _, _, _)| {
                d.host_path() == Some(path.as_path()) && *v == request.revision
            })
            && self.extensions.send(request.extension_event())
    }
    pub fn extension_provider(&mut self, op: &str, head: usize) -> bool {
        if !self.extensions.running() || !self.extension_document_visible() {
            return false;
        }
        self.sync_extensions();
        let d = self.doc();
        if !self
            .extensions
            .sent
            .as_ref()
            .is_some_and(|(path, v, _, h, _)| {
                d.host_path() == Some(path.as_path())
                    && *v == d.b.revision
                    && *h == d.b.primary().head
            })
        {
            return false;
        }
        let offset = d.b.rope.char_to_utf16_cu(head.min(d.b.len()));
        let mut event = json!({"op":op,"offset":offset});
        if op == "hover" {
            if let Some((ticket, level)) = self.language.mouse.extension_request() {
                event["ticket"] = json!(ticket);
                event["verbosityLevel"] = json!(level);
            }
        } else if op == "signature" {
            event["ticket"] = json!(self.language.hints.extension_ticket());
        } else if op == "documentHighlights" {
            event["ticket"] = json!(d.view.highlights.request.as_ref().map(|r| r.ticket));
            event["multiFile"] = json!(self.prefs.occurrences_multi_file);
        }
        self.extensions.send(event)
    }

    fn extension_event(&mut self, v: &Value) {
        let op = v["op"].as_str().unwrap_or_default();
        if self.host_control_request(op, v) {
            return;
        }
        if op == "select" {
            self.apply_extension_selection(v);
            return;
        }
        if op == "decorations" {
            self.extension_decorations(v);
            return;
        }
        if matches!(
            op,
            "clipboard"
                | "document"
                | "workspaceEdits"
                | "dialog"
                | "edit"
                | "snippet"
                | "diagnostics"
        ) {
            if op == "diagnostics" {
                self.extension_diagnostics(v);
                return;
            }
            let result = self.apply_host_request(op, v);
            if let Some(key) = v["key"].as_u64() {
                self.sync_extensions();
                let reply = match result {
                    Ok(value) => json!({"op":"reply","key":key,"value":value}),
                    Err(error) => json!({"op":"reply","key":key,"value":false,"error":error}),
                };
                if !self.extensions.send(reply) {
                    self.notice("Could not acknowledge extension request.");
                }
            } else if let Err(message) = result {
                self.notice(message);
            }
            return;
        }
        match op {
            "notebook" => {
                self.extension_notebook_event(v);
                return;
            }
            "scm" => {
                self.extension_scm_event(v);
                return;
            }
            "comments" => {
                self.extension_comments_event(v);
                return;
            }
            "treeView" => {
                self.extension_view_event(v);
                return;
            }
            "testing" => {
                self.extension_testing_event(v);
                return;
            }
            "ready" => {
                self.extensions.ready = true;
                return;
            }
            "commands" => {
                self.extensions.commands = v["commands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(4000)
                    .map(|cmd| (string(&cmd["id"]), string(&cmd["title"])))
                    .collect();
                return;
            }
            "messageAction" => {
                if self.trusted && self.extensions.running() {
                    self.extensions.enqueue_message(v);
                }
                return;
            }
            "message" => {
                self.notice(string(&v["text"]));
                return;
            }
            "output" => {
                self.receive_output(v);
                return;
            }
            "status" => {
                self.extensions.status = status::parse(v);
                return;
            }
            "prompt" | "promptUpdate" | "cancelPrompt" => {
                self.extensions.quick_message(op, v);
                return;
            }
            _ => {}
        }
        let d = self.doc();
        let path = PathBuf::from(string(&v["path"]));
        if d.host_path() != Some(path.as_path())
            || !self.extension_document_visible()
            || self.welcome
            || self.extensions.selected.is_some()
            || self.multiple.is_some()
            || self.review.is_some()
        {
            return;
        }
        let b = &d.b;
        if Some(b.revision) != v["version"].as_u64()
            || v["language"]
                .as_str()
                .is_some_and(|id| id != self.extensions.language(d))
        {
            return;
        }
        let rope = &b.rope;
        let head = b.primary().head;
        let origin = (self.current(), b.revision, head);
        match op {
            "complete"
                if !self.suggest.is_snippet
                    && self.suggest.origin == Some(origin)
                    && offset(rope, &v["offset"]) == Some(head) =>
            {
                let Some(host) = self.extensions.completion_host() else {
                    return;
                };
                let at = lsp::completion::Snapshot::extension(rope, &path, b.revision, head, host);
                let items = intelligence::extension_completions(&at, &v["items"]);
                self.merge_completions(items, true);
            }
            "requestInlineCompletions" if offset(rope,&v["offset"])==Some(head)=>self.trigger_inline_extension(v["automatic"]==true),
            "inlineCompletions"=>self.receive_inline_extension(v),
            "showReferences" => {
                if let Some(at)=lsp::completion::offset(rope, &v["offset"]) {
                    self.extension_locations(at,v);
                }
            }
            "refreshInlayHints" | "refreshCodeLenses" => self.refresh_annotations(op=="refreshInlayHints"),
            "inlayHints" | "codeLenses" => self.extension_annotations(op,v),
            "refreshSemanticTokens" => {
                self.language.semantic = None;
            }
            "documentHighlights" if offset(rope, &v["offset"]) == Some(head) => {
                if let Some(request) = d.view.highlights.request.clone()
                    && v["ticket"].as_u64() == Some(request.ticket)
                    && v["handled"] != false
                {
                    let marks = crate::document_highlights::extension(rope, &v["items"]);
                    let linked = self.extension_linked_highlights(&request, &v["otherDocuments"]);
                    self.receive_highlights(&path, request, marks, linked, true);
                }
            }
            "semanticTokens" => {
                if let Some(ticket) = v["ticket"].as_u64()
                    && let Some(request) = self
                        .language
                        .semantic
                        .as_ref()
                        .and_then(|flight| flight.extension_request(&path, ticket))
                {
                    let data = (v["handled"] != false)
                        .then(|| crate::semantic::Data::extension(v))
                        .flatten();
                    self.receive_tokens(&path, request, data, true);
                }
            }
            "requestSignature" if offset(rope, &v["offset"]) == Some(head) => {
                self.schedule_hints(0.);
            }
            "signature" if offset(rope, &v["offset"]) == Some(head) => {
                if let Some(ticket) = v["ticket"].as_u64()
                    && self.language.hints.extension_ticket() == Some(ticket)
                {
                    self.resolve_hints(
                        crate::parameter_hints::Source::Extension(ticket),
                        lsp::signature_help(v),
                    );
                }
            }
            "hover" => {
                let Some(pos) = offset(rope, &v["offset"]) else {
                    return;
                };
                self.receive_extension_hover(pos, v);
            }
            "definition" => {
                let target = PathBuf::from(string(&v["target"]));
                if !target.is_absolute() || !target.is_file() {
                    return;
                }
                let row = v["line"].as_u64().unwrap_or(0) as usize;
                let units = v["column"].as_u64().unwrap_or(0) as usize;
                self.remember();
                self.open(target.clone());
                if self.doc().path.as_ref() == Some(&target) {
                    let d = self.doc_mut();
                    let row = row.min(d.b.lines() - 1);
                    let l = d.b.rope.line(row);
                    let col = l.utf16_cu_to_char(units.min(l.len_utf16_cu()));
                    d.go(row, col)
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offsets_reject_invalid_utf16() {
        let text = ropey::Rope::from_str("a🎱b");
        assert_eq!(offset(&text, &json!(2)), None);
        assert_eq!(offset(&text, &json!(3)), Some(2));
        assert_eq!(offset(&text, &json!(5)), None);
    }
    #[test]
    fn enabled_manifest_only_dependencies_do_not_start_the_host() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"publisher":"fixture","name":"support","version":"1.0.0"}"#,
        )
        .unwrap();
        let mut package = Package::parse(dir.path(), true).unwrap();
        let mut manager = Manager::default();
        package.enabled = true;
        manager.packages.push(package);
        assert!(manager.host_entries().is_empty());
        let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello-oxide");
        let mut action = Package::parse(&demo, false).unwrap();
        action.enabled = true;
        manager.packages.push(action);
        let enabled = manager.host_entries();
        assert_eq!(enabled.len(), 2);
        assert_eq!(enabled[0]["manifestOnly"], true);
        assert_eq!(enabled[1]["manifestOnly"], false);
        manager.packages[0].enabled = false;
        assert_eq!(manager.host_entries().len(), 1);
    }
    #[test]
    fn extensions_cannot_edit_other_tabs_or_overwrite_newer_text() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.js");
        fs::write(&path, "a🎱b").unwrap();
        let mut a = App::new(&ctx, dir.path().into(), vec![path.clone()], None);
        let mut event = json!({"op":"edit","path":path,"version":a.doc().b.revision,"edits":[{"start":1,"end":3,"text":"X"}]});
        a.trusted = false;
        a.extension_event(&event);
        assert_eq!(a.doc().b.text(), "a🎱b");
        a.trusted = true;
        event["path"] = json!(dir.path().join("other.js"));
        a.extension_event(&event);
        assert_eq!(a.doc().b.text(), "a🎱b");
        event["path"] = json!(path);
        a.extension_event(&event);
        assert_eq!(a.doc().b.text(), "aXb");
        a.extension_event(&event);
        assert_eq!(a.doc().b.text(), "aXb");
        a.doc_mut().b.undo();
        assert_eq!(a.doc().b.text(), "a🎱b");
    }
    #[test]
    #[ignore = "Requires Node.js"]
    fn real_host_command_inserts_snippet_and_completes() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.js");
        fs::write(&path, "").unwrap();
        let mut a = App::new(&ctx, dir.path().into(), vec![path.clone()], None);
        a.trusted = true;
        let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello-oxide");
        assert!(demo.join("package.json").is_file());
        a.extensions.start_test_host(
            &ctx,
            dir.path(),
            &dir.path().join("storage"),
            vec![json!({"id":"oxide-examples.hello-oxide","dir":demo})],
        );
        a.extension_tick(&ctx);
        let until = |a: &mut App, p: fn(&App) -> bool| {
            let start = Instant::now();
            while !p(a) {
                a.extension_tick(&ctx);
                assert!(
                    start.elapsed() < Duration::from_secs(8),
                    "Failed to receive expected host event: {:?}",
                    a.notices
                );
                thread::sleep(Duration::from_millis(12));
            }
        };
        until(&mut a, |a| a.extensions.ready);
        a.action(&ctx, Action::Suggest);
        until(&mut a, |a| {
            a.suggest
                .items
                .iter()
                .any(|c| c.label == "oxhello" && c.snippet)
        });
        a.run_extension_command(&ctx, "hello-oxide.greet");
        until(&mut a, |a| !a.doc().b.is_empty());
        assert!(a.doc().dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        a.trusted = false;
        a.extension_tick(&ctx);
        assert!(!a.extensions.running());
    }
}
