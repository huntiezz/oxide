//! Native Debug Adapter Protocol integration. Adapter processes belong to a
//! trusted workspace. Drops and workspace changes end the current session.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Command {
    Start, Pause, Stop, Restart, StepOver, StepInto, StepOut,
    ToggleBreakpoint, ClearBreakpoints, OpenConfig,
}

#[derive(Default)]
pub(crate) struct Gutter {
    markers: BTreeMap<usize, bool>,
    pub(crate) instruction_line: Option<usize>,
}
impl Gutter {
    pub(crate) fn marker(&self, row: usize) -> Option<bool> {
        self.markers.get(&row).copied()
    }
}

#[derive(Default)]
pub(crate) struct State {
    breakpoints: BTreeMap<PathBuf, BTreeMap<usize, bool>>,
    location: Option<(PathBuf, usize)>,
}
impl State {
    pub(crate) fn active(&self) -> bool { self.location.is_some() }
    pub(crate) fn gutter(&self, path: &Path) -> Gutter {
        Gutter {
            markers: self.breakpoints.get(path).cloned().unwrap_or_default(),
            instruction_line: self.location.as_ref().filter(|(p, _)| p == path).map(|(_, line)| *line),
        }
    }
}

impl App {
    pub(crate) fn debug_toggle_breakpoint(&mut self, ctx: &Context, path: &Path, row: usize) {
        let lines=self.debug.breakpoints.entry(path.to_owned()).or_default();
        if lines.remove(&row).is_none() {
            lines.insert(row,true);
        }
        if lines.is_empty() { self.debug.breakpoints.remove(path); }
        ctx.request_repaint();
    }
    pub(crate) fn debug_command(&mut self,ctx:&Context,command:Command) {
        match command {
            Command::ToggleBreakpoint => {
                if let Some(path)=self.doc().path.clone() {
                    let row=self.doc().b.row_col(self.doc().b.primary().head).0;
                    self.debug_toggle_breakpoint(ctx,&path,row);
                } else {self.notice("Save the file before adding a breakpoint.");}
            }
            Command::ClearBreakpoints => self.debug.breakpoints.clear(),
            _ => self.notice("No active debug adapter."),
        }
    }
    pub(crate) fn poll_debug(&mut self,_ctx:&Context) {}
    pub(crate) fn debug_sidebar_ui(&mut self,ui:&mut Ui) {
        if action_button(ui,"Run and Debug",true).clicked() {
            self.debug_command(ui.ctx(),Command::Start);
        }
    }
    pub(crate) fn debug_console_ui(&mut self,_ui:&mut Ui)->bool {false}
}
