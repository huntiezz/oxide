//! Window chrome adapted from Code - OSS modernUI and floatingPanels.
use crate::style::palette as colors;
use super::*;
use Action::*;
use egui::Frame;
use icons as i;

const MENUS: [&str; 9] = [
    "File",
    "Edit",
    "Selection",
    "View",
    "Go",
    "Run",
    "Terminal",
    "Help",
    "…",
];
fn hover_button(ui: &mut Ui, r: Rect, id: impl std::hash::Hash, selected: bool) -> Response {
    let response = ui
        .interact(r, ui.id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let (hover,press)=button_motion(ui,&response);
    let palette=colors();
    if selected || hover>0. {
        let fill=if selected {palette.active} else {palette.hover.gamma_multiply(hover)};
        ui.painter().rect_filled(r.shrink(press),5,fill);
    }
    response
}
fn tool(ui: &mut Ui, point: Pos2, glyph: &str, label: &str, tint: Color32) -> bool {
    let resp = hover_button(
        ui,
        Rect::from_center_size(point, vec2(23., 23.)),
        label,
        false,
    );
    ui.painter().text(
        point,
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(16.),
        if resp.hovered() { colors().text } else { tint },
    );
    resp.on_hover_text(label).clicked()
}
fn status_text(ui:&Ui,text:&str,tint:Color32)->std::sync::Arc<egui::Galley>{
    let mut job=egui::text::LayoutJob::default();
    let mut start=0;
    for (n,ch) in text.char_indices(){
        if !matches!(ch as u32,0xe000..=0xf8ff){continue;}
        if start<n{job.append(&text[start..n],0.,TextFormat::simple(FontId::proportional(12.),tint));}
        start=n+ch.len_utf8();
        let mut icon=TextFormat::simple(FontId::proportional(16.),tint);
        icon.valign=Align::Center;
        job.append(&text[n..start],0.,icon);
    }
    if start<text.len(){
        let mut label=TextFormat::simple(FontId::proportional(12.),tint);
        label.valign=Align::Center;
        job.append(&text[start..],0.,label);
    }
    ui.painter().layout_job(job)
}
fn text_button(ui: &mut Ui, point: Pos2, text: &str, tip: &str, tint: Color32) -> Response {
    let g=status_text(ui,text,tint);
    let r = Rect::from_min_size(point - vec2(0., 12.), vec2(g.size().x + 16., 24.));
    let resp = hover_button(ui, r, tip, false);
    ui.painter().galley(r.center() - g.size() * 0.5, g, tint);
    resp.on_hover_text(tip)
}
fn menu_entries(id: usize) -> (&'static [Action], &'static [usize]) {
    match id {
        0 => (
            &[
                New, NewWindow, Open, Folder, OpenWorkspace, Recent, AddFolder, SaveWorkspace, Save, SaveAs, SaveAll, RevertFile, Review, Settings, Shortcuts, ColorTheme,
                Trust, Close, Quit,
            ],
            &[2, 6, 8, 12, 14],
        ),
        1 => (
            &[
                Undo, Redo, Cut, Copy, Paste, Find, Replace, Search, Comment, Duplicate,
                DeleteLine, Format, FormatSelection, Rename, QuickFix, Snippets,
            ],
            &[2, 5, 8, 11],
        ),
        2 => (&[
            SelectAll, Above, Below, CursorsLineEnds, CursorsTop, CursorsBottom,
            NextMatch, PreviousMatch, MoveNextMatch, MovePreviousMatch, AllMatches,
            CreateManualFold, RemoveManualFold,
        ], &[1, 6, 11]),
        3 => (
            &[
                Palette, Explorer, Search, Git, RunView, Extensions, Testing, Tools, Problems, OutputPanel, DebugConsole, Terminal, Ports,
                Sidebar, RightSide, Split, Minimap, Zen, Animation, Vim,
            ],
            &[1, 8, 10, 13],
        ),
        4 => (
            &[
                Back,
                Forward,
                Quick,
                Symbol,
                Line,
                Definition,
                Declaration,
                TypeDefinition,
                Implementations,
                References,
                Hover,
                NextProblem,
                PreviousProblem,
                GotoParentFold,
                GotoPreviousFold,
                GotoNextFold,
            ],
            &[2, 5, 11, 13],
        ),
        5 => (&[DebugStart,DebugStop,DebugRestart,DebugPause,DebugStepOver,DebugStepInto,DebugStepOut,Breakpoint,ClearBreakpoints,DebugConfig,RunView,TestRunAll,TestRunFile,TestRunCursor,TestDebugCursor,TestCancel,Task,Repeat], &[4,7,10,11,16]),
        6 => (&[NewTerminal, Terminal, Task, Repeat], &[2]),
        7 => (
            &[
                Welcome,
                Notes,
                Palette,
                ImportSettings,
                ImportKeys,
                ImportSnippets,
                Help,
            ],
            &[2, 3, 6],
        ),
        9 => (
            &[Sidebar, RightSide, TogglePanel, PanelSize, SplitRight, SplitDown, JoinGroups, Minimap, Centered, Zen],
            &[3, 4],
        ),
        10 => (
            &[New, Open, Folder, OpenWorkspace, AddFolder, SaveWorkspace, Refresh, OpenEditors, Outline, FileHistory, Settings],
            &[3, 6, 7, 10],
        ),
        11 => (
            &[
                Chat, Ask, AgentRegistry, McpRegistry, McpTools, SkillRegistry, InstalledSkills,
                Tools, Suggest, ParamHints, Snippets, Hover, Format, Definition, Problems, Connect, Disconnect,
            ],
            &[2, 7, 14],
        ),
        12 => (
            &[InstallVsix, RefreshExtensions, Workbench, Tools, RestartExtensions],
            &[2],
        ),
        _ => (&[], &[]),
    }
}
fn visible_menus(width: f32) -> usize {
    if width >= 1360. {
        8
    } else if width >= 1120. {
        6
    } else if width >= 980. {
        4
    } else if width >= 850. {
        3
    } else {
        2
    }
}

impl App {
    pub fn menu_at(&mut self, idx: usize, origin: Pos2) {
        self.menu_row = 0;
        self.menu = if self.menu == Some(idx) {
            None
        } else {
            Some(idx)
        };
        self.menu_origin = origin;
    }
    pub fn titlebar(&mut self, ctx: &Context) {
        self.resize_windows(ctx);
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let maximize = || ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        // The restricted-mode strip shares the two-pixel gutter above the panels.
        let title_height=if self.banner && !self.trusted {33.} else {35.};
        TopBottomPanel::top("title")
            .exact_height(title_height)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(colors().title_bg))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let y = rect.center().y.round();
                let top = y - 12.;
                let drag = ui.interact(rect.shrink(3.), Id::new("move"), Sense::click_and_drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag)
                }
                if drag.double_clicked() {
                    maximize()
                }
                let p = ui.painter().clone();
                crate::art::logo(&p, pos2(18., y), 17.);
                let mut x = 35.;
                let count = visible_menus(rect.width());
                if ctx.current_pass_index() == 0 {
                    for (id, key) in [
                        Key::F,
                        Key::E,
                        Key::S,
                        Key::V,
                        Key::G,
                        Key::R,
                        Key::T,
                        Key::H,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if ctx.input(|i| i.modifiers.alt && !i.modifiers.ctrl && i.key_pressed(key))
                        {
                            self.menu_at(id, pos2(38., 30.));
                        }
                    }
                }
                for n in (0..count).chain((count < 8).then_some(8)) {
                    let title = if n == 8 { i::ELLIPSIS } else { MENUS[n] };
                    let font = FontId::proportional(if n == 8 { 16. } else { 13. });
                    let mut job=egui::text::LayoutJob::simple_singleline(title.to_owned(),font.clone(),colors().text);
                    job.round_output_to_gui=false;
                    // Preserve fractional advances so the menu does not drift
                    // by several pixels across the row at fractional DPI.
                    let w=p.layout_job(job).size().x+if n==1 {17.5} else {16.};
                    let r = Rect::from_min_size(pos2(x, top), vec2(w, 24.));
                    let selected = self.menu == Some(n);
                    let resp = hover_button(ui, r, n, selected);
                    if resp.clicked()
                        || (resp.hovered()
                            && !selected
                            && self.menu.is_some_and(|id| id <= 8)
                            && ctx.input(|i| i.pointer.delta() != Vec2::ZERO))
                    {
                        clear_focus(ctx);
                        self.menu_at(n, pos2(r.left(), 29.));
                    }
                    if selected {
                        self.menu_origin = pos2(r.left(), 29.);
                    }
                    p.text(
                        r.center()-vec2(0.,1.),
                        Align2::CENTER_CENTER,
                        title,
                        font,
                        if resp.hovered() || selected {
                            colors().text
                        } else {
                            colors().title_fg
                        },
                    );
                    x = r.right();
                }
                let right = rect.right();
                let width = (rect.width() * 0.38 + 2.).round()
                    .min(620.)
                    .min((right - 260. - x - 80.).max(122.));
                let left = ((rect.width() - width) * 0.5 + 26.).floor()
                    .clamp(x + 54., (right - 258. - width).max(x + 54.));
                if tool(
                    ui,
                    pos2((left - 46.).max(x+10.), y),
                    i::ARROW_LEFT,
                    "Go Back  Alt+Left",
                    if self.history.is_empty() {
                        colors().title_fg.gamma_multiply(0.45)
                    } else {
                        colors().title_fg
                    },
                ) {
                    self.action(ctx, Back);
                }
                if tool(
                    ui,
                    pos2((left - 20.).max(x+36.), y),
                    i::ARROW_RIGHT,
                    "Go Forward  Alt+Right",
                    if self.forward.is_empty() {
                        colors().title_fg.gamma_multiply(0.45)
                    } else {
                        colors().title_fg
                    },
                ) {
                    self.action(ctx, Forward);
                }
                let bar = Rect::from_min_size(pos2(left, top), vec2(width, 24.));
                let mut search = bar;
                search.max.x -= 51.;
                let resp = ui
                    .interact(search, Id::new("title-quick"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                let (hover,press) = button_motion(ui,&resp);
                p.rect(
                    bar,
                    5,
                    colors().cmd_bg.lerp_to_gamma(colors().cmd_hover,(hover+press*0.15).min(1.)),
                    Stroke::new(1f32,colors().cmd_border.lerp_to_gamma(colors().input_edge,hover)),
                    StrokeKind::Inside,
                );
                let name = self.workspace_name();
                p.with_clip_rect(search.shrink(4.)).text(
                    search.left_center() + vec2(10., press*0.55),
                    Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(12.),
                    if self.has_folder {colors().cmd_fg} else {colors().title_fg},
                );
                if resp.on_hover_text("Quick Open  Ctrl+P").clicked() {
                    self.action(ctx, Quick);
                }
                p.vline(search.right(), (y-7.)..=(y+7.), Stroke::new(1f32, colors().cmd_border));
                if tool(
                    ui,
                    pos2(bar.right() - 35., y),
                    i::CHAT_SPARKLE,
                    "Open Chat  Ctrl+Alt+I",
                    colors().text,
                ) {
                    if self.right_bar && self.agents.chat {self.right_bar=false;}else{self.action(ctx, Chat);}
                }
                if tool(
                    ui,
                    pos2(bar.right() - 12., y),
                    i::CHEVRON_DOWN,
                    "Chat, Agents and Language Tools",
                    colors().text,
                ) {
                    self.menu_at(11, pos2(bar.right() - 206., 29.));
                }
                if bar.right() + 38. < right - 230.
                    && tool(
                        ui,
                        pos2(bar.right() + 16., y),
                        i::AGENT,
                        "Browse Agents",
                        colors().title_fg,
                    )
                {
                    self.action(ctx, AgentRegistry);
                }
                for (dx, icon, tip, action) in [
                    (232., i::LAYOUT, "Customize Layout", LayoutMenu),
                    (
                        206.,
                        if self.sidebar {
                            i::LAYOUT_SIDEBAR_LEFT
                        } else {
                            i::LEFT_OFF
                        },
                        "Toggle Primary Side Bar  Ctrl+B",
                        Sidebar,
                    ),
                    (
                        180.,
                        if self.terminal_open {
                            i::LAYOUT_PANEL
                        } else {
                            i::PANEL_OFF
                        },
                        "Toggle Panel  Ctrl+J",
                        TogglePanel,
                    ),
                    (
                        154.,
                        if self.right_bar {
                            i::LAYOUT_SIDEBAR_RIGHT
                        } else {
                            i::RIGHT_OFF
                        },
                        "Toggle Secondary Side Bar  Ctrl+Alt+B",
                        RightSide,
                    ),
                ] {
                    if right - dx - 12. > bar.right()
                        && tool(ui, pos2(right - dx, y), icon, tip, colors().title_fg)
                    {
                        if action == LayoutMenu {
                            self.menu_at(9, pos2(right - 337., 29.));
                        } else {
                            self.action(ctx, action);
                        }
                    }
                }
                for (n, (glyph, label)) in [
                    (i::CHROME_CLOSE, "Close"),
                    (
                        if max {
                            i::CHROME_RESTORE
                        } else {
                            i::CHROME_MAXIMIZE
                        },
                        "Maximize / Restore",
                    ),
                    (i::CHROME_MINIMIZE, "Minimize"),
                ]
                .into_iter()
                .enumerate()
                {
                    let r = Rect::from_center_size(
                        pos2(right - 23. - 46. * n as f32, rect.center().y),
                        vec2(46., rect.height()),
                    );
                    let resp = ui.interact(r, Id::new(label), Sense::click());
                    let (hover,press)=button_motion(ui,&resp);
                    if hover>0. {
                        let ink=if n==0 {Color32::from_rgb(196,43,28)}else{colors().hover};
                        p.rect_filled(r,0,ink.gamma_multiply(hover));
                    }
                    p.text(
                        r.center()+vec2(0.,press*0.7),
                        Align2::CENTER_CENTER,
                        glyph,
                        FontId::proportional(14.),
                        colors().title_fg.lerp_to_gamma(if n==0{Color32::WHITE}else{colors().text},hover),
                    );
                    if resp.on_hover_text(label).clicked() {
                        match n {
                            0 => self.action(ctx, Quit),
                            1 => maximize(),
                            _ => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                        }
                    }
                }
            });
    }

    pub fn workbench_menu(&mut self, ctx: &Context) {
        let Some(id) = self.menu else { return };
        let overflow = id == 8;
        let (actions, breaks) = menu_entries(id);
        let first = visible_menus(ctx.content_rect().width());
        let count = if overflow { 8 - first } else { actions.len() };
        if count == 0 {
            self.menu = None;
            return;
        }
        let key = |key| ctx.current_pass_index() == 0 && ctx.input(|i| i.key_pressed(key));
        if key(Key::Escape) {
            self.menu = None;
            return;
        }
        if id <= 8 && (key(Key::ArrowLeft) || key(Key::ArrowRight)) {
            self.menu = Some((id + if key(Key::ArrowLeft) { 7 } else { 1 }) % 8);
            self.menu_row = 0;
            return;
        }
        let keyboard = key(Key::ArrowUp) || key(Key::ArrowDown);
        if keyboard {
            self.menu_row = (self.menu_row + if key(Key::ArrowUp) { count - 1 } else { 1 }) % count;
        }
        let mut pick = key(Key::Enter).then_some(self.menu_row);
        let mut next_origin = self.menu_origin;
        let width = if overflow { 196. } else { 314. };
        let res = Area::new(Id::new("menubar_popup"))
            .fixed_pos(self.menu_origin)
            .order(Order::Foreground)
            .fade_in(false)
            .show(ctx, |ui| {
                Frame::popup(ui.style())
                    .fill(colors().menu)
                    .stroke(Stroke::new(1f32, colors().line))
                    .corner_radius(6)
                    .inner_margin(4)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        ScrollArea::vertical()
                            .max_height(ctx.content_rect().height() - 55.)
                            .show(ui, |ui| {
                                for n in 0..count {
                                    if breaks.contains(&n) {
                                        let (sep, _) =
                                            ui.allocate_exact_size(vec2(width, 9.), Sense::hover());
                                        ui.painter().hline(
                                            sep.x_range(),
                                            sep.center().y,
                                            Stroke::new(1f32, colors().line),
                                        );
                                    }
                                    let (r, resp) =
                                        ui.allocate_exact_size(vec2(width, 25.), Sense::click());
                                    let p = ui.painter_at(r);
                                    if resp.hovered()
                                        && ctx.input(|i| i.pointer.delta() != Vec2::ZERO)
                                    {
                                        self.menu_row = n;
                                    }
                                    if self.menu_row == n {
                                        p.rect_filled(r, 4, colors().list_selected);
                                        if keyboard {
                                            resp.scroll_to_me(None);
                                        }
                                        next_origin = r.right_top();
                                    }
                                    let (label, key, checked) = if overflow {
                                        (MENUS[n + first], i::CHEVRON_RIGHT, false)
                                    } else {
                                        let a = actions[n];
                                        let (label, shortcut) = a.info();
                                        let checked = match a {
                                            Sidebar => self.sidebar,
                                            RightSide => self.right_bar,
                                            Terminal => self.terminal_visible(),
                                            TogglePanel=>self.terminal_open,
                                            Minimap => self.prefs.minimap,
                                            Animation => self.prefs.motion,
                                            Centered => self.prefs.centered,
                                            Vim => self.prefs.vim,
                                            _ => false,
                                        };
                                        (
                                            label.split_once(": ").map_or(label, |(_, l)| l),
                                            shortcut,
                                            checked,
                                        )
                                    };
                                    if checked {
                                        p.text(
                                            r.left_center() + vec2(12., 0.),
                                            Align2::CENTER_CENTER,
                                            i::CHECK,
                                            FontId::proportional(16.),
                                            colors().menu_fg,
                                        );
                                    }
                                    p.text(
                                        r.left_center() + vec2(26., 0.),
                                        Align2::LEFT_CENTER,
                                        label,
                                        FontId::proportional(13.),
                                        colors().menu_fg,
                                    );
                                    p.text(
                                        r.right_center() - vec2(13., 0.),
                                        Align2::RIGHT_CENTER,
                                        key,
                                        FontId::proportional(13.),
                                        colors().menu_fg,
                                    );
                                    if resp.clicked() {
                                        pick = Some(n);
                                    }
                                }
                            });
                    });
            });
        if let Some(n) = pick {
            if overflow {
                self.menu_at(n + first, next_origin)
            } else {
                self.action(ctx, actions[n])
            }
        } else if res.response.clicked_elsewhere()
            && ctx.pointer_hover_pos().is_none_or(|p| p.y > 32.)
        {
            self.menu = None;
        }
    }

    pub fn trust_banner(&mut self, ctx: &Context) {
        if self.trusted || !self.banner {
            return;
        }
        TopBottomPanel::top("restricted").exact_height(26.).show_separator_line(false).frame(Frame::NONE.fill(colors().banner)).show(ctx,|ui|{
            let r=ui.max_rect();
            let p=ui.painter().clone();
            let c=r.center().y+1.;
            p.text(pos2(18.,c),Align2::CENTER_CENTER,i::SHIELD,FontId::proportional(16.),Color32::from_rgb(55,148,255));
            let width=|text:&str|p.layout_no_wrap(text.into(),FontId::proportional(12.),colors().banner_fg).size().x;
            let reserved=width("Manage")+width("Learn More")+35.;
            let buttons_end=r.right()-39.;
            let message=[
                "Restricted Mode is intended for safe code browsing. Trust this window to enable all features.",
                "Trust this window to enable all features.",
                "Restricted Mode",
            ].into_iter().find(|text|32.+width(text)+reserved<=buttons_end).unwrap_or("Restricted Mode");
            let t=p.text(pos2(32.,c),Align2::LEFT_CENTER,message,FontId::proportional(12.),colors().banner_fg);
            let mut x=t.right()+18.;
            for (cap,details) in [("Manage",false),("Learn More",true)]{
                if x+width(cap)>buttons_end { break; }
                let link=p.text(pos2(x,c),Align2::LEFT_CENTER,cap,FontId::proportional(12.),colors().banner_fg);
                p.hline(link.x_range(),link.bottom()-2.,Stroke::new(1f32,colors().banner_fg));
                if ui.interact(link,Id::new(cap),Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked(){
                    self.trust_dialog=true;self.trust_details=details;
                }
                x=link.right()+17.;
            }
            if tool(ui,r.right_center()-vec2(21.,0.),i::CLOSE,"Dismiss Restricted Mode banner",colors().banner_fg){self.banner=false;}
        });
    }
    pub fn set_trust(&mut self, trusted: bool) {
        if self.has_folder
            && !cfg!(test)
            && let Err(e) = remember(self.project.folders(), trusted)
        {
            self.notice(format!("Could not save folder trust. {e}"));
            if trusted {
                return;
            }
        }
        self.extensions.stop();
        self.agents=Default::default();
        self.trusted = trusted;
        self.banner = !trusted;
        self.trust_dialog = false;
        self.trust_details = false;
        self.reset_tools();
        if !trusted {
            self.terminal_open = false;
            self.panel=Default::default();
            self.debug=Default::default();
            self.testing=Default::default();
            self.notebooks=Default::default();
            self.terminal = Default::default();
            self.git_view = None;
            self.multiple = None;
            self.project = Project::from_workspace(self.project.workspace.clone(), false);
        } else {
            self.project.allow_git = true;
            self.project.refresh_git();
        }
    }
    pub fn trust_window(&mut self, ctx: &Context) {
        if !self.trust_dialog {
            return;
        }
        let mut choice = None;
        let mut cancel = false;
        let response=egui::Modal::new(Id::new("workspace-trust")).show(ctx,|ui|{
            ui.set_width(455f32.min((ctx.content_rect().width()-50.).max(200.)));
            Frame::NONE.inner_margin(14).show(ui,|ui|{
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y=10.;
                ui.label(RichText::new(if self.trusted{"This window is trusted"}else{"Do you trust the authors of these files?"}).font(semibold(18.)));
                if self.has_folder{
                    ScrollArea::vertical().max_height(139.).show(ui,|ui|{
                        for f in self.project.folders(){ui.label(RichText::new(f.path.display().to_string()).color(colors().dim));}
                    });
                }
                ui.label("Trust allows project tasks, terminal sessions, Git and language servers that read project configuration. These tools can run code on your computer.");
                if self.trust_details||!self.trusted{
                    ui.label("In Restricted Mode you can edit, search and save files. Installed web language services can still provide completions. TypeScript analyzes open files only.");
                }
                if !self.has_folder{ui.label("Trust applies to this window only.");}
                ui.horizontal(|ui|{
                    if ui.add(Button::new(RichText::new(if self.trusted{"Switch to Restricted Mode"}else{"Trust Window"}).color(Color32::WHITE)).fill(colors().blue)).clicked(){choice=Some(!self.trusted);}
                    if ui.button("Cancel").clicked(){cancel=true;}
                });
            });
        });
        if let Some(trust) = choice {
            self.set_trust(trust);
        } else if cancel || response.should_close() {
            self.trust_dialog = false;
            self.trust_details = false;
        }
    }
    pub fn activity(&mut self, ctx: &Context) {
        SidePanel::left("activity")
            .resizable(false)
            .exact_width(47.)
            .frame(Frame::NONE.fill(colors().activity_bg))
            .show(ctx, |ui| {
                let bounds = ui.max_rect();
                let x = bounds.left() + 26.;
                for (n, (side, glyph, label)) in [
                    (Side::Explorer, i::FILES, "Explorer  Ctrl+Shift+E"),
                    (Side::Search, i::SEARCH, "Search  Ctrl+Shift+F"),
                    (Side::Git, i::SOURCE_CONTROL, "Source Control  Ctrl+Shift+G"),
                    (Side::Run, i::DEBUG_ALT, "Run and Debug  Ctrl+Shift+D"),
                    (Side::Extensions, i::EXTENSIONS, "Extensions  Ctrl+Shift+X"),
                    (Side::Testing, testing::BEAKER, "Testing"),
                    (Side::Profile, i::ACCOUNT, "Local Profile"),
                    (Side::Settings, i::SETTINGS_GEAR, "Settings  Ctrl+,"),
                ]
                .into_iter()
                .enumerate()
                {
                    if side==Side::Testing && (!self.testing_available() || bounds.height()<335.){continue;}
                    let y = match side {
                        Side::Profile => bounds.bottom() - 66.,
                        Side::Settings => bounds.bottom() - 22.,
                        _ => bounds.top() + 23. + 44. * n as f32,
                    };
                    let active = self.sidebar && self.side == side;
                    let r = Rect::from_center_size(pos2(x, y), vec2(32., 32.));
                    let resp = ui.interact(r,ui.id().with(("activity",n)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    resp.widget_info(||WidgetInfo::labeled(WidgetType::Button, true,label));
                    let (hover,press)=button_motion(ui,&resp);
                    let focus = if self.prefs.motion {ctx.animate_bool_with_time(resp.id.with("focus"),active,0.12)}else{u8::from(active) as f32};
                    let p = ui.painter();
                    let palette=colors();
                    if focus>0. || hover>0. {
                        let fill=palette.activity_bg.lerp_to_gamma(palette.activity_hover,hover).lerp_to_gamma(palette.activity_active,focus);
                        p.rect_filled(r.shrink(press),4,fill);
                    }
                    p.text(
                        r.center()+vec2(0.,press*0.7),
                        Align2::CENTER_CENTER,
                        glyph,
                        FontId::proportional(24.),
                        palette.activity_dim.lerp_to_gamma(palette.activity_fg,focus.max(hover)),
                    );
                    if side == Side::Git && self.trusted && self.project.git_count() > 0 {
                        let at = r.center() + vec2(9., 9.);
                        p.circle_filled(at, 8., colors().blue);
                        p.text(
                            at,
                            Align2::CENTER_CENTER,
                            self.project.git_count().min(99).to_string(),
                            FontId::proportional(11.),
                            Color32::WHITE,
                        );
                    }
                    if resp.on_hover_text(label).clicked() {
                        clear_focus(ctx);
                        if active {
                            self.sidebar = false
                        } else {
                            if side == Side::Extensions {
                                self.extensions.focus = true;
                            }
                            self.side(side);
                        }
                    }
                }
                let testing = self.testing_available() && bounds.height() >= 335.;
                self.extension_activities(ui, bounds, x, testing);
            });
    }
    pub fn statusbar(&mut self, ctx: &Context) {
        let (status_bg,status_fg)=if self.debug.active(){
            (Color32::from_rgb(157,65,21),Color32::WHITE)
        }else{(colors().status_bg,colors().status_fg)};
        TopBottomPanel::bottom("status")
            .show_separator_line(false)
            .exact_height(32.)
            .frame(Frame::NONE.fill(status_bg))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let y = r.center().y;
                let mut action = None;
                if tool(
                    ui,
                    pos2(26., y),
                    i::REMOTE,
                    "Open Recent Project  Ctrl+R",
                    status_fg,
                ) {
                    action = Some(Recent)
                }
                let mut x = 40.;
                if !self.trusted {
                    let badge = Rect::from_min_size(pos2(x, y - 12.), vec2(122., 24.));
                    ui.painter().rect_filled(badge, 4, colors().focus);
                    ui.painter().text(
                        badge.left_center() + vec2(15., 0.),
                        Align2::CENTER_CENTER,
                        i::SHIELD,
                        FontId::proportional(14.),
                        Color32::WHITE,
                    );
                    ui.painter().text(
                        badge.left_center() + vec2(28., 0.),
                        Align2::LEFT_CENTER,
                        "Restricted Mode",
                        FontId::proportional(12.),
                        Color32::WHITE,
                    );
                    if ui
                        .interact(badge, Id::new("trust-badge"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        action = Some(Trust)
                    }
                    x = badge.right() + 3.;
                }
                let mut left = |text: &str, tip: &str, a: Action| {
                    let resp = text_button(ui, pos2(x, y), text, tip, status_fg);
                    x = resp.rect.right();
                    if resp.clicked() {
                        action = Some(a);
                    }
                };
                if self.trusted && let Some(repo) = self.doc().path.as_deref()
                    .and_then(|path|self.project.repository_for(path)).or_else(||self.project.repositories().next()) {
                    let unstaged=if repo.changes.last().is_some_and(|c|!c.staged) {"*"}else{""};
                    let staged=if repo.changes.first().is_some_and(|c|c.staged) {"+"}else{""};
                    left(
                        &format!("{}  {}{unstaged}{staged}", i::GIT_BRANCH,repo.branch),
                        "Git: Checkout to…",
                        GitCheckout,
                    );
                }
                let mut counts = [0usize; 2];
                for diagnostic in self
                    .language
                    .diags
                    .values()
                    .chain(self.extensions.diags.values())
                    .flatten()
                {
                    match diagnostic.severity {
                        1 => counts[0] += 1,
                        2 => counts[1] += 1,
                        _ => {}
                    }
                }
                left(
                    &format!("{} {} {} {}", i::ERROR, counts[0], i::WARNING, counts[1]),
                    "Problems  Ctrl+Shift+M",
                    Problems,
                );
                if self.prefs.vim {
                    left(self.vim.label(), "Toggle Vim Mode", Vim);
                }
                if tool(
                    ui,
                    r.right_center() - vec2(26., 0.),
                    i::BELL,
                    "Notifications",
                    status_fg,
                ) {
                    self.notifications = !self.notifications;
                }
                let mut right = r.right() - 40.;
                let mut add = |text: &str, label: &str, a: Action| {
                    let width=status_text(ui,text,status_fg).size().x+if matches!(a,ChangeEol|Line){17.}else{16.};
                    if right - width < x + 10. {
                        return;
                    }
                    right -= width;
                    if text_button(ui, pos2(right, y), text, label, status_fg).clicked() {
                        action = Some(a);
                    }
                };
                if self.welcome {
                    add(&format!("{}  Local",i::ACCOUNT),"Local Profile",ProfileView);
                }
                if self.prefs.frame_meter {
                    let rate = self
                        .clock
                        .recent
                        .map_or_else(|| "Idle".to_owned(), |r| format!("{r} FPS"));
                    add(
                        &rate,
                        "Recent redraws per second during motion. Click to hide.",
                        FrameMeter,
                    );
                }
                if self.active_preview() {
                    if let Some((zoom,dimensions,size))=self.preview_status(){
                        add(&size,"Open Hex Editor",BinaryHex);
                        add(&dimensions,"Actual Size",ImageActual);
                        add(&zoom,"Toggle Whole Image and Actual Size",if zoom=="Whole Image"{ImageActual}else{ImageFit});
                    }
                } else if let Some((offset,selection,mode))=self.binary_status(){
                    add(mode,"Switch byte format",if mode=="Hex"{BinaryBits}else{BinaryHex});
                    add(&selection,"Save Selection As…",BinarySave);
                    add(&offset,"Go to Offset  Ctrl+G",BinaryGoto);
                } else if let Some((cell,total,editing))=self.notebook_status() {
                    add(&format!("Cell {cell} of {total}"),"Focus Notebook Cell",if total>0 { NotebookEdit } else { NotebookCode });
                    if editing {
                        add(&format!("Spaces: {}",self.doc().b.tab_size),"Select Indentation",ChangeIndent);
                    }
                } else if self.extensions.selected.is_none()
                    && !self.welcome
                    && self.multiple.is_none()
                    && self.review.is_none()
                {
                    let d = self.doc();
                    let b = &d.b;
                    let c = b.primary();
                    let (line, col) = b.row_col(c.head);
                    let cursors = if b.cursors.len() > 1 {
                        format!("{} selections", b.cursors.len())
                    } else if c.is_empty() {
                        format!("Ln {}, Col {}", line + 1, col + 1)
                    } else {
                        format!(
                            "Ln {}, Col {} ({} selected)",
                            line + 1,
                            col + 1,
                            c.end() - c.start()
                        )
                    };
                    add(
                        &format!("{}  {}", i::BRACKET, d.language()),
                        "Select Language Mode  Ctrl+K M",
                        ChangeLanguage,
                    );
                    add(if b.crlf { "CRLF" } else { "LF" }, "Select End of Line Sequence", ChangeEol);
                    add(
                        d.encoding.label(b.bom),
                        "Select File Encoding",
                        ChangeEncoding,
                    );
                    add(
                        &format!(
                            "{}: {}",
                            if b.spaces { "Spaces" } else { "Tab Size" },
                            b.tab_size
                        ),
                        "Select Indentation",
                        ChangeIndent,
                    );
                    add(&cursors, "Go to Line  Ctrl+G", Line);
                }
                if self.trusted && right - x > 24. {
                    let free = self.extensions.paint_status(
                        ui, Rect::from_min_max(pos2(x, r.top()), pos2(right, r.bottom())),
                        status_fg, self.prefs.motion,
                    );
                    x = free.left();
                    right = free.right();
                }
                if right - x > 60. {
                    let note = if let Some((msg, _)) = &self.status {
                        Some(msg.as_str())
                    } else if self.project.indexing {
                        Some("Indexing…")
                    } else {
                        None
                    };
                    if let Some(note) = note {
                        let bound =
                            Rect::from_min_max(pos2(x + 5., r.top()), pos2(right - 5., r.bottom()));
                        ui.painter_at(bound).text(
                            bound.left_center(),
                            Align2::LEFT_CENTER,
                            note,
                            FontId::proportional(12.),
                            status_fg,
                        );
                    }
                }
                if let Some(a) = action {
                    self.action(ctx, a);
                }
            });
    }
    pub fn right_panel(&mut self, ctx: &Context) {
        SidePanel::right("secondary")
            .default_width(340.)
            .width_range(248.0..=(ctx.content_rect().width()*0.50).max(248.))
            .frame(Frame::NONE.fill(colors().panel).stroke(Stroke::new(1f32,colors().rule)).inner_margin(9).corner_radius(6))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.agents.chat,RichText::new("Chat").font(semibold(12.))).clicked(){
                        self.open_chat(false);
                    }
                    if ui.selectable_label(!self.agents.chat,RichText::new("Outline").font(semibold(12.))).clicked(){
                        self.agents.chat=false;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if btn(ui, i::CLOSE, "Close Secondary Side Bar") {
                            self.right_bar = false;
                        }
                    });
                });
                ui.separator();
                if self.agents.chat{
                    self.chat_panel(ui);
                }else if self.welcome {
                    ui.label("Open a file to see its symbols.");
                } else {
                    self.outline_panel(ui);
                }
            });
    }
}

