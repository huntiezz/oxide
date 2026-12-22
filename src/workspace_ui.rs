//! Native Explorer for single-folder windows and multi-root workspaces.
use super::*;

const HEIGHT: f32 = 22.;
const HEADER: f32 = 28.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    File,
    Directory,
    RootName,
}

#[derive(Clone)]
struct Input {
    kind: EditKind,
    parent: PathBuf,
    text: String,
    focus: bool,
    invalid: bool,
}

#[derive(Clone)]
struct Row {
    path: PathBuf,
    depth: usize,
    root: Option<usize>,
    directory: bool,
    input: bool,
}

#[derive(Clone, Default)]
struct TreeState {
    roots: Vec<PathBuf>,
    grouped: bool,
    expanded: HashSet<PathBuf>,
    generation: usize,
    rows: Vec<Row>,
    collapsed: bool,
    editors_collapsed: bool,
    selected: Option<PathBuf>,
    active_file: Option<PathBuf>,
    edit: Option<Input>,
}

struct DragRoot(PathBuf);

enum TreeEvent {
    Run(Action),
    Toggle(PathBuf),
    Open(PathBuf),
    Window(PathBuf),
    Edit(EditKind, PathBuf),
    Finish(bool),
    Remove(PathBuf),
    Move(PathBuf, PathBuf),
}

fn grouped(project: &Project) -> bool {
    project.workspace.file.is_some() || project.folders().len() > 1
}

fn title(app: &App) -> String {
    if grouped(&app.project) {
        app.workspace_name()
    } else {
        app.project
            .folders()
            .first()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "No Folder Opened".to_owned())
    }
}

impl TreeState {
    // Flatten only when folder visibility changes. In a typing frame we
    // reuse the cached rows and paint just the scroll viewport.
    fn rows_for(&mut self, app: &mut App, reveal: Option<&Path>) {
        let project = &app.project;
        let groups = grouped(project);
        if self.generation != project.tree_generation || self.grouped != groups {
            let paths = project
                .folders()
                .iter()
                .map(|f| f.path.clone())
                .collect::<Vec<_>>();
            if paths != self.roots || self.grouped != groups {
                if groups
                    && !self.grouped
                    && let Some(first) = paths.first()
                {
                    app.expanded.insert(first.clone());
                }
                self.roots = paths;
                self.grouped = groups;
                self.selected = None;
                self.edit = None;
                self.collapsed = false;
                self.generation = 0;
            }
        }
        if let Some(path) = reveal
            && let Some(root) = project.root_for(path)
        {
            for dir in path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
            {
                if groups || dir != root {
                    app.expanded.insert(dir.to_owned());
                }
            }
            self.selected = Some(path.to_owned());
        }
        if self.generation == project.tree_generation && self.expanded == app.expanded {
            return;
        }
        self.generation = project.tree_generation;
        self.expanded.clone_from(&app.expanded);
        self.rows.clear();
        let other_roots: HashSet<_> = project.folders().iter().map(|f| f.path.as_path()).collect();
        for (index, folder) in project.folders().iter().enumerate() {
            if groups {
                self.rows.push(Row {
                    path: folder.path.clone(),
                    depth: 0,
                    root: Some(index),
                    directory: true,
                    input: false,
                });
                if !self.expanded.contains(&folder.path) {
                    continue;
                }
            }
            self.children(project, &folder.path, usize::from(groups), &other_roots);
        }
    }

    fn children(&mut self, project: &Project, dir: &Path, depth: usize, roots: &HashSet<&Path>) {
        if depth > 128 {
            return;
        }
        if let Some(edit) = &self.edit
            && edit.kind != EditKind::RootName
            && edit.parent == dir
        {
            self.rows.push(Row {
                path: dir.to_owned(),
                depth,
                root: None,
                directory: edit.kind == EditKind::Directory,
                input: true,
            });
        }
        for item in project.children(dir) {
            if item.is_dir && roots.contains(item.path.as_path()) {
                continue;
            }
            let descend = item.is_dir && self.expanded.contains(&item.path);
            self.rows.push(Row {
                path: item.path.clone(),
                depth,
                root: None,
                directory: item.is_dir,
                input: false,
            });
            if descend {
                self.children(project, &item.path, depth + 1, roots);
            }
        }
    }

    fn parent(&self, app: &App) -> PathBuf {
        for path in [self.selected.as_deref(), app.doc().path.as_deref()]
            .into_iter()
            .flatten()
        {
            if app.project.contains(path) {
                if path.is_dir() {
                    return path.to_owned();
                }
                if let Some(dir) = path.parent() {
                    return dir.to_owned();
                }
            }
        }
        app.project.root.clone()
    }
}

