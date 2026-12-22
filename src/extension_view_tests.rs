use super::*;
#[test]
fn tree_snapshots_drop_invalid_depth_duplicate_rows_and_stale_actions() {
    let mut pane = Pane::new("x");
    let accept = |p: &mut Pane, n: u64, rows: Value| {
        p.update(Snapshot::deserialize(&json!({"id":"x","seq":n,"rows":rows})).unwrap());
    };
    accept(
        &mut pane,
        4,
        json!([{"key":1,"label":"Root","branch":true}]),
    );
    accept(&mut pane, 5, json!([{"key":2,"depth":99}]));
    accept(&mut pane, 6, json!([{"key":3},{"key":3}]));
    accept(&mut pane, 3, json!([{"key":7}]));
    assert_eq!(pane.cursor, Some(1));
    assert_eq!(pane.data.seq, 4);
    assert_eq!(pane.data.rows[0].label, "Root");
}

pub(super) struct Workbench {
    pub(super) app: App,
    pub(super) ctx: Context,
    pub(super) _tmp: tempfile::TempDir,
}
impl Workbench {
    pub(super) fn new() -> Self {
        let ctx = Context::default();
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("demo.js");
        fs::write(&file, "let a = 1;").unwrap();
        let mut app = App::new(&ctx, tmp.path().to_path_buf(), vec![file], None);
        app.trusted = true;
        app.prefs.auto_tools = false;
        app.prefs.motion = false;
        app.visual_test = true;
        app.banner = false;
        app.zen = false;
        app.extensions = Manager::default();
        app.side(Side::Explorer);
        let mut w = Self {
            ctx,
            app,
            _tmp: tmp,
        };
        w.frame(vec![]);
        w
    }
    pub(super) fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        if self.app.extensions.running() {
            self.app.extension_tick(&self.ctx)
        }
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 760.))),
            events,
            focused: true,
            ..Default::default()
        };
        self.ctx.run(raw, |ctx| self.app.render(ctx))
    }
    pub(super) fn label(&mut self, label: &str) -> Pos2 {
        self.frame(vec![]);
        let current = self.frame(vec![]);
        current
            .shapes
            .iter()
            .find_map(|s| {
                if let Shape::Text(t) = &s.shape
                    && t.galley.text() == label
                {
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                panic!(
                    "Missing label {label}, rendered {:?}",
                    current
                        .shapes
                        .iter()
                        .filter_map(|s| if let Shape::Text(t) = &s.shape {
                            Some(t.galley.text())
                        } else {
                            None
                        })
                        .take(70)
                        .collect::<Vec<_>>()
                )
            })
    }
    pub(super) fn click(&mut self, label: &str) {
        let pos = self.label(label);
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
    pub(super) fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                modifiers,
                physical_key: Some(key),
                pressed,
                repeat: false,
            }]);
        }
        self.frame(vec![]);
    }
    #[track_caller]
    pub(super) fn until(&mut self, ready: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !ready(&self.app) {
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "No host update, state {:?}, status {:?}",
                self.app.extensions.views.watched,
                self.app.status
            );
            self.frame(vec![]);
            thread::sleep(Duration::from_millis(12));
        }
    }
}

#[test]
fn extension_activity_preserves_testing_and_rejects_untrusted_views() {
    let mut w = Workbench::new();
    let data = json!({"op":"treeView","action":"catalog","containers":[
        {"id":"custom","title":"Packages","icon":{"glyph":"package"},"views":[{"id":"pkg","title":"Registry"}]},
        {"id":"explorer","title":"Explorer","views":[{"id":"x","title":"Custom Files","collapsed":true}]}
    ]});
    w.app.trusted = false;
    w.app.extension_view_event(&data);
    assert!(w.app.extensions.views.groups.is_empty());
    w.app.trusted = true;
    w.app.extension_view_event(&data);
    assert_eq!(w.app.extension_explorer_height(580.), 28.);
    let outline = w.label("Outline");
    let section = w.label("Custom Files");
    assert!((outline.y - section.y - 28.).abs() < 1.5,"outline {outline:?} section {section:?}");
    w.click("Custom Files");
    assert!(w.app.extension_explorer_height(580.) > 120.);
    let icon = codicon("package").unwrap().to_string();
    let package = w.label(&icon);
    assert!(package.x < 47.);
    w.click(&icon);
    assert!(w.app.side == Side::ExtensionViews);
    w.label("Packages");
    w.label("Registry");
    w.click(&icon);
    assert!(!w.app.sidebar);
    w.app.side(Side::Testing);
    w.label("Testing");
    let catalog = w.app.extensions.views.group("custom").unwrap();
    assert_eq!(catalog.title, "Packages");
    w.app.extensions.stop();
    assert!(w.app.extensions.views.groups.is_empty());
}

