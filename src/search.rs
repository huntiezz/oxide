//! Search sidebar following Code - OSS searchView, searchWidget and searchTree.
use super::*;
use crate::style::palette as colors;
use Action::*;
use egui::text::LayoutJob;
use icons as i;

#[derive(Default)]
pub struct SearchView {
    closed: HashSet<PathBuf>,
    replace: bool,
    replacement: String,
    details: bool,
    include: String,
    exclude: String,
    active: Option<usize>,
    list: bool,
    rows: Option<Results>,
    overlay: Option<Overlay>,
    patterns: std::cell::RefCell<[PathPatterns; 2]>,
}
#[derive(Default)]
struct Results {
    items: Vec<Item>,
    files: usize,
    count: usize,
    source_len: usize,
}
struct Overlay {
    path: PathBuf,
    revision: u64,
    hits: usize,
    ranges: Vec<std::ops::Range<usize>>,
}
impl SearchView {
    pub fn reset(&mut self) {
        self.active = None;
        self.closed.clear();
        self.invalidate();
    }
    fn invalidate(&mut self) {
        self.rows = None;
        self.overlay = None;
    }
    pub(super) fn as_list(&self) -> bool {
        self.list
    }
    pub(super) fn toggle_grouping(&mut self) {
        self.list = !self.list;
        self.rows = None;
    }
    pub(crate) fn matches(
        &mut self,
        project: &Project,
        q: &Query,
        d: &Doc,
    ) -> &[std::ops::Range<usize>] {
        let Some(path) = d.path.as_deref() else {
            return &[];
        };
        if q.text.is_empty() {
            return &[];
        }
        if self.overlay.as_ref().is_none_or(|o| {
            o.revision != d.b.revision || o.hits != project.hits.len() || o.path != path
        }) {
            let mut ranges = Vec::new();
            if self.file_ok(project, path) {
                if d.dirty() && d.b.rope.len_bytes() <= 128 * 1024 && project.contains(path) {
                    // Apply the same query to unsaved text, without writing
                    // the buffer or changing the workspace search results.
                    ranges = d.b.find_all(&q.text, q.case, q.word, q.regex);
                } else {
                    let mut line = None;
                    for h in project
                        .hits
                        .iter()
                        .filter(|h| h.path == path && h.line < d.b.lines())
                    {
                        if line.is_none_or(|(n, _, _, _)| n != h.line) {
                            let s = d.b.rope.line(h.line);
                            let len = s
                                .len_chars()
                                .saturating_sub(usize::from(h.line + 1 < d.b.lines()));
                            let valid = !d.dirty()
                                || (len <= 4096 && h.matches_line(&s.slice(..len).to_string()));
                            line = Some((h.line, d.b.rope.line_to_char(h.line), len, valid));
                        }
                        if let Some((_, start, len, true)) = line
                            && h.column < h.end_column
                            && h.end_column <= len
                        {
                            ranges.push(start + h.column..start + h.end_column);
                        }
                    }
                }
            }
            ranges.truncate(10_000);
            self.overlay = Some(Overlay {
                path: path.to_owned(),
                revision: d.b.revision,
                hits: project.hits.len(),
                ranges,
            });
        }
        &self.overlay.as_ref().unwrap().ranges
    }
    fn results(&self, project: &Project) -> Results {
        let hits = &project.hits;
        let mut out = Results {
            source_len: hits.len(),
            ..Default::default()
        };
        let mut files = Vec::new();
        let mut n = 0;
        while n < hits.len() {
            let path = &hits[n].path;
            let mut last = n + 1;
            while last < hits.len() && hits[last].path == *path {
                last += 1;
            }
            if self.file_ok(project, path) {
                files.push((n, last - n));
                out.files += 1;
                out.count += last - n;
            }
            n = last;
        }
        let add_file = |items: &mut Vec<Item>, (ix, n): (usize, usize), nested: bool| {
            items.push(Item::File(ix, n, nested));
            if !self.closed.contains(&hits[ix].path) {
                items.extend((ix..ix + n).map(|i| Item::Match(i, nested)));
            }
        };
        let parent = |ix: usize| hits[ix].path.parent().unwrap_or(&project.root);
        // Keep a single common directory compact. In tree view additional
        // directory branches are collapsible and preserve their own counts.
        if self.list
            || files
                .first()
                .is_none_or(|&(first, _)| files.iter().all(|&(i, _)| parent(i) == parent(first)))
        {
            for file in files {
                add_file(&mut out.items, file, false);
            }
        } else {
            let mut groups = std::collections::BTreeMap::<&Path, Vec<_>>::new();
            for f in files {
                groups.entry(parent(f.0)).or_default().push(f);
            }
            for (path, entries) in groups {
                let relative = project.relative_path(path);
                let nested = !relative.as_os_str().is_empty();
                if nested {
                    let count = entries.iter().map(|(_, n)| *n).sum();
                    out.items.push(Item::Directory(
                        path.to_owned(),
                        relative.display().to_string(),
                        count,
                    ));
                    if self.closed.contains(path) {
                        continue;
                    }
                }
                for file in entries {
                    add_file(&mut out.items, file, nested);
                }
            }
        }
        out
    }
    fn file_ok(&self, project: &Project, p: &Path) -> bool {
        if self.include.is_empty() && self.exclude.is_empty() {
            return true;
        }
        let path = project.relative_path(p);
        let mut patterns = self.patterns.borrow_mut();
        (self.include.trim().is_empty() || patterns[0].contains(&self.include, &path))
            && !patterns[1].contains(&self.exclude, &path)
    }
}
#[derive(Default)]
struct PathPatterns {
    raw: String,
    matcher: Option<ignore::gitignore::Gitignore>,
}
impl PathPatterns {
    fn contains(&mut self, query: &str, path: &Path) -> bool {
        if query.trim().is_empty() || path.has_root() {
            return false;
        }
        if self.raw != query {
            query.clone_into(&mut self.raw);
            let mut builder = ignore::gitignore::GitignoreBuilder::new(".");
            let _ = builder.case_insensitive(true);
            // Split file filters between globs, never inside a brace group
            // such as **/*.{js,ts} or a character class containing a comma.
            let mut depth = 0usize;
            let fields = query.split(|c| match c {
                '{' | '[' => {
                    depth += 1;
                    false
                }
                '}' | ']' => {
                    depth = depth.saturating_sub(1);
                    false
                }
                ',' => depth == 0,
                _ => false,
            });
            for part in fields.map(str::trim).filter(|s| !s.is_empty()) {
                let pattern = part.replace('\\', "/");
                let normalized = if let Some(rooted) = pattern.strip_prefix("./") {
                    format!("/{rooted}")
                } else if pattern.contains('/')
                    && !pattern.starts_with('/')
                    && !pattern.starts_with("**/")
                {
                    format!("**/{pattern}")
                } else if pattern.starts_with('#') || pattern.starts_with('!') {
                    format!("\\{pattern}")
                } else {
                    pattern
                };
                let _ = builder.add_line(None, &normalized);
            }
            self.matcher = builder.build().ok();
        }
        self.matcher
            .as_ref()
            .is_some_and(|m| m.matched_path_or_any_parents(path, false).is_ignore())
    }
}
enum Item {
    Directory(PathBuf, String, usize),
    File(usize, usize, bool),
    Match(usize, bool),
}
/// Match Code - OSS searchTreeModel's 26 UTF-16-unit left context, cut at
/// a word boundary. Keep byte, scalar and UTF-16 offsets distinct.
fn preview_left(text: &str) -> String {
    let text = text.trim_start();
    let len = text.encode_utf16().count();
    let mut previous = false;
    let mut cut = 0;
    let mut units = 0;
    for (offset, ch) in text.char_indices() {
        if units + 26 > len {
            break;
        }
        let current = ch.is_ascii_alphanumeric() || ch == '_';
        if current != previous {
            cut = offset;
        }
        previous = current;
        units += ch.len_utf16();
    }
    if cut == 0 {
        text.to_owned()
    } else {
        format!("…{}", text[cut..].trim_start())
    }
}
fn group_row(
    ui: &mut Ui,
    r: Rect,
    path: &Path,
    directory: Option<&str>,
    parent: Option<&Path>,
    count: usize,
    folded: bool,
) {
    let p = ui.painter_at(r);
    let y = r.center().y;
    let color = colors();
    p.text(
        pos2(r.left() + 24., y),
        Align2::CENTER_CENTER,
        if folded {
            i::CHEVRON_RIGHT
        } else {
            i::CHEVRON_DOWN
        },
        FontId::proportional(16.),
        color.dim,
    );
    let at = pos2(r.left() + 43., y);
    if directory.is_some() {
        paint_folder(&p, at, path, 16., !folded);
    } else {
        paint_file(&p, at, path, 16.);
    }
    let w = 19. + count.max(1).ilog10() as f32 * 4.;
    let badge = Rect::from_center_size(pos2(r.right() - 17. - w / 2., y + 1.), vec2(w, 19.));
    let mut clip = r;
    clip.max.x = badge.left() - 6.;
    let txt = p.with_clip_rect(clip);
    let rr = txt.text(
        pos2(r.left() + 57., y - 1.),
        Align2::LEFT_CENTER,
        directory.map_or_else(|| name(path), str::to_owned),
        FontId::proportional(13.),
        color.text,
    );
    if let Some(parent) = parent {
        txt.text(
            rr.right_center() + vec2(6., 0.),
            Align2::LEFT_CENTER,
            parent.display().to_string(),
            FontId::proportional(12.),
            color.dim,
        );
    }
    p.rect_filled(badge, 10, color.quick_selected);
    p.text(
        badge.center(),
        Align2::CENTER_CENTER,
        count.to_string(),
        semibold(10.),
        color.quick_selected_fg,
    );
}
fn icon(ui: &mut Ui, r: Rect, icon: &str, label: &str, on: bool) -> bool {
    let resp = ui
        .interact(r, ui.id().with(label), Sense::click())
        .on_hover_text(label)
        .on_hover_cursor(CursorIcon::PointingHand);
    if on {
        ui.painter().rect(
            r,
            3,
            colors().select,
            Stroke::new(1f32, colors().blue),
            StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 3, colors().hover);
    }
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.),
        colors().text,
    );
    resp.clicked()
}
fn box_input(
    ui: &mut Ui,
    r: Rect,
    reserve: f32,
    s: &mut String,
    label: &str,
    focus: bool,
) -> Response {
    let id = ui.id().with(label);
    let active = focus || ui.memory(|m| m.has_focus(id));
    let p = colors();
    ui.painter().rect(
        r,
        3,
        p.input_bg,
        Stroke::new(1f32, if active { p.focus } else { p.input_edge }),
        StrokeKind::Inside,
    );
    let mut field = r.shrink2(vec2(7., 2.)).translate(vec2(0., -1.));
    field.max.x = (field.max.x - reserve).max(field.min.x + 1.);
    let mut edit = ui.new_child(UiBuilder::new().max_rect(field));
    if p.dark {
        let selection = &mut edit.visuals_mut().selection;
        selection.bg_fill = if cfg!(windows) {
            Color32::from_rgb(0, 56, 145)
        } else {
            p.quick_selected
        };
        selection.stroke.color = p.quick_selected_fg;
    }
    let resp = edit.place(
        field,
        TextEdit::singleline(s)
            .font(FontId::proportional(13.))
            .text_color(p.input_fg)
            .hint_text(label)
            .vertical_align(Align::Center)
            .frame(false)
            .margin(0)
            .id(id)
            .desired_width(field.width()),
    );
    if focus {
        resp.request_focus();
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(s.chars().count()),
            )));
        state.store(ui.ctx(), id);
    }
    resp
}
impl App {
    pub fn collapse_search(&mut self) {
        self.search_view.rows = None;
        if self.search_view.closed.is_empty() {
            self.search_view.closed = self.project.hits.iter().map(|h| h.path.clone()).collect();
        } else {
            self.search_view.closed.clear();
        }
    }
    pub fn edit_results(&mut self, replace: bool) {
        let mut allowed = HashMap::new();
        let hits: Vec<_> = self
            .project
            .hits
            .iter()
            .filter(|h| {
                *allowed.entry(h.path.as_path()).or_insert_with(|| {
                    self.search_view.file_ok(&self.project, &h.path)
                        && self.project.contains(&h.path)
                })
            })
            .take(10000)
            .cloned()
            .collect();
        if hits.is_empty() {
            self.side(Side::Search);
            return;
        }
        self.zen = false;
        self.welcome = false;
        let before = self.docs.len();
        let mut view = multi::Multi::new(&hits, &mut self.docs);
        for d in &mut self.docs[before..] {
            d.listed = false;
        }
        if replace {
            view.set_replacement(self.search_view.replacement.clone())
        }
        self.multiple = Some(view);
        self.focus_tab = true;
    }
    pub fn search_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let width = ui.available_width();
        let (top, _) = ui.allocate_exact_size(vec2(width, 34.), Sense::hover());
        let search = Rect::from_min_max(top.min + vec2(21., 6.), top.max - vec2(9., 2.));
        let center = pos2(top.left() + 12., search.center().y);
        let arrow = if self.search_view.replace {
            i::CHEVRON_DOWN
        } else {
            i::CHEVRON_RIGHT
        };
        if icon(
            ui,
            Rect::from_center_size(center, vec2(18., 22.)),
            arrow,
            "Toggle Replace",
            false,
        ) {
            self.search_view.replace = !self.search_view.replace;
        }
        let q = &mut self.search;
        let input = box_input(
            ui,
            search,
            66.,
            &mut q.text,
            "Search",
            std::mem::take(&mut q.focus),
        );
        let mut changed = input.changed();
        let focused = input.has_focus();
        for (n, (flag, ic, tip, key)) in [
            (&mut q.case, i::CASE_SENSITIVE, "Match Case (Alt+C)", Key::C),
            (
                &mut q.word,
                i::WHOLE_WORD,
                "Match Whole Word (Alt+W)",
                Key::W,
            ),
            (
                &mut q.regex,
                i::REGEX,
                "Use Regular Expression (Alt+R)",
                Key::R,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let at = search.right_center() - vec2(56. - n as f32 * 22., 0.);
            if icon(
                ui,
                Rect::from_center_size(at, vec2(21., 21.)),
                ic,
                tip,
                *flag,
            ) || (focused && ui.input_mut(|i| i.consume_key(Modifiers::ALT, key)))
            {
                *flag = !*flag;
                input.request_focus();
                changed = true
            }
        }
        let enter = input.lost_focus() && ui.input(|s| s.key_pressed(Key::Enter));
        if enter {
            input.request_focus();
        }
        if changed || enter {
            self.run_search()
        }
        if self.search_view.replace {
            let (r, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
            let bounds = Rect::from_min_max(r.min + vec2(21., 1.), r.max - vec2(36., 3.));
            box_input(
                ui,
                bounds,
                0.,
                &mut self.search_view.replacement,
                "Replace",
                false,
            );
            if icon(
                ui,
                Rect::from_center_size(r.right_center() - vec2(23., 1.), vec2(23., 22.)),
                i::REPLACE_ALL,
                "Review replacements in Search Editor",
                false,
            ) {
                clear_focus(ui.ctx());
                self.edit_results(true);
            }
        }
        let (bar, _) = ui.allocate_exact_size(vec2(width, 12.), Sense::hover());
        if icon(
            ui,
            Rect::from_center_size(bar.right_center() - vec2(20., 0.), vec2(22., 15.)),
            i::ELLIPSIS,
            "Toggle Search Details",
            self.search_view.details,
        ) {
            self.search_view.details = !self.search_view.details;
        }
        if self.search_view.details {
            let mut modified = false;
            for (cap, text) in [
                ("files to include", &mut self.search_view.include),
                ("files to exclude", &mut self.search_view.exclude),
            ] {
                let (r, _) = ui.allocate_exact_size(vec2(width, 47.), Sense::hover());
                ui.painter().text(
                    r.min + vec2(23., 0.),
                    Align2::LEFT_TOP,
                    cap,
                    FontId::proportional(12.),
                    colors().dim,
                );
                modified |= box_input(
                    ui,
                    Rect::from_min_max(r.min + vec2(21., 17.), r.max - vec2(9., 5.)),
                    0.,
                    text,
                    cap,
                    false,
                )
                .on_hover_text("Comma-separated glob patterns, e.g. src/**/*.ts, **/*.{js,jsx}")
                .changed();
            }
            if modified {
                self.search_view.invalidate();
            }
        }
        if self.search.text.is_empty() {
            return;
        }
        let hits = &self.project.hits;
        let results = self
            .search_view
            .rows
            .take()
            .filter(|r| r.source_len == hits.len())
            .unwrap_or_else(|| self.search_view.results(&self.project));
        let items = &results.items;
        let (count, files) = (results.count, results.files);
        let mut toggled = false;
        let (cap, _) = ui.allocate_exact_size(vec2(width, 20.), Sense::hover());
        ui.add_space(6.);
        let label = if self.project.searching {
            format!("Searching…   {count} results")
        } else if count == 0 {
            "No results found".to_owned()
        } else {
            format!(
                "{}{} result{} in {} file{}",
                count,
                if self.project.truncated { "+" } else { "" },
                if count == 1 { "" } else { "s" },
                files,
                if files == 1 { "" } else { "s" }
            )
        };
        let rect = ui.painter().text(
            cap.left_center() + vec2(23., -2.),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.),
            colors().dim,
        );
        let mut choice = None;
        let mut edit = false;
        if count > 0 && rect.right() + 97. < cap.right() {
            let sep = ui.painter().text(
                rect.right_center(),
                Align2::LEFT_CENTER,
                " - ",
                FontId::proportional(13.),
                colors().dim,
            );
            let r = ui.painter().text(
                sep.right_center(),
                Align2::LEFT_CENTER,
                "Open in editor",
                FontId::proportional(13.),
                colors().link,
            );
            edit = ui
                .interact(r, ui.id().with("open-results"), Sense::click())
                .on_hover_text("Edit all results in one view")
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked();
        }
        ScrollArea::vertical()
            .id_salt("search-results")
            .auto_shrink([false, false])
            .show_rows(ui, 22., items.len(), |ui, range| {
                for j in range {
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    let p = ui.painter_at(r);
                    let y = r.center().y;
                    if resp.hovered() {
                        p.rect_filled(r, 0, colors().line);
                    }
                    match items[j] {
                        Item::Directory(ref path, ref label, count) => {
                            let closed = self.search_view.closed.contains(path);
                            group_row(ui, r, path, Some(label), None, count, closed);
                            if resp.on_hover_text(path.display().to_string()).clicked() {
                                if !self.search_view.closed.remove(path) {
                                    self.search_view.closed.insert(path.clone());
                                }
                                toggled = true;
                            }
                        }
                        Item::File(ix, n, nested) => {
                            let path = &hits[ix].path;
                            let folded = self.search_view.closed.contains(path);
                            let mut row = r;
                            if nested {
                                row.min.x += 12.;
                            }
                            let relative = self.project.relative_path(path);
                            let parent = if nested { None } else { relative.parent() };
                            group_row(ui, row, path, None, parent, n, folded);
                            if resp.on_hover_text(path.display().to_string()).clicked() {
                                if !self.search_view.closed.remove(path) {
                                    self.search_view.closed.insert(path.clone());
                                }
                                toggled = true;
                            }
                        }
                        Item::Match(ix, nested) => {
                            let hit = &hits[ix];
                            if self.search_view.active == Some(ix) {
                                p.rect_filled(r, 0, colors().list_selected);
                            }
                            let x = r.left() + 43. + if nested { 12. } else { 0. };
                            let end = r.right() - 8.;
                            let mut job = LayoutJob::default();
                            let start = hit.column.min(80);
                            let len = hit.end_column.saturating_sub(hit.column);
                            let before: String = hit.text.chars().take(start).collect();
                            let left = preview_left(&before);
                            let matched: String = hit.text.chars().skip(start).take(len).collect();
                            let right: String = hit.text.chars().skip(start + len).collect();
                            for (s, highlight) in
                                [(&left, false), (&matched, true), (&right, false)]
                            {
                                job.append(
                                    &s.replace('\t', "  "),
                                    0.,
                                    TextFormat {
                                        font_id: FontId::proportional(13.),
                                        color: if highlight {
                                            colors().strong
                                        } else {
                                            colors().text
                                        },
                                        background: if highlight {
                                            colors().find_match
                                        } else {
                                            Color32::TRANSPARENT
                                        },
                                        ..Default::default()
                                    },
                                );
                            }
                            let g = ui.fonts_mut(|f| f.layout_job(job));
                            let mut clip = r;
                            clip.max.x = end;
                            p.with_clip_rect(clip).galley(
                                pos2(x, y - g.size().y / 2. - 1.),
                                g,
                                colors().text,
                            );
                            if resp
                                .on_hover_text(format!(
                                    "{}:{}\n{}",
                                    self.project.relative_path(&hit.path).display(),
                                    hit.line + 1,
                                    hit.text
                                ))
                                .clicked()
                            {
                                choice = Some(ix);
                            }
                        }
                    }
                }
            });
        if !toggled {
            self.search_view.rows = Some(results);
        } else {
            ui.ctx().request_repaint();
        }
        if edit {
            self.action(ui.ctx(), Multi);
            return;
        }
        if let Some(ix) = choice {
            let hit = self.project.hits[ix].clone();
            if !self.project.contains(&hit.path) {
                self.notice(
                    "This file is outside the workspace. Refresh Search to update the results.",
                );
                return;
            }
            self.search_view.active = Some(ix);
            self.open(hit.path.clone());
            if self.doc().path == Some(hit.path) {
                self.doc_mut().jump_to(hit.line, hit.column, hit.end_column)
            }
            clear_focus(ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_tree_and_live_match_overlays_share_filters_without_modifying_disk() {
        let temp = tempfile::tempdir().unwrap();
        let text = "😀point πPoint\nPoint\n";
        for folder in ["api", "web"] {
            let path = temp.path().join(folder);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("index.ts"), text).unwrap();
        }
        let mut project = Project::from_workspace(
            project::Workspace::single(temp.path().to_owned(), true),
            false,
        );
        project.search("point", false, false, false);
        let start = Instant::now();
        while project.searching || project.indexing {
            assert!(start.elapsed() < Duration::from_secs(8));
            project.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut view = SearchView::default();
        let tree = view.results(&project);
        assert_eq!((tree.count, tree.files, tree.items.len()), (6, 2, 10));
        view.toggle_grouping();
        assert_eq!(view.results(&project).items.len(), 8);
        let path = temp.path().join("api").join("index.ts");
        let mut doc = Doc::open(&path).unwrap();
        let q = Query {
            text: "point".into(),
            ..Default::default()
        };
        assert_eq!(view.matches(&project, &q, &doc), [1..6, 8..13, 14..19]);
        doc.b.insert("point ");
        assert_eq!(
            view.matches(&project, &q, &doc),
            [0..5, 7..12, 14..19, 20..25]
        );
        view.exclude = "api/*.ts".to_owned();
        view.invalidate();
        assert_eq!(view.results(&project).count, 3);
        assert!(view.matches(&project, &q, &doc).is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
    #[test]
    fn include_and_exclude_support_globstars_braces_character_classes_and_roots() {
        let mut p = PathPatterns::default();
        for path in [
            "src/pages/main.ts",
            "src/index.tsx",
            "app/src/icon.ts",
            "tests/test4.js",
        ] {
            assert!(
                p.contains("src/**/*.{ts,tsx}, tests/test[0-9].js", Path::new(path)),
                "{path}"
            );
        }
        assert!(!p.contains(
            "src/**/*.{ts,tsx}, tests/test[0-9].js",
            Path::new("tests/testa.js")
        ));
        assert!(!p.contains("./src/**", Path::new("app/src/example.ts")));
        assert!(p.contains("./src/**", Path::new("src/example.ts")));
        assert!(p.contains("generated", Path::new("app/generated/out/stub.rs")));
    }
    #[test]
    fn result_previews_cut_the_context_at_a_word_boundary() {
        assert_eq!(preview_left("    import { "), "import { ");
        assert_eq!(
            preview_left("    /** Return the position of a moving "),
            "…the position of a moving "
        );
        assert_eq!(preview_left("hello😀alpha"), "hello😀alpha");
    }
    #[test]
    fn workspace_path_filters_match_the_displayed_folder_name() {
        let temp = tempfile::tempdir().unwrap();
        let left = temp.path().join("one");
        let right = temp.path().join("two");
        for dir in [&left, &right] {
            fs::create_dir(dir).unwrap();
        }
        let mut workspace = project::Workspace::single(left.clone(), true);
        workspace.add_folder(right.clone()).unwrap();
        workspace.rename_folder(1, "Backend".into()).unwrap();
        let project = Project::from_workspace(workspace, false);
        let mut view = SearchView {
            include: "backend/src/*.rs".into(),
            ..Default::default()
        };
        assert!(view.file_ok(&project, &right.join("src/main.rs")));
        assert!(!view.file_ok(&project, &left.join("src/main.rs")));
        view.exclude = "backend/src/main.rs".into();
        assert!(!view.file_ok(&project, &right.join("src/main.rs")));
    }
}
