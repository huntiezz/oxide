use super::*;
use Action::*;
impl Document {
    fn navigate(&mut self, key: Key, mods: Modifiers) -> bool {
        let at = self.position.head;
        let delta = self.cols * self.rows.max(1);
        let last = self.source.len.saturating_sub(1);
        let n = match key {
            Key::ArrowUp => at.saturating_sub(self.cols),
            Key::ArrowDown => at.saturating_add(self.cols),
            Key::ArrowLeft => at.saturating_sub(1),
            Key::ArrowRight => at.saturating_add(1),
            Key::PageUp => at.saturating_sub(delta),
            Key::PageDown => at.saturating_add(delta),
            Key::Home if mods.command => 0,
            Key::End if mods.command => last,
            Key::Home => at / self.cols * self.cols,
            Key::End => (at / self.cols * self.cols).saturating_add(self.cols - 1),
            _ => return false,
        };
        self.position
            .select(n.min(last), self.source.len, mods.shift);
        true
    }
    fn find_input(&mut self) {
        if !self.find.show {
            self.find.mode = if self.position.ascii {
                Mode::Text
            } else {
                self.mode
            };
        }
        self.find.show = true;
        self.find.focus = true;
        self.goto = None;
        self.message = None;
    }
    fn goto_input(&mut self) {
        self.goto = Some(String::new());
        self.focus_goto = true;
        self.find.show = false;
        self.message = None;
    }
    fn select_all(&mut self) {
        self.position.select(0, self.source.len, false);
        self.position
            .select(self.source.len.saturating_sub(1), self.source.len, true);
        self.position.reveal = false;
    }
}
impl App {
    pub(crate) fn binary_enabled(&self, ix: usize) -> bool {
        self.docs.get(ix).is_some_and(|d| d.binary.is_some())
    }
    pub(crate) fn active_binary(&self) -> bool {
        !self.welcome
            && self.review.is_none()
            && self.multiple.is_none()
            && self.extensions.selected.is_none()
            && self.doc().view.preview.is_none()
            && self.binary_enabled(self.current())
    }
    pub(crate) fn binary_mode(&mut self, ix: usize, archive: bool) {
        self.image_mode(ix, false);
        if let Some(view) = self.docs.get_mut(ix).and_then(|d| d.binary.as_mut()) {
            view.toggle_archive(archive);
            if !archive {
                view.change_mode(Mode::Hex);
            }
        }
    }
    pub(crate) fn binary_status(&self) -> Option<(String, String, &'static str)> {
        if !self.active_binary() {
            return None;
        }
        let view = self.doc().binary.as_ref()?;
        let r = view.range();
        let selection = r.end - r.start;
        Some((
            format!("Offset: 0x{:X}", view.position.head),
            if selection > 1 {
                format!("{selection} bytes selected")
            } else {
                format!("{} bytes", view.source.len)
            },
            view.mode.label(),
        ))
    }
    pub(crate) fn binary_intercept(&mut self, ctx: &Context, action: Action) -> bool {
        if !self.active_binary() {
            return false;
        }
        let view = self.doc_mut().binary.as_mut().unwrap();
        match action {
            Find => view.find_input(),
            Line => view.goto_input(),
            SelectAll => view.select_all(),
            Copy => view.copy(
                ctx,
                if view.position.ascii {
                    Mode::Text
                } else {
                    view.mode
                },
            ),
            Save | SaveAs => self.binary_command(ctx, BinarySave),
            Undo | Redo | Cut | Paste | Replace | Format | FormatSelection | Comment
            | DeleteLine | Duplicate | Suggest | Snippets | Rename | QuickFix | ChangeLanguage
            | ChangeEncoding | ChangeEol | ChangeIndent | Review | NextMatch | PreviousMatch
            | AllMatches | Above | Below | MoveNextMatch | MovePreviousMatch | InlineAccept
            | InlineLine | InlineWord | CursorsLineEnds | CursorsTop | CursorsBottom => {
                view.message(
                    "Read-only binary. Use Save Selection to create a copy.",
                    false,
                );
            }
            _ => return false,
        }
        true
    }
    pub(crate) fn binary_keyboard(
        &mut self,
        ctx: &Context,
        key: Key,
        m: Modifiers,
        focused: bool,
    ) -> bool {
        if !self.active_binary() {
            return false;
        }
        let view = self.doc_mut().binary.as_mut().unwrap();
        if key == Key::Escape && (view.goto.is_some() || view.find.show || view.job.is_some()) {
            if view.job.is_some() {
                view.cancel();
            } else {
                view.goto = None;
                view.find.show = false;
                view.message = None;
            }
            clear_focus(ctx);
            return true;
        }
        if key == Key::F3 && view.find.show && !view.find.text.is_empty() {
            view.search(ctx, m.shift);
            return true;
        }
        if focused || m.alt {
            return false;
        }
        if m.command {
            match key {
                Key::C => view.copy(
                    ctx,
                    if view.position.ascii {
                        Mode::Text
                    } else {
                        view.mode
                    },
                ),
                Key::A => view.select_all(),
                Key::Home | Key::End => return view.navigate(key, m),
                _ => return false,
            }
            return true;
        }
        view.navigate(key, m)
    }
    pub(crate) fn binary_command(&mut self, ctx: &Context, action: Action) {
        let ix = self.current();
        if self.welcome || self.extensions.selected.is_some() || self.multiple.is_some() {
            self.notice("Open a saved file first.");
            return;
        }
        if !self.binary_enabled(ix) || matches!(action, BinaryReload | BinaryText) {
            if self.docs[ix].dirty() {
                self.notice("Save your changes before switching viewers.");
                return;
            }
            let Some(path) = self.docs[ix].path.clone() else {
                self.notice("Open a saved file first.");
                return;
            };
            let next = if action == BinaryText {
                Doc::open(&path).map(Some)
            } else if matches!(
                action,
                BinaryHex | BinaryBits | BinaryArchive | BinaryReload
            ) {
                open_doc(&path, true)
            } else {
                self.notice("Open a binary file first.");
                return;
            };
            let mut next = match next {
                Ok(Some(doc)) => doc,
                Ok(None) => return,
                Err(e) => {
                    self.notice(format!("Could not open {} · {e}", name(&path)));
                    return;
                }
            };
            if action == BinaryText && next.binary.is_some() {
                self.notice("This file is binary. Use the ASCII column or Copy Selection as Text.");
                return;
            }
            if action == BinaryArchive && !next.binary.as_ref().is_some_and(|b| b.archive) {
                self.notice("Open a ZIP archive to browse its contents.");
                return;
            }
            if let Some(previous) = &self.docs[ix].binary
                && let Some(new) = next.binary.as_mut()
            {
                new.mode = previous.mode;
                new.position
                    .select(previous.position.head, new.source.len, false);
                new.little_endian = previous.little_endian;
            }
            next.group = std::mem::take(&mut self.docs[ix].group);
            next.in_group(!next.group.right, |d| {
                d.view.preview = None;
                d.view.markdown_tab = false;
            });
            self.notebook_will_reload(ix);
            self.docs[ix] = next;
            self.find.visible = false;
            self.snippet = None;
            self.language.dismiss_hints();
            self.outline_source = None;
            if action == BinaryText {
                self.prefs.languages.configure(&mut self.docs[ix], "");
                return;
            }
        }
        let view = self.docs[ix].binary.as_mut().unwrap();
        match action {
            BinaryHex => view.change_mode(Mode::Hex),
            BinaryBits => view.change_mode(Mode::Bits),
            BinaryArchive => {
                if view.archive {
                    view.toggle_archive(!view.archive_view);
                } else {
                    view.message("This file is not a ZIP archive.", true);
                }
            }
            BinaryGoto => view.goto_input(),
            BinaryFind => view.find_input(),
            BinaryCopy => view.copy(ctx, Mode::Hex),
            BinaryCopyText => view.copy(ctx, Mode::Text),
            BinaryCopyBits => view.copy(ctx, Mode::Bits),
            BinaryCopyOffset => ctx.copy_text(format!("0x{:X}", view.position.head)),
            BinaryInspector => view.inspector = !view.inspector,
            BinarySave => {
                let range = view.range();
                if range.is_empty() {
                    view.message("The file is empty.", true);
                    return;
                }
                let suggested = format!("selection-{:X}-{:X}.bin", range.start, range.end - 1);
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(format!("Save {} selected bytes", range.end - range.start))
                    .set_file_name(suggested)
                    .save_file()
                {
                    view.export(ctx, path);
                }
            }
            _ => {}
        }
    }
}
