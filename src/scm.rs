//! Native Source Control view. The side bar only works with a completed
//! snapshot. Git processes, file reads and diff alignment run on workers.
use super::*;
use icons as i;
use project::{
    Change, GitStatus,
    git_service::{Content, Preview, Receipt},
};
use std::sync::mpsc::{self, Receiver};

#[path = "scm_graph.rs"]
mod graph;

#[derive(Default)]
pub(crate) struct State {
    messages: HashMap<PathBuf, String>,
    active: Option<PathBuf>,
    focus: bool,
    fold: [bool; 3],
    graph: graph::View,
    branches: Option<Branches>,
    pending: Option<Receiver<Result<Prepared, String>>>,
}

enum Prepared {
    Patch(String, String),
    Diff(Box<diff::Diff>),
}

struct Branches {
    root: PathBuf,
    text: String,
    focus: bool,
    selected: usize,
}

#[derive(Default)]
enum Intent {
    #[default]
    None,
    Refresh,
    Switch,
    Init(PathBuf),
    Select(PathBuf),
    Submit,
    Stage(PathBuf, bool),
    StageAll(bool),
    Inspect(PathBuf, bool, bool),
    History(String),
    Open(PathBuf),
    Run(Action),
}

impl State {
    #[cfg(feature = "visual-tests")]
    pub(crate) fn preview_loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn open(&mut self, project: &mut Project) {
        self.focus = true;
        self.refresh(project);
    }
    fn refresh(&self, project: &mut Project) {
        project.show_graph(self.graph.all);
        if !project.git_busy {
            project.refresh_git();
        }
    }
    fn inspect(&mut self, ctx: &Context, preview: Preview) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("oxide-change-preview".into())
            .spawn(move || {
                let result = preview.load().and_then(|content| match content {
                    Content::Patch(title, text) => Ok(Prepared::Patch(title, text)),
                    Content::Pair {
                        path,
                        old,
                        new,
                        staged,
                    } => {
                        let before = Doc::new(name(&path), &old, None);
                        let after = Doc::new(name(&path), &new, None);
                        let view = diff::Diff::git(&after, before, staged, path)?;
                        Ok(Prepared::Diff(Box::new(view)))
                    }
                });
                let _ = tx.send(result);
                wake.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.pending = Some(rx);
        Ok(())
    }
}

impl App {
    pub(crate) fn scm_tick(&mut self, ctx: &Context) {
        if let Some(result) = self.project.git_receipt.take() {
            match result {
                Receipt::Commit(path, body) => {
                    if self.scm.messages.get(&path) == Some(&body) {
                        self.scm.messages.remove(&path);
                    }
                    self.notice(format!("Committed staged changes in {}.", name(&path)));
                }
                Receipt::Switch(branch) => {
                    self.refresh_external_files();
                    self.project.refresh();
                    self.notice(format!("Switched to {branch}."));
                }
                Receipt::Init(path) => {
                    self.scm.active = Some(path.clone());
                    self.scm.focus = true;
                    self.notice(format!("Initialized repository in {}.", name(&path)));
                }
            }
        }
        if let Some(rx) = &self.scm.pending {
            let item = match rx.try_recv() {
                Ok(item) => Some(item),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("The Git preview worker stopped.".into()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(item) = item {
                self.scm.pending = None;
                match item {
                    Ok(Prepared::Patch(title, text)) => {
                        let n = self.add(Doc::new(title, &text, None));
                        self.activate(n);
                    }
                    Ok(Prepared::Diff(view)) => {
                        self.welcome = false;
                        self.multiple = None;
                        self.extensions.selected = None;
                        self.review = Some(*view);
                        self.focus_tab = true;
                    }
                    Err(e) => self.notice(e),
                }
                ctx.request_repaint();
            }
        }
    }

    fn selected_repo(&self) -> Option<&GitStatus> {
        self.scm
            .active
            .as_deref()
            .and_then(|p| self.project.repositories().find(|r| r.root == p))
            .or_else(|| {
                self.doc()
                    .path
                    .as_deref()
                    .and_then(|p| self.project.repository_for(p))
            })
            .or_else(|| self.project.repositories().next())
    }

    pub(crate) fn scm_command(&mut self, ctx: &Context, action: Action) {
        use Action::*;
        if !self.trusted || !self.has_folder {
            self.side(Side::Git);
            return;
        }
        let intent = match action {
            GitCheckout => {
                self.scm.active = self
                    .doc()
                    .path
                    .as_deref()
                    .and_then(|p| self.project.repository_for(p))
                    .map(|r| r.root.clone());
                Intent::Switch
            }
            GitStageAll => Intent::StageAll(true),
            GitUnstageAll => Intent::StageAll(false),
            GitCommit => {
                self.side(Side::Git);
                self.scm.fold[0] = false;
                return;
            }
            GitRefresh => Intent::Refresh,
            GitOpenChanges => {
                let Some(path) = self.doc().path.clone() else {
                    self.notice("Open a tracked file first.");
                    return;
                };
                let staged = self
                    .project
                    .repository_for(&path)
                    .is_some_and(|r| !r.changes.iter().any(|c| c.path == path && !c.staged));
                Intent::Inspect(path, staged, false)
            }
            _ => return,
        };
        self.scm_request(ctx, intent);
    }

    fn scm_request(&mut self, ctx: &Context, intent: Intent) {
        if matches!(intent, Intent::None) {
            return;
        }
        let result = (|| -> Result<(), String> {
            match intent {
                Intent::None => (),
                Intent::Refresh => self.scm.refresh(&mut self.project),
                Intent::Init(root) => self.project.init_repository(&root)?,
                Intent::Select(root) => {
                    self.scm.active = Some(root);
                    self.scm.focus = true;
                }
                Intent::Switch => {
                    let root = self
                        .selected_repo()
                        .ok_or("Select a repository first.")?
                        .root
                        .clone();
                    self.scm.refresh(&mut self.project);
                    self.scm.branches = Some(Branches {
                        root,
                        text: String::new(),
                        focus: true,
                        selected: 0,
                    });
                }
                Intent::Submit => {
                    let root = self
                        .selected_repo()
                        .ok_or("Select a repository first.")?
                        .root
                        .clone();
                    let body = self.scm.messages.get(&root).cloned().unwrap_or_default();
                    if body.trim().is_empty() {
                        self.scm.focus = true;
                        return Err("Enter a commit message first.".into());
                    }
                    self.project.commit_staged(&root, body)?;
                }
                Intent::Open(path) => {
                    self.scm.pending = None;
                    self.open(path)
                }
                Intent::Run(a) => self.action(ctx, a),
                Intent::Stage(path, stage) => self.project.stage(&path, stage),
                Intent::StageAll(stage) => {
                    let root = self
                        .selected_repo()
                        .ok_or("Select a repository first.")?
                        .root
                        .clone();
                    self.project.stage_all(&root, stage)?;
                }
                Intent::Inspect(path, staged, patch) => self
                    .scm
                    .inspect(ctx, self.project.preview_change(&path, staged, patch)?)?,
                Intent::History(id) => {
                    let repo = self.selected_repo().ok_or("Select a repository first.")?;
                    let preview = self.project.preview_commit(&repo.root, &id)?;
                    self.scm.inspect(ctx, preview)?;
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.notice(e)
        }
        ctx.request_repaint();
    }

    pub(crate) fn scm_actions(&mut self, ui: &mut Ui) {
        let mut act = Intent::None;
        let mut more = Button::new(RichText::new(i::ELLIPSIS).size(16.))
            .frame(false)
            .min_size(vec2(24., 22.));
        more = more.sense(Sense::click());
        egui::containers::menu::MenuButton::from_button(more).ui(ui, |ui| {
            if self.trusted && self.has_folder {
                for (description, action) in [
                    ("Refresh", Action::GitRefresh),
                    ("Commit…", Action::GitCommit),
                    ("Stage All Changes", Action::GitStageAll),
                    ("Unstage All Changes", Action::GitUnstageAll),
                    ("Checkout to…", Action::GitCheckout),
                    ("Open Changes", Action::GitOpenChanges),
                    ("View File History", Action::FileHistory),
                    ("Show Line Blame", Action::Blame),
                ] {
                    if ui.button(description).clicked() {
                        act = Intent::Run(action);
                        ui.close()
                    }
                }
                ui.separator();
            }
            if ui.button("Hide Primary Side Bar").clicked() {
                self.sidebar = false;
                ui.close()
            }
        });
        self.scm_request(ui.ctx(), act);
    }

    pub(crate) fn git_panel(&mut self, ui: &mut Ui) {
        self.project.show_graph(self.scm.graph.all);
        let mut act = Intent::None;
        let height = ui.available_height();
        if !self.has_folder {
            Frame::NONE
                .inner_margin(Margin::symmetric(21, 12))
                .show(ui, |ui| {
                    ui.label("Open a folder to use source control.");
                    ui.add_space(10.);
                    if wide_primary_button(ui, "Open Folder", ui.available_width()).clicked() {
                        act = Intent::Run(Action::Folder)
                    }
                });
        } else if let Some(selected) = self.selected_repo().map(|r| r.root.clone()) {
            if self.project.repositories().count() > 1 {
                Frame::NONE
                    .inner_margin(Margin::symmetric(12, 2))
                    .show(ui, |ui| {
                        ComboBox::from_id_salt("repository")
                            .selected_text(name(&selected))
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for repo in self.project.repositories() {
                                    if ui
                                        .selectable_label(
                                            repo.root == selected,
                                            format!("{}  ·  {}", name(&repo.root), repo.branch),
                                        )
                                        .on_hover_text(repo.root.display().to_string())
                                        .clicked()
                                    {
                                        act = Intent::Select(repo.root.clone());
                                    }
                                }
                            });
                    });
            }
            let Some(repo) = self.project.repositories().find(|r| r.root == selected) else {
                return;
            };
            let busy = self.project.git_busy;
            let controls = ui.available_rect_before_wrap();
            let show_graph = height > 205.;
            let graph_h = if show_graph {
                self.scm.graph.height(controls.height())
            } else {
                0.
            };
            let split = controls.bottom() - graph_h;
            let upper = Rect::from_min_max(controls.min, pos2(controls.right(), split));
            ui.scope_builder(UiBuilder::new().max_rect(upper), |ui| {
                ui.shrink_clip_rect(upper);
                ui.push_id(&selected, |ui| {
                    changes(ui, repo, &mut self.scm, busy, &mut act);
                });
            });
            if show_graph {
                let lower = Rect::from_min_max(pos2(controls.left(), split), controls.max);
                ui.scope_builder(UiBuilder::new().max_rect(lower), |ui| {
                    ui.shrink_clip_rect(lower.expand2(vec2(0., 2.)));
                    self.scm.graph.show(ui, repo, &mut act);
                });
            }
            ui.advance_cursor_after_rect(controls);
        } else if self.project.git_busy {
            ui.add_space(10.);
            ui.centered_and_justified(|ui| ui.spinner());
        } else {
            Frame::NONE.inner_margin(Margin::symmetric(21,12)).show(ui,|ui|{
                ui.label("The folder currently open doesn't have a Git repository. You can initialize one to track changes.");
                ui.add_space(10.);
                for root in self.project.folders(){
                    let label=if self.project.folders().len()>1 {format!("Initialize {}",root.name)} else {"Initialize Repository".into()};
                    if wide_primary_button(ui,&label,ui.available_width()).clicked() {act=Intent::Init(root.path.clone());}
                    ui.add_space(5.);
                }
            });
        }
        self.scm_request(ui.ctx(), act);
    }
}

fn button(ui: &mut Ui, area: Rect, id: impl std::hash::Hash, glyph: &str, hint: &str) -> Response {
    let resp = ui.interact(area, ui.make_persistent_id(id), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
    let (hover, press) = button_motion(ui, &resp);
    let p = ui.painter();
    if hover > 0. {
        p.rect_filled(
            area.shrink(1. + press),
            4,
            colors().hover.gamma_multiply(hover),
        );
    }
    p.text(
        area.center() + vec2(0., press * 0.7),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(16.),
        colors().text,
    );
    if resp.has_focus() {
        p.rect_stroke(
            area,
            3,
            Stroke::new(1.0_f32, colors().focus),
            StrokeKind::Inside,
        );
    }
    resp.on_hover_text(hint)
        .on_hover_cursor(CursorIcon::PointingHand)
}

fn row(ui: &mut Ui, height: f32) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    r
}
fn tool(r: Rect, n: usize) -> Rect {
    Rect::from_center_size(
        pos2(r.right() - 19. - n as f32 * 24., r.center().y),
        vec2(22., 22.),
    )
}
fn header(ui: &mut Ui, r: Rect, label: &str, folded: &mut bool, end: f32) -> Response {
    let mut hot = r;
    hot.max.x = hot.max.x.min(end.max(hot.left()));
    let response = ui.interact(hot, ui.make_persistent_id(("fold", label)), Sense::click());
    if response.clicked() {
        *folded = !*folded
    }
    let p = ui.painter_at(hot);
    p.text(
        hot.left_center() + vec2(19., 0.),
        Align2::CENTER_CENTER,
        if *folded {
            i::CHEVRON_RIGHT
        } else {
            i::CHEVRON_DOWN
        },
        FontId::proportional(16.),
        colors().text,
    );
    p.text(
        hot.left_center() + vec2(29., 0.),
        Align2::LEFT_CENTER,
        label,
        semibold(12.),
        colors().text,
    );
    response
}

fn changes(ui: &mut Ui, repo: &GitStatus, state: &mut State, busy: bool, act: &mut Intent) {
    let r = row(ui, 28.);
    header(ui, r, "Changes", &mut state.fold[0], tool(r, 2).left());
    if button(ui, tool(r, 2), "commit", i::CHECK, "Commit Staged Changes").clicked() {
        *act = Intent::Submit;
    }
    if busy {
        ui.put(tool(r, 1).shrink(3.), Spinner::new().size(14.));
    } else if button(ui, tool(r, 1), "reload", i::REFRESH, "Refresh").clicked() {
        *act = Intent::Refresh;
    }
    let more = button(ui, tool(r, 0), "extra", i::ELLIPSIS, "More Actions");
    Popup::menu(&more).show(|ui| {
        if ui.button("Switch Branch…").clicked() {
            *act = Intent::Switch;
            ui.close()
        }
        if ui.button("Stage All Changes").clicked() {
            *act = Intent::StageAll(true);
            ui.close()
        }
        if ui.button("Unstage All Changes").clicked() {
            *act = Intent::StageAll(false);
            ui.close()
        }
        ui.separator();
        if ui.button("View File History").clicked() {
            *act = Intent::Run(Action::FileHistory);
            ui.close()
        }
        if ui.button("Show Line Blame").clicked() {
            *act = Intent::Run(Action::Blame);
            ui.close()
        }
    });
    if state.fold[0] {
        return;
    }
    let message = state.messages.entry(repo.root.clone()).or_default();
    ui.add_space(4.);
    let input = row(
        ui,
        26. + (message.lines().count().clamp(1, 5) - 1) as f32 * 18.,
    )
    .shrink2(vec2(13., 0.));
    let hint = format!(
        "Message ({}+Enter to commit on \"{}\")",
        if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        },
        repo.branch
    );
    let id = ui.make_persistent_id("scm-message");
    if state.focus {
        ui.memory_mut(|m| m.request_focus(id));
        state.focus = false
    }
    let focused = ui.memory(|m| m.has_focus(id));
    let submit = focused && ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
    ui.painter().rect(
        input,
        4,
        colors().input_bg,
        Stroke::new(
            1.0_f32,
            if focused {
                colors().focus
            } else {
                colors().input_edge
            },
        ),
        StrokeKind::Inside,
    );
    let edit_area = input.shrink2(vec2(6., 4.));
    ui.scope_builder(UiBuilder::new().max_rect(edit_area), |ui| {
        ui.shrink_clip_rect(edit_area);
        ui.spacing_mut().interact_size.y = 17.;
        ScrollArea::vertical()
            .id_salt("message-scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(message)
                        .id(id)
                        .hint_text(RichText::new(hint).color(colors().dim))
                        .font(FontId::proportional(13.))
                        .frame(false)
                        .desired_rows(1)
                        .desired_width(f32::INFINITY)
                        .margin(Margin::ZERO),
                );
            });
    });
    ui.add_space(14.);
    let commit = row(ui, 26.).shrink2(vec2(13., 0.));
    let split = commit.right() - 26.;
    let main = Rect::from_min_max(commit.min, pos2(split, commit.bottom()));
    let extra = Rect::from_min_max(pos2(split, commit.top()), commit.max);
    let primary = ui.interact(main, ui.make_persistent_id("commit-staged"), Sense::click());
    let choose = ui.interact(extra, ui.make_persistent_id("commit-menu"), Sense::click());
    let (over, press) = button_motion(ui, &primary);
    let p = ui.painter();
    let fg = colors().button_fg;
    let c = colors().blue.lerp_to_gamma(colors().button_hover, over);
    p.rect_filled(commit, 4, c);
    p.vline(
        split,
        commit.top() + 5.0..=commit.bottom() - 5.,
        Stroke::new(1.0_f32, fg.gamma_multiply(0.35)),
    );
    p.text(
        main.center() + vec2(-22., press),
        Align2::CENTER_CENTER,
        i::CHECK,
        FontId::proportional(16.),
        fg,
    );
    p.text(
        main.center() + vec2(11., press),
        Align2::CENTER_CENTER,
        "Commit",
        semibold(12.),
        fg,
    );
    p.text(
        extra.center(),
        Align2::CENTER_CENTER,
        i::CHEVRON_DOWN,
        FontId::proportional(16.),
        fg,
    );
    if primary.has_focus() {
        p.rect_stroke(
            main.shrink(2.),
            2,
            Stroke::new(1.0_f32, fg),
            StrokeKind::Inside,
        );
    }
    if (submit
        || primary
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Commit staged changes with this message")
            .clicked())
        && !busy
    {
        *act = Intent::Submit;
    }
    let choose = choose
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("More Commit Actions");
    Popup::menu(&choose).show(|ui| {
        if ui.button("Commit Staged").clicked() {
            *act = Intent::Submit;
            ui.close()
        }
        if ui.button("Stage All Changes").clicked() {
            *act = Intent::StageAll(true);
            ui.close()
        }
        if ui.button("Clear Commit Message").clicked() {
            message.clear();
            ui.close()
        }
    });
    ui.add_space(5.);
    let staged = repo.changes.partition_point(|c| c.staged);
    ScrollArea::vertical()
        .id_salt("scm-changes")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (ix, group) in [&repo.changes[..staged], &repo.changes[staged..]]
                .into_iter()
                .enumerate()
            {
                if group.is_empty() {
                    continue;
                }
                let staged = ix == 0;
                ui.push_id(("git-section", ix), |ui| {
                    let r = row(ui, 22.).shrink2(vec2(5., 0.));
                    let hover = ui.rect_contains_pointer(r);
                    let label = if staged { "Staged Changes" } else { "Changes" };
                    let count = group.len().to_string();
                    let width = 19. + (count.len() - 1) as f32 * 6.;
                    let badge = Rect::from_center_size(
                        pos2(r.right() - 6. - width * 0.5, r.center().y),
                        vec2(width, 19.),
                    );
                    let ctrl =
                        Rect::from_center_size(badge.left_center() - vec2(14., 0.), vec2(22., 22.));
                    let h = ui.interact(
                        Rect::from_min_max(r.min, pos2(ctrl.left().max(r.left()), r.bottom())),
                        ui.make_persistent_id("section"),
                        Sense::click(),
                    );
                    if h.clicked() {
                        state.fold[ix + 1] ^= true;
                    }
                    let p = ui.painter();
                    p.text(
                        r.left_center() + vec2(19., 0.),
                        Align2::CENTER_CENTER,
                        if state.fold[ix + 1] {
                            i::CHEVRON_RIGHT
                        } else {
                            i::CHEVRON_DOWN
                        },
                        FontId::proportional(16.),
                        colors().dim,
                    );
                    p.text(
                        r.left_center() + vec2(30., 0.),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(13.),
                        colors().text,
                    );
                    p.rect_filled(badge, 10, colors().blue);
                    p.text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        count,
                        semibold(11.),
                        colors().button_fg,
                    );
                    if hover
                        && button(
                            ui,
                            ctrl,
                            "bulk",
                            if staged { i::REMOVE } else { i::ADD },
                            if staged {
                                "Unstage All Changes"
                            } else {
                                "Stage All Changes"
                            },
                        )
                        .clicked()
                    {
                        *act = Intent::StageAll(!staged);
                    }
                    if !state.fold[ix + 1] {
                        // Skip invisible rows without allocating response IDs for
                        // each of a large repository's thousands of changed files.
                        let y = ui.cursor().min.y;
                        let first =
                            (((ui.clip_rect().top() - y) / 22.).floor() as usize).min(group.len());
                        let last = (((ui.clip_rect().bottom() - y) / 22.).ceil() as usize)
                            .clamp(first, group.len());
                        ui.add_space(first as f32 * 22.);
                        for c in &group[first..last] {
                            change_row(ui, repo, c, act);
                        }
                        ui.add_space((group.len() - last) as f32 * 22.);
                    }
                });
            }
        });
}

