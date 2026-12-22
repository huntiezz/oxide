//! Live Markdown preview. Parse a single immutable revision at a time;
//! only the newest completed revision can dispatch a source edit.
use super::decode::{Loader, Texture};
use super::document::{self, Kind, Page};
use super::links::{Base, Destination};
use super::typeset::{self, Hit, Memo};
use super::*;
use std::sync::mpsc;

#[derive(Default)]
pub(crate) struct Viewer {
    revision: Option<u64>,
    path: Option<PathBuf>,
    pending: Option<(u64, mpsc::Receiver<Result<Page, String>>)>,
    page: Page,
    memo: Vec<Memo>,
    dimensions: (u64, i32, u32),
    images: HashMap<PathBuf, Asset>,
    pub(super) anchor: Option<String>,
    error: Option<String>,
    offset: Option<usize>,
    source_top: Option<usize>,
    painted: Option<usize>,
    pub(super) rail: super::rail::Rail,
}
enum Asset {
    Pending(Loader),
    Loaded(Texture),
    Failed(String),
}
impl Asset {
    fn new(ctx: &Context, path: &Path, root: &Path) -> Self {
        match Loader::local(ctx, path.to_owned(), root.to_owned()) {
            Ok(job) => Self::Pending(job),
            Err(e) => Self::Failed(e),
        }
    }
    fn tick(&mut self, ctx: &Context) {
        if let Self::Pending(job) = self
            && let Some(reply) = job.poll()
        {
            *self = match reply.and_then(|image| Texture::new(ctx, image)) {
                Ok(t) => Self::Loaded(t),
                Err(e) => Self::Failed(e),
            }
        }
    }
}

fn picture(
    ui: &mut Ui,
    width: f32,
    dest: &str,
    alt: &str,
    base: &Base,
    images: &mut HashMap<PathBuf, Asset>,
) -> Option<Hit> {
    let description = if alt.is_empty() { "Image" } else { alt };
    match base.resolve(dest) {
        Destination::Local { path, root, .. } => {
            if images.len() >= 12 && !images.contains_key(&path) {
                ui.weak(format!("{description} · Local image limit reached"));
                return None;
            }
            let image = images
                .entry(path.clone())
                .or_insert_with(|| Asset::new(ui.ctx(), &path, &root));
            image.tick(ui.ctx());
            match image {
                Asset::Loaded(t) => {
                    let dims = t.dimensions();
                    let size = dims * (width / dims.x).min(1.);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    if ui.is_rect_visible(rect) {
                        t.tick(ui.ctx());
                        ui.painter().image(
                            t.handle.id(),
                            rect,
                            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                            Color32::WHITE,
                        );
                    }
                    response
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(format!(
                            "{description}\n{dest}  ·  {} × {}",
                            t.image.width, t.image.height
                        ))
                        .clicked()
                        .then(|| Hit::Link(dest.into()))
                }
                Asset::Pending(_) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                    None
                }
                Asset::Failed(e) => {
                    ui.weak(format!("{description} · Image unavailable"))
                        .on_hover_text(e.as_str());
                    None
                }
            }
        }
        Destination::Browser(url) => ui
            .link(format!("{description} · Open external image"))
            .on_hover_text(url)
            .clicked()
            .then(|| Hit::Link(dest.into())),
        _ => {
            ui.weak(format!("{description} · Image unavailable"));
            None
        }
    }
}

