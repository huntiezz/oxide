use super::*;
use std::sync::atomic::AtomicBool;
use std::thread;

const NODE_SUITE: &str = r#"const {test, it, describe} = require('node:test');
const fs = require('node:fs');
const assert = require('node:assert/strict');
test('plain case', () => { fs.appendFileSync('selected', 'plain\n'); assert.equal(6*7,42); });
test.skip('skipped', () => {});
describe('inner', () => {
    it('nested case', () => { fs.appendFileSync('selected', 'nested\n'); assert.equal(1,2); });
    it('passing [args] (42)', () => { fs.appendFileSync('selected', 'passing\n'); assert.equal(1,1); });
});
"#;

fn temporary() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("oxide testing ")
        .tempdir()
        .unwrap()
}
fn rust_project(root: &Path) -> PathBuf {
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("Cargo.toml"),"[package]\nname=\"oxide_test_fixture\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n").unwrap();
    let file = root.join("src/lib.rs");
    fs::write(
        &file,
        r##"
// #[test] fn hidden() {}
const SAMPLE:&str = r#"#[test] fn sample() {}"#;
#[cfg(test)]
mod numbers {
    #[test] fn addition(){assert_eq!(1+1,2);}
    #[ignore="explicit only"]
    #[test] fn pending(){assert!(true);}
    mod details {
        #[test]
        fn failure(){assert_eq!(2*2,5,"mismatch");}
    }
}
"##,
    )
    .unwrap();
    file
}
#[test]
fn discovery_ignores_comments_strings_unrelated_frameworks_and_paths() {
    let tmp = temporary();
    let outside = temporary();
    let root = tmp.path();
    let js = root.join("unit.test.cjs");
    fs::write(&js,format!("{NODE_SUITE}\n// test('disabled',noop);\nconst t=\"test('example')\";\n/abc/.test('thing');\n")).unwrap();
    let alias = root.join("uses_alias.mts");
    fs::write(
        &alias,
        "import { it as check } from 'node:test';\ncheck('alias',()=>{});\n",
    )
    .unwrap();
    let rust = rust_project(root);
    let unrelated = root.join("jest.test.js");
    fs::write(&unrelated, "test('unexpected', noop);").unwrap();
    let ext = outside.path().join("foreign.test.js");
    fs::write(&ext, NODE_SUITE).unwrap();
    let result = discovery::discover(
        &[rust, js.clone(), alias, unrelated, ext, js],
        &[root.to_owned()],
        &AtomicBool::new(false),
    );
    assert_eq!(result.files.len(), 3);
    let names: HashSet<_> = result
        .files
        .iter()
        .flat_map(|u| u.cases.iter().map(|case| case.name.as_str()))
        .collect();
    assert_eq!(
        names,
        HashSet::from([
            "numbers::addition",
            "numbers::pending",
            "numbers::details::failure",
            "plain case",
            "skipped",
            "inner nested case",
            "inner passing [args] (42)",
            "alias"
        ])
    );
    assert!(!root.join("selected").exists());
    assert!(!root.join("target").exists());
    assert!(!root.join("Cargo.lock").exists());
}
#[test]
fn extension_tree_and_profile_actions_use_session_keys_and_combined_file_selection() {
    let tmp = temporary();
    let file = tmp.path().join("cases.py");
    let mut s = State::default();
    s.receive(&json!({"action":"snapshot","controllers":[{"key":77,"id":"example","label":"Example","profiles":[
        {"key":1,"kind":1,"label":"Run","isDefault":true},
        {"key":2,"kind":2,"label":"Debug","tag":"fast"},
        {"key":3,"kind":3,"label":"Coverage","continuous":true}],
        "items":[{"key":10,"label":"alpha","path":file,"line":1,"status":"Passed"},
            {"key":11,"label":"beta","path":file,"line":5,"tags":["fast"],"status":"Failed","duration":12.5,"message":"Expected 2"},
            {"key":12,"label":"other","path":tmp.path().join("else.py"),"line":5},
            {"key":13,"parent":14,"label":"cycle"},{"key":14,"parent":13,"label":"cycle"}]}]}));
    s.rebuild();
    assert_eq!(s.rows.len(), 3);
    assert_eq!((s.totals.passed, s.totals.failed), (1, 1));
    let run = s.plan(&Request::new(Scope::File(file.clone()), 1)).unwrap();
    assert_eq!(run.host[0]["items"], json!([10, 11]));
    assert_eq!(run.host[0]["controller"], 77);
    let debug = s
        .plan(&Request::new(Scope::Cursor(file.clone(), 6), 2))
        .unwrap();
    assert_eq!(debug.host[0]["items"], json!([11]));
    assert_eq!(debug.host[0]["profile"], 2);
    assert!(s.plan(&Request::new(Scope::File(file), 2)).is_err());
    let mut coverage = Request::new(Scope::Failed, 3);
    coverage.continuous = true;
    let coverage = s.plan(&coverage).unwrap();
    assert_eq!(coverage.host[0]["items"], json!([11]));
    assert_eq!(coverage.host[0]["continuous"], true);
    s.filter = "@failed, @fast".into();
    s.rebuild();
    assert_eq!(s.rows.len(), 1);
    assert_eq!(s.rows[0].label, "beta");
    s.receive(&json!({"action":"output","text":"⚙".repeat(220_000)}));
    assert!(s.output.len() <= 256 * 1024);
    s.last = run.ids;
    s.receive(&json!({"action":"snapshot","controllers":[]}));
    assert!(s.plan(&Request::new(Scope::Last, 1)).is_err());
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
        let mut work = Self { app, ctx };
        work.frame(vec![]);
        work.frame(vec![]);
        work
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        if self.app.extensions.running() {
            self.app.extension_tick(&self.ctx);
        }
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 780.))),
            events,
            focused: true,
            ..Default::default()
        };
        self.ctx.run(raw, |ctx| self.app.render(ctx))
    }
    fn command(&mut self, action: Action) {
        self.app.action(&self.ctx, action);
        self.frame(vec![]);
    }
    fn until(&mut self, ready: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !ready(&self.app) {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "No expected test event. {:?} {:?}",
                self.app.testing.error,
                self.app
                    .testing
                    .output
                    .chars()
                    .rev()
                    .take(1100)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            );
            self.frame(vec![]);
            thread::sleep(Duration::from_millis(12));
        }
    }
    fn key(&mut self, key: Key, mods: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                modifiers: mods,
                physical_key: Some(key),
                pressed,
                repeat: false,
            }]);
        }
    }
    fn click(&mut self, label: &str) {
        self.frame(vec![]);
        let output = self.frame(vec![]);
        let pos = output
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing UI label {label}"));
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
    fn finish(&mut self) {
        self.until(|a| {
            a.testing.pending.is_none() && !a.testing.running() && a.testing.scan.is_none()
        });
        assert_eq!(self.app.testing.error, None);
    }
}
#[test]
fn restricted_testing_view_and_chords_never_execute_workspace_code() {
    let tmp = temporary();
    let file = tmp.path().join("suite.test.cjs");
    fs::write(&file, NODE_SUITE).unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.app.set_trust(false);
    w.command(Action::Testing);
    assert!(w.app.sidebar && w.app.side == Side::Testing);
    w.key(Key::Semicolon, Modifiers::COMMAND);
    w.key(Key::A, Modifiers::NONE);
    assert!(w.app.trust_dialog);
    assert!(
        w.app.testing.pending.is_none() && w.app.testing.scan.is_none() && !w.app.testing.running()
    );
    assert!(!tmp.path().join("selected").exists());
}