pub(crate) fn decoration(status: char) -> (&'static str, Color32, &'static str) {
    let t = colors();
    match status {
        '?' => ("U", t.git_untracked, "Untracked"),
        'U' => ("!", t.git_conflict, "Conflicting"),
        'D' => ("D", t.git_deleted, "Deleted"),
        'R' => ("R", t.git_added, "Renamed"),
        'A' => ("A", t.git_added, "Added"),
        'C' => ("C", t.git_added, "Copied"),
        _ => ("M", t.git_modified, "Modified"),
    }
}

fn change_row(ui: &mut Ui, repo: &GitStatus, c: &Change, act: &mut Intent) {
    let r = row(ui, 22.).shrink2(vec2(5., 0.));
    let hover = ui.rect_contains_pointer(r);
    let id = ui.make_persistent_id((&c.path, c.staged));
    let mut body = r;
    let x = r.right() - 39.;
    if hover {
        body.max.x = x - 37.;
    }
    let click = ui.interact(body, id, Sense::click());
    let p = ui.painter();
    if hover || click.has_focus() {
        p.rect_filled(
            r,
            4,
            if click.has_focus() {
                colors().list_selected
            } else {
                colors().hover
            },
        );
    }
    let (badge, fg, tip) = decoration(c.status);
    let label = name(&c.path);
    let mut clip = r;
    clip.max.x = if hover { body.right() } else { r.right() - 30. };
    let text = p.with_clip_rect(clip);
    let file = text.text(
        r.left_center() + vec2(38., 0.),
        Align2::LEFT_CENTER,
        &label,
        if hover {
            semibold(13.)
        } else {
            FontId::proportional(13.)
        },
        colors().text,
    );
    if let Some(dir) = c
        .path
        .parent()
        .and_then(|d| d.strip_prefix(&repo.root).ok())
    {
        text.text(
            file.right_center() + vec2(5., 0.),
            Align2::LEFT_CENTER,
            dir.to_string_lossy(),
            FontId::proportional(11.),
            colors().dim,
        );
    }
    p.text(
        pos2(r.right() - 16., r.center().y),
        Align2::CENTER_CENTER,
        badge,
        semibold(11.),
        fg,
    );
    let click = click.on_hover_text(format!("{} • {tip}", c.path.display()));
    if click.clicked() {
        *act = Intent::Inspect(c.path.clone(), c.staged, false)
    }
    if click.double_clicked() && c.status != 'D' {
        *act = Intent::Open(c.path.clone());
    }
    click.context_menu(|ui| {
        if ui.button("Open Changes").clicked() {
            *act = Intent::Inspect(c.path.clone(), c.staged, false);
            ui.close()
        }
        if ui.button("Open Patch").clicked() {
            *act = Intent::Inspect(c.path.clone(), c.staged, true);
            ui.close()
        }
        if c.status != 'D' && ui.button("Open File").clicked() {
            *act = Intent::Open(c.path.clone());
            ui.close()
        }
        ui.separator();
        if ui
            .button(if c.staged {
                "Unstage Changes"
            } else {
                "Stage Changes"
            })
            .clicked()
        {
            *act = Intent::Stage(c.path.clone(), !c.staged);
            ui.close()
        }
        if ui.button("Copy Path").clicked() {
            ui.ctx().copy_text(c.path.to_string_lossy().to_string());
            ui.close()
        }
    });
    if hover {
        let target = Rect::from_center_size(pos2(x, r.center().y), vec2(22., 22.));
        if button(
            ui,
            target,
            id.with("stage"),
            if c.staged { i::REMOVE } else { i::ADD },
            if c.staged {
                "Unstage Changes"
            } else {
                "Stage Changes"
            },
        )
        .clicked()
        {
            *act = Intent::Stage(c.path.clone(), !c.staged);
        }
        if c.status != 'D'
            && button(
                ui,
                target.translate(vec2(-23., 0.)),
                id.with("open"),
                i::GO_TO_FILE,
                "Open File",
            )
            .clicked()
        {
            *act = Intent::Open(c.path.clone());
        }
    }
}

