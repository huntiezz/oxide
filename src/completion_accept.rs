//! Combine provider suggestions and commit each chosen item as one undo step.
use super::*;
use lsp::completion::{self, Command, Snapshot};
use serde_json::Value;

pub(crate) fn extension_completions(at: &Snapshot<'_>, items: &Value) -> Vec<Completion> {
    let head = at.origin.head;
    let prefix = syntax::prefix(at.rope, head).to_lowercase();
    let mut ranked = Vec::new();
    for entry in items.as_array().into_iter().flatten().take(4096) {
        let Some(item) = at.host(entry) else {
            continue;
        };
        let filter = item
            .edit
            .as_ref()
            .and_then(|e| e.filter.as_deref())
            .unwrap_or(&item.label);
        let range = item.edit.as_ref().and_then(|e| e.replace.as_ref());
        let filter_prefix = range
            .filter(|r| head.saturating_sub(r.start) <= 512)
            .map(|r| at.rope.slice(r.start..head).to_string().to_lowercase());
        let needle = filter_prefix.as_ref().unwrap_or(&prefix);
        let Some(rank) = completion::quality(needle, filter).or_else(|| {
            if prefix.is_empty() {
                None
            } else {
                completion::quality(&prefix, filter)
            }
        }) else {
            continue;
        };
        let order = entry["sortText"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&item.label)
            .to_owned();
        ranked.push((rank, order, item));
    }
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    ranked
        .into_iter()
        .take(100)
        .map(|(_, _, item)| item)
        .collect()
}

fn extension_item(item: &Completion) -> bool {
    item.edit.as_ref().is_some_and(|p| p.origin.host.is_some())
}
fn current(item: &Completion, doc: &Doc, host: Option<u32>) -> bool {
    let Some(plan) = &item.edit else {
        return true;
    };
    let origin = &plan.origin;
    let path = if let Some(pid) = origin.host {
        if host != Some(pid) {
            return false;
        }
        doc.host_path()
    } else {
        doc.path.as_deref()
    };
    path == Some(origin.path.as_path())
        && origin.revision == doc.b.revision
        && origin.head == doc.b.primary().head
        && plan.pending_import.is_none()
}

impl App {
    pub(crate) fn resolve_selection(&mut self) {
        let doc = self.doc();
        let Some(item) = self.suggest.items.get(self.suggest.selected) else {
            return;
        };
        let Some(plan) = item.edit.as_deref() else {
            return;
        };
        let Some(request) = &plan.resolve else { return };
        if self
            .suggest
            .resolution
            .is_some_and(|(key, _)| key == request.ticket)
            || self.suggest.origin != Some((self.current(), doc.b.revision, doc.b.primary().head))
            || !current(item, doc, None)
        {
            return;
        }
        if let Some(client) = &mut self.language.client {
            self.suggest.resolution = Some((request.ticket, Instant::now()));
            client.resolve(&plan.origin.path, request.clone());
        }
    }

    pub(crate) fn resolved_completion(
        &mut self,
        path: PathBuf,
        ticket: u64,
        detail: Option<completion::Detail>,
    ) {
        if self.suggest.resolution.map(|r| r.0) != Some(ticket) {
            return;
        }
        self.suggest.resolution = None;
        let doc = self.doc();
        if doc.path.as_ref() != Some(&path)
            || self.suggest.origin != Some((self.current(), doc.b.revision, doc.b.primary().head))
        {
            return;
        }
        // Never use an ordinal or label as the request identity. Different
        // providers can reorder the list and offer multiple identical names.
        let Some(item) = self.suggest.items.iter_mut().find(|item| {
            item.edit
                .as_ref()
                .and_then(|p| p.resolve.as_ref())
                .is_some_and(|req| req.ticket == ticket)
        }) else {
            return;
        };
        if let Some(plan) = &mut item.edit {
            plan.resolve = None;
        }
        if let Some(detail) = detail {
            if !detail.display.is_empty() {
                item.detail = detail.display;
            }
            if !detail.documentation.is_empty() {
                item.documentation = detail.documentation;
            }
        }
    }

    pub(crate) fn merge_completions(&mut self, mut items: Vec<Completion>, extension: bool) {
        let host = self.extensions.completion_host();
        let doc = self.doc();
        let head = doc.b.primary().head;
        let prefix = syntax::prefix(&doc.b.rope, head).to_lowercase();
        items.retain(|item| {
            if !current(item, doc, host) {
                return false;
            }
            let Some(plan) = &item.edit else {
                return true;
            };
            // A provider with an explicit replacement range can validly
            // expand an alias or snippet trigger quite different from its
            // display label. Preserve those edits and preselection.
            extension
                || prefix.is_empty()
                || plan.replace.is_some()
                || plan.preselect
                || completion::quality(&prefix, plan.filter.as_deref().unwrap_or(&item.label))
                    .is_some()
        });
        if items.is_empty() {
            return;
        }
        items.truncate(100);
        let old = std::mem::take(&mut self.suggest.items);
        let previous = old
            .get(self.suggest.selected)
            .filter(|_| self.suggest.selected != 0)
            .map(|i| (i.label.clone(), i.insert.clone(), i.detail.clone()));
        let mut local = Vec::new();
        let mut others = Vec::new();
        for item in old {
            if item.edit.is_none() {
                local.push(item);
            } else if extension_item(&item) != extension && current(&item, self.doc(), host) {
                others.push(item);
            }
        }
        // A late details response must not erase a JavaScript provider's ranges,
        // callback or snippets already contributed to the same popup.
        if extension {
            items.append(&mut others);
        } else {
            others.append(&mut items);
            items = others;
        }
        let labels: HashSet<_> = items.iter().map(|i| i.label.as_str()).collect();
        local.retain(|i| !labels.contains(i.label.as_str()));
        items.extend(local);
        items.truncate(250);
        self.suggest.selected = previous
            .and_then(|(label, text, detail)| {
                let same = |i: &Completion| i.label == label && i.insert == text;
                items
                    .iter()
                    .position(|i| same(i) && i.detail == detail)
                    .or_else(|| items.iter().position(same))
            })
            .or_else(|| {
                items
                    .iter()
                    .position(|i| i.edit.as_ref().is_some_and(|p| p.preselect))
            })
            .unwrap_or_default();
        self.suggest.items = items;
    }

