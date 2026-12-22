//! Source control graph. Follow the first parent on a lane and draw
//! joining edges whenever two lanes converge on the same ancestor.
use super::*;
use project::git_service::Commit;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct View {
    pub all: bool,
    folded: bool,
    requested: Option<f32>,
    focus_head: bool,
    selected: String,
    find: Option<String>,
    focus: bool,
    cached: Vec<String>,
    lanes: Vec<Node>,
}

#[derive(Default, Debug)]
struct Node {
    lane: usize,
    /// Edges use top, middle and bottom half-row coordinates.
    lines: Vec<(usize, i8, usize, i8)>,
    span: usize,
}

fn layout(commits: &[Commit]) -> Vec<Node> {
    let mut tracks: Vec<&str> = Vec::new();
    let mut nodes = Vec::with_capacity(commits.len());
    for c in commits {
        let start = tracks.iter().position(|&s| s == c.id);
        let lane = start.unwrap_or(tracks.len());
        let mut next = tracks.clone();
        if start.is_some() {
            next.remove(lane);
        }
        let mut insertion = lane;
        for parent in &c.parents {
            if !next.contains(&parent.as_str()) {
                next.insert(insertion, parent.as_str());
                insertion += 1;
            }
        }
        let mut node = Node {
            lane,
            span: next.len().max(tracks.len()).max(lane + 1),
            ..Default::default()
        };
        for (from, id) in tracks.iter().enumerate() {
            if Some(from) == start {
                node.lines.push((from, -1, lane, 0));
            } else if let Some(to) = next.iter().position(|v| v == id) {
                node.lines.push((from, -1, to, 1));
            }
        }
        for parent in &c.parents {
            if let Some(to) = next.iter().position(|v| *v == parent) {
                node.lines.push((lane, 0, to, 1));
            }
        }
        tracks = next;
        nodes.push(node);
    }
    nodes
}

fn age(time: u64) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(time);
    for (n, label) in [
        (31_536_000, "year"),
        (2_592_000, "month"),
        (86_400, "day"),
        (3600, "hour"),
        (60, "minute"),
    ] {
        if secs >= n {
            let count = secs / n;
            return format!("{count} {label}{} ago", if count == 1 { "" } else { "s" });
        }
    }
    "just now".into()
}

impl View {
    pub fn height(&self, h: f32) -> f32 {
        if self.folded {
            29.
        } else {
            self.requested
                .unwrap_or((h * 0.50).round())
                .clamp(72., (h - 135.).max(72.))
        }
    }