#[test]
#[ignore = "Uses a local Node.js runtime and a disposable native view provider"]
fn native_tree_live_host_keyboard_activation_checkboxes_menus_visibility() {
    let mut w = Workbench::new();
    let root = w._tmp.path();
    let folder = root.join("provider");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("package.json"),json!({
        "name":"native","publisher":"fixture","version":"1.0.0","main":"./main.cjs",
        "contributes":{
            "viewsContainers":{"activitybar":[{"id":"native","title":"Packages","icon":"$(package)"}]},
            "views":{"native":[{"id":"native.list","name":"Registry"}]},
            "commands":[{"command":"native.inspect","title":"Examine"}],
            "menus":{"view/item/context":[{"command":"native.inspect","when":"view == native.list && viewItem == leaf"}]}
        }
    }).to_string()).unwrap();
    fs::write(folder.join("main.cjs"),r#"
const v=require('vscode');
exports.activate=()=>{
    const root={},first={},last={};
    const tree=v.window.createTreeView('native.list',{showCollapseAll:true,canSelectMany:true,treeDataProvider:{
        getChildren:n=>n?[first,last]:[root],
        getTreeItem(n){
            const item=new v.TreeItem(n===root?'Parent':n===first?'First':'Last',n===root?1:0);
            item.id=item.label;
            if(n!==root) {
                item.contextValue='leaf';
                item.checkboxState=0;
                item.command={command:'native.open',arguments:[n]};
            }
            return item;
        }
    }});
    v.commands.registerCommand('native.open',n=>{tree.message=n===first?'Opened First':'Opened Last';});
    v.commands.registerCommand('native.inspect',n=>{tree.message=n===first?'Inspected First':'Inspected Last';});
};
"#).unwrap();
    w.app.extensions.start_test_host(
        &w.ctx,
        root,
        &root.join("storage"),
        vec![json!({"id":"fixture.native","dir":folder})],
    );
    w.until(|a| a.extensions.ready && a.extensions.views.group("native").is_some());
    assert!(w.app.extensions.views.watched.is_empty());
    let icon = codicon("package").unwrap().to_string();
    w.click(&icon);
    w.until(|a| a.extensions.views.panes["native.list"].data.rows.len() == 1);
    let focus = w.app.extensions.views.panes["native.list"].focus_id();
    assert!(w.ctx.memory(|m| m.has_focus(focus)));
    w.key(Key::ArrowRight, Modifiers::NONE);
    w.until(|a| a.extensions.views.panes["native.list"].data.rows.len() == 3);
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::Space, Modifiers::NONE);
    w.until(|a| a.extensions.views.panes["native.list"].data.rows[1].checked == Some(true));
    w.key(Key::Enter, Modifiers::NONE);
    w.until(|a| a.extensions.views.panes["native.list"].data.message == "Opened First");
    w.key(Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(
        w.app.extensions.views.panes["native.list"]
            .data
            .selection
            .len(),
        2
    );
    w.key(Key::F10, Modifiers::SHIFT);
    w.click("Examine");
    w.until(|a| a.extensions.views.panes["native.list"].data.message == "Inspected Last");
    w.click("Last");
    w.until(|a| a.extensions.views.panes["native.list"].data.message == "Opened Last");
    w.key(Key::ArrowLeft, Modifiers::NONE);
    w.key(Key::ArrowLeft, Modifiers::NONE);
    w.until(|a| a.extensions.views.panes["native.list"].data.rows.len() == 1);
    w.key(Key::Escape, Modifiers::NONE);
    assert!(!w.ctx.memory(|m| m.has_focus(focus)));
    w.click(&icon);
    w.until(|a| a.extensions.views.watched.is_empty());
    assert!(
        w.app.extensions.views.panes["native.list"]
            .data
            .rows
            .is_empty()
    );
    assert_eq!(w.app.doc().b.text(), "let a = 1;");
    w.app.extensions.stop();
}
