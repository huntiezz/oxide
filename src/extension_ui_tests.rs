use super::*;
use egui::Event as Input;
use serde_json::json;

struct View {
    app: App,
    ctx: Context,
    _dir: tempfile::TempDir,
    width: f32,
}
impl View {
    fn new(width: f32) -> Self {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![], None);
        app.trusted = true;
        app.prefs.auto_tools = false;
        app.extensions = extensions::Manager::default();
        for (i, (name, title, description)) in [
            ("one", "One Tool", "First package"),
            ("two", "Two Tool", "Second package"),
        ]
        .into_iter()
        .enumerate()
        {
            let folder = dir.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(
                folder.join("package.json"),
                json!({
                    "name":name,"publisher":"sample","version":"1.0.0","displayName":title,
                    "description":description,"keywords":["workbench"],
                    "contributes":{"debuggers":[{"type":name,"program":"debug.cjs"}]}
                })
                .to_string(),
            )
            .unwrap();
            let mut pkg = Package::parse(&folder, false).unwrap();
            pkg.enabled = i == 1;
            app.extensions.packages.push(pkg);
        }
        let mut view = Self {
            app,
            ctx,
            _dir: dir,
            width,
        };
        view.frame(vec![]);
        view
    }
    fn frame(&mut self, events: Vec<Input>) -> Vec<(String, Rect)> {
        let output = self.ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 630.))),
                events,
                focused: true,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        self.app.extensions_panel(ui);
                    });
                self.app.extension_dialogs(ctx);
            },
        );
        output
            .shapes
            .into_iter()
            .filter_map(|s| {
                if let Shape::Text(t) = s.shape {
                    Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                } else {
                    None
                }
            })
            .collect()
    }
    fn pointer(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Input::PointerMoved(pos),
            Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn click(&mut self, where_: &str) {
        let labels = self.frame(vec![]);
        let rect = locate(&labels, where_);
        self.pointer(rect.center(), true);
        self.pointer(rect.center(), false);
        self.frame(vec![]);
    }
    fn hit(&mut self, key: Key) {
        for pressed in [true, false] {
            self.frame(vec![Input::Key {
                key,
                modifiers: Modifiers::NONE,
                physical_key: Some(key),
                pressed,
                repeat: false,
            }]);
        }
    }
}
fn locate(labels: &[(String, Rect)], needle: &str) -> Rect {
    labels
        .iter()
        .find(|(text, _)| text == needle)
        .unwrap_or_else(|| panic!("Missing {needle} in {labels:?}"))
        .1
}
#[test]
fn local_extension_rows_keep_spacing_and_enable_needs_explicit_confirmation() {
    for width in [236., 304., 440.] {
        let mut view = View::new(width);
        let labels = view.frame(vec![]);
        let first = locate(&labels, "One Tool");
        let next = locate(&labels, "Two Tool");
        let desc = locate(&labels, "First package");
        let publisher = locate(&labels, "sample");
        let button = locate(&labels, "Enable");
        assert!((next.top() - first.top() - ROW).abs() <= 1.);
        assert!((desc.left() - first.left()).abs() < 2.);
        assert!(publisher.right() < button.left() && button.right() < width);
        let hover = view.frame(vec![Input::PointerMoved(button.center())]);
        assert_eq!(locate(&hover, "One Tool"), first);
        view.click("Enable");
        assert!(matches!(
            view.app.extensions.decision,
            Some(Decision::Enable(_))
        ));
        assert!(view.app.extensions.selected.is_none());
        view.hit(Key::Escape);
        assert!(view.app.extensions.decision.is_none());
        assert!(!view.app.extensions.packages[0].enabled);
        assert!(!view.app.extensions.running());
        let debuggers = view.app.extensions.debugger_contributions();
        assert_eq!(debuggers.len(), 1);
        assert_eq!(debuggers[0].1["type"], "two");
    }
}
#[test]
fn local_filter_menu_keyboard_selection_and_escape_stay_offline() {
    let mut view = View::new(340.);
    view.click(i::FILTER);
    view.click("Disabled");
    assert_eq!(view.app.extensions.query, "@disabled");
    let labels = view.frame(vec![]);
    locate(&labels, "One Tool");
    assert!(!labels.iter().any(|(s, _)| s == "Two Tool"));
    view.app.extensions.focus = true;
    view.frame(vec![]);
    view.frame(vec![Input::Text(" tag:workbench".into())]);
    assert!(!view.app.extensions.browser.pending());
    assert!(!view.app.extensions.searching());
    view.hit(Key::ArrowDown);
    view.hit(Key::Enter);
    assert_eq!(view.app.extensions.selected.as_deref(), Some("sample.one"));
    view.app.extensions.focus = true;
    view.frame(vec![]);
    view.hit(Key::Escape);
    assert!(view.app.extensions.query.is_empty());
    assert!(!view.app.extensions.searching());
    assert!(!view.app.extensions.running());
}

