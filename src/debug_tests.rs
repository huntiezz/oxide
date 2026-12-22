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
    assert!(
        w.app.debug.active(),
        "No session after starting the reviewed configuration"
    );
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

#[test]
#[ignore = "Set OXIDE_TEST_DEBUGPY to an isolated interpreter with debugpy installed"]
fn real_debugpy_conditions_logpoints_and_live_watches() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("loop.py");
    fs::write(
        &file,
        "for i in range(5):\n    payload = {'n': i}\n    value = i * 2\n    print(value)\n",
    )
    .unwrap();
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    let lines = Arc::make_mut(points.entry(file.clone()).or_default());
    let mut logpoint = Point::new();
    logpoint.rule.log = "Loop {i}".into();
    lines.insert(1, logpoint);
    let mut condition = Point::new();
    condition.rule.condition = "i == 2".into();
    lines.insert(2, condition);
    let mut session = Session::new(launch_python(tmp.path(), &file), &ctx).unwrap();
    session.add_watch("payload['n'] * 3").unwrap();
    session.add_watch("i").unwrap();
    session.add_watch("i").unwrap();
    assert_eq!(session.watches.len(), 2);
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.paused()
            && s.variables.values().flatten().any(|v| v.name == "payload")
            && s.watches[0]
                .result
                .as_ref()
                .is_some_and(|r| r.as_ref().is_ok_and(|v| v.value == "6"))
    });
    assert!(
        session
            .console
            .lines
            .iter()
            .any(|row| row.text.trim() == "Loop 1")
    );
    assert_eq!(session.frames[0].row, 2);
    let reference = session
        .variables
        .values()
        .flatten()
        .find(|v| v.name == "payload")
        .unwrap()
        .reference;
    session.expand(reference, false).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.variables
            .get(&reference)
            .is_some_and(|items| items.iter().any(|v| v.value == "2"))
    });
    let lines = Arc::make_mut(points.get_mut(&file).unwrap());
    lines.get_mut(&2).unwrap().rule.condition = "i == 3".into();
    lines.get_mut(&1).unwrap().enabled = false;
    session.sync_points(&file, &mut points).unwrap();
    session.control(Command::Start).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.paused()
            && s.watches[0]
                .result
                .as_ref()
                .is_some_and(|r| r.as_ref().is_ok_and(|v| v.value == "9"))
    });
    assert!(
        !session
            .console
            .lines
            .iter()
            .any(|row| row.text.trim() == "Loop 3")
    );
    session.control(Command::Start).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.phase == Phase::Finished
    });
    assert_eq!(session.exit_code, Some(0));
    assert!(session.watches.iter().all(|w| w.result.is_none()));
}

#[test]
fn javascript_target_requests_cannot_relaunch_or_inject_programs() {
    let valid = json!({"request":"launch","configuration":{"type":"pwa-node","name":"demo","__pendingTargetId":"1234"}});
    assert_eq!(session::target_info(&valid).unwrap().2, "1234");
    for key in [
        "program",
        "runtimeExecutable",
        "args",
        "env",
        "cwd",
        "__proto__",
        "request",
    ] {
        let mut bad = valid.clone();
        bad["configuration"][key] = json!("unexpected");
        assert!(session::target_info(&bad).is_err());
    }
    let mut invalid = valid.clone();
    invalid["configuration"]["__pendingTargetId"] = json!("");
    assert!(session::target_info(&invalid).is_err());
    invalid = valid;
    invalid["configuration"]["type"] = json!("another-adapter");
    assert!(session::target_info(&invalid).is_err());
}

#[test]
fn current_file_suggestions_only_choose_recognized_runtimes() {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "main.js",
        "module.cjs",
        "sample.ts",
        "test.mts",
        "test.cts",
        "MODULE.MJS",
    ] {
        let file = root.path().join(file);
        let configs = config::load(root.path(), Some(&file)).unwrap();
        assert_eq!(configs[0].kind, "node");
    }
    for file in ["README.md", "notes.txt", "launch.json"] {
        assert!(
            config::load(root.path(), Some(&root.path().join(file)))
                .unwrap()
                .is_empty()
        );
    }
}

