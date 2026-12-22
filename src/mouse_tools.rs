//! Pointer-driven language requests are independent of caret-based help.
use crate::style::palette as colors;
use super::*;
use editor::PointerTarget;

const DWELL: f64 = 0.4;

struct Intent {
    doc: usize,
    revision: u64,
    symbol: PointerTarget,
    at: f64,
    sent: bool,
    text: Option<String>,
    popup: Option<Rect>,
}

#[derive(Default)]
pub struct MouseTools {
    intent: Option<Intent>,
    // Keep the address of a dismissed request to absorb its late reply
    // even when the caret happens to be on the same character.
    request: Option<(PathBuf, usize, usize)>,
    dismissed: Option<Pos2>,
}

impl MouseTools {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn dismiss(&mut self, pos: Option<Pos2>) {
        self.intent = None;
        self.dismissed = pos;
    }
}

impl App {
    pub fn mouse_hover(&mut self, path: &Path, row: usize, column: usize, text: &str) -> bool {
        let current = self.current();
        let doc = &self.docs[current];
        let mouse = &mut self.language.mouse;
        if !mouse
            .request
            .as_ref()
            .is_some_and(|(p, r, c)| p == path && (*r, *c) == (row, column))
        {
            return false;
        }
        mouse.request = None;
        if let Some(intent) = &mut mouse.intent
            && intent.sent
            && intent.doc == current
            && doc.path.as_deref() == Some(path)
            && intent.revision == doc.b.revision
            && (intent.symbol.row, intent.symbol.column) == (row, column)
            && !text.trim().is_empty()
        {
            intent.text = Some(text.chars().take(16384).collect());
        }
        true
    }

    fn pointer_definition(&mut self, ctx: &Context, target: PointerTarget) {
        clear_focus(ctx);
        self.language.pending = None;
        self.language.hover = None;
        self.suggest = Default::default();
        if self.language.supports(&self.doc().ext)
            && self.doc().b.rope.len_bytes() <= 2 * 1024 * 1024
            && let Some(path) = self.doc().path.clone()
        {
            self.sync_language(ctx, true);
            if let Some(client) = &mut self.language.client {
                client.definition(&path, target.row, target.column);
                return;
            }
        }
        if self.extension_provider("definition", self.doc().b.pos(target.row, target.column)) {
            return;
        }
        if let Some(row) = self.declaration_at(target) {
            self.remember();
            self.doc_mut().go(row, 0);
        } else {
            self.notice("No definition found in this file.");
        }
    }

    fn declaration_at(&mut self, target: PointerTarget) -> Option<usize> {
        let name = self
            .doc()
            .b
            .rope
            .slice(target.start..target.end)
            .to_string();
        self.update_outline();
        self.outline
            .iter()
            .find(|(row, _, label)| *row != target.row && label == &name)
            .map(|entry| entry.0)
    }

