//! Drive egui's actual input and render path, including keyboard focus.
use super::*;
fn key(key: Key, m: Modifiers) -> Event {
    Event::Key {
        key,
        modifiers: m,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
    }
}
fn cmd(k: Key) -> Event {
    key(
        k,
        Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        },
    )
}
fn text(s: &str) -> Event {
    Event::Text(s.to_string())
}
struct Runner {
    ctx: Context,
    app: App,
    _dir: tempfile::TempDir,
}
impl Runner {
    fn new() -> Self {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let f = root.join("sample.rs");
        fs::write(&f, "").unwrap();
        let mut app = App::new(&ctx, root, vec![f], None);
        app.prefs = Settings::default();
        app.trusted = true;
        app.prefs.auto_tools = false;
        let mut runner = Self {
            ctx,
            app,
            _dir: dir,
        };
        runner.frame(vec![]);
        runner.frame(vec![]);
        runner
    }
    fn frame(&mut self, events: Vec<Event>) {
        let inp = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 780.))),
            events,
            focused: true,
            ..Default::default()
        };
        let out = self.ctx.run(inp, |ctx| self.app.render(ctx));
        assert!(out.shapes.len() > 10);
    }
    fn send(&mut self, event: Event) {
        self.frame(vec![event]);
        self.frame(vec![]);
    }
}
#[test]
fn editor_keeps_focus_and_saves() {
    let mut r = Runner::new();
    r.send(text("fn"));
    r.send(key(Key::Tab, Modifiers::NONE));
    r.send(text("x"));
    assert_eq!(r.app.doc().b.text(), "fn  x");
    r.send(key(Key::ArrowLeft, Modifiers::NONE));
    r.send(text("p"));
    assert_eq!(r.app.doc().b.text(), "fn  px");
    r.send(cmd(Key::S));
    assert!(!r.app.doc().dirty());
    assert_eq!(
        fs::read_to_string(r.app.doc().path.as_ref().unwrap()).unwrap(),
        "fn  px"
    );
    r.send(cmd(Key::Z));
    assert!(r.app.doc().dirty());
}
#[test]
fn palette_find_and_return() {
    let mut r = Runner::new();
    r.send(Event::Paste("three\nthree".into()));
    r.send(cmd(Key::G));
    r.send(text("2:2"));
    r.send(key(Key::Enter, Modifiers::NONE));
    assert!(r.app.palette.is_none());
    assert_eq!(r.app.doc().b.primary().head, 7);
    r.send(cmd(Key::F));
    r.send(text("three"));
    assert_eq!(r.app.find.results.len(), 2);
    assert_eq!(r.app.doc().b.text(), "three\nthree");
    r.send(key(Key::Escape, Modifiers::NONE));
    r.send(text("ok"));
    assert!(r.app.doc().b.text().contains("ok"));
    assert!(!r.app.find.visible);
}
#[test]
fn workbench_navigation() {
    let mut r = Runner::new();
    r.send(text("hello"));
    r.send(cmd(Key::N));
    r.send(text("new"));
    r.send(cmd(Key::Tab));
    r.send(text("!"));
    assert_eq!(r.app.doc().b.text(), "hello!");
    for a in [
        Action::Settings,
        Action::Outline,
        Action::Git,
        Action::Search,
        Action::Problems,
        Action::Explorer,
        Action::Split,
        Action::Zen,
        Action::Zen,
        Action::Split,
    ] {
        r.app.action(&r.ctx, a);
        r.frame(vec![]);
        r.frame(vec![]);
    }
    r.send(cmd(Key::P));
    r.send(text("sample.rs"));
    assert_eq!(r.app.palette.as_ref().unwrap().query, "sample.rs");
    r.send(key(Key::Escape, Modifiers::NONE));
    assert!(r.app.palette.is_none());
}
#[test]
fn multicursor_and_vim() {
    let mut r = Runner::new();
    r.send(text("foo foo"));
    r.send(cmd(Key::D));
    r.send(cmd(Key::D));
    r.send(text("x"));
    assert_eq!(r.app.doc().b.text(), "x x");
    r.app.action(&r.ctx, Action::Vim);
    r.send(text("0"));
    r.send(text("i"));
    r.send(text("z"));
    r.send(key(Key::Escape, Modifiers::NONE));
    assert_eq!(r.app.vim.label(), "NORMAL");
    assert_eq!(r.app.doc().b.text(), "zx x");
}

