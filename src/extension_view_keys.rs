//! List navigation dispatches selection separately from activation. A cursor
//! movement must not execute a contributed row command.
use super::*;

impl Pane {
    pub(super) fn request(&self, action: &str, key: Option<u64>) -> Value {
        let mut value =
            json!({"op":"treeControl","action":action,"id":self.data.id,"seq":self.data.seq});
        if let Some(key) = key {
            value["key"] = json!(key);
        }
        value
    }
    pub(super) fn choose(
        &mut self,
        index: usize,
        modifiers: Modifiers,
        invoke: bool,
    ) -> Option<Value> {
        let key = self.data.rows.get(index)?.key;
        let old = self.data.selection.clone();
        let multi = self.data.multiple;
        if multi && modifiers.shift {
            let from = self.index(self.anchor).unwrap_or(index);
            self.data.selection = self.data.rows[from.min(index)..=from.max(index)]
                .iter()
                .map(|r| r.key)
                .collect();
        } else if multi && modifiers.command {
            let selected = &mut self.data.selection;
            if selected.contains(&key) {
                selected.retain(|v| *v != key)
            } else {
                selected.push(key)
            }
            self.anchor = Some(key);
        } else {
            self.data.selection = vec![key];
            self.anchor = Some(key);
        }
        self.cursor = Some(key);
        let activate = invoke && !(multi && (modifiers.command || modifiers.shift));
        if !activate && old == self.data.selection {
            return None;
        }
        let mut event = self.request(if activate { "invoke" } else { "selection" }, Some(key));
        event["selection"] = json!(self.data.selection);
        Some(event)
    }
    pub(super) fn expand(&self, key: u64, open: bool) -> Value {
        let mut event = self.request("expand", Some(key));
        event["expanded"] = json!(open);
        event
    }
    pub(super) fn menu_command(&self, button: u64, row: Option<u64>) -> Value {
        let mut event = self.request("menu", row);
        event["actionKey"] = json!(button);
        event
    }
    fn typeahead(&mut self, input: &str) -> Option<usize> {
        let now = Instant::now();
        if self
            .typed_at
            .is_none_or(|t| now.saturating_duration_since(t) > Duration::from_millis(850))
        {
            self.typed.clear();
        }
        self.typed_at = Some(now);
        let text = input.to_lowercase();
        let cycle = self.typed == text && text.chars().count() == 1;
        if !cycle && self.typed.len() < 256 {
            self.typed.push_str(&text);
        }
        let start = if self.typed == text {
            self.index(self.cursor).map_or(0, |i| i + 1)
        } else {
            self.index(self.cursor).unwrap_or_default()
        };
        let size = self.data.rows.len();
        (0..size).map(|pos| (pos + start) % size).find(|i| {
            self.data.rows[*i]
                .label
                .trim_start()
                .to_lowercase()
                .starts_with(&self.typed)
        })
    }
    fn move_to(&mut self, index: usize, m: Modifiers, out: &mut Vec<Value>) {
        if m.command && !m.shift {
            self.cursor = self.data.rows.get(index).map(|v| v.key);
        } else {
            out.extend(self.choose(index, m, false));
        }
        self.scroll_to = Some(index);
    }
    fn keyboard(&mut self, ctx: &Context, event: &Event, out: &mut Vec<Value>) -> bool {
        if let Event::Key {
            key: Key::Escape,
            pressed: true,
            ..
        } = event
        {
            self.typed.clear();
            ctx.memory_mut(|m| m.surrender_focus(self.focus_id()));
            return true;
        }
        if let Event::Key {
            key: Key::F5,
            pressed: true,
            modifiers: Modifiers::NONE,
            ..
        } = event
        {
            out.push(self.request("refresh", None));
            return true;
        }
        let rows = &self.data.rows;
        if rows.is_empty() {
            return false;
        }
        let index = self.index(self.cursor).unwrap_or_default();
        let row = &rows[index];
        let key = row.key;
        let last = rows.len() - 1;
        let copy = matches!(event, Event::Copy);
        if copy {
            let labels = rows
                .iter()
                .filter(|r| self.data.selection.contains(&r.key))
                .map(|r| r.label.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            ctx.copy_text(if labels.is_empty() {
                row.label.clone()
            } else {
                labels
            });
            return true;
        }
        if let Event::Text(text) = event
            && !text.trim().is_empty()
        {
            if let Some(target) = self.typeahead(text) {
                self.move_to(target, Modifiers::NONE, out)
            }
            return true;
        }
        let Event::Key {
            key: press,
            pressed: true,
            modifiers: m,
            ..
        } = *event
        else {
            return false;
        };
        if m.alt {
            return false;
        }
        let next = match press {
            Key::ArrowUp => index.saturating_sub(1),
            Key::ArrowDown => (index + 1).min(last),
            Key::Home => 0,
            Key::End => last,
            Key::PageUp => index.saturating_sub(self.page.max(1)),
            Key::PageDown => (index + self.page.max(1)).min(last),
            Key::ArrowLeft if row.branch && row.expanded => {
                out.push(self.expand(key, false));
                return true;
            }
            Key::ArrowLeft => rows[..index]
                .iter()
                .rposition(|r| r.depth < row.depth)
                .unwrap_or(index),
            Key::ArrowRight if row.branch && !row.expanded => {
                out.push(self.expand(key, true));
                return true;
            }
            Key::ArrowRight
                if row.branch && rows.get(index + 1).is_some_and(|r| r.depth > row.depth) =>
            {
                index + 1
            }
            Key::ArrowRight => index,
            Key::Enter if !m.command => {
                out.extend(self.choose(index, Modifiers::NONE, true));
                return true;
            }
            Key::Space if row.checked.is_some() && !m.command => {
                out.push(self.request("check", Some(key)));
                return true;
            }
            Key::Space => {
                out.extend(self.choose(index, m, !m.command));
                return true;
            }
            Key::A if m.command && self.data.multiple => {
                self.data.selection = rows.iter().map(|r| r.key).collect();
                let mut event = self.request("selection", Some(key));
                event["selection"] = json!(self.data.selection);
                out.push(event);
                return true;
            }
            Key::F10 if m.shift => {
                self.scroll_to = Some(index);
                self.menu = Some(key);
                return true;
            }
            _ => return false,
        };
        self.typed.clear();
        self.move_to(next, m, out);
        true
    }
}
impl App {
    pub(crate) fn extension_views_keyboard(&mut self, ctx: &Context) -> bool {
        if !self.sidebar
            || self.zen
            || !self.trusted
            || !self.has_folder
            || self.extensions.modal()
            || self.palette.is_some()
            || self.menu.is_some()
            || self.trust_dialog
            || self.recorder.is_some()
            || self.provider.modal()
            || self.debug.modal()
            || self.agents.modal()
            || self.themes.is_open()
            || self.workbench.open
            || Popup::is_any_open(ctx)
            || !matches!(self.side, Side::Explorer | Side::ExtensionViews)
        {
            return false;
        }
        let Some(focus) = ctx.memory(|m| m.focused()) else {
            return false;
        };
        let views = &mut self.extensions.views;
        let Some(pane) = views
            .panes
            .values_mut()
            .find(|p| p.focus_id() == focus && views.watched.contains(&p.data.id))
        else {
            return false;
        };
        let mut actions = vec![];
        let mut consumed = false;
        let events = ctx.input(|i| i.events.clone());
        for event in &events {
            consumed |= pane.keyboard(ctx, event, &mut actions);
        }
        self.view_intents(ctx, actions);
        if consumed {
            ctx.request_repaint();
        }
        consumed
    }
}
