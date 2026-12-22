use super::*;
impl App {
    pub(crate) fn debug_toggle_breakpoint(&mut self, ctx: &Context, path: &Path, row: usize) {
        if self.has_folder && !self.project.contains(path) {
            self.notice("Open this file's folder before adding project breakpoints.");
            return;
        }
        let lines = Arc::make_mut(self.debug.breakpoints.entry(path.to_owned()).or_default());
        if lines.remove(&row).is_none() {
            lines.insert(row, Point::new());
        }
        if lines.is_empty() {
            self.debug.breakpoints.remove(path);
        }
        self.debug.sync(path);
        ctx.request_repaint();
    }

    pub(super) fn debug_root(&self) -> PathBuf {
        self.doc()
            .path
            .as_deref()
            .and_then(|p| self.project.root_for(p))
            .unwrap_or(&self.project.root)
            .to_owned()
    }
    fn debug_source(&self, root: &Path) -> Option<PathBuf> {
        let file = self.doc().path.as_ref()?;
        if file == &config::path(root) {
            return self
                .debug
                .catalog
                .as_ref()
                .filter(|(r, _)| r == root)
                .and_then(|(_, p)| p.clone());
        }
        if !self.project.contains(file) {
            return None;
        }
        Some(file.clone())
    }
    pub(super) fn debug_refresh(&mut self, force: bool) {
        if !self.has_folder || !self.trusted {
            return;
        }
        let root = self.debug_root();
        let file = self.debug_source(&root);
        if !force
            && self
                .debug
                .catalog
                .as_ref()
                .is_some_and(|(r, f)| r == &root && f == &file)
        {
            return;
        }
        let selected = self
            .debug
            .configs
            .get(self.debug.selected)
            .map(|c| c.name.clone());
        self.debug.error = None;
        self.debug.configs = match config::load(&root, file.as_deref()) {
            Ok(rows) => rows,
            Err(error) => {
                self.debug.error = Some(error);
                vec![]
            }
        };
        self.debug.selected = self
            .debug
            .configs
            .iter()
            .position(|row| Some(&row.name) == selected.as_ref())
            .unwrap_or_default();
        self.debug.catalog = Some((root, file));
    }
    pub(super) fn debug_failure(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.debug.error = Some(message.clone());
        self.notice(message);
    }

    fn review_debug(&mut self) {
        if !self.has_folder {
            self.notice("Open a folder to start debugging.");
            return;
        }
        if !self.trusted {
            self.trust_dialog = true;
            return;
        }
        if self.debug.modal() {
            return;
        }
        let root = self.debug_root();
        let config_path = config::path(&root);
        let dirty: Vec<_> = self
            .docs
            .iter()
            .enumerate()
            .filter(|(n, d)| {
                d.dirty()
                    && d.path
                        .as_ref()
                        .is_some_and(|p| *n == self.current() || p == &config_path)
            })
            .map(|(i, _)| i)
            .collect();
        if !dirty.is_empty() {
            let response=rfd::MessageDialog::new().set_title("Start Debugging")
                .set_description("Save changes in the active file and launch configuration before reviewing the debugger?")
                .set_buttons(rfd::MessageButtons::OkCancel).show();
            if response != rfd::MessageDialogResult::Ok {
                return;
            }
            for ix in dirty {
                if !self.save_doc(ix, false) {
                    return;
                }
            }
        }
        self.side(Side::Run);
        self.debug_refresh(true);
        let Some(config) = self.debug.configs.get(self.debug.selected) else {
            self.debug_failure(
                self.debug
                    .error
                    .clone()
                    .unwrap_or_else(|| "Choose a file or create .vscode/launch.json.".into()),
            );
            return;
        };
        match config.resolve(&self.extensions.debugger_contributions()) {
            Ok(launch) => self.debug.review = Some(launch),
            Err(error) => self.debug_failure(error),
        }
    }

    pub(super) fn start_reviewed_debug(&mut self, ctx: &Context) {
        let Some(launch) = self.debug.review.take() else {
            return;
        };
        if !self.trusted
            || !self.has_folder
            || self.debug.active()
            || !self.project.folders().iter().any(|f| f.path == launch.root)
        {
            self.notice("The trusted project changed. Review the launch again.");
            return;
        }
        match session::Session::new(launch, ctx) {
            Ok(mut session) => {
                if let Some(old) = self.debug.session.as_mut()
                    && old.launch.root == session.launch.root
                    && old.launch.kind == session.launch.kind
                {
                    session.watches = std::mem::take(&mut old.watches);
                }
                self.debug.session = Some(session);
                self.debug.error = None;
                self.debug.input.clear();
                self.debug.history_index = None;
                self.debug.extension_console = false;
                self.side(Side::Run);
                self.extension_output_visibility(true, true, true);
            }
            Err(error) => self.debug_failure(error),
        }
        ctx.request_repaint();
    }