    pub fn show(&mut self, ui: &mut Ui, repo: &GitStatus, act: &mut Intent) {
        let graph = &repo.graph;
        let r = row(ui, 28.);
        let rail = Rect::from_center_size(r.center_top(), vec2(r.width() - 18., 5.));
        let drag = ui
            .interact(rail, ui.make_persistent_id("graph-size"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeVertical);
        if drag.dragged() {
            self.folded = false;
            if let Some(point) = drag.interact_pointer_pos() {
                self.requested = Some((ui.max_rect().bottom() - point.y).max(72.));
            }
        }
        ui.painter().hline(
            rail.x_range(),
            r.top(),
            Stroke::new(
                1.0_f32,
                if drag.hovered() || drag.dragged() {
                    colors().focus
                } else {
                    colors().line
                },
            ),
        );
        let width = r.width();
        let wide = width >= 272.;
        let tools = if wide { 4 } else { 1 };
        let filter = tool(r, tools);
        let branch =
            Rect::from_center_size(pos2(filter.left() - 43., r.center().y), vec2(54., 22.));
        let limit = if width >= 232. {
            branch.left()
        } else {
            filter.left()
        };
        header(ui, r, "Graph", &mut self.folded, limit);
        if width >= 232. {
            let b = ui
                .interact(
                    branch,
                    ui.make_persistent_id("graph-branch"),
                    Sense::click(),
                )
                .on_hover_text("Change branch or create a new branch");
            let p = ui.painter();
            if b.hovered() {
                p.rect_filled(branch, 4, colors().hover);
            }
            p.text(
                branch.left_center() + vec2(8., 0.),
                Align2::CENTER_CENTER,
                i::GIT_BRANCH,
                FontId::proportional(16.),
                colors().dim,
            );
            p.text(
                branch.left_center() + vec2(17., 0.),
                Align2::LEFT_CENTER,
                if graph.all_branches { "All" } else { "Auto" },
                FontId::proportional(11.),
                colors().dim,
            );
            if b.clicked() {
                *act = Intent::Switch;
            }
        }
        if button(
            ui,
            filter,
            "graph-head",
            "\u{ebf8}",
            "Reveal Current Commit",
        )
        .clicked()
        {
            self.focus_head = true;
            self.find = None;
            self.folded = false;
        }
        if wide {
            if button(ui, tool(r, 3), "graph-search", i::SEARCH, "Search Commits").clicked() {
                self.find = if self.find.is_some() {
                    None
                } else {
                    Some(String::new())
                };
                self.focus = true;
                self.folded = false;
            }
            if button(
                ui,
                tool(r, 2),
                "graph-mode",
                i::FILTER,
                "Toggle All Branches",
            )
            .clicked()
            {
                self.all = !self.all;
                *act = Intent::Refresh;
            }
            if button(ui, tool(r, 1), "graph-refresh", i::REFRESH, "Refresh Graph").clicked() {
                *act = Intent::Refresh
            }
        }
        let more = button(ui, tool(r, 0), "graph-more", i::ELLIPSIS, "Graph Options");
        Popup::menu(&more).show(|ui| {
            if ui.button("Checkout to…").clicked() {
                *act = Intent::Switch;
                ui.close()
            }
            if ui.checkbox(&mut self.all, "Show All Branches").changed() {
                *act = Intent::Refresh;
                ui.close()
            }
            if ui.button("Search Commits…").clicked() {
                self.find = Some(String::new());
                self.focus = true;
                self.folded = false;
                ui.close()
            }
            if ui.button("Reset Graph Height").clicked() {
                self.requested = None;
                ui.close()
            }
            if ui.button("Refresh").clicked() {
                *act = Intent::Refresh;
                ui.close()
            }
        });
        if self.folded {
            return;
        }
        if let Some(error) = &graph.error {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 4))
                .show(ui, |ui| ui.colored_label(colors().red, error));
        }
        if let Some(query) = &mut self.find {
            let mut r = row(ui, 28.).shrink2(vec2(12., 2.));
            r.max.x -= 24.;
            let search = ui.put(
                r,
                TextEdit::singleline(query)
                    .hint_text("Search by commit, author or branch…")
                    .desired_width(r.width()),
            );
            if self.focus {
                search.request_focus();
                self.focus = false
            }
            if button(
                ui,
                Rect::from_center_size(r.right_center() + vec2(14., 0.), vec2(21., 21.)),
                "graph-close",
                i::CLOSE,
                "Close Search",
            )
            .clicked()
                || (search.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)))
            {
                self.find = None;
            }
        }
        if graph.commits.is_empty() {
            if graph.error.is_none() {
                Frame::NONE
                    .inner_margin(12)
                    .show(ui, |ui| ui.colored_label(colors().dim, "No commits yet."));
            }
            return;
        }
        let needle = self
            .find
            .as_ref()
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default();
        let matches = graph
            .commits
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                needle.is_empty()
                    || c.id.starts_with(&needle)
                    || c.subject.to_lowercase().contains(&needle)
                    || c.author.to_lowercase().contains(&needle)
                    || c.refs.iter().any(|v| v.to_lowercase().contains(&needle))
            })
            .collect::<Vec<_>>();
        if matches.is_empty() {
            Frame::NONE.inner_margin(12).show(ui, |ui| {
                ui.colored_label(colors().dim, "No matching commits.")
            });
            return;
        }
        if self.cached.len() != graph.commits.len()
            || self
                .cached
                .iter()
                .zip(&graph.commits)
                .any(|(s, c)| s != &c.id)
        {
            self.cached = graph.commits.iter().map(|c| c.id.clone()).collect();
            self.lanes = layout(&graph.commits);
        }
        let mut list = ScrollArea::vertical()
            .id_salt(("commit-graph", &repo.root))
            .auto_shrink([false, true]);
        if std::mem::take(&mut self.focus_head)
            && let Some(id) = &graph.head
            && let Some(index) = matches.iter().position(|(_, c)| &c.id == id)
        {
            list = list.vertical_scroll_offset(index.saturating_sub(2) as f32 * 22.);
            self.selected = id.clone();
        }
        list.show_rows(ui, 22., matches.len(), |ui, visible| {
            for n in visible {
                let (index, commit) = matches[n];
                let lane = &self.lanes[index];
                let head = graph.head.as_ref() == Some(&commit.id);
                let r = row(ui, 22.).shrink2(vec2(5., 0.));
                let item = ui.interact(r, ui.make_persistent_id(&commit.id), Sense::click());
                let p = ui.painter_at(r);
                if self.selected == commit.id || item.has_focus() {
                    p.rect_filled(r, 4, colors().list_selected);
                } else if item.hovered() {
                    p.rect_filled(r, 4, colors().hover);
                }
                let chroma = |n: usize| {
                    [
                        if colors().dark {
                            Color32::from_rgb(84, 166, 255)
                        } else {
                            colors().blue
                        },
                        colors().orange,
                        colors().green,
                        colors().red,
                    ][n % 4]
                };
                let mut x = r.left() + 11.;
                let slots = if needle.is_empty() {
                    lane.span.clamp(1, 5)
                } else {
                    1
                };
                let point = |s: usize, level: i8| {
                    pos2(
                        x + s.min(slots - 1) as f32 * 12.,
                        r.center().y + level as f32 * 11.,
                    )
                };
                if needle.is_empty() {
                    for &(from, a, to, b) in &lane.lines {
                        p.line_segment(
                            [point(from, a), point(to, b)],
                            Stroke::new(1.0_f32, chroma(from.max(to))),
                        );
                    }
                }
                let hue = chroma(lane.lane);
                let center = point(lane.lane, 0);
                if head {
                    p.circle(center, 5., colors().panel, Stroke::new(2.0_f32, hue));
                } else {
                    p.circle_filled(center, 4., hue);
                }
                x += 11. + 12. * (slots - 1) as f32;
                let mut end = r.right() - 4.;
                if let Some(reference) = commit.refs.first() {
                    let text =
                        p.layout_no_wrap(reference.clone(), FontId::proportional(11.), colors().bg);
                    let width = (text.size().x + 25.).min(r.width() * 0.4);
                    let tag = Rect::from_center_size(
                        pos2(end - width * 0.5, r.center().y),
                        vec2(width, 18.),
                    );
                    p.rect_filled(tag, 10, hue);
                    p.text(
                        tag.left_center() + vec2(9., 0.),
                        Align2::CENTER_CENTER,
                        i::GIT_COMMIT,
                        FontId::proportional(14.),
                        colors().bg,
                    );
                    p.with_clip_rect(tag.shrink(2.)).galley(
                        tag.left_center() + vec2(17., -text.size().y * 0.5),
                        text,
                        colors().bg,
                    );
                    end = tag.left() - 4.;
                }
                let section = Rect::from_min_max(pos2(x, r.top()), pos2(end, r.bottom()));
                let label = p.with_clip_rect(section);
                let subject = label.text(
                    section.left_center(),
                    Align2::LEFT_CENTER,
                    &commit.subject,
                    if head {
                        semibold(13.)
                    } else {
                        FontId::proportional(13.)
                    },
                    colors().text,
                );
                if subject.right() < end - 12. {
                    label.text(
                        subject.right_center() + vec2(6., 0.),
                        Align2::LEFT_CENTER,
                        &commit.author,
                        FontId::proportional(11.),
                        colors().dim,
                    );
                }
                if item.clicked() {
                    self.selected = commit.id.clone();
                    *act = Intent::History(commit.id.clone());
                }
                item.context_menu(|ui| {
                    if ui.button("Open Commit").clicked() {
                        *act = Intent::History(commit.id.clone());
                        ui.close()
                    }
                    if ui.button("Copy Commit ID").clicked() {
                        ui.ctx().copy_text(commit.id.clone());
                        ui.close()
                    }
                    if ui.button("Copy Commit Message").clicked() {
                        ui.ctx().copy_text(commit.subject.clone());
                        ui.close()
                    }
                });
                item.on_hover_ui(|ui| {
                    ui.strong(&commit.subject);
                    ui.label(format!("{}  ·  {}", commit.author, age(commit.time)));
                    ui.monospace(&commit.id[..12]);
                    if !commit.refs.is_empty() {
                        ui.label(commit.refs.join(", "));
                    }
                });
            }
        });
    }
}
