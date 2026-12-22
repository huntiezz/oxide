//! Drive the workbench through egui without creating a native window.
use super::*;

struct Editor {
    ctx: Context,
    app: App,
    _project: tempfile::TempDir,
}

impl Editor {
    fn new(name: &str) -> Self {
        let ctx = Context::default();
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join(name);
        fs::write(&path, "").unwrap();
        let mut app = App::new(&ctx, project.path().to_owned(), vec![path], None);
        app.prefs = Settings::default();
        app.trusted = false;
        let mut editor = Self {
            ctx,
            app,
            _project: project,
        };
        editor.frame(vec![]);
        editor.frame(vec![]);
        assert!(editor.app.language.client.is_none());
        editor
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
            events,
            focused: true,
            ..Default::default()
        };
        let output = self.ctx.run(input, |ctx| self.app.render(ctx));
        assert!(!output.shapes.is_empty());
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }]);
    }

    fn click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        self.frame(vec![]);
    }

    fn command(&mut self, title: &str) {
        self.press(Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
        self.frame(vec![]);
        assert!(self.app.palette.is_some(), "command palette did not open");
        self.frame(vec![Event::Text(title.to_string())]);
        self.press(Key::Enter, Modifiers::NONE);
        assert!(
            self.app.palette.is_none(),
            "command palette did not close after {title}"
        );
        self.frame(vec![]);
    }

    fn open(&mut self, name: &str) {
        let path = self._project.path().join(name);
        fs::write(&path, "").unwrap();
        self.app.open(path);
        self.frame(vec![]);
    }

    fn until(&mut self, description: &str, check: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !check(&self.app) {
            assert!(
                Instant::now() < deadline,
                "Waiting for {description}. Status {:?}, notices {:?}, suggestions {:?}",
                self.app.language.status,
                self.app.notices,
                self.app.suggest.items
            );
            std::thread::sleep(Duration::from_millis(15));
            self.frame(vec![]);
        }
    }
}