fn section_bar(
    ui: &mut Ui,
    id: &str,
    title: &str,
    collapsed: &mut bool,
    tools: &[(&str, &str)],
    border: bool,
) -> (Response, Option<usize>) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::hover());
    let p = ui.painter_at(r);
    let show = ui.rect_contains_pointer(r);
    let width = if show { tools.len() as f32 * 23. } else { 0. };
    let end = r.right() - 6. - width;
    let label = Rect::from_min_max(r.min, pos2(end, r.bottom()));
    let response = ui.interact(label, ui.id().with(id), Sense::click());
    if response.clicked() {
        *collapsed = !*collapsed;
    }
    if response.hovered() {
        p.rect_filled(r.shrink2(vec2(6., 1.)), 4, colors().line);
    }
    if border {
        p.hline(
            (r.left() + 9.)..=(r.right() - 9.),
            r.top() + 0.5,
            Stroke::new(1f32, colors().line),
        );
    }
    p.text(
        r.left_center() + vec2(19., 0.),
        Align2::CENTER_CENTER,
        if *collapsed {
            i::CHEVRON_RIGHT
        } else {
            i::CHEVRON_DOWN
        },
        FontId::proportional(14.),
        colors().dim,
    );
    p.with_clip_rect(label).text(
        r.left_center() + vec2(29., 0.),
        Align2::LEFT_CENTER,
        title,
        semibold(13.),
        colors().text,
    );
    let mut clicked = None;
    if show {
        for (index, (icon, tip)) in tools.iter().enumerate() {
            let center = pos2(end + index as f32 * 23. + 11., r.center().y);
            let area = Rect::from_center_size(center, vec2(22., 22.));
            let hit = ui
                .interact(area, ui.id().with((id, index)), Sense::click())
                .on_hover_text(*tip)
                .on_hover_cursor(CursorIcon::PointingHand);
            if hit.hovered() {
                p.rect_filled(area.shrink(1.), 4, colors().hover);
            }
            p.text(
                center,
                Align2::CENTER_CENTER,
                *icon,
                FontId::proportional(16.),
                colors().text,
            );
            if hit.clicked() {
                clicked = Some(index);
            }
        }
    }
    (response, clicked)
}

fn menu_choice(ui: &mut Ui, text: &str) -> bool {
    if ui.button(text).clicked() {
        ui.close();
        true
    } else {
        false
    }
}

fn workspace_actions(ui: &mut Ui, event: &mut Option<TreeEvent>) {
    for (text, action) in [
        ("Add Folder to Workspace…", AddFolder),
        ("Open Folder…", Folder),
        ("Open Workspace from File…", OpenWorkspace),
        ("Save Workspace As…", SaveWorkspace),
    ] {
        if menu_choice(ui, text) {
            *event = Some(TreeEvent::Run(action));
        }
    }
}

fn context(ui: &mut Ui, project: &Project, row: &Row, event: &mut Option<TreeEvent>) {
    ui.set_min_width(205.);
    let path = &row.path;
    if row.directory {
        if menu_choice(ui, "New File…") {
            *event = Some(TreeEvent::Edit(EditKind::File, path.clone()));
        }
        if menu_choice(ui, "New Folder…") {
            *event = Some(TreeEvent::Edit(EditKind::Directory, path.clone()));
        }
        if menu_choice(ui, "Open in New Window") {
            *event = Some(TreeEvent::Window(path.clone()));
        }
        ui.separator();
    } else if menu_choice(ui, "Open") {
        *event = Some(TreeEvent::Open(path.clone()));
    }
    if menu_choice(ui, "Copy Path") {
        ui.ctx().copy_text(path.display().to_string());
    }
    if menu_choice(ui, "Copy Relative Path") {
        ui.ctx()
            .copy_text(project.relative_path(path).display().to_string());
    }
    if let Some(index) = row.root {
        ui.separator();
        if menu_choice(ui, "Rename Folder in Workspace…") {
            *event = Some(TreeEvent::Edit(EditKind::RootName, path.clone()));
        }
        for (text, to) in [
            ("Move Folder Up", index.checked_sub(1)),
            ("Move Folder Down", Some(index + 1)),
        ] {
            let target = to.and_then(|to| project.folders().get(to));
            if ui
                .add_enabled(target.is_some(), Button::new(text))
                .clicked()
                && let Some(to) = target
            {
                *event = Some(TreeEvent::Move(path.clone(), to.path.clone()));
                ui.close();
            }
        }
        ui.separator();
        if menu_choice(ui, "Add Folder to Workspace…") {
            *event = Some(TreeEvent::Run(AddFolder));
        }
        if menu_choice(ui, "Remove Folder from Workspace") {
            *event = Some(TreeEvent::Remove(path.clone()));
        }
    }
}

fn root_index(workspace: &project::Workspace, path: &Path) -> Result<usize, String> {
    workspace
        .folders
        .iter()
        .position(|f| f.path == path)
        .ok_or_else(|| "This folder is no longer in the workspace.".to_owned())
}

