//! Parameter help has its own lifecycle. A member completion inside an
//! argument must not cancel the pending signature (or vice versa).
use crate::{App, Language, lsp::SignatureHelp};
use eframe::egui::Context;
use ropey::Rope;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Call {
    open: usize,
    argument: usize,
}

/// Only keeps an existing hint anchored while the authoritative provider
/// resolves the new argument. Labels, overloads and active ranges always
/// come from the provider. Bound work independently of document size.
fn enclosing_call(rope: &Rope, head: usize, ext: &str) -> Option<Call> {
    let start = head.saturating_sub(4096);
    let mut chars = rope.get_slice(start..head)?.chars().enumerate().peekable();
    let hash_comment = matches!(ext, "py" | "pyi" | "rb" | "sh" | "ps1" | "r");
    let dash_comment = matches!(ext, "sql" | "lua" | "luau");
    let mut stack: Vec<(char, Call)> = Vec::new();
    let mut quote = None;
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' {
                chars.next();
            } else if c == q || (c == '\n' && q != '\x60') {
                quote = None;
            }
            continue;
        }
        let next = chars.peek().map(|&(_, c)| c);
        if (c == '/' && next == Some('/') && !hash_comment)
            || (c == '#' && hash_comment)
            || (c == '-' && next == Some('-') && dash_comment)
        {
            for (_, c) in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            chars.next();
            while let Some((_, c)) = chars.next() {
                if c == '*' && chars.next_if(|&(_, c)| c == '/').is_some() {
                    break;
                }
            }
            continue;
        }
        match c {
            '"' | '\'' | '\x60' => quote = Some(c),
            '(' | '[' | '{' => {
                if stack.len() == 128 {
                    return None;
                }
                stack.push((
                    c,
                    Call {
                        open: start + i,
                        argument: 0,
                    },
                ));
            }
            ')' | ']' | '}' => {
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if let Some(i) = stack.iter().rposition(|&(v, _)| v == open) {
                    stack.truncate(i);
                }
            }
            ',' => {
                if let Some(('(', call)) = stack.last_mut() {
                    call.argument += 1;
                }
            }
            _ => {}
        }
    }
    stack
        .into_iter()
        .rev()
        .find(|&(c, _)| c == '(')
        .map(|(_, call)| call)
}

type Origin = (usize, u64, usize);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Native(u64),
    Extension(u64),
}

#[derive(Default)]
pub(crate) struct Session {
    origin: Option<Origin>,
    call: Option<Call>,
    due: Option<f64>,
    awaiting: Option<Source>,
    pinned: Option<String>,
}

impl Session {
    fn issue(&mut self, source: fn(u64) -> Source) -> u64 {
        // IDs also survive language service restarts in the same window.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.awaiting = Some(source(id));
        id
    }
    pub(crate) fn extension_ticket(&self) -> Option<u64> {
        match self.awaiting {
            Some(Source::Extension(n)) => Some(n),
            _ => None,
        }
    }
    pub(crate) fn is_active(&self) -> bool {
        self.origin.is_some()
    }
}

impl Language {
    pub(crate) fn dismiss_hints(&mut self) {
        self.hints = Session::default();
        if self.signature.take().is_some() {
            self.hover = None;
        }
    }
    pub(crate) fn cycle_hints(&mut self, delta: isize) {
        if let Some(sig) = &mut self.signature {
            sig.cycle(delta);
            self.hints.pinned = Some(sig.active().label.clone());
            if let Some((_, _, _, text)) = &mut self.hover {
                *text = sig.text();
            }
        }
    }
}

impl App {
    fn hint_origin(&self) -> Option<Origin> {
        let doc = self.doc();
        let b = &doc.b;
        (!self.welcome
            && !self.provider.modal()
            && self.multiple.is_none()
            && self.review.is_none()
            && self.extensions.selected.is_none()
            && b.cursors.len() == 1
            && (b.primary().is_empty() || self.snippet.is_some())
            && b.rope.len_bytes() <= 2 * 1024 * 1024
            && doc.host_path().is_some())
        .then(|| (self.current(), b.revision, b.primary().head))
    }

    /// Manual commands and automatic triggers share the same controller.
    pub(crate) fn queue_hints(&mut self, ctx: &Context, delay: f64) {
        self.schedule_hints(ctx.input(|i| i.time) + delay);
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }
    pub(crate) fn schedule_hints(&mut self, due: f64) {
        let Some(origin) = self.hint_origin() else {
            self.language.dismiss_hints();
            return;
        };
        let d = self.doc();
        let call = enclosing_call(&d.b.rope, origin.2, &d.ext);
        self.anchor_hints(origin, call, due);
    }

    fn anchor_hints(&mut self, origin: Origin, call: Option<Call>, due: f64) {
        if self.language.hints.origin.map(|o| o.0) != Some(origin.0)
            || self.language.hints.call.map(|c| c.open) != call.map(|c| c.open)
        {
            self.language.dismiss_hints();
        }
        self.language.hints.origin = Some(origin);
        self.language.hints.call = call;
        self.language.hints.awaiting = None;
        self.language.hints.due = Some(due);
        if self.language.signature.is_some()
            && let Some(h) = &mut self.language.hover
        {
            (h.0, h.1, h.2) = origin;
        }
    }

    pub(crate) fn track_hints(&mut self, ctx: &Context) {
        let Some(old) = self.language.hints.origin else {
            return;
        };
        let Some(origin) = self.hint_origin().filter(|o| o.0 == old.0) else {
            self.language.dismiss_hints();
            return;
        };
        if origin == old {
            return;
        }
        let d = self.doc();
        let Some(call) = enclosing_call(&d.b.rope, origin.2, &d.ext) else {
            self.language.dismiss_hints();
            return;
        };
        let previous = self.language.hints.call;
        let same_call = previous.is_some_and(|p| p.open == call.open);
        let returning = previous.is_some_and(|p| p.open > call.open && origin.2 > p.open);
        if !same_call && !returning {
            self.language.dismiss_hints();
            return;
        }
        let delay = if previous == Some(call) { 0.125 } else { 0.045 };
        self.anchor_hints(origin, Some(call), ctx.input(|i| i.time) + delay);
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }

    pub(crate) fn update_hints(&mut self, ctx: &Context) {
        self.track_hints(ctx);
        let hints = &self.language.hints;
        let (Some((_, _, head)), Some(due)) = (hints.origin, hints.due) else {
            return;
        };
        if self.language.auto.loading() {
            return;
        }
        let now = ctx.input(|i| i.time);
        if now < due {
            ctx.request_repaint_after(Duration::from_secs_f64(due - now));
            return;
        }
        self.language.hints.due = None;
        self.sync_language(ctx, true);
        let d = self.doc();
        let (r, c) = d.b.row_col(head);
        if self.language.supports(&d.ext)
            && let Some(path) = d.path.clone()
            && let Some(client) = &mut self.language.client
        {
            let ticket = self.language.hints.issue(Source::Native);
            client.signature(&path, r, c, ticket);
        } else {
            self.request_extension_hint(head);
        }
    }

    fn request_extension_hint(&mut self, head: usize) {
        self.language.hints.issue(Source::Extension);
        if !self.extension_provider("signature", head) {
            self.language.dismiss_hints();
        }
    }

    pub(crate) fn resolve_hints(&mut self, source: Source, result: Option<SignatureHelp>) {
        let hints = &self.language.hints;
        let Some((ix, revision, head)) = self
            .hint_origin()
            .filter(|o| hints.origin == Some(*o) && hints.awaiting == Some(source))
        else {
            return;
        };
        let Some(mut help) = result else {
            if matches!(source, Source::Native(_)) {
                self.request_extension_hint(head);
            } else {
                self.language.dismiss_hints();
            }
            return;
        };
        if let Some(label) = &hints.pinned
            && let Some(index) = help.items.iter().position(|s| &s.label == label)
        {
            help.selected = index;
        }
        self.language.hints.awaiting = None;
        self.language.hover = Some((ix, revision, head, help.text()));
        self.language.signature = Some(help);
        self.language.verbosity = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(s: &str, ext: &str) -> Option<Call> {
        let r = Rope::from_str(s);
        enclosing_call(&r, r.len_chars(), ext)
    }
    #[test]
    fn replies_must_match_document_revision_caret_source_and_request() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.js");
        std::fs::write(&path, "f(1,2)").unwrap();
        let mut a = App::new(&ctx, dir.path().to_owned(), vec![path], None);
        a.doc_mut().b.set_cursor(2, false);
        a.schedule_hints(0.);
        let obsolete = a.language.hints.issue(Source::Extension);
        a.language.dismiss_hints();
        a.schedule_hints(0.);
        let ticket = a.language.hints.issue(Source::Extension);
        let help = || {
            crate::lsp::signature_help(&serde_json::json!({"signatures":[
                {"label":"f(x, y)","parameters":[{"label":[2,3]},{"label":[5,6]}]},
                {"label":"f(point)","parameters":[{"label":"point"}]}
            ]}))
        };
        a.resolve_hints(Source::Extension(obsolete), help());
        a.resolve_hints(Source::Native(ticket), help());
        assert!(a.language.signature.is_none());
        a.resolve_hints(Source::Extension(ticket), help());
        assert_eq!(
            a.language.signature.as_ref().unwrap().active().label,
            "f(x, y)"
        );
        a.language.cycle_hints(1);
        assert!(a.language.hover.as_ref().unwrap().3.contains("f(point)"));
        a.doc_mut().b.set_cursor(3, false);
        a.track_hints(&ctx);
        let next = a.language.hints.issue(Source::Extension);
        a.resolve_hints(Source::Extension(next), help());
        assert_eq!(
            a.language.signature.as_ref().unwrap().active().label,
            "f(point)"
        );
        let stale = a.language.hints.issue(Source::Extension);
        a.doc_mut().b.replace_range(2, 3, "3");
        a.resolve_hints(Source::Extension(stale), None);
        assert!(a.language.signature.is_some());
        a.track_hints(&ctx);
        let empty = a.language.hints.issue(Source::Extension);
        a.resolve_hints(Source::Extension(empty), None);
        assert!(a.language.signature.is_none() && a.language.hover.is_none());
    }
    #[test]
    fn only_direct_call_arguments_change_the_active_parameter() {
        let base = "🐻 outer(";
        for suffix in [
            "{x:1,y:2}, [a,b],",
            "nested(b,a), /* (, */ value,",
            "'a,b)', \"(,\",",
            "a, // x,(,\n b,",
        ] {
            assert_eq!(
                at(&format!("{base}{suffix}"), "ts"),
                Some(Call {
                    open: 7,
                    argument: 2
                })
            );
        }
        assert_eq!(
            at("f(a, g(\"(\",", "ts"),
            Some(Call {
                open: 6,
                argument: 1
            })
        );
        assert_eq!(
            at("f(a, g(\"(\",1)", "ts"),
            Some(Call {
                open: 1,
                argument: 1
            })
        );
        assert_eq!(at("f(a, g(\"(\",1))", "ts"), None);
        assert_eq!(
            at("f(a, # (,)\n b,", "py"),
            Some(Call {
                open: 1,
                argument: 2
            })
        );
        assert_eq!(
            at("f(a, -- (,)\n b,", "luau"),
            Some(Call {
                open: 1,
                argument: 2
            })
        );
        assert_eq!(at(&"(".repeat(200), "ts"), None);
    }
}
