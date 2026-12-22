//! Group-local tabs and views. A document has a single rope, change stream,
//! analysis cache and undo history even when it's open on both sides.
use super::*;

#[derive(Default)]
pub(crate) struct Slot {
    pub right: bool,
    parked: Option<Box<editor::View>>,
}

impl Doc {
    pub(super) fn contains_group(&self, right: bool) -> bool {
        self.group.right == right || self.group.parked.is_some()
    }

    pub(super) fn group_cursor(&self, right: bool) -> Option<(buffer::Cursor, &editor::View)> {
        let view = if self.group.right == right {
            &self.view
        } else {
            self.group.parked.as_deref()?
        };
        Some((self.b.group_cursor(right), view))
    }

    pub(super) fn in_group<T>(
        &mut self,
        right: bool,
        visit: impl FnOnce(&mut Doc) -> T,
    ) -> Option<T> {
        if !self.contains_group(right) {
            return None;
        }
        let current = self.group.right;
        self.display_group(right);
        let value = visit(self);
        self.display_group(current);
        Some(value)
    }

    fn display_group(&mut self, right: bool) {
        if let Some(other) = &mut self.group.parked {
            self.b.show_group(right);
            if self.group.right != right {
                self.group.right = right;
                std::mem::swap(&mut self.view, other.as_mut());
            }
        }
    }

    pub(super) fn attach_group(&mut self, right: bool) {
        if !self.contains_group(right) {
            let mut view = Box::<editor::View>::default();
            view.reveal = true;
            view.sticky = self.view.sticky;
            self.group.parked = Some(view);
            self.b.show_group(self.group.right);
        }
        self.display_group(right);
    }

    fn keep_group(&mut self, right: bool) {
        self.display_group(right);
        if self.group.parked.take().is_some() {
            self.b.exit_group();
        }
    }
}

impl App {
    pub(super) fn focus_group(&mut self, right: bool) {
        let Some(other) = self.second else {
            return;
        };
        if self.focus_right == right {
            return;
        }
        self.remember();
        self.suggest = Default::default();
        self.snippet = None;
        self.vim.reset();
        self.language.pending = None;
        self.language.dismiss_hints();
        self.focus_right = right;
        self.focus_tab = true;
        self.find.source = None;
        let ix = if right { other } else { self.active };
        self.docs[ix].display_group(right);
        self.docs[ix].b.focus_group();
    }

    pub(super) fn duplicate_group(&mut self, below: bool) {
        self.multiple = None;
        self.review = None;
        self.welcome = false;
        self.extensions.selected = None;
        self.groups_below = below;
        let current = self.current();
        let right = self.second.is_none() || !self.focus_right;
        if right {
            self.second = Some(current);
        } else {
            self.active = current;
        }
        self.docs[current].attach_group(right);
        self.focus_group(right);
        self.focus_tab = true;
        self.doc_mut().view.reveal = true;
    }

    pub(super) fn join_groups(&mut self) {
        if self.second.is_none() {
            return;
        }
        self.active = self.current();
        self.second = None;
        for doc in &mut self.docs {
            doc.keep_group(self.focus_right);
            doc.group.right = false;
        }
        self.focus_right = false;
        self.groups_below = false;
        self.focus_tab = true;
        self.find.source = None;
        self.suggest = Default::default();
    }

    pub(super) fn open_file_beside(&mut self, path: PathBuf) {
        let previous = self.current();
        let index = if let Some(ix) = self
            .docs
            .iter()
            .position(|d| d.path.as_ref() == Some(&path))
        {
            ix
        } else {
            match Doc::open(&path) {
                Ok(mut doc) => {
                    self.prefs.languages.configure(&mut doc, "");
                    doc.group.right = !self.focus_right;
                    self.docs.push(doc);
                    self.docs.len() - 1
                }
                Err(e) => {
                    self.notice(format!("{} · {e}", name(&path)));
                    return;
                }
            }
        };
        let right = !self.focus_right;
        self.remember();
        self.docs[index].attach_group(right);
        if right {
            self.second = Some(index);
        } else {
            self.active = index;
        }
        self.focus_group(right);
        self.activate(index);
        if previous == index {
            self.doc_mut().view.reveal = true;
        }
    }

    /// Closing a mirror never closes the underlying document. A dirty prompt
    /// belongs exclusively to the last view of the document.
    pub(super) fn close_split_view(&mut self, n: usize) {
        let Some(other) = self.second else {
            return;
        };
        let right = if self.docs[n].contains_group(self.focus_right) {
            self.focus_right
        } else {
            !self.focus_right
        };
        let keep = self.docs[n].contains_group(!right);
        if !keep && !self.can_close(n) {
            return;
        }
        self.multiple = None;
        self.review = None;
        self.welcome = false;
        self.vim.reset();
        self.snippet = None;
        self.suggest = Default::default();
        self.language.pending = None;
        self.language.dismiss_hints();
        self.outline_source = None;
        self.find.source = None;
        self.focus_tab = true;
        let selected = if right { other } else { self.active };
        let next = if n != selected {
            Some(selected)
        } else {
            self.docs
                .iter()
                .enumerate()
                .filter(|(ix, d)| *ix != n && (d.listed || d.dirty()) && d.contains_group(right))
                .min_by_key(|(ix, _)| (n.abs_diff(*ix), *ix < n))
                .map(|(ix, _)| ix)
        };
        if keep {
            self.docs[n].keep_group(!right);
        }
        if let Some(adjacent) = next {
            if right {
                self.second = Some(adjacent);
            } else {
                self.active = adjacent;
            }
            let side = self.focus_right;
            self.doc_mut().display_group(side);
        } else {
            self.focus_right = !right;
            self.join_groups();
        }
        if !keep {
            let old = self.docs.remove(n);
            if let Some(path) = old.path {
                if let Some(client) = &mut self.language.client {
                    client.close(&path);
                }
                self.language.synced.remove(&path);
                self.language.diags.remove(&path);
            }
            if self.active > n {
                self.active -= 1;
            }
            if let Some(ix) = &mut self.second
                && *ix > n
            {
                *ix -= 1;
            }
        }
        self.doc_mut().view.reveal = true;
    }

    pub(super) fn groups_ui(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        let mid = self.split_divider(ui, area);
        let mut a = area;
        let mut b = area;
        if self.groups_below {
            a.max.y = mid - 1.;
            b.min.y = mid + 1.;
        } else {
            a.max.x = mid - 1.;
            b.min.x = mid + 1.;
        }
        let click = ui.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(p) = click.filter(|p| ui.ctx().layer_id_at(*p) == Some(ui.layer_id())) {
            if a.contains(p) {
                self.focus_group(false);
            }
            if b.contains(p) {
                self.focus_group(true);
            }
        }
        for (right, rect) in [(false, a), (true, b)] {
            if self.second.is_none() {
                break;
            }
            ui.scope_builder(
                UiBuilder::new()
                    .id_salt(("editor-group", right))
                    .max_rect(rect),
                |ui| {
                    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                    if !self.zen {
                        self.group_tabs(ui, Some(right));
                    }
                    let Some(other) = self.second else {
                        return;
                    };
                    if self.welcome || self.review.is_some() || self.multiple.is_some() {
                        return;
                    }
                    let ix = if right { other } else { self.active };
                    self.docs[ix].display_group(right);
                    self.editor_view(ui, ix, right == self.focus_right);
                    if let Some(doc) = self.docs.get_mut(ix)
                        && self.second == Some(self.active)
                    {
                        doc.display_group(self.focus_right);
                    }
                },
            );
        }
    }
}
