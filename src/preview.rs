//! Each editor group has its own presentation of a shared document. A
//! Markdown source and its rendered view use the same rope and undo stack.
use super::*;
use Action::*;
#[path = "preview_decode.rs"]
mod decode;
#[path = "preview_document.rs"]
mod document;
#[path = "preview_links.rs"]
mod links;
#[path = "preview_markdown.rs"]
mod markdown;
#[path = "preview_image.rs"]
mod photo;
#[path = "preview_scroll.rs"]
mod rail;
#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
#[path = "preview_typeset.rs"]
mod typeset;
#[cfg(feature = "visual-tests")]
#[path = "preview_visual.rs"]
mod visual;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum View {
    Source,
    Preview,
    Beside,
}
pub(crate) enum State {
    Image(Box<photo::Viewer>),
    Markdown(Box<markdown::Viewer>),
}
impl State {
    pub(crate) fn picture() -> Self {
        Self::Image(Box::default())
    }
    pub(crate) fn markdown(&self) -> bool {
        matches!(self, Self::Markdown(_))
    }
}
pub(crate) fn bitmap(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "jpe" | "gif" | "webp" | "bmp" | "ico"
    )
}
pub(crate) fn md_ext(ext: &str) -> bool {
    matches!(
        ext,
        "md" | "mdx" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdwn" | "mdtxt" | "mdtext"
    )
}
impl App {
    pub(crate) fn image_available(&self, ix: usize) -> bool {
        self.docs.get(ix).is_some_and(|doc| {
            doc.path.is_some()
                && (doc.binary.is_some() && bitmap(&doc.ext.to_ascii_lowercase())
                    || doc.binary.is_none() && doc.ext.eq_ignore_ascii_case("svg"))
        })
    }
    pub(crate) fn markdown_available(&self, ix: usize) -> bool {
        self.docs.get(ix).is_some_and(|doc| {
            doc.binary.is_none()
                && (md_ext(&doc.ext.to_ascii_lowercase())
                    || doc.language_id.as_deref() == Some("markdown"))
        })
    }
    pub(crate) fn markdown_preview(&self, ix: usize, right: bool) -> bool {
        self.docs
            .get(ix)
            .and_then(|d| d.group_cursor(right))
            .is_some_and(|(_, v)| v.preview.as_ref().is_some_and(State::markdown))
    }
    pub(crate) fn image_mode(&mut self, ix: usize, enabled: bool) {
        if ix >= self.docs.len() {
            return;
        }
        if !enabled {
            if matches!(self.docs[ix].view.preview, Some(State::Image(_))) {
                self.docs[ix].view.preview = None;
            }
            return;
        }
        if !self.image_available(ix) {
            self.notice("Open a supported image file first.");
            return;
        }
        self.activate(ix);
        self.find.visible = false;
        self.docs[ix].view.preview = Some(State::picture());
    }
    pub(crate) fn markdown_mode(&mut self, ix: usize, view: View) {
        if !self.markdown_available(ix) {
            self.notice("Open a Markdown file first.");
            return;
        }
        self.activate(ix);
        self.find.visible = false;
        let mode = self.docs[ix]
            .view
            .preview
            .as_ref()
            .is_some_and(State::markdown);
        match view {
            View::Source => {
                if mode {
                    self.docs[ix].view.preview = None;
                    self.docs[ix].view.markdown_tab = true;
                }
            }
            View::Preview => {
                if !mode {
                    self.docs[ix].view.markdown_tab = true;
                    self.docs[ix].view.preview = Some(State::Markdown(Box::default()));
                }
            }
            View::Beside => {
                let source = self.focus_right;
                self.docs[ix].view.preview = None;
                self.docs[ix].view.markdown_tab = false;
                self.duplicate_group(false);
                self.docs[ix].view.markdown_tab = false;
                self.docs[ix].view.preview = Some(State::Markdown(Box::default()));
                self.focus_group(source);
            }
        }
    }
    pub(crate) fn has_markdown_tab(&self, ix: usize, side: bool) -> bool {
        self.docs
            .get(ix)
            .and_then(|d| d.group_cursor(side))
            .is_some_and(|(_, v)| v.markdown_tab)
    }
    pub(crate) fn close_markdown_tab(&mut self, ix: usize, side: bool, preview: bool) {
        if let Some(doc) = self.docs.get_mut(ix) {
            doc.in_group(side, |d| {
                d.view.markdown_tab = false;
                if preview {
                    d.view.preview = None;
                } else if d.view.preview.is_none() {
                    d.view.preview = Some(State::Markdown(Box::default()));
                }
            });
        }
        self.focus_tab = true;
    }
    pub(crate) fn active_preview(&self) -> bool {
        !self.welcome
            && self.extensions.selected.is_none()
            && self.multiple.is_none()
            && self.review.is_none()
            && self.doc().view.preview.is_some()
    }
    pub(crate) fn preview_status(&self) -> Option<(String, String, String)> {
        if !self.active_preview() {
            return None;
        }
        match self.doc().view.preview.as_ref()? {
            State::Image(image) => image.status(),
            State::Markdown(_) => None,
        }
    }
    pub(crate) fn preview_command(&mut self, action: Action) {
        let ix = self.current();
        if self.welcome || self.extensions.selected.is_some() || self.multiple.is_some() {
            self.notice("Open a file in the editor first.");
            return;
        }
        match action {
            ImageOpen => self.image_mode(ix, true),
            MarkdownPreview => self.markdown_mode(ix, View::Preview),
            MarkdownSource => self.markdown_mode(ix, View::Source),
            MarkdownBeside => self.markdown_mode(ix, View::Beside),
            MarkdownToggle => self.markdown_mode(
                ix,
                if self.active_preview() {
                    View::Source
                } else {
                    View::Preview
                },
            ),
            _ => {
                if let Some(State::Image(view)) = &mut self.docs[ix].view.preview {
                    view.command(action);
                } else {
                    self.notice("Open an image preview first.");
                }
            }
        }
    }
    pub(crate) fn preview_intercept(&mut self, ctx: &Context, action: Action) -> bool {
        if action == Close
            && !self.welcome
            && self.review.is_none()
            && self.multiple.is_none()
            && self.extensions.selected.is_none()
            && self.has_markdown_tab(self.current(), self.focus_right)
        {
            self.close_markdown_tab(self.current(), self.focus_right, self.active_preview());
            return true;
        }
        if !self.active_preview() {
            return false;
        }
        let markdown = self
            .doc()
            .view
            .preview
            .as_ref()
            .is_some_and(State::markdown);
        let ix = self.current();
        match action {
            Copy if !markdown => {
                if let Some(State::Image(view)) = &self.docs[ix].view.preview {
                    view.copy(ctx);
                }
            }
            Find | Line if !markdown => {
                self.image_mode(ix, false);
                return false;
            }
            Find | Replace | Line | Rename | QuickFix | Format | FormatSelection
            | ChangeEncoding | ChangeEol | ChangeLanguage | ChangeIndent
                if markdown =>
            {
                self.markdown_mode(ix, View::Source);
                return false;
            }
            BinaryText if !markdown && self.doc().binary.is_none() => self.image_mode(ix, false),
            BinaryHex | BinaryBits | BinaryArchive | BinaryReload if !markdown => {
                self.image_mode(ix, false);
                return false;
            }
            Save | SaveAs | RevertFile if !markdown => {
                self.notice("Images are read-only. Use the hex editor to save a byte selection.")
            }
            Copy | SelectAll => {}
            Undo | Redo | Paste | Cut | Replace | Format | FormatSelection | Comment
            | DeleteLine | Duplicate | Suggest | Snippets | Rename | QuickFix | ChangeLanguage
            | ChangeEncoding | ChangeEol | ChangeIndent | Review | NextMatch | PreviousMatch
            | AllMatches | Above | Below | MoveNextMatch | MovePreviousMatch | InlineAccept
            | InlineLine | InlineWord | CursorsLineEnds | CursorsTop | CursorsBottom => {
                self.notice("Switch back to the source editor to make changes.");
            }
            _ => return false,
        }
        true
    }
    pub(crate) fn preview_key(
        &mut self,
        ctx: &Context,
        key: Key,
        mods: Modifiers,
        focused: bool,
    ) -> bool {
        if self.welcome
            || self.multiple.is_some()
            || self.review.is_some()
            || self.extensions.selected.is_some()
            || focused
        {
            return false;
        }
        if mods.command
            && mods.shift
            && !mods.alt
            && key == Key::V
            && self.markdown_available(self.current())
        {
            self.action(ctx, MarkdownToggle);
            return true;
        }
        if !self.active_preview() {
            return false;
        }
        if let Some(State::Image(view)) = &mut self.doc_mut().view.preview {
            if key == Key::C && mods.command && !mods.shift && !mods.alt {
                view.copy(ctx);
                return true;
            }
            return view.key(key, mods);
        }
        if let Some(State::Markdown(m)) = &mut self.doc_mut().view.preview
            && m.rail.key(key, mods)
        {
            return true;
        }
        if key == Key::Escape && self.second.is_none() {
            self.action(ctx, MarkdownSource);
            return true;
        }
        false
    }
    pub(crate) fn preview_view(&mut self, ui: &mut Ui, ix: usize, active: bool) -> bool {
        let Some(mut state) = self.docs[ix].view.preview.take() else {
            return false;
        };
        let result = match &mut state {
            State::Image(view) => view.render(ui, &self.docs[ix], active).map(Request::Action),
            State::Markdown(view) => view.render(ui, &self.docs[ix], &self.project, active),
        };
        self.docs[ix].view.preview = Some(state);
        if let Some(request) = result {
            if !active && !matches!(request, Request::Scroll(_)) {
                self.activate(ix);
            }
            match request {
                Request::Scroll(byte) => {
                    let doc = &mut self.docs[ix];
                    let row = doc.b.rope.byte_to_line(byte.min(doc.b.rope.len_bytes()));
                    doc.in_group(!doc.group.right, |d| {
                        if d.view.preview.is_none() {
                            d.view.reveal_range(row, row, 3);
                        }
                    });
                    ui.ctx().request_repaint();
                }
                Request::Action(action) => self.action(ui.ctx(), action),
                Request::Check(task) => {
                    let doc = &mut self.docs[ix];
                    if !doc.b.read_only && task.byte < doc.b.rope.len_bytes() {
                        let old = doc.b.rope.byte(task.byte);
                        if matches!((task.checked, old), (true, b'x' | b'X') | (false, b' ')) {
                            let i = doc.b.rope.byte_to_char(task.byte);
                            doc.b
                                .replace_range(i, i + 1, if task.checked { " " } else { "x" });
                            ui.ctx().request_repaint();
                        }
                    }
                }
                Request::Source(byte) => {
                    let mirrored =
                        self.second.is_some() && self.docs[ix].contains_group(!self.focus_right);
                    if mirrored && !self.markdown_preview(ix, !self.focus_right) {
                        self.focus_group(!self.focus_right);
                        self.activate(ix);
                    } else {
                        self.markdown_mode(ix, View::Source);
                    }
                    let doc = &mut self.docs[ix];
                    doc.b.set_cursor(
                        doc.b.rope.byte_to_char(byte.min(doc.b.rope.len_bytes())),
                        false,
                    );
                    doc.view.reveal = true;
                }
                Request::Open(path, root, fragment) => {
                    if links::local_file(&path, &root).is_err()
                        || crate::workspace_actions::is_workspace_file(&path)
                    {
                        self.notice("The linked file is unavailable or outside this workspace.");
                    } else {
                        self.open(path.clone());
                        if self.doc().path.as_deref() == Some(&path)
                            && self.markdown_available(self.current())
                        {
                            self.markdown_mode(self.current(), View::Preview);
                            if !fragment.is_empty()
                                && let Some(State::Markdown(m)) = &mut self.doc_mut().view.preview
                            {
                                m.anchor = Some(fragment);
                            }
                        }
                    }
                }
                Request::Notice(message) => self.notice(message),
            }
        }
        true
    }
}
enum Request {
    Action(Action),
    Notice(&'static str),
    Check(document::Task),
    Open(PathBuf, PathBuf, String),
    Source(usize),
    Scroll(usize),
}
