//! Notebook editing and explicit execution actions. No notebook data is used
//! in a process command line, and only approved kernels can run cells.
use super::*;
use Action::*;
impl Book {
    pub fn advance(&mut self, after: After) -> Result<(), &'static str> {
        if after == After::Stay {
            return Ok(());
        }
        let next = self.selected.saturating_add(1);
        let mut select = next;
        if after == After::Insert || next >= self.data.cells.len() {
            select = self.data.insert(next, Kind::Code)?;
        }
        self.select(select, true);
        Ok(())
    }
    fn edit(&mut self, action: Action, doc: &mut Doc) -> Result<(), &'static str> {
        let index = self.selected;
        if self.flight.is_some() {
            return Err("Stop the running cells before editing this notebook.");
        }
        if doc.b.read_only {
            return Err("This notebook is read-only.");
        }
        match action {
            NotebookCode | NotebookMarkdown | NotebookAbove => {
                let at = if action == NotebookAbove {
                    index
                } else {
                    index.saturating_add(1)
                };
                let kind = if action == NotebookMarkdown {
                    Kind::Markdown
                } else {
                    Kind::Code
                };
                let ix = self.data.insert(at, kind)?;
                self.select(ix, true);
            }
            NotebookClearAll => {
                for c in &mut self.data.cells {
                    c.clear();
                }
                self.cache = Default::default();
            }
            _ if self.data.cells.is_empty() => return Err("Insert a cell to get started."),
            NotebookMoveUp | NotebookMoveDown => {
                let to = if action == NotebookMoveUp {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(self.data.cells.len() - 1)
                };
                self.data.move_to(index, to);
                self.select(to, self.editing);
            }
            NotebookSplit => {
                let cell = &self.data.cells[index];
                let midpoint = self
                    .cache
                    .cursor
                    .get(&cell.id)
                    .copied()
                    .unwrap_or_else(|| cell.text.chars().count());
                let start = cell
                    .text
                    .char_indices()
                    .nth(midpoint)
                    .map_or(cell.text.len(), |(i, _)| i);
                let rest = cell.text[start..].to_owned();
                let kind = cell.kind;
                let ix = self.data.insert(index + 1, kind)?;
                self.data.cells[index].text.truncate(start);
                self.data.cells[index].edited();
                self.data.cells[ix].text = rest;
                self.data.cells[ix].edited();
                self.cache.invalidate(&self.data.cells[index].id);
                self.select(ix, true);
            }
            NotebookDelete => {
                self.cache.invalidate(&self.data.cells[index].id);
                self.data.remove(index);
                self.select(index, false);
            }
            NotebookClear => {
                self.data.cells[index].clear();
                self.cache.invalidate(&self.data.cells[index].id);
            }
            NotebookToCode | NotebookToMarkdown => {
                let kind = if action == NotebookToCode {
                    Kind::Code
                } else {
                    Kind::Markdown
                };
                self.data.cells[index].switch(kind)?;
                self.select(index, true);
            }
            NotebookEdit => self.select(index, true),
            NotebookQuitEdit => self.select(index, false),
            _ => return Err("Unsupported cell operation."),
        }
        self.commit(doc);
        Ok(())
    }
    pub fn search(&mut self, next: bool, backward: bool) {
        if self.search.query.is_empty() {
            self.search.current = None;
            return;
        }
        let q = self.search.query.to_lowercase();
        let size = self.data.cells.len();
        let step = usize::from(next);
        self.search.current = (step..step + size)
            .map(|d| {
                if backward {
                    (size + self.selected - d) % size
                } else {
                    (self.selected + d) % size
                }
            })
            .find(|&ix| self.data.cells[ix].text.to_lowercase().contains(&q));
        if let Some(ix) = self.search.current {
            self.select(ix, false);
        }
    }
    fn indices(&self, action: Action) -> Vec<usize> {
        self.data
            .cells
            .iter()
            .enumerate()
            .filter(|(ix, c)| {
                c.kind == Kind::Code
                    && match action {
                        NotebookRunAll => true,
                        NotebookRunAbove => *ix < self.selected,
                        NotebookRunBelow => *ix >= self.selected,
                        NotebookSelect => false,
                        _ => *ix == self.selected,
                    }
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn compatible(&self, request: &Request, target: &Target) -> bool {
        if request.indices.is_empty() {
            return self
                .data
                .cells
                .iter()
                .filter(|c| c.kind == Kind::Code)
                .all(|cell| target.supports(cell.language(&self.data.language)));
        }
        request.indices.iter().all(|&ix| {
            self.data.cells.get(ix).is_some_and(|c| {
                c.kind == Kind::Code && target.supports(c.language(&self.data.language))
            })
        })
    }
    fn choose(
        &mut self,
        request: &Request,
        target: Target,
        ext: &crate::extensions::Manager,
    ) -> Result<(), String> {
        if self.data.revision != request.version || self.flight.is_some() {
            return Err("The notebook changed. Select the kernel again.".into());
        }
        if !self.compatible(request, &target) {
            return Err("This kernel does not support the selected cell language.".into());
        }
        let mut select = Value::Null;
        if let Target::Controller(pid, c) = &target {
            if Some(*pid) != ext.completion_host()
                || !ext.ready
                || self.host.sent != Some(request.version)
                || !self.host.controllers.contains(c)
            {
                return Err("This extension controller is no longer available.".into());
            }
            select = json!(c.key);
        }
        if self.target.as_ref() != Some(&target) {
            self.stop(&request.path, ext);
            if self.host.sent == Some(request.version) && self.host.pid == ext.completion_host() {
                ext.send(
                    json!({"op":"notebookControl","action":"select","version":request.version,
                    "path":request.path,"controller":select}),
                );
            }
            self.target = Some(target);
        }
        Ok(())
    }
    fn run(
        &mut self,
        ctx: &Context,
        request: &Request,
        target: Target,
        ext: &crate::extensions::Manager,
    ) -> Result<(), String> {
        self.choose(request, target.clone(), ext)?;
        if request.indices.is_empty() {
            return Err("Select a code cell to execute.".into());
        }
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        match target{
            Target::Python(python)=>{
                if self.session.is_none(){
                    let cwd=request.path.parent().ok_or("Missing notebook working directory.")?;
                    self.session=Some(kernel::Session::spawn(ctx,&python,cwd)?);
                }
                let cells=request.indices.iter().map(|&ix|{
                    let cell=&self.data.cells[ix];
                    json!({"id":cell.id,"index":ix,"text":cell.text})
                }).collect::<Vec<_>>();
                self.session.as_ref().unwrap().send(&json!({"ticket":ticket,"cells":cells}))?;
            }
            Target::Controller(_,c)=>{
                if !ext.send(json!({"op":"notebookControl","action":"run","path":request.path,
                    "version":request.version,"indices":request.indices,"controller":c.key,"ticket":ticket})){
                    return Err("The notebook controller stopped. Select another kernel.".into());
                }
            }
        }
        self.flight = Some(Flight {
            ticket,
            version: request.version,
            indices: request.indices.clone(),
            started: HashMap::new(),
            complete: HashSet::new(),
            previews: HashMap::new(),
            created: Instant::now(),
            after: request.after,
            selected: self.selected,
        });
        self.editing = false;
        self.approved = true;
        self.alert = None;
        ctx.request_repaint();
        Ok(())
    }
}
impl App {
    fn notebook_new(&mut self) {
        self.untitled += 1;
        let mut doc = Doc::untitled(self.untitled);
        doc.title.push_str(".ipynb");
        doc.ext = "ipynb".into();
        doc.uri = Some(format!("untitled:{}", doc.title));
        doc.b.insert("{\n \"cells\": [\n  {\"cell_type\":\"code\",\"execution_count\":null,\"id\":\"code-1\",\"metadata\":{},\"outputs\":[],\"source\":[]}\n ],\n \"metadata\": {\n  \"kernelspec\": {\"display_name\":\"Python 3\",\"language\":\"python\",\"name\":\"python3\"},\n  \"language_info\": {\"name\":\"python\"}\n },\n \"nbformat\": 4,\n \"nbformat_minor\": 5\n}\n");
        self.extensions.selected = None;
        let ix = self.add(doc);
        self.activate(ix);
        self.ensure_notebook(ix);
    }
    pub(crate) fn notebook_intercept(&mut self, ctx: &Context, action: Action) -> bool {
        if !self.active_notebook() {
            return false;
        }
        match action {
            Save => {
                self.save_doc(self.current(), false);
            }
            Find | Replace => {
                let ix = self.current();
                if self.ensure_notebook(ix) {
                    let path = key(self.doc()).unwrap().to_owned();
                    let book = self.notebooks.books.get_mut(&path).unwrap();
                    book.search.open = true;
                    book.search.focus = true;
                    if action == Replace {
                        book.alert = Some(
                            "For JSON replacement, reopen this notebook with Text Editor.".into(),
                        );
                    }
                }
            }
            Undo | Redo => {
                clear_focus(ctx);
                let path = key(self.doc()).unwrap().to_owned();
                if let Some(book) = self.notebooks.books.get_mut(&path) {
                    if book.flight.is_some() {
                        book.alert = Some("Stop the running cells before undoing changes.".into());
                        return true;
                    }
                    book.editing &= book.data.cells.get(book.selected).is_some();
                }
                let b = &mut self.doc_mut().b;
                if action == Undo {
                    b.undo();
                } else {
                    b.redo();
                }
                self.ensure_notebook(self.current());
            }
            Copy => {
                if let Some(cell) = key(self.doc())
                    .and_then(|path| self.notebooks.books.get(path))
                    .and_then(|b| b.data.cells.get(b.selected))
                {
                    ctx.copy_text(cell.text.clone());
                }
            }
            Suggest => {
                if let Some(path) = key(self.doc()).map(Path::to_owned)
                    && let Some(book) = self.notebooks.books.get_mut(&path)
                {
                    book.select(book.selected, true);
                    book.complete(true);
                }
            }
            Cut | Paste | SelectAll | NextMatch | PreviousMatch | MoveNextMatch
            | MovePreviousMatch | AllMatches | Above | Below | CursorsLineEnds | CursorsTop
            | CursorsBottom | Comment | Duplicate | DeleteLine | Format | FormatSelection
            | Rename | QuickFix | Snippets | InlineAccept | InlineLine | InlineWord
            | ChangeLanguage | Line => {
                self.notice("Edit the cell directly or reopen this notebook with Text Editor.");
            }
            _ => return false,
        }
        true
    }
    pub(crate) fn notebook_keyboard(
        &mut self,
        ctx: &Context,
        keypress: Key,
        m: Modifiers,
        focused: bool,
    ) -> bool {
        if !self.active_notebook() || self.notebooks.dialog.is_some() {
            return false;
        }
        let Some(path) = key(self.doc()).map(Path::to_owned) else {
            return false;
        };
        let editable = !self.doc().b.read_only;
        let opts = edit::TypeOptions::from(self.doc(), self);
        let Some(book) = self.notebooks.books.get_mut(&path) else {
            return false;
        };
        let focus = ctx.memory(|m| m.focused());
        let cell_focus =
            book.data.cells.get(book.selected).is_some_and(|cell| {
                focus == Some(view::cell_input(&path, &cell.id, self.focus_right))
            });
        if focused && !cell_focus {
            if book.search.open && keypress == Key::Escape {
                book.search.open = false;
                clear_focus(ctx);
                return true;
            }
            return false;
        }
        if editable
            && cell_focus
            && let Some(id) = focus
            && book.edit_key(ctx, id, keypress, m, opts)
        {
            ctx.input_mut(|input|input.events.retain(|e|{
                !matches!(e, Event::Key{key:k,pressed:true,..} if *k==keypress)
                    && !matches!(e,Event::Text(s) if (s==" "&&keypress==Key::Space)||s=="\n"||s=="\t")
            }));
            return true;
        }
        let no_mod = m.is_none();
        let action = match keypress {
            Key::Enter if m.shift && !m.alt && !m.command => NotebookRunAdvance,
            Key::Enter if m.command && !m.alt && !m.shift => NotebookRun,
            Key::Enter if m.alt && !m.command && !m.shift => NotebookRunInsert,
            Key::ArrowUp if m.alt && !m.command && !m.shift => NotebookMoveUp,
            Key::ArrowDown if m.alt && !m.command && !m.shift => NotebookMoveDown,
            Key::Z if m.command && !m.alt && !m.shift => Undo,
            Key::Y if m.command && !m.alt && !m.shift => Redo,
            Key::Z if m.command && m.shift && !m.alt => Redo,
            Key::Escape if book.search.open => {
                book.search.open = false;
                clear_focus(ctx);
                return true;
            }
            Key::Escape if book.editing => NotebookQuitEdit,
            _ if cell_focus || !no_mod => return false,
            Key::Enter => NotebookEdit,
            Key::A => NotebookAbove,
            Key::B => NotebookCode,
            Key::M => NotebookToMarkdown,
            Key::Y => NotebookToCode,
            Key::Delete => NotebookDelete,
            Key::ArrowUp | Key::ArrowDown => {
                let n = if keypress == Key::ArrowUp {
                    book.selected.saturating_sub(1)
                } else {
                    book.selected + 1
                };
                book.select(n, false);
                return true;
            }
            _ => return false,
        };
        // Prevent Ctrl/Shift+Enter from also inserting a newline into the cell
        // or a command-mode letter from reaching a newly focused text widget.
        ctx.input_mut(|input| {
            input.events.retain(|e| {
                !matches!(e,Event::Key{key:k,pressed:true,..} if *k==keypress)
                    && !matches!(e,Event::Text(_) if no_mod)
            })
        });
        self.action(ctx, action);
        true
    }
    pub(crate) fn notebook_command(&mut self, ctx: &Context, action: Action) {
        if action == NotebookNew {
            self.notebook_new();
            return;
        }
        let ix = self.current();
        if !self.active_notebook() || !self.ensure_notebook(ix) {
            self.notice("Open a Jupyter notebook (.ipynb) first.");
            return;
        }
        let path = key(&self.docs[ix]).unwrap().to_owned();
        let book = self.notebooks.books.get_mut(&path).unwrap();
        book.alert = None;
        match action {
            NotebookStop => {
                book.stop(&path, &self.extensions);
                book.alert = Some("Kernel stopped.".into());
                return;
            }
            NotebookSelect | NotebookRun | NotebookRunAdvance | NotebookRunInsert
            | NotebookRunAbove | NotebookRunBelow | NotebookRunAll => {}
            _ => {
                if let Err(e) = book.edit(action, &mut self.docs[ix]) {
                    book.alert = Some(e.into());
                }
                return;
            }
        }
        if book.flight.is_some() {
            book.alert = Some("Another cell is still running.".into());
            return;
        }
        if self.docs[ix].b.read_only {
            book.alert = Some("This notebook is read-only.".into());
            return;
        }
        let after = match action {
            NotebookRunAdvance => After::Next,
            NotebookRunInsert => After::Insert,
            _ => After::Stay,
        };
        let indices = book.indices(action);
        if action != NotebookSelect && indices.is_empty() {
            if matches!(action, NotebookRun | NotebookRunAdvance | NotebookRunInsert)
                && book
                    .data
                    .cells
                    .get(book.selected)
                    .is_some_and(|c| c.kind == Kind::Markdown)
            {
                book.editing = false;
                if let Err(e) = book.advance(after) {
                    book.alert = Some(e.into());
                }
                book.commit(&mut self.docs[ix]);
            } else {
                book.alert = Some("Select a code cell to execute.".into());
            }
            return;
        }
        if !self.trusted || !self.has_folder {
            self.trust_dialog = true;
            return;
        }
        let Some(root) = self.project.root_for(&path).filter(|_| path.is_file()) else {
            book.alert = Some(
                "Save this notebook in a trusted workspace folder before running cells.".into(),
            );
            return;
        };
        let request = Request {
            path: path.clone(),
            version: book.data.revision,
            indices,
            after,
        };
        if action != NotebookSelect
            && let Some(target) = book.target.clone()
        {
            if book.approved {
                if let Err(e) = book.run(ctx, &request, target, &self.extensions) {
                    book.stop(&path, &self.extensions);
                    book.alert = Some(e);
                }
            } else {
                self.notebooks.dialog = Some(Dialog::Review(request, target));
            }
            return;
        }
        let mut choices = kernel::interpreters(root)
            .into_iter()
            .map(Target::Python)
            .collect::<Vec<_>>();
        if let Some(pid) = book
            .host
            .pid
            .filter(|_| book.host.sent == Some(book.data.revision))
        {
            choices.extend(
                book.host
                    .controllers
                    .iter()
                    .cloned()
                    .map(|c| Target::Controller(pid, c)),
            );
        }
        choices.retain(|t| book.compatible(&request, t));
        self.notebooks.dialog = Some(Dialog::Select(request, choices));
    }
    pub(super) fn notebook_confirm(
        &mut self,
        ctx: &Context,
        request: Request,
        target: Target,
        run: bool,
    ) {
        let Some(ix) = self
            .docs
            .iter()
            .position(|doc| doc.path.as_deref() == Some(&request.path))
        else {
            return;
        };
        if !self.trusted
            || !self.has_folder
            || !self.project.contains(&request.path)
            || !request.path.is_file()
            || !self.active_notebook()
            || ix != self.current()
            || self.docs[ix].b.read_only
            || self.docs[ix].b.revision != request.version
        {
            self.notice("The notebook or workspace changed. Review the request again.");
            return;
        }
        let Some(book) = self.notebooks.books.get_mut(&request.path) else {
            return;
        };
        let result = if run {
            book.run(ctx, &request, target, &self.extensions)
        } else {
            book.choose(&request, target, &self.extensions)
        };
        if let Err(e) = result {
            book.stop(&request.path, &self.extensions);
            book.alert = Some(e);
        }
    }
}