// Keep explicit trust decisions separate from preferences. A second window
// saving its stale preferences on exit must never restore revoked trust.
fn trust_path() -> std::io::Result<PathBuf> {
    crate::Settings::path()
        .map(|p| p.with_file_name("trusted-folders.json"))
        .ok_or_else(|| std::io::Error::other("Local configuration folder unavailable"))
}
pub fn is_trusted(root: &Path) -> bool {
    if cfg!(test) {
        return false;
    }
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    trust_path()
        .and_then(fs::read)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<PathBuf>>(&b).ok())
        .is_some_and(|roots| roots.contains(&root))
}
fn remember(folders: &[project::Folder], trust: bool) -> std::io::Result<()> {
    let roots=folders.iter().map(|f|f.path.canonicalize()).collect::<std::io::Result<Vec<_>>>()?;
    update_trusted_roots(&trust_path()?, roots, trust)
}
#[cfg(test)]
fn update_trust(path:&Path,root:&Path,trust:bool)->std::io::Result<()>{
    update_trusted_roots(path,vec![root.canonicalize()?],trust)
}
fn update_trusted_roots(path: &Path, roots:Vec<PathBuf>, trust: bool) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing config directory"))?;
    fs::create_dir_all(dir)?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    guard.lock()?;
    let mut list = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Vec<PathBuf>>(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e),
    };
    list.retain(|p| !roots.contains(p));
    if trust {
        list.extend(roots);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(tmp.as_file_mut(), &list)?;
    tmp.as_file_mut().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn trust_store_preserves_other_folders_and_revocations() {
        let folder = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let file = folder.path().join("trust.json");
        super::update_trust(&file, folder.path(), true).unwrap();
        super::update_trust(&file, other.path(), true).unwrap();
        super::update_trust(&file, folder.path(), false).unwrap();
        let saved: Vec<std::path::PathBuf> =
            serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(saved, vec![other.path().canonicalize().unwrap()]);
    }
}
