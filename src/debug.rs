//! Native debugger orchestration. Workspace configuration is data until the
//! user explicitly reviews it in a trusted, still-open project.
use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;
#[path = "debug_config.rs"]
mod config;
#[path = "debug_controller.rs"]
mod controller;
#[path = "debug_session.rs"]
mod session;
#[cfg(test)]
#[path = "debug_tests.rs"]
mod tests;
#[path = "debug_view.rs"]
mod view;
#[path = "debug_wire.rs"]
mod wire;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Command {
    Start,
    Pause,
    Stop,
    Restart,
    StepOver,
    StepInto,
    StepOut,
    ToggleBreakpoint,
    ClearBreakpoints,
    OpenConfig,
}

#[derive(Clone, Debug, Default)]
struct Rule {
    condition: String,
    hits: String,
    log: String,
}
struct EditPoint {
    path: PathBuf,
    row: usize,
    rule: Rule,
}
#[derive(Clone, Debug)]
struct Point {
    rule: Rule,
    enabled: bool,
    verified: bool,
    id: Option<i64>,
    message: Option<String>,
}
impl Point {
    fn new() -> Self {
        Self {
            rule: Rule::default(),
            enabled: true,
            verified: true,
            id: None,
            message: None,
        }
    }
    fn reset(&mut self) {
        self.verified = true;
        self.id = None;
        self.message = None;
    }
}
type Markers = Arc<BTreeMap<usize, Point>>;
type Breakpoints = BTreeMap<PathBuf, Markers>;

#[derive(Default)]
pub(crate) struct Gutter {
    markers: Option<Markers>,
    pub(crate) instruction_line: Option<usize>,
}
impl Gutter {
    pub(crate) fn marker(&self, row: usize) -> Option<bool> {
        self.markers
            .as_ref()?
            .get(&row)
            .map(|p| p.enabled && p.verified)
    }
}

#[derive(Default)]
pub(crate) struct State {
    breakpoints: Breakpoints,
    session: Option<session::Session>,
    edit: Option<EditPoint>,
    catalog: Option<(PathBuf, Option<PathBuf>)>,
    configs: Vec<config::Config>,
    selected: usize,
    error: Option<String>,
    review: Option<config::Launch>,
    restart: Option<config::Launch>,
    input: String,
    history: Vec<String>,
    history_index: Option<usize>,
    draft: String,
    extension_console: bool,
}

impl State {
    pub(crate) fn modal(&self) -> bool {
        self.review.is_some() || self.edit.is_some()
    }
    pub(crate) fn active(&self) -> bool {
        self.session.as_ref().is_some_and(session::Session::active)
    }
    pub(crate) fn gutter(&self, path: &Path) -> Gutter {
        let instruction_line = self
            .session
            .as_ref()
            .and_then(|s| s.focused().location.as_ref())
            .filter(|(p, _)| p == path)
            .map(|(_, row)| *row);
        Gutter {
            markers: self.breakpoints.get(path).cloned(),
            instruction_line,
        }
    }
    fn sync(&mut self, path: &Path) {
        if let Some(session) = &mut self.session
            && let Err(error) = session.sync_points(path, &mut self.breakpoints)
        {
            session.console.add(session::Channel::Error, &error);
        }
    }
}
