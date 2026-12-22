//! Native containers for enabled extensions. The extension host owns command
//! arguments, menu evaluation and provider objects. Rust keeps only the
//! currently visible projections and opaque per-snapshot action handles.
use super::*;
use crate::icons as i;
use base64::{Engine as _, engine::general_purpose::STANDARD};

#[path = "extension_comments.rs"]
pub(super) mod comments;
#[path = "extension_view_keys.rs"]
mod keys;
#[path = "extension_view_ui.rs"]
mod render;
#[path = "extension_scm.rs"]
mod scm;
#[cfg(test)]
#[path = "extension_view_tests.rs"]
mod tests;

const ROW: f32 = 22.;
const HEADER: f32 = 28.;
const EXPLORER: &str = "explorer";

#[derive(Default, Deserialize)]
#[serde(default)]
struct Icon {
    glyph: String,
    color: String,
    dark: Option<u64>,
    light: Option<u64>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct View {
    id: String,
    title: String,
    description: String,
    icon: Icon,
    badge: u32,
    badge_tooltip: String,
    webview: bool,
    hidden: bool,
    collapsed: bool,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Container {
    id: String,
    title: String,
    icon: Icon,
    views: Vec<View>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Command {
    key: u64,
    title: String,
    icon: Icon,
    inline: bool,
    enabled: bool,
    empty: bool,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Row {
    key: u64,
    label: String,
    description: String,
    tooltip: String,
    resource: String,
    icon: Icon,
    depth: usize,
    checked: Option<bool>,
    branch: bool,
    expanded: bool,
    command: bool,
    highlights: Vec<[i64; 2]>,
    actions: Vec<Command>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Snapshot {
    id: String,
    seq: u64,
    rows: Vec<Row>,
    message: String,
    actions: Vec<Command>,
    welcome: Vec<Command>,
    selection: Vec<u64>,
    multiple: bool,
    collapse: bool,
    reveal: Option<u64>,
    focus: bool,
}
#[derive(Default)]
struct Pane {
    data: Snapshot,
    cursor: Option<u64>,
    anchor: Option<u64>,
    scroll_to: Option<usize>,
    focus: bool,
    menu: Option<u64>,
    typed: String,
    typed_at: Option<Instant>,
    hover: Option<(u64, Instant)>,
    resolved: HashSet<u64>,
    page: usize,
    offset: f32,
}
impl Pane {
    fn new(id: &str) -> Self {
        Self {
            data: Snapshot {
                id: id.to_owned(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
    fn focus_id(&self) -> Id {
        Id::new(("contributed-view", &self.data.id))
    }
    fn index(&self, key: Option<u64>) -> Option<usize> {
        let key = key?;
        self.data.rows.iter().position(|row| row.key == key)
    }
    fn update(&mut self, mut data: Snapshot) {
        if data.seq == 0 || self.data.seq >= data.seq || data.rows.len() > 460 {
            return;
        }
        let mut keys = HashSet::new();
        if data
            .rows
            .iter()
            .any(|r| r.key == 0 || r.depth > 40 || !keys.insert(r.key))
        {
            return;
        }
        data.selection.retain(|key| keys.contains(key));
        data.selection.truncate(if data.multiple { 460 } else { 1 });
        let old_index = self.index(self.cursor).unwrap_or_default();
        let target = data.reveal.filter(|v| keys.contains(v));
        self.cursor = target
            .or(self.cursor.filter(|v| keys.contains(v)))
            .or_else(|| data.selection.first().copied())
            .or_else(|| {
                data.rows
                    .get(old_index.min(data.rows.len().saturating_sub(1)))
                    .map(|r| r.key)
            });
        self.anchor = self.anchor.filter(|v| keys.contains(v)).or(self.cursor);
        self.focus |= data.focus;
        self.hover = None;
        self.resolved.clear();
        self.menu = None;
        self.data = data;
        if target.is_some() || self.focus {
            self.scroll_to = self.index(self.cursor);
        }
    }
}

struct Artwork {
    normal: TextureHandle,
    mask: TextureHandle,
}
type Images = HashMap<u64, Artwork>;
struct Worker {
    tx: SyncSender<(u64, String)>,
    rx: Receiver<(u64, ColorImage, ColorImage)>,
}
impl Worker {
    fn new(ctx: &Context) -> Self {
        let ctx = ctx.clone();
        let (tx, jobs) = mpsc::sync_channel::<(u64, String)>(256);
        let (out, rx) = mpsc::sync_channel(24);
        thread::spawn(move || {
            for (key, data) in jobs {
                let Some(image) = STANDARD
                    .decode(data)
                    .ok()
                    .and_then(|b| crate::art::decode(&b, 52))
                else {
                    continue;
                };
                let mut mask = image.clone();
                for pixel in &mut mask.pixels {
                    *pixel = Color32::from_white_alpha(pixel.a());
                }
                if out.send((key, image, mask)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { tx, rx }
    }
}
#[derive(Default)]
pub(super) struct State {
    scm: scm::State,
    comments: comments::State,
    groups: Vec<Container>,
    active: String,
    panes: HashMap<String, Pane>,
    watched: Vec<String>,
    hidden: HashSet<String>,
    collapsed: HashSet<String>,
    received: HashSet<u64>,
    uploads: Vec<(u64, String)>,
    images: Images,
    worker: Option<Worker>,
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 2048 && !id.chars().any(char::is_control)
}
impl State {
    fn artwork(&mut self, ctx: &Context) {
        if !self.uploads.is_empty() {
            let worker = self.worker.get_or_insert_with(|| Worker::new(ctx));
            for job in self.uploads.drain(..) {
                let _ = worker.tx.try_send(job);
            }
        }
        if let Some(worker) = &self.worker {
            for _ in 0..8 {
                let Ok((key, image, alpha)) = worker.rx.try_recv() else {
                    return;
                };
                let normal = ctx.load_texture(format!("view-{key}"), image, TextureOptions::LINEAR);
                let mask =
                    ctx.load_texture(format!("view-mask-{key}"), alpha, TextureOptions::LINEAR);
                self.images.insert(key, Artwork { normal, mask });
            }
            ctx.request_repaint();
        }
    }
    fn group(&self, id: &str) -> Option<&Container> {
        self.groups.iter().find(|c| c.id == id)
    }
    fn owner(&self, id: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|c| c.views.iter().any(|v| v.id == id))
            .map(|c| c.id.as_str())
    }
    fn catalog(&mut self, mut groups: Vec<Container>) {
        let mut known = HashSet::new();
        let mut containers = HashSet::new();
        groups.truncate(96);
        groups.retain_mut(|group| {
            if !valid_id(&group.id) || !containers.insert(group.id.clone()) {
                return false;
            }
            group.views.retain(|v| {
                if !valid_id(&v.id) || known.len() >= 384 || !known.insert(v.id.clone()) {
                    return false;
                }
                if !self.panes.contains_key(&v.id) {
                    if v.hidden {
                        self.hidden.insert(v.id.clone());
                    }
                    if v.collapsed {
                        self.collapsed.insert(v.id.clone());
                    }
                    self.panes.insert(v.id.clone(), Pane::new(&v.id));
                }
                true
            });
            !group.views.is_empty()
        });
        self.panes.retain(|id, _| known.contains(id));
        self.collapsed.retain(|id| known.contains(id));
        self.hidden.retain(|id| known.contains(id));
        self.groups = groups;
        if self.group(&self.active).is_none() {
            self.active = self
                .groups
                .iter()
                .find(|c| c.id != EXPLORER)
                .map(|c| c.id.clone())
                .unwrap_or_default();
        }
    }
    fn desired(&self, group: &str) -> Vec<String> {
        self.group(group)
            .into_iter()
            .flat_map(|c| &c.views)
            .filter(|v| {
                !v.webview && !self.hidden.contains(&v.id) && !self.collapsed.contains(&v.id)
            })
            .take(64)
            .map(|v| v.id.clone())
            .collect()
    }
    fn unwatch(&mut self, id: &str) {
        if let Some(pane) = self.panes.get_mut(id) {
            // Closed views must never expose an old callback after re-opening.
            *pane = Pane::new(id);
        }
    }
}
impl App {
    pub(super) fn extension_view_event(&mut self, v: &Value) {
        if !self.trusted || !self.has_folder {
            return;
        }
        let state = &mut self.extensions.views;
        let id = v["id"].as_str().unwrap_or_default();
        match v["action"].as_str().unwrap_or_default() {
            "catalog" => {
                let Ok(groups) = Vec::<Container>::deserialize(&v["containers"]) else {
                    return;
                };
                state.catalog(groups);
                if self.side == Side::ExtensionViews && state.active.is_empty() {
                    self.side = Side::Explorer
                }
            }
            "icon" => {
                if let (Some(key), Some(data)) = (v["key"].as_u64(), v["data"].as_str())
                    && state.received.len() < 256
                    && data.len() <= 90_000
                    && state.received.insert(key)
                {
                    state.uploads.push((key, data.to_owned()));
                }
            }
            "focus" => {
                let Some(owner) = state.owner(id).map(str::to_owned) else {
                    return;
                };
                state.hidden.remove(id);
                state.collapsed.remove(id);
                if v["focus"].as_bool().unwrap_or_default()
                    && let Some(pane) = state.panes.get_mut(id)
                {
                    pane.focus = true;
                }
                if owner == EXPLORER {
                    self.side(Side::Explorer)
                } else {
                    state.active = owner;
                    self.side(Side::ExtensionViews)
                }
            }
            "snapshot" => {
                if state.watched.iter().any(|v| v == id)
                    && let Some(pane) = state.panes.get_mut(id)
                    && let Ok(data) = Snapshot::deserialize(v)
                {
                    pane.update(data);
                }
            }
            "tooltip" => {
                if let Some(pane) = state.panes.get_mut(id)
                    && v["seq"].as_u64() == Some(pane.data.seq)
                    && let Some(index) = pane.index(v["key"].as_u64())
                    && let Some(text) = v["tooltip"].as_str()
                {
                    pane.data.rows[index].tooltip = text.chars().take(2048).collect();
                }
            }
            _ => {}
        }
    }
    pub(super) fn extension_view_tick(&mut self, ctx: &Context) {
        if !self.trusted || !self.has_folder || !self.extensions.running() {
            if self.side == Side::ExtensionViews {
                self.side = Side::Explorer;
            }
            return;
        }
        let state = &mut self.extensions.views;
        state.artwork(ctx);
        let group = match self.side {
            Side::Explorer => EXPLORER,
            Side::ExtensionViews => &state.active,
            _ => "",
        };
        let ids = if !self.sidebar || self.zen || group.is_empty() {
            Vec::new()
        } else {
            state.desired(group)
        };
        if state.watched == ids {
            return;
        }
        if self
            .extensions
            .send(json!({"op":"treeControl","action":"watch","ids":ids}))
        {
            let state = &mut self.extensions.views;
            for id in std::mem::replace(&mut state.watched, ids) {
                if !state.watched.contains(&id) {
                    state.unwatch(&id)
                }
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
    }
    fn view_intents(&mut self, ctx: &Context, intents: Vec<Value>) {
        if intents.is_empty() || !self.trusted || !self.has_folder {
            return;
        }
        for action in intents {
            if !self.extensions.send(action) {
                self.notice("Could not send this action to the extension host.");
                break;
            }
        }
        ctx.request_repaint();
    }
}