    pub(crate) fn debug_command(&mut self, ctx: &Context, command: Command) {
        match command {
            Command::ToggleBreakpoint => {
                if let Some(path) = self.doc().path.clone() {
                    let row = self.doc().b.row_col(self.doc().b.primary().head).0;
                    self.debug_toggle_breakpoint(ctx, &path, row);
                } else {
                    self.notice("Save the file before adding a breakpoint.");
                }
            }
            Command::ClearBreakpoints => {
                for path in std::mem::take(&mut self.debug.breakpoints).into_keys() {
                    self.debug.sync(&path);
                }
            }
            Command::OpenConfig => {
                if !self.has_folder {
                    self.notice("Open a folder to configure debugging.");
                    return;
                }
                if !self.trusted {
                    self.trust_dialog = true;
                    return;
                }
                let root = self.debug_root();
                let file = self.debug_source(&root);
                match config::open_or_create(&root, file.as_deref()) {
                    Ok(path) => {
                        self.debug_refresh(true);
                        self.open(path);
                    }
                    Err(error) => self.debug_failure(error),
                }
            }
            Command::Start if !self.debug.active() => self.review_debug(),
            Command::Restart if !self.debug.active() => self.review_debug(),
            Command::Stop if self.debug.review.is_some() => {
                self.debug.review = None;
            }
            _ => {
                let Some(session) = self.debug.session.as_mut().filter(|s| s.active()) else {
                    self.notice("No active debug session.");
                    return;
                };
                if command == Command::Restart {
                    self.debug.restart = Some(session.launch.clone());
                    session.stop();
                } else if command == Command::Stop {
                    self.debug.restart = None;
                    session.stop();
                } else if let Err(message) = session.control(command) {
                    self.notice(message)
                }
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn debug_open_line(&mut self, path: PathBuf, row: usize, column: usize) {
        if !self.trusted
            || !self.has_folder
            || !path.is_file()
            || workspace_actions::is_workspace_file(&path)
            || !self.project.contains(&path)
            || !path.canonicalize().is_ok_and(|f| {
                self.project.folders().iter().any(|root| {
                    root.path
                        .canonicalize()
                        .is_ok_and(|base| f.starts_with(base))
                })
            })
        {
            return;
        }
        let path = self
            .docs
            .iter()
            .filter_map(|d| d.path.as_ref())
            .find(|p| {
                **p == path
                    || (cfg!(windows)
                        && p.to_string_lossy()
                            .eq_ignore_ascii_case(&path.to_string_lossy()))
            })
            .cloned()
            .unwrap_or(path);
        if self.doc().path.as_ref() != Some(&path) || self.welcome || self.review.is_some() {
            self.open(path.clone())
        }
        if self.doc().path.as_ref() == Some(&path) {
            let buffer = &self.doc().b;
            let row = row.min(buffer.lines().saturating_sub(1));
            let line = buffer.rope.line(row);
            let column = line.utf16_cu_to_char(column.min(line.len_utf16_cu()));
            if let Some(session) = self.debug.session.as_mut()
                && let Some((source, current)) = session.focused_mut().location.as_mut()
                && *current == row
                && cfg!(windows)
                && source
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
            {
                *source = path;
            }
            self.doc_mut().go(row, column);
        }
    }

    pub(crate) fn poll_debug(&mut self, ctx: &Context) {
        if self.debug.session.is_none() && !self.debug.modal() {
            return;
        }
        if !self.trusted || !self.has_folder {
            self.debug = State::default();
            return;
        }
        let mut navigation = None;
        if let Some(session) = &mut self.debug.session
            && session.active()
            && ctx.current_pass_index() == 0
        {
            session.poll(ctx, &mut self.debug.breakpoints);
            navigation = session.navigation.take();
            if !session.active() {
                self.debug.review = self.debug.restart.take();
            }
        }
        if let Some((path, row, column)) = navigation {
            self.debug_open_line(path, row, column);
        }
        self.debug_overlay(ctx);
    }
}

impl App {
    pub(crate) fn review_node_tests(
        &mut self,
        root: &Path,
        file: &Path,
        flags: Vec<String>,
        additional: &[PathBuf],
    ) -> Result<(), String> {
        if !self.has_folder || !self.trusted || self.debug.active() || self.debug.modal() {
            return Err(
                "Finish the current debug session and trust this folder before debugging tests."
                    .into(),
            );
        }
        let base = root.canonicalize().map_err(|e| e.to_string())?;
        if !self
            .project
            .folders()
            .iter()
            .any(|folder| folder.path == root)
            || std::iter::once(file)
                .chain(additional.iter().map(PathBuf::as_path))
                .any(|p| !p.is_file() || !p.canonicalize().is_ok_and(|f| f.starts_with(&base)))
        {
            return Err("The selected tests are outside the current workspace.".into());
        }
        self.debug.review = Some(config::node_test_launch(root, file, flags, additional)?);
        Ok(())
    }
}