impl App {
    pub(crate) fn scm_picker(&mut self, ctx: &Context) {
        let Some(mut picker) = self.scm.branches.take() else {
            return;
        };
        let Some(repo) = self.project.repositories().find(|r| r.root == picker.root) else {
            return;
        };
        if !self.trusted || ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        let opening = picker.focus;
        let mut pick = None;
        let width = (ctx.content_rect().width() - 24.).clamp(195., 590.);
        let mut keyboard = false;
        let mut open = true;
        let busy = self.project.git_busy;
        let popup = Window::new("Checkout to…")
            .id(Id::new("scm-checkout"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .movable(false)
            .anchor(Align2::CENTER_TOP, [0., 36.])
            .fixed_size(vec2(width, 30.))
            .frame(
                Frame::window(&ctx.style())
                    .fill(colors().quick_bg)
                    .inner_margin(6),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                let edit = ui.add_sized(
                    vec2(width, 26.),
                    TextEdit::singleline(&mut picker.text)
                        .hint_text("Select a branch to check out or enter a name to create one"),
                );
                if picker.focus {
                    edit.request_focus();
                    picker.focus = false;
                }
                if edit.changed() {
                    picker.selected = 0;
                }
                let needle = picker.text.trim();
                let lower = needle.to_lowercase();
                let mut choices = Vec::new();
                for b in repo
                    .graph
                    .branches
                    .iter()
                    .filter(|b| b.to_lowercase().contains(&lower))
                {
                    choices.push((b.as_str(), false));
                }
                if !needle.is_empty() && !repo.graph.branches.iter().any(|b| b == needle) {
                    choices.push((needle, true));
                }
                if choices.is_empty() {
                    ui.label(if busy {
                        "Reading branches…"
                    } else {
                        "Type a branch name to create a branch."
                    });
                } else {
                    if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
                        picker.selected = (picker.selected + 1) % choices.len();
                        keyboard = true;
                    } else if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
                        picker.selected = (picker.selected + choices.len() - 1) % choices.len();
                        keyboard = true;
                    }
                    picker.selected = picker.selected.min(choices.len() - 1);
                    ui.add_space(5.);
                    ui.spacing_mut().item_spacing.y = 0.;
                    let mut list = ScrollArea::vertical().id_salt("branches").max_height(280.);
                    if keyboard {
                        list = list
                            .vertical_scroll_offset(picker.selected.saturating_sub(6) as f32 * 24.);
                    }
                    list.show_rows(ui, 24., choices.len(), |ui, visible| {
                        for index in visible {
                            let (branch, new) = choices[index];
                            let active = branch == repo.branch;
                            let label = if new {
                                format!("{}  Create new branch…   {branch}", i::ADD)
                            } else {
                                format!("{}  {branch}", i::GIT_BRANCH)
                            };
                            let (area, click) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 24.),
                                Sense::click(),
                            );
                            let p = ui.painter_at(area);
                            let selected = index == picker.selected;
                            if selected || click.hovered() {
                                p.rect_filled(
                                    area,
                                    4,
                                    if selected {
                                        colors().quick_selected
                                    } else {
                                        colors().hover
                                    },
                                );
                            }
                            let fg = if selected {
                                colors().quick_selected_fg
                            } else {
                                colors().text
                            };
                            p.text(
                                area.left_center() + vec2(8., 0.),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(13.),
                                fg,
                            );
                            if active {
                                p.text(
                                    area.right_center() - vec2(10., 0.),
                                    Align2::RIGHT_CENTER,
                                    "current",
                                    FontId::proportional(12.),
                                    colors().dim,
                                );
                            }
                            if (click.clicked()
                                || (selected && ctx.input(|i| i.key_pressed(Key::Enter))))
                                && !busy
                            {
                                if !active {
                                    pick = Some((branch.to_owned(), new));
                                }
                                open = false;
                            }
                        }
                    });
                }
                if !repo.changes.is_empty() {
                    ui.add_space(6.);
                    ui.colored_label(
                        colors().dim,
                        "Commit or set aside your changes before switching branches.",
                    );
                }
            });
        if let Some((branch, new)) = pick {
            if self
                .docs
                .iter()
                .any(|d| d.dirty() && d.path.as_ref().is_some_and(|p| p.starts_with(&picker.root)))
            {
                self.notice("Save your unsaved editors before switching branches.");
            } else if let Err(e) = self.project.switch_branch(&picker.root, branch, new) {
                self.notice(e)
            }
        } else if open && (opening || !popup.is_some_and(|r| r.response.clicked_elsewhere())) {
            self.scm.branches = Some(picker);
        }
    }
}
