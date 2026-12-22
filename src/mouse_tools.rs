//! Pointer-driven language requests are independent of caret-based help.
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
    verbosity: Option<lsp::Verbosity>,
    ext: String,
    size: f32,
}

#[derive(Clone, Copy)]
struct ExtensionRequest {
    origin: (usize, u64, usize),
    ticket: u64,
    level: u8,
    pointer: bool,
}

#[derive(Default)]
pub struct MouseTools {
    extension: Option<ExtensionRequest>,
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

    fn begin_extension_hover(&mut self, origin: (usize, u64, usize), pointer: bool, level: u8) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.extension = Some(ExtensionRequest {
            origin,
            pointer,
            level: level.min(32),
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
        });
    }
    pub(crate) fn extension_request(&self) -> Option<(u64, u8)> {
        self.extension.map(|r| (r.ticket, r.level))
    }
    pub(crate) fn cancel_extension_hover(&mut self) {
        self.extension = None;
    }

    fn dismiss(&mut self, pos: Option<Pos2>) {
        if self.extension.is_some_and(|r| r.pointer) {
            self.extension = None;
        }
        self.intent = None;
        self.dismissed = pos;
    }
}

impl App {
    pub(crate) fn extension_hover(&mut self, pos: usize, pointer: bool, level: u8) -> bool {
        if !self.extensions.running() {
            return false;
        }
        let origin = (self.current(), self.doc().b.revision, pos);
        self.language
            .mouse
            .begin_extension_hover(origin, pointer, level);
        if self.extension_provider("hover", pos) {
            return true;
        }
        self.language.mouse.cancel_extension_hover();
        false
    }

    /// The host may also initiate a plain hover through showHover. Only a
    /// matching ticket can target a pointer or replace a verbosity request.
    pub(crate) fn receive_extension_hover(&mut self, pos: usize, response: &serde_json::Value) {
        let doc = self.doc();
        if pos > doc.b.len() {
            return;
        }
        let origin = (self.current(), doc.b.revision, pos);
        let head = doc.b.primary().head;
        let (row, col) = doc.b.row_col(pos);
        let mouse = &mut self.language.mouse;
        let request = match response.get("ticket") {
            Some(ticket) => {
                let Some(r) = mouse.extension else { return };
                if ticket.as_u64() != Some(r.ticket) || origin != r.origin {
                    return;
                }
                mouse.extension = None;
                Some(r)
            }
            None if pos == head => None,
            None => return,
        };
        let text = response["text"].as_str().unwrap_or("").trim();
        if text.is_empty() || response["handled"] == false {
            return;
        }
        let info = &response["verbosity"];
        let verbosity = info["level"].as_u64().filter(|n| *n <= 32).map(|n| {
            let level = n as u8;
            lsp::Verbosity {
                level,
                more: level < 32 && info["more"] == true,
                less: level > 0 && info["less"] == true,
                extension: true,
            }
        });
        if let (Some(r), Some(v)) = (request, verbosity)
            && r.level != v.level
        {
            return;
        }
        if request.is_some_and(|r| r.pointer) {
            if let Some(intent) = &mut mouse.intent
                && intent.sent
                && (intent.doc, intent.revision) == (origin.0, origin.1)
                && (intent.symbol.row, intent.symbol.column) == (row, col)
                && (verbosity.is_some() || intent.verbosity.is_none())
            {
                intent.text = Some(text.chars().take(16384).collect());
                intent.verbosity = verbosity;
            }
        } else if pos == head && (verbosity.is_some() || self.language.verbosity.is_none()) {
            self.language.dismiss_hints();
            self.language.verbosity = verbosity;
            self.language.hover =
                Some((origin.0, origin.1, pos, text.chars().take(16384).collect()));
        }
    }
    pub(super) fn mouse_hover_with(
        &mut self,
        path: &Path,
        row: usize,
        column: usize,
        text: &str,
        verbosity: Option<lsp::Verbosity>,
    ) -> bool {
        let current = self.current();
        let doc = &self.docs[current];
        let mouse = &mut self.language.mouse;
        if !mouse
            .request
            .as_ref()
            .is_some_and(|(p, r, c)| p == path && (*r, *c) == (row, column))
        {
            // An extension may have answered before the built-in server.
            // Retain its controls for the same caret location.
            return self.language.verbosity.is_some_and(|v| v.extension)
                && self
                    .language
                    .hover
                    .as_ref()
                    .is_some_and(|(ix, rev, head, _)| {
                        *ix == current
                            && *rev == doc.b.revision
                            && doc.b.row_col(*head) == (row, column)
                    });
        }
        mouse.request = None;
        if let Some(intent) = &mut mouse.intent
            && intent.sent
            && intent.doc == current
            && doc.path.as_deref() == Some(path)
            && intent.revision == doc.b.revision
            && (intent.symbol.row, intent.symbol.column) == (row, column)
            && !text.trim().is_empty()
            && !intent.verbosity.is_some_and(|v| v.extension)
        {
            intent.text = Some(text.chars().take(16384).collect());
            intent.verbosity = verbosity;
        }
        true
    }

