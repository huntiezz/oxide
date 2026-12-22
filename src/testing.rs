//! Native Test Explorer. Discovery parses workspace files only on demand.
//! Running tests is a distinct, explicit action in a trusted workspace.
use super::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;
#[path = "testing_model.rs"]
mod model;
use model::*;
#[path = "testing_commands.rs"]
mod commands;
#[path = "testing_discovery.rs"]
mod discovery;
#[path = "testing_results.rs"]
mod results;
#[path = "testing_runner.rs"]
mod runner;
#[cfg(test)]
#[path = "testing_tests.rs"]
mod tests;
#[path = "testing_view.rs"]
mod view;
#[cfg(feature = "visual-tests")]
#[path = "testing_visual.rs"]
mod visual;
pub(super) const BEAKER: &str = "\u{ea79}";

#[derive(Default)]
pub(crate) struct State {
    host: Option<u32>,
    watching: bool,
    host_ready: bool,
    controllers: Vec<Controller>,
    host_truncated: bool,
    error: Option<String>,
    output: String,
    show_results: bool,
    dirty: bool,
    native: discovery::Discovery,
    scan: Option<discovery::Scan>,
    indexed: Option<usize>,
    probe: usize,
    probed: usize,
    available: bool,
    run: Option<runner::Run>,
    history: results::History,
    host_start: Option<Instant>,
    pending: Option<(Request, Instant)>,
    last: Vec<TestId>,
    chord: Option<f64>,
    filter: String,
    filter_focus: bool,
    flat: bool,
    failed_only: bool,
    current_only: bool,
    filter_path: Option<PathBuf>,
    collapsed: HashSet<TestId>,
    selected: Option<TestId>,
    rows: Vec<Row>,
    totals: Totals,
    recent_failures: Vec<TestId>,
    reveal_output: bool,
    scroll_end: bool,
    selected_result: Option<TestId>,
    #[cfg(feature = "visual-tests")]
    fixture: Option<tempfile::TempDir>,
}
impl State {
    pub(crate) fn saved(&mut self, path: &Path) {
        if path.file_name().is_some_and(|s| s == "Cargo.toml")
            || matches!(
                path.extension().and_then(|v| v.to_str()),
                Some("rs" | "ts" | "cts" | "mts" | "js" | "cjs" | "mjs")
            )
        {
            self.indexed = None;
        }
    }

    fn append(&mut self, text: &str) {
        // Keep only the recent tail. Test output may be unbounded.
        const LIMIT: usize = 256 * 1024;
        self.history.dirty = true;
        let mut start = text.len().saturating_sub(LIMIT);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        self.output.extend(
            text[start..]
                .chars()
                .filter(|ch| !ch.is_control() || matches!(ch, '\t' | '\n')),
        );
        if self.output.len() > LIMIT {
            let mut first = self.output.len() - LIMIT;
            while !self.output.is_char_boundary(first) {
                first += 1;
            }
            if let Some(end) = self.output[first..].find('\n').filter(|end| *end < 8192) {
                first += end + 1;
            }
            self.output.drain(..first);
        }
    }
    fn receive(&mut self, event: &Value) {
        match event["action"].as_str() {
            Some("snapshot") => {
                let Some(rows) = event["controllers"].as_array() else {
                    return;
                };
                let mut host = Vec::new();
                let mut seen = HashSet::new();
                let mut remaining = MAX_ITEMS;
                let mut truncated =
                    event["truncated"].as_bool().unwrap_or(false) || rows.len() > 64;
                for item in rows.iter().take(64) {
                    let Ok(mut controller) = serde_json::from_value::<Controller>(item.clone())
                    else {
                        truncated = true;
                        continue;
                    };
                    if !seen.insert(controller.key) {
                        continue;
                    }
                    if controller.items.len() > remaining {
                        truncated = true;
                        controller.items.truncate(remaining);
                    }
                    remaining -= controller.items.len();
                    controller.prepare();
                    host.push(controller);
                }
                if host.iter().any(|c| c.running) {
                    self.host_start = None;
                }
                self.controllers = host;
                self.host_ready = true;
                self.host_truncated = truncated;
                self.dirty = true;
            }
            Some("output") => {
                if let Some(s) = event["text"].as_str() {
                    self.append(s);
                }
            }
            Some("error") => {
                self.host_start = None;
                if let Some(s) = event["text"].as_str() {
                    self.error = Some(clip(s, 2048));
                }
            }
            _ => {}
        }
    }
}
impl App {
    pub(crate) fn extension_testing_event(&mut self, v: &Value) {
        if self.trusted
            && self.has_folder
            && self.testing.watching
            && self.testing.host.is_some()
            && self.testing.host == self.extensions.completion_host()
        {
            self.testing.receive(v);
        }
    }
}

