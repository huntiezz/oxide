#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Oxide, a native partial port of Code - OSS. See PORT.md for the source map.
mod acp;
mod agent_install;
mod agent_ui;
mod art;
mod annotations;
mod inline;
mod breadcrumbs;
mod outline;
mod groups;
mod buffer;
#[cfg(feature = "visual-tests")]
mod capture;
mod cli;
#[cfg(windows)]
mod native_text;
mod quick_open;
mod commands;
mod decorations;
mod debug;
mod diagnostic_nav;
mod diff;
mod document;
mod document_highlights;
mod file_watch;
mod editor;
mod extension_keys;
mod extension_ui;
mod extensions;
mod icons;
mod import;
mod languages;
mod intelligence;
mod language_ui;
mod parameter_hints;
#[cfg(test)]
mod intelligence_tests;
mod keymap;
mod key_capture;
mod keystrokes;
mod lsp;
mod luau;
mod marketplace;
mod material;
mod mcp;
mod mouse_tools;
mod multi;
mod notes;
mod pacing;
mod packages;
mod panel;
mod ports;
mod panels;
mod project;
mod provider;
mod registry;
mod registry_ui;
mod mcp_ui;
mod search;
mod semantic;
mod scm;
mod shell;
mod snippet;
mod status_menu;
mod style;
mod stylua;
mod syntax;
mod tasks;
mod terminal;
mod testing;
mod notebook;
mod child_tree;
mod binary;
mod preview;
mod theme;
mod typescript;
#[cfg(test)]
mod ui_tests;
mod vim;
mod welcome;
mod widgets;
mod widgets_find;
mod workbench;
mod workbench_install;
mod workspace_actions;