#[test]
fn snippet_and_tab_stops() {
    let mut r = Runner::new();
    r.send(text("fn"));
    r.app.action(&r.ctx, Action::Snippets);
    r.send(key(Key::Enter, Modifiers::NONE));
    assert_eq!(r.app.doc().b.selected_text(), "name");
    r.send(text("area"));
    r.send(key(Key::Tab, Modifiers::NONE));
    assert_eq!(r.app.doc().b.selected_text(), "args");
    assert!(r.app.doc().b.text().starts_with("fn area("));
}

#[test]
fn excerpts_release_clean_tabs_and_save_only_participating_files() {
    let mut r = Runner::new();
    let dir = r.app.project.root.clone();
    let a = dir.join("a.rs");
    let z = dir.join("z.rs");
    for path in [&a, &z] {
        fs::write(path, "// target").unwrap();
    }
    r.app.project.refresh();
    r.send(text("unrelated"));
    r.app.action(&r.ctx, Action::Search);
    r.app.search.text = "target".into();
    r.app.run_search();
    let until = Instant::now() + Duration::from_secs(8);
    while r.app.project.hits.len() < 2 {
        assert!(Instant::now() < until, "missing search results");
        r.frame(vec![]);
        std::thread::sleep(Duration::from_millis(10));
    }
    r.app.action(&r.ctx, Action::Multi);
    r.frame(vec![]);
    assert_eq!(r.app.docs.len(), 3);
    assert_eq!(r.app.docs.iter().filter(|d| d.listed).count(), 1);
    let doc = r
        .app
        .docs
        .iter_mut()
        .find(|d| d.path.as_ref() == Some(&z))
        .unwrap();
    doc.b.insert("!");
    r.send(cmd(Key::S));
    assert_eq!(fs::read_to_string(&z).unwrap(), "!// target");
    assert_eq!(fs::read_to_string(dir.join("sample.rs")).unwrap(), "");
    assert!(r.app.doc().dirty());
    r.send(cmd(Key::W));
    assert_eq!(r.app.docs.len(), 1);
    assert_eq!(r.app.doc().b.text(), "unrelated");
}

#[test]
fn review_is_read_only_and_returns_to_active_buffer() {
    let mut r = Runner::new();
    r.send(text("edited"));
    r.app.action(&r.ctx, Action::Review);
    r.send(text("accidental"));
    assert!(r.app.review.is_some());
    r.send(cmd(Key::W));
    assert!(r.app.review.is_none());
    assert_eq!(r.app.doc().b.text(), "edited");
    assert!(r.app.doc().dirty());
}

#[test]
fn imported_chord_reaches_editor_and_tasks_wait_for_selection() {
    let mut r = Runner::new();
    let root = r.app.project.root.clone();
    let keys = root.join("keybindings.json");
    fs::write(
        &keys,
        r#"[{"key":"ctrl+k ctrl+c","command":"editor.action.commentLine"}]"#,
    )
    .unwrap();
    r.app.prefs.keymap.import(&keys).unwrap();
    r.send(text("one"));
    r.send(cmd(Key::K));
    r.send(Event::Copy);
    assert_eq!(r.app.doc().b.text(), "// one");
    fs::create_dir(root.join(".vscode")).unwrap();
    fs::write(
        root.join(".vscode/tasks.json"),
        r#"{"tasks":[{"type":"shell","command":"echo hello","label":"Greet"}]}"#,
    )
    .unwrap();
    r.app.action(&r.ctx, Action::Task);
    r.frame(vec![]);
    assert_eq!(r.app.tasks[0].label, "Greet");
    assert!(!r.app.terminal_open);
    r.send(key(Key::Escape, Modifiers::NONE));
    assert!(r.app.task.is_empty());
    assert!(!r.app.terminal_open);
}