fn create_entry(project: &Project, edit: &Input) -> Result<PathBuf, String> {
    let name = edit.text.as_str();
    if name.trim().is_empty()
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
        || matches!(name, "." | "..")
    {
        return Err("Enter a single file or folder name without path separators.".into());
    }
    #[cfg(windows)]
    {
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if name.ends_with([' ', '.'])
            || matches!(
                stem.as_str(),
                "AUX" | "NUL" | "PRN" | "CON" | "CONIN$" | "CONOUT$"
            )
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|s| {
                    s.chars().count() == 1
                        && s.contains(|c: char| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
                })
        {
            return Err("Choose a valid Windows file or folder name.".into());
        }
    }
    let path = edit.parent.join(name);
    if !project.contains(&edit.parent) || !edit.parent.is_dir() || !project.contains(&path) {
        return Err("Choose a directory inside the workspace.".into());
    }
    let result = match edit.kind {
        EditKind::Directory => fs::create_dir(&path),
        EditKind::File => fs::File::create_new(&path).map(drop),
        EditKind::RootName => return Err("Use Rename Folder in Workspace.".into()),
    };
    result.map_err(|e| format!("Cannot create {name}. {e}"))?;
    Ok(path)
}

fn edit_box(ui: &mut Ui, rect: Rect, input: &mut Input) -> Option<TreeEvent> {
    let box_rect = rect.shrink2(vec2(0., 0.5));
    let frame = if input.invalid {
        colors().red
    } else {
        colors().focus
    };
    ui.painter().rect(
        box_rect,
        2,
        colors().input_bg,
        Stroke::new(1f32, frame),
        StrokeKind::Inside,
    );
    let response = ui.put(
        box_rect.shrink2(vec2(3., 1.)),
        TextEdit::singleline(&mut input.text)
            .id(ui.id().with("explorer-input"))
            .frame(false)
            .font(FontId::proportional(13.))
            .text_color(colors().input_fg)
            .desired_width((box_rect.width() - 6.).max(20.))
            .margin(0),
    );
    if input.focus {
        response.request_focus();
        let mut state = TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(input.text.chars().count()),
            )));
        state.store(ui.ctx(), response.id);
        input.focus = false;
        return None;
    }
    if response.changed() {
        input.invalid = false;
    }
    if ui.input(|i| i.key_pressed(Key::Enter)) {
        Some(TreeEvent::Finish(true))
    } else if response.lost_focus() || ui.input(|i| i.key_pressed(Key::Escape)) {
        Some(TreeEvent::Finish(false))
    } else {
        None
    }
}

impl App {
    fn tree_event(
        &mut self,
        ctx: &Context,
        state: &mut TreeState,
        event: TreeEvent,
    ) -> Result<(), String> {
        match event {
            TreeEvent::Run(action) => self.action(ctx, action),
            TreeEvent::Toggle(path) => {
                if !self.project.contains(&path) || !path.is_dir() {
                    return Err("This folder is no longer available. Refresh Explorer.".into());
                }
                if !self.expanded.remove(&path) {
                    self.expanded.insert(path.clone());
                }
                state.selected = Some(path);
            }
            TreeEvent::Open(path) => {
                clear_focus(ctx);
                if !self.project.contains(&path) || !path.is_file() {
                    return Err("This file is no longer available. Refresh Explorer.".into());
                }
                state.selected = Some(path.clone());
                self.open(path);
            }
            TreeEvent::Window(path) => {
                if !self.project.contains(&path) || !path.is_dir() {
                    return Err("This folder is no longer available. Refresh Explorer.".into());
                }
                self.open_window(&path);
            }
            TreeEvent::Edit(kind, parent) => {
                let text = if kind == EditKind::RootName {
                    let i = root_index(&self.project.workspace, &parent)?;
                    self.project.folders()[i].name.clone()
                } else {
                    let Some(root) = self.project.root_for(&parent) else {
                        return Err("Choose a folder in this workspace.".into());
                    };
                    self.expanded.extend(
                        parent
                            .ancestors()
                            .take_while(|d| d.starts_with(root))
                            .map(Path::to_owned),
                    );
                    String::new()
                };
                state.edit = Some(Input {
                    kind,
                    parent,
                    text,
                    focus: true,
                    invalid: false,
                });
                state.collapsed = false;
                state.generation = 0;
            }
            TreeEvent::Finish(apply) => {
                let Some(mut input) = state.edit.take() else {
                    return Ok(());
                };
                state.generation = 0;
                if !apply {
                    return Ok(());
                }
                let result = if input.kind == EditKind::RootName {
                    let mut ws = self.project.workspace.clone();
                    let index = root_index(&ws, &input.parent)?;
                    ws.rename_folder(index, input.text.clone())
                        .and_then(|_| self.update_explorer(ws))
                } else {
                    create_entry(&self.project, &input).map(|path| {
                        self.project.refresh();
                        state.selected = Some(path.clone());
                        if input.kind == EditKind::File {
                            self.open(path);
                        } else {
                            self.expanded.insert(path);
                        }
                    })
                };
                if let Err(message) = result {
                    input.focus = true;
                    input.invalid = true;
                    state.edit = Some(input);
                    return Err(message);
                }
            }
            TreeEvent::Move(path, to) => {
                let mut ws = self.project.workspace.clone();
                let from = root_index(&ws, &path)?;
                let dest = root_index(&ws, &to)?;
                if from != dest {
                    ws.move_folder(from, dest)?;
                    self.update_explorer(ws)?;
                }
            }
            TreeEvent::Remove(path) => {
                let mut ws = self.project.workspace.clone();
                let index = root_index(&ws, &path)?;
                ws.remove_folder(index)?;
                self.update_explorer(ws)?;
            }
        }
        Ok(())
    }

