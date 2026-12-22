use crate::style::palette as colors;
use super::*;
use Action::*;
use egui::Frame;
use icons as i;

#[path = "workspace_ui.rs"]
mod workspace_ui;

pub fn toolbar(ui: &mut Ui, actions: &[Action]) -> Option<Action> {
    for a in actions {
        let (title, key) = a.info();
        let label = title.split_once(": ").map_or(title, |(_, l)| l);
        if ui.add(Button::new(label).shortcut_text(key)).clicked() {
            ui.close();
            return Some(*a);
        }
    }
    None
}
impl App {
    pub fn resize_windows(&self, ctx: &Context) {
        let Some(p) = ctx.pointer_hover_pos() else {
            return;
        };
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let r = ctx.content_rect();
        let d = 4.;
        let (l, r1, t, b) = (
            p.x < r.min.x + d,
            p.x > r.max.x - d,
            p.y < r.min.y + d,
            p.y > r.max.y - d,
        );
        use egui::viewport::ResizeDirection as R;
        let (dir, icon) = match (l, r1, t, b) {
            (true, _, true, _) => (R::NorthWest, CursorIcon::ResizeNwSe),
            (true, _, _, true) => (R::SouthWest, CursorIcon::ResizeNeSw),
            (_, true, true, _) => (R::NorthEast, CursorIcon::ResizeNeSw),
            (_, true, _, true) => (R::SouthEast, CursorIcon::ResizeNwSe),
            (true, _, _, _) => (R::West, CursorIcon::ResizeHorizontal),
            (_, true, _, _) => (R::East, CursorIcon::ResizeHorizontal),
            (_, _, true, _) => (R::North, CursorIcon::ResizeVertical),
            (_, _, _, true) => (R::South, CursorIcon::ResizeVertical),
            _ => return,
        };
        ctx.set_cursor_icon(icon);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
    pub fn side_panel(&mut self, ctx: &Context) {
        let w = ctx.content_rect().width();
        SidePanel::left("primary")
            .default_width((w * 0.255).clamp(216., 305.))
            .width_range(197.0..=w * 0.46)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(colors().panel).inner_margin(Margin {
                left: 1,
                right: 5,
                top: 0,
                bottom: 1,
            }))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let p = ui.painter().clone();
                p.rect(
                    rect.expand(1.),
                    6,
                    colors().panel,
                    Stroke::new(1f32, colors().surface_edge),
                    StrokeKind::Inside,
                );
                ui.set_clip_rect(rect);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let (bar, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
                let title = match self.side {
                    Side::Explorer => "Explorer",
                    Side::Search => "Search",
                    Side::Git => "Source Control",
                    Side::Outline => "Outline",
                    Side::Settings => "Settings",
                    Side::Run => "Run and Debug",
                    Side::Tools => "Language Tools",
                    Side::Extensions => "Extensions",
                    Side::Testing => "Testing",
                    Side::ExtensionViews => self.extension_view_title(),
                    Side::Profile => "Local Profile",
                };
                let label = if self.side == Side::ExtensionViews {
                    p.with_clip_rect(Rect::from_min_max(bar.min, bar.max - vec2(30., 0.)))
                } else {
                    p.clone()
                };
                label.text(
                    bar.left_center() + vec2(13., 0.),
                    Align2::LEFT_CENTER,
                    title,
                    semibold(12.),
                    colors().text,
                );
                let area = Rect::from_min_max(bar.min + vec2(66., 0.), bar.max - vec2(3., 0.));
                let area = if self.side == Side::Search {area.translate(vec2(0.,1.))} else {area};
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(area)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| match self.side {
                        Side::Explorer => {
                            if btn(ui, i::ELLIPSIS, "Views and More Actions") {
                                self.menu_at(10, bar.right_bottom() - vec2(150., 0.));
                            }
                        }
                        Side::Search => {
                            ui.spacing_mut().item_spacing.x=2.;
                            if btn(ui, i::COLLAPSE_ALL, "Collapse/Expand All") {
                                self.collapse_search();
                            }
                            let (icon,label)=if self.search_view.as_list(){(i::LIST_TREE,"View as Tree")}else{("\u{eb84}","View as List")};
                            if btn(ui,icon,label){self.search_view.toggle_grouping();}
                            if btn(ui, i::NEW_FILE, "Open Search Editor") {
                                self.action(ctx, Multi);
                            }
                            if btn(ui, i::CLEAR_ALL, "Clear Results") {
                                self.search.text.clear();
                                self.run_search();
                            }
                            if self.project.searching {
                                if btn(ui, i::SEARCH_STOP, "Stop Search") {
                                    self.project.cancel_search();
                                }
                            } else if btn(ui, i::REFRESH, "Refresh Search") {
                                self.run_search();
                            }
                        }
                        Side::Testing => self.test_header_ui(ui),
                        Side::ExtensionViews => self.extension_view_header(ui),
                        Side::Extensions => {
                            if btn(ui, i::ELLIPSIS, "More Actions") {
                                self.menu_at(12, bar.right_bottom() - vec2(268., 0.));
                            }
                            if btn(ui, i::REFRESH, "Refresh Extensions") {
                                self.extensions.refresh(ctx);
                            }
                        }
                        Side::Git => {
                            if btn(ui, i::REFRESH, "Refresh Git") {
                                self.project.refresh_git();
                            }
                        }
                        _ => {
                            if btn(ui, i::CLOSE, "Close Side Bar") {
                                self.sidebar = false;
                            }
                        }
                    },
                );
                match self.side {
                    Side::Explorer => {
                        let contributed = self.extension_explorer_height(ui.available_height());
                        let space = vec2(
                            ui.available_width(), (ui.available_height() - 56. - contributed).max(40.),
                        );
                        ui.allocate_ui(space, |ui| {
                            ui.set_min_size(space);
                            self.explorer(ui);
                        });
                        if contributed > 0. {
                            let (area, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), contributed), Sense::hover(),
                            );
                            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                                ui.set_clip_rect(area.intersect(ui.clip_rect()));
                                self.extension_view_panel(ui, true);
                            });
                        }
                        for (title, a) in [("Outline", Outline), ("Timeline", FileHistory)] {
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 28.),
                                Sense::click(),
                            );
                            let p = ui.painter();
                            if resp.hovered() {
                                p.rect_filled(r.shrink2(vec2(6., 1.)), 4, colors().line);
                            }
                            p.hline(
                                (r.left() + 9.)..=(r.right() - 9.),
                                r.top() + 0.5,
                                Stroke::new(1f32, colors().line),
                            );
                            p.text(
                                r.left_center() + vec2(19., 0.),
                                Align2::CENTER_CENTER,
                                i::CHEVRON_RIGHT,
                                FontId::proportional(14.),
                                colors().dim,
                            );
                            p.text(
                                r.left_center() + vec2(29., 0.),
                                Align2::LEFT_CENTER,
                                title,
                                semibold(12.),
                                colors().text,
                            );
                            if resp.clicked() {
                                self.action(ctx, a);
                            }
                        }
                    }
                    Side::Extensions => self.extensions_panel(ui),
                    Side::Testing => self.testing_ui(ui),
                    Side::ExtensionViews => self.extension_view_panel(ui, false),
                    Side::Run | Side::Profile | Side::Tools => self.integrations(ui),
                    Side::Git if !self.trusted => {
                        Frame::NONE.inner_margin(16).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 10.;
                            ui.label("Source control is disabled in Restricted Mode.");
                            if ui.link("Manage Workspace Trust").clicked() {
                                self.action(ctx, Trust);
                            }
                        });
                    }
                    Side::Git => {
                        if self.has_scm_sections() {
                            ScrollArea::vertical().id_salt("source-control").show(ui, |ui| {
                                if self.project.git.available { self.git_panel(ui); }
                                self.scm_sections(ui);
                            });
                        } else {
                            self.git_panel(ui);
                        }
                    }
                    Side::Search if !self.has_folder => {
                        Frame::NONE.inner_margin(16).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 10.;
                            ui.label("Open a folder to search across files.");
                            if ui.link("Open Folder…").clicked() {
                                self.action(ctx, Folder);
                            }
                        });
                    }
                    Side::Search => self.search_panel(ui),
                    Side::Settings => self.settings_panel(ui),
                    Side::Outline => self.outline_panel(ui),
                }
            });
    }
    pub fn git_details(&mut self, ctx: &Context) {
        let Some((path, line)) = self.git_view.clone() else {
            return;
        };
        let mut open = true;
        let mut selected = None;
        let title = if let Some(row) = line {
            format!("Line blame   ·   {}:{}", name(&path), row + 1)
        } else {
            format!("History   ·   {}", name(&path))
        };
        Window::new(title)
            .id(Id::new("history_panel"))
            .default_width(525.)
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                if self.project.history_busy {
                    ui.spinner();
                    return;
                }
                if let Some(msg) = &self.project.blame {
                    ui.label(msg);
                    return;
                }
                if self.project.history.is_empty() {
                    ui.label("No history found for this file in the current repository.");
                    return;
                }
                ui.label(RichText::new("Select a commit to open a copy of the file.").color(colors().dim));
                ui.separator();
                ScrollArea::vertical().max_height(380.).show(ui, |ui| {
                    for (id, detail) in &self.project.history {
                        ui.horizontal(|ui| {
                            ui.colored_label(colors().link, RichText::new(id).monospace());
                            if ui
                                .add(Button::new(detail).frame(false).truncate())
                                .on_hover_text(detail)
                                .clicked()
                            {
                                selected = Some(id.clone());
                            }
                        });
                    }
                });
            });
        if let Some(hash) = selected {
            match self.project.revision(&path, &hash) {
                Ok(s) => {
                    let ix = self.add(Doc::new(format!("{hash} · {}", name(&path)), &s, None));
                    self.activate(ix);
                    open = false;
                }
                Err(msg) => self.notice(msg),
            }
        }
        if !open {
            self.git_view = None;
        }
    }
    fn git_panel(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(10.);
            if ui.button(format!("{}  File History", i::HISTORY)).clicked() {
                self.action(ui.ctx(), FileHistory)
            }
            if ui.button("Line Blame").clicked() {
                self.action(ui.ctx(), Blame)
            }
        });
        ui.add_space(10.);
        let git = &self.project.git;
        if !git.available {
            ui.add_space(8.);
            ui.indent("none", |ui| {
                ui.label(if self.project.git_busy {
                    "Reading Git status…"
                } else {
                    "No Git repository detected."
                });
            });
            return;
        }
        ui.horizontal(|ui| {
            ui.add_space(12.);
            ui.label(format!("{}  {}", i::GIT_BRANCH, git.branch));
        });
        ui.add_space(12.);
        if git.changes.is_empty() {
            ui.indent("clean", |ui| {
                ui.label("No pending changes");
            });
            return;
        }
        let changes = git.changes.clone();
        ScrollArea::vertical().id_salt("scm").show(ui, |ui| {
            for staged in [true, false] {
                let count = changes.iter().filter(|c| c.staged == staged).count();
                if count == 0 {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.add_space(10.);
                    section(
                        ui,
                        &format!(
                            "{}  {}    {count}",
                            i::CHEVRON_DOWN,
                            if staged { "STAGED CHANGES" } else { "CHANGES" }
                        ),
                    );
                });
                for change in changes.iter().filter(|c| c.staged == staged) {
                    let path = &change.path;
                    ui.horizontal(|ui| {
                        ui.add_space(14.);
                        ui.colored_label(
                            if staged { colors().green } else { colors().orange },
                            change.status.to_string(),
                        );
                        let (icon, _) = ui.allocate_exact_size(Vec2::splat(16.), Sense::hover());
                        paint_file(ui.painter(), icon.center(), path, 16.);
                        let label = RichText::new(name(path)).size(13.);
                        if ui
                            .add_sized(
                                [ui.available_width() - 62., 24.],
                                Button::new(label).frame(false).truncate(),
                            )
                            .on_hover_text(format!("Open Diff\n{}", path.display()))
                            .clicked()
                        {
                            match self.project.diff(path, staged) {
                                Ok(s) => {
                                    let d = Doc::new(format!("{}.diff", name(path)), &s, None);
                                    let n = self.add(d);
                                    self.activate(n);
                                }
                                Err(e) => self.notice(e),
                            }
                        }
                        if btn(ui, i::GO_TO_FILE, "Open File") {
                            self.open(path.clone())
                        }
                        if btn(
                            ui,
                            if staged { i::REMOVE } else { i::ADD },
                            if staged {
                                "Unstage Changes"
                            } else {
                                "Stage Changes"
                            },
                        ) {
                            self.project.stage(path, !staged)
                        }
                    });
                }
                ui.add_space(10.);
            }
        });
    }
    fn settings_panel(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("settings").show(ui, |ui| {
            Frame::NONE.inner_margin(14).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(5., 8.);
                section(ui, "APPEARANCE");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Color theme");
                    if ui.button(self.theme_name()).on_hover_text("Select Color Theme   Ctrl+K Ctrl+T").clicked() {
                        self.action(ui.ctx(), ColorTheme);
                    }
                });
                section(ui, "EDITOR");
                ui.horizontal(|ui| {
                    ui.label("Font size");
                    ui.add(
                        DragValue::new(&mut self.prefs.size)
                            .range(10.0..=32.)
                            .speed(0.2)
                            .suffix(" px"),
                    );
                });
                ui.checkbox(&mut self.prefs.motion, "Smooth typing & scrolling")
                    .on_hover_text("Animate the caret, typed text and scrolling");
                ui.horizontal(|ui| {
                    ui.label("Frame limit");
                    ComboBox::from_id_salt("animation-fps")
                        .selected_text(pacing::label(self.prefs.fps))
                        .width(100.)
                        .show_ui(ui, |ui| {
                            for &hz in pacing::RATES {
                                ui.selectable_value(&mut self.prefs.fps, hz, pacing::label(hz));
                            }
                        })
                        .response
                        .on_hover_text(
                            "Applies to active animations. Input always redraws immediately.",
                        );
                });
                ui.checkbox(&mut self.prefs.vsync, "VSync (restart required)")
                    .on_hover_text("Synchronize with the display to reduce tearing.");
                ui.checkbox(&mut self.prefs.frame_meter, "FPS counter")
                    .on_hover_text("Shows the recent redraw rate in the status bar.");
                ui.checkbox(&mut self.prefs.keystrokes, "Keystroke overlay")
                    .on_hover_text("Show shortcuts and navigation keys while presenting.");
                ui.checkbox(&mut self.prefs.show_welcome, "Show Welcome on startup");
                ui.checkbox(&mut self.prefs.numbers, "Line numbers");
                ui.add_enabled(
                    self.prefs.numbers,
                    Checkbox::new(&mut self.prefs.relative, "Relative line numbers"),
                );
                ui.checkbox(&mut self.prefs.inline_diagnostics, "Inline diagnostics")
                    .on_hover_text("Use F8 and Shift+F8 to move between problems.");
                ui.checkbox(&mut self.prefs.minimap, "Minimap");
                ui.checkbox(&mut self.prefs.sticky_scroll, "Sticky Scroll");
                ui.checkbox(&mut self.prefs.centered, "Centered layout")
                    .on_hover_text("Keep a single editor centered on wide screens.");
                ui.checkbox(&mut self.prefs.suggest, "Quick suggestions");
                if ui
                    .checkbox(&mut self.prefs.auto_tools, "Automatic IntelliSense")
                    .changed()
                {
                    self.reset_tools();
                }
                if ui.link("Manage Workspace Trust").clicked() {
                    self.action(ui.ctx(), Trust);
                }
                if ui.checkbox(&mut self.prefs.vim, "Vim mode").changed() {
                    self.vim.reset();
                }
                ui.separator();
                section(ui, "IMPORT FROM VS CODE");
                if ui.button("Import settings.json…").clicked() {
                    self.action(ui.ctx(), ImportSettings);
                }
                if ui.button("Import keybindings.json…").clicked() {
                    self.action(ui.ctx(), ImportKeys);
                }
                let n = self.prefs.keymap.len();
                if n > 0
                    && ui
                        .button(format!("Remove {n} imported shortcuts"))
                        .clicked()
                {
                    self.prefs.keymap.reset();
                }
                let ext = self.doc().ext.clone();
                if ui
                    .button("Import snippets…")
                    .on_hover_text("Replace the imported snippets for this file type")
                    .clicked()
                {
                    self.action(ui.ctx(), ImportSnippets);
                }
                if let Some(list) = self.prefs.snippets.get(&ext)
                    && ui
                        .button(format!("Remove {} imported snippets", list.len()))
                        .clicked()
                {
                    self.prefs.snippets.remove(&ext);
                }
                ui.separator();
                section(ui, "CURRENT FILE");
                let utf8=self.doc().encoding==document::Encoding::Utf8;
                let b = &mut self.doc_mut().b;
                ui.horizontal(|ui| {
                    ui.label("Tab size");
                    ui.add(DragValue::new(&mut b.tab_size).range(1..=16));
                });
                ui.checkbox(&mut b.spaces, "Insert spaces");
                ui.checkbox(&mut b.crlf, "CRLF line endings");
                if utf8 {ui.checkbox(&mut b.bom, "UTF-8 BOM");}
                ui.separator();
                section(ui, "LANGUAGE SERVER");
                ui.label(format!("{}  ·  stdio", self.doc().language()));
                if ui.button("Start installed IntelliSense").clicked() {
                    self.action(ui.ctx(), StartTools);
                }
                ui.label(
                    RichText::new(
                        "Choose a trusted local executable. It runs with access to this project.",
                    )
                    .color(colors().dim)
                    .size(13.),
                );
                ui.add(
                    TextEdit::singleline(&mut self.language.path)
                        .hint_text("Executable path")
                        .desired_width(f32::INFINITY),
                );
                if ui.button("Browse…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_file()
                {
                    self.language.path = p.display().to_string();
                }
                ui.add(
                    TextEdit::singleline(&mut self.language.args)
                        .hint_text("Arguments, e.g. --stdio")
                        .desired_width(f32::INFINITY),
                );
                if self.language.client.is_some() {
                    if ui.button("Stop Server").clicked() {
                        self.action(ui.ctx(), Disconnect);
                    }
                } else if ui.button("Start for Current Language").clicked() {
                    if !self.trusted {
                        self.trust_dialog = true;
                        return;
                    }
                    let exe = PathBuf::from(&self.language.path);
                    if !exe.is_absolute() || !exe.is_file() {
                        self.language.status = "Choose an absolute executable path.".into();
                    } else if self.doc().path.is_none() {
                        self.language.status = "Save the current file first.".into();
                    } else if let Some(args) = shlex::split(&self.language.args) {
                        self.language.synced.clear();
                        self.language.diags.clear();
                        self.manual_tools();
                        self.language.ext = self.doc().ext.clone();
                        self.language.client = Some(intelligence::Client::Protocol(
                            lsp::Client::start(&exe, &args, &self.project.root, ui.ctx()),
                        ));
                        self.language.status = "Starting…".into();
                    } else {
                        self.language.status = "Invalid argument quotes.".into()
                    }
                }
                if !self.language.status.is_empty() {
                    ui.label(&self.language.status);
                }
                ui.separator();
                ui.label(
                    RichText::new(concat!(
                        "Oxide  ",
                        env!("CARGO_PKG_VERSION"),
                        "   ·   Local settings only"
                    ))
                    .size(12.)
                    .color(colors().dim),
                );
            });
        });
    }
}