#[test]
#[ignore = "Uses a local Node.js 24 runtime and temporary node:test fixtures"]
fn real_test_explorer_node_individual_file_failure_and_coverage() {
    let tmp = temporary();
    let file = tmp.path().join("suite test.cjs");
    fs::write(&file, NODE_SUITE).unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.command(Action::Testing);
    w.until(|a| a.testing.totals.all == 4);
    assert!(!tmp.path().join("selected").exists());
    w.app.doc_mut().go(7, 3);
    w.key(Key::Semicolon, Modifiers::COMMAND);
    w.key(Key::C, Modifiers::NONE);
    w.finish();
    assert_eq!(
        fs::read_to_string(tmp.path().join("selected")).unwrap(),
        "passing\n"
    );
    assert_eq!(w.app.testing.totals.passed, 1);
    assert_eq!(w.app.panel.tab, panel::Tab::Tests);
    w.command(Action::TestRunFile);
    w.finish();
    let counts = w.app.testing.totals;
    assert_eq!(
        (counts.passed, counts.skipped, counts.failed),
        (2, 1, 1),
        "{}",
        w.app.testing.output
    );
    let id = w.app.testing.recent_failures[0];
    let failure = w
        .app
        .testing
        .controller(id.source)
        .unwrap()
        .item(id.item.unwrap())
        .unwrap();
    assert!(
        failure
            .message
            .as_ref()
            .is_some_and(|m| m.contains("strictly equal"))
    );
    assert!(failure.duration.is_some());
    let first = fs::read_to_string(tmp.path().join("selected")).unwrap();
    w.command(Action::TestFailed);
    w.finish();
    w.command(Action::TestRerun);
    w.finish();
    assert_eq!(
        fs::read_to_string(tmp.path().join("selected")).unwrap(),
        format!("{first}nested\nnested\n")
    );
    w.command(Action::TestCoverageFile);
    w.finish();
    assert!(w.app.testing.output.contains("coverage report"));
    w.command(Action::TestClear);
    assert_eq!(w.app.testing.totals.completed(), 0);
    assert!(w.app.testing.output.is_empty());
}
#[test]
#[ignore = "Uses the staged Microsoft js-debug adapter and Node.js 24"]
fn real_test_explorer_debug_profile_uses_review_and_selected_test() {
    let tmp = temporary();
    let file = tmp.path().join("suite.test.cjs");
    fs::write(&file, NODE_SUITE).unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.app.doc_mut().go(3, 3);
    w.command(Action::TestDebugCursor);
    w.until(|a| a.debug.modal());
    assert!(!tmp.path().join("selected").exists() && !w.app.debug.active());
    w.click("Start Debugging");
    w.until(|a| !a.debug.active() && !a.debug.modal());
    assert_eq!(
        fs::read_to_string(tmp.path().join("selected")).unwrap(),
        "plain\n"
    );
}
#[test]
#[ignore = "Launches local Cargo in a temporary dependency-free crate"]
fn real_test_explorer_cargo_discovers_nested_ignored_and_failed_tests() {
    let tmp = temporary();
    let file = rust_project(tmp.path());
    let mut w = Workbench::new(tmp.path(), &file);
    w.command(Action::TestRunFile);
    w.finish();
    let counts = w.app.testing.totals;
    assert_eq!(
        (counts.passed, counts.skipped, counts.failed),
        (1, 1, 1),
        "{}",
        w.app.testing.output
    );
    let id = w.app.testing.recent_failures[0];
    let failure = w
        .app
        .testing
        .controller(id.source)
        .unwrap()
        .item(id.item.unwrap())
        .unwrap();
    assert!(
        failure
            .message
            .as_ref()
            .is_some_and(|m| m.contains("mismatch"))
    );
    let ignored = w
        .app
        .testing
        .rows
        .iter()
        .find(|r| r.label == "pending")
        .unwrap()
        .id;
    w.app
        .test_queue(&w.ctx, Request::new(Scope::Item(ignored), 1));
    w.finish();
    assert!(
        w.app
            .testing
            .output
            .contains("test numbers::pending ... ok")
    );
    assert_eq!(w.app.testing.totals.passed, 2);
}
#[test]
#[ignore = "Starts and cancels an isolated local Node.js process"]
fn real_test_explorer_cancellation_and_workspace_revocation_stop_children() {
    for revoke in [false, true] {
        let tmp = temporary();
        let file = tmp.path().join("long.test.cjs");
        fs::write(
            &file,
            r#"const {test}=require('node:test');
const fs=require('node:fs');
test('long lived',async()=>{
  fs.writeFileSync('running','ready');
  await new Promise(resolve=>setTimeout(resolve,2200));
  fs.writeFileSync('escaped','alive');
});
"#,
        )
        .unwrap();
        let mut w = Workbench::new(tmp.path(), &file);
        w.command(Action::TestRunAll);
        w.until(|_| tmp.path().join("running").is_file());
        if revoke {
            w.app.set_trust(false);
        } else {
            w.command(Action::TestCancel);
        }
        w.finish();
        thread::sleep(Duration::from_millis(2400));
        assert!(!tmp.path().join("escaped").exists());
        if revoke {
            assert!(w.app.testing.native.files.is_empty() && !w.app.testing.watching);
        } else {
            assert_eq!(w.app.testing.totals.skipped, 1);
        }
    }
}
#[test]
#[ignore = "Uses a local Node.js extension host and temporary VS Code extension"]
fn real_test_explorer_extension_profiles_tree_and_results() {
    let tmp = temporary();
    let root = tmp.path().join("workspace");
    fs::create_dir(&root).unwrap();
    let file = root.join("sample.py");
    fs::write(&file, "# first\n# second\n").unwrap();
    let extension = tmp.path().join("testing-extension");
    fs::create_dir(&extension).unwrap();
    fs::write(
        extension.join("package.json"),
        json!({"name":"test-bridge","publisher":"oxide-tests","version":"0.0.1",
        "main":"index.js","engines":{"vscode":"*"},"activationEvents":["onTest"]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        extension.join("index.js"),
        r#"
const v = require('vscode');
exports.activate = context => {
    const controller = v.tests.createTestController('demo', 'Unit Tests');
    context.subscriptions.push(controller);
    const uri = v.Uri.joinPath(v.workspace.workspaceFolders[0].uri, 'sample.py');
    for (const [n, label] of ['alpha','beta'].entries()) {
        const item = controller.createTestItem(label,label,uri);
        item.range = new v.Range(n,0,n,5);
        controller.items.add(item);
    }
    for (const kind of [1,2,3]) controller.createRunProfile('Profile '+kind, kind, request=>{
        const run=controller.createTestRun(request,'From extension');
        const items=request.include || [];
        run.appendOutput('profile '+kind+' '+items.map(item=>item.label).join(',')+'\r\n');
        for(const item of items){
            run.started(item);
            if(item.label==='alpha') run.passed(item,4);
            else run.failed(item,new v.TestMessage('bad sample'),12);
        }
        run.end();
    }, true);
};
"#,
    )
    .unwrap();
    let mut w = Workbench::new(&root, &file);
    w.app.extensions.start_test_host(
        &w.ctx,
        &root,
        &tmp.path().join("storage"),
        vec![json!({"id":"oxide-tests.test-bridge","dir":extension})],
    );
    w.until(|a| a.extensions.ready && a.extensions.has_tests());
    assert!(w.app.testing.controllers.is_empty());
    w.command(Action::Testing);
    w.until(|a| a.testing.totals.all == 2);
    assert_eq!(w.app.testing.controllers[0].profiles.len(), 3);
    w.command(Action::TestRunFile);
    w.until(|a| a.testing.totals.failed == 1 && a.testing.totals.passed == 1);
    w.finish();
    assert!(
        w.app.testing.output.contains("profile 1 alpha,beta"),
        "{}",
        w.app.testing.output
    );
    w.app.doc_mut().go(1, 1);
    w.command(Action::TestDebugCursor);
    w.until(|a| a.testing.output.contains("profile 2 beta"));
    w.finish();
    w.command(Action::TestCoverageFile);
    w.until(|a| a.testing.output.contains("profile 3 alpha,beta"));
    w.finish();
    w.command(Action::TestClear);
    w.until(|a| a.testing.totals.completed() == 0);
    w.app.set_trust(false);
    assert!(w.app.testing.controllers.is_empty() && !w.app.extensions.running());
}

#[test]
fn tagged_profiles_expand_a_file_without_running_unrelated_items() {
    let mut state = State::default();
    let file = PathBuf::from("src/example.ts");
    state.receive(&json!({"action":"snapshot","controllers":[{
        "key":4,"label":"Unit Tests","profiles":[{"key":30,"kind":1,"tag":"a"},{"key":31,"kind":1,"tag":"b"}],
        "items":[{"key":5,"label":"file","path":file},{"key":6,"label":"alpha","parent":5,"tags":["a"]},
            {"key":7,"label":"beta","parent":5,"tags":["b"]},{"key":8,"label":"gamma","parent":5,"tags":["a"]},
            {"key":9,"label":"other","path":"src/other.ts","tags":["a"]}]
    }]}));
    let plan = state.plan(&Request::new(Scope::File(file), 1)).unwrap();
    assert_eq!(plan.host.len(), 2);
    assert_eq!(plan.host[0]["items"], json!([6, 8]));
    assert_eq!(plan.host[1]["items"], json!([7]));
    assert_eq!(plan.host[0]["profile"], 30);
    assert_eq!(plan.host[1]["profile"], 31);
}

#[test]
fn testing_ui_selects_source_and_collapses_without_starting_a_run() {
    let tmp = temporary();
    let file = tmp.path().join("suite.test.cjs");
    fs::write(&file, NODE_SUITE).unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.command(Action::Testing);
    w.until(|a| a.testing.totals.all == 4);
    w.click("passing [args] (42)");
    assert_eq!(w.app.doc().b.row_col(w.app.doc().b.primary().head).0, 7);
    assert!(w.app.testing.selected.is_some());
    let suite_id = w
        .app
        .testing
        .rows
        .iter()
        .find(|r| r.label == "inner")
        .unwrap()
        .id;
    w.app
        .test_click(&w.ctx, super::view::Click::Toggle(suite_id));
    w.frame(vec![]);
    assert!(!w.app.testing.rows.iter().any(|r| r.label == "nested case"));
    w.app
        .test_click(&w.ctx, super::view::Click::Toggle(suite_id));
    w.frame(vec![]);
    assert!(w.app.testing.rows.iter().any(|r| r.label == "nested case"));
    assert!(!tmp.path().join("selected").exists());
    assert!(w.app.testing.run.is_none() && w.app.testing.pending.is_none());
}

#[test]
#[ignore = "Uses a local Node.js 24 runtime and temporary node:test fixtures"]
fn real_test_explorer_inline_button_selects_one_test_and_preserves_history() {
    let tmp = temporary();
    let file = tmp.path().join("fixtures.test.cjs");
    fs::write(&file, NODE_SUITE).unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.command(Action::Testing);
    w.until(|a| a.testing.totals.all == 4);
    w.click("plain case");
    assert!(!tmp.path().join("selected").exists());
    w.click("\u{eb2c}");
    w.finish();
    assert_eq!(
        fs::read_to_string(tmp.path().join("selected")).unwrap(),
        "plain\n"
    );
    w.command(Action::TestRunAll);
    w.finish();
    assert!(w.app.testing.history.has_previous_for_test());
    w.command(Action::TestClear);
    assert!(!w.app.testing.history.has_previous_for_test());
}

#[test]
#[ignore = "Uses a local Cargo toolchain in a temporary dependency-free crate"]
fn real_test_explorer_follows_explicit_rust_module_paths() {
    let tmp = temporary();
    let source = rust_project(tmp.path());
    fs::write(source, "#[path=\"calculation.rs\"]\nmod math;\n").unwrap();
    fs::write(
        tmp.path().join("src/calculation.rs"),
        "#[cfg(test)]\n#[path=\"calculation_tests.rs\"]\nmod checks;\n",
    )
    .unwrap();
    let file = tmp.path().join("src/calculation_tests.rs");
    fs::write(&file, "#[test]\nfn actual_name(){assert_eq!(3+4,7);}\n").unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.command(Action::TestRunFile);
    w.finish();
    assert_eq!(w.app.testing.totals.passed, 1, "{}", w.app.testing.output);
    assert!(
        w.app
            .testing
            .output
            .contains("test math::checks::actual_name ... ok")
    );
}

#[test]
fn save_invalidates_native_tests_without_running_them() {
    let tmp = temporary();
    let file = tmp.path().join("suite.test.cjs");
    fs::write(&file, NODE_SUITE).unwrap();
    let mut w = Workbench::new(tmp.path(), &file);
    w.command(Action::Testing);
    w.until(|a| a.testing.totals.all == 4);
    let case = w.app.testing.native.files[0].cases[0].key;
    let controller = &mut w.app.testing.native.controllers[0];
    controller.item_mut(case).unwrap().status = Status::Passed;
    let end = w.app.doc().b.rope.len_chars();
    w.app
        .doc_mut()
        .b
        .replace_range(end, end, "\ntest('new case',()=>{});\n");
    assert!(w.app.save_doc(w.app.current(), false));
    w.until(|a| a.testing.totals.all == 5);
    assert_eq!(w.app.testing.totals.passed, 0);
    assert!(!tmp.path().join("selected").exists());
}
#[test]
fn selecting_a_duplicate_name_never_launches_another_test() {
    let tmp = temporary();
    let file = tmp.path().join("duplicates.test.cjs");
    fs::write(
        &file,
        "const {test}=require('node:test');test('same',()=>{});test('same',()=>{});",
    )
    .unwrap();
    let native = discovery::discover(
        std::slice::from_ref(&file),
        &[tmp.path().to_owned()],
        &AtomicBool::new(false),
    );
    let case = native.files[0].cases[0].key;
    let s = State {
        native,
        ..Default::default()
    };
    let selected = Scope::Item(TestId::new(Source::Builtin(discovery::NODE), Some(case)));
    assert!(
        s.plan(&Request::new(selected, 1))
            .is_err_and(|e| e.contains("repeated"))
    );
    assert!(s.plan(&Request::new(Scope::File(file), 1)).is_ok());
}
