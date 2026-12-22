use super::*;
use Action::*;
impl App {
    pub(crate) fn testing_shortcut(
        &mut self,
        ctx: &Context,
        now: f64,
        key: Key,
        mods: Modifiers,
    ) -> bool {
        if let Some(deadline) = self.testing.chord.take()
            && deadline >= now
        {
            self.status = None;
            let command = mods.command || mods.ctrl;
            let action = match (key, command, mods.shift, mods.alt) {
                (Key::A, false, false, false) => TestRunAll,
                (Key::C, false, false, false) => TestRunCursor,
                (Key::F, false, false, false) => TestRunFile,
                (Key::E, false, false, false) => TestFailed,
                (Key::L, false, false, false) => TestRerun,
                (Key::A, true, false, false) => TestDebugAll,
                (Key::C, true, false, false) => TestDebugCursor,
                (Key::F, true, false, false) => TestDebugFile,
                (Key::E, true, false, false) => TestDebugFailed,
                (Key::L, true, false, false) => TestDebugLast,
                (Key::A, true, true, false) => TestCoverageAll,
                (Key::C, true, true, false) => TestCoverageCursor,
                (Key::F, true, true, false) => TestCoverageFile,
                (Key::L, true, true, false) => TestCoverageLast,
                (Key::X, true, false, false) => TestCancel,
                (Key::O, true, false, false) => TestResults,
                _ => {
                    if key != Key::Escape {
                        self.notice("No test command for that key combination.");
                    }
                    return true;
                }
            };
            ctx.input_mut(|input| {
                input.events.retain(|e| {
                    !matches!(e, Event::Text(_) | Event::Copy | Event::Cut)
                        && !matches!(e,Event::Key{key:k,..}if *k==key)
                })
            });
            self.action(ctx, action);
            return true;
        }
        if key == Key::Semicolon && (mods.ctrl || mods.command) && !mods.shift && !mods.alt {
            self.testing.chord = Some(now + 2.);
            self.chord_until = None;
            self.notice("Waiting for second key of test chord…");
            ctx.request_repaint_after(Duration::from_secs(2));
            return true;
        }
        false
    }
    pub(crate) fn test_command(&mut self, ctx: &Context, action: Action) {
        let kind = match action {
            TestDebugAll | TestDebugCursor | TestDebugFile | TestDebugFailed | TestDebugLast => 2,
            TestCoverageAll | TestCoverageCursor | TestCoverageFile | TestCoverageLast => 3,
            _ => 1,
        };
        let scope = match action {
            Testing => {
                self.side(Side::Testing);
                self.testing.filter_focus = false;
                ctx.request_repaint();
                return;
            }
            TestCancel => {
                self.test_cancel();
                return;
            }
            TestClear => {
                self.test_clear();
                return;
            }
            TestRefresh => {
                self.side(Side::Testing);
                self.test_refresh(ctx, true);
                return;
            }
            TestResults => {
                self.show_test_results(ctx);
                return;
            }
            TestRunAll | TestDebugAll | TestCoverageAll => Scope::All,
            TestRunCursor | TestDebugCursor | TestCoverageCursor | TestRunFile | TestDebugFile
            | TestCoverageFile => {
                let Some(path) = self.doc().path.clone() else {
                    self.notice("Open a saved test file first.");
                    return;
                };
                if matches!(action, TestRunCursor | TestDebugCursor | TestCoverageCursor) {
                    let b = &self.doc().b;
                    Scope::Cursor(path, b.row_col(b.primary().head).0)
                } else {
                    Scope::File(path)
                }
            }
            TestFailed | TestDebugFailed => Scope::Failed,
            TestRerun | TestDebugLast | TestCoverageLast => Scope::Last,
            _ => return,
        };
        self.test_queue(ctx, Request::new(scope, kind));
    }
}
