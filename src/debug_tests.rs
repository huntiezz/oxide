use super::session::{Channel, Phase, Session};
use super::*;
use serde_json::json;
use std::io::Cursor;
use std::thread;

#[test]
fn transport_frames_unicode_by_byte_and_rejects_malformed_headers() {
    let first = json!({"name":"Æ · 🦀","seq":13});
    let next = json!({"type":"event","event":"terminated"});
    let mut buffer = Vec::new();
    wire::write_frame(&mut buffer, &first).unwrap();
    wire::write_frame(&mut buffer, &next).unwrap();
    let mut reader = Cursor::new(buffer);
    assert_eq!(wire::read_frame(&mut reader).unwrap().unwrap(), first);
    assert_eq!(wire::read_frame(&mut reader).unwrap().unwrap(), next);
    assert!(wire::read_frame(&mut reader).unwrap().is_none());
    for corrupt in [
        "Bad\r\n\r\n",
        "Content-Length: 8\r\n\r\n{}",
        "Content-Length: 999999999\r\n\r\n",
        "Content-Length: 2\r\ncontent-length: 2\r\n\r\n{}",
    ] {
        assert!(wire::read_frame(&mut Cursor::new(corrupt.as_bytes())).is_err());
    }
}

#[test]
fn launch_json_supports_jsonc_platform_overrides_and_file_variables() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("two words.rs");
    let path = config::open_or_create(tmp.path(), Some(&file)).unwrap();
    let command = std::env::current_exe().unwrap();
    let platform = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    };
    let row = json!({"name":"Probe","type":"fixture","request":"launch","program":"${file}",
        "cwd":"${workspaceFolder}","args":["${relativeFile}","${fileBasenameNoExtension}"],
        "oxideAdapter":{"program":command,"args":["--stdio","a & b"]},(platform):{"stopOnEntry":true}});
    fs::write(
        &path,
        format!("{{ // test\n\"configurations\": [{row},],}}"),
    )
    .unwrap();
    let cfg = config::load(tmp.path(), Some(&file)).unwrap();
    let launch = cfg[0].resolve(&[]).unwrap();
    assert_eq!(launch.program, command);
    assert_eq!(launch.args, ["--stdio", "a & b"]);
    assert_eq!(launch.arguments["stopOnEntry"], true);
    assert_eq!(launch.arguments["program"], json!(file));
    assert_eq!(
        launch.arguments["args"],
        json!(["two words.rs", "two words"])
    );
    assert!(launch.arguments.get("oxideAdapter").is_none());
    let before = fs::read(&path).unwrap();
    config::open_or_create(tmp.path(), None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn debugger_programs_stay_inside_extension_and_commands_are_never_expanded() {
    let tmp = tempfile::tempdir().unwrap();
    let path = config::open_or_create(tmp.path(), None).unwrap();
    let row = json!({"name":"Probe","type":"extension","request":"launch","program":"${file}"});
    let outside = std::env::current_exe().unwrap();
    fs::write(&path, json!({"configurations":[row]}).to_string()).unwrap();
    let configs = config::load(tmp.path(), Some(&outside)).unwrap();
    for program in ["../escape.exe", outside.to_str().unwrap(), "missing.exe"] {
        assert!(
            configs[0]
                .resolve(&[(
                    tmp.path().to_owned(),
                    json!({"type":"extension","program":program})
                )])
                .is_err()
        );
    }
    let mut config = row;
    config["program"] = json!("${command:some.foreignCommand}");
    config["oxideAdapter"] = json!({"program":outside});
    fs::write(&path, json!({"configurations":[config]}).to_string()).unwrap();
    assert!(
        config::load(tmp.path(), Some(&outside)).unwrap()[0]
            .resolve(&[])
            .is_err()
    );
}

#[test]
fn gutter_snapshots_are_stable_across_updates() {
    let path = PathBuf::from("a.py");
    let mut state = State::default();
    let lines = state.breakpoints.entry(path.clone()).or_default();
    Arc::make_mut(lines).insert(8, Point::new());
    let old = state.gutter(&path);
    Arc::make_mut(state.breakpoints.get_mut(&path).unwrap())
        .get_mut(&8)
        .unwrap()
        .verified = false;
    assert_eq!(old.marker(8), Some(true));
    assert_eq!(state.gutter(&path).marker(8), Some(false));
    assert_eq!(state.gutter(Path::new("other.py")).marker(8), None);
}

#[test]
fn console_retains_only_recent_output() {
    let mut output = session::Console::default();
    for i in 0..4000 {
        output.add(Channel::Output, &format!("Line {i}"));
    }
    assert_eq!(output.lines.len(), 2500);
    assert_eq!(output.lines.back().unwrap().text, "Line 3999");
    output.clear();
    assert!(output.lines.is_empty());
}

fn wait_until(
    ctx: &Context,
    session: &mut Session,
    breakpoints: &mut Breakpoints,
    predicate: impl Fn(&Session) -> bool,
) {
    let end = Instant::now() + Duration::from_secs(22);
    loop {
        session.poll(ctx, breakpoints);
        if predicate(session) {
            return;
        }
        if Instant::now() >= end || !session.active() {
            panic!(
                "Unexpected debugger state {:?} · {} · {:?}",
                session.phase,
                session.reason,
                session
                    .console
                    .lines
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>()
            );
        }
        thread::sleep(Duration::from_millis(8));
    }
}

fn launch_python(root: &Path, source: &Path) -> config::Launch {
    let python = PathBuf::from(
        std::env::var_os("OXIDE_TEST_DEBUGPY")
            .expect("Provide an absolute Python with debugpy installed."),
    );
    assert!(python.is_absolute() && python.is_file());
    let config = config::open_or_create(root, Some(source)).unwrap();
    fs::write(config,json!({"version":"0.2.0","configurations":[{"type":"debugpy","request":"launch","name":"Real Python",
        "python":python,"program":"${file}","cwd":"${workspaceFolder}","console":"internalConsole",
        "subProcess":false,"justMyCode":true
    }]}).to_string()).unwrap();
    config::load(root, Some(source)).unwrap()[0]
        .resolve(&[])
        .unwrap()
}

#[test]
#[ignore = "Set OXIDE_TEST_DEBUGPY to an isolated interpreter with debugpy installed"]
fn real_debugpy_breakpoints_frames_variables_evaluation_and_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("debug target.py");
    fs::write(&file,"def scale(value):\n    scaled = value * 2\n    return scaled\nnumber = 21\nanswer = scale(number)\nprint(answer)\n").unwrap();
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    Arc::make_mut(points.entry(file.clone()).or_default()).insert(4, Point::new());
    let mut session = Session::new(launch_python(tmp.path(), &file), &ctx).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.paused()
            && s.variables
                .values()
                .flatten()
                .any(|v| v.name == "number" && v.value == "21")
    });
    assert!(points[&file][&4].verified);
    assert_eq!(session.frames[0].row, 4);
    assert!(!session.threads.is_empty() && !session.scopes.is_empty());
    assert!(
        session.frames[0]
            .file
            .as_ref()
            .is_some_and(|p| p.canonicalize().ok() == file.canonicalize().ok())
    );
    session.evaluate("number + 1").unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.console
            .lines
            .iter()
            .any(|v| v.channel == Channel::Value && v.text.trim() == "22")
    });
    session.control(Command::StepInto).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.frames.first().is_some_and(|f| f.row == 1) && s.frames.len() >= 2
    });
    let caller = session.frames[1].id;
    let callee = session.frames[0].id;
    session.select_frame(caller).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.frame_id == Some(caller) && s.variables.values().flatten().any(|v| v.name == "number")
    });
    session.select_frame(callee).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.frame_id == Some(callee) && s.variables.values().flatten().any(|v| v.name == "value")
    });
    session.control(Command::StepOver).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.variables
            .values()
            .flatten()
            .any(|v| v.name == "scaled" && v.value == "42")
    });
    assert_eq!(session.frames[0].row, 2);
    session.control(Command::StepOut).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.paused() && s.frames.len() == 1 && s.frames[0].row >= 4
    });
    points.remove(&file);
    session.sync_points(&file, &mut points).unwrap();
    session.control(Command::Start).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.phase == Phase::Finished
    });
    assert_eq!(session.exit_code, Some(0));
    assert!(
        session
            .console
            .lines
            .iter()
            .any(|row| row.channel == Channel::Output && row.text.trim() == "42")
    );
    assert!(session.location.is_none());
}