impl App {
    fn integrations(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("integrations").show(ui,|ui|{
            Frame::NONE.inner_margin(Margin::symmetric(19,12)).show(ui,|ui|{
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing=vec2(4.,10.);
                let primary=|ui:&mut Ui,title:&str|ui.add_sized([ui.available_width(),27.],Button::new(RichText::new(title).color(Color32::WHITE)).fill(colors().blue)).clicked();
                match self.side{
                    Side::Run=>{
                        self.debug_sidebar_ui(ui);
                        ui.separator();
                        if primary(ui,"Run Task…"){self.action(ui.ctx(),Task);}
                        ui.label("Pick a task from .vscode/tasks.json or enter a command to run in the terminal.");
                        if !self.task.is_empty() && ui.button("Rerun Last Task").clicked(){self.action(ui.ctx(),Repeat);}
                        if ui.link("Toggle Integrated Terminal").clicked(){self.action(ui.ctx(),Terminal);}
                        ui.separator();
                        section(ui,"SOURCE CONTROL");
                        if ui.link("Compare Active File with Saved").clicked(){self.action(ui.ctx(),Review);}
                        if ui.link("Show File History").clicked(){self.action(ui.ctx(),FileHistory);}
                    }
                    Side::Tools=>{
                        ui.label(RichText::new(self.doc().language()).size(17.).color(Color32::WHITE));
                        if ui.checkbox(&mut self.prefs.auto_tools,"Automatic IntelliSense").changed(){self.reset_tools();}
                        let running=self.language.supports(&self.doc().ext);
                        if self.trusted && intelligence::js(&self.doc().ext){
                            let mut partial=self.lightweight_ts();
                            if ui.checkbox(&mut partial,"Analyze open files only").on_hover_text("Use less memory. Omits project-wide type diagnostics.").changed(){
                                self.ts_partial=Some(partial);
                                if running{self.action(ui.ctx(),StartTools);}
                            }
                        }
                        if !self.language.status.is_empty(){ui.label(&self.language.status);}
                        if !self.trusted&&ui.link("Manage Workspace Trust").clicked(){self.action(ui.ctx(),Trust);}
                        if !running && self.doc().path.is_some() && primary(ui,"Start IntelliSense"){self.action(ui.ctx(),StartTools);}
                        if self.language.client.is_some() && ui.button("Stop Language Server").clicked(){
                            self.action(ui.ctx(),Disconnect);
                        }
                        if !running{
                            ui.label("Open a supported file to get suggestions as you type.");
                            ui.label(RichText::new("Supports installed TypeScript, JavaScript, HTML, CSS, JSON and Rust services.").color(colors().dim));
                        }
                        if ui.link("Configure Language Server…").clicked(){self.action(ui.ctx(),Connect);}
                        ui.separator();
                        section(ui,"EDITOR");
                        for (a,text) in [(Suggest,"Trigger Suggest"),(ParamHints,"Trigger Parameter Hints"),(Snippets,"Insert Snippet…"),(Hover,"Show Symbol Information"),(Definition,"Go to Definition"),(Format,"Format Document"),(Problems,"Problems")]{
                            if ui.link(text).clicked(){self.action(ui.ctx(),a);}
                        }
                    }
                    Side::Profile=>{
                        ui.label(RichText::new("Local profile").size(17.).color(Color32::WHITE));
                        ui.label("Settings stay on this device. No account is required.");
                        if primary(ui,"Open Settings"){self.action(ui.ctx(),Settings);}
                        ui.separator();
                        section(ui,"IMPORT FROM VS CODE");
                        for (a,label) in [(ImportSettings,"Settings…"),(ImportKeys,"Keyboard Shortcuts…"),(ImportSnippets,"User Snippets…")]{
                            if ui.link(label).clicked(){self.action(ui.ctx(),a);}
                        }
                    }
                    _=>{}
                }
            });
        });
    }
    pub fn utility_windows(&mut self, ctx: &Context) {
        if self.notifications {
            Window::new("Notifications")
                .anchor(Align2::RIGHT_BOTTOM, [-8., -30.])
                .resizable(false)
                .collapsible(false)
                .open(&mut self.notifications)
                .show(ctx, |ui| {
                    ui.set_width(320.);
                    if self.notices.is_empty() {
                        ui.label("No new notifications");
                    } else {
                        ScrollArea::vertical().max_height(280.).show(ui, |ui| {
                            for note in self.notices.iter().rev() {
                                ui.label(note);
                                ui.separator();
                            }
                        });
                        if ui.button("Clear All").clicked() {
                            self.notices.clear();
                        }
                    }
                });
        }
        if self.help {
            Window::new("About Oxide")
                .anchor(Align2::CENTER_CENTER, [0., 0.])
                .collapsible(false)
                .resizable(false)
                .open(&mut self.help)
                .show(ctx, |ui| {
                    ui.set_width(350.);
                    ui.label(concat!(
                        "Oxide ",
                        env!("CARGO_PKG_VERSION"),
                        "   ·   Native Rust editor"
                    ));
                    ui.label("Partial port of Code - OSS. No built-in analytics.");
                    ui.separator();
                    ui.label("Ctrl+P     Quick Open");
                    ui.label("Ctrl+Shift+P     Command Palette");
                    ui.label("Ctrl+Shift+X     Extensions");
                    ui.label("Ctrl+Space     Trigger Suggest");
                });
        }
    }
}