#[derive(Default)]
struct Plan {
    host: Vec<Value>,
    local: Vec<runner::Task>,
    ids: Vec<TestId>,
}

impl State {
    fn controller(&self, source: Source) -> Option<&Controller> {
        match source {
            Source::Extension(id) => self.controllers.iter().find(|c| c.key == id),
            Source::Builtin(id) => self.native.controllers.iter().find(|c| c.key == id),
        }
    }
    fn running(&self) -> bool {
        self.run.is_some()
            || self.controllers.iter().any(|c| c.running)
            || self.host_start.is_some()
    }
    fn busy(&self) -> bool {
        self.running() || self.scan.is_some() || self.controllers.iter().any(|c| c.busy)
    }
    fn selection(&self, scope: &Scope) -> Vec<TestId> {
        match scope {
            Scope::Last => self.last.clone(),
            Scope::Item(id) => vec![*id],
            _ => self
                .controllers
                .iter()
                .map(|c| (Source::Extension(c.key), c))
                .chain(
                    self.native
                        .controllers
                        .iter()
                        .map(|c| (Source::Builtin(c.key), c)),
                )
                .flat_map(|(source, c)| {
                    c.matching(scope)
                        .into_iter()
                        .map(move |item| TestId::new(source, item))
                })
                .collect(),
        }
    }
    fn plan(&self, request: &Request) -> Result<Plan, String> {
        let mut plan = Plan::default();
        let selection = self.selection(&request.scope);
        let mut grouped: Vec<(Source, Vec<u64>)> = Vec::new();
        for id in &selection {
            let Some(c) = self.controller(id.source) else {
                continue;
            };
            if id.item.is_some_and(|key| c.item(key).is_none()) {
                continue;
            }
            let bucket = if let Some((_, bucket)) =
                grouped.iter_mut().find(|(source, _)| *source == id.source)
            {
                bucket
            } else {
                grouped.push((id.source, Vec::new()));
                &mut grouped.last_mut().unwrap().1
            };
            if let Some(item) = id.item {
                bucket.push(item)
            }
        }
        for (source, items) in grouped {
            let Some(c) = self.controller(source) else {
                continue;
            };
            let profiles = c.run_groups(request, &items);
            if profiles.is_empty() {
                continue;
            }
            match source {
                Source::Extension(key) => {
                    for (profile, selection) in profiles {
                        let mut msg = json!({"op":"testControl","action":"run","controller":key,"profile":profile});
                        if !selection.is_empty() {
                            msg["items"] = json!(selection);
                        }
                        if request.continuous {
                            msg["continuous"] = json!(true);
                        }
                        plan.host.push(msg);
                    }
                }
                Source::Builtin(key) => {
                    let selected: HashSet<_> = items.iter().copied().collect();
                    for unit in self
                        .native
                        .files
                        .iter()
                        .filter(|file| file.provider() == key)
                    {
                        let all = selected.is_empty() || selected.contains(&unit.key);
                        let tests = unit
                            .cases
                            .iter()
                            .filter(|test| {
                                if all {
                                    return true;
                                }
                                let mut item = Some(test.key);
                                for _ in 0..64 {
                                    let Some(id) = item else { break };
                                    if selected.contains(&id) {
                                        return true;
                                    }
                                    item = c.item(id).and_then(|i| i.parent);
                                }
                                false
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        if !all && tests.is_empty() {
                            continue;
                        }
                        if !all && key == discovery::NODE {
                            // node:test filters by full name. A duplicate would
                            // also run any matching cases outside this selection.
                            let wanted: HashSet<_> =
                                tests.iter().map(|case| case.name.as_str()).collect();
                            if unit
                                .cases
                                .iter()
                                .filter(|case| wanted.contains(case.name.as_str()))
                                .count()
                                != tests.len()
                            {
                                return Err("This test name is repeated. Select the file or give each test a unique name.".into());
                            }
                        }
                        plan.local.push(runner::Task {
                            unit: unit.clone(),
                            selected: tests,
                            all,
                            coverage: request.kind == 3,
                        });
                    }
                }
            }
            plan.ids
                .extend(selection.iter().filter(|id| id.source == source).copied());
        }
        if plan.host.is_empty() && plan.local.is_empty() {
            return Err((match request.scope {
                Scope::Failed=>"No failed tests are available for this profile.",
                Scope::Last=>"No matching test run to repeat.",
                Scope::Cursor(..)=>"No runnable test at the cursor.",
                Scope::File(_)=>"No runnable tests in the current file.",
                _ if request.kind==2=>"No matching debug profile. Choose a Node.js test or an extension with debugging support.",
                _ if request.kind==3=>"No coverage profile for this selection.",
                _=>"No matching runnable tests. Refresh the test tree or install a testing extension."
            }).into());
        }
        Ok(plan)
    }
    fn update_run(&mut self) {
        let Some(batch) = self.run.as_ref().and_then(runner::Run::take) else {
            return;
        };
        if !batch.output.is_empty() {
            self.append(&batch.output);
        }
        if !batch.changes.is_empty() || batch.done {
            self.dirty = true;
        }
        for ((provider, key), result) in batch.changes {
            if let Some(item) = self
                .native
                .controllers
                .iter_mut()
                .find(|c| c.key == provider)
                .and_then(|c| c.item_mut(key))
            {
                item.status = result.status;
                item.duration = result.duration;
                item.message = result.message;
            }
        }
        if batch.done {
            self.run = None;
            for test in self
                .native
                .controllers
                .iter_mut()
                .flat_map(|c| &mut c.items)
            {
                if test.status.active() {
                    test.status = Status::Skipped;
                }
            }
        }
    }
    fn index_complete(&mut self, mut native: discovery::Discovery) {
        for controller in &mut native.controllers {
            if let Some(old) = self
                .native
                .controllers
                .iter()
                .find(|c| c.key == controller.key)
            {
                for item in &mut controller.items {
                    if let Some(prev) = old.item(item.key).filter(|prev| {
                        prev.fingerprint == item.fingerprint && !prev.status.active()
                    }) {
                        item.status = prev.status;
                        item.duration = prev.duration;
                        item.message = prev.message.clone();
                    }
                }
            }
        }
        self.native = native;
        if let Some(id) = self.selected
            && let Some(key) = id.item
            && self
                .controller(id.source)
                .and_then(|c| c.item(key))
                .is_none()
        {
            self.selected = None;
        }
        self.dirty = true;
    }
}

impl App {
    pub(crate) fn testing_available(&self) -> bool {
        self.has_folder
            && (self.side == Side::Testing
                || self.testing.available
                || (self.trusted && self.extensions.has_tests())
                || !self.testing.native.controllers.is_empty())
    }
    pub(crate) fn testing_results_visible(&self) -> bool {
        self.testing.show_results
    }
    fn tests_visible(&self) -> bool {
        !self.zen
            && ((self.sidebar && self.side == Side::Testing)
                || (self.terminal_open && self.panel.tab == panel::Tab::Tests))
    }
    fn test_control(&self, event: Value) -> bool {
        self.trusted
            && self.has_folder
            && self.testing.watching
            && self.extensions.ready
            && self.testing.host.is_some()
            && self.testing.host == self.extensions.completion_host()
            && self.extensions.send(event)
    }
    fn test_watch(&mut self, visible: bool) {
        let host = self
            .extensions
            .completion_host()
            .filter(|_| self.extensions.ready);
        let state = &mut self.testing;
        if state.host != host {
            state.watching = false;
            state.host_ready = false;
            state.host = host;
            state.controllers.clear();
            state.host_start = None;
            state
                .last
                .retain(|id| matches!(id.source, Source::Builtin(_)));
            state
                .collapsed
                .retain(|id| matches!(id.source, Source::Builtin(_)));
            state.dirty = true;
        }
        let watch = visible && host.is_some() && self.extensions.has_tests();
        if state.watching != watch
            && self
                .extensions
                .send(json!({"op":"testControl","action":"watch","visible":watch}))
        {
            state.watching = watch;
            state.host_ready = false;
        }
    }
    fn test_refresh(&mut self, ctx: &Context, explicit: bool) {
        if !self.has_folder || !self.trusted || self.project.indexing || self.testing.running() {
            return;
        }
        self.testing.indexed = Some(self.project.tree_generation);
        self.testing.error = None;
        self.testing.scan = None;
        let roots = self
            .project
            .folders()
            .iter()
            .map(|f| f.path.clone())
            .collect();
        match discovery::scan(ctx, self.project.files.clone(), roots) {
            Ok(job) => self.testing.scan = Some(job),
            Err(error) => self.testing.error = Some(error),
        }
        if explicit {
            self.test_control(json!({"op":"testControl","action":"refresh"}));
        }
    }
    pub(crate) fn poll_testing(&mut self, ctx: &Context) {
        if !self.has_folder || !self.trusted {
            return;
        }
        if self.testing.probed != self.project.tree_generation {
            self.testing.probed = self.project.tree_generation;
            self.testing.probe = 0;
            self.testing.available = false;
        }
        // Keep activity-bar discovery bounded even in huge repositories.
        // No files are opened here. The full scan starts on explicit demand.
        if !self.testing.available
            && !self.project.indexing
            && self.testing.probe < self.project.files.len()
        {
            let end = (self.testing.probe + 1200).min(self.project.files.len());
            self.testing.available = self.project.files[self.testing.probe..end]
                .iter()
                .any(|file| discovery::likely(file));
            self.testing.probe = end;
            if !self.testing.available && end < self.project.files.len() {
                ctx.request_repaint_after(Duration::from_millis(32));
            }
        }
        let visible = self.tests_visible();
        if !visible
            && self.testing.pending.is_none()
            && self.testing.run.is_none()
            && self.testing.scan.is_none()
            && !self.testing.watching
        {
            return;
        }
        if self
            .testing
            .host_start
            .is_some_and(|t| t.elapsed() > Duration::from_secs(2))
        {
            self.testing.host_start = None;
        }
        self.test_watch(visible || self.testing.pending.is_some() || self.testing.running());
        if (visible || self.testing.pending.is_some())
            && self.testing.indexed != Some(self.project.tree_generation)
            && !self.testing.running()
        {
            self.test_refresh(ctx, false);
        }
        if let Some(scan) = &self.testing.scan {
            match scan.result.try_recv() {
                Ok(native) => {
                    self.testing.index_complete(native);
                    self.testing.scan = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.testing.error = Some("The test index stopped unexpectedly.".into());
                    self.testing.scan = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.testing.update_run();
        let waiting = self.project.indexing
            || self.testing.scan.is_some()
            || (self.extensions.has_tests() && self.extensions.running() && !self.extensions.ready)
            || (self.testing.watching && !self.testing.host_ready);
        if self
            .testing
            .pending
            .as_ref()
            .is_some_and(|(_, time)| time.elapsed() > Duration::from_secs(20))
        {
            self.testing.pending = None;
            self.testing.error =
                Some("Test discovery took too long. Refresh the tree to try again.".into());
        }
        if !waiting && let Some((request, _)) = self.testing.pending.take() {
            self.test_run(ctx, request);
        }
        if self.testing.pending.is_some()
            || self.testing.host_start.is_some()
            || self.testing.run.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if self.testing.dirty && (visible || self.testing.running()) {
            self.testing.rebuild();
        }
    }
    fn test_cancel(&mut self) {
        self.testing.pending = None;
        self.testing.host_start = None;
        self.testing.scan = None;
        self.testing.indexed = Some(self.project.tree_generation);
        if let Some(run) = &self.testing.run {
            run.cancel();
        }
        self.test_control(json!({"op":"testControl","action":"cancel"}));
    }
    fn test_clear(&mut self) {
        if self.testing.running() {
            return;
        }
        self.test_control(json!({"op":"testControl","action":"clear"}));
        self.testing.output.clear();
        self.testing.error = None;
        self.testing.selected_result = None;
        self.testing.history = Default::default();
        for controller in self
            .testing
            .native
            .controllers
            .iter_mut()
            .chain(&mut self.testing.controllers)
        {
            for test in &mut controller.items {
                test.status = Status::Unset;
                test.duration = None;
                test.message = None;
            }
        }
        self.testing.dirty = true;
    }
    fn test_queue(&mut self, ctx: &Context, request: Request) {
        if !self.has_folder {
            self.notice("Open a folder to run tests.");
            return;
        }
        if !self.trusted {
            self.trust_dialog = true;
            return;
        }
        if self.testing.running() {
            self.notice("Cancel the current test run first.");
            return;
        }
        self.side(Side::Testing);
        self.testing.error = None;
        self.testing.pending = Some((request, Instant::now()));
        ctx.request_repaint();
    }
    fn test_run(&mut self, ctx: &Context, request: Request) {
        if !self.trusted || !self.has_folder || self.testing.running() {
            return;
        }
        let plan = match self.testing.plan(&request) {
            Ok(plan) => plan,
            Err(error) => {
                self.testing.error = Some(error);
                return;
            }
        };
        if request.kind == 2 && !plan.local.is_empty() {
            let first = &plan.local[0];
            if plan.local.len() > 1
                && plan
                    .local
                    .iter()
                    .any(|task| !task.all || task.unit.root != first.unit.root)
            {
                self.testing.error = Some(
                    "Choose tests from a single Node.js file or debug all tests in one folder."
                        .into(),
                );
                return;
            }
            let additional = plan
                .local
                .iter()
                .skip(1)
                .map(|t| t.unit.file.clone())
                .collect::<Vec<_>>();
            if let Err(error) = self.review_node_tests(
                &first.unit.root,
                &first.unit.file,
                first.node_options(),
                &additional,
            ) {
                self.testing.error = Some(error);
                return;
            }
        }
        self.testing.begin_results(&plan);
        self.testing.last = plan.ids;
        self.testing.error = None;
        self.testing.selected_result = None;
        if request.kind != 2 && !plan.local.is_empty() {
            for task in &plan.local {
                if let Some(c) = self
                    .testing
                    .native
                    .controllers
                    .iter_mut()
                    .find(|c| c.key == task.unit.provider())
                {
                    for id in std::iter::once(task.unit.key)
                        .chain(task.selected.iter().map(|case| case.key))
                    {
                        if let Some(item) = c.item_mut(id) {
                            item.status = Status::Queued;
                            item.message = None;
                            item.duration = None;
                        }
                    }
                }
            }
            if self.docs.iter().any(|d| {
                d.dirty()
                    && d.path
                        .as_ref()
                        .is_some_and(|file| plan.local.iter().any(|t| &t.unit.file == file))
            }) {
                self.testing.append(
                    "Running the saved versions of test files. Unsaved changes are excluded.\n",
                );
            }
            match runner::start(ctx, plan.local) {
                Ok(run) => self.testing.run = Some(run),
                Err(message) => {
                    self.testing.error = Some(message);
                    for test in self
                        .testing
                        .native
                        .controllers
                        .iter_mut()
                        .flat_map(|c| &mut c.items)
                    {
                        if test.status.active() {
                            test.status = Status::Errored;
                        }
                    }
                }
            }
        }
        for message in plan.host {
            if self.test_control(message) {
                self.testing.host_start = Some(Instant::now());
            } else {
                self.testing.error =
                    Some("The extension host changed. Refresh the test tree.".into());
            }
        }
        if self.testing.running() {
            self.show_test_results(ctx);
            self.testing.scroll_end = true;
        }
        self.testing.dirty = true;
        ctx.request_repaint();
    }
    fn show_test_results(&mut self, ctx: &Context) {
        self.testing.show_results = true;
        self.panel.tab = panel::Tab::Tests;
        self.terminal_open = true;
        self.panel.focus = false;
        self.zen = false;
        clear_focus(ctx);
        ctx.request_repaint();
    }
}