#[test]
fn multi_cursor_actions_work_through_command_palette_and_chords() {
    let mut editor = Editor::new("example.txt");
    editor.frame(vec![Event::Paste("abc\nabc\nabc\nabc".into())]);
    editor.press(Key::A, Modifiers::COMMAND);
    editor.command("Add Cursors to Line Ends");
    assert_eq!(editor.app.doc().b.cursors.len(), 4);
    editor.frame(vec![Event::Text("!".into())]);
    assert_eq!(editor.app.doc().b.text(), "abc!\nabc!\nabc!\nabc!");
    editor.press(Key::Z, Modifiers::COMMAND);
    editor.press(Key::A, Modifiers::COMMAND);
    editor.press(Key::I, Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(editor.app.doc().b.cursors.len(), 4);
    editor.app.doc_mut().b.set_cursor(4, false);
    editor.command("Add Cursor Above");
    assert_eq!(editor.app.doc().b.cursors.len(), 2);
    editor.command("Add Cursor Below");
    assert_eq!(editor.app.doc().b.cursors.len(), 3);
    editor.app.doc_mut().b.set_cursor(5, false);
    editor.command("Add Cursors to Top");
    assert_eq!(editor.app.doc().b.cursors.len(), 2);
    editor.command("Add Cursors to Bottom");
    assert_eq!(editor.app.doc().b.cursors.len(), 3);
    editor.app.doc_mut().b.set_cursor(5, false);
    editor.press(Key::D, Modifiers::COMMAND);
    editor.command("Add Selection to Previous Find Match");
    assert_eq!(editor.app.doc().b.cursors[1].head, 3);
    editor.press(Key::K, Modifiers::COMMAND);
    editor.press(Key::D, Modifiers::COMMAND);
    assert_eq!(editor.app.doc().b.cursors[1].head, 11);
    editor.command("Move Last Selection to Previous Find Match");
    assert_eq!(editor.app.doc().b.cursors[1].head, 3);
    editor.command("Select All Occurrences of Find Match");
    assert_eq!(editor.app.doc().b.cursors.len(), 4);
}

#[test]
fn symbol_highlight_commands_wrap_without_editing_or_moving_when_disabled() {
    let mut editor = Editor::new("example.txt");
    editor.frame(vec![Event::Paste("abc abcX abc".into())]);
    editor.app.doc_mut().b.set_cursor(1, false);
    editor.press(Key::F7, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.primary().head, 9);
    editor.press(Key::F7, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.primary().head, 0);
    editor.press(Key::F7, Modifiers::SHIFT);
    assert_eq!(editor.app.doc().b.primary().head, 9);
    editor.command("Toggle Occurrence Highlighting");
    assert!(!editor.app.prefs.occurrences_highlight);
    editor.press(Key::F7, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.primary().head, 9);
    editor.command("Trigger Symbol Highlight");
    editor.command("Go to Next Symbol Highlight");
    assert_eq!(editor.app.doc().b.primary().head, 0);
    assert_eq!(editor.app.doc().b.text(), "abc abcX abc");
}
#[test]
fn restricted_rust_offers_call_arguments_from_the_open_buffer() {
    let mut editor = Editor::new("example.rs");
    editor.frame(vec![Event::Paste("/// Calculates the area.\nfn calculate(width: i32, height: i32) -> i32 { width * height }\n".into()),Event::Text("cal".into())]);
    let item = &editor.app.suggest.items[0];
    assert_eq!(item.label, "calculate");
    assert_eq!(item.documentation, "Calculates the area.");
    editor.press(Key::Enter, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.selected_text(), "width");
    editor.press(Key::Tab, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.selected_text(), "height");
    assert!(editor.app.language.client.is_none());
}

#[test]
fn restricted_rust_and_manual_disconnect_stay_local() {
    let mut editor = Editor::new("example.rs");
    editor.app.action(&editor.ctx, Action::StartTools);
    for _ in 0..15 {
        editor.frame(vec![]);
    }
    assert!(editor.app.language.client.is_none());
    assert!(editor.app.language.status.contains("Trust this folder"));
    editor.app.action(&editor.ctx, Action::Disconnect);
    editor.open("sample.ts");
    for _ in 0..15 {
        editor.frame(vec![]);
    }
    assert!(editor.app.language.client.is_none());
    assert!(editor.app.language.status.is_empty());
    editor.app.prefs.auto_tools = false;
    editor.app.reset_tools();
    editor.open("sample.css");
    for _ in 0..15 {
        editor.frame(vec![]);
    }
    assert!(editor.app.language.client.is_none());
    assert!(editor.app.language.status.is_empty());
}

#[test]
fn keyboard_accepts_keyword_and_snippet_in_the_same_suggest_widget() {
    let mut editor = Editor::new("example.rs");
    editor.frame(vec![Event::Text("ret".into())]);
    let keyword = editor.app.suggest.items.first().unwrap();
    assert_eq!(keyword.label, "return");
    assert_eq!(keyword.kind, 14);
    assert!(!keyword.snippet);
    editor.press(Key::Enter, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.text(), "return");
    assert!(editor.app.suggest.items.is_empty());
    editor.press(Key::A, Modifiers::COMMAND);
    editor.frame(vec![Event::Text("fn".into())]);
    editor.press(Key::Space, Modifiers::COMMAND);
    let snippet = editor.app.suggest.items.first().unwrap();
    assert!(snippet.snippet);
    assert_eq!(snippet.kind, 15);
    editor.press(Key::Tab, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.selected_text(), "name");
    editor.frame(vec![Event::Text("area".into())]);
    editor.press(Key::Tab, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.selected_text(), "args");
    assert!(editor.app.doc().b.text().starts_with("fn area("));
    assert!(editor.app.language.client.is_none());
}

#[test]
fn obsolete_completions_cannot_edit_the_new_revision() {
    let mut editor = Editor::new("example.rs");
    editor.frame(vec![Event::Text("ret".into())]);
    assert!(!editor.app.suggest.items.is_empty());
    editor.app.doc_mut().b.replace_range(0, 3, "let");
    editor.app.accept();
    assert_eq!(editor.app.doc().b.text(), "let");
    assert!(editor.app.suggest.items.is_empty());
}

#[test]
#[ignore = "Requires installed Node.js and VS Code's or global TypeScript server"]
fn installed_typescript_completes_an_unsaved_member_and_shows_parameter_help() {
    let mut editor = Editor::new("example.ts");
    let source = "const math = {\n    /** Computes the area. */\n    calculate(width: number, height: number) { return width * height; }\n};\n/* 🙂 */ math.";
    editor.frame(vec![Event::Paste(source.into())]);
    assert!(editor.app.lightweight_ts());
    assert!(editor.app.language.client.is_none());
    // Two letters are below the local word-completion threshold. The method,
    // type information and JSDoc must come from the external service.
    editor.frame(vec![Event::Text("ca".into())]);
    editor.until("member completion", |app| {
        app.suggest
            .items
            .iter()
            .any(|i| i.kind == 2 && i.label == "calculate" && !i.documentation.is_empty())
    });
    let method = &editor.app.suggest.items[0];
    assert!(editor.app.language.status.contains("open files only"));
    assert_eq!(method.label, "calculate");
    assert!(method.detail.contains("width: number"), "{method:?}");
    assert!(
        method.documentation.contains("Computes the area."),
        "{method:?}"
    );
    editor.press(Key::Enter, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.text(), format!("{source}calculate"));
    editor.frame(vec![Event::Text("(".into())]);
    editor.until("signature help", |app| {
        app.language.hover.as_ref().is_some_and(|(_, _, _, text)| {
            text.contains("width: number") && text.contains("height: number")
        })
    });
    let active = |app: &App| {
        let sig = app.language.signature.as_ref()?.active();
        Some(sig.label[sig.argument.clone()?].to_owned())
    };
    assert_eq!(active(&editor.app).as_deref(), Some("width: number"));
    // Both events can arrive in one redraw. Completions use a different
    // debounce timer and must not cancel the comma's signature request.
    editor.frame(vec![Event::Text("1".into())]);
    assert!(editor.app.language.signature.is_some());
    editor.frame(vec![Event::Text(",".into()), Event::Text("2".into())]);
    editor.until("second argument", |app| {
        active(app).as_deref() == Some("height: number")
    });
    editor.press(Key::ArrowLeft, Modifiers::NONE);
    editor.press(Key::ArrowLeft, Modifiers::NONE);
    editor.until("first argument after moving left", |app| {
        active(app).as_deref() == Some("width: number")
    });
    editor.press(Key::End, Modifiers::NONE);
    assert!(editor.app.language.signature.is_none());
    assert!(!editor.app.language.hints.is_active());
    editor.app.action(&editor.ctx, Action::Disconnect);
    for _ in 0..20 {
        editor.frame(vec![]);
    }
    assert!(editor.app.language.client.is_none());
    assert!(
        fs::read_to_string(editor.app.doc().path.as_ref().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn typed_camel_case_abbreviation_inserts_the_real_member_as_one_edit() {
    let mut editor = Editor::new("example.ts");
    let source = "const test = { getComputedProperty() { return 1; }, unrelated: 2 };\ntest.";
    editor.frame(vec![Event::Paste(source.into()), Event::Text("gcp".into())]);
    editor.until("automatic camel-case member match", |app| {
        app.suggest
            .items
            .first()
            .is_some_and(|item| item.kind == 2 && item.label == "getComputedProperty")
    });
    assert!(
        !editor
            .app
            .suggest
            .items
            .iter()
            .any(|item| item.label == "unrelated")
    );
    editor.press(Key::Enter, Modifiers::NONE);
    assert_eq!(
        editor.app.doc().b.text(),
        format!("{source}getComputedProperty")
    );
    editor.press(Key::Z, Modifiers::COMMAND);
    assert_eq!(editor.app.doc().b.text(), format!("{source}gcp"));
}

#[test]
#[ignore = "Requires the installed Windows rust-analyzer toolchain"]
fn rust_analyzer_runs_only_inside_the_trusted_project() {
    let mut editor = Editor::new("lib.rs");
    fs::write(editor._project.path().join("Cargo.toml"),"[package]\nname=\"simple_test\"\nversion=\"0.1.0\"\nedition=\"2021\"\n[lib]\npath=\"lib.rs\"\n").unwrap();
    editor.app.trusted = true;
    editor.until("rust-analyzer startup", |app| {
        app.language.status.contains("rust-analyzer ready")
    });
    editor.frame(vec![Event::Paste(
        "pub fn identity(n: usize) -> usize { n }\npub fn answer() -> usize {\n    let value = identity(42);\n    value\n}\npub trait Worker { fn compute(&self) -> usize; }\npub struct Job;\nimpl Worker for Job { fn compute(&self) -> usize { answer() } }".into(),
    )]);
    editor.until("rust-analyzer semantic highlighting", |app| {
        app.doc().syntax.semantic_count() > 1
    });
    editor.until("rust-analyzer type or parameter inlay hints", |app| {
        let d = app.doc();
        d.view
            .annotations
            .layers(d.b.revision, false)
            .hints
            .as_ref()
            .is_some_and(|hints| {
                hints
                    .iter()
                    .any(|h| h.row == 2 && (h.text.contains("usize") || h.text.starts_with("n:")))
            })
    });
    editor.until("rust-analyzer implementation CodeLens", |app| {
        let d = app.doc();
        d.view
            .annotations
            .layers(d.b.revision, false)
            .lenses()
            .iter()
            .any(|lens| lens.row == 5 && lens.title == "1 implementation")
    });
    let d = editor.app.doc();
    let lenses = d.view.annotations.layers(d.b.revision, false);
    let at = lenses
        .lenses()
        .iter()
        .position(|lens| lens.row == 5 && lens.title == "1 implementation")
        .unwrap();
    let ix = editor.app.current();
    editor
        .app
        .annotation_click(&editor.ctx, ix, crate::annotations::Click::Lens(at));
    editor.until("rust-analyzer CodeLens references", |app| {
        app.provider.modal()
    });
    assert_eq!(
        editor
            .app
            .doc()
            .b
            .row_col(editor.app.doc().b.primary().head)
            .0,
        5
    );
    editor.press(Key::Escape, Modifiers::NONE);
    let external = tempfile::tempdir().unwrap();
    let path = external.path().join("other.rs");
    fs::write(&path, "").unwrap();
    editor.app.open(path);
    editor.frame(vec![]);
    assert!(editor.app.language.client.is_none());
}

#[test]
#[ignore = "Requires installed Node.js and VS Code web language servers"]
fn switches_web_services_and_replays_early_completion_requests() {
    let mut editor = Editor::new("sample.css");
    editor.frame(vec![Event::Paste("a { ".into()), Event::Text("co".into())]);
    editor.until("CSS suggestions", |app| {
        app.suggest
            .items
            .iter()
            .any(|c| c.label == "color" && c.snippet)
    });
    editor.open("other.scss");
    assert!(editor.app.language.supports("scss"));
    editor.open("sample.html");
    editor.frame(vec![Event::Text("<di".into())]);
    editor.until("HTML suggestions", |app| {
        app.suggest.items.iter().any(|c| c.label == "div")
    });
    assert!(!editor.app.language.supports("css"));
    editor.open("sample.jsonc");
    editor.frame(vec![Event::Paste("{ invalid".into())]);
    editor.until("JSON diagnostics", |app| {
        app.language.diags.values().any(|d| !d.is_empty())
    });
    assert!(editor.app.language.supports("json"));
    editor.open("sample.rs");
    assert!(editor.app.language.client.is_none());
    assert!(editor.app.language.diags.is_empty());
}

#[test]
#[ignore = "Requires Node.js and the TypeScript server"]
fn tsserver_auto_import_is_scoped_to_the_active_root_and_one_undo() {
    let mut editor = Editor::new("first.ts");
    let other = tempfile::tempdir().unwrap();
    // Same name under two roots. A full TypeScript project, with a source
    // file already containing non-BMP text, must use its own declaration.
    for (root, file) in [
        (editor._project.path(), "firstFile"),
        (other.path(), "secondFile"),
    ] {
        fs::write(root.join("tsconfig.json"),r#"{"compilerOptions":{"module":"ESNext","moduleResolution":"bundler","strict":true},"include":["*.ts"]}"#).unwrap();
        fs::write(
            root.join(format!("{file}.ts")),
            "export function oxideUniqueFunction(x: number) { return x; }",
        )
        .unwrap();
    }
    let mut workspace = editor.app.project.workspace.clone();
    workspace.add_folder(other.path().to_owned()).unwrap();
    editor.app.apply_workspace(workspace).unwrap();
    editor.app.trusted = true;
    editor.app.ts_partial = Some(false);
    let secondary = other.path().join("second.ts");
    fs::write(&secondary, "").unwrap();
    for (path, expected) in [
        (secondary, "secondFile"),
        (editor._project.path().join("first.ts"), "firstFile"),
    ] {
        editor.app.open(path.clone());
        editor.frame(vec![]);
        editor.frame(vec![
            Event::Paste("// 🙂 example\nconst value = ".into()),
            Event::Text("oxideUniqueFun".into()),
        ]);
        let before = editor.app.doc().b.text();
        editor.until("resolved own-file tsserver auto import", |app| {
            app.suggest.items.iter().any(|c| {
                c.label == "oxideUniqueFunction"
                    && c.edit
                        .as_ref()
                        .is_some_and(|p| p.pending_import.is_none() && !p.additional.is_empty())
            })
        });
        let chosen = editor
            .app
            .suggest
            .items
            .iter()
            .position(|i| i.label == "oxideUniqueFunction")
            .unwrap();
        editor.app.suggest.selected = chosen;
        editor.press(Key::Tab, Modifiers::NONE);
        let text = editor.app.doc().b.text();
        assert!(text.contains(&format!("./{expected}")), "{text}");
        assert!(text.contains("// 🙂 example"));
        assert!(
            text.ends_with("const value = oxideUniqueFunction"),
            "{text}"
        );
        assert_eq!(editor.app.doc().b.primary().head, editor.app.doc().b.len());
        editor.press(Key::Z, Modifiers::COMMAND);
        assert_eq!(editor.app.doc().b.text(), before);
        assert_eq!(fs::read_to_string(path).unwrap(), "");
    }
}
#[test]
#[ignore = "Requires the optional Luau LSP package in OXIDE_TEST_LUAU"]
fn installed_luau_is_scoped_to_user_enabled_trusted_files() {
    let dir = PathBuf::from(
        std::env::var_os("OXIDE_TEST_LUAU").expect("path to verified Luau Language Server package"),
    );
    let mut package = packages::Package::parse(&dir, true).unwrap();
    assert_eq!(package.id, luau::ID);
    package.enabled = false;
    let mut editor = Editor::new("sample.luau");
    editor.app.extensions.packages.push(package);
    editor.app.trusted = true;
    for _ in 0..15 {
        editor.frame(vec![]);
    }
    assert!(editor.app.language.client.is_none());
    editor.app.trusted = false;
    editor.app.extensions.packages[0].enabled = true;
    for _ in 0..15 {
        editor.frame(vec![]);
    }
    assert!(editor.app.language.client.is_none());
    editor.app.trusted = true;
    editor.frame(vec![
        Event::Paste(
            "--!strict\nlocal value = { expandedProperty = 42 }\nlocal answer = value".into(),
        ),
        Event::Text(".".to_owned()),
    ]);
    editor.until("automatic Luau completion on dot", |app| {
        app.suggest
            .items
            .iter()
            .any(|i| i.label == "expandedProperty")
    });
    assert!(!editor.app.extensions.running());
    assert!(editor.app.language.supports("lua"));
    assert_eq!(editor.app.suggest.items[0].label, "expandedProperty");
    editor.press(Key::Enter, Modifiers::NONE);
    assert!(
        editor
            .app
            .doc()
            .b
            .text()
            .ends_with("value.expandedProperty")
    );
    editor.app.doc_mut().go(2, 23);
    editor.app.action(&editor.ctx, Action::Hover);
    editor.until("Luau hover", |app| {
        app.language
            .hover
            .as_ref()
            .is_some_and(|(_, _, _, s)| s.contains("number"))
    });
    editor.app.doc_mut().go(2, 17);
    editor.press(Key::F12, Modifiers::NONE);
    editor.until("Luau definition", |app| {
        app.doc().b.row_col(app.doc().b.primary().head) == (1, 6)
    });
    editor.open("other.lua");
    editor.frame(vec![Event::Paste(
        "--!strict\nlocal incorrect: string = 7\n".into(),
    )]);
    editor.until("Luau type mismatch", |app| {
        app.language
            .diags
            .values()
            .flatten()
            .any(|d| d.message.contains("string"))
    });
    editor.open("function.luau");
    editor.frame(vec![Event::Paste("local function add(first: number, second: number): number\n    return first + second\nend\nlocal total = add".into()),Event::Text("(".into())]);
    editor.until("Luau parameter hints", |app| {
        app.language
            .hover
            .as_ref()
            .is_some_and(|(_, _, _, s)| s.contains("first") && s.contains("second"))
    });
    editor.app.extensions.packages[0].enabled = false;
    editor.frame(vec![]);
    assert!(editor.app.language.client.is_none());
    assert!(!editor.app.extensions.running());
}

#[test]
fn explicit_snippet_and_import_shift_utf16_tabstops_and_preserve_undo() {
    use crate::lsp::completion::Snapshot;
    let mut editor = Editor::new("sample.rs");
    editor.frame(vec![Event::Paste("// 🙂\n    abSuffix".into())]);
    editor.app.doc_mut().go(1, 6);
    let source = editor.app.doc().b.text();
    let spec = serde_json::json!({
        "textEdit":{"insert":{"start":{"line":1,"character":4},"end":{"line":1,"character":6}},
            "replace":{"start":{"line":1,"character":4},"end":{"line":1,"character":12}},
            "newText":"call(${1:α});\n$0"},
        "additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"use α;\r\n"}]
    });
    for (replace, suffix) in [(false, "Suffix"), (true, "")] {
        let doc = editor.app.doc();
        let head = doc.b.primary().head;
        let revision = doc.b.revision;
        let snap =
            Snapshot::native(&doc.b.rope, doc.path.as_deref().unwrap(), revision, 1, 6).unwrap();
        let item = lsp::Completion {
            label: "call".into(),
            kind: 3,
            detail: "".into(),
            documentation: "".into(),
            insert: spec["textEdit"]["newText"].as_str().unwrap().into(),
            snippet: true,
            edit: snap.lsp(&spec, &serde_json::Value::Null),
        };
        assert!(item.edit.is_some());
        editor.app.suggest.origin = Some((editor.app.current(), revision, head));
        editor.app.merge_completions(vec![item], false);
        editor.app.accept_suggestion(&editor.ctx, replace);
        assert_eq!(
            editor.app.doc().b.text(),
            format!("use α;\n// 🙂\n    call(α);\n    {suffix}")
        );
        assert_eq!(editor.app.doc().b.selected_text(), "α");
        editor.press(Key::Tab, Modifiers::NONE);
        assert_eq!(
            editor
                .app
                .doc()
                .b
                .row_col(editor.app.doc().b.primary().head),
            (3, 4)
        );
        editor.press(Key::Z, Modifiers::COMMAND);
        assert_eq!(editor.app.doc().b.text(), source);
        assert_eq!(editor.app.doc().b.primary().head, head);
    }
}

#[test]
#[ignore = "Requires Node.js and the TypeScript server"]
fn tsserver_upgrades_from_open_files_after_indexing_without_losing_pending_imports() {
    let mut editor = Editor::new("index.ts");
    let root = editor._project.path();
    fs::write(root.join("tsconfig.json"),r#"{"compilerOptions":{"module":"ESNext","moduleResolution":"bundler"},"include":["*.ts"]}"#).unwrap();
    for file in ["left", "right"] {
        fs::write(
            root.join(format!("{file}.ts")),
            format!("export const oxideTwinValue = \"{file}\";"),
        )
        .unwrap();
    }
    editor.app.trusted = true;
    editor.app.project.indexing = true;
    editor.app.ts_partial = None;
    editor.app.start_tools(&editor.ctx);
    assert!(editor.app.language.client.is_some());
    editor.app.doc_mut().b.insert("const a = oxideTwinVa");
    editor.app.action(&editor.ctx, Action::Suggest);
    editor.app.project.indexing = false;
    editor.frame(vec![]);
    editor.until(
        "automatic switch from partial to project IntelliSense",
        |app| {
            app.suggest
                .items
                .iter()
                .filter(|i| {
                    i.label == "oxideTwinValue"
                        && i.edit.as_ref().is_some_and(|p| !p.additional.is_empty())
                })
                .count()
                >= 2
        },
    );
    let selected = editor
        .app
        .suggest
        .items
        .iter()
        .position(|i| i.label == "oxideTwinValue" && i.detail.contains("./right"))
        .expect("distinct import source");
    editor.app.suggest.selected = selected;
    editor.press(Key::Tab, Modifiers::NONE);
    let text = editor.app.doc().b.text();
    assert!(
        text.contains("./right") && !text.contains("./left"),
        "{text}"
    );
    assert!(text.ends_with("const a = oxideTwinValue"));
    editor.press(Key::Z, Modifiers::COMMAND);
    assert_eq!(editor.app.doc().b.text(), "const a = oxideTwinVa");
}

#[test]
#[ignore = "Requires Node.js and the TypeScript server"]
fn manual_completion_during_service_startup_does_not_depend_on_quick_suggestions() {
    let mut editor = Editor::new("request.ts");
    editor.app.prefs.suggest = false;
    editor.frame(vec![Event::Paste(
        "const thing = { fieldAtStartup: 1 };\nthing.".into(),
    )]);
    editor.press(Key::Space, Modifiers::COMMAND);
    editor.until("Ctrl+Space during startup", |app| {
        app.suggest
            .items
            .iter()
            .any(|i| i.label == "fieldAtStartup" && i.edit.is_some())
    });
    editor.press(Key::Enter, Modifiers::NONE);
    assert!(editor.app.doc().b.text().ends_with("thing.fieldAtStartup"));
}

#[test]
fn user_folds_chords_and_navigation_use_the_actual_editor_focus() {
    let mut editor = Editor::new("ranges.txt");
    let text = "line 1\nline 2\nline 3\nline 4\nroot\n    child\nother\n    child";
    editor.frame(vec![Event::Paste(text.into())]);
    editor.app.doc_mut().b.select(0, 21);
    let command = Modifiers::COMMAND;
    let row = |editor: &Editor| {
        editor
            .app
            .doc()
            .b
            .row_col(editor.app.doc().b.primary().head)
            .0
    };
    editor.press(Key::K, command);
    editor.press(Key::Comma, command);
    editor.press(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(row(&editor), 3);
    editor.press(Key::ArrowUp, Modifiers::NONE);
    editor.press(Key::K, command);
    editor.press(Key::Period, command);
    editor.press(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(row(&editor), 1);
    editor.command("Go to Next Folding Range");
    assert_eq!(row(&editor), 4);
    editor.press(Key::K, command);
    editor.press(Key::Minus, command);
    editor.press(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(row(&editor), 5);
    editor.command("Go to Parent Fold");
    assert_eq!(row(&editor), 4);
    editor.command("Go to Next Folding Range");
    assert_eq!(row(&editor), 6);
    editor.press(Key::ArrowDown, Modifiers::NONE);
    assert_ne!(row(&editor), 7);
    editor.app.doc_mut().go(4, 0);
    editor.press(Key::K, command);
    editor.press(Key::Equals, command);
    editor.command("Go to Next Folding Range");
    editor.press(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(row(&editor), 7);
    assert_eq!(editor.app.doc().b.text(), text);
}

#[test]
fn language_mode_chord_and_fold_shortcuts_leave_the_buffer_unchanged() {
    let mut editor = Editor::new("shortcuts.txt");
    let text = "root\n    child\nother";
    editor.frame(vec![Event::Paste(text.into())]);
    editor.app.doc_mut().go(0, 0);
    editor.press(Key::K, Modifiers::COMMAND);
    editor.press(Key::Num0, Modifiers::COMMAND);
    editor.press(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(
        editor
            .app
            .doc()
            .b
            .row_col(editor.app.doc().b.primary().head)
            .0,
        2
    );
    editor.press(Key::K, Modifiers::COMMAND);
    editor.press(Key::J, Modifiers::COMMAND);
    editor.press(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(
        editor
            .app
            .doc()
            .b
            .row_col(editor.app.doc().b.primary().head)
            .0,
        1
    );
    editor.press(Key::K, Modifiers::COMMAND);
    editor.press(Key::M, Modifiers::NONE);
    assert!(
        editor
            .app
            .palette
            .as_ref()
            .is_some_and(|p| p.mode == Action::ChangeLanguage)
    );
    editor.press(Key::Escape, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.text(), text);
}

fn typescript_fixture() -> Editor {
    let mut editor = Editor::new("animation.ts");
    let dir = editor._project.path();
    let animation = dir.join("animation.ts");
    fs::write(
        &animation,
        include_str!("../examples/aurora/src/animation.ts"),
    )
    .unwrap();
    fs::write(
        dir.join("geometry.ts"),
        include_str!("../examples/aurora/src/geometry.ts"),
    )
    .unwrap();
    fs::write(dir.join("tsconfig.json"),r#"{"compilerOptions":{"module":"ESNext","target":"ESNext","moduleResolution":"bundler","strict":true},"include":["*.ts"]}"#).unwrap();
    *editor.app.doc_mut() = Doc::open(&animation).unwrap();
    editor.app.trusted = true;
    editor.app.ts_partial = Some(false);
    editor.app.prefs.sticky_scroll = false;
    editor.app.prefs.motion = false;
    editor.app.start_tools(&editor.ctx);
    editor.until("project TypeScript server", |app| {
        app.language.supports("ts")
    });
    editor.frame(vec![]);
    editor
}
fn move_to(editor: &mut Editor, needle: &str, col: usize) {
    let b = &mut editor.app.doc_mut().b;
    let at = b.rope.byte_to_char(b.text().find(needle).unwrap()) + col;
    b.set_cursor(at, false);
    editor.app.doc_mut().view.reveal = true;
    editor.frame(vec![]);
}
#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn live_typescript_links_only_the_visible_synced_group_and_revision() {
    let mut editor = typescript_fixture();
    editor.app.prefs.occurrences_multi_file = true;
    editor.app.duplicate_group(false);
    move_to(&mut editor, "Point", 2);
    let primary = editor.app.active;
    let ctx = editor.ctx.clone();
    editor.until("shared-file symbol highlights", |app| {
        app.linked_highlights(primary, &ctx)
            .is_some_and(|marks| marks.len() >= 4)
    });
    let geometry = editor._project.path().join("geometry.ts");
    editor.app.open(geometry.clone());
    editor.frame(vec![]);
    let right = editor.app.second.unwrap();
    assert_ne!(right, primary);
    editor.until("second TypeScript document sync", |app| {
        app.language.synced.get(&geometry) == Some(&app.docs[right].b.revision)
    });
    editor.app.focus_group(false);
    move_to(&mut editor, "Point", 2);
    editor.until("references in the second editor group", |app| {
        app.linked_highlights(right, &ctx)
            .is_some_and(|marks| marks.len() == 3)
    });
    let linked = editor.app.linked_highlights(right, &ctx).unwrap();
    let b = &editor.app.docs[right].b;
    assert!(
        linked
            .iter()
            .all(|m| b.rope.slice(m.range.clone()) == "Point")
    );
    let request = editor.app.doc().view.highlights.request.as_ref().unwrap();
    let mut groups = serde_json::json!([{"path":geometry,"version":b.revision,"language":"typescript",
        "items":[{"start":17,"end":22,"kind":2}]}]);
    let ext = editor
        .app
        .extension_linked_highlights(request, &groups)
        .unwrap();
    assert_eq!(b.rope.slice(ext[0].range.clone()), "Point");
    groups[0]["version"] = serde_json::json!(b.revision + 1);
    assert!(
        editor
            .app
            .extension_linked_highlights(request, &groups)
            .is_none()
    );
    editor.app.prefs.occurrences_multi_file = false;
    assert!(editor.app.linked_highlights(right, &ctx).is_none());
    editor.app.prefs.occurrences_multi_file = true;
    editor.app.docs[right]
        .b
        .replace_range(0, 0, "// modified\n");
    assert!(editor.app.linked_highlights(right, &ctx).is_none());
}

#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn live_typescript_member_detail_verbosity_and_signature_geometry() {
    let mut editor = typescript_fixture();
    move_to(&mut editor, "this.frames.push", 12);
    editor.press(Key::Space, Modifiers::COMMAND);
    editor.until("member type detail", |app| {
        app.suggest
            .items
            .first()
            .is_some_and(|item| item.detail.len() > 10)
    });
    assert_eq!(editor.app.suggest.items[0].label, "Symbol");
    editor.until("TypeScript semantic classifications", |app| {
        app.doc().syntax.semantic_count() > 25
    });
    let rect = editor
        .ctx
        .memory(|m| m.area_rect(Id::new("completion")))
        .unwrap();
    assert_eq!(rect.size(), vec2(432., 230.));
    let before = editor.app.doc().b.text();
    editor.click(rect.right_top() + vec2(-20., 10.));
    assert!(editor.app.suggest.details);
    let docs = editor
        .ctx
        .memory(|m| m.area_rect(Id::new("suggest-details")))
        .unwrap();
    assert!(!docs.intersects(rect));
    editor.click(docs.right_top() + vec2(-17., 13.));
    assert!(!editor.app.suggest.details);
    assert_eq!(editor.app.doc().b.text(), before);
    editor.press(Key::Space, Modifiers::COMMAND);
    assert!(editor.app.suggest.details);
    editor.press(Key::PageDown, Modifiers::NONE);
    assert_eq!(editor.app.suggest.selected, 11);
    editor.press(Key::PageDown, Modifiers::NONE);
    assert_eq!(editor.app.suggest.selected, 22);
    let name = editor.app.suggest.items[22].label.clone();
    editor.until("on-demand member type and JSDoc", |app| {
        let item = &app.suggest.items[app.suggest.selected];
        app.suggest.selected == 22
            && item.label == name
            && item.detail.contains(&name)
            && !item.documentation.is_empty()
    });
    let docs = editor.app.suggest.items[22].documentation.clone();
    editor.press(Key::PageUp, Modifiers::NONE);
    editor.until("earlier member type", |app| {
        app.suggest.items[11]
            .detail
            .contains(&app.suggest.items[11].label)
    });
    assert_eq!(editor.app.suggest.items[22].documentation, docs);
    editor.press(Key::PageUp, Modifiers::NONE);
    assert_eq!(editor.app.suggest.selected, 0);
    editor.press(Key::Escape, Modifiers::NONE);
    move_to(&mut editor, "interpolate(start", 4);
    editor.app.action(&editor.ctx, Action::Hover);
    editor.until("typed hover", |app| {
        app.language.verbosity.is_some_and(|v| v.more)
    });
    editor.frame(vec![]);
    editor.frame(vec![]);
    let rect = editor
        .ctx
        .memory(|m| m.area_rect(Id::new("hover")))
        .unwrap();
    editor.click(rect.left_bottom() + vec2(12., -19.));
    editor.until("expanded hover", |app| {
        app.language.verbosity.is_some_and(|v| v.level == 1)
    });
    editor.press(Key::Escape, Modifiers::NONE);
    move_to(&mut editor, "interpolate(start", 12);
    editor.press(Key::Space, Modifiers::COMMAND | Modifiers::SHIFT);
    editor.until("native signature", |app| app.language.signature.is_some());
    let sig = editor.app.language.signature.as_ref().unwrap().active();
    assert_eq!(&sig.label[sig.argument.clone().unwrap()], "a: Point");
    assert!(sig.documentation.contains("Return the position"));
    editor.until("symbol highlights for the local binding", |app| {
        let doc = app.doc();
        doc.view
            .highlights
            .current(doc.b.revision, doc.b.primary().head)
            .is_some()
    });
    let d = editor.app.doc();
    let marks = d
        .view
        .highlights
        .current(d.b.revision, d.b.primary().head)
        .unwrap();
    // The start() method and the destructured local start variable share
    // spelling. Only the local binding and its read should be highlighted.
    assert_eq!(marks.iter().map(|m| m.row).collect::<Vec<_>>(), [26, 28]);
    let theme = theme::current();
    assert_ne!(
        marks[0].background(&theme.language),
        marks[1].background(&theme.language)
    );
    editor.press(Key::F7, Modifiers::NONE);
    assert_eq!(editor.app.doc().b.primary().head, marks[0].range.start);
    editor.press(Key::F7, Modifiers::SHIFT);
    assert_eq!(editor.app.doc().b.primary().head, marks[1].range.start);
}

#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn live_typescript_rename_preview_cancels_then_applies_with_one_undo() {
    let mut editor = typescript_fixture();
    let source = editor.app.doc().b.text();
    move_to(&mut editor, "interpolate(start", 4);
    for apply in [false, true] {
        editor.press(Key::F2, Modifiers::NONE);
        assert!(editor.app.provider.modal());
        editor.frame(vec![]);
        editor.frame(vec![Event::Text("evaluatePoint".into())]);
        editor.press(Key::Enter, Modifiers::COMMAND);
        assert!(!editor.app.provider.modal());
        editor.until("rename diff", |app| app.provider.modal());
        assert_eq!(editor.app.doc().b.text(), source);
        editor.press(
            if apply { Key::Enter } else { Key::Escape },
            Modifiers::NONE,
        );
        assert!(!editor.app.provider.modal());
    }
    assert_eq!(
        editor.app.doc().b.text(),
        source.replace("interpolate", "evaluatePoint")
    );
    editor.press(Key::Z, Modifiers::COMMAND);
    assert_eq!(editor.app.doc().b.text(), source);
    assert!(!editor.app.doc().b.dirty());
}
#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn live_typescript_references_and_move_refactor_do_not_write_disk() {
    let mut editor = typescript_fixture();
    let source = editor.app.doc().b.text();
    move_to(&mut editor, "interpolate(start", 4);
    editor.press(Key::F12, Modifiers::SHIFT);
    editor.until("reference peek", |app| app.provider.modal());
    editor.frame(vec![]);
    let rect = editor
        .ctx
        .memory(|m| m.area_rect(Id::new("reference-peek")))
        .unwrap();
    assert!(rect.width() > 600. && rect.height() > 210.);
    editor.press(Key::ArrowUp, Modifiers::NONE);
    editor.press(Key::Enter, Modifiers::NONE);
    let b = &editor.app.doc().b;
    assert_eq!(b.selected_text(), "interpolate");
    assert_eq!(b.row_col(b.primary().head).0, 5);
    move_to(&mut editor, "interpolate(start", 4);
    editor.press(Key::Period, Modifiers::COMMAND);
    editor.until("move refactors", |app| app.provider.modal());
    editor.frame(vec![]);
    let rect = editor
        .ctx
        .memory(|m| m.area_rect(Id::new("code-actions")))
        .unwrap();
    assert_eq!(rect.size(), vec2(262., 111.));
    editor.press(Key::ArrowDown, Modifiers::NONE);
    editor.press(Key::Enter, Modifiers::NONE);
    assert!(!editor.app.provider.modal());
    editor.until("refactor preview", |app| app.provider.modal());
    let new_path = editor._project.path().join("Timeline.ts");
    assert!(!new_path.exists());
    assert_eq!(editor.app.doc().b.text(), source);
    editor.press(Key::Enter, Modifiers::NONE);
    assert!(!editor.app.provider.modal());
    assert!(!editor.app.doc().b.text().contains("class Timeline"));
    let added = editor
        .app
        .docs
        .iter()
        .position(|doc| doc.path.as_ref() == Some(&new_path))
        .unwrap();
    assert!(editor.app.docs[added].b.text().contains("class Timeline"));
    assert!(editor.app.docs[added].b.dirty());
    editor.press(Key::Z, Modifiers::COMMAND);
    assert!(editor.app.docs[added].b.is_empty());
    assert_eq!(editor.app.doc().b.text(), source);
    editor.press(Key::Y, Modifiers::COMMAND);
    assert!(!editor.app.doc().b.text().contains("class Timeline"));
    assert!(editor.app.docs[added].b.text().contains("class Timeline"));
    assert!(!new_path.exists());
    assert_eq!(
        fs::read_to_string(editor._project.path().join("animation.ts"))
            .unwrap()
            .replace("\r\n", "\n"),
        source
    );
}

#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn live_typescript_inlay_hints_and_reference_lenses_are_opt_in_and_track_edits() {
    let mut editor = typescript_fixture();
    let before = editor.app.doc().b.text();
    let rev = editor.app.doc().b.revision;
    assert!(!editor.app.prefs.annotations.ts_hints.active());
    assert!(!editor.app.prefs.annotations.ts_lenses.active());
    editor.app.action(&editor.ctx, Action::ToggleTypeHints);
    editor
        .app
        .action(&editor.ctx, Action::ToggleReferenceLenses);
    editor.until("type hints and reference lenses", |app| {
        let layers = app
            .doc()
            .view
            .annotations
            .layers(app.doc().b.revision, false);
        layers.hints.is_some() && !layers.lenses().is_empty()
    });
    let layers = editor.app.doc().view.annotations.layers(rev, false);
    let hints = layers.hints.as_ref().unwrap();
    let same_name = before.find("point = interpolate").unwrap() + "point".len();
    assert!(hints.iter().all(|h| h.at != same_name));
    let point = before.find("progress =").unwrap() + "progress".len();
    assert!(
        hints
            .iter()
            .any(|hint| hint.text == ": number" && hint.at == point),
        "{hints:?}"
    );
    let target = before.find("interpolate(a:").unwrap();
    let lens = layers
        .lenses()
        .iter()
        .find(|l| l.at == target)
        .expect("interpolate CodeLens");
    assert_eq!(lens.title, "1 reference");
    assert_eq!(editor.app.doc().b.text(), before);
    editor.app.doc_mut().b.replace_range(0, 0, "// 🦀\n");
    let new_rev = editor.app.doc().b.revision;
    editor.frame(vec![]);
    let rebased = editor.app.doc().view.annotations.layers(new_rev, false);
    assert_eq!(rebased.lenses().len(), layers.lenses().len());
    assert!(rebased.lenses().iter().all(|l| l.command.is_none()));
    editor.until("refreshed inlays after a non-BMP edit", |app| {
        app.doc()
            .view
            .annotations
            .layers(new_rev, false)
            .lenses()
            .iter()
            .any(|l| l.at == target + 5 && l.command.is_some())
            && app
                .doc()
                .view
                .annotations
                .layers(new_rev, false)
                .hints
                .as_ref()
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|h| h.text == ": number" && h.at == point + 5)
                })
    });
}

#[test]
#[ignore = "Requires the bundled Node runtime"]
fn real_extension_editor_renders_hints_invokes_lenses_and_accepts_inline_completions() {
    let mut editor = Editor::new("editor.txt");
    let dir = editor._project.path();
    let fixture = dir.join("fixture");
    fs::create_dir(&fixture).unwrap();
    fs::write(fixture.join("package.json"),r#"{
        "name":"annotations","publisher":"oxide-fixtures","version":"1.0.0",
        "enabledApiProposals":["inlineCompletionsAdditions"],
        "engines":{"vscode":"^1.100.0"},"main":"./extension.cjs","activationEvents":["onStartupFinished"]
    }"#).unwrap();
    fs::write(fixture.join("extension.cjs"),r#"
const v = require('vscode');
exports.activate = context => {
    const register = (...items) => context.subscriptions.push(...items);
    const before = (text) => v.window.activeTextEditor.edit(edit => edit.insert(new v.Position(0,0),text));
    const events=[];
    register(
        v.commands.registerCommand('fixture.lens',()=>before('lens ')),
        v.commands.registerCommand('fixture.accepted',()=>before('accepted ['+events.join(',')+'] ')),
        v.commands.registerCommand('fixture.references',()=>{
            const uri=v.window.activeTextEditor.document.uri;
            return v.commands.executeCommand('editor.action.showReferences',uri,new v.Position(0,1),[
                new v.Location(uri,new v.Range(0,0,0,8)),
                new v.Location(uri,new v.Range(0,10,0,15)),
            ]);
        }),
        v.languages.registerInlayHintsProvider('*',{
            provideInlayHints(doc){
                const p=new v.Position(0,0);
                const h=new v.InlayHint(p,'argument:',v.InlayHintKind.Parameter);
                h.paddingRight=true;
                h.textEdits=[v.TextEdit.insert(p,'argument: ')];
                return [h];
            }
        }),
        v.languages.registerCodeLensProvider('*',{
            provideCodeLenses(){return [new v.CodeLens(new v.Range(0,0,0,0))]},
            resolveCodeLens(lens){
                lens.command={command:'fixture.lens',title:'Insert prefix'};
                return lens;
            }
        }),
        v.languages.registerInlineCompletionItemProvider('*',{
            provideInlineCompletionItems(doc,pos,ctx){
                const label=ctx.triggerKind===v.InlineCompletionTriggerKind.Invoke?'manual value':'automatic';
                const item=new v.InlineCompletionItem(label,new v.Range(pos,pos));
                item.command={command:'fixture.accepted',title:'Mark as accepted'};
                return [item];
            },
            handleDidShowCompletionItem(item,text){events.push('shown:'+text)},
            handleDidRejectCompletionItem(){events.push('rejected')},
            handleDidPartiallyAcceptCompletionItem(item,info){
                if(typeof info!=='number')events.push(info.kind+':'+info.acceptedLength)
            }
        })
    );
};
"#).unwrap();
    editor.app.trusted = true;
    editor.app.prefs.suggest = false;
    editor.app.extensions.start_test_host(
        &editor.ctx,
        dir,
        &dir.join("storage"),
        vec![serde_json::json!({"id":"oxide-fixtures.annotations","dir":fixture})],
    );
    editor.until("real inlay hint and resolved CodeLens", |app| {
        let d = app.doc();
        let layers = d.view.annotations.layers(d.b.revision, false);
        layers.hints.is_some() && !layers.lenses().is_empty()
    });
    let d = editor.app.doc();
    let layers = d.view.annotations.layers(d.b.revision, false);
    let hint = &layers.hints.as_ref().unwrap()[0];
    assert_eq!(hint.text, "argument:");
    assert_eq!(hint.edits, [(0..0, "argument: ".into())]);
    assert_eq!(layers.lenses()[0].title, "Insert prefix");
    let click = pos2(
        d.view.code.unwrap().left() + 8.,
        d.view.text_rect(0, 0).unwrap().top() - 8.,
    );
    editor.click(click);
    editor.until("CodeLens extension command", |app| {
        app.doc().b.text() == "lens "
    });
    let head = editor.app.doc().b.len();
    editor.app.doc_mut().b.set_cursor(head, false);
    editor.frame(vec![Event::Text("x".into())]);
    let ctx = editor.ctx.clone();
    editor.until("automatic inline extension suggestion", |app| {
        app.inline_ghost(&ctx).is_some()
    });
    assert_eq!(editor.app.inline_ghost(&ctx).unwrap().lines, ["automatic"]);
    editor.press(Key::Escape, Modifiers::NONE);
    editor.app.action(&ctx, Action::InlineTrigger);
    editor.until("manual inline extension suggestion", |app| {
        app.inline_ghost(&ctx).is_some()
    });
    assert_eq!(
        editor.app.inline_ghost(&ctx).unwrap().lines,
        ["manual value"]
    );
    editor.press(Key::ArrowRight, Modifiers::COMMAND);
    assert_eq!(editor.app.doc().b.text(), "lens xmanual");
    assert_eq!(editor.app.inline_ghost(&ctx).unwrap().lines, [" value"]);
    editor.press(Key::Tab, Modifiers::NONE);
    editor.until("inline acceptance command", |app| {
        app.doc().b.text().starts_with("accepted [")
    });
    assert_eq!(
        editor.app.doc().b.text(),
        "accepted [shown:automatic,rejected,shown:manual value,1:6] lens xmanual value"
    );
    editor.app.run_extension_command(&ctx, "fixture.references");
    editor.until("trusted extension reference pane", |app| {
        app.provider.modal()
    });
    editor.frame(vec![]);
    assert_eq!(editor.app.doc().b.primary().head, 1);
    assert!(
        ctx.memory(|m| m.area_rect(Id::new("reference-peek")))
            .is_some()
    );
    editor.press(Key::Escape, Modifiers::NONE);
    assert_eq!(
        fs::read_to_string(editor._project.path().join("editor.txt")).unwrap(),
        ""
    );
    editor.app.trusted = false;
    editor.frame(vec![]);
    assert!(!editor.app.extensions.running());
}

#[test]
#[ignore = "Requires the bundled Node and TypeScript runtime"]
fn external_changes_resync_the_inactive_type_script_file_and_active_member_list() {
    let mut editor = typescript_fixture();
    editor.app.duplicate_group(false);
    let sibling = editor._project.path().join("geometry.ts");
    let primary = editor._project.path().join("animation.ts");
    editor.app.open(sibling.clone());
    editor.frame(vec![]);
    let right = editor.app.second.unwrap();
    editor.until("sync sibling", |app| {
        app.language.synced.get(&sibling) == Some(&app.docs[right].b.revision)
    });
    editor.app.focus_group(false);
    let before = editor.app.docs[right].b.revision;
    fs::write(
        &sibling,
        "export const user = { displayName: 'Ada', count: 1 };\n",
    )
    .unwrap();
    let src = "import { user } from './geometry';\nuser.";
    fs::write(&primary, src).unwrap();
    editor.until("external changes synchronized", |app| {
        let inactive = app.docs[right].b.revision;
        app.doc().b.text() == src
            && inactive > before
            && app.language.synced.get(&sibling) == Some(&inactive)
            && app.language.synced.get(&primary) == Some(&app.doc().b.revision)
    });
    let head = editor.app.doc().b.len();
    editor.app.doc_mut().b.set_cursor(head, false);
    editor.press(Key::Space, Modifiers::COMMAND);
    editor.until("reloaded TypeScript members", |app| {
        app.suggest.items.iter().any(|i| i.label == "displayName")
    });
    assert!(editor.app.suggest.items.iter().any(|i| i.label == "count"));
    assert!(!editor.app.doc().dirty() && !editor.app.docs[right].dirty());
    assert_eq!(fs::read_to_string(primary).unwrap(), src);
}

#[test]
fn keyword_lists_are_shared_with_notebooks_and_sql_matches_casing() {
    for (ext, word) in [
        ("go", "func"),
        ("python", "def"),
        ("jl", "function"),
        ("r", "TRUE"),
        ("cpp", "namespace"),
        ("luau", "type"),
    ] {
        assert!(
            intelligence::keywords(ext)
                .split_whitespace()
                .any(|s| s == word)
        );
    }
    for (prefix, expected) in [("SE", "SELECT"), ("se", "select")] {
        let d = Doc::new("demo.sql".into(), prefix, None);
        assert!(
            intelligence::local_items(&d, 2, prefix)
                .iter()
                .any(|item| item.label == expected)
        );
    }
}