fn node_flow(typescript: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join(if typescript {
        "program.ts"
    } else {
        "program with spaces.cjs"
    });
    let annotation = if typescript { ": number" } else { "" };
    fs::write(&file,format!("function scale(value{annotation}){annotation} {{\n  const scaled = value * 2;\n  return scaled;\n}}\nconst number{annotation} = 21;\nconst answer = scale(number);\nconsole.log('answer', answer);\n")).unwrap();
    if !typescript {
        let path = config::open_or_create(tmp.path(), Some(&file)).unwrap();
        fs::write(
            path,
            json!({"version":"0.2.0","configurations":[{
                "name":"Node: example","type":"pwa-node","request":"launch",
                "program":"${file}","cwd":"${workspaceFolder}","console":"integratedTerminal",
                "sourceMaps":true,"skipFiles":["<node_internals>/**"]
            }]})
            .to_string(),
        )
        .unwrap();
    }
    let config = config::load(tmp.path(), Some(&file)).unwrap();
    let launch = config[0].resolve(&[]).unwrap();
    assert!(launch.js_debug);
    assert_eq!(launch.console_changed, !typescript);
    assert_eq!(launch.arguments["console"], "internalConsole");
    assert_eq!(launch.arguments["program"], json!(file));
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    Arc::make_mut(points.entry(file.clone()).or_default()).insert(5, Point::new());
    let mut session = Session::new(launch, &ctx).unwrap();
    session.add_watch("number + 1").unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        let target = s.focused();
        target.paused()
            && target
                .variables
                .values()
                .flatten()
                .any(|v| v.name == "number" && v.value == "21")
            && target.watches.first().is_some_and(|w| {
                w.result
                    .as_ref()
                    .is_some_and(|r| r.as_ref().is_ok_and(|v| v.value == "22"))
            })
    });
    let target = session.focused();
    assert_eq!(target.frames[0].row, 5);
    assert_eq!(
        target.frames[0]
            .file
            .as_ref()
            .unwrap()
            .canonicalize()
            .unwrap(),
        file.canonicalize().unwrap()
    );
    assert!(points[&file][&5].verified);
    assert!(!target.scopes.is_empty() && !target.threads.is_empty());
    session.evaluate("number * 3").unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.console
            .lines
            .iter()
            .any(|line| line.channel == Channel::Value && line.text.contains("63"))
    });
    session.control(Command::StepInto).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        let target = s.focused();
        target.frames.first().is_some_and(|f| f.row == 1)
            && target
                .variables
                .values()
                .flatten()
                .any(|v| v.name == "value" && v.value == "21")
    });
    session.control(Command::StepOver).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        let target = s.focused();
        target.frames.first().is_some_and(|f| f.row == 2)
            && target
                .variables
                .values()
                .flatten()
                .any(|v| v.name == "scaled" && v.value == "42")
    });
    session.control(Command::StepOut).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.focused().frames.first().is_some_and(|f| f.row >= 5)
    });
    points.remove(&file);
    session.sync_points(&file, &mut points).unwrap();
    session.control(Command::Start).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.phase == Phase::Finished
    });
    assert!(
        session
            .console
            .lines
            .iter()
            .any(|line| line.text.contains("answer 42"))
    );
    assert!(
        !session
            .console
            .lines
            .iter()
            .any(|line| line.text.contains("telemetry"))
    );
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_javascript() {
    node_flow(false)
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_typescript() {
    node_flow(true)
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_native_review_pause_and_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("loop.cjs");
    fs::write(&source,"const fs = require('node:fs');\nlet count = 0;\nconsole.log('ready');\nconst timer = setInterval(() => {\n  count++;\n  if(count >= 90) { fs.writeFileSync('escaped.txt', 'done'); clearInterval(timer); }\n}, 30);\n").unwrap();
    let mut w = Workbench::new(tmp.path(), &source);
    w.key(Key::F5, Modifiers::NONE);
    assert!(w.app.debug.modal() && !w.app.debug.active());
    w.press("Start Debugging");
    let deadline = Instant::now() + Duration::from_secs(22);
    while !w
        .app
        .debug
        .session
        .as_ref()
        .is_some_and(|s| s.console.lines.iter().any(|r| r.text.contains("ready")))
    {
        assert!(
            Instant::now() < deadline && w.app.debug.active(),
            "Node did not start"
        );
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    w.key(Key::F6, Modifiers::NONE);
    while !w
        .app
        .debug
        .session
        .as_ref()
        .is_some_and(|s| s.focused().paused() && !s.focused().frames.is_empty())
    {
        assert!(
            Instant::now() < deadline && w.app.debug.active(),
            "Node did not pause"
        );
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    w.frame(vec![]);
    w.key(Key::F5, Modifiers::NONE);
    while !w
        .app
        .debug
        .session
        .as_ref()
        .is_some_and(|s| s.focused().phase == Phase::Running)
    {
        assert!(
            Instant::now() < deadline && w.app.debug.active(),
            "Node did not resume"
        );
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    w.key(Key::F5, Modifiers::SHIFT);
    while w.app.debug.active() {
        assert!(Instant::now() < deadline, "Node debugger failed to stop");
        w.frame(vec![]);
        thread::sleep(Duration::from_millis(12));
    }
    thread::sleep(Duration::from_secs(3));
    assert!(
        !tmp.path().join("escaped.txt").exists(),
        "The debuggee was orphaned when stopping the session"
    );
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_worker_breakpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("workers.cjs");
    fs::write(&file,"const {Worker, isMainThread, parentPort} = require('node:worker_threads');\nif (isMainThread) {\n  const worker = new Worker(__filename);\n  worker.on('message', n => console.log('worker',n));\n} else {\n  const number = 21;\n  const answer = number * 2;\n  parentPort.postMessage(answer);\n}\n").unwrap();
    let config = config::load(tmp.path(), Some(&file)).unwrap();
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    Arc::make_mut(points.entry(file.clone()).or_default()).insert(6, Point::new());
    let mut session = Session::new(config[0].resolve(&[]).unwrap(), &ctx).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        let target = s.focused();
        target.paused()
            && target.frames.first().is_some_and(|f| f.row == 6)
            && target
                .variables
                .values()
                .flatten()
                .any(|v| v.name == "number" && v.value == "21")
    });
    let mut list = Vec::new();
    session.target_list(&mut list);
    let worker = session.focused().target_id().unwrap().to_owned();
    let parent = list
        .iter()
        .find(|(id, _, _)| *id != worker)
        .expect("The main process is available while its worker is paused")
        .0
        .to_owned();
    assert!(!session.select_target("missing-js-worker"));
    assert_eq!(session.focused().target_id(), Some(worker.as_str()));
    assert!(session.select_target(&parent));
    assert_eq!(session.focused().target_id(), Some(parent.as_str()));
    assert!(session.select_target(&worker));
    assert!(session.focused().paused());
    session.control(Command::Start).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.phase == Phase::Finished
    });
    assert!(
        session
            .console
            .lines
            .iter()
            .any(|row| row.text.contains("worker 42"))
    );
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_attach_detaches_without_killing_target() {
    // Own the fixture process even if an assertion fails. Only its local
    // inspector port is used, with no external server or running editor.
    struct Running(std::process::Child);
    impl Drop for Running {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("attach.cjs");
    fs::write(
        &file,
        r#"const inspector = require('node:inspector');
const fs = require('node:fs');
inspector.open(0, '127.0.0.1');
fs.writeFileSync('ready', new URL(inspector.url()).port);
let count = 0;
const timer = setInterval(() => {
  const doubled = count * 2;
  count++;
  if (fs.existsSync('finish')) {
    clearInterval(timer);
    fs.writeFileSync('resumed', String(doubled));
  }
}, 50);
"#,
    )
    .unwrap();
    let launch = config::load(tmp.path(), Some(&file)).unwrap()[0]
        .resolve(&[])
        .unwrap();
    assert!(launch.js_debug);
    let mut command = std::process::Command::new(launch.program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = Running(
        command
            .arg(&file)
            .current_dir(tmp.path())
            .env_remove("NODE_OPTIONS")
            .env_remove("VSCODE_INSPECTOR_OPTIONS")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(8);
    let port = loop {
        if let Ok(value) = fs::read_to_string(tmp.path().join("ready"))
            && let Ok(port) = value.parse::<u16>()
            && port > 0
        {
            break port;
        }
        assert!(
            Instant::now() < deadline && child.0.try_wait().unwrap().is_none(),
            "Node inspector did not start"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let config = config::open_or_create(tmp.path(), Some(&file)).unwrap();
    fs::write(
        config,
        json!({"version":"0.2.0","configurations":[{"type":"node","request":"attach",
            "name":"Attach to fixture","address":"127.0.0.1","port":port,"restart":false
        }]})
        .to_string(),
    )
    .unwrap();
    let launch = config::load(tmp.path(), Some(&file)).unwrap()[0]
        .resolve(&[])
        .unwrap();
    assert_eq!(launch.request, "attach");
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    Arc::make_mut(points.entry(file.clone()).or_default()).insert(7, Point::new());
    let mut session = Session::new(launch, &ctx).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.focused().paused()
            && s.focused().frames.first().is_some_and(|f| f.row == 7)
            && s.focused()
                .variables
                .values()
                .flatten()
                .any(|v| v.name == "doubled")
    });
    session.stop();
    wait_until(&ctx, &mut session, &mut points, |s| !s.active());
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "Detach killed the target"
    );
    fs::write(tmp.path().join("finish"), "ok").unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(exit) = child.0.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Detach left the target suspended"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        fs::read_to_string(tmp.path().join("resumed"))
            .unwrap()
            .parse::<u64>()
            .is_ok()
    );
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_compiled_typescript_source_map() {
    // Output from TypeScript 6.0.3 targeting ES2022 CommonJS, with inline
    // sources and a separate map. Generated JS line 3 is source TS line 6.
    let tmp = tempfile::Builder::new()
        .prefix("TypeScript map ")
        .tempdir()
        .unwrap();
    let file = tmp.path().join("source.ts");
    let source = "interface Input {\n  count: number;\n}\n\nconst data: Input = { count: 21 };\nconst answer = data.count * 2;\nconsole.log('mapped', answer);\n";
    fs::write(&file, source).unwrap();
    fs::write(tmp.path().join("source.js"),"\"use strict\";\nconst data = { count: 21 };\nconst answer = data.count * 2;\nconsole.log('mapped', answer);\n//# sourceMappingURL=source.js.map").unwrap();
    fs::write(tmp.path().join("source.js.map"),json!({
        "version":3,"file":"source.js","sourceRoot":"","sources":["source.ts"],"names":[],
        "mappings":";AAIA,MAAM,IAAI,GAAU,EAAE,KAAK,EAAE,EAAE,EAAE,CAAC;AAClC,MAAM,MAAM,GAAG,IAAI,CAAC,KAAK,GAAG,CAAC,CAAC;AAC9B,OAAO,CAAC,GAAG,CAAC,QAAQ,EAAE,MAAM,CAAC,CAAC",
        "sourcesContent":[source]
    }).to_string()).unwrap();
    let config = config::open_or_create(tmp.path(), Some(&file)).unwrap();
    fs::write(
        config,
        json!({"version":"0.2.0","configurations":[{
            "type":"node","request":"launch","name":"Compiled TypeScript",
            "program":"${workspaceFolder}/source.js","outFiles":["${workspaceFolder}/*.js"]
        }]})
        .to_string(),
    )
    .unwrap();
    let launch = config::load(tmp.path(), Some(&file)).unwrap()[0]
        .resolve(&[])
        .unwrap();
    assert_eq!(launch.arguments["sourceMaps"], true);
    assert_eq!(
        launch.arguments["runtimeSourcemapPausePatterns"][0],
        url::Url::from_file_path(tmp.path().join("source.js"))
            .unwrap()
            .as_str()
    );
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    Arc::make_mut(points.entry(file.clone()).or_default()).insert(5, Point::new());
    let mut session = Session::new(launch, &ctx).unwrap();
    session.add_watch("data.count").unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        let target = s.focused();
        target.paused()
            && target.frames.first().is_some_and(|f| f.row == 5)
            && target.watches.first().is_some_and(|w| {
                w.result
                    .as_ref()
                    .is_some_and(|r| r.as_ref().is_ok_and(|v| v.value == "21"))
            })
    });
    let target = session.focused();
    assert_eq!(
        target.frames[0]
            .file
            .as_ref()
            .unwrap()
            .canonicalize()
            .unwrap(),
        file.canonicalize().unwrap()
    );
    assert!(points[&file][&5].verified);
    session.control(Command::StepOver).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        let target = s.focused();
        target.frames.first().is_some_and(|f| f.row == 6) && !target.scopes.is_empty()
    });
    let target = session.focused_mut();
    let module = target.scopes[0].reference;
    // Standalone js-debug marks module scopes as expensive. Expanding one
    // should populate its values without requesting the entire global scope.
    target.expand(module, false).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.focused()
            .variables
            .get(&module)
            .is_some_and(|items| items.iter().any(|v| v.name == "answer" && v.value == "42"))
    });
    session.control(Command::Start).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| !s.active());
    assert!(
        session
            .console
            .lines
            .iter()
            .any(|line| line.text.contains("mapped 42"))
    );
}