    fn update_explorer(&mut self, workspace: project::Workspace) -> Result<(), String> {
        let mut expanded = self.expanded.clone();
        self.apply_workspace(workspace)?;
        expanded.retain(|path| {
            self.project
                .folders()
                .iter()
                .any(|f| path.starts_with(&f.path))
        });
        self.expanded.extend(expanded);
        Ok(())
    }

    fn no_folder(&mut self, ui: &mut Ui) {
        let saved = self.project.workspace.file.is_some();
        Frame::NONE
            .inner_margin(Margin {
                left: 21,
                right: 21,
                top: 12,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 12.;
                ui.add_space(3.);
                ui.label(if saved {
                    "This workspace contains no folders."
                } else {
                    "You have not yet opened a folder."
                });
                ui.add_space(1.);
                let text = if saved { "Add Folder" } else { "Open Folder" };
                let (rect,button)=ui.allocate_exact_size(vec2(ui.available_width(),26.),Sense::click());
                let (hover,press)=button_motion(ui,&button);
                button.widget_info(||WidgetInfo::labeled(WidgetType::Button,true,text));
                ui.painter().rect_filled(rect.shrink2(vec2(press,0.5*press)),4,colors().blue.lerp_to_gamma(colors().button_hover,hover));
                ui.painter().text(rect.center()+vec2(0.,press*0.7),Align2::CENTER_CENTER,text,semibold(12.),colors().button_fg);
                if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.action(ui.ctx(), if saved { AddFolder } else { Folder });
                }
                ui.add_space(1.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.spacing_mut().interact_size.y = 18.;
                    if saved {
                        ui.label("You can also ");
                        if ui.link("open another workspace").clicked() {
                            self.action(ui.ctx(), OpenWorkspace);
                        }
                    } else {
                        ui.label("To keep working with several folders here, ");
                        if ui.link("add a folder to the workspace").clicked() {
                            self.action(ui.ctx(), AddFolder);
                        }
                    }
                    ui.label(".");
                });
            });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorRow {
    Doc(usize),
    Page,
    Utility,
    Extension,
}

impl App {
    fn editor_parent_label(&self, path: &Path) -> String {
        self.project
            .relative_path(path)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    }