use crate::style::palette as colors;
use commands::{Action, PaletteState};
use document::{Doc, name};
use eframe::egui::{self, *};
use project::Project;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use style::*;

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    open_editors: bool,
    color_theme: String,
    auto_detect_color_scheme: bool,
    preferred_light_theme: String,
    preferred_dark_theme: String,
    auto_tools: bool,
    show_notes: bool,
    last_version: String,

    size: f32,
    show_welcome: bool,
    motion: bool,
    fps: u16,
    vsync: bool,
    frame_meter: bool,
    centered: bool,
    split_ratio: f32,
    relative: bool,
    keystrokes: bool,
    inline_diagnostics: bool,
    sticky_scroll: bool,
    occurrences_highlight: bool,
    occurrences_multi_file: bool,
    annotations: annotations::Settings,
    occurrences_delay: u16,
    selection_highlight: bool,
    minimap: bool,
    numbers: bool,
    vim: bool,
    suggest: bool,
    keymap: keymap::Keymap,
    languages:languages::Modes,
    recent: Vec<PathBuf>,
    snippets: HashMap<String, Vec<(String, String, String)>>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            open_editors: false,
            color_theme: theme::DEFAULT.into(),
            auto_detect_color_scheme: false,
            preferred_light_theme: "Light 2026".into(),
            preferred_dark_theme: theme::DEFAULT.into(),
            auto_tools: true,
            show_notes: true,
            last_version: String::new(),

            size: 14.,
            show_welcome: true,
            motion: true,
            fps: pacing::DEFAULT_HZ,
            vsync: false,
            frame_meter: false,
            centered: false,
            split_ratio: 0.5,
            relative: false,
            keystrokes: false,
            inline_diagnostics: true,
            sticky_scroll: true,
            occurrences_highlight: true,
            occurrences_multi_file: false,
            annotations: Default::default(),
            occurrences_delay: 0,
            selection_highlight: true,
            minimap: true,
            numbers: true,
            vim: false,
            suggest: true,
            keymap: Default::default(),
            languages:Default::default(),
            recent: Vec::new(),
            snippets: HashMap::new(),
        }
    }
}
impl Settings {
    fn path() -> Option<PathBuf> {
        cli::profile().config().map(|d| d.join("settings.json"))
    }
    fn load() -> Self {
        let mut s: Self = Self::path()
            .and_then(|p| fs::read(p).ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        s.size = s.size.clamp(10., 32.);
        s.split_ratio = s.split_ratio.clamp(0.1, 0.9);
        if s.fps != 0 {
            s.fps = s.fps.clamp(30, 1000);
        }
        s
    }
    fn save(&self) {
        if let Some(p) = Self::path()
            && let Some(parent) = p.parent()
            && fs::create_dir_all(parent).is_ok()
            && let Ok(json) = serde_json::to_string_pretty(self)
        {
            let _ = fs::write(p, json);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Explorer,
    Search,
    Git,
    Outline,
    Run,
    Tools,
    Extensions,
    ExtensionViews,
    Testing,
    Profile,
    Settings,
}
#[derive(Default)]
struct Query {
    text: String,
    case: bool,
    word: bool,
    regex: bool,
    focus: bool,
}
#[derive(Default)]
struct Find {
    q: Query,
    visible: bool,
    replace: bool,
    value: String,
    results: Vec<std::ops::Range<usize>>,
    scope: Option<(usize,u64,std::ops::Range<usize>)>,
    candidate: Option<(usize,u64,std::ops::Range<usize>)>,
    preserve_case:bool,
    source: Option<(usize, u64)>,
}
#[derive(Default)]
struct Suggest {
    details:bool,
    resolution: Option<(u64, Instant)>,
    items: Vec<lsp::Completion>,
    is_snippet: bool,
    selected: usize,
    origin: Option<(usize, u64, usize)>,
}
#[derive(Default)]
struct Language {
    annotation_focus: annotations::Focus,
    inline: inline::Session,
    mouse: mouse_tools::MouseTools,
    auto: intelligence::Auto,
    client: Option<intelligence::Client>,
    pending: Option<(usize, u64, usize, f64)>,
    requested: Option<(usize, u64, usize)>,
    waiting: Option<Instant>,
    ext: String,
    status: String,
    diags: HashMap<PathBuf, Vec<lsp::Diagnostic>>,
    synced: HashMap<PathBuf, u64>,
    path: String,
    args: String,
    format_request: Option<(PathBuf, u64)>,
    hover: Option<(usize, u64, usize, String)>,
    hints:parameter_hints::Session,
    semantic:Option<semantic::Flight>,
    signature:Option<lsp::SignatureHelp>,
    verbosity:Option<lsp::Verbosity>,
}
struct Bench {
    file: PathBuf,
    start: Instant,
    prev: Option<Instant>,
    samples: Vec<f64>,
    keys: usize,
    first: Option<f64>,
}
impl Bench {
    // Opt-in local measurement. Only writes the file explicitly supplied on the command line.
    fn tick(&mut self, ctx: &Context) -> bool {
        let now = Instant::now();
        let elapsed = self.start.elapsed().as_secs_f64();
        self.first.get_or_insert(elapsed * 1000.);
        if elapsed > 1.0 {
            if let Some(prev) = self.prev {
                self.samples
                    .push(now.duration_since(prev).as_secs_f64() * 1000.)
            }
            self.prev = Some(now);
        }
        if elapsed > 6.0 && self.samples.len() > 10 {
            let samples = &mut self.samples;
            let fps = 1000. * samples.len() as f64 / samples.iter().sum::<f64>();
            samples.sort_by(f64::total_cmp);
            let report = serde_json::json!({"frames":samples.len(),"first_update_ms":self.first,"mean_updates_per_sec":fps,
                "median_interval_ms":samples[samples.len()/2],"p95_interval_ms":samples[samples.len()*95/100],
                "input_events":self.keys,"width":ctx.content_rect().width(),"height":ctx.content_rect().height()});
            if let Ok(mut f) = fs::File::create_new(&self.file) {
                let _ = serde_json::to_writer_pretty(&mut f, &report);
            }
            return true;
        }
        if elapsed <= 1.1 {
            ctx.request_repaint()
        } else {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        false
    }
}

struct App {
    visual_test: bool,
    themes: theme::Manager,
    provider: provider::State,
    agents: agent_ui::Hub,
    workbench: workbench_install::Setup,
    chord_until: Option<f64>,
    recorder: Option<key_capture::Recorder>,
    has_folder: bool,
    trusted: bool,
    banner: bool,
    trust_dialog: bool,
    trust_details: bool,
    notes: bool,
    right_bar: bool,
    menu: Option<usize>,
    menu_origin: Pos2,
    menu_row: usize,
    clock: pacing::FrameClock,
    diagnostic_nav: diagnostic_nav::State,
    keystrokes: keystrokes::State,
    prefs: Settings,
    project: Project,
    files:file_watch::Watch,
    docs: Vec<Doc>,
    active: usize,
    second: Option<usize>,
    focus_right: bool,
    groups_below: bool,
    multiple: Option<multi::Multi>,
    expanded: HashSet<PathBuf>,
    side: Side,
    sidebar: bool,
    zen: bool,
    terminal: terminal::TerminalPanel,
    terminal_open: bool,
    panel:panel::State,
    debug:debug::State,
    testing:testing::State,
    notebooks:notebook::State,
    vim: vim::Vim,
    palette: Option<PaletteState>,
    find: Find,
    search: Query,
    search_view: search::SearchView,
    suggest: Suggest,
    snippet: Option<snippet::Session>,
    extensions: extensions::Manager,
    stylua: stylua::State,
    language: Language,
    ts_partial: Option<bool>,
    status: Option<(String, Instant)>,
    outline: Vec<outline::Symbol>,
    outline_source: Option<(usize, u64, bool)>,
    untitled: usize,
    focus_tab: bool,
    closing: bool,
    bench: Option<Bench>,
    task: String,
    task_root: Option<PathBuf>,
    tasks: Vec<tasks::Task>,
    review: Option<diff::Diff>,
    welcome: bool,
    page_open: bool,
    notices: Vec<String>,
    notifications: bool,
    help: bool,
    history: Vec<(PathBuf, usize, usize)>,
    scm: scm::State,
    git_view: Option<(PathBuf, Option<usize>)>,
    forward: Vec<(PathBuf, usize, usize)>,
}
impl App {
    #[cfg(test)]
    fn new(ctx: &Context, root: PathBuf, files: Vec<PathBuf>, bench: Option<Bench>) -> Self {
        Self::from_path(ctx, root, files, bench, true)
    }
    #[cfg(test)]
    fn from_path(
        ctx: &Context,
        root: PathBuf,
        files: Vec<PathBuf>,
        bench: Option<Bench>,
        has_folder: bool,
    ) -> Self {
        Self::configured(ctx, root, files, bench, has_folder, Settings::default())
    }
    fn configured(
        ctx: &Context,
        root: PathBuf,
        files: Vec<PathBuf>,
        bench: Option<Bench>,
        has_folder: bool,
        mut prefs: Settings,
    ) -> Self {
        chrome(ctx);
        if has_folder && !cli::profile().skip_recent && bench.is_none() {
            prefs.recent.retain(|p| p != &root);
            prefs.recent.insert(0, root.clone());
            prefs.recent.truncate(12);
        }
        let mut opening_error=None;
        let workspace=if has_folder && workspace_actions::is_workspace_file(&root) && !root.is_dir() {
            match project::Workspace::open(&root) {
                Ok(w)=>w,
                Err(err)=>{
                    opening_error=Some(err);
                    project::Workspace::single(root.parent().unwrap_or(&root).to_owned(),false)
                }
            }
        }else{ project::Workspace::single(root,has_folder) };
        let has_folder=!workspace.folders.is_empty();
        let trusted = workspace_actions::trusted(&workspace);
        let notes = files.is_empty()
            && bench.is_none()
            && prefs.show_notes
            && prefs.last_version != env!("CARGO_PKG_VERSION");
        if notes {
            prefs.last_version = env!("CARGO_PKG_VERSION").into();
        }
        let welcome = notes || (files.is_empty() && bench.is_none() && prefs.show_welcome);
        let mut app = Self {
            visual_test: false,
            files: Default::default(),
            themes: Default::default(),
            provider: Default::default(),
            agents: Default::default(),
            workbench: Default::default(),
            chord_until: None,
            recorder:None,
            has_folder,
            trusted,
            banner: !trusted,
            trust_dialog: false,
            trust_details: false,
            right_bar: false,
            notes,
            menu: None,
            menu_origin: Pos2::ZERO,
            menu_row: 0,
            welcome,
            page_open: welcome,
            clock: Default::default(),
            diagnostic_nav: Default::default(),
            keystrokes: Default::default(),
            prefs,
            project: if workspace.file.is_some(){Project::from_workspace(workspace,trusted)}
                else{Project::open(workspace.primary().to_owned(),has_folder,trusted)},
            docs: vec![Doc::untitled(1)],
            active: 0,
            second: None,
            focus_right: false,
            groups_below: false,
            multiple: None,
            expanded: Default::default(),
            side: Side::Explorer,
            sidebar: true,
            zen: false,
            terminal: Default::default(),
            terminal_open: false,
            panel:Default::default(),
            debug:Default::default(),
            testing:Default::default(),
            notebooks:Default::default(),
            vim: Default::default(),
            palette: None,
            find: Default::default(),
            search: Default::default(),
            search_view: Default::default(),
            suggest: Default::default(),
            snippet: None,
            extensions: Default::default(),
            stylua: Default::default(),
            language: Default::default(),
            ts_partial: None,
            status: None,
            outline: vec![],
            outline_source: None,
            untitled: 1,
            focus_tab: true,
            closing: false,
            bench,
            task: String::new(),
            task_root: None,
            tasks: vec![],
            review: None,
            notices: vec![],
            notifications: false,
            help: false,
            history: vec![],
            scm: scm::State::default(),
            git_view: None,
            forward: vec![],
        };
        if let Some(err)=opening_error{app.notice(err);}
        if app.project.folders().len()>1 {app.expanded.extend(app.project.folders().iter().map(|f| f.path.clone()));}
        for file in files {
            app.open(file);
        }
        app
    }
    fn current(&self) -> usize {
        self.second
            .filter(|_| self.focus_right)
            .unwrap_or(self.active)
    }
    fn doc(&self) -> &Doc {
        &self.docs[self.current()]
    }
    fn doc_mut(&mut self) -> &mut Doc {
        let n = self.current();
        &mut self.docs[n]
    }
    fn notice(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if self.notices.last() != Some(&msg) {
            if self.notices.len() >= 25 {
                self.notices.remove(0);
            }
            self.notices.push(msg.clone());
        }
        self.status = Some((msg, Instant::now()));
    }
    // Search excerpts open temporary documents without creating tabs. Release
    // clean snapshots when leaving a search, keeping edited files as normal tabs.
    fn release_excerpts(&mut self) {
        if self.multiple.is_some() || self.docs.iter().all(|d| d.listed) {
            return;
        }
        let mut i = 0;
        let mut removed = 0;
        self.docs.retain_mut(|d| {
            let index = i;
            i += 1;
            d.listed |= d.dirty() || index == self.active || Some(index) == self.second;
            if d.listed {
                if index == self.active {
                    self.active -= removed;
                }
                if Some(index) == self.second {
                    self.second = Some(index - removed)
                }
            } else {
                removed += 1;
            }
            d.listed
        });
        if removed > 0 {
            self.outline_source = None;
            self.find.source = None;
            self.suggest = Default::default();
            self.language.pending = None;
            self.language.dismiss_hints();
            self.language.hover = None;
        }
    }
    fn update_outline(&mut self) {
        let doc = self.doc();
        let symbols = doc.navigation.current_symbols(doc.b.revision);
        let key = (self.current(), doc.b.revision, symbols.is_some());
        if self.outline_source != Some(key) {
            self.outline = match symbols {
                Some(items) => outline::from_provider(items),
                None => outline::local(doc),
            };
            self.outline_source = Some(key);
        }
    }
    fn open(&mut self, path: PathBuf) {
        if path.is_dir() || workspace_actions::is_workspace_file(&path) {
            self.open_folder(path);
            return;
        }
        let n = if let Some(ix) = self
            .docs
            .iter()
            .position(|d| d.path.as_ref() == Some(&path))
        {
            ix
        } else {
            match Doc::open(&path) {
                Ok(doc) => self.add(doc),
                Err(e) => {
                    self.notice(format!("{} · {e}", name(&path)));
                    return;
                }
            }
        };
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|p| *p != self.project.root)
        {
            self.expanded.insert(parent.to_owned());
        }
        self.activate(n);
    }
    fn add(&mut self, mut doc: Doc) -> usize {
        if doc.path.is_some() && doc.language_id.is_none(){
            self.prefs.languages.configure(&mut doc,"");
        }
        doc.group.right=self.focus_right;
        if self.second.is_none() && self.docs.len() == 1
            && self.docs[0].path.is_none()
            && self.docs[0].uri.as_deref().is_none_or(|uri| uri.starts_with("untitled:"))
            && self.docs[0].b.is_empty()
            && !self.docs[0].dirty()
            && self.multiple.is_none()
        {
            self.docs[0] = doc;
            self.outline_source = None;
            self.find.source = None;
            0
        } else {
            self.docs.push(doc);
            self.docs.len() - 1
        }
    }
    fn remember(&mut self) {
        let doc = self.doc();
        if let Some(path) = &doc.path {
            let (r, c) = doc.b.row_col(doc.b.primary().head);
            let item = (path.clone(), r, c);
            if self.history.last() != Some(&item) {
                self.history.push(item);
                self.forward.clear();
            }
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }
    }
    fn activate(&mut self, n: usize) {
        self.extensions.selected = None;
        self.welcome = false;
        self.review = None;
        if self.second.is_some() && !self.docs[n].listed && !self.docs[n].dirty() {
            self.docs[n].group.right=self.focus_right;
        }
        self.docs[n].listed = true;
        self.language.pending = None;
        self.suggest = Default::default();
        self.snippet = None;
        if self.current() != n {
            self.language.dismiss_hints();
            self.language.semantic=None;
            self.remember();
            self.vim.reset()
        }
        self.multiple = None;
        if self.second.is_some() {
            self.docs[n].attach_group(self.focus_right);
        }
        if self.focus_right {
            self.second=Some(n);
        } else {
            self.active=n;
        }
        let current = self.current();
        for (i, d) in self.docs.iter_mut().enumerate() {
            if i != self.active && Some(i) != self.second {
                d.syntax.suspend()
            }
        }
        self.docs[current].view.reveal = true;
        self.focus_tab = true;
        self.suggest = Default::default();
    }
    fn history(&mut self, back: bool) {
        let item = if back {
            self.history.pop()
        } else {
            self.forward.pop()
        };
        if let Some((path, row, col)) = item {
            let d = self.doc();
            if let Some(here) = &d.path {
                let (r, c) = d.b.row_col(d.b.primary().head);
                let from = (here.clone(), r, c);
                if back {
                    self.forward.push(from)
                } else {
                    self.history.push(from)
                }
            }
            let old = std::mem::take(&mut self.history);
            let forward = std::mem::take(&mut self.forward);
            self.open(path.clone());
            self.history = old;
            self.forward = forward;
            if self.doc().path.as_ref() == Some(&path) {
                self.doc_mut().go(row, col)
            }
        }
    }
    fn open_folder(&mut self, root: PathBuf) {
        if workspace_actions::is_workspace_file(&root) && !root.is_dir() {
            match project::Workspace::open(&root) {
                Err(err)=>self.notice(err),
                Ok(_) if self.has_folder || self.project.workspace.file.is_some()=>self.open_window(&root),
                Ok(w)=>self.install_workspace(w,true),
            }
        }else if !root.is_dir() {
            self.notice("This folder is no longer available.");
        } else if self.has_folder {
            self.open_window(&root)
        } else {
            self.attach_folder(root)
        }
    }
    fn attach_folder(&mut self, root: PathBuf) {
        self.install_workspace(project::Workspace::single(root,true),true);
    }
    fn open_window(&mut self, p: &Path) {
        if let Err(e) =
            std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(p).spawn())
        {
            self.notice(e.to_string())
        }
    }
    fn save_doc(&mut self, ix: usize, as_new: bool) -> bool {
        let doc = &self.docs[ix];
        if doc.b.read_only && !as_new {
            self.notice("Read-only document. Use Save As to create a copy.");
            return false;
        }
        let path = if !as_new && doc.path.is_some() {
            doc.path.clone()
        } else {
            rfd::FileDialog::new()
                .set_directory(
                    doc.path
                        .as_ref()
                        .and_then(|p| p.parent())
                        .unwrap_or(&self.project.root),
                )
                .set_file_name(&doc.title)
                .save_file()
        };
        let Some(p) = path else { return false };
        if self
            .docs
            .iter()
            .enumerate()
            .any(|(i, d)| i != ix && d.path.as_ref() == Some(&p))
        {
            self.notice("This file is open in another tab.");
            return false;
        }
        let old = self.docs[ix].path.clone();
        match self.docs[ix].write(&p, as_new) {
            Ok(()) => {
                if old.as_ref() != Some(&p) {
                    self.prefs.languages.configure(&mut self.docs[ix],"");
                    if let Some(old) = old
                        && let Some(lsp) = &mut self.language.client
                    {
                        lsp.close(&old);
                        self.language.synced.remove(&old);
                    }
                    self.project.refresh()
                } else {
                    self.project.refresh_git()
                }
                self.sync_extensions();
                if self.notebook_enabled(ix) { self.notebook_saved(ix); } else { self.extensions.saved(&p); }
                self.testing.saved(&p);
                self.notice(format!("Saved {}", name(&p)));
                true
            }
            Err(e) => {
                self.notice(format!("Save failed · {e}"));
                false
            }
        }
    }
    fn can_close(&mut self, n: usize) -> bool {
        if !self.docs[n].dirty() {
            return true;
        }
        let response = rfd::MessageDialog::new()
            .set_title("Oxide")
            .set_description(format!(
                "Save changes to {} before closing?",
                self.docs[n].title
            ))
            .set_buttons(rfd::MessageButtons::YesNoCancel)
            .set_level(rfd::MessageLevel::Warning)
            .show();
        match response {
            rfd::MessageDialogResult::Yes => self.save_doc(n, false),
            rfd::MessageDialogResult::No => true,
            _ => false,
        }
    }
    fn close(&mut self, n: usize) {
        if self.second.is_some() {
            self.close_split_view(n);
            return;
        }
        if !self.can_close(n) {
            return;
        }
        self.multiple = None;
        self.welcome = false;
        self.review = None;
        self.second = None;
        self.focus_right = false;
        self.vim.reset();
        self.snippet = None;
        let old = self.docs.remove(n);
        if let Some(path) = old.path
            && let Some(client) = &mut self.language.client
        {
            client.close(&path);
            self.language.synced.remove(&path);
            self.language.diags.remove(&path);
        }
        if !self.docs.iter().any(|d| d.listed || d.dirty()) {
            self.untitled += 1;
            self.docs
                .push(Doc::untitled(self.untitled));
        }
        if n < self.active {
            self.active -= 1
        }
        self.active = self.active.min(self.docs.len() - 1);
        if !self.docs[self.active].listed {
            self.active = self
                .docs
                .iter()
                .rposition(|d| d.listed || d.dirty())
                .unwrap_or_default();
            self.docs[self.active].listed = true;
        }
        self.focus_tab = true;
        self.outline_source = None;
        self.find.source = None;
        self.suggest = Default::default();
    }
    fn quit(&mut self, ctx: &Context) {
        if (0..self.docs.len()).all(|n| self.can_close(n)) {
            self.prefs.save();
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _: &Context, input: &mut RawInput) {
        self.clock.pace(
            self.prefs.fps,
            !input.events.is_empty(),
            self.prefs.frame_meter,
            &mut input.time,
        );
        let Some(bench) = self.bench.as_mut() else {
            return;
        };
        // Feed the real keyboard path, including suggestions, highlighting and paint.
        // An unattended benchmark must also exercise focused-caret animation.
        input.events.clear();
        input.focused = true;
        let elapsed = bench.start.elapsed().as_secs_f64() - 1.;
        let text = b"fn main() { print(123) }\n";
        if elapsed >= 0. && bench.keys < 1 + (elapsed * 14.) as usize {
            let ch = text[bench.keys % text.len()] as char;
            if ch == '\n' {
                input.events.push(Event::Key {
                    key: Key::Enter,
                    physical_key: Some(Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
                input.events.push(Event::Key {
                    key: Key::Enter,
                    physical_key: Some(Key::Enter),
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            } else {
                input.events.push(Event::Text(ch.to_string()));
            }
            bench.keys += 1;
        }
    }
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
    }
}
impl App {
    fn render(&mut self, ctx: &Context) {
        if self.closing {
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.bench.is_some() {
                return;
            }
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.quit(ctx);
            return;
        }
        if ctx.current_pass_index() == 0
            && let Some(bench) = &mut self.bench
            && bench.tick(ctx)
        {
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.project.poll();
        self.scm_tick(ctx);
        if !self.visual_test && self.bench.is_none() && ctx.current_pass_index() == 0 {
            self.poll_external_files(ctx);
            self.extension_tick(ctx);
            self.poll_stylua();
        }
        self.sync_theme(ctx);
        style::set_motion(self.prefs.motion);
        if ctx.current_pass_index()==0 { self.agent_tick(ctx); }
        if let Some(e) = self.project.error.take() {
            self.notice(e);
        }
        if self.project.indexing
            || self.project.git_busy
            || self.project.history_busy
            || self.project.searching
        {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
        if let Some((_, t)) = &self.status {
            if t.elapsed() > Duration::from_secs(8) {
                self.status = None
            } else {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            if let Some(path) = f.path {
                self.open(path)
            }
        }
        self.release_excerpts();
        if !self.visual_test && self.bench.is_none() {
            self.autostart(ctx);
        }
        self.poll_language();
        self.poll_debug(ctx);
        self.poll_testing(ctx);
        self.poll_notebooks(ctx);
        if ctx.current_pass_index() == 0 && !self.extension_views_keyboard(ctx) {
            self.keyboard(ctx);
        }
        self.sync_extensions();
        if !self.active_notebook() && !self.active_binary() && !self.active_preview() {
            self.autocomplete(ctx);
            self.update_inline(ctx);
            self.sync_language(ctx, false);
        }
        if !self.zen {
            self.titlebar(ctx);
            self.trust_banner(ctx);
            self.statusbar(ctx);
            self.activity(ctx);
            if self.sidebar {
                self.side_panel(ctx);
            }
        }
        if self.right_bar && !self.zen {
            self.right_panel(ctx);
        }
        if self.terminal_open {
            self.terminal_panel(ctx)
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(colors().panel).inner_margin(if self.zen {
                Margin::ZERO
            } else {
                Margin {
                    left: 1,
                    right: 5,
                    top: 0,
                    bottom: 1,
                }
            }))
            .show(ctx, |ui| {
                let frame = ui.max_rect();
                ui.painter().rect(
                    frame.expand(1.),
                    6,
                    colors().bg,
                    Stroke::new(1f32, colors().surface_edge),
                    StrokeKind::Inside,
                );
                ui.set_clip_rect(frame);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                if self.terminal_open && self.panel.maximized{return;}
                if self.second.is_some() && self.multiple.is_none() && self.review.is_none()
                    && !self.welcome && self.extensions.selected.is_none(){
                    self.groups_ui(ui);
                    return;
                }
                if !self.zen {
                    self.group_tabs(ui,None);
                }
                if self.extensions.selected.is_some() {
                    self.extension_details(ui);
                    return;
                }
                if self.welcome {
                    if self.notes {
                        notes::show(self, ui)
                    } else {
                        welcome::show(self, ui)
                    }
                    return;
                }
                if let Some(view) = &mut self.review {
                    let close=view.show_sized(ui,self.prefs.size,self.docs[self.active].b.tab_size);
                    if let Some(path)=view.take_file(){
                        self.review=None;
                        self.open(path);
                    } else if close {
                        self.review = None
                    }
                } else if let Some(multi) = &mut self.multiple {
                    if let Some(n) = multi.show(ui, &mut self.docs) {
                        self.activate(n);
                        clear_focus(ctx);
                    }
                } else if self.prefs.centered {
                    let mut rect = ui.available_rect_before_wrap();
                    // Keep about 100 monospace columns plus the gutter and minimap.
                    let width =
                        (self.prefs.size * 60. + 76. + if self.prefs.minimap { 84. } else { 0. })
                            .round();
                    let margin = ((rect.width() - width) / 2.).floor().max(0.);
                    rect = rect.shrink2(vec2(margin, 0.));
                    ui.scope_builder(UiBuilder::new().id_salt("center").max_rect(rect), |ui| {
                        ui.set_clip_rect(rect);
                        self.editor_view(ui, self.active,true);
                    });
                } else {
                    self.editor_view(ui, self.active,true)
                }
            });
        if !self.active_notebook() && !self.active_binary() && !self.active_preview() {
            self.mouse_tools(ctx);
            self.language_popup(ctx);
        }
        self.notebook_dialog(ctx);
        self.utility_windows(ctx);
        self.extension_dialogs(ctx);
        self.workbench_setup(ctx);
        self.agent_dialogs(ctx);
        self.workbench_menu(ctx);
        self.trust_window(ctx);
        self.scm_picker(ctx);
        if self.git_view.is_some() {
            self.git_details(ctx);
        }
        if self.palette.is_some() {
            self.palette_ui(ctx)
        }
        if self.recorder.is_some(){self.recorder_ui(ctx);} else if !self.themes.is_open() {
            self.suggest_ui(ctx)
        }
        self.theme_picker(ctx);
        self.provider_picker(ctx);
        if self.zen {
            self.resize_windows(ctx);
        }
        self.keystroke_overlay(ctx);
    }
}
fn main() -> eframe::Result {
    let start = Instant::now();
    let args = std::env::args_os().skip(1);
    #[cfg(feature = "visual-tests")]
    let mut args=args.peekable();
    #[cfg(feature = "visual-tests")]
    if args.peek().is_some_and(|s| s == "--screenshot-suite") {
        args.next();
        let out: PathBuf = args.next().expect("Output directory required").into();
        return capture::run(out);
    }
    let launch=match cli::start(args) {
        Ok(Some(launch)) => launch,
        Ok(None) => return Ok(()),
        Err(message) => cli::fail(&message),
    };
    let bench=launch.benchmark.map(|file| Bench {
        file,start,prev:None,keys:0,samples:vec![],first:None,
    });
    let mut folders=launch.folders.into_iter();
    let root=folders.next();
    let files=launch.files;
    let go=launch.location;
    let compare=launch.compare;
    let stdin=launch.input;
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let folder_open = root.is_some();
    let root = root
        .or_else(|| files.first()?.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or(base));
    let title = if folder_open {
        format!("{} — Oxide", name(&root))
    } else {
        "Oxide".into()
    };
    let prefs = if bench.is_some() {
        Settings::default()
    } else {
        Settings::load()
    };
    let title=if let Some(profile)=cli::profile().name() {
        format!("{title} [{profile}]")
    }else{title};
    let native = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            // Match the desktop entry so Wayland can identify every window.
            .with_app_id("oxide")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/oxide.png"))
                    .expect("embedded Oxide application icon"),
            )
            .with_inner_size(if bench.is_some() {
                [1440., 920.]
            } else {
                [1200., 798.]
            })
            .with_min_inner_size([780., 480.])
            .with_decorations(false),
        vsync: prefs.vsync,
        // Preserve the workbench's solid color surfaces pixel for pixel.
        dithering: false,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        &title,
        native,
        Box::new(move |cc| {
            let mut app=App::configured(
                &cc.egui_ctx,
                root,
                files,
                bench,
                folder_open,
                prefs,
            );
            if folders.len()>0 {
                let mut workspace=app.project.workspace.clone();
                for extra in folders {
                    if let Err(message)=workspace.add_folder(extra){app.notice(message);}
                }
                app.install_workspace(workspace,false);
            }
            if let Some((line,col))=go {app.doc_mut().go(line,col);}
            if let Some(before)=compare {
                let result=Doc::open(&before).map_err(|e|e.to_string())
                    .and_then(|left|diff::Diff::files(app.doc(),left));
                match result{
                    Ok(view)=>{app.review=Some(view);app.welcome=false;}
                    Err(error)=>app.notice(error),
                }
            }
            if let Some(text)=stdin {
                let mut doc=Doc::untitled(app.untitled);
                doc.b.insert(&text);
                let ix=app.add(doc);
                app.activate(ix);
                app.doc_mut().go(0,0);
            }
            Ok(Box::new(app))
        }),
    )
}
