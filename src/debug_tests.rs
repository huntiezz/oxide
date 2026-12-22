use super::*;
use super::session::{Channel,Phase,Session};
use serde_json::json;
use std::io::Cursor;
use std::thread;

#[test]
fn transport_frames_unicode_by_byte_and_rejects_malformed_headers(){
    let first=json!({"name":"Æ · 🦀","seq":13});
    let next=json!({"type":"event","event":"terminated"});
    let mut buffer=Vec::new();
    wire::write_frame(&mut buffer,&first).unwrap();
    wire::write_frame(&mut buffer,&next).unwrap();
    let mut reader=Cursor::new(buffer);
    assert_eq!(wire::read_frame(&mut reader).unwrap().unwrap(),first);
    assert_eq!(wire::read_frame(&mut reader).unwrap().unwrap(),next);
    assert!(wire::read_frame(&mut reader).unwrap().is_none());
    for corrupt in ["Bad\r\n\r\n","Content-Length: 8\r\n\r\n{}","Content-Length: 999999999\r\n\r\n",
        "Content-Length: 2\r\ncontent-length: 2\r\n\r\n{}"]{
        assert!(wire::read_frame(&mut Cursor::new(corrupt.as_bytes())).is_err());
    }
}

#[test]
fn launch_json_supports_jsonc_platform_overrides_and_file_variables(){
    let tmp=tempfile::tempdir().unwrap();
    let file=tmp.path().join("two words.rs");
    let path=config::open_or_create(tmp.path(),Some(&file)).unwrap();
    let command=std::env::current_exe().unwrap();
    let platform=if cfg!(windows){"windows"}else if cfg!(target_os="macos"){"osx"}else{"linux"};
    let row=json!({"name":"Probe","type":"fixture","request":"launch","program":"${file}",
        "cwd":"${workspaceFolder}","args":["${relativeFile}","${fileBasenameNoExtension}"],
        "oxideAdapter":{"program":command,"args":["--stdio","a & b"]},(platform):{"stopOnEntry":true}});
    fs::write(&path,format!("{{ // test\n\"configurations\": [{row},],}}")).unwrap();
    let cfg=config::load(tmp.path(),Some(&file)).unwrap();
    let launch=cfg[0].resolve(&[]).unwrap();
    assert_eq!(launch.program,command);
    assert_eq!(launch.args,["--stdio","a & b"]);
    assert_eq!(launch.arguments["stopOnEntry"],true);
    assert_eq!(launch.arguments["program"],json!(file));
    assert_eq!(launch.arguments["args"],json!(["two words.rs","two words"]));
    assert!(launch.arguments.get("oxideAdapter").is_none());
    let before=fs::read(&path).unwrap();
    config::open_or_create(tmp.path(),None).unwrap();
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn debugger_programs_stay_inside_extension_and_commands_are_never_expanded(){
    let tmp=tempfile::tempdir().unwrap();
    let path=config::open_or_create(tmp.path(),None).unwrap();
    let row=json!({"name":"Probe","type":"extension","request":"launch","program":"${file}"});
    let outside=std::env::current_exe().unwrap();
    fs::write(&path,json!({"configurations":[row]}).to_string()).unwrap();
    let configs=config::load(tmp.path(),Some(&outside)).unwrap();
    for program in ["../escape.exe",outside.to_str().unwrap(),"missing.exe"]{
        assert!(configs[0].resolve(&[(tmp.path().to_owned(),json!({"type":"extension","program":program}))]).is_err());
    }
    let mut config=row;
    config["program"]=json!("${command:some.foreignCommand}");
    config["oxideAdapter"]=json!({"program":outside});
    fs::write(&path,json!({"configurations":[config]}).to_string()).unwrap();
    assert!(config::load(tmp.path(),Some(&outside)).unwrap()[0].resolve(&[]).is_err());
}

#[test]
fn gutter_snapshots_are_stable_across_updates(){
    let path=PathBuf::from("a.py");
    let mut state=State::default();
    let lines=state.breakpoints.entry(path.clone()).or_default();
    Arc::make_mut(lines).insert(8,Point::new());
    let old=state.gutter(&path);
    Arc::make_mut(state.breakpoints.get_mut(&path).unwrap()).get_mut(&8).unwrap().verified=false;
    assert_eq!(old.marker(8),Some(true));
    assert_eq!(state.gutter(&path).marker(8),Some(false));
    assert_eq!(state.gutter(Path::new("other.py")).marker(8),None);
}

#[test]
fn console_retains_only_recent_output(){
    let mut output=session::Console::default();
    for i in 0..4000{output.add(Channel::Output,&format!("Line {i}"));}
    assert_eq!(output.lines.len(),2500);
    assert_eq!(output.lines.back().unwrap().text,"Line 3999");
    output.clear();
    assert!(output.lines.is_empty());
}

fn wait_until(ctx:&Context,session:&mut Session,breakpoints:&mut Breakpoints,predicate:impl Fn(&Session)->bool){
    let end=Instant::now()+Duration::from_secs(22);
    loop{
        session.poll(ctx,breakpoints);
        if predicate(session){return}
        if Instant::now()>=end||!session.active(){
            panic!("Unexpected debugger state {:?} · {} · {:?}",session.phase,session.reason,
                session.console.lines.iter().map(|line|line.text.as_str()).collect::<Vec<_>>());
        }
        thread::sleep(Duration::from_millis(8));
    }
}

fn launch_python(root:&Path,source:&Path)->config::Launch{
    let python=PathBuf::from(std::env::var_os("OXIDE_TEST_DEBUGPY").expect("Provide an absolute Python with debugpy installed."));
    assert!(python.is_absolute()&&python.is_file());
    let config=config::open_or_create(root,Some(source)).unwrap();
    fs::write(config,json!({"version":"0.2.0","configurations":[{"type":"debugpy","request":"launch","name":"Real Python",
        "python":python,"program":"${file}","cwd":"${workspaceFolder}","console":"internalConsole",
        "subProcess":false,"justMyCode":true
    }]}).to_string()).unwrap();
    config::load(root,Some(source)).unwrap()[0].resolve(&[]).unwrap()
}

#[test]
#[ignore="Set OXIDE_TEST_DEBUGPY to an isolated interpreter with debugpy installed"]
fn real_debugpy_breakpoints_frames_variables_evaluation_and_steps(){
    let tmp=tempfile::tempdir().unwrap();
    let file=tmp.path().join("debug target.py");
    fs::write(&file,"def scale(value):\n    scaled = value * 2\n    return scaled\nnumber = 21\nanswer = scale(number)\nprint(answer)\n").unwrap();
    let ctx=Context::default();
    let mut points=Breakpoints::new();
    Arc::make_mut(points.entry(file.clone()).or_default()).insert(4,Point::new());
    let mut session=Session::new(launch_python(tmp.path(),&file),&ctx).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.paused()&&s.variables.values().flatten().any(|v|v.name=="number"&&v.value=="21"));
    assert!(points[&file][&4].verified);
    assert_eq!(session.frames[0].row,4);
    assert!(!session.threads.is_empty()&&!session.scopes.is_empty());
    assert!(session.frames[0].file.as_ref().is_some_and(|p|p.canonicalize().ok()==file.canonicalize().ok()));
    session.evaluate("number + 1").unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.console.lines.iter().any(|v|v.channel==Channel::Value&&v.text.trim()=="22"));
    session.control(Command::StepInto).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.frames.first().is_some_and(|f|f.row==1)&&s.frames.len()>=2);
    let caller=session.frames[1].id;
    let callee=session.frames[0].id;
    session.select_frame(caller).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.frame_id==Some(caller)&&s.variables.values().flatten().any(|v|v.name=="number"));
    session.select_frame(callee).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.frame_id==Some(callee)&&s.variables.values().flatten().any(|v|v.name=="value"));
    session.control(Command::StepOver).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.variables.values().flatten().any(|v|v.name=="scaled"&&v.value=="42"));
    assert_eq!(session.frames[0].row,2);
    session.control(Command::StepOut).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.paused()&&s.frames.len()==1&&s.frames[0].row>=4);
    points.remove(&file);
    session.sync_points(&file,&mut points).unwrap();
    session.control(Command::Start).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.phase==Phase::Finished);
    assert_eq!(session.exit_code,Some(0));
    assert!(session.console.lines.iter().any(|row|row.channel==Channel::Output&&row.text.trim()=="42"));
    assert!(session.location.is_none());
}

#[test]
#[ignore="Set OXIDE_TEST_DEBUGPY to an isolated interpreter with debugpy installed"]
fn real_debugpy_pause_and_stop(){
    let tmp=tempfile::tempdir().unwrap();
    let file=tmp.path().join("loop.py");
    fs::write(&file,"import time\nprint('ready', flush=True)\nfor i in range(500):\n    time.sleep(0.03)\n").unwrap();
    let ctx=Context::default();
    let mut points=Breakpoints::new();
    let mut session=Session::new(launch_python(tmp.path(),&file),&ctx).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.phase==Phase::Running&&s.console.lines.iter().any(|row|row.text.contains("ready")));
    session.control(Command::Pause).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.paused()&&!s.frames.is_empty());
    session.control(Command::Stop).unwrap();
    wait_until(&ctx,&mut session,&mut points,|s|s.phase==Phase::Finished);
    assert!(session.frames.is_empty());
}
