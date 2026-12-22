//! Native chat workbench. Nothing connects on startup. Launch approval is
//! separate from registry browsing, configuration and the agent's own prompts.
use super::*;
use agent_install::{Connection, Settings as Connections};
use icons as i;
use registry::{Kind, Skill};
use registry_ui::{Catalog, Intent, button};
use serde_json::{Value, json};
use std::collections::VecDeque;
#[path = "agent_chat.rs"]
mod chat;
#[path = "agent_permissions.rs"]
mod permissions;

struct Launch {
    connection: Connection,
    prompt: bool,
    resume: Option<String>,
}
struct History {
    connection: Connection,
    id: String,
    title: String,
}
#[derive(Default)]
pub(super) struct Hub {
    pub chat: bool,
    catalog: Catalog,
    config: Connections,
    loaded: bool,
    settings_error: Option<String>,
    skills: Vec<Skill>,
    mcp: mcp_ui::Panel,
    client: Option<acp::Client>,
    connected: Option<Connection>,
    launch: Option<Launch>,
    review: Option<permissions::Review>,
    history: VecDeque<History>,
    transcript: acp::Conversation,
    input: String,
    attachments: Vec<(String, String)>,
    pending: bool,
    focus: bool,
    turn: u64,
    section: u64,
    extension_mode: bool,
    extension_busy: bool,
    tools: HashMap<String, (String, String)>,
    problem: String,
    last_status: String,
    peek: Option<usize>,
}
impl Hub {
    #[cfg(feature = "visual-tests")]
    pub fn loaded_catalog(&self) -> bool {
        self.catalog.loaded_catalog()
    }
    pub fn modal(&self) -> bool {
        self.catalog.open
            || self.launch.is_some()
            || self.mcp.is_open()
            || self.peek.is_some()
            || self
                .client
                .as_ref()
                .is_some_and(|c| !c.permissions.is_empty())
    }
    fn discover(&mut self, workspace: Option<&Path>) {
        self.skills = registry::discover(workspace);
    }
    fn load(&mut self, workspace: Option<&Path>) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        match Connections::load() {
            Ok(c) => self.config = c,
            Err(e) => {
                self.problem = e.clone();
                self.settings_error = Some(e);
            }
        }
        self.discover(workspace);
    }
    fn attach(&mut self, label: String, body: String) {
        if body.trim().is_empty() {
            self.problem = "There is no text to attach.".into();
            return;
        }
        if self.attachments.len() >= 16
            || self.attachments.iter().map(|(_, b)| b.len()).sum::<usize>() + body.len()
                > 900 * 1024
        {
            self.problem = "Attachments are limited to 16 items and 900 KiB per message.".into();
            return;
        }
        if !self
            .attachments
            .iter()
            .any(|(l, b)| *l == label && *b == body)
        {
            self.attachments.push((label, body));
        }
        self.focus = true;
        self.problem.clear();
    }
    fn disconnect(&mut self) {
        if let (Some(client), Some(connection)) = (self.client.take(), self.connected.take())
            && client.can_load
            && let Some(id) = client.session
        {
            let title = self
                .transcript
                .entries
                .iter()
                .find(|e| e.label == "You")
                .map(|e| {
                    e.text
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(50)
                        .collect::<String>()
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "New Chat".into());
            self.history
                .retain(|entry| entry.id != id || entry.connection.item.id != connection.item.id);
            self.history.push_front(History {
                connection,
                id,
                title,
            });
            self.history.truncate(20);
        }
        self.review = None;
        self.tools.clear();
        self.last_status.clear();
        self.pending = false;
    }
    fn connect(&mut self, ctx: &Context, launch: Launch, root: &Path) -> Result<(), String> {
        let c = launch.connection;
        c.validate()?;
        if c.item.kind == Kind::Mcp {
            return self
                .mcp
                .connect(ctx, c.item.name.clone(), c.mcp_target(root)?);
        }
        if c.item.kind != Kind::Agent {
            return Err("Select an agent to start a conversation.".into());
        }
        let servers = self
            .config
            .attached()
            .map(Connection::acp_server)
            .collect::<Result<Vec<_>, _>>()?;
        let command = c.command(root)?;
        let client = acp::Client::start(
            ctx,
            c.item.name.clone(),
            command,
            root.to_owned(),
            servers,
            launch.resume,
        )?;
        self.disconnect();
        self.transcript = Default::default();
        self.config.selected = Some(c.item.id.clone());
        if !cfg!(test)
            && let Err(e) = self.config.save()
        {
            self.problem = e;
        }
        self.connected = Some(c);
        self.client = Some(client);
        self.extension_mode = false;
        self.pending = launch.prompt;
        self.turn += 1;
        self.focus = true;
        Ok(())
    }
    fn prepared(&self) -> Result<String, String> {
        let input = self.input.trim();
        if input.is_empty() {
            return Err("Enter a prompt before sending.".into());
        }
        let mut prompt = input.to_owned();
        for (label, body) in &self.attachments {
            prompt.push_str(&format!("\n\n--- {label} ---\n{body}"));
        }
        if prompt.len() > 1024 * 1024 {
            return Err("Remove some context to keep the request under 1 MiB.".into());
        }
        Ok(prompt)
    }
    fn submit(&mut self) -> Result<(), String> {
        let body = self.prepared()?;
        let agent = self.client.as_mut().ok_or("Select an agent first.")?;
        agent.prompt(&body)?;
        self.turn += 1;
        self.section = 0;
        self.tools.clear();
        self.problem.clear();
        self.last_status.clear();
        let mut display = self.input.trim().to_owned();
        for (label, _) in &self.attachments {
            display.push_str(&format!("\n+ {label}"));
        }
        self.transcript.push("You", display);
        self.input.clear();
        self.attachments.clear();
        self.focus = true;
        Ok(())
    }
    fn event(&mut self, event: acp::Event) {
        use acp::Event::*;
        match event {
            Message { role, text } => {
                let mut key = format!("acp/{}/{}/{}", self.turn, self.section, role);
                // A server can replay several user/assistant messages on load.
                if self
                    .transcript
                    .entries
                    .back()
                    .is_some_and(|l| l.key != key && !l.key.is_empty())
                {
                    self.section += 1;
                    key = format!("acp/{}/{}/{}", self.turn, self.section, role);
                }
                self.transcript.upsert(key, role, text, false, true);
            }
            Tool {
                id,
                title,
                status,
                detail,
            } => {
                if self.tools.len() > 256 {
                    self.tools.clear();
                }
                let (name, body) = self.tools.entry(id.clone()).or_default();
                if !title.is_empty() {
                    *name = title;
                }
                if !detail.is_empty() {
                    *body = detail;
                }
                let name = if name.is_empty() {
                    "Tool"
                } else {
                    name.as_str()
                };
                let label = if status.is_empty() {
                    name.into()
                } else {
                    format!("{name}  ·  {status}")
                };
                self.transcript.upsert(
                    format!("tool/{}/{id}", self.turn),
                    label,
                    body.clone(),
                    true,
                    false,
                );
            }
            Plan(text) => self.transcript.upsert(
                format!("plan/{}", self.turn),
                "Plan".into(),
                text,
                true,
                false,
            ),
            Status(s) => self.last_status = s,
            Failed(s) => {
                self.problem = s;
                self.pending = false;
            }
            Done(reason) => {
                self.last_status = match reason.as_str() {
                    "end_turn" => String::new(),
                    "cancelled" => "Stopped".into(),
                    _ => reason.replace('_', " "),
                };
                self.review = None;
                self.pending = false;
            }
            Ready => {
                if std::mem::take(&mut self.pending)
                    && let Err(e) = self.submit()
                {
                    self.problem = e;
                }
            }
            Closed => {
                self.review = None;
                self.last_status = "Disconnected".into();
                self.pending = false;
            }
        }
    }
    fn poll(&mut self, ctx: &Context, root: Option<&Path>) {
        if self.catalog.poll(ctx) {
            self.discover(root);
        }
        self.mcp.poll();
        if let Some(client) = &mut self.client
            && !client.closed
        {
            for event in client.poll(ctx) {
                self.event(event);
            }
        }
    }
}
impl App {
    pub fn agent_tick(&mut self, ctx: &Context) {
        let root = (self.trusted && self.has_folder).then_some(self.project.root.as_path());
        self.agents.poll(ctx, root);
    }
    fn load_agents(&mut self) {
        if self.visual_test || cfg!(test) {
            self.agents.loaded = true;
            return;
        }
        let root = (self.trusted && self.has_folder).then_some(self.project.root.as_path());
        self.agents.load(root);
    }
    pub fn open_chat(&mut self, with_context: bool) {
        self.load_agents();
        self.right_bar = true;
        self.zen = false;
        self.agents.chat = true;
        self.agents.focus = true;
        if with_context {
            self.attach_editor();
        }
    }
    fn attach_editor(&mut self) {
        let d = self.doc();
        if self.welcome || self.extensions.selected.is_some() {
            self.agents.problem = "Open a file or select code to attach.".into();
            return;
        }
        if d.b.primary().is_empty() {
            if d.b.rope.len_bytes() > 900 * 1024 {
                self.agents.problem = "Select a smaller section of this file.".into();
                return;
            }
            self.agents.attach(d.title.clone(), d.b.text());
        } else {
            let range = d.b.primary();
            let start = d.b.rope.char_to_line(range.anchor.min(range.head)) + 1;
            let end = d.b.rope.char_to_line(range.anchor.max(range.head)) + 1;
            self.agents
                .attach(format!("{}  L{start}–{end}", d.title), d.b.selected_text());
        }
    }
    pub fn open_registry(&mut self, ctx: &Context, kind: Kind, installed: bool) {
        self.load_agents();
        if let Some(e) = &self.agents.settings_error {
            self.notice(e.clone());
            self.agents.loaded = false;
            return;
        }
        if kind == Kind::Skill && !cfg!(test) && !self.visual_test {
            self.agents
                .discover((self.trusted && self.has_folder).then_some(self.project.root.as_path()));
        }
        self.agents.catalog.open(ctx, kind, installed);
    }
    pub fn show_mcp(&mut self, ctx: &Context) {
        if self.agents.mcp.connected() {
            self.agents.mcp.reopen();
        } else {
            self.open_registry(ctx, Kind::Mcp, true);
        }
    }
    fn request_launch(&mut self, connection: Connection, prompt: bool, resume: Option<String>) {
        if !self.has_folder {
            self.notice("Open a folder before starting an agent or MCP server.");
            return;
        }
        if !self.trusted {
            self.trust_dialog = true;
            return;
        }
        if connection.item.kind == Kind::Agent {
            self.open_chat(false);
        }
        self.agents.problem.clear();
        self.agents.launch = Some(Launch {
            connection,
            prompt,
            resume,
        });
    }
    fn send_prompt(&mut self, ctx: &Context) {
        if !self.trusted || !self.has_folder {
            if !self.has_folder {
                self.agents.problem = "Open a project folder to start a chat.".into();
            } else {
                self.trust_dialog = true;
            }
            return;
        }
        let hub = &mut self.agents;
        if hub.extension_mode {
            match hub.prepared() {
                Ok(text) => {
                    if self
                        .extensions
                        .send(json!({"op":"command","id":"oxide.chat.ask","args":[text]}))
                    {
                        hub.problem.clear();
                        hub.input.clear();
                        hub.attachments.clear();
                        hub.focus = true;
                    } else {
                        hub.problem = "Extension host unavailable.".into();
                    }
                }
                Err(e) => hub.problem = e,
            }
        } else if hub.client.as_ref().is_some_and(|c| !c.closed) {
            if let Err(e) = hub.submit() {
                hub.problem = e;
            }
        } else if let Some(agent) = hub.config.selected().cloned() {
            self.request_launch(agent, true, None);
        } else {
            self.open_registry(ctx, Kind::Agent, false);
        }
    }
    pub fn extension_chat(&mut self, v: &Value) {
        if !self.trusted || !self.extensions.running() {
            return;
        }
        let (Some(turn), Some(text), Some(extension)) = (
            v["turn"].as_str(),
            v["text"].as_str(),
            v["extension"].as_str(),
        ) else {
            return;
        };
        let user = v["role"] == "user";
        if (!user && v["role"] != "assistant")
            || turn.len() > 128
            || extension.len() > 192
            || text.len() > 2 * 1024 * 1024
        {
            return;
        }
        if user {
            self.open_chat(false);
            self.agents.extension_mode = true;
        }
        self.agents.extension_busy = user || v["done"] != true;
        let label = if user { "You".into() } else { extension.into() };
        self.agents.transcript.upsert(
            format!("extension/{extension}/{turn}/{user}"),
            label,
            text.to_owned(),
            false,
            false,
        );
    }
}