    #[cfg(test)]
    pub(crate) fn accept(&mut self) {
        self.accept_suggestion(&Context::default(), false);
    }

    pub(crate) fn accept_suggestion(&mut self, ctx: &Context, replace: bool) {
        let mut suggest = std::mem::take(&mut self.suggest);
        if suggest.selected >= suggest.items.len() {
            return;
        }
        let item = suggest.items.swap_remove(suggest.selected);
        let ix = self.current();
        let doc = &self.docs[ix];
        let head = doc.b.primary().head;
        if suggest.origin != Some((ix, doc.b.revision, head))
            || doc.b.read_only
            || doc.b.cursors.len() != 1
            || !current(&item, doc, self.extensions.completion_host())
            || extension_item(&item) && !self.trusted
        {
            return;
        }

        let mut plan = item.edit;
        let explicit = plan.as_ref().and_then(|p| p.replace.clone());
        let range = if let Some(mut range) = explicit {
            if !replace && let Some(end) = plan.as_ref().and_then(|p| p.insert_end) {
                range.end = end;
            }
            range
        } else if !doc.b.primary().is_empty() {
            doc.b.primary().start()..doc.b.primary().end()
        } else {
            let mut start = head - syntax::prefix(&doc.b.rope, head).chars().count();
            if item.snippet
                && item.insert.starts_with('#')
                && start > 0
                && doc.b.rope.char(start - 1) == '#'
            {
                start -= 1;
            }
            let mut end = head;
            if replace {
                while end < doc.b.len() {
                    let ch = doc.b.rope.char(end);
                    if !ch.is_alphanumeric() && !matches!(ch, '_' | '$') {
                        break;
                    }
                    end += 1;
                }
            }
            start..end
        };
        let mut extra = plan
            .as_mut()
            .map_or_else(Vec::new, |p| std::mem::take(&mut p.additional));
        let Some(shifted) = completion::validate(&mut extra, &range, doc.b.len()) else {
            self.notice("The completion contains conflicting edits.");
            return;
        };
        let indent = plan.as_ref().and_then(|p| p.indent).unwrap_or(item.snippet);
        let command = plan.as_mut().and_then(|p| p.command.take());
        let doc = &mut self.docs[ix];
        let before = doc.b.revision;
        if item.snippet {
            let title = doc
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| doc.title.clone());
            self.snippet = snippet::Session::insert_at(
                &mut doc.b,
                &item.insert,
                &title,
                snippet::Placement {
                    range,
                    shifted,
                    extra,
                    indent,
                },
            );
        } else {
            let mut text = completion::normalized(&item.insert);
            if indent && text.contains('\n') {
                let (row, col) = doc.b.row_col(range.start);
                let leading: String = doc
                    .b
                    .rope
                    .line(row)
                    .chars()
                    .take(col)
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .collect();
                if text.len() + text.matches('\n').count().saturating_mul(leading.len())
                    > 1024 * 1024
                {
                    return;
                }
                text = text.replace('\n', &format!("\n{leading}"));
            }
            let cursor = shifted + text.chars().count();
            extra.push((range, text));
            if !doc.b.replace_ranges(extra) {
                return;
            }
            doc.b.set_cursor(cursor, false);
            self.snippet = None;
        }
        if before == doc.b.revision {
            return;
        }
        doc.view.reveal = true;
        self.language.pending = None;
        self.language.requested = None;
        self.language.waiting = None;
        self.sync_language(ctx, true);
        match command {
            Some(Command::Extension(key)) => {
                if let Some(host) = plan.as_ref().and_then(|p| p.origin.host)
                    && !self.completion_accepted(host, key)
                {
                    self.notice("The extension could not run its completion command.");
                }
            }
            Some(Command::ParameterHints) => self.queue_hints(ctx, 0.),
            Some(Command::TriggerSuggest) => {
                let b = &self.docs[ix].b;
                self.language.pending = Some((ix, b.revision, b.primary().head, 0.));
            }
            Some(Command::Server(params)) if self.trusted_file() => {
                if let Some(path) = self.docs[ix].path.as_deref()
                    && let Some(
                        Client::Protocol(client) | Client::Web(client) | Client::Luau(client),
                    ) = &mut self.language.client
                    && self.language.synced.get(path) == Some(&self.docs[ix].b.revision)
                {
                    client.execute_completion(path, params);
                }
            }
            _ => {}
        }
        ctx.request_repaint();
    }
}
