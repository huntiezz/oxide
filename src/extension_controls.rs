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
fn approval_valid(v: &Value, root: &project::Workspace) -> bool {
    if v["key"].as_u64().is_none() || v.to_string().len() > 65_536 {
        return false;
    }
    if !v["env"].is_null() || v["strictEnv"].as_bool() == Some(true) {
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
            "external" | "workspaceFolders" | "preview" | "taskApproval" | "terminal" => {
                if self.trusted
                    && self.extensions.running()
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
                let Some((ix,right)) = self.extension_editor_target(v) else {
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
                d.in_group(right,|d|d.view.reveal_range(
                    d.b.rope.char_to_line(start),
                    d.b.rope.char_to_line(end),
                    v["mode"].as_u64().unwrap_or(0).min(3) as u8,
                )).is_some()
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
        let title = if external {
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
                ui.label(if external{"This extension wants to open the following HTTPS address."}else if folders{
                    if self.project.workspace.file.is_some(){
                        "This updates your workspace file. Adding an untrusted folder switches this window to Restricted Mode."
                    }else{
                        "Review the folder list for this window. Adding an untrusted folder switches this window to Restricted Mode."
                    }
                }else if preview {"This extension wants to open an interactive preview on this device in your browser."}
                    else{"Extensions have your local permissions. Only approve commands you recognize and trust."});
                ui.separator();
                ScrollArea::vertical().max_height((ctx.content_rect().height()-262.).clamp(84.,390.)).show(ui,|ui|{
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
                });
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    deny|=action_button(ui,"Cancel",false).clicked();
                    accept=action_button(ui,"Allow Once",true).clicked();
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
        for expected in ["demo.ext", "Allow Once", "Cancel", "fixture-tool"] {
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
    #[ignore = "requires Node.js and PTY support"]
    fn approved_terminal_process_reports_pid_and_exit_without_reading_output() {
        let (dir, ctx, mut app, recv) = fixture();
        let node = lsp::node().expect("Node.js");
        let action = json!({"op":"terminal","key":42,"extension":"fixture.terminal","cwd":dir.path(),
            "id":"probe","name":"Fixture","action":"create","shellPath":node,"shellArgs":["--version"]});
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