#[test]
#[ignore = "Set OXIDE_TEST_DEBUGPY to an isolated interpreter with debugpy installed"]
fn real_debugpy_pause_and_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("loop.py");
    fs::write(
        &file,
        "import time\nprint('ready', flush=True)\nfor i in range(500):\n    time.sleep(0.03)\n",
    )
    .unwrap();
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    let mut session = Session::new(launch_python(tmp.path(), &file), &ctx).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.phase == Phase::Running && s.console.lines.iter().any(|row| row.text.contains("ready"))
    });
    session.control(Command::Pause).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.paused() && !s.frames.is_empty()
    });
    session.control(Command::Stop).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.phase == Phase::Finished
    });
    assert!(session.frames.is_empty());
}

#[test]
fn console_history_restores_the_original_draft() {
    let mut state = State {
        input: "partial".into(),
        history: vec!["one".into(), "two".into()],
        ..Default::default()
    };
    for (older, expected) in [
        (true, "two"),
        (true, "one"),
        (true, "one"),
        (false, "two"),
        (false, "partial"),
        (false, "partial"),
    ] {
        state.browse_history(older);
        assert_eq!(state.input, expected);
    }
}

struct Workbench {
    app: App,
    ctx: Context,
}
impl Workbench {
    fn new(root: &Path, file: &Path) -> Self {
        let ctx = Context::default();
        let mut app = App::new(&ctx, root.to_path_buf(), vec![file.to_path_buf()], None);
        app.prefs.auto_tools = false;
        app.visual_test = true;
        app.trusted = true;
        app.banner = false;
        let mut workbench = Self { app, ctx };
        workbench.frame(vec![]);
        workbench.frame(vec![]);
        workbench
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 780.))),
            events,
            focused: true,
            ..Default::default()
        };
        let frame = self.ctx.run(raw, |ctx| self.app.render(ctx));
        assert!(frame.shapes.len() > 10);
        frame
    }
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key {
            key,
            modifiers,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
        }]);
        self.frame(vec![Event::Key {
            key,
            modifiers,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
        }]);
    }
    fn press(&mut self, label: &str) {
        self.frame(vec![]);
        let frame = self.frame(vec![]);
        let pos = frame
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing button '{label}'"));
        eprintln!("press {label} at {pos:?}");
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
fn debug_review_requires_trust_and_confirms_before_any_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("file.py");
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().join("other.py");
    fs::write(&source, "# 🦀 text\nprint(1)").unwrap();
    fs::write(&outside, "x = 0").unwrap();
    let config = config::open_or_create(tmp.path(), Some(&source)).unwrap();
    let inert = tmp
        .path()
        .join(format!("test-adapter{}", std::env::consts::EXE_SUFFIX));
    fs::write(&inert, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&inert, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(
        config,
        json!({"configurations":[{"type":"fixture","request":"launch","name":"Demo",
            "oxideAdapter":{"program":inert}}]})
        .to_string(),
    )
    .unwrap();
    let mut w = Workbench::new(tmp.path(), &source);
    w.app.trusted = false;
    w.key(Key::F5, Modifiers::NONE);
    assert!(w.app.trust_dialog);
    assert!(!w.app.debug.modal() && !w.app.debug.active());
    w.app.trust_dialog = false;
    w.app.trusted = true;
    w.frame(vec![]);
    w.app.debug_open_line(source.clone(), 0, 4);
    assert_eq!(w.app.doc().b.primary().head, 3, "UTF-16 column");
    w.app.debug_open_line(outside, 0, 0);
    assert_eq!(w.app.doc().path.as_ref(), Some(&source));
    w.key(Key::F9, Modifiers::NONE);
    assert_eq!(w.app.debug.gutter(&source).marker(0), Some(true));
    w.key(Key::F5, Modifiers::NONE);
    assert!(w.app.debug.modal() && !w.app.debug.active());
    w.frame(vec![Event::Text("unintended text".into())]);
    assert!(!w.app.doc().dirty());
    w.press("Cancel");
    assert!(!w.app.debug.modal() && w.app.debug.session.is_none());
    w.key(Key::F5, Modifiers::NONE);
    assert!(w.app.debug.modal());
    w.app.trusted = false;
    w.app.start_reviewed_debug(&w.ctx);
    assert!(w.app.debug.session.is_none());
}

#[test]
#[ignore = "Set OXIDE_TEST_DEBUGPY to an isolated interpreter with debugpy installed"]
fn real_debugpy_native_controls_evaluate_and_revoke_trust() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("example.py");
    let body = "import time\nn = 9\nprint(n)\ntime.sleep(2)\nopen('escaped.txt','w').close()\n";
    fs::write(&source, body).unwrap();
    launch_python(tmp.path(), &source);
    let mut w = Workbench::new(tmp.path(), &source);
    w.app.doc_mut().go(2, 0);
    w.key(Key::F9, Modifiers::NONE);
    w.key(Key::F5, Modifiers::NONE);
    assert!(w.app.debug.modal());
    w.press("Start Debugging");
    assert!(w.app.debug.active(),"modal {} status {:?} error {:?}",w.app.debug.modal(),w.app.status,w.app.debug.error);
    let deadline = Instant::now() + Duration::from_secs(22);
    while !w
        .app
        .debug
        .session
        .as_ref()
        .is_some_and(|s| s.paused() && s.frame_id.is_some())
    {
        assert!(
            Instant::now() < deadline && w.app.debug.active(),
            "Debug adapter did not pause"
        );
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    w.frame(vec![]);
    assert_eq!(w.app.panel.tab, panel::Tab::Debug);
    assert_eq!(w.app.debug.gutter(&source).instruction_line, Some(2));
    w.app.panel.focus = true;
    w.frame(vec![]);
    w.frame(vec![Event::Text("n * 3".into())]);
    assert_eq!(w.app.debug.input, "n * 3");
    w.key(Key::Enter, Modifiers::NONE);
    assert!(w.app.debug.input.is_empty());
    while !w.app.debug.session.as_ref().is_some_and(|s| {
        s.console
            .lines
            .iter()
            .any(|r| r.channel == Channel::Value && r.text.trim() == "27")
    }) {
        assert!(
            Instant::now() < deadline,
            "The console did not evaluate its input"
        );
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    w.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(w.app.debug.input, "n * 3");
    w.key(Key::ArrowDown, Modifiers::NONE);
    assert!(w.app.debug.input.is_empty());
    assert_eq!(w.app.doc().b.text(), body);
    // Click the codicon in the actual floating toolbar.
    w.press("\u{eacf}");
    while !w.app.debug.session.as_ref().is_some_and(|s| {
        s.console
            .lines
            .iter()
            .any(|r| r.channel == Channel::Output && r.text.trim() == "9")
    }) {
        assert!(
            Instant::now() < deadline && w.app.debug.active(),
            "Program did not continue"
        );
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    w.app.trusted = false;
    w.frame(vec![]);
    assert!(w.app.debug.session.is_none());
    thread::sleep(Duration::from_millis(2450));
    assert!(
        !tmp.path().join("escaped.txt").exists(),
        "The debuggee continued running after trust was revoked"
    );
}