    fn open_editor_rows(&mut self, ui: &mut Ui, collapsed: &mut bool) {
        let mut rows = Vec::new();
        let mut dirty = 0;
        for (i, doc) in self.docs.iter().enumerate() {
            if !doc.dirty()
                && (!doc.listed
                    || self.welcome
                        && self.docs.len() == 1
                        && doc.path.is_none()
                        && doc.b.is_empty())
            {
                continue;
            }
            dirty += usize::from(doc.dirty());
            rows.push(EditorRow::Doc(i));
        }
        let extension = self.extension_title();
        let utility = self.multiple.is_some() || self.review.is_some();
        if self.page_open {
            rows.push(EditorRow::Page);
        }
        if utility {
            rows.push(EditorRow::Utility);
        }
        if extension.is_some() {
            rows.push(EditorRow::Extension);
        }
        let active = if extension.is_some() {
            EditorRow::Extension
        } else if self.welcome {
            EditorRow::Page
        } else if utility {
            EditorRow::Utility
        } else {
            EditorRow::Doc(self.current())
        };

        let heading = if dirty == 0 {
            "Open Editors".to_owned()
        } else {
            format!("Open Editors   {dirty} unsaved")
        };
        let (header, tool) = section_bar(
            ui,
            "open-editors",
            &heading,
            collapsed,
            &[(i::SAVE, "Save All"), (i::CLOSE, "Hide Open Editors")],
            false,
        );
        if tool == Some(0) {
            self.action(ui.ctx(), SaveAll);
        }
        if tool == Some(1) {
            self.prefs.open_editors = false;
            return;
        }
        header.context_menu(|ui| {
            if menu_choice(ui, "Hide Open Editors") {
                self.prefs.open_editors = false;
            }
        });
        if *collapsed || rows.is_empty() {
            return;
        }
        let mut choice = None;
        let mut close = None;
        let max_rows = (ui.available_height() * 0.33 / HEIGHT)
            .floor()
            .clamp(1., 9.) as usize;
        let mut area = ScrollArea::vertical()
            .id_salt("open-editors-list")
            .max_height(rows.len().min(max_rows) as f32 * HEIGHT)
            .auto_shrink([false, true]);
        if self.focus_tab
            && let Some(n) = rows.iter().position(|v| *v == active)
        {
            area = area.vertical_scroll_offset(n.saturating_sub(max_rows / 2) as f32 * HEIGHT);
        }
        area.show_rows(ui, HEIGHT, rows.len(), |ui, range| {
            for n in range {
                let item = rows[n];
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
                let p = ui.painter_at(r);
                if resp.hovered() || item == active {
                    p.rect_filled(
                        r,
                        0,
                        if item == active {
                            colors().list_selected
                        } else {
                            colors().line
                        },
                    );
                }
                let x = Rect::from_center_size(r.left_center() + vec2(19., 0.), vec2(19., 19.));
                let hover = resp.hovered() && ui.rect_contains_pointer(x);
                if hover {
                    p.rect_filled(x, 4, colors().hover);
                }
                let center = r.left_center() + vec2(36., 0.);
                let (label, path, modified, icon) = match item {
                    EditorRow::Doc(i) => {
                        let doc = &self.docs[i];
                        (doc.title.as_str(), doc.path.as_deref(), doc.dirty(), None)
                    }
                    EditorRow::Page => (
                        if self.notes {
                            "Release Notes"
                        } else {
                            "Welcome"
                        },
                        None,
                        false,
                        Some(i::VSCODE),
                    ),
                    EditorRow::Utility if self.review.is_some() => {
                        ("Unsaved Changes", None, false, Some(i::DIFF))
                    }
                    EditorRow::Utility => ("Search Results", None, false, Some(i::SEARCH)),
                    EditorRow::Extension => (
                        extension.as_deref().unwrap_or_default(),
                        None,
                        false,
                        Some(i::EXTENSIONS),
                    ),
                };
                if modified && !hover {
                    p.circle_filled(x.center(), 4., colors().text);
                } else if item == active || resp.hovered() {
                    p.text(
                        x.center(),
                        Align2::CENTER_CENTER,
                        i::CLOSE,
                        FontId::proportional(16.),
                        colors().text,
                    );
                }
                if let Some(icon) = icon {
                    p.text(
                        center,
                        Align2::CENTER_CENTER,
                        icon,
                        FontId::proportional(16.),
                        colors().text,
                    );
                } else {
                    paint_file(&p, center, path.unwrap_or(Path::new(label)), 16.);
                }
                let text = p.text(
                    r.left_center() + vec2(49., 0.),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(13.),
                    colors().text,
                );
                if let Some(path) = path {
                    p.text(
                        text.right_center() + vec2(7., 0.),
                        Align2::LEFT_CENTER,
                        self.editor_parent_label(path),
                        FontId::proportional(12.),
                        colors().dim,
                    );
                }
                if resp.middle_clicked() || resp.clicked() && hover {
                    close = Some(item);
                } else if resp.clicked() {
                    choice = Some(item);
                }
                if hover {
                    resp.on_hover_text("Close");
                } else if let Some(path) = path {
                    resp.on_hover_text(path.display().to_string());
                }
            }
        });
        if let Some(row) = close {
            match row {
                EditorRow::Doc(i) => {
                    let page = self.welcome;
                    self.close(i);
                    self.welcome = page;
                }
                EditorRow::Page => {
                    self.welcome = false;
                    self.page_open = false;
                }
                EditorRow::Extension => self.extensions.selected = None,
                EditorRow::Utility => {
                    self.multiple = None;
                    self.review = None;
                }
            }
        } else if let Some(row) = choice {
            clear_focus(ui.ctx());
            match row {
                EditorRow::Doc(i) => self.activate(i),
                EditorRow::Page => self.action(ui.ctx(), if self.notes { Notes } else { Welcome }),
                EditorRow::Utility => {
                    self.welcome = false;
                    self.extensions.selected = None;
                }
                EditorRow::Extension => self.side(Side::Extensions),
            }
        }
    }
}

fn keyboard(
    ui: &mut Ui,
    id: Id,
    state: &mut TreeState,
    event: &mut Option<TreeEvent>,
) -> Option<usize> {
    if state.edit.is_some() || !ui.memory(|m| m.has_focus(id)) || state.rows.is_empty() {
        return None;
    }
    let rows = &state.rows;
    let selected = rows
        .iter()
        .position(|row| state.selected.as_deref() == Some(&row.path))
        .unwrap_or(0);
    let row = &rows[selected];
    let mut next = selected;
    let key = ui.input_mut(|input| {
        [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Home,
            Key::End,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Enter,
            Key::Space,
            Key::Escape,
        ]
        .into_iter()
        .find(|key| input.consume_key(Modifiers::NONE, *key))
    })?;
    match key {
        Key::ArrowUp => next = selected.saturating_sub(1),
        Key::ArrowDown => next = (selected + 1).min(rows.len() - 1),
        Key::Home => next = 0,
        Key::End => next = rows.len() - 1,
        Key::ArrowLeft if !row.directory || !state.expanded.contains(&row.path) => {
            if let Some(parent) = rows[..selected]
                .iter()
                .rposition(|other| other.depth < row.depth)
            {
                next = parent;
            }
        }
        Key::ArrowRight if !row.directory || state.expanded.contains(&row.path) => {
            if rows
                .get(selected + 1)
                .is_some_and(|child| child.depth > row.depth)
            {
                next += 1;
            }
        }
        Key::Escape => {
            clear_focus(ui.ctx());
            return None;
        }
        _ if row.directory => *event = Some(TreeEvent::Toggle(row.path.clone())),
        _ => *event = Some(TreeEvent::Open(row.path.clone())),
    }
    state.selected = Some(rows[next].path.clone());
    Some(next)
}

