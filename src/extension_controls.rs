//! Workbench features negotiated with enabled extension processes.
//! Only a user decision can create or feed an extension terminal or permit a task.
use super::*;
use std::collections::VecDeque;

pub(crate) struct Badge {
    pub label: String,
    pub tooltip: String,
    pub tint: Option<Color32>,
}
struct Launch {
    key: u64,
    started: Instant,
}
struct Grant {
    extension: String,
    name: String,
    cwd: PathBuf,
}
#[derive(Default)]
pub(super) struct State {
    contexts: HashMap<String, Value>,
    contexts_changed: bool,
    approvals: VecDeque<(Instant, Value)>,
    window: Option<(bool, bool)>,
    pub(super) theme: Option<(u64, u32, bool)>,
    visible: Vec<PathBuf>,
    badges: HashMap<PathBuf, Badge>,
    reveal: Option<PathBuf>,
    launching: HashMap<String, Launch>,
    terminals: HashMap<String, Grant>,
    active_terminal: Option<(String, u16, u16)>,
}
impl State {
    pub(super) fn modal(&self) -> bool {
        !self.approvals.is_empty()
    }
}
impl Manager {
    pub(super) fn invalidate_controls(&mut self, workspace: &project::Workspace) {
        // A pending operation was described in the previous workspace. In
        // particular a folder index can refer to a different directory now.
        for (_, request) in std::mem::take(&mut self.controls.approvals) {
            self.reply_to(&request, false);
        }
        let (granted, keys) = self.secrets.revoke();
        if granted {
            self.send(json!({"op":"secretStorage","action":"revoke"}));
        }
        for key in keys {
            self.send(json!({"op":"reply","key":key,"value":false}));
        }
        self.controls.visible.clear();
        self.controls.badges.clear();
        self.controls.reveal = None;
        self.controls
            .terminals
            .retain(|_, g| workspace.root_for(&g.cwd).is_some());
    }
    fn terminal_owned(&self, v: &Value) -> bool {
        terminal_id(v)
            .and_then(|id| self.controls.terminals.get(id))
            .is_some_and(|grant| v["extension"].as_str() == Some(grant.extension.as_str()))
    }
    pub(super) fn refresh_bindings(&mut self) {
        self.bindings = self
            .rules
            .iter()
            .flat_map(|m| m.resolve(&self.controls.contexts))
            .collect();
        self.controls.contexts_changed = false;
    }
    pub fn file_badge(&self, p: &Path) -> Option<&Badge> {
        self.controls.badges.get(p)
    }
    pub fn take_reveal(&mut self) -> Option<PathBuf> {
        self.controls.reveal.take()
    }
    pub fn request_badges<'a>(&mut self, paths: impl Iterator<Item = &'a Path>) {
        if !self.running() {
            return;
        }
        let paths = paths.take(300);
        let visible: Vec<_> = paths.collect();
        if self
            .controls
            .visible
            .iter()
            .map(|p| p.as_path())
            .eq(visible.iter().copied())
        {
            return;
        }
        if self.send(json!({"op":"fileDecorations","paths":visible})) {
            self.controls.visible = visible.into_iter().map(Path::to_owned).collect();
            self.controls
                .badges
                .retain(|p, _| self.controls.visible.contains(p));
        }
    }
    fn reply_to(&self, v: &Value, value: bool) {
        if let Some(key) = v["key"].as_u64() {
            self.send(json!({"op":"reply","key":key,"value":value}));
        }
    }
}
fn preview_url(v: &Value) -> Option<&str> {
    let s = v["url"].as_str()?;
    let parsed = ::url::Url::parse(s).ok()?;
    let port = parsed.port()?;
    let token = parsed.fragment()?;
    if port < 1024
        || !(24..=512).contains(&token.len())
        || !token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return None;
    }
    (s == format!("http://127.0.0.1:{port}/#{token}")).then_some(s)
}
fn external_url(v: &Value) -> Option<String> {
    let s = v["url"].as_str()?;
    if s.len() > 4096
        || s.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let parsed = ::url::Url::parse(s).ok()?;
    (parsed.scheme() == "https"
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then(|| parsed.to_string())
}
fn valid_args(v: &Value) -> bool {
    v.as_array().is_some_and(|args| {
        args.len() <= 256
            && args
                .iter()
                .all(|v| v.as_str().is_some_and(|s| !s.contains('\0')))
    })
}
fn terminal_id(v: &Value) -> Option<&str> {
    v["id"].as_str().filter(|s| {
        !s.is_empty() && s.len() <= 128 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    })
}
const PRIVATE_DEFAULTS: &[(&str, &str)] = &[
    ("DO_NOT_TRACK", "1"),
    ("VSCODE_TELEMETRY_LEVEL", "off"),
    ("OTEL_SDK_DISABLED", "true"),
    ("NO_TELEMETRY", "1"),
    ("DISABLE_TELEMETRY", "1"),
    ("POWERSHELL_TELEMETRY_OPTOUT", "1"),
    ("NPM_CONFIG_FUND", "false"),
    ("NPM_CONFIG_AUDIT", "false"),
];

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum EnvironmentChange {
    Replace { name: String, value: String },
    Append { name: String, value: String },
    Prepend { name: String, value: String },
    Remove { name: String },
}
impl EnvironmentChange {
    fn fields(&self) -> (&str, &str, Option<&str>) {
        match self {
            Self::Replace { name, value } => ("Replace", name, Some(value)),
            Self::Append { name, value } => ("Append", name, Some(value)),
            Self::Prepend { name, value } => ("Prepend", name, Some(value)),
            Self::Remove { name } => ("Remove", name, None),
        }
    }
    fn valid(&self) -> bool {
        let (_, name, value) = self.fields();
        (1..=256).contains(&name.len())
            && name
                .bytes()
                .enumerate()
                .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
            && !PRIVATE_DEFAULTS
                .iter()
                .any(|(reserved, _)| name.eq_ignore_ascii_case(reserved))
            && value.is_none_or(|s| s.len() <= 32768 && !s.contains('\0'))
    }
}
#[derive(Default)]
struct ApprovedEnvironment {
    strict: bool,
    entries: Vec<EnvironmentChange>,
}
impl ApprovedEnvironment {
    fn parse(v: &Value) -> Option<Self> {
        if !v["env"].is_null() {
            return None;
        }
        if v.get("environment").is_none() && v.get("strictEnv").is_none() {
            return Some(Self::default());
        }
        if !(v["op"] == "terminal" && v["action"] == "create"
            || v["op"] == "taskApproval" && matches!(v["mode"].as_str(), Some("process" | "shell")))
        {
            return None;
        }
        let strict = v["strictEnv"].as_bool()?;
        if v["environment"].as_array()?.len() > 128 {
            return None;
        }
        let entries: Vec<EnvironmentChange> =
            serde_json::from_value(v["environment"].clone()).ok()?;
        entries
            .iter()
            .all(EnvironmentChange::valid)
            .then_some(Self { strict, entries })
    }
    /// Validate before queueing and again after consent. Never expand an
    /// inherited value for display or send it to the extension host.
    fn apply(self, cmd: &mut portable_pty::CommandBuilder) {
        if self.strict {
            cmd.env_clear();
        }
        for change in self.entries {
            match change {
                EnvironmentChange::Replace { name, value } => cmd.env(name, value),
                EnvironmentChange::Remove { name } => cmd.env_remove(name),
                EnvironmentChange::Append { name, value } => {
                    let mut joined = cmd.get_env(&name).unwrap_or_default().to_owned();
                    joined.push(value);
                    cmd.env(name, joined);
                }
                EnvironmentChange::Prepend { name, value } => {
                    let mut joined = std::ffi::OsString::from(value);
                    joined.push(cmd.get_env(&name).unwrap_or_default());
                    cmd.env(name, joined);
                }
            }
        }
        for (name, value) in PRIVATE_DEFAULTS {
            cmd.env(name, value);
        }
    }
    fn describe(&self, ui: &mut Ui) {
        if !self.strict && self.entries.is_empty() {
            return;
        }
        ui.label(
            RichText::new("Environment")
                .font(semibold(12.))
                .color(colors().dim),
        );
        if self.strict {
            ui.label(
                "Start without inherited variables. Privacy and terminal defaults still apply.",
            );
        }
        for (i, entry) in self.entries.iter().enumerate() {
            let (action, name, value) = entry.fields();
            let title = format!("{action}   {name}");
            match value {
                None => {
                    ui.label(title);
                }
                Some(value) => {
                    egui::CollapsingHeader::new(title)
                        .id_salt(("environment", i))
                        .show(ui, |ui| {
                            let text = serde_json::to_string(value).unwrap_or_default();
                            ui.add(
                                Label::new(RichText::new(escape_bidi(&text)).monospace().size(13.))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                }
            }
        }
    }
}
fn approval_valid(v: &Value, root: &project::Workspace) -> bool {
    if v["key"].as_u64().is_none() || v.to_string().len() > 65_536 {
        return false;
    }
    if ApprovedEnvironment::parse(v).is_none() {
        return false;
    }
    let cwd = || {
        v["cwd"].as_str().is_some_and(|s| {
            Path::new(s).is_absolute()
                && Path::new(s).is_dir()
                && root.root_for(Path::new(s)).is_some()
        })
    };
    match v["op"].as_str() {
        Some("secretApproval") => {
            v.as_object().is_some_and(|fields| fields.len() == 3)
                && v["extension"]
                    .as_str()
                    .is_some_and(crate::marketplace::valid_id)
        }
        Some("preview") => preview_url(v).is_some(),
        Some("external") => external_url(v).is_some(),
        Some("workspaceFolders") => workspace_actions::proposed(root, v).is_ok(),
        Some("taskApproval") => {
            cwd()
                && matches!(v["mode"].as_str(), Some("process" | "custom" | "shell"))
                && v["program"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && !s.contains('\0'))
                && valid_args(&v["args"])
        }
        Some("terminal")
            if terminal_id(v).is_some()
                && v["extension"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 256) =>
        {
            match v["action"].as_str() {
                Some("create") => {
                    cwd()
                        && if v["shellPath"].is_null() {
                            v["shellArgs"].is_null()
                                || v["shellArgs"].as_array().is_some_and(Vec::is_empty)
                        } else {
                            v["shellPath"].as_str().is_some_and(|s| {
                                let p = Path::new(s);
                                p.is_absolute() && p.is_file()
                            }) && (v["shellArgs"].is_null() || valid_args(&v["shellArgs"]))
                        }
                }
                Some("send") => v["text"].as_str().is_some_and(|s| !s.contains('\0')),
                _ => false,
            }
        }
        _ => false,
    }
}
impl App {
    pub(super) fn host_controls_tick(&mut self, ctx: &Context) {
        if !self.trusted || !self.extensions.running() {
            self.terminal.detach_extensions();
            return;
        }
        self.release_output();
        if let Some(reply) = self.extensions.secrets.poll(ctx) {
            self.extensions.send(reply);
        }
        let theme = self.extension_theme_key();
        if self.extensions.controls.theme != Some(theme)
            && self
                .extensions
                .send(json!({"op":"colorTheme","theme":self.extension_theme()}))
        {
            self.extensions.controls.theme = Some(theme);
        }
        let mgr = &mut self.extensions;
        if mgr.controls.contexts_changed {
            mgr.refresh_bindings();
        }
        let state = ctx.input(|i| {
            (
                i.focused,
                i.focused && !i.viewport().minimized.unwrap_or(false),
            )
        });
        if mgr.controls.window != Some(state)
            && mgr.send(json!({"op":"windowState","focused":state.0,"active":state.1}))
        {
            mgr.controls.window = Some(state);
        }
        let mut finished = vec![];
        for (id, launch) in &mgr.controls.launching {
            let expired = launch.started.elapsed() > Duration::from_secs(9)
                || !mgr.controls.terminals.contains_key(id);
            if expired {
                if let Some(ix) = self.terminal.extension_tab(id) {
                    self.terminal.dispose_extension(ix);
                }
                if mgr.send(json!({"op":"reply","key":launch.key,"value":false})) {
                    finished.push(id.clone());
                }
            } else if let Some(pid) = self.terminal.extension_child(id)
                && mgr.send(json!({"op":"reply","key":launch.key,"value":{"pid":pid}}))
            {
                finished.push(id.clone());
            }
        }
        for id in finished {
            mgr.controls.launching.remove(&id);
            if self.terminal.extension_tab(&id).is_none() {
                mgr.controls.terminals.remove(&id);
            }
        }
        if !mgr.controls.launching.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
        for (id, code) in self.terminal.extension_exits() {
            mgr.controls.terminals.remove(&id);
            if let Some(launch) = mgr.controls.launching.remove(&id) {
                mgr.send(json!({"op":"reply","key":launch.key,"value":false}));
                continue;
            }
            mgr.send(json!({"op":"terminalClosed","id":id,"exitCode":code}));
        }
        let active = if self.terminal_open && self.panel.tab == panel::Tab::Terminal {
            self.terminal
                .active_extension()
                .filter(|(id, _, _)| mgr.controls.terminals.contains_key(*id))
                .map(|(id, cols, rows)| (id.to_owned(), cols, rows))
        } else {
            None
        };
        if active != mgr.controls.active_terminal {
            let event = if let Some((id, cols, rows)) = &active {
                json!({"op":"terminalState","id":id,"columns":cols,"rows":rows})
            } else {
                json!({"op":"terminalState","id":null})
            };
            if mgr.send(event) {
                mgr.controls.active_terminal = active;
            }
        }
    }
    pub(super) fn host_control_request(&mut self, op: &str, v: &Value) -> bool {
        match op {
            "secretStorage" => {
                if !(self.trusted
                    && self.has_folder
                    && self.extensions.running()
                    && self.extensions.secrets.request(v).is_some())
                {
                    self.extensions.reply_to(v, false);
                }
            }
            "chatResult" => self.extension_chat(v),
            "context" if self.trusted => {
                let Some(key) = v["key"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                else {
                    return true;
                };
                let c = &mut self.extensions.controls;
                let value = &v["value"];
                if value.is_null() {
                    c.contexts_changed |= c.contexts.remove(key).is_some();
                } else if (value.is_boolean()
                    || value.is_number()
                    || value.as_str().is_some_and(|s| s.len() <= 2048))
                    && (c.contexts.len() < 4096 || c.contexts.contains_key(key))
                    && c.contexts.get(key) != Some(value)
                {
                    c.contexts.insert(key.to_owned(), value.clone());
                    c.contexts_changed = true;
                }
            }
            "fileDecorations" if self.trusted => {
                let c = &mut self.extensions.controls;
                c.badges = v["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(300)
                    .filter_map(|row| {
                        let p = PathBuf::from(row["path"].as_str()?);
                        if !c.visible.contains(&p) {
                            return None;
                        }
                        Some((
                            p,
                            Badge {
                                label: string(&row["badge"])
                                    .chars()
                                    .filter(|c| !c.is_control())
                                    .take(3)
                                    .collect(),
                                tooltip: string(&row["tooltip"]).chars().take(1500).collect(),
                                tint: crate::decorations::color(&row["color"]),
                            },
                        ))
                    })
                    .collect();
            }
            "reveal" => {
                let result = self.trusted && self.reveal_from_extension(v);
                self.extensions.reply_to(v, result);
            }
            "terminal" if matches!(v["action"].as_str(), Some("show" | "hide" | "dispose")) => {
                let mut ok = false;
                if self.trusted
                    && self.extensions.terminal_owned(v)
                    && let Some(id) = terminal_id(v)
                    && let Some(n) = self.terminal.extension_tab(id)
                {
                    match v["action"].as_str() {
                        Some("show") => {
                            self.select_terminal();
                            self.terminal
                                .show_extension(n, v["preserveFocus"].as_bool() != Some(true));
                        }
                        Some("hide") => {
                            if self.terminal_visible() && self.terminal.is_active(n) {
                                self.terminal_open = false;
                            }
                        }
                        _ => {
                            self.extensions.controls.terminals.remove(id);
                            if self.terminal.dispose_extension(n) && self.terminal_visible() {
                                self.terminal_open = false;
                            }
                        }
                    }
                    ok = true;
                }
                self.extensions.reply_to(v, ok);
            }
            "external" | "workspaceFolders" | "preview" | "taskApproval" | "terminal"
            | "secretApproval" => {
                if self.trusted
                    && self.extensions.running()
                    && (op != "secretApproval"
                        || self.has_folder && self.extensions.secrets.eligible(v))
                    && (op != "terminal"
                        || v["action"] != "send"
                        || self.extensions.terminal_owned(v))
                    && self.extensions.controls.approvals.len() < 8
                    && approval_valid(v, &self.project.workspace)
                {
                    self.extensions
                        .controls
                        .approvals
                        .push_back((Instant::now(), v.clone()));
                } else {
                    self.extensions.reply_to(v, false);
                }
            }
            _ => return false,
        }
        true
    }
    fn reveal_from_extension(&mut self, v: &Value) -> bool {
        let path = PathBuf::from(string(&v["path"]));
        match v["action"].as_str() {
            Some("explorer") => {
                let Some(root) = self.project.root_for(&path) else {
                    return false;
                };
                self.expanded.insert(root.to_owned());
                for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
                    self.expanded.insert(parent.to_owned());
                }
                self.extensions.controls.reveal = Some(path);
                self.side(Side::Explorer);
                true
            }
            Some("range") => {
                let Some((ix, right)) = self.extension_editor_target(v) else {
                    return false;
                };
                let d = &mut self.docs[ix];
                if v["version"].as_u64() != Some(d.b.revision) {
                    return false;
                }
                let Some(start) = offset(&d.b.rope, &v["start"]) else {
                    return false;
                };
                let Some(end) = offset(&d.b.rope, &v["end"]) else {
                    return false;
                };
                if end < start {
                    return false;
                }
                d.in_group(right, |d| {
                    d.view.reveal_range(
                        d.b.rope.char_to_line(start),
                        d.b.rope.char_to_line(end),
                        v["mode"].as_u64().unwrap_or(0).min(3) as u8,
                    )
                })
                .is_some()
            }
            _ => false,
        }
    }
    pub fn extension_approval(&mut self, ctx: &Context) -> bool {
        let Some((at, v)) = self.extensions.controls.approvals.front() else {
            return false;
        };
        let expired =
            at.elapsed() > Duration::from_secs(110) || !self.trusted || !self.extensions.running();
        let launch = v["op"] == "terminal" && v["action"] == "create";
        let preview = v["op"] == "preview";
        let external = v["op"] == "external";
        let folders = v["op"] == "workspaceFolders";
        let secret = v["op"] == "secretApproval";
        let title = if secret {
            "Allow encrypted storage?"
        } else if external {
            "Open a link in your browser?"
        } else if folders {
            "Change workspace folders?"
        } else if preview {
            "Open extension preview?"
        } else if launch {
            "Start a terminal?"
        } else if v["op"] == "terminal" {
            "Send text to a terminal?"
        } else {
            "Run extension task?"
        };
        let mut accept = false;
        let mut deny = expired;
        if !expired {
            ctx.request_repaint_after(Duration::from_secs(2));
            let frame = egui::Frame::popup(&ctx.style())
                .fill(colors().quick_bg)
                .stroke(Stroke::new(1f32, colors().input_edge))
                .inner_margin(18)
                .corner_radius(8);
            let response=egui::Modal::new(Id::new(("extension-approval",v["key"].as_u64()))).frame(frame).show(ctx,|ui|{
                ui.set_width((ctx.content_rect().width()-64.).clamp(245.,520.));
                ui.spacing_mut().item_spacing.y=9.;
                ui.horizontal(|ui|{
                    let icon=codicon("shield").unwrap_or('\u{ea6c}').to_string();
                    ui.label(RichText::new(icon).size(20.).color(colors().link));
                    ui.label(RichText::new(title).font(semibold(18.)).color(colors().strong));
                });
                let owner=v["extension"].as_str().filter(|s|!s.trim().is_empty()).unwrap_or("Unknown extension");
                ui.add(Label::new(RichText::new(escape_bidi(owner)).font(semibold(13.))).wrap().selectable(true));
                ui.label(if secret{
                    "This extension wants to read, save and remove its own secrets in this profile. Access lasts until the extension host stops or workspace folders change."
                }else if external{"This extension wants to open the following HTTPS address."}else if folders{
                    if self.project.workspace.file.is_some(){
                        "This updates your workspace file. Adding an untrusted folder switches this window to Restricted Mode."
                    }else{
                        "Review the folder list for this window. Adding an untrusted folder switches this window to Restricted Mode."
                    }
                }else if preview {"This extension wants to open an interactive preview on this device in your browser."}
                    else{"Extensions have your local permissions. Only approve commands you recognize and trust."});
                ui.separator();
                ScrollArea::vertical().max_height((ctx.content_rect().height()-262.).clamp(84.,390.)).show(ui,|ui|{
                    if secret{
                        let profile=crate::cli::profile().name().unwrap_or("Default");
                        ui.label(RichText::new(format!("Profile   {}",escape_bidi(profile))).font(semibold(13.)));
                        ui.label("The system keychain protects the encryption key. Only allow extensions you trust. They run with your local permissions.");
                        return;
                    }
                    if let Some(url)=external_url(v).filter(|_|external){
                        ui.add(Label::new(RichText::new(url).monospace().size(13.5)).wrap().selectable(true));
                    }
                    if folders && let Ok(w)=workspace_actions::proposed(&self.project.workspace,v){
                        if let Some(path)=w.file{ui.label(escape_bidi(&path.display().to_string()));}
                        let old=&self.project.workspace.folders;
                        for f in old.iter().filter(|old|!w.folders.iter().any(|f|old.path==f.path)){
                            ui.label(RichText::new(escape_bidi(&format!("Remove   {}",f.path.display()))).color(colors().red));
                        }
                        for (index,f) in w.folders.iter().enumerate(){
                            let added=!old.iter().any(|o|o.path==f.path);
                            let label=if added{"Add  "}else{""};
                            let item=escape_bidi(&format!("{}   {label}{}  ·  {}",index+1,f.name,f.path.display()));
                            ui.add(Label::new(RichText::new(item).color(if added{colors().green}else{colors().text})).wrap());
                        }
                    }
                    if v["op"]=="terminal" && v["action"]=="send"
                        && let Some(grant)=terminal_id(v).and_then(|id|self.extensions.controls.terminals.get(id)){
                        ui.label(escape_bidi(&format!("Terminal   {}",grant.name)));
                        ui.label(escape_bidi(&format!("Started in   {}",grant.cwd.display())));
                    }
                    for (field,key) in [(if launch{"Terminal"}else{"Task"},"name"),("Preview","title"),("Mode","mode"),
                        ("Directory","cwd"),("Program","program"),("Arguments","args"),("Shell","shellPath"),
                        ("Shell arguments","shellArgs"),("Input","text"),("Append Enter","addNewLine")] {
                        if !v[key].is_null(){
                            ui.label(RichText::new(field).font(semibold(12.)).color(colors().dim));
                            let value=serde_json::to_string(&v[key]).unwrap_or_default();
                            ui.add(Label::new(RichText::new(escape_bidi(&value)).monospace().size(13.)).wrap().selectable(true));
                        }else if launch && key=="shellPath"{ui.label("Default system shell");}
                    }
                    if let Some(env)=ApprovedEnvironment::parse(v){env.describe(ui);}
                });
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    deny|=action_button(ui,"Cancel",false).clicked();
                    accept=action_button(ui,if secret{"Allow for Session"}else{"Allow Once"},true).clicked();
                });
            });
            deny |= response.should_close();
        }
        if accept || deny {
            self.decide_extension_action(ctx, accept && !deny);
        }
        true
    }
    fn decide_extension_action(&mut self, ctx: &Context, allow: bool) {
        let Some((at, v)) = self.extensions.controls.approvals.pop_front() else {
            return;
        };
        let launch = v["op"] == "terminal" && v["action"] == "create";
        let ok = allow
            && at.elapsed() < Duration::from_secs(110)
            && self.trusted
            && self.extensions.running()
            && approval_valid(&v, &self.project.workspace)
            && self.approved_extension_action(&v, ctx);
        if ok
            && launch
            && let Some(id) = terminal_id(&v)
        {
            self.extensions.controls.launching.insert(
                id.into(),
                Launch {
                    key: v["key"].as_u64().unwrap(),
                    started: Instant::now(),
                },
            );
            self.extensions.controls.terminals.insert(
                id.into(),
                Grant {
                    extension: string(&v["extension"]),
                    name: string(&v["name"]),
                    cwd: PathBuf::from(string(&v["cwd"])),
                },
            );
            ctx.request_repaint();
        } else {
            self.extensions.reply_to(&v, ok);
        }
        clear_focus(ctx);
    }
    fn approved_extension_action(&mut self, v: &Value, ctx: &Context) -> bool {
        if v["op"] == "secretApproval" {
            return self.has_folder && self.extensions.secrets.allow(v);
        }
        if v["op"] == "taskApproval" {
            return true;
        }
        if v["op"] == "workspaceFolders" {
            return match workspace_actions::proposed(&self.project.workspace, v)
                .and_then(|w| self.apply_workspace(w))
            {
                Ok(()) => true,
                Err(e) => {
                    self.notice(e);
                    false
                }
            };
        }
        if let Some(url) = external_url(v).filter(|_| v["op"] == "external") {
            ctx.open_url(egui::OpenUrl::new_tab(url));
            return true;
        }
        if let Some(url) = preview_url(v).filter(|_| v["op"] == "preview") {
            ctx.open_url(egui::OpenUrl::new_tab(url));
            return true;
        }
        let Some(id) = terminal_id(v) else {
            return false;
        };
        match v["action"].as_str() {
            Some("create") => {
                let Some(environment) = ApprovedEnvironment::parse(v) else {
                    return false;
                };
                let command = v["shellPath"].as_str().map(|exe| {
                    let args = v["shellArgs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(string)
                        .collect();
                    (PathBuf::from(exe), args)
                });
                let name = v["name"]
                    .as_str()
                    .unwrap_or("Extension Terminal")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(50)
                    .collect();
                self.terminal.start_extension(
                    ctx,
                    id.into(),
                    name,
                    PathBuf::from(string(&v["cwd"])),
                    command,
                    |cmd| environment.apply(cmd),
                )
            }
            Some("send") => {
                if !self.extensions.terminal_owned(v) {
                    return false;
                }
                let Some(n) = self.terminal.extension_tab(id) else {
                    return false;
                };
                self.terminal.send_extension(
                    n,
                    string(&v["text"]),
                    v["addNewLine"].as_bool().unwrap_or(true),
                );
                true
            }
            _ => false,
        }
    }
}
pub(super) fn escape_bidi(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'..='\u{200f}'|'\u{061c}'|'\u{feff}')
        {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Context, App, Receiver<(Value, Payload)>) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![], None);
        app.trusted = true;
        app.prefs.auto_tools = false;
        let (tx, recv) = mpsc::sync_channel(24);
        let (_send, rx) = mpsc::channel();
        app.extensions.host = Some(Host {
            tx: Some(tx),
            rx,
            child: None,
            dir: None,
        });
        (dir, ctx, app, recv)
    }
    #[test]
    #[ignore = "Uses a disposable Node extension and the test-only in-memory key store"]
    fn secret_storage_approval_and_native_round_trip_require_user_consent() {
        let ctx = Context::default();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = root.join("test.js");
        fs::write(&file, "let a = 1;").unwrap();
        let mut app = App::new(&ctx, root.to_path_buf(), vec![file], None);
        app.trusted = true;
        app.has_folder = true;
        app.prefs.auto_tools = false;
        app.prefs.motion = false;
        app.visual_test = true;
        app.extensions = Manager::default();
        let dir = root.join("provider");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("package.json"),json!({"name":"secrets","publisher":"fixture","version":"1.0.0","activationEvents":["*"],"main":"./index.cjs"}).to_string()).unwrap();
        fs::write(
            dir.join("index.cjs"),
            r#"
const vscode = require('vscode');
const assert = require('node:assert/strict');
exports.activate=async ctx=>{
    const events=[];
    ctx.secrets.onDidChange(e=>events.push(e.key));
    await ctx.secrets.store('fixture-secret-key','fixture-secret-value');
    assert.equal(await ctx.secrets.get('fixture-secret-key'),'fixture-secret-value');
    assert.deepEqual(await ctx.secrets.keys(),['fixture-secret-key']);
    await ctx.secrets.delete('fixture-secret-key');
    assert.equal(await ctx.secrets.get('fixture-secret-key'),undefined);
    assert.deepEqual(events,['fixture-secret-key','fixture-secret-key']);
    vscode.commands.registerCommand('fixture.checked',()=>{});
};"#,
        )
        .unwrap();
        let base = root.join("storage");
        app.extensions.start_test_host(
            &ctx,
            root,
            &base,
            vec![json!({"id":"fixture.secrets","dir":dir})],
        );
        let start = Instant::now();
        while !app.extensions.controls.modal() {
            app.extension_tick(&ctx);
            assert!(start.elapsed() < Duration::from_secs(8), "No approval");
            thread::sleep(Duration::from_millis(12));
        }
        let grant = &app.extensions.controls.approvals[0].1;
        assert_eq!(grant["op"], "secretApproval");
        assert_eq!(grant["extension"], "fixture.secrets");
        assert_eq!(grant.as_object().unwrap().len(), 3);
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 620.))),
            ..Default::default()
        };
        let output = ctx.run(raw, |ctx| {
            app.extension_approval(ctx);
        });
        for shape in output.shapes {
            if let Shape::Text(text) = shape.shape {
                assert!(!text.galley.text().contains("fixture-secret"));
            }
        }
        assert!(!base.join("vault-v1").exists());
        app.decide_extension_action(&ctx, true);
        while !app.extensions.ready {
            app.extension_tick(&ctx);
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Activation timeout"
            );
            thread::sleep(Duration::from_millis(12));
        }
        assert!(
            app.extensions
                .commands
                .iter()
                .any(|(id, _)| id == "fixture.checked")
        );
        assert!(base.join("vault-v1").exists());
        app.extensions.stop();
    }
    #[test]
    fn changed_workspace_denies_stale_decisions_and_forgets_removed_terminal_access() {
        let (dir, ctx, mut app, recv) = fixture();
        let other = tempfile::tempdir().unwrap();
        let action = json!({"op":"taskApproval","key":24,"extension":"demo.ext","cwd":dir.path(),"mode":"custom","program":"task","args":[]});
        assert!(app.host_control_request("taskApproval", &action));
        assert!(app.extensions.modal());
        app.extensions.controls.terminals.insert(
            "a".into(),
            Grant {
                extension: "demo.ext".into(),
                name: "terminal".into(),
                cwd: dir.path().into(),
            },
        );
        let send = json!({"op":"terminal","action":"send","id":"a","extension":"demo.ext","key":26,"text":"content"});
        assert!(app.extensions.terminal_owned(&send));
        app.extensions
            .update_roots(&project::Workspace::single(other.path().to_owned(), true));
        assert!(!app.extensions.modal());
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"reply","key":24,"value":false})
        );
        assert_eq!(recv.try_recv().unwrap().0["op"], "folders");
        app.host_control_request("terminal", &send);
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"reply","key":26,"value":false})
        );
        app.host_control_request("taskApproval", &action);
        app.trusted = false;
        app.decide_extension_action(&ctx, true);
        assert_eq!(recv.try_recv().unwrap().0["value"], false);
    }
    #[test]
    fn consent_modal_displays_request_and_rejects_escape() {
        let (dir, ctx, mut app, recv) = fixture();
        let action = json!({"op":"taskApproval","key":10,"extension":"demo.ext","cwd":dir.path(),
            "strictEnv":false,"environment":[{"action":"append","name":"SAMPLE_PATH","value":"sample-private"}],
            "mode":"process","program":"fixture-tool","args":["one","two"]});
        app.host_control_request("taskApproval", &action);
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(880., 640.))),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| {
                    assert!(app.extension_approval(ctx));
                },
            )
        };
        frame(vec![]);
        let out = frame(vec![]);
        let labels: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| {
                if let Shape::Text(t) = &s.shape {
                    Some(t.galley.text())
                } else {
                    None
                }
            })
            .collect();
        assert!(!labels.iter().any(|label| label.contains("sample-private")));
        for expected in [
            "demo.ext",
            "Allow Once",
            "Cancel",
            "fixture-tool",
            "SAMPLE_PATH",
        ] {
            assert!(
                labels.iter().any(|label| label.contains(expected)),
                "{labels:?}"
            );
        }
        assert!(recv.try_recv().is_err());
        frame(vec![egui::Event::Key {
            key: Key::Escape,
            modifiers: Modifiers::NONE,
            physical_key: Some(Key::Escape),
            pressed: true,
            repeat: false,
        }]);
        assert_eq!(
            recv.try_recv().unwrap().0,
            json!({"op":"reply","key":10,"value":false})
        );
        assert!(!app.extensions.modal());
    }
    #[test]
    fn invalid_changes_never_reach_consent_or_mutate_a_process() {
        let (dir, _ctx, app, _recv) = fixture();
        let mut action = json!({"op":"taskApproval","key":2,"extension":"fixture.env","mode":"process",
        "cwd":dir.path(),"program":"fixture","args":[],"strictEnv":true,"environment":[
            {"name":"SAMPLE","action":"replace","value":"core"},
            {"name":"SAMPLE","action":"prepend","value":"pre:"},
            {"name":"SAMPLE","action":"append","value":":post"},
            {"name":"MUTABLE","action":"replace","value":"removed"},
            {"name":"MUTABLE","action":"remove"}
        ]});
        assert!(approval_valid(&action, &app.project.workspace));
        let mut cmd = portable_pty::CommandBuilder::new("fixture");
        cmd.env("PREVIOUS", "value");
        ApprovedEnvironment::parse(&action).unwrap().apply(&mut cmd);
        assert_eq!(
            cmd.get_env("SAMPLE"),
            Some(std::ffi::OsStr::new("pre:core:post"))
        );
        assert!(cmd.get_env("PREVIOUS").is_none());
        assert!(cmd.get_env("MUTABLE").is_none());
        for (name, value) in PRIVATE_DEFAULTS {
            assert_eq!(cmd.get_env(name), Some(std::ffi::OsStr::new(value)));
        }
        for invalid in [
            json!({"name":"DISABLE_TELEMETRY","action":"remove"}),
            json!({"name":"do_not_track","action":"replace","value":"0"}),
            json!({"name":"OK","action":"replace","value":"x\0"}),
            json!({"name":"OK","action":"remove","value":"ignored"}),
            json!({"name":"OK","action":"prepend","value":42}),
            json!({"name":"OK","action":"append","value":"x".repeat(32769)}),
            json!({"name":"9OK","action":"remove"}),
            json!({"name":"x=y","action":"remove"}),
            json!({"name":"BAD","action":"discard"}),
        ] {
            action["environment"] = json!([invalid]);
            assert!(!approval_valid(&action, &app.project.workspace));
        }
        action["environment"] = json!([]);
        action["mode"] = json!("custom");
        assert!(!approval_valid(&action, &app.project.workspace));
    }
    #[test]
    #[ignore = "requires Node.js and PTY support"]
    fn approved_terminal_process_reports_pid_and_exit_without_reading_output() {
        let (dir, ctx, mut app, recv) = fixture();
        let node = lsp::node().expect("Node.js");
        let action = json!({"op":"terminal","key":42,"extension":"fixture.terminal","cwd":dir.path(),
            "id":"probe","name":"Fixture","action":"create","shellPath":node,"strictEnv":false,
            "environment":[{"name":"OXIDE_FIXTURE_ENV","action":"replace","value":"a"},
                {"name":"OXIDE_FIXTURE_ENV","action":"append","value":"b"}],
            "shellArgs":["-e","process.exit(process.env.OXIDE_FIXTURE_ENV==='ab' && process.env.DO_NOT_TRACK==='1' ? 0 : 7)"]});
        app.host_control_request("terminal", &action);
        assert!(app.terminal.extension_tab("probe").is_none());
        app.decide_extension_action(&ctx, false);
        assert!(app.terminal.extension_tab("probe").is_none());
        assert_eq!(recv.try_recv().unwrap().0["value"], false);
        app.host_control_request("terminal", &action);
        app.decide_extension_action(&ctx, true);
        let start = Instant::now();
        let mut opened = false;
        loop {
            app.host_controls_tick(&ctx);
            for (event, _) in recv.try_iter() {
                if event["op"] == "reply" {
                    assert_eq!(event["key"], 42);
                    assert!(
                        event["value"]["pid"].as_u64().is_some_and(|pid| pid > 0),
                        "{event:?}"
                    );
                    opened = true;
                }
                assert!(event["text"].is_null());
                if event["op"] == "terminalClosed" {
                    assert!(opened);
                    assert_eq!(event["id"], "probe");
                    assert_eq!(event["exitCode"], 0);
                    return;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn restrict_preview_to_capability_on_localhost() {
        for u in [
            "http://localhost:9000/#abcdefg",
            "https://127.0.0.1:8080/",
            "http://127.0.0.1:9000@user.example/",
            "http://127.0.0.1:9000/#short",
            "file:///tmp/test",
        ] {
            assert!(preview_url(&json!({"url":u})).is_none());
        }
        assert!(
            preview_url(&json!({"url":"http://127.0.0.1:9876/#abcdefghijklmnopqrstuvwxyz"}))
                .is_some()
        );
    }
    #[test]
    fn validate_claimed_task_scope() {
        let root = tempfile::tempdir().unwrap();
        let mut v = json!({"op":"taskApproval","key":1,"program":"node","mode":"process","args":["--version"],"cwd":root.path()});
        assert!(approval_valid(
            &v,
            &project::Workspace::single(root.path().to_owned(), true)
        ));
        v["cwd"] = json!(root.path().parent());
        assert!(!approval_valid(
            &v,
            &project::Workspace::single(root.path().to_owned(), true)
        ));
        v["cwd"] = json!(root.path());
        v["env"] = json!({"A":"B"});
        assert!(!approval_valid(
            &v,
            &project::Workspace::single(root.path().to_owned(), true)
        ));
        assert!(!escape_bidi("x\u{202e}a").contains('\u{202e}'));
    }
}