#[test]
fn extension_pack_review_needs_selected_items_and_explicit_confirmation() {
    let mut view = View::new(560.);
    view.app.extensions.review_related(
        "sample.pack".into(),
        [
            "sample.one",
            "other.first",
            "Other.FIRST",
            "sample.pack",
            "other.second",
            "invalid",
        ]
        .map(String::from)
        .to_vec(),
    );
    for _ in 0..2 {
        view.frame(vec![]);
    }
    let labels = view.frame(vec![]);
    locate(&labels, "Install 2");
    locate(&labels, "other.first");
    locate(&labels, "other.second");
    assert!(
        !labels
            .iter()
            .any(|(s, _)| s == "sample.one" || s == "invalid")
    );
    view.click("Select All");
    view.click("Install 0");
    assert!(view.app.extensions.modal() && !view.app.extensions.busy());
    view.click("other.second");
    locate(&view.frame(vec![]), "Install 1");
    view.hit(Key::Escape);
    assert!(!view.app.extensions.modal());
    assert!(!view.app.extensions.searching() && !view.app.extensions.busy());
    assert!(!view.app.extensions.running());
}
#[test]
fn extension_enable_dependency_review_precedes_any_registry_or_code_activity() {
    let mut view = View::new(560.);
    let mut package = view.app.extensions.packages[0].clone();
    package.main = Some(package.path.join("entry.js"));
    package.dependencies = vec!["other.extension".into()];
    view.app.extensions.packages[0] = package.clone();
    view.app.extensions.decision = Some(Decision::Enable(package));
    for _ in 0..2 {
        view.frame(vec![]);
    }
    view.click("Review Dependencies");
    assert_eq!(view.app.extensions.selected.as_deref(), Some("sample.one"));
    assert_eq!(view.app.extensions.browser.tab, Tab::Dependencies);
    assert!(!view.app.extensions.searching() && !view.app.extensions.busy());
    assert!(!view.app.extensions.running());
    assert!(!view.app.extensions.packages[0].enabled);
}

#[test]
fn disabling_a_dependency_lists_affected_packages_and_cancel_preserves_state() {
    let mut view = View::new(560.);
    let base = view.app.extensions.packages[1].clone();
    view.app.extensions.packages[0].enabled = true;
    view.app.extensions.packages[0].dependencies = vec![base.id.clone()];
    view.app
        .extension_action(&view.ctx, Event::Disable(Box::new(base)));
    assert!(matches!(
        view.app.extensions.decision,
        Some(Decision::Disable(_))
    ));
    for _ in 0..2 {
        view.frame(vec![]);
    }
    let labels = view.frame(vec![]);
    locate(&labels, "Disable this extension?");
    locate(&labels, "sample.one");
    view.click("Cancel");
    assert!(view.app.extensions.packages.iter().all(|pkg| pkg.enabled));
    assert!(!view.app.extensions.busy());
    view.app.extensions.packages[0].paused = true;
    view.app.extensions.packages[0].enabled = false;
    view.click("Review");
    assert_eq!(view.app.extensions.selected.as_deref(), Some("sample.one"));
    assert_eq!(view.app.extensions.browser.tab, Tab::Dependencies);
    assert!(!view.app.extensions.searching() && !view.app.extensions.running());
}
