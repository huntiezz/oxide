use super::*;
use std::thread;

const SAMPLE: &str = r###"{
 "cells": [
  {"cell_type":"markdown","metadata":{"custom": 12345678901234567890123456},"id":"intro","source":["# Notes\n","**Example**"]},
  {"cell_type":"code","id":"calc","source":["a = 40\n","a + 2"],"execution_count":1,"metadata":{"tags":["example"]},"outputs":[{"output_type":"execute_result","data":{"text/plain":["42"],"text/html":"<b>42</b>"},"metadata":{},"execution_count":1}]},
  {"cell_type":"raw","id":"raw","source":"appendix","metadata":{}}
 ],
 "metadata":{"a":"{\"cells\":[]}","language_info":{"name":"python"},"kernelspec":{"name":"python3","language":"python","display_name":"Python 3"}},
 "nbformat":4, "nbformat_minor":5
}
"###;
fn source(s: &str) -> Doc {
    Doc::new("demo.ipynb".to_owned(), s, Some("demo.ipynb".into()))
}
#[test]
fn round_trip_preserves_unedited_cell_bytes_and_metadata() {
    let mut doc = source(SAMPLE);
    let mut model = Document::parse(&doc).unwrap();
    assert_eq!(model.cells.len(), 3);
    assert!(!model.commit(&mut doc).unwrap());
    assert_eq!(doc.b.text(), SAMPLE);
    model.cells[1].text = "π = '☕'\nπ".into();
    model.cells[1].edited();
    assert!(model.commit(&mut doc).unwrap());
    assert_eq!(
        doc.b.text(),
        SAMPLE.replace(r#"["a = 40\n","a + 2"]"#, r#"["π = '☕'\n","π"]"#)
    );
    let after = Document::parse(&doc).unwrap();
    assert_eq!(after.cells[1].text, "π = '☕'\nπ");
    assert_eq!(
        after.cells[1].data["outputs"][0]["data"]["text/html"],
        "<b>42</b>"
    );
    assert_eq!(after.cells[2].kind, Kind::Raw);
    doc.b.undo();
    assert_eq!(doc.b.text(), SAMPLE);
    assert!(!doc.dirty());
}
#[test]
fn restructure_insert_delete_move_convert_and_clear_group_undo() {
    let mut doc = source(SAMPLE);
    let mut book = Document::parse(&doc).unwrap();
    book.insert(1, Kind::Code).unwrap();
    book.move_to(1, 3);
    book.remove(2);
    assert!(book.cells[1].switch(Kind::Markdown).is_err());
    book.cells[1].clear();
    book.cells[1].switch(Kind::Markdown).unwrap();
    assert!(book.commit(&mut doc).unwrap());
    let mut model = Document::parse(&doc).unwrap();
    assert_eq!(model.cells[1].kind, Kind::Markdown);
    assert_eq!(model.cells[2].kind, Kind::Code);
    assert_eq!(model.cells[2].data["id"], model.cells[2].id);
    assert!(model.cells[1].data.get("outputs").is_none());
    model.cells[2].text = "x".into();
    model.cells[2].edited();
    model.commit(&mut doc).unwrap();
    assert_eq!(Document::parse(&doc).unwrap().cells[2].text, "x");
    doc.b.undo();
    doc.b.undo();
    assert_eq!(doc.b.text(), SAMPLE);
    doc.b.redo();
    assert_eq!(Document::parse(&doc).unwrap().cells.len(), 3);
}
#[test]
fn tolerant_of_old_without_ids_invalid_and_irregular_json() {
    for s in [
        "no",
        r#"{"nbformat":3,"worksheets":[]}"#,
        r#"{"nbformat":4,"cells":{},"metadata":{}}"#,
        r#"{"nbformat":4,"cells":[{"cell_type":"custom"}]}"#,
        r#"{"nbformat":4,"cells":[],"cells":[]}"#,
    ] {
        assert!(Document::parse(&source(s)).is_err());
    }
    let mut old = source(
        &SAMPLE
            .replace(r#""nbformat_minor":5"#, r#""nbformat_minor":1"#)
            .replace(r#""id":"intro","#, "")
            .replacen("},\n  {", "}, {", 1),
    );
    let mut book = Document::parse(&old).unwrap();
    book.cells[2].text = "尾声".into();
    book.cells[2].edited();
    book.commit(&mut old).unwrap();
    book.insert(1, Kind::Code).unwrap();
    book.commit(&mut old).unwrap();
    let result = Document::parse(&old).unwrap();
    assert!(result.cells[1].data.get("id").is_none());
    assert_eq!(result.cells[3].text, "尾声");
}
#[test]
#[ignore = "Uses a local test-only Jupyter Python installation"]
fn real_kernel_is_stateful_and_cancellable() {
    let root = tempfile::tempdir().unwrap();
    let python = PathBuf::from(std::env::var_os("OXIDE_TEST_JUPYTER").expect("OXIDE_TEST_JUPYTER"));
    let ctx = Context::default();
    let mut kernel = kernel::Session::spawn(&ctx, &python, root.path()).unwrap();
    let request = |ticket: u64, code: &str| json!({"ticket":ticket,"cells":[{"index":0,"id":"k","text":code}]});
    let until = |k: &mut kernel::Session, state: &str| {
        let start = Instant::now();
        loop {
            if let Some(value) = k.receive() {
                let reply = value.unwrap();
                assert_ne!(reply["action"], "failed", "{reply}");
                if reply["state"] == state || reply["action"] == state {
                    return reply;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(40));
            thread::sleep(Duration::from_millis(12));
        }
    };
    kernel
        .send(&request(1, "x=40\nprint('hello')\nx+2"))
        .unwrap();
    let data = until(&mut kernel, "complete");
    assert_eq!(data["outputs"][0]["text"], "hello\n");
    assert_eq!(data["outputs"][1]["data"]["text/plain"], "42");
    assert_eq!(data["executionOrder"], 1);
    kernel.send(&request(2, "x*3")).unwrap();
    let data = until(&mut kernel, "complete");
    assert_eq!(data["outputs"][0]["data"]["text/plain"], "120");
    assert_eq!(data["executionOrder"], 2);
    kernel.send(&request(3, "assert False, 'example'")).unwrap();
    let data = until(&mut kernel, "complete");
    assert_eq!(data["success"], false);
    assert_eq!(data["outputs"][0]["ename"], "AssertionError");
    kernel
        .send(&request(
            4,
            "import time, pathlib\ntime.sleep(1)\npathlib.Path('unexpected').touch()",
        ))
        .unwrap();
    until(&mut kernel, "running");
    drop(kernel);
    thread::sleep(Duration::from_millis(1200));
    assert!(!root.path().join("unexpected").exists());
}

struct Workbench {
    app: App,
    ctx: Context,
    temp: tempfile::TempDir,
    path: PathBuf,
}
impl Workbench {
    fn new(source: &str) -> Self {
        let ctx = Context::default();
        let temp = tempfile::Builder::new()
            .prefix("oxide notebook ")
            .tempdir()
            .unwrap();
        let path = temp.path().join("test.ipynb");
        fs::write(&path, source).unwrap();
        let mut app = App::new(&ctx, temp.path().into(), vec![path.clone()], None);
        app.prefs.auto_tools = false;
        app.visual_test = true;
        app.trusted = true;
        app.banner = false;
        let mut work = Self {
            app,
            ctx,
            temp,
            path,
        };
        work.frame(vec![]);
        work.frame(vec![]);
        work
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        if self.app.extensions.running() {
            self.app.extension_tick(&self.ctx);
        }
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            events,
            focused: true,
            ..Default::default()
        };
        self.ctx.run(raw, |ctx| self.app.render(ctx))
    }
    fn command(&mut self, a: Action) {
        self.app.action(&self.ctx, a);
        self.frame(vec![]);
    }
    fn book(&self) -> &Book {
        &self.app.notebooks.books[&self.path]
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
    fn until(&mut self, ready: impl Fn(&Book) -> bool) {
        let at = Instant::now();
        while !ready(self.book()) {
            assert!(
                at.elapsed() < Duration::from_secs(36),
                "Notebook event not received. Kernel {:?}, error {:?}, host {:?}, active {}",
                self.book().target,
                self.book().alert,
                self.book().host.pid,
                self.book().flight.is_some()
            );
            self.frame(vec![]);
            thread::sleep(Duration::from_millis(12));
        }
    }
    fn click(&mut self, text: &str) {
        self.frame(vec![]);
        let frame = self.frame(vec![]);
        let pos = frame
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing UI label {text}"));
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
fn visual_editor_and_text_fallback_never_run_code_automatically() {
    let mut w = Workbench::new(SAMPLE);
    assert!(w.app.active_notebook());
    assert_eq!(w.app.notebook_status(), Some((1, 3, false)));
    assert!(w.book().session.is_none() && w.book().flight.is_none() && !w.book().approved);
    w.command(Action::NotebookText);
    assert!(!w.app.active_notebook());
    assert!(w.app.notebooks.books.is_empty());
    assert_eq!(w.app.doc().b.text(), SAMPLE);
    w.command(Action::NotebookOpen);
    assert!(w.app.active_notebook());
    w.command(Action::NotebookNew);
    assert!(w.app.active_notebook() && w.app.doc().dirty());
    assert!(w.app.doc().path.is_none());
    w.command(Action::NotebookRun);
    assert!(!w.app.notebooks.modal());
    assert!(
        w.app
            .notebooks
            .books
            .values()
            .all(|b| b.flight.is_none() && b.session.is_none())
    );
    let mut bad = Workbench::new("{bad file");
    assert!(!bad.app.active_notebook());
    bad.command(Action::NotebookOpen);
    assert!(!bad.app.active_notebook());
    assert_eq!(bad.app.doc().b.text(), "{bad file");
}

#[test]
fn native_controls_edit_insert_save_and_undo_across_modes() {
    let mut w = Workbench::new(SAMPLE);
    w.click("Markdown");
    assert_eq!(w.book().selected, 1);
    assert_eq!(w.book().data.cells.len(), 4);
    w.frame(vec![Event::Text("## New café".into())]);
    assert_eq!(w.book().data.cells[1].text, "## New café");
    w.key(Key::Escape, Modifiers::NONE);
    w.key(Key::ArrowUp, Modifiers::ALT);
    assert_eq!(w.book().data.cells[0].text, "## New café");
    w.command(Action::NotebookToCode);
    assert_eq!(w.book().data.cells[0].kind, Kind::Code);
    w.command(Action::NotebookSplit);
    assert_eq!(w.book().data.cells.len(), 5);
    w.command(Action::Undo);
    assert_eq!(w.book().data.cells.len(), 4);
    w.command(Action::NotebookDelete);
    assert_eq!(w.book().data.cells.len(), 3);
    w.command(Action::Undo);
    w.command(Action::Save);
    let raw = fs::read_to_string(&w.path).unwrap();
    let local = Document::parse(&source(&raw)).unwrap();
    assert_eq!(local.cells.len(), 4);
    assert_eq!(local.cells[0].text, "## New café");
    assert!(raw.contains("12345678901234567890123456"));
    assert_eq!(
        local.cells[2].data["outputs"][0]["data"]["text/html"],
        "<b>42</b>"
    );
    assert!(!w.app.doc().dirty());
    w.command(Action::NotebookText);
    w.command(Action::Undo);
    w.command(Action::NotebookOpen);
    assert!(w.app.doc().dirty());
}

#[test]
fn restricted_and_outside_workspace_cannot_execute_notebook_or_extension() {
    let mut w = Workbench::new(SAMPLE);
    w.app.set_trust(false);
    w.frame(vec![]);
    w.command(Action::NotebookRunAll);
    assert!(w.app.trust_dialog);
    assert!(!w.app.notebooks.modal() && w.book().flight.is_none());
    w.app.trusted = true;
    w.app.trust_dialog = false;
    let outside = tempfile::tempdir().unwrap();
    let p = outside.path().join("external.ipynb");
    fs::write(&p, SAMPLE).unwrap();
    w.app.open(p.clone());
    w.command(Action::NotebookRunAll);
    assert!(!w.app.notebooks.modal());
    let alien = &w.app.notebooks.books[&p];
    assert!(alien.session.is_none() && alien.flight.is_none());
    assert!(
        alien
            .alert
            .as_deref()
            .is_some_and(|s| s.contains("trusted"))
    );
}

#[test]
fn output_conversion_keeps_binary_json_and_error_data_inert() {
    let mut doc = Document::parse(&source(SAMPLE)).unwrap();
    doc.cells[1].output(vec![
       json!({"output_type":"stream","name":"stderr","text":["one","\ntwo"]}),
       json!({"output_type":"display_data","metadata":{"foo":true},"data":{"text/html":"<script>blocked()</script>",
          "application/json":{"a":42},"image/png":"iVBORw0KGgo="}}),
       json!({"output_type":"error","ename":"TypeError","evalue":"test","traceback":["foo","bar"]}),
    ],Some(7));
    let wire = host::output_list(&doc.cells[1]);
    let restored = host::from_outputs(&Value::Array(wire)).unwrap();
    assert_eq!(restored[0]["text"], "one\ntwo");
    assert_eq!(restored[1]["metadata"]["foo"], true);
    assert_eq!(restored[1]["data"]["image/png"], "iVBORw0KGgo=");
    assert_eq!(restored[1]["data"]["application/json"]["a"], 42);
    assert_eq!(restored[2]["traceback"], json!(["foo", "bar"]));
    assert!(
        host::from_outputs(&json!([{"items":[{"mime":"text/plain","data":"invalid bytes"}]}]))
            .is_err()
    );
}
#[test]
#[ignore = "Uses a local test-only Jupyter Python installation"]
fn real_notebook_review_shift_enter_run_all_and_save() {
    let mut w = Workbench::new(SAMPLE);
    let python = PathBuf::from(std::env::var_os("OXIDE_TEST_JUPYTER").expect("OXIDE_TEST_JUPYTER"));
    w.click("Run All");
    assert!(matches!(w.app.notebooks.dialog, Some(Dialog::Select(..))));
    assert!(w.book().session.is_none() && w.book().flight.is_none());
    w.click(&python.to_string_lossy());
    assert!(matches!(w.app.notebooks.dialog, Some(Dialog::Review(..))));
    assert!(w.book().session.is_none());
    w.click("Run Cells");
    assert!(w.book().flight.is_some());
    w.until(|book| book.flight.is_none());
    assert_eq!(w.book().alert, None);
    assert_eq!(w.book().data.cells[1].success, Some(true));
    assert_eq!(
        w.book().data.cells[1].data["outputs"][0]["data"]["text/plain"],
        "42"
    );
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.command(Action::NotebookEdit);
    let before = w.book().data.cells[1].text.clone();
    w.key(Key::Enter, Modifiers::SHIFT);
    w.until(|book| book.flight.is_none() && book.selected == 2);
    assert_eq!(w.book().data.cells[1].text, before);
    assert_eq!(w.book().data.cells[1].data["execution_count"], 2);
    w.command(Action::Save);
    let saved: Value = serde_json::from_slice(&fs::read(&w.path).unwrap()).unwrap();
    assert_eq!(saved["cells"][1]["execution_count"], 2);
    w.app.set_trust(false);
    w.frame(vec![]);
    assert!(w.book().session.is_none() && !w.book().approved);
}
#[test]
#[ignore = "Uses the real Node extension host with a local test controller"]
fn real_extension_notebook_selection_output_completion_and_cancellation() {
    let mut w = Workbench::new(SAMPLE);
    let dir = w.temp.path().join("extension");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("package.json"),json!({"publisher":"test","name":"nb","version":"1.0.0",
        "engines":{"vscode":"*"},"main":"./index.js","activationEvents":["onNotebook:jupyter-notebook"]}).to_string()).unwrap();
    fs::write(dir.join("index.js"),r#"
const v = require('vscode');
exports.activate = context => {
 const controller=v.notebooks.createNotebookController('native','jupyter-notebook','Scratch', async(cells,n,k)=>{
    const cell=cells[0];
    const e=k.createNotebookCellExecution(cell);
    e.executionOrder=7;
    e.start(Date.now());
    if (cell.document.getText().includes('keep running')) return;
    const text='ok ' + n.cellCount + ' ' + cell.document.languageId + ' ' + cell.index;
    await e.replaceOutput(new v.NotebookCellOutput([v.NotebookCellOutputItem.stdout(text)]));
    e.end(true, Date.now());
 });
 controller.supportedLanguages=['python'];
 context.subscriptions.push(controller);
};
"#).unwrap();
    w.app.extensions.start_test_host(
        &w.ctx,
        w.temp.path(),
        &w.temp.path().join("storage"),
        vec![json!({"id":"test.nb","dir":dir})],
    );
    w.until(|book| !book.host.controllers.is_empty());
    assert_eq!(w.book().host.controllers[0].label, "Scratch");
    w.command(Action::NotebookRunAll);
    w.click("Scratch");
    w.click("Run Cells");
    w.until(|book| book.flight.is_none());
    assert_eq!(w.book().alert, None);
    assert_eq!(
        w.book().data.cells[1].data["outputs"][0]["text"],
        "ok 3 python 1"
    );
    assert_eq!(w.book().data.cells[1].data["execution_count"], 7);
    w.command(Action::NotebookCode);
    w.frame(vec![Event::Text("keep running".into())]);
    w.frame(vec![]);
    w.command(Action::NotebookRun);
    w.until(|book| {
        book.flight
            .as_ref()
            .is_some_and(|job| !job.started.is_empty())
    });
    w.command(Action::NotebookStop);
    assert!(w.book().flight.is_none());
    w.command(Action::NotebookText);
    w.app.extensions.stop();
}

#[test]
fn interactive_code_cell_completions_indent_and_selection_use_no_kernel() {
    let mut w = Workbench::new(SAMPLE);
    w.app.prefs.suggest = true;
    w.command(Action::NotebookCode);
    w.frame(vec![]);
    w.frame(vec![Event::Text("pri".into())]);
    assert!(w.book().completions.is_some());
    w.key(Key::Tab, Modifiers::NONE);
    assert_eq!(w.book().data.cells[1].text, "print");
    w.frame(vec![Event::Text("(42)\nif True:".into())]);
    w.key(Key::Enter, Modifiers::NONE);
    assert!(
        w.book().data.cells[1].text.ends_with("True:\n    "),
        "{:?}",
        w.book().data.cells[1].text
    );
    w.key(Key::Tab, Modifiers::SHIFT);
    assert!(w.book().data.cells[1].text.ends_with("True:\n"));
    w.key(Key::Space, Modifiers::CTRL);
    assert!(w.book().completions.is_some());
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.book().completions.is_none());
    assert!(
        w.book().flight.is_none() && w.book().session.is_none() && w.app.notebooks.dialog.is_none()
    );
}

#[test]
fn source_patches_survive_unicode_output_rewrites_and_later_edits() {
    let mut doc = source(&SAMPLE.replace(
        r#""source":["a = 40\n","a + 2"]"#,
        r#""custom":"β","source":["a = 40\n","a + 2"]"#,
    ));
    let mut model = Document::parse(&doc).unwrap();
    let output = "☀".repeat(145000);
    model.cells[1].output(
        vec![json!({"output_type":"stream","name":"stdout","text":output})],
        Some(13),
    );
    model.commit(&mut doc).unwrap();
    for i in 1..16 {
        let s = format!("値 = {i}\nprint('☀', 値)\n");
        model.cells[1].text = s.clone();
        model.cells[1].edited();
        model.cells[2].text = format!("raw {i}");
        model.cells[2].edited();
        model.commit(&mut doc).unwrap();
        assert_eq!(model.cells[1].text, s);
    }
    let final_book = Document::parse(&doc).unwrap();
    assert_eq!(final_book.cells[1].data["outputs"][0]["text"], output);
    assert_eq!(final_book.cells[1].data["custom"], "β");
    assert_eq!(final_book.cells[2].text, "raw 15");
    doc.b.undo();
    assert_eq!(Document::parse(&doc).unwrap().cells[2].text, "raw 14");
}

#[test]
fn command_mode_drag_reorders_cells_and_find_reveals_source() {
    let mut w = Workbench::new(SAMPLE);
    let frame = w.frame(vec![]);
    let at = |prefix: &str| {
        frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().starts_with(prefix) => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing cell text {prefix}"))
    };
    let from = pos2(361., at("Notes").y);
    let to = pos2(361., at("appendix").y);
    w.frame(vec![Event::PointerMoved(from)]);
    w.frame(vec![Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    w.frame(vec![Event::PointerMoved(from + vec2(0., 15.))]);
    w.frame(vec![Event::PointerMoved(to)]);
    w.frame(vec![Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    w.frame(vec![]);
    assert_eq!(w.book().data.cells[2].id, "intro");
    assert_eq!(w.book().selected, 2);
    w.command(Action::Undo);
    assert_eq!(w.book().data.cells[0].id, "intro");
    w.command(Action::Find);
    w.frame(vec![Event::Text("a = 40".into())]);
    assert_eq!(w.book().selected, 1);
    assert_eq!(w.book().search.current, Some(1));
    w.key(Key::Escape, Modifiers::NONE);
    assert!(!w.book().search.open);
    assert!(!w.app.doc().dirty());
}

#[test]
fn stale_requests_and_external_reload_clear_approval() {
    let mut w = Workbench::new(SAMPLE);
    let ix = w.app.current();
    let version = w.app.doc().b.revision;
    let request = Request {
        path: w.path.clone(),
        version,
        indices: vec![1],
        after: After::Stay,
    };
    w.command(Action::NotebookCode);
    w.app.notebook_confirm(
        &w.ctx,
        request,
        Target::Python(w.temp.path().join("unavailable")),
        true,
    );
    assert!(w.book().flight.is_none() && !w.book().approved);
    assert!(
        w.app
            .status
            .as_ref()
            .is_some_and(|(s, _)| s.contains("changed"))
    );
    w.app.notebooks.books.get_mut(&w.path).unwrap().approved = true;
    w.app.notebook_will_reload(ix);
    assert!(w.app.notebooks.books.is_empty());
    w.frame(vec![]);
    assert!(!w.book().approved);
}