impl App {
    fn tree_rows(&mut self, ui: &mut Ui, state: &mut TreeState, event: &mut Option<TreeEvent>) {
        let changed = state.active_file != self.doc().path;
        if changed {
            state.active_file.clone_from(&self.doc().path);
            state.selected.clone_from(&state.active_file);
        }
        let reveal = self.extensions.take_reveal().or_else(|| {
            (changed || self.focus_tab)
                .then(|| state.active_file.clone())
                .flatten()
        });
        state.rows_for(self, reveal.as_deref());
        let keys = ui.id().with("explorer-focus");
        ui.interact(
            ui.available_rect_before_wrap(),
            keys,
            Sense::focusable_noninteractive(),
        );
        let target = keyboard(ui, keys, state, event).or_else(|| {
            if state.edit.as_ref().is_some_and(|input| input.focus) {
                state.rows.iter().position(|row| {
                    row.input
                        || row.root.is_some()
                            && state.edit.as_ref().is_some_and(|e| {
                                e.kind == EditKind::RootName && e.parent == row.path
                            })
                })
            } else {
                reveal
                    .as_ref()
                    .and_then(|path| state.rows.iter().position(|row| &row.path == path))
            }
        });
        let focused = ui.memory(|m| m.has_focus(keys));
        let mut tree = ScrollArea::vertical()
            .id_salt("explorer-files")
            .auto_shrink([false, false]);
        if let Some(index) = target {
            let height = ui.available_height();
            let top = (HEIGHT * index as f32 - height * 0.48).max(0.);
            tree = tree.vertical_scroll_offset(top);
        }
        tree.show_rows(ui, HEIGHT, state.rows.len(), |ui, range| {
            if self.trusted && self.extensions.running() {
                self.extensions.request_badges(
                    state.rows[range.clone()]
                        .iter()
                        .filter(|row| !row.input)
                        .map(|row| row.path.as_path()),
                );
            }
            for index in range {
                let row = &state.rows[index];
                let path = &row.path;
                let editing = row.input
                    || row.root.is_some()
                        && state
                            .edit
                            .as_ref()
                            .is_some_and(|e| e.kind == EditKind::RootName && e.parent == *path);
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
                let p = ui.painter_at(r);
                let x = r.left() + 23. + row.depth as f32 * 8.;
                let y = r.center().y;
                let open = state.expanded.contains(path);
                if editing && let Some(input) = &mut state.edit {
                    let center = pos2(x + 20., y);
                    if row.directory {
                        paint_folder(&p, center, path, 16., open);
                    } else {
                        paint_file(&p, center, Path::new(&input.text), 16.);
                    }
                    let field = Rect::from_min_max(
                        pos2((x + 33.).min(r.right() - 45.), r.top()),
                        r.max - vec2(8., 0.),
                    );
                    if let Some(action) = edit_box(ui, field, input) {
                        *event = Some(action);
                    }
                    continue;
                }
                let sense = if row.root.is_some() {
                    Sense::click_and_drag()
                } else {
                    Sense::click()
                };
                let response = ui.interact(r, ui.id().with(("file", path)), sense);
                let active = if focused {
                    state.selected.as_ref() == Some(path)
                } else {
                    !self.welcome
                        && self.multiple.is_none()
                        && self.doc().path.as_ref() == Some(path)
                };
                let item=r.shrink2(vec2(5.,0.));
                if response.hovered() || active {
                    p.rect_filled(item,4,if active {colors().list_selected} else {colors().hover});
                }
                if focused && active {
                    p.rect_stroke(item,4, Stroke::new(1f32, colors().focus), StrokeKind::Inside);
                }
                if let Some(hover) = ui.ctx().pointer_hover_pos()
                    && ui.clip_rect().contains(hover)
                {
                    for depth in 0..row.depth {
                        p.vline(
                            r.left() + 21.5 + depth as f32 * 8.,
                            r.y_range(),
                            Stroke::new(1f32, colors().indent),
                        );
                    }
                }
                if row.directory {
                    p.text(
                        pos2(x, y),
                        Align2::CENTER_CENTER,
                        if open {
                            i::CHEVRON_DOWN
                        } else {
                            i::CHEVRON_RIGHT
                        },
                        FontId::proportional(14.),
                        colors().dim,
                    );
                    paint_folder(&p, pos2(x + 20., y), path, 16., open);
                } else {
                    paint_file(&p, pos2(x + 20., y), path, 16.);
                }
                let status = self
                    .project
                    .git
                    .changes
                    .iter()
                    .find(|c| &c.path == path)
                    .map(|c| c.status);
                let extra = self.extensions.file_badge(path);
                let color = match status {
                    Some('A' | '?') => colors().green,
                    Some('M') => colors().orange,
                    Some('D') => colors().red,
                    _ => extra.and_then(|b| b.tint).unwrap_or(colors().text),
                };
                let mut end = r.right() - 12.;
                if let Some(status) = status {
                    p.text(
                        pos2(end, y),
                        Align2::RIGHT_CENTER,
                        status.to_string(),
                        FontId::proportional(12.),
                        color,
                    );
                    end -= 22.;
                }
                if let Some(b) = extra {
                    let badge = p.text(
                        pos2(end, y),
                        Align2::RIGHT_CENTER,
                        &b.label,
                        semibold(12.),
                        b.tint.unwrap_or(color),
                    );
                    end = badge.left() - 6.;
                }
                let label = row
                    .root
                    .and_then(|i| self.project.folders().get(i))
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| name(path));
                p.with_clip_rect(Rect::from_min_max(r.min, pos2(end, r.bottom())))
                    .text(
                        pos2(x + 33., y),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(13.),
                        color,
                    );
                if row.root.is_some() {
                    if response.drag_started() {
                        response.dnd_set_drag_payload(DragRoot(path.clone()));
                    }
                    if let Some(source) = response.dnd_hover_payload::<DragRoot>()
                        && source.0 != *path
                    {
                        let from =
                            root_index(&self.project.workspace, &source.0).unwrap_or_default();
                        let y = if from < row.root.unwrap_or_default() {
                            r.bottom() - 0.5
                        } else {
                            r.top() + 0.5
                        };
                        p.hline(r.x_range(), y, Stroke::new(2f32, colors().focus));
                    }
                    if let Some(from) = response.dnd_release_payload::<DragRoot>() {
                        *event = Some(TreeEvent::Move(from.0.clone(), path.clone()));
                    }
                }
                response.context_menu(|ui| context(ui, &self.project, row, event));
                if response.clicked() {
                    if row.directory {
                        ui.memory_mut(|m| m.request_focus(keys));
                        *event = Some(TreeEvent::Toggle(path.clone()));
                    } else {
                        *event = Some(TreeEvent::Open(path.clone()));
                    }
                }
                if response.hovered() {
                    let tip = extra
                        .filter(|b| !b.tooltip.is_empty())
                        .map(|b| format!("{}\n{}", path.display(), b.tooltip))
                        .unwrap_or_else(|| path.display().to_string());
                    response.on_hover_text(tip);
                }
            }
        });
    }

    pub(super) fn explorer(&mut self, ui: &mut Ui) {
        let id = ui.id().with("explorer-state");
        let mut state = ui.data_mut(|d| d.remove_temp::<TreeState>(id).unwrap_or_default());
        if self.prefs.open_editors {
            self.open_editor_rows(ui, &mut state.editors_collapsed);
        }
        let tools = [
            (i::NEW_FILE, "New File…"),
            (i::NEW_FOLDER, "New Folder…"),
            (i::REFRESH, "Refresh Explorer"),
            (i::COLLAPSE_ALL, "Collapse Folders"),
        ];
        let (header, tool) = section_bar(
            ui,
            "folders",
            &title(self),
            &mut state.collapsed,
            if self.has_folder { &tools } else { &[] },
            self.prefs.open_editors,
        );
        let mut event = match tool {
            Some(0) => Some(TreeEvent::Edit(EditKind::File, state.parent(self))),
            Some(1) => Some(TreeEvent::Edit(EditKind::Directory, state.parent(self))),
            Some(2) => Some(TreeEvent::Run(Refresh)),
            Some(3) => {
                self.expanded.clear();
                None
            }
            _ => None,
        };
        header.context_menu(|ui| {
            ui.set_min_width(210.);
            if ui
                .checkbox(&mut self.prefs.open_editors, "Open Editors")
                .clicked()
            {
                ui.close();
            }
            ui.separator();
            workspace_actions(ui, &mut event);
        });
        if !state.collapsed {
            if self.has_folder {
                self.tree_rows(ui, &mut state, &mut event);
            } else {
                self.no_folder(ui);
            }
        } else if state.edit.is_some() {
            state.edit = None;
            state.generation = 0;
        }
        if let Some(event) = event {
            if let Err(message) = self.tree_event(ui.ctx(), &mut state, event) {
                self.notice(message);
            }
            ui.ctx().request_repaint();
        }
        ui.data_mut(|d| d.insert_temp(id, state));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        app: App,
        ctx: Context,
        base: tempfile::TempDir,
        labels: HashMap<String, Vec<Pos2>>,
    }

    impl Fixture {
        fn new() -> Self {
            let base = tempfile::tempdir().unwrap();
            let root = base.path();
            for (folder, file) in [("web", "home.rs"), ("api", "server.rs")] {
                fs::create_dir(root.join(folder)).unwrap();
                fs::write(root.join(folder).join(file), "original").unwrap();
            }
            let workspace = root.join("pair.code-workspace");
            fs::write(
                &workspace,
                r#"{
                "folders": [{"path":"web"},{"path":"api","name":"Backend"}],
                "settings": {"editor.tabSize":4}
            }"#,
            )
            .unwrap();
            let ctx = Context::default();
            let mut app = App::new(&ctx, workspace, vec![root.join("web/home.rs")], None);
            app.prefs.auto_tools = false;
            let mut f = Self {
                app,
                ctx,
                base,
                labels: HashMap::new(),
            };
            f.frame(vec![]);
            f.frame(vec![]);
            f
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(345., 520.))),
                focused: true,
                events,
                ..Default::default()
            };
            let output = self.ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    self.app.explorer(ui);
                    self.app.focus_tab = false;
                });
            });
            self.labels.clear();
            for clipped in output.shapes {
                if let Shape::Text(text) = clipped.shape {
                    self.labels
                        .entry(text.galley.text().to_owned())
                        .or_default()
                        .push(text.pos + text.galley.size() * 0.5);
                }
            }
        }

        fn point(&self, label: &str) -> Pos2 {
            self.labels.get(label).expect(label)[0]
        }

        fn click(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.frame(vec![]);
        }

        fn send_name(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.to_owned())]);
            self.frame(vec![Event::Key {
                key: Key::Enter,
                pressed: true,
                modifiers: Modifiers::NONE,
                physical_key: None,
                repeat: false,
            }]);
            self.frame(vec![]);
        }
    }

    #[test]
    fn headless_explorer_collapses_a_root_opens_a_file_and_switches_editors() {
        let mut f = Fixture::new();
        assert!(f.labels.contains_key("pair (Workspace)"));
        assert!(f.labels.contains_key("server.rs"));
        f.click(f.point("Backend"));
        assert!(!f.labels.contains_key("server.rs"));
        assert!(f.labels.contains_key("home.rs"));
        f.click(f.point("Backend"));
        f.click(f.point("server.rs"));
        assert_eq!(f.app.doc().title, "server.rs");
        f.app.action(&f.ctx, OpenEditors);
        f.frame(vec![]);
        f.frame(vec![]);
        assert!(f.labels.contains_key("Open Editors"));
        assert_eq!(f.labels["home.rs"].len(), 2);
        f.click(f.point("home.rs"));
        assert_eq!(f.app.doc().title, "home.rs");
        f.click(f.point("Open Editors"));
        assert_eq!(f.labels["home.rs"].len(), 1);
    }

    #[test]
    fn toolbar_creation_is_scoped_to_the_selected_folder_and_never_replaces_files() {
        let mut f = Fixture::new();
        f.click(f.point("server.rs"));
        f.frame(vec![Event::PointerMoved(f.point("pair (Workspace)"))]);
        f.click(f.point(i::NEW_FILE));
        f.send_name("data.rs");
        assert_eq!(f.app.doc().title, "data.rs");
        assert!(f.base.path().join("api/data.rs").is_file());
        assert!(!f.base.path().join("web/data.rs").exists());
        let mut edit = Input {
            kind: EditKind::File,
            parent: f.base.path().join("api"),
            text: String::new(),
            focus: false,
            invalid: false,
        };
        for name in ["server.rs", "..", "../new.txt", "one/two", ""] {
            edit.text = name.to_owned();
            assert!(create_entry(&f.app.project, &edit).is_err());
        }
        assert_eq!(
            fs::read_to_string(edit.parent.join("server.rs")).unwrap(),
            "original"
        );
        edit.text = "src".to_owned();
        edit.kind = EditKind::Directory;
        assert!(create_entry(&f.app.project, &edit).unwrap().is_dir());
    }

    #[test]
    fn folder_events_update_the_workspace_file_without_touching_directories_or_buffers() {
        let mut f = Fixture::new();
        let mut state = TreeState::default();
        let api = f.base.path().join("api");
        let web = f.base.path().join("web");
        f.app.doc_mut().b.insert("typing");
        let mut send = |event| f.app.tree_event(&f.ctx, &mut state, event).unwrap();
        send(TreeEvent::Move(api.clone(), web));
        send(TreeEvent::Edit(EditKind::RootName, api.clone()));
        state.edit.as_mut().unwrap().text = "Server".into();
        f.app
            .tree_event(&f.ctx, &mut state, TreeEvent::Finish(true))
            .unwrap();
        let path = f.base.path().join("pair.code-workspace");
        let ws = project::Workspace::open(&path).unwrap();
        assert_eq!(ws.folders[0].name, "Server");
        assert_eq!(ws.primary(), api);
        f.app
            .tree_event(&f.ctx, &mut state, TreeEvent::Remove(api.clone()))
            .unwrap();
        assert_eq!(project::Workspace::open(&path).unwrap().folders.len(), 1);
        assert!(api.join("server.rs").is_file());
        assert!(f.app.doc().dirty());
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("\"editor.tabSize\":4")
        );
    }
}
