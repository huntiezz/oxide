//! Comments remain extension-owned. Only a visible panel receives thread text.
//! The workbench keeps unsent drafts local and dispatches a provider action
//! only after a click or an explicit keyboard command on the current snapshot.
use super::*;
use crate::panel::Tab as PanelTab;
use std::collections::BTreeMap;

#[path = "extension_comment_ui.rs"]
mod content;
#[path = "extension_comment_gutter.rs"]
pub(in crate::extensions) mod gutter;
#[cfg(test)]
#[path = "extension_comment_tests.rs"]
mod tests;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Reaction {
    key: u64,
    title: String,
    enabled: bool,
    count: u32,
    selected: bool,
    icon: Icon,
    authors: Vec<String>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Note {
    key: u64,
    author: String,
    author_icon: Icon,
    body: String,
    markdown: bool,
    label: String,
    editing: bool,
    draft: bool,
    truncated: bool,
    timestamp: Option<u64>,
    actions: Vec<Command>,
    reactions: Vec<Reaction>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Thread {
    key: u64,
    owner: String,
    controller: String,
    label: String,
    resource: String,
    filename: String,
    start: Option<u32>,
    end: Option<u32>,
    state: Option<u8>,
    outdated: bool,
    temporary: bool,
    count: usize,
    placeholder: String,
    comments: Vec<Note>,
    actions: Vec<Command>,
    reply: Vec<Command>,
    #[serde(skip)]
    preview: String,
    #[serde(skip)]
    search: String,
}
impl Thread {
    fn resource_id(&self) -> Id {
        Id::new((
            "comment-file",
            &self.owner,
            &self.controller,
            &self.resource,
        ))
    }
    fn latest(&self) -> u64 {
        self.comments
            .iter()
            .filter_map(|n| n.timestamp)
            .max()
            .unwrap_or_default()
    }
    fn prepare(&mut self) {
        if let Some(first) = self.comments.first() {
            let line = first
                .body
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default();
            self.preview = if first.markdown {
                line.trim()
                    .trim_start_matches('#')
                    .trim()
                    .replace(['*', '\x60'], "")
            } else {
                line.trim().to_owned()
            };
        }
        let mut search = self.resource.to_lowercase();
        for note in &self.comments {
            search.push('\n');
            search.push_str(&note.author.to_lowercase());
            search.push('\n');
            search.push_str(&note.body.to_lowercase());
        }
        self.search = search;
    }
    fn location(&self) -> String {
        match (self.start, self.end) {
            (Some(start), Some(end)) if start != end => format!("[Ln {start}-{end}]"),
            (Some(line), _) => format!("[Ln {line}]"),
            _ => String::new(),
        }
    }
}

#[derive(Default)]
struct Filters {
    text: String,
    hide_resolved: bool,
    hide_unresolved: bool,
    recent: bool,
    focus: bool,
}
impl Filters {
    fn clear(&mut self) {
        self.text.clear();
        self.hide_unresolved = false;
        self.hide_resolved = false;
    }
    fn matches(&self, t: &Thread) -> bool {
        if t.temporary {
            return true;
        }
        if matches!(t.state, Some(0)) && self.hide_unresolved
            || matches!(t.state, Some(1)) && self.hide_resolved
        {
            return false;
        }
        let text = self.text.trim();
        let needle = text.trim_start_matches('!').trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        let found = t.search.contains(&needle)
            || t.search.lines().any(|line| {
                let mut letters = line.chars();
                needle.chars().all(|c| letters.any(|x| x == c))
            });
        found != text.starts_with('!')
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Cursor {
    File(Id),
    Thread(u64),
}
struct Group {
    key: Id,
    rows: Vec<usize>,
}
#[derive(Default)]
struct Display {
    filter: Filters,
    folded: HashSet<Id>,
    busy: HashSet<u64>,
    drafts: HashMap<(u64, u64), String>,
    selected: Option<Cursor>,
    open: Option<u64>,
    scroll_to: Option<Cursor>,
    focus_input: Option<(u64, u64)>,
    focus_note: Option<(u64, u64)>,
    menu: Option<u64>,
}
impl Display {
    fn close_conversation(&mut self, seq: u64, out: &mut Vec<Value>) {
        if let Some(key) = self.open.take() {
            out.push(event(seq, key, "collapse"));
        }
        self.focus_input = None;
        self.focus_note = None;
    }
}
#[derive(Default)]
pub(super) struct State {
    watching: bool,
    requested: bool,
    available: bool,
    can_add: bool,
    count: usize,
    unresolved: usize,
    seq: u64,
    truncated: bool,
    threads: Vec<Thread>,
    groups: Vec<Group>,
    gutters: HashMap<PathBuf, gutter::Projection>,
    ui: Display,
}
fn list_id() -> Id {
    Id::new("extension-comment-list")
}
fn filter_id() -> Id {
    Id::new("extension-comment-filter")
}
fn input_id(thread: u64, note: u64) -> Id {
    Id::new(("extension-comment-editor", thread, note))
}
fn event(seq: u64, key: u64, action: &str) -> Value {
    json!({"op":"commentControl","action":action,"seq":seq,"thread":key})
}
impl State {
    fn rebuild(&mut self) {
        let mut files = BTreeMap::new();
        for (index, t) in self.threads.iter().enumerate() {
            if !self.ui.filter.matches(t) {
                continue;
            }
            files
                .entry((&t.resource, &t.owner, &t.controller))
                .or_insert_with(|| Group {
                    key: t.resource_id(),
                    rows: vec![],
                })
                .rows
                .push(index);
        }
        self.groups = files.into_values().collect();
        let threads = &self.threads;
        for g in &mut self.groups {
            if self.ui.filter.recent {
                g.rows
                    .sort_by_key(|&ix| std::cmp::Reverse(threads[ix].latest()));
            } else {
                g.rows
                    .sort_by_key(|&ix| (threads[ix].start, threads[ix].key));
            }
        }
        if self.ui.filter.recent {
            self.groups
                .sort_by_key(|g| std::cmp::Reverse(threads[g.rows[0]].latest()));
        }
        if let Some(open) = self.ui.open
            && let Some(t) = threads.iter().find(|t| t.key == open)
        {
            self.ui.folded.remove(&t.resource_id());
        }
    }
    fn receive(&mut self, v: &Value) {
        let key = v["thread"].as_u64().unwrap_or_default();
        match v["action"].as_str().unwrap_or_default() {
            "availability" => {
                self.available = v["available"] == true;
                self.can_add = v["canAdd"] == true;
                self.count = v["count"].as_u64().unwrap_or(0).min(1_000_000) as usize;
                self.unresolved = (v["unresolved"].as_u64().unwrap_or(0) as usize).min(self.count);
                if !self.available {
                    self.requested = false;
                    self.threads.clear();
                    self.groups.clear();
                    self.ui = Display::default();
                }
            }
            "focus" => {
                self.requested = true;
                if key > 0 {
                    self.ui.filter.clear();
                    self.ui.open = Some(key);
                    self.ui.selected = Some(Cursor::Thread(key));
                    self.ui.scroll_to = self.ui.selected;
                    self.ui.focus_input = (v["reply"] == true).then_some((key, 0));
                    self.ui.focus_note = v["comment"].as_u64().map(|note| (key, note));
                    self.rebuild();
                }
            }
            "hide" if self.ui.open == Some(key) => {
                self.ui.open = None;
                self.ui.focus_input = None;
                self.ui.focus_note = None;
            }
            "snapshot" if self.watching => {
                let Some(seq) = v["seq"].as_u64().filter(|n| *n > self.seq) else {
                    return;
                };
                let Ok(mut threads) = Vec::<Thread>::deserialize(&v["threads"]) else {
                    return;
                };
                let mut live = HashSet::new();
                let mut inputs = HashSet::new();
                let mut files = HashSet::new();
                if threads.len() > 1024 {
                    return;
                }
                for t in &mut threads {
                    if t.key == 0
                        || !live.insert(t.key)
                        || t.comments.len() > 128
                        || t.comments.len() > t.count
                        || t.actions.len() > 16
                        || t.reply.len() > 16
                        || t.state.is_some_and(|s| s > 1)
                        || t.comments.iter().any(|n| {
                            n.key == 0
                                || n.actions.len() > 16
                                || n.reactions.len() > 20
                                || n.body.len() > 65536
                        })
                    {
                        return;
                    }
                    t.prepare();
                    files.insert(t.resource_id());
                    if !t.reply.is_empty() {
                        inputs.insert((t.key, 0));
                    }
                    for n in t.comments.iter().filter(|n| n.editing) {
                        inputs.insert((t.key, n.key));
                    }
                }
                let ui = &mut self.ui;
                ui.busy.retain(|key| live.contains(key));
                ui.folded.retain(|key| files.contains(key));
                ui.drafts.retain(|key, _| inputs.contains(key));
                ui.focus_input = ui.focus_input.filter(|key| inputs.contains(key));
                ui.focus_note = ui.focus_note.filter(|(key, note)| {
                    threads
                        .iter()
                        .any(|t| t.key == *key && t.comments.iter().any(|n| n.key == *note))
                });
                ui.open = ui.open.filter(|key| live.contains(key));
                for t in &threads {
                    if let Some(n) = t
                        .comments
                        .iter()
                        .find(|n| n.editing && !ui.drafts.contains_key(&(t.key, n.key)))
                    {
                        ui.open = Some(t.key);
                        ui.focus_input = Some((t.key, n.key));
                        ui.scroll_to = Some(Cursor::Thread(t.key));
                        break;
                    }
                }
                self.threads = threads;
                self.truncated = v["truncated"] == true;
                self.seq = seq;
                self.rebuild();
            }
            "busy" if self.watching => {
                if v["busy"] == true {
                    if self.threads.iter().any(|t| t.key == key) {
                        self.ui.busy.insert(key);
                    }
                } else {
                    self.ui.busy.remove(&key);
                    if v["clear"] == true {
                        self.ui
                            .drafts
                            .remove(&(key, v["comment"].as_u64().unwrap_or_default()));
                    }
                }
            }
            _ => {}
        }
    }
    fn keyboard(&mut self, ctx: &Context) -> (bool, Vec<Value>) {
        let mut out = vec![];
        let focus = ctx.memory(|m| m.focused());
        let Some(id) = focus else {
            return (false, out);
        };
        let filter = id == filter_id();
        if !filter && id != list_id() {
            if self.ui.drafts.keys().any(|&(t, c)| input_id(t, c) == id)
                && ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape))
            {
                // Leave both key events available to the matching inline input.
                return (true, out);
            }
            return (false, out);
        }
        let consume = |m, key| ctx.input_mut(|i| i.consume_key(m, key));
        if consume(Modifiers::COMMAND, Key::F) {
            self.ui.filter.focus = true;
            return (true, out);
        }
        if filter {
            if consume(Modifiers::NONE, Key::Escape) {
                if self.ui.filter.text.is_empty() {
                    ctx.memory_mut(|m| m.request_focus(list_id()));
                } else {
                    self.ui.filter.text.clear();
                    self.rebuild();
                }
                return (true, out);
            }
            if consume(Modifiers::NONE, Key::Enter) || consume(Modifiers::NONE, Key::ArrowDown) {
                ctx.memory_mut(|m| m.request_focus(list_id()));
                return (true, out);
            }
            return (false, out);
        }
        let mut rows = vec![];
        for group in &self.groups {
            rows.push(Cursor::File(group.key));
            if !self.ui.folded.contains(&group.key) {
                rows.extend(
                    group
                        .rows
                        .iter()
                        .map(|&ix| Cursor::Thread(self.threads[ix].key)),
                );
            }
        }
        let pos = rows
            .iter()
            .position(|&n| Some(n) == self.ui.selected)
            .unwrap_or_default();
        let Some(current) = rows.get(pos).copied() else {
            return (false, out);
        };
        let key = |key| consume(Modifiers::NONE, key);
        let mut next = pos;
        if key(Key::ArrowUp) {
            next = pos.saturating_sub(1);
        } else if key(Key::ArrowDown) {
            next = pos + 1;
        } else if key(Key::Home) {
            next = 0;
        } else if key(Key::End) {
            next = rows.len() - 1;
        } else if key(Key::PageUp) {
            next = pos.saturating_sub(9);
        } else if key(Key::PageDown) {
            next = pos + 9;
        } else if key(Key::F5) {
            out.push(json!({"op":"commentControl","action":"refresh"}));
        } else if key(Key::Escape) {
            if self.ui.open.is_some() {
                self.ui.close_conversation(self.seq, &mut out);
            } else {
                ctx.memory_mut(|m| m.surrender_focus(list_id()));
            }
            return (true, out);
        } else {
            let left = key(Key::ArrowLeft);
            let right = key(Key::ArrowRight);
            let enter = key(Key::Enter);
            let space = key(Key::Space);
            let menu = consume(Modifiers::SHIFT, Key::F10);
            if !(left || right || enter || space || menu) {
                return (false, out);
            }
            match current {
                Cursor::File(id) => {
                    if right && self.ui.folded.remove(&id) {
                        return (true, out);
                    }
                    if right {
                        next += 1;
                    } else if left || !self.ui.folded.remove(&id) {
                        self.ui.folded.insert(id);
                        if let Some(key) = self.ui.open
                            && self
                                .threads
                                .iter()
                                .any(|t| t.key == key && t.resource_id() == id)
                        {
                            self.ui.close_conversation(self.seq, &mut out);
                        }
                    }
                }
                Cursor::Thread(k) => {
                    if menu {
                        self.ui.menu = Some(k);
                    } else if enter {
                        out.push(event(self.seq, k, "open"));
                    } else if self.ui.open == Some(k) && (left || space) {
                        self.ui.close_conversation(self.seq, &mut out);
                    } else if left {
                        next = rows[..pos]
                            .iter()
                            .rposition(|r| matches!(r, Cursor::File(_)))
                            .unwrap_or(0);
                    } else {
                        self.ui.open = Some(k);
                    }
                }
            }
        }
        let cursor = rows[next.min(rows.len() - 1)];
        if let Cursor::Thread(k) = cursor
            && self.ui.selected != Some(cursor)
        {
            out.push(event(self.seq, k, "select"));
        }
        self.ui.selected = Some(cursor);
        self.ui.scroll_to = Some(cursor);
        (true, out)
    }
}
impl App {
    pub(crate) fn comments_visible(&self) -> bool {
        let state = &self.extensions.views.comments;
        let live = self.extensions.running();
        #[cfg(feature = "visual-tests")]
        let live = live || (self.visual_test && state.watching && !state.threads.is_empty());
        self.trusted && self.has_folder && live && (state.count > 0 || state.requested)
    }
    // Replay a captured response from the upstream Comment API sample. The
    // visual runner never activates an extension or imports a user profile.
    #[cfg(feature = "visual-tests")]
    pub(crate) fn prepare_comments_capture(&mut self, expanded: bool) {
        use std::io::Read;
        assert!(self.visual_test);
        let path = std::env::var_os("OXIDE_COMMENT_CAPTURE").expect("comment fixture path");
        let file = fs::File::open(&path).expect("comment fixture");
        let response: Value =
            serde_json::from_reader(file.take(1024 * 1024)).expect("comment fixture data");
        let data = &response["snapshot"];
        assert_eq!(data["op"], "comments");
        assert_eq!(data["action"], "snapshot");
        assert_eq!(
            data["threads"][0]["owner"],
            "vscode-samples.vscode-comment-api-example"
        );
        assert_eq!(data["threads"][0]["resource"], "src/animation.ts");
        for icon in response["icons"]
            .as_array()
            .expect("sample icons")
            .iter()
            .take(8)
        {
            assert_eq!(icon["action"], "icon");
            self.extension_view_event(icon);
        }
        let mut gutter = response["gutter"].clone();
        assert_eq!(gutter["action"], "gutter");
        assert_eq!(gutter["path"], "src/animation.ts");
        gutter["path"] = json!(self.doc().host_path());
        gutter["version"] = json!(self.doc().b.revision);
        gutter["language"] = json!(self.extensions.language(self.doc()));
        self.extension_comment_gutter_event(&gutter);
        self.doc_mut().go(6, 10);
        let state = &mut self.extensions.views.comments;
        state.watching = true;
        state.available = true;
        state.can_add = true;
        state.receive(data);
        assert_eq!(state.threads.len(), 1);
        state.count = 1;
        if expanded {
            state.ui.open = Some(state.threads[0].key);
            state.ui.focus_note = Some((state.threads[0].key, state.threads[0].comments[1].key));
        }
        self.terminal_open = true;
        self.panel.tab = PanelTab::Comments;
    }
    #[cfg(feature = "visual-tests")]
    pub(crate) fn comments_capture_ready(&mut self, ctx: &Context) -> bool {
        let views = &mut self.extensions.views;
        views.artwork(ctx);
        views.images.len() == views.received.len()
            && !views.comments.threads.is_empty()
            && self
                .doc()
                .syntax
                .cached_line(6, self.doc().b.revision)
                .is_some()
    }
    pub(crate) fn unresolved_comments(&self) -> usize {
        self.extensions.views.comments.unresolved
    }
    pub(in crate::extensions) fn extension_comments_event(&mut self, v: &Value) {
        if !self.trusted || !self.has_folder {
            return;
        }
        if v["action"] == "gutter" {
            self.extension_comment_gutter_event(v);
            return;
        }
        self.extensions.views.comments.receive(v);
        if v["action"] == "focus" {
            self.terminal_open = true;
            self.panel.tab = PanelTab::Comments;
            self.panel.focus = true;
        }
    }
    pub(in crate::extensions) fn extension_comments_tick(&mut self, ctx: &Context) {
        if !self.trusted || !self.has_folder || !self.extensions.running() || !self.extensions.ready
        {
            return;
        }
        let visible = self.terminal_open && self.panel.tab == PanelTab::Comments && !self.zen;
        self.extension_comment_gutter_retain();
        if visible == self.extensions.views.comments.watching {
            return;
        }
        if !self
            .extensions
            .send(json!({"op":"commentControl","action":"watch","visible":visible}))
        {
            ctx.request_repaint_after(Duration::from_millis(32));
            return;
        }
        let state = &mut self.extensions.views.comments;
        state.watching = visible;
        if !visible {
            state.threads.clear();
            state.groups.clear();
            state.ui.busy.clear();
            state.ui.focus_input = None;
        }
    }
    pub(crate) fn extension_comments_keyboard(&mut self, ctx: &Context) -> bool {
        if !self.comments_visible() || Popup::is_any_open(ctx) {
            return false;
        }
        let (handled, out) = self.extensions.views.comments.keyboard(ctx);
        self.view_intents(ctx, out);
        if handled {
            ctx.request_repaint();
        }
        handled
    }
}