impl App {
    pub fn agent_dialogs(&mut self, ctx: &Context) {
        if self.agents.catalog.open {
            let hub = &mut self.agents;
            match hub.catalog.show(ctx, &mut hub.config, &hub.skills) {
                Some(Intent::Connect(c)) => self.request_launch(*c, false, None),
                Some(Intent::Attach(title, text)) => {
                    self.open_chat(false);
                    self.agents.attach(title, text);
                }
                Some(Intent::RefreshSkills) => hub.discover(
                    (self.trusted && self.has_folder).then_some(self.project.root.as_path()),
                ),
                None => {}
            }
            return;
        }
        if self.agents.mcp.is_open() {
            if let Some(text) = self.agents.mcp.show(ctx) {
                self.open_chat(false);
                self.agents.attach("MCP result".into(), text);
            }
            return;
        }
        if let Some(index) = self.agents.peek {
            if let Some((name, body)) = self.agents.attachments.get(index) {
                let mut close = false;
                let response = egui::Modal::new(Id::new("context-preview")).show(ctx, |ui| {
                    ui.set_width((ctx.content_rect().width() - 60.).min(690.));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).font(semibold(16.)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close = btn(ui, i::CLOSE, "Close")
                        });
                    });
                    ui.separator();
                    let mut text = body.as_str();
                    egui::ScrollArea::both()
                        .max_height(ctx.content_rect().height() * 0.61)
                        .show(ui, |ui| {
                            ui.add(
                                TextEdit::multiline(&mut text)
                                    .font(TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(1),
                            );
                        });
                });
                if response.should_close() || close {
                    self.agents.peek = None;
                }
            } else {
                self.agents.peek = None;
            }
            return;
        }
        if let Some(launch) = self.agents.launch.as_ref() {
            let mut accept = false;
            let mut cancel = false;
            let c = &launch.connection;
            let agent = c.item.kind == Kind::Agent;
            let response=egui::Modal::new(Id::new("agent-launch")).show(ctx,|ui|{
                ui.set_width((ctx.content_rect().width()-68.).clamp(227.,545.));
                ui.spacing_mut().item_spacing.y=9.;
                ui.horizontal(|ui|{
                    registry_ui::logo(ui,self.agents.catalog.texture(&c.item),c.item.kind,38.);
                    ui.label(RichText::new(format!("Connect to {}?",c.item.name)).font(semibold(17.)));
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height((ctx.content_rect().height()-190.).clamp(110.,560.)).show(ui,|ui|{
                    if matches!(c.item.source,registry::Source::Http{..}){
                        ui.label("The server receives the requests and environment headers you choose to send.");
                    }else{
                        ui.label("Third-party processes run with your user permissions. They may read or change files and contact external services. Package runners may download dependencies.");
                        ui.weak("Working directory");
                        ui.monospace(self.project.root.display().to_string());
                    }
                    let render=|ui:&mut Ui,entry:&Connection|{
                        ui.add(Label::new(RichText::new(permissions::clean(&entry.label())).monospace().size(13.)).wrap());
                        for (key,name) in &entry.variables{
                            if !name.is_empty(){ui.weak(format!("{key}  ←  {name}"));}
                        }
                    };
                    ui.weak(if matches!(c.item.source,registry::Source::Http{..}){"Server"}else{"Command"});
                    render(ui,c);
                    if agent && self.agents.config.attached().next().is_some(){
                        ui.separator();
                        ui.label("This agent will also receive these MCP server settings and the values of any mapped environment variables.");
                        for server in self.agents.config.attached(){ui.strong(&server.item.name);render(ui,server);}
                    }
                    if launch.resume.is_some(){ui.label("Resume this previous conversation.");}
                    if launch.prompt {
                        ui.separator();
                        ui.label("Send this prompt after connecting");
                        if let Ok(prompt)=self.agents.prepared(){ui.label(prompt);}
                    }
                });
                ui.separator();
                ui.horizontal(|ui|{
                    if ui.button("Cancel").clicked(){cancel=true;}
                    if button(ui,if launch.prompt{"Connect and Send"}else{"Connect"}){accept=true;}
                });
            });
            if response.should_close() || cancel || !self.trusted || !self.has_folder {
                self.agents.launch = None;
            } else if accept {
                let request = self.agents.launch.take().unwrap();
                if let Err(e) = self.agents.connect(ctx, request, &self.project.root) {
                    self.agents.problem = e.clone();
                    self.notice(e);
                }
            }
            return;
        }
        self.agent_permission(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{epaint::ClippedShape, epaint::Shape};
    // Inspect the actual shaped text sent to egui's renderer to catch
    // misplaced modal content and overlap across consecutive layouts.
    fn labels(out: &[ClippedShape]) -> Vec<(String, Rect)> {
        fn visit(shape: &Shape, clip: Rect, labels: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Text(t) => {
                    let r = t.visual_bounding_rect();
                    if clip.intersects(r) {
                        labels.push((t.galley.text().into(), r));
                    }
                }
                Shape::Vec(group) => {
                    for s in group {
                        visit(s, clip, labels);
                    }
                }
                _ => {}
            }
        }
        let mut labels = Vec::new();
        for s in out {
            visit(&s.shape, s.clip_rect, &mut labels);
        }
        labels
    }
    fn frame(
        app: &mut App,
        ctx: &Context,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> Vec<(String, Rect)> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            focused: true,
            ..Default::default()
        };
        labels(&ctx.run(input, |ctx| app.render(ctx)).shapes)
    }
    fn setup() -> (tempfile::TempDir, Context, App) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let file = dir.path().join("test.rs");
        fs::write(&file, "Hello world!").unwrap();
        let mut app = App::new(&ctx, dir.path().into(), vec![file], None);
        app.prefs.auto_tools = false;
        app.visual_test = true;
        app.trusted = true;
        app.banner = false;
        (dir, ctx, app)
    }
    #[test]
    fn chat_controls_do_not_overlap_the_transcript_or_change_width() {
        let (_dir, ctx, mut app) = setup();
        app.doc_mut().b.select(0, 5);
        app.action(&ctx, Action::Ask);
        let mut widths = vec![];
        for n in 0..15 {
            let labels = frame(&mut app, &ctx, vec2(1440., 900.), vec![]);
            if n > 1 {
                let location = |key: &str| {
                    labels
                        .iter()
                        .find(|(s, _)| s.contains(key))
                        .unwrap_or_else(|| panic!("missing {key}"))
                        .1
                };
                let browse = location("Browse Agents");
                let input = location("Ask a question");
                assert!(browse.bottom() + 16. < input.top(), "{browse:?} {input:?}");
                widths.push(1440. - input.left());
            }
        }
        assert!((widths[0] - widths[12]).abs() < 1., "{widths:?}");
        assert!(widths[12] <= 362., "{widths:?}");
        assert_eq!(app.agents.attachments.len(), 1);
        assert_eq!(app.agents.attachments[0].1, "Hello");
        frame(
            &mut app,
            &ctx,
            vec2(1440., 900.),
            vec![egui::Event::Text("Describe".into())],
        );
        assert_eq!(app.agents.input, "Describe");
        assert_eq!(app.doc().b.text(), "Hello world!");
        app.set_trust(false);
        assert!(app.agents.attachments.is_empty() && app.agents.input.is_empty());
    }
    #[test]
    fn catalog_never_launches_an_installed_process_on_open_or_filter() {
        for width in [1280., 550.] {
            let (_dir, ctx, mut app) = setup();
            app.agents
                .config
                .upsert(Connection::from_item(registry::Item {
                    id: "fixture".into(),
                    kind: Kind::Agent,
                    name: "Fixture Agent".into(),
                    description: "Local process".into(),
                    source: registry::Source::Local {
                        program: std::env::current_exe().unwrap(),
                    },
                    ..Default::default()
                }));
            app.open_registry(&ctx, Kind::Agent, true);
            let mut out = vec![];
            for _ in 0..4 {
                out = frame(&mut app, &ctx, vec2(width, 780.), vec![]);
            }
            assert!(out.iter().any(|(s, _)| s == "Registry"));
            let count = out
                .iter()
                .filter(|(s, rect)| s == "Fixture Agent" && rect.min.y >= 0. && rect.max.y <= 780.)
                .count();
            assert!(count >= 2, "{width} px: {count} visible names");
            frame(
                &mut app,
                &ctx,
                vec2(width, 780.),
                vec![egui::Event::Text("Fixture".into())],
            );
            assert!(app.agents.client.is_none() && app.agents.launch.is_none());
            assert_eq!(app.doc().b.text(), "Hello world!");
        }
    }
    #[test]
    fn request_launch_requires_a_trusted_folder_and_user_approval() {
        let (_dir, _ctx, mut app) = setup();
        let config = Connection::default();
        app.trusted = false;
        app.request_launch(config.clone(), true, None);
        assert!(app.trust_dialog);
        assert!(app.agents.launch.is_none());
        app.trusted = true;
        app.request_launch(config, true, None);
        assert!(app.agents.launch.is_some());
        assert!(app.agents.client.is_none());
        app.set_trust(false);
        assert!(app.agents.launch.is_none());
    }
    #[test]
    fn agent_chunk_order_and_completed_tool_details_survive_updates() {
        let mut h = Hub::default();
        let msg = |text: &str| acp::Event::Message {
            role: "Agent".into(),
            text: text.into(),
        };
        h.event(msg("first"));
        h.event(msg(" part"));
        h.event(acp::Event::Tool {
            id: "3".into(),
            title: "Build".into(),
            status: "running".into(),
            detail: "cargo".into(),
        });
        h.event(acp::Event::Tool {
            id: "3".into(),
            title: String::new(),
            status: "completed".into(),
            detail: String::new(),
        });
        h.event(msg("final"));
        assert_eq!(h.transcript.entries.len(), 3);
        assert_eq!(h.transcript.entries[0].text, "first part");
        assert_eq!(h.transcript.entries[1].text, "cargo");
        assert!(h.transcript.entries[1].label.contains("Build"));
        assert_eq!(h.transcript.entries[2].text, "final");
        h.input = "test".into();
        h.attach("readme".into(), "data".into());
        assert_eq!(h.prepared().unwrap(), "test\n\n--- readme ---\ndata");
        h.attach("oversized".into(), "x".repeat(950 * 1024));
        assert_eq!(h.attachments.len(), 1);
    }
}