impl Viewer {
    fn accept(&mut self, revision: u64, page: Result<Page, String>) {
        self.revision = Some(revision);
        self.error = None;
        self.memo.clear();
        self.page = match page {
            Ok(page) => page,
            Err(e) => {
                self.error = Some(e);
                Page::default()
            }
        };
        self.memo.resize_with(self.page.blocks.len(), Memo::default);
    }
    fn sync(&mut self, ctx: &Context, doc: &Doc) {
        if self.path != doc.path {
            self.path = doc.path.clone();
            self.images.clear();
            self.revision = None;
            self.pending = None;
        }
        let revision = doc.b.revision;
        if let Some((id, rx)) = &self.pending {
            let id = *id;
            let answer = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Markdown parser stopped.".to_owned()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = answer {
                self.pending = None;
                if id == revision {
                    self.accept(id, result);
                }
            }
        }
        if self.revision == Some(revision) {
            return;
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
            return;
        }
        if doc.b.rope.len_bytes() > document::SIZE {
            self.accept(
                revision,
                Err("Markdown preview is limited to 2 MiB.".into()),
            );
            return;
        }
        let source = doc.b.rope.clone();
        let (send, recv) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("markdown-preview".into())
            .spawn(move || {
                let result = document::parse(&source.to_string());
                let _ = send.send(result);
                wake.request_repaint();
            });
        match worker {
            Ok(_) => {
                self.pending = Some((revision, recv));
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            Err(e) => self.accept(revision, Err(e.to_string())),
        }
    }
    pub(super) fn ready(&self, revision: u64) -> bool {
        self.revision == Some(revision)
            && self.pending.is_none()
            && !self.images.values().any(|e| matches!(e, Asset::Pending(_)))
    }
    pub(super) fn render(
        &mut self,
        ui: &mut Ui,
        doc: &Doc,
        project: &Project,
        active: bool,
    ) -> Option<Request> {
        let ctx = ui.ctx().clone();
        self.sync(&ctx, doc);
        if let Some(error) = self.error.as_ref() {
            let mut panel = ui.new_child(
                UiBuilder::new()
                    .max_rect(ui.available_rect_before_wrap())
                    .layout(Layout::top_down(Align::Center)),
            );
            panel.add_space(64.);
            panel.label(error);
            panel.add_space(10.);
            return action_button(&mut panel, "Show Source", true)
                .clicked()
                .then_some(Request::Action(MarkdownSource));
        }
        if self.revision.is_none() {
            ui.spinner();
            return None;
        }
        let base = Base::new(project, doc.path.as_deref());
        let mut hit = None;
        let height = ui.available_height();
        let dims = (
            crate::theme::current_id(),
            ui.available_width().round() as i32,
            ctx.pixels_per_point().to_bits(),
        );
        if self.dimensions != dims {
            self.dimensions = dims;
            self.memo.clear();
            self.memo.resize_with(self.page.blocks.len(), Memo::default);
        }
        let paired = doc
            .group_cursor(!doc.group.right)
            .filter(|(_, v)| v.preview.is_none());
        if let Some((_, view)) = paired
            && let Some(row) = view.visible_editor_rows().next()
        {
            let change = self.source_top.map_or(row != 0, |previous| previous != row);
            self.source_top = Some(row);
            if change && !active && self.anchor.is_none() && self.revision == Some(doc.b.revision) {
                let byte = doc
                    .b
                    .rope
                    .line_to_byte(row.min(doc.b.lines().saturating_sub(1)));
                self.offset = self.page.blocks.iter().rposition(|b| b.start <= byte);
            }
        }
        let target = self
            .anchor
            .as_ref()
            .and_then(|id| {
                if id.is_empty() {
                    Some(0)
                } else {
                    self.page
                        .anchors
                        .get(id)
                        .or_else(|| self.page.anchors.get(&document::slug(id)))
                        .copied()
                }
            })
            .or(self.offset);
        let mut scroll_target = None;
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let scroll = self.rail.start(&doc.path);
        let mut top_byte = None;
        let out = scroll.show_viewport(ui, |ui, viewport| {
            let gutter = if ui.available_width() >= 470. {
                52.
            } else if ui.available_width() > 320. {
                26.
            } else {
                12.
            };
            let width = (ui.available_width() - 2. * gutter - 15.).max(40.);
            let area = ui.available_rect_before_wrap();
            let content =
                Rect::from_min_size(area.min + vec2(gutter, 0.), vec2(width, height.max(1.)));
            let origin = content.top();
            let mut frame = ui.new_child(
                UiBuilder::new()
                    .max_rect(content)
                    .layout(Layout::top_down(Align::Min)),
            );
            frame.set_width(width);
            let frame = &mut frame;
            for (i, b) in self.page.blocks.iter().enumerate() {
                let prev = i.checked_sub(1).and_then(|n| self.page.blocks.get(n));
                frame.add_space(typeset::space(prev, b));
                let start = frame.cursor().min.y;
                let block_height = self.memo[i].height.unwrap_or_else(|| typeset::estimate(b));
                let y = start - origin;
                if top_byte.is_none() && y + block_height >= viewport.top() {
                    top_byte = Some(b.start);
                }
                let skip =
                    y > viewport.bottom() + height || y + block_height < viewport.top() - height;
                if skip && target != Some(i) {
                    frame.add_space(block_height);
                    continue;
                }
                let result = if let Kind::Picture(dest, alt) = &b.kind {
                    picture(frame, width, dest, alt, &base, &mut self.images)
                } else {
                    typeset::row(frame, b, &mut self.memo[i], width, i)
                };
                let size = frame.cursor().min.y - start;
                self.memo[i].height = Some(size);
                if let Some(v) = result {
                    hit = Some(v);
                }
                if target == Some(i) {
                    scroll_target = Some(Rect::from_min_size(
                        pos2(content.left(), start - 14.),
                        vec2(width, size),
                    ));
                }
            }
            if let Some(rect) = scroll_target {
                frame.scroll_to_rect(rect, Some(Align::Min));
            }
            frame.add_space((height - 34.).max(20.));
            ui.advance_cursor_after_rect(frame.min_rect());
        });
        let moved = self.rail.finish(ui, out);
        let changed = top_byte != self.painted;
        self.painted = top_byte;
        if active
            && moved
            && changed
            && hit.is_none()
            && paired.is_some()
            && self.revision == Some(doc.b.revision)
            && let Some(byte) = top_byte
        {
            return Some(Request::Scroll(byte));
        }
        if scroll_target.is_some() && self.ready(doc.b.revision) {
            self.anchor = None;
            self.offset = None;
        }
        if self.revision != Some(doc.b.revision) {
            return None;
        }
        match hit? {
            Hit::Link(target) => match base.resolve(&target) {
                Destination::Anchor(id) => {
                    self.anchor = Some(id);
                    ui.ctx().request_repaint();
                    None
                }
                Destination::Browser(url) => {
                    ui.ctx().open_url(OpenUrl::new_tab(url));
                    None
                }
                Destination::Local {
                    path,
                    root,
                    fragment,
                } => Some(Request::Open(path, root, fragment)),
                Destination::Disabled => Some(Request::Notice(
                    "This link is outside the workspace or uses an unsupported protocol.",
                )),
            },
            Hit::Toggle(task) => Some(Request::Check(task)),
            Hit::Source(byte) => Some(Request::Source(byte)),
        }
    }
}