    fn pointer_definition(&mut self, ctx: &Context, target: PointerTarget) {
        clear_focus(ctx);
        self.language.pending = None;
        self.language.dismiss_hints();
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
            .find(|entry| entry.line != target.row && entry.label == name)
            .map(|entry| entry.line)
    }

    pub fn mouse_tools(&mut self, ctx: &Context) {
        let current = self.current();
        let doc = &self.docs[current];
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
            if let Some(level) = draw_popup(ctx, intent) {
                let target = intent.symbol;
                if intent.verbosity.is_some_and(|v| v.extension) {
                    self.extension_hover(doc.b.pos(target.row, target.column), true, level);
                } else if let Some(path) = &doc.path
                    && let Some(intelligence::Client::TypeScript(client)) = &self.language.client
                {
                    client.hover_at(path, target.row, target.column, level);
                    mouse.request = Some((path.clone(), target.row, target.column));
                }
            }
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
                verbosity: None,
                ext: doc.ext.clone(),
                size: self.prefs.size,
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
        let extension = self.extension_hover(self.doc().b.pos(target.row, target.column), true, 0);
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
        if extension {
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

fn draw_popup(ctx: &Context, intent: &mut Intent) -> Option<u8> {
    let help = language_ui::Help::Hover {
        text: intent.text.as_deref()?,
        ext: &intent.ext,
        verbosity: intent.verbosity,
    };
    let reply = language_ui::help_popup(
        ctx,
        Id::new("symbol_documentation"),
        intent.symbol.rect,
        intent.size,
        help,
    );
    intent.popup = Some(reply.rect);
    reply.verbosity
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
    fn extension_verbosity_tracks_the_requested_pointer_and_drops_superseded_tickets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.ts");
        fs::write(&path, "🙂 area(3);").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.path().to_owned(), vec![path.clone()], None);
        app.doc_mut().b.set_cursor(2, false);
        let origin = (app.current(), app.doc().b.revision, 2);
        let answer = |ticket: u64, level: u8, text: &str| {
            serde_json::json!({"ticket":ticket, "text":text, "handled":true,
            "verbosity":{"level":level, "more":true, "less":true}})
        };
        let mouse = &mut app.language.mouse;
        mouse.begin_extension_hover(origin, false, 0);
        let old = mouse.extension_request().unwrap().0;
        mouse.begin_extension_hover(origin, false, 1);
        let key = mouse.extension_request().unwrap().0;
        app.receive_extension_hover(2, &answer(old, 0, "obsolete"));
        app.receive_extension_hover(3, &answer(key, 1, "other"));
        assert!(app.language.hover.is_none());
        app.receive_extension_hover(2, &answer(key, 1, "expanded"));
        assert_eq!(app.language.hover.as_ref().unwrap().3, "expanded");
        assert!(
            app.language
                .verbosity
                .is_some_and(|v| v.extension && v.level == 1 && v.more && v.less)
        );
        assert!(app.mouse_hover_with(&path, 0, 2, "slow native answer", None));
        app.language.hover = None;
        app.language.verbosity = None;
        app.doc_mut().b.set_cursor(0, false);
        let mouse = &mut app.language.mouse;
        mouse.intent = Some(Intent {
            doc: origin.0,
            revision: origin.1,
            at: 0.,
            sent: true,
            symbol: PointerTarget {
                point: Pos2::ZERO,
                rect: Rect::NOTHING,
                row: 0,
                column: 2,
                start: 2,
                end: 6,
                definition: false,
            },
            text: None,
            popup: None,
            verbosity: None,
            ext: "ts".into(),
            size: 14.,
        });
        mouse.begin_extension_hover(origin, true, 0);
        let key = mouse.extension_request().unwrap().0;
        app.receive_extension_hover(2, &answer(key, 0, "pointer"));
        let intent = app.language.mouse.intent.as_ref().unwrap();
        assert_eq!(intent.text.as_deref(), Some("pointer"));
        assert!(intent.verbosity.is_some_and(|v| v.extension && !v.less));
        assert!(app.language.hover.is_none());
        let mouse = &mut app.language.mouse;
        mouse.begin_extension_hover(origin, true, 1);
        let late = mouse.extension_request().unwrap().0;
        mouse.dismiss(None);
        app.doc_mut().b.set_cursor(2, false);
        app.receive_extension_hover(2, &answer(late, 1, "late"));
        assert!(app.language.hover.is_none());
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