    pub fn mouse_tools(&mut self, ctx: &Context) {
        let current = self.current();
        let doc = self.doc();
        let revision = doc.b.revision;
        let pointer = doc.view.pointer;
        let (now, pos, pressed, interrupt) = ctx.input(|i| {
            (
                i.time,
                i.pointer.hover_pos(),
                i.pointer.any_down() || i.pointer.any_released(),
                !i.focused
                    || i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Text(_)
                                | Event::Paste(_)
                                | Event::Cut
                                | Event::Ime(_)
                                | Event::Key { pressed: true, .. }
                        )
                    }),
            )
        });
        if self.welcome
            || self.multiple.is_some()
            || self.review.is_some()
            || self.menu.is_some()
            || self.palette.is_some()
            || self.git_view.is_some()
            || self.trust_dialog
            || self.notifications
            || self.help
            || Popup::is_any_open(ctx)
            || interrupt
        {
            self.language.mouse.dismiss(pos);
            return;
        }
        if let Some(target) = pointer.filter(|t| t.definition) {
            self.language.mouse.dismiss(pos);
            self.pointer_definition(ctx, target);
            return;
        }
        if ctx.wants_keyboard_input()
            || self.language.hover.is_some()
            || !self.suggest.items.is_empty()
            || self.snippet.is_some()
            || !doc.view.ime.is_empty()
            || pos.is_none()
        {
            self.language.mouse.dismiss(pos);
            return;
        }
        let mouse = &mut self.language.mouse;
        if let Some(intent) = mouse.intent.as_mut()
            && intent.doc == current
            && intent.revision == revision
            && intent
                .popup
                .is_some_and(|rect| pos.is_some_and(|p| rect.expand(4.).contains(p)))
        {
            draw_popup(ctx, intent);
            return;
        }
        if pressed {
            mouse.dismiss(pos);
            return;
        }
        let Some(symbol) = pointer else {
            mouse.dismiss(None);
            return;
        };
        if mouse
            .dismissed
            .is_some_and(|p| p.distance(symbol.point) < 2.)
        {
            return;
        }
        mouse.dismissed = None;
        let same = mouse.intent.as_ref().is_some_and(|i| {
            i.doc == current
                && i.revision == revision
                && i.symbol.start == symbol.start
                && i.symbol.end == symbol.end
                && i.symbol.rect == symbol.rect
                && (i.sent || i.symbol.point.distance(symbol.point) < 2.)
        });
        if !same {
            mouse.intent = Some(Intent {
                doc: current,
                revision,
                symbol,
                at: now + DWELL,
                sent: false,
                text: None,
                popup: None,
            });
        }
        let Some(intent) = mouse.intent.as_mut() else {
            return;
        };
        if intent.sent {
            draw_popup(ctx, intent);
            return;
        }
        if now < intent.at {
            ctx.request_repaint_after(Duration::from_secs_f64(intent.at - now));
            return;
        }
        intent.sent = true;
        let target = intent.symbol;
        if self.language.supports(&self.doc().ext)
            && self.doc().b.rope.len_bytes() <= 2 * 1024 * 1024
            && let Some(path) = self.doc().path.clone()
        {
            self.sync_language(ctx, true);
            if let Some(client) = &mut self.language.client {
                client.hover(&path, target.row, target.column);
                self.language.mouse.request = Some((path, target.row, target.column));
                return;
            }
        }
        if self.extension_provider("hover", self.doc().b.pos(target.row, target.column))
            && let Some(path) = self.doc().path.clone()
        {
            self.language.mouse.request = Some((path, target.row, target.column));
            return;
        }
        // A small local buffer can show its declaration without launching a server.
        if self.doc().b.rope.len_bytes() <= 128 * 1024
            && let Some(row) = self.declaration_at(target)
        {
            let line = self.doc().b.line(row);
            if let Some(intent) = &mut self.language.mouse.intent {
                intent.text = Some(line.trim().chars().take(512).collect());
                draw_popup(ctx, intent);
            }
        }
    }
}