/// A repeatable CPU-side smoke check. This exercises the real frame pacer,
/// input path and draw list generation, without a display or GPU presentation.
#[test]
#[ignore = "Requires the adjacent Code - OSS checkout. Takes six seconds."]
fn headless_typing_benchmark() {
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("frames.json");
    let bench = Bench {
        file: report.clone(),
        start: Instant::now(),
        prev: None,
        keys: 0,
        samples: vec![],
        first: None,
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("vscode");
    let file = root.join("src/vs/editor/common/model/indentationGuesser.ts");
    let original = fs::read(&file).unwrap();
    let ctx = Context::default();
    let mut app = App::new(&ctx, root, vec![file.clone()], Some(bench));
    let mut cost = Vec::new();
    let start = Instant::now();
    while !app.closing {
        assert!(start.elapsed() < Duration::from_secs(20));
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 920.))),
            ..Default::default()
        };
        eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
        let before = Instant::now();
        input.time = Some(start.elapsed().as_secs_f64());
        let output = ctx.run(input, |ctx| app.render(ctx));
        let _ = std::hint::black_box(ctx.tessellate(output.shapes, output.pixels_per_point));
        if start.elapsed() > Duration::from_secs(1) && !app.closing {
            cost.push(before.elapsed().as_secs_f64() * 1000.);
        }
    }
    cost.sort_by(f64::total_cmp);
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
    data["cpu_p95_ms"] = serde_json::json!(cost[cost.len() * 95 / 100]);
    data["cpu_median_ms"] = serde_json::json!(cost[cost.len() / 2]);
    println!("Offscreen result {data}");
    assert!(app.doc().dirty());
    assert_eq!(fs::read(file).unwrap(), original);
}

#[test]
fn welcome_and_language_tools_preserve_open_buffers() {
    let mut r = Runner::new();
    r.send(text("saved in memory"));
    r.app.action(&r.ctx, Action::Welcome);
    assert!(r.app.welcome);
    r.send(text("extra"));
    assert_eq!(r.app.doc().b.text(), "saved in memory");
    for action in [Action::Tools, Action::RunView, Action::Explorer] {
        r.app.action(&r.ctx, action);
        r.frame(vec![]);
        assert!(r.app.welcome);
    }
    r.send(cmd(Key::W));
    assert!(!r.app.welcome);
    assert!(r.app.doc().dirty());
    r.send(text("."));
    assert_eq!(r.app.doc().b.text(), "saved in memory.");
}

impl Runner {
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
}

