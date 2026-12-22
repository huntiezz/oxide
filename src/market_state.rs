//! The installed search is immediate. Explicit gallery text starts a
//! debounced request. Cancellation drops receivers before a new selection.
use super::*;
use marketplace::{Details, Listing, Query};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Tab {
    #[default]
    Details,
    Features,
    Changelog,
    Dependencies,
    Versions,
}

type DocumentResult = Result<Details, String>;
#[derive(Default)]
pub struct Browser {
    pub collapsed: bool,
    pub tab: Tab,
    pub remote: Option<Listing>,
    pub details: Option<Details>,
    pub issue: Option<String>,
    pub focus_row: Option<usize>,
    pub keyboard: bool,
    pub generation: u64,
    pub(super) reveal: Option<String>,
    deferred: Option<(String, Instant)>,
    documentation: Option<Receiver<DocumentResult>>,
}

impl Browser {
    pub fn loading(&self) -> bool {
        self.documentation.is_some()
    }
    pub fn pending(&self) -> bool {
        self.deferred.is_some()
    }
    pub(super) fn cancel(&mut self) {
        self.reveal = None;
        self.deferred = None;
        self.collapsed = false;
        self.keyboard = false;
        self.focus_row = None;
        self.generation = self.generation.wrapping_add(1);
    }
    fn schedule(&mut self, raw: &str, now: Instant) {
        let q = Query::parse(raw);
        self.deferred = (!raw.trim().is_empty() && !q.local() && q.error.is_none())
            .then(|| (raw.to_owned(), now + Duration::from_millis(365)));
    }
    fn due(&mut self, ctx: &Context, now: Instant, raw: &str, visible: bool) -> bool {
        let Some((saved, at)) = &self.deferred else {
            return false;
        };
        if !visible || saved != raw {
            self.deferred = None;
            return false;
        }
        if now >= *at {
            self.deferred = None;
            true
        } else {
            ctx.request_repaint_after(*at - now);
            false
        }
    }
    pub(super) fn poll(&mut self, active: Option<&str>) {
        if active.is_none() {
            self.remote = None;
            self.documentation = None;
            self.details = None;
            self.issue = None;
            return;
        }
        let Some(receiver) = &self.documentation else {
            return;
        };
        match receiver.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.issue = Some("The extension details worker stopped.".into())
            }
            Ok(Ok(details)) => self.details = Some(details),
            Ok(Err(message)) => self.issue = Some(message),
        }
        self.documentation = None;
    }
}

impl Manager {
    pub fn changed_query(&mut self, ctx: &Context) {
        self.cancel_search();
        self.hint.clear();
        let now = Instant::now();
        self.browser.schedule(&self.query, now);
        if self.browser.pending() {
            ctx.request_repaint_after(Duration::from_millis(365));
        }
    }
    pub(super) fn automatic_search(&mut self, ctx: &Context, visible: bool) {
        if self.browser.due(ctx, Instant::now(), &self.query, visible) && !cfg!(test) {
            self.search_market(ctx, false);
        }
    }
    pub fn apply_query(&mut self, ctx: &Context, query: Query) {
        self.query = query.field();
        self.changed_query(ctx);
        if !query.local() {
            self.search_market(ctx, false);
            self.browser.reveal = query.exact;
        }
    }
    pub fn select_entry(&mut self, ctx: &Context, id: &str, remote: bool) {
        self.browser.deferred = None;
        self.browser.reveal = None;
        self.browser.tab = Tab::Details;
        self.browser.documentation = None;
        self.browser.remote = None;
        self.browser.details = None;
        self.browser.issue = None;
        self.selected = Some(id.into());
        let local = self.packages.iter().find(|p| p.id == id);
        let item = self.results.iter().find(|p| p.id == id);
        if remote && let Some(item) = item {
            let item = item.clone();
            self.browser.remote = Some(item.clone());
            let (send, recv) = mpsc::channel();
            self.browser.documentation = Some(recv);
            let repaint = ctx.clone();
            thread::spawn(move || {
                let _ = send.send(marketplace::details(&item));
                repaint.request_repaint();
            });
        } else if let Some(pkg) = local {
            let pkg = pkg.clone();
            let (send, recv) = mpsc::channel();
            self.browser.documentation = Some(recv);
            let repaint = ctx.clone();
            thread::spawn(move || {
                let _ = send.send(Ok(Details::from_local(&pkg)));
                repaint.request_repaint();
            });
        } else {
            self.selected = None;
        }
    }
    pub(super) fn after_change(&mut self, ctx: &Context) {
        self.icons.retain(|name, _| name.starts_with("market/"));
        if let Some(id) = self.selected.clone()
            && self.browser.remote.is_none()
        {
            let tab = self.browser.tab;
            self.select_entry(ctx, &id, false);
            self.browser.tab = tab;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_current_visible_complete_query_reaches_the_registry() {
        let mut b = Browser::default();
        let ctx = Context::default();
        let t = Instant::now();
        for local in [
            "",
            " ",
            "@installed secret",
            "@disabled",
            "@vscode local",
            "@en",
            "@id:partial",
            "@nonesuch",
        ] {
            b.schedule(local, t);
            assert!(!b.pending(), "{local}");
        }
        b.schedule("abc", t);
        assert!(b.pending());
        assert!(!b.due(&ctx, t + Duration::from_millis(300), "abc", true));
        let later = t + Duration::from_secs(2);
        assert!(!b.due(&ctx, later, "abc", false));
        assert!(!b.pending());
        b.schedule("first", t);
        assert!(!b.due(&ctx, later, "second", true));
        b.schedule("second", t);
        assert!(b.due(&ctx, later, "second", true));
        assert!(!b.due(&ctx, later, "second", true));
    }
    #[test]
    fn stale_documentation_is_never_attached_to_a_different_entry() {
        let mut b = Browser::default();
        let (send, recv) = mpsc::channel();
        b.documentation = Some(recv);
        b.poll(None);
        assert!(send.send(Ok(Details::default())).is_err());
        assert!(b.details.is_none() && !b.loading());
    }
}