fn draw_popup(ctx: &Context, intent: &mut Intent) {
    let Some(text) = &intent.text else {
        return;
    };
    let screen = ctx.content_rect().shrink(5.);
    let width = (screen.width() - 20.).clamp(60., 430.);
    let rect = intent.symbol.rect;
    let x = rect
        .left()
        .min(screen.right() - width - 20.)
        .max(screen.left());
    let above = screen.bottom() - rect.bottom() < 150. && rect.top() - screen.top() > 150.;
    let (anchor, y, room) = if above {
        (
            Align2::LEFT_BOTTOM,
            rect.top() - 2.,
            rect.top() - screen.top(),
        )
    } else {
        (
            Align2::LEFT_TOP,
            rect.bottom() + 2.,
            screen.bottom() - rect.bottom(),
        )
    };
    let popup = Area::new(Id::new("symbol_documentation"))
        .pivot(anchor)
        .fixed_pos(pos2(x, y))
        .order(Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(colors().menu)
                .stroke(Stroke::new(1f32, colors().input_edge))
                .corner_radius(4)
                .inner_margin(9)
                .show(ui, |ui| {
                    ui.set_width(width);
                    ScrollArea::vertical()
                        .id_salt((intent.doc, intent.symbol.start))
                        .max_height((room - 22.).clamp(24., 210.))
                        .show(ui, |ui| {
                            let mut rows = text.lines();
                            if let Some(signature) = rows.next() {
                                ui.add(
                                    Label::new(RichText::new(signature).monospace().color(colors().text))
                                        .wrap(),
                                );
                            }
                            let docs = rows.take(100).collect::<Vec<_>>().join("\n");
                            if !docs.trim().is_empty() {
                                ui.separator();
                                ui.add(Label::new(docs.trim()).wrap());
                            }
                        });
                });
        });
    intent.popup = Some(popup.response.rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &Context, app: &mut App, time: f64, events: Vec<Event>, mods: Modifiers) {
        let input = RawInput {
            time: Some(time),
            events,
            modifiers: mods,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.render(ctx));
    }

    #[test]
    #[ignore = "Requires installed Node.js and TypeScript"]
    fn typescript_hover_and_definition_use_pointer_coordinates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.ts");
        fs::write(&path,"/** Computes area. */\nfunction area(x: number) { return x * x; }\n/* 🙂 */ area(3);\n").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![path], None);
        app.prefs = Settings {
            motion: false,
            ..Default::default()
        };
        app.doc_mut().go(2, 9);
        frame(&ctx, &mut app, 0., vec![], Modifiers::NONE);
        frame(&ctx, &mut app, 0.1, vec![], Modifiers::NONE);
        let point = app.doc().view.screen_cursor + vec2(2., -7.);
        app.doc_mut().go(0, 0);
        app.action(&ctx, Action::StartTools);
        assert!(app.language.client.is_some(), "{:?}", app.notices);
        frame(
            &ctx,
            &mut app,
            0.2,
            vec![Event::PointerMoved(point)],
            Modifiers::NONE,
        );
        let mut time = 0.7;
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            frame(&ctx, &mut app, time, vec![], Modifiers::NONE);
            if app
                .language
                .mouse
                .intent
                .as_ref()
                .and_then(|i| i.text.as_ref())
                .is_some_and(|s| s.contains("Computes area."))
            {
                break;
            }
            assert!(Instant::now() < deadline, "{:?}", app.language.status);
            time += 0.02;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(app.doc().b.primary().head, 0);
        assert!(app.language.hover.is_none());
        let mods = Modifiers {
            command: true,
            ctrl: true,
            ..Default::default()
        };
        for pressed in [true, false] {
            time += 0.02;
            frame(
                &ctx,
                &mut app,
                time,
                vec![Event::PointerButton {
                    pos: point,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: mods,
                }],
                mods,
            );
        }
        while app.doc().b.primary().head == 0 {
            assert!(Instant::now() < deadline, "{:?}", app.language.status);
            time += 0.02;
            frame(&ctx, &mut app, time, vec![], Modifiers::NONE);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(app.doc().b.row_col(app.doc().b.primary().head), (1, 9));
    }

    #[test]
    fn dwell_preserves_the_caret_and_control_click_follows_a_local_declaration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.rs");
        fs::write(&path, "fn area() {}\n\tarea();\n").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![path], None);
        app.prefs = Settings {
            auto_tools: false,
            motion: false,
            ..Default::default()
        };
        app.doc_mut().go(1, 2);
        frame(&ctx, &mut app, 0., vec![], Modifiers::NONE);
        frame(&ctx, &mut app, 0.1, vec![], Modifiers::NONE);
        let point = app.doc().view.screen_cursor + vec2(2., -7.);
        app.doc_mut().go(1, 0);
        let caret = app.doc().b.primary().head;
        frame(
            &ctx,
            &mut app,
            0.2,
            vec![Event::PointerMoved(point)],
            Modifiers::NONE,
        );
        let symbol = app
            .doc()
            .view
            .pointer
            .expect("pointer is inside an identifier");
        assert_eq!((symbol.row, symbol.column), (1, 2));
        frame(&ctx, &mut app, 0.5, vec![], Modifiers::NONE);
        assert!(app.language.mouse.intent.as_ref().unwrap().text.is_none());
        frame(&ctx, &mut app, 0.7, vec![], Modifiers::NONE);
        assert_eq!(app.doc().b.primary().head, caret);
        assert_eq!(
            app.language.mouse.intent.as_ref().unwrap().text.as_deref(),
            Some("fn area() {}")
        );
        let mods = Modifiers {
            command: true,
            ctrl: true,
            ..Default::default()
        };
        for (t, pressed) in [(0.8, true), (0.85, false)] {
            frame(
                &ctx,
                &mut app,
                t,
                vec![Event::PointerButton {
                    pos: point,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: mods,
                }],
                mods,
            );
        }
        assert_eq!(app.doc().b.primary().head, 0);
        assert!(app.language.mouse.intent.is_none());
    }
}