#[test]
fn modern_menu_switches_and_executes_without_editing_a_document() {
    let mut r = Runner::new();
    r.send(text("original"));
    r.click(pos2(54., 15.));
    assert_eq!(r.app.menu, Some(0));
    r.send(key(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(r.app.menu, Some(1));
    r.send(key(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(r.app.menu, Some(0));
    r.send(key(Key::Enter, Modifiers::NONE));
    assert_eq!(r.app.menu, None);
    assert_eq!(r.app.docs.len(), 2);
    assert_eq!(r.app.docs[0].b.text(), "original");
}

#[test]
fn restricted_mode_and_empty_window_have_no_implicit_workspace() {
    let mut r = Runner::new();
    let dir = r._dir.path().to_owned();
    r.app = App::from_path(&r.ctx, dir.clone(), vec![], None, false);
    r.app.prefs.auto_tools = false;
    r.app.action(&r.ctx, Action::Notes);
    r.frame(vec![]);
    assert!(!r.app.trusted && !r.app.has_folder && !r.app.project.indexing);
    assert!(r.app.project.children(&dir).is_empty());
    r.click(pos2(382., 187.));
    assert!(!r.app.prefs.show_notes);
    // The Manage link follows the message, whose width varies by system font.
    let manage=r.ctx.read_response(Id::new("Manage")).expect("trust link is visible").rect;
    assert!((32.0..58.0).contains(&manage.center().y));
    r.click(manage.center());
    assert!(r.app.trust_dialog);
    r.send(key(Key::Escape, Modifiers::NONE));
    assert!(!r.app.trust_dialog);
    r.app.action(&r.ctx, Action::Task);
    assert!(r.app.trust_dialog);
    assert!(!r.app.terminal_open);
    r.app.set_trust(false);
    r.app.open(dir.join("sample.rs"));
    r.send(text("pending"));
    r.app.open_folder(dir);
    assert!(r.app.has_folder && !r.app.trusted && !r.app.project.allow_git);
    assert_eq!(r.app.doc().b.text(), "pending");
    r.app.set_trust(true);
    assert!(r.app.trusted && r.app.project.allow_git);
    r.app.set_trust(false);
    assert!(!r.app.trusted && !r.app.project.allow_git);
    assert!(r.app.doc().dirty());
}

#[test]
fn notes_tab_can_be_reselected_and_closed_without_losing_a_file() {
    let mut r = Runner::new();
    r.send(text("content"));
    r.app.action(&r.ctx, Action::Notes);
    r.frame(vec![]);
    r.click(pos2(392., 49.));
    assert!(!r.app.welcome && r.app.page_open);
    r.click(pos2(505., 49.));
    assert!(r.app.welcome && r.app.notes);
    r.send(cmd(Key::W));
    assert!(!r.app.welcome && !r.app.page_open);
    assert_eq!(r.app.doc().b.text(), "content");
}

#[test]
fn extension_list_details_and_close_preserve_unsaved_work() {
    let mut r = Runner::new();
    r.send(text("existing text"));
    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello-oxide");
    let pkg = packages::Package::parse(&demo, false).unwrap();
    assert!(!pkg.enabled);
    r.app.extensions.packages = vec![pkg];
    r.send(key(
        Key::X,
        Modifiers {
            command: true,
            ctrl: true,
            shift: true,
            ..Modifiers::NONE
        },
    ));
    assert!(r.app.side == Side::Extensions && r.app.sidebar);
    r.send(text("hello"));
    assert_eq!(r.app.extensions.query, "hello");
    assert!(!r.app.extensions.searching());
    r.click(pos2(148., 174.));
    assert!(r.app.extension_title().is_some());
    r.send(text("don't edit the hidden source"));
    r.send(cmd(Key::W));
    assert!(r.app.extensions.selected.is_none());
    assert_eq!(r.app.doc().b.text(), "existing text");
    assert!(!r.app.extensions.running());
}
#[test]
fn extension_snippets_use_the_manifest_language_and_enabled_state() {
    let mut r = Runner::new();
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("package.json"),r#"{"publisher":"fixture","name":"snippets","version":"1.0.0","contributes":{"snippets":[{"language":"rust","path":"rs.json"}]}}"#).unwrap();
    fs::write(
        dir.path().join("rs.json"),
        r#"{"local":{"prefix":"oxfunc","body":"fn $1() {}$0"}}"#,
    )
    .unwrap();
    r.app.extensions.packages = vec![packages::Package::parse(dir.path(), false).unwrap()];
    assert!(r.app.extensions.snippets(r.app.doc(), "oxf").is_empty());
    r.app.extensions.packages[0].enabled = true;
    r.send(text("oxfunc"));
    assert!(
        r.app
            .suggest
            .items
            .iter()
            .any(|c| c.snippet && c.label == "oxfunc")
    );
    r.app.suggest.selected = r
        .app
        .suggest
        .items
        .iter()
        .position(|c| c.label == "oxfunc")
        .unwrap();
    r.app.accept();
    assert_eq!(r.app.doc().b.text(), "fn () {}");
    assert!(r.app.snippet.is_some());
}

#[test]
fn quick_open_file_locations_and_unsaved_tabs() {
    let mut r = Runner::new();
    r.send(Event::Paste("first line\nsecond line\nlast".into()));
    r.send(cmd(Key::N));
    r.send(text("scratch"));
    let scratch = r.app.doc().title.clone();
    r.send(cmd(Key::P));
    r.send(text("sample.rs:2:4"));
    r.send(key(Key::Enter, Modifiers::NONE));
    let b = &r.app.doc().b;
    assert_eq!(b.row_col(b.primary().head), (1, 3));
    r.send(cmd(Key::P));
    r.send(text(&scratch));
    r.send(key(Key::Enter, Modifiers::NONE));
    assert_eq!(r.app.doc().b.text(), "scratch");
    r.send(cmd(Key::P));
    r.send(key(Key::Enter, Modifiers::NONE));
    assert_eq!(r.app.doc().title, "sample.rs");
    assert_eq!(r.app.doc().b.text(), "first line\nsecond line\nlast");
}

#[test]
fn frame_controls_and_editor_preferences_round_trip() {
    let mut r = Runner::new();
    let old: Settings = serde_json::from_str(r#"{"motion":true,"numbers":true}"#).unwrap();
    assert_eq!(old.fps, 480);
    assert!(!old.vsync && !old.relative && !old.keystrokes && old.inline_diagnostics);
    for a in [
        Action::FrameMeter,
        Action::Keystrokes,
        Action::Centered,
        Action::Relative,
        Action::InlineDiagnostics,
        Action::Settings,
    ] {
        r.app.action(&r.ctx, a);
        r.frame(vec![]);
    }
    r.app.prefs.fps = 0;
    let settings: Settings =
        serde_json::from_value(serde_json::to_value(&r.app.prefs).unwrap()).unwrap();
    assert_eq!(settings.fps, 0);
    assert!(settings.frame_meter && settings.keystrokes && settings.centered && settings.relative);
    assert!(!settings.inline_diagnostics);
    r.send(text("no hidden key logger"));
    r.send(key(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(r.app.doc().b.text(), "no hidden key logger");
    r.app.action(&r.ctx, Action::Zen);
    r.frame(vec![]);
    let centered = r.app.doc().view.screen_cursor.x;
    r.app.action(&r.ctx, Action::Centered);
    r.frame(vec![]);
    assert!(r.app.doc().view.screen_cursor.x < centered);
}

#[test]
fn status_pickers_change_document_metadata_without_inserting_the_query() {
    let mut r=Runner::new();
    r.send(text("let amount = 5;"));
    for (action,query) in [
        (Action::ChangeLanguage,"typescript"),(Action::ChangeEol,"crlf"),
        (Action::ChangeEncoding,"utf-16 be"),(Action::ChangeIndent,"indent using spaces")
    ]{
        r.app.action(&r.ctx,action);
        r.frame(vec![]);
        r.send(text(query));
        r.send(key(Key::Enter,Modifiers::NONE));
        if action==Action::ChangeIndent {
            assert!(r.app.palette.is_some());
            r.send(key(Key::ArrowDown,Modifiers::NONE));
            r.send(key(Key::Enter,Modifiers::NONE));
        }
        assert!(r.app.palette.is_none(),"{}",action.info().0);
    }
    assert_eq!(r.app.doc().ext,"ts");
    assert_eq!(r.app.doc().language(),"TypeScript");
    assert!(r.app.doc().b.bom && r.app.doc().b.crlf && r.app.doc().b.spaces);
    assert_eq!(r.app.doc().b.tab_size,2);
    assert_eq!(r.app.doc().encoding,document::Encoding::Utf16Be);
    assert_eq!(r.app.doc().b.text(),"let amount = 5;");
    r.send(cmd(Key::S));
    assert!(!r.app.doc().dirty());
    assert_eq!(r.app.doc().ext,"ts");
    let reread=Doc::open(r.app.doc().path.as_deref().unwrap()).unwrap();
    assert_eq!(reread.encoding,document::Encoding::Utf16Be);
    assert_eq!(reread.b.text(),r.app.doc().b.text());
}

#[test]
fn keyboard_breadcrumb_picker_filters_files_and_navigates_without_typing_in_code() {
    let mut r=Runner::new();
    let other=r._dir.path().join("second.rs");
    fs::write(&other,"fn second() {}").unwrap();
    r.app.action(&r.ctx,Action::Refresh);
    r.frame(vec![]);
    r.app.action(&r.ctx,Action::FocusBreadcrumbs);
    r.frame(vec![]);
    r.frame(vec![]);
    assert!(Popup::is_any_open(&r.ctx));
    r.send(text("second"));
    r.send(key(Key::Enter,Modifiers::NONE));
    assert_eq!(r.app.doc().title,"second.rs");
    assert_eq!(r.app.doc().b.text(),"fn second() {}");
    assert!(!r.app.docs.iter().any(Doc::dirty));
    assert!(!Popup::is_any_open(&r.ctx));
}

#[test]
fn docked_panel_retains_empty_height_maximization_and_editor_focus() {
    let mut r = Runner::new();
    r.app.action(&r.ctx, Action::Problems);
    for _ in 0..5 { r.frame(vec![]); }
    let body = |r:&Runner| r.ctx.read_response(Id::new("problem-list")).expect("docked problems view").rect;
    let initial=body(&r);
    assert!((200.0..236.0).contains(&initial.height()),"{initial:?}");
    r.app.action(&r.ctx,Action::PanelSize);
    r.frame(vec![]);r.frame(vec![]);
    assert!(body(&r).height() > initial.height()*2.);
    r.app.action(&r.ctx,Action::PanelSize);
    r.frame(vec![]);r.frame(vec![]);
    assert!((body(&r).height()-initial.height()).abs()<1.1);
    r.app.action(&r.ctx,Action::TogglePanel);
    r.send(text("ok"));
    assert!(!r.app.terminal_open);
    assert_eq!(r.app.doc().b.text(),"ok");
}

#[test]
fn problems_keyboard_search_reveal_and_escape_do_not_edit_the_file() {
    let mut r=Runner::new();
    r.send(Event::Paste("alpha\nbeta\ngamma\n".into()));
    let file=r.app.doc().path.clone().unwrap();
    let marker=|line,source:&str| lsp::Diagnostic {
        source:source.into(),line,column:1,end_line:line,end_column:2,
        severity:2,message:format!("A warning from {}",source),
    };
    r.app.language.diags.insert(file,vec![marker(0,"preview"),marker(1,"rust"),marker(2,"rust")]);
    r.app.action(&r.ctx,Action::Problems);
    r.frame(vec![]);r.frame(vec![]);
    r.send(cmd(Key::F));
    assert!(r.ctx.memory(|m|m.has_focus(Id::new("problem-list-filter"))));
    r.send(text("@source:rust"));
    r.send(key(Key::Enter,Modifiers::NONE));
    assert!(r.ctx.memory(|m|m.has_focus(Id::new("problem-list"))));
    r.send(key(Key::ArrowDown,Modifiers::NONE));
    assert!(r.ctx.memory(|m|m.has_focus(Id::new("problem-list"))),"arrow keys must stay within the list");
    assert_eq!(r.app.language.diags.values().map(Vec::len).sum::<usize>(),3);
    r.send(key(Key::Enter,Modifiers::NONE));
    let b=&r.app.doc().b;
    assert_eq!(b.row_col(b.primary().head),(2,1));
    assert_eq!(b.text(),"alpha\nbeta\ngamma\n");
    assert!(!r.app.find.visible);
}


#[test]
fn shared_groups_have_independent_views_with_one_history() {
    let mut r=Runner::new();
    r.send(text("alpha beta"));
    r.app.doc_mut().go(0,6);
    r.send(cmd(Key::Backslash));
    assert_eq!(r.app.second,Some(r.app.active));
    assert_eq!(r.app.docs.len(),1);
    let right=r.app.doc().view.code.expect("right editor on screen");
    r.app.doc_mut().go(0,0);
    r.send(text("a "));
    assert_eq!(r.app.doc().b.text(),"a alpha beta");
    assert_eq!(r.app.doc().b.primary().head,2);
    r.send(cmd(Key::Num1));
    let left=r.app.doc().view.code.expect("left editor on screen");
    assert!(left.right()<right.left());
    assert_eq!(r.app.doc().b.primary().head,8);
    r.send(cmd(Key::Z));
    assert_eq!(r.app.doc().b.text(),"alpha beta");
    assert_eq!(r.app.doc().b.primary().head,6);
    r.send(cmd(Key::Num2));
    assert_eq!(r.app.doc().b.primary().head,0);
    r.app.action(&r.ctx,Action::Redo);
    assert_eq!(r.app.doc().b.text(),"a alpha beta");
    assert_eq!(r.app.doc().b.primary().head,2);
    // The dirty file is still in the first group, so this needs no prompt.
    r.send(cmd(Key::W));
    assert!(r.app.second.is_none());
    assert_eq!(r.app.doc().b.primary().head,8);
    assert!(r.app.doc().dirty());
    r.send(cmd(Key::S));
    assert_eq!(fs::read_to_string(r._dir.path().join("sample.rs")).unwrap(),"a alpha beta");
}

#[test]
fn shared_groups_track_tabs_and_close_the_correct_document() {
    let mut r=Runner::new();
    let extra=r._dir.path().join("two.rs");
    fs::write(&extra,"fn two() {}\n").unwrap();
    r.app.open_file_beside(extra.clone());
    r.frame(vec![]);
    assert_eq!(r.app.current(),1);
    assert_eq!(r.app.active,0);
    assert_eq!(r.app.docs.len(),2);
    assert!(!r.app.docs[0].contains_group(true));
    assert!(!r.app.docs[1].contains_group(false));
    r.send(cmd(Key::N));
    assert_eq!(r.app.current(),2);
    r.send(cmd(Key::Tab));
    assert_eq!(r.app.current(),1);
    r.send(cmd(Key::W));
    assert_eq!(r.app.current(),1);
    assert_eq!(r.app.active,0);
    assert!(r.app.doc().path.is_none());
    r.send(cmd(Key::Num1));
    r.send(cmd(Key::W));
    assert!(r.app.second.is_none());
    assert_eq!(r.app.docs.len(),1);
    assert!(r.app.doc().path.is_none());
    assert!(r.app.doc().contains_group(false));
    r.app.action(&r.ctx,Action::SplitDown);
    r.frame(vec![]);
    let bottom=r.app.doc().view.code.unwrap();
    r.send(cmd(Key::Num1));
    let top=r.app.doc().view.code.unwrap();
    assert!(top.bottom()<bottom.top());
    r.app.action(&r.ctx,Action::JoinGroups);
    assert!(r.app.second.is_none());
}

#[test]
fn symbol_picker_preserves_selection_on_cancel_and_opens_to_the_side(){
    let mut r=Runner::new();
    let source=(0..160).map(|i|format!("fn alpha{i}() {{}}\n")).collect::<String>();
    r.send(Event::Paste(source.clone()));
    r.app.doc_mut().go(0,1);
    r.frame(vec![]);
    let original=r.app.doc().view.navigation_scroll();
    let cursor=r.app.doc().b.primary();
    r.app.action(&r.ctx,Action::Symbol);
    r.frame(vec![]);
    r.send(text("alpha143"));
    assert!(r.app.palette.is_some());
    assert!(r.app.doc().view.navigation_scroll().y>original.y+100.);
    r.send(key(Key::Escape,Modifiers::NONE));
    assert_eq!(r.app.doc().view.navigation_scroll(),original);
    assert_eq!(r.app.doc().b.primary(),cursor);
    r.send(cmd(Key::P));
    r.send(text("@alpha143"));
    r.send(cmd(Key::Enter));
    assert!(r.app.palette.is_none());
    assert!(r.app.focus_right);
    let b=&r.app.doc().b;
    assert_eq!(b.row_col(b.primary().head),(143,3));
    r.send(cmd(Key::Num1));
    assert_eq!(r.app.doc().b.primary(),cursor);
    assert_eq!(r.app.doc().b.text(),source);
}


#[test]
fn language_associations_and_editor_preferences_use_the_active_mode(){
    let mut r=Runner::new();
    let a=r._dir.path().join("foo.data");
    let b=r._dir.path().join("bar.data");
    fs::write(&a,"const alpha = 1;").unwrap();
    fs::write(&b,"const beta = 2;").unwrap();
    r.app.open(a.clone());
    r.app.action(&r.ctx,Action::ChangeLanguage);
    r.frame(vec![]);
    r.send(key(Key::ArrowDown,Modifiers::NONE));
    r.send(key(Key::Enter,Modifiers::NONE));
    assert!(matches!(r.app.palette.as_ref().unwrap().status,status_menu::Page::Association(_)));
    r.send(text("typescript"));
    r.send(key(Key::Enter,Modifiers::NONE));
    assert_eq!(r.app.doc().ext,"ts");
    assert_eq!(r.app.prefs.languages.associations["*.data"],"typescript");
    r.app.open(b);
    assert_eq!(r.app.doc().language(),"TypeScript");
    r.app.action(&r.ctx,Action::ChangeLanguage);
    r.frame(vec![]);
    for _ in 0..2{r.send(key(Key::ArrowDown,Modifiers::NONE));}
    r.send(key(Key::Enter,Modifiers::NONE));
    assert!(matches!(r.app.palette.as_ref().unwrap().status,status_menu::Page::Options(_)));
    r.send(text("quick suggestions"));
    r.send(key(Key::Enter,Modifiers::NONE));
    assert_eq!(r.app.prefs.languages.rules(r.app.doc()).unwrap().quick_suggestions,Some(false));
    r.send(key(Key::Escape,Modifiers::NONE));
    r.app.open(a);
    assert_eq!(r.app.doc().b.text(),"const alpha = 1;");
    assert_eq!(r.app.prefs.languages.rules(r.app.doc()).unwrap().quick_suggestions,Some(false));
    r.app.apply_status(&r.ctx,status_menu::Setting::Associate("*.data".into(),String::new()));
    assert_eq!(r.app.doc().ext,"data");
    assert!(r.app.prefs.languages.rules(r.app.doc()).is_none());
}