#[test]
#[ignore = "Set OXIDE_JS_DEBUG_SERVER to the staged Microsoft dapDebugServer.js and provide Node 24.12+"]
fn real_js_debug_workspace_close_reaps_launch() {
    // Drop the session without calling Stop or polling another UI frame.
    // The test program would write a marker and exit if it survived closing.
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("closing.cjs");
    fs::write(
        &file,
        r#"const fs = require('node:fs');
console.log('running-fixture');
const deadline = Date.now() + 12000;
const timer = setInterval(() => {
  if (fs.existsSync('may-finish')) {
    fs.writeFileSync('escaped', 'alive');
    clearInterval(timer);
  } else if (Date.now() >= deadline) {
    clearInterval(timer);
  }
}, 30);
"#,
    )
    .unwrap();
    let config = config::load(tmp.path(), Some(&file)).unwrap();
    let ctx = Context::default();
    let mut points = Breakpoints::new();
    let mut session = Session::new(config[0].resolve(&[]).unwrap(), &ctx).unwrap();
    wait_until(&ctx, &mut session, &mut points, |s| {
        s.console
            .lines
            .iter()
            .any(|r| r.text.contains("running-fixture"))
    });
    let started = Instant::now();
    drop(session);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "Supervisor shutdown exceeded the bound"
    );
    fs::write(tmp.path().join("may-finish"), "ok").unwrap();
    thread::sleep(Duration::from_millis(450));
    assert!(
        !tmp.path().join("escaped").exists(),
        "Workspace close left a launched Node process running"
    );
}
