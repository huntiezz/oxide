//! Data-only VS Code keyboard shortcut import. Commands are resolved to a
//! closed set of editor actions. Extension commands and arguments never run.
use crate::commands::Action;
use eframe::egui::{Key, Modifiers};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

pub enum Outcome {
    Pass,
    Pending(String),
    Run(Action),
    Consumed,
}

fn action(id: &str) -> Option<Action> {
    use Action::*;
    if id.starts_with("oxide.command."){return Action::ALL.iter().copied().find(|action|action.local_id()==id);}
    Some(match id {
        "workbench.action.openGlobalKeybindings"=>Shortcuts,
        "workbench.action.files.newUntitledFile" => New,
        "markdown.showPreview" => MarkdownPreview,
        "markdown.showPreviewToSide" => MarkdownBeside,
        "markdown.showSource" => MarkdownSource,
        "markdown.togglePreview" => MarkdownToggle,
        "imagePreview.zoomIn" => ImageZoomIn,
        "imagePreview.zoomOut" => ImageZoomOut,
        "ipynb.newUntitledIpynb" | "jupyter.createnewnotebook" => NotebookNew,
        "notebook.selectKernel" => NotebookSelect,
        "notebook.execute" => NotebookRunAll,
        "notebook.cell.execute" | "notebook.cell.executeAndFocusContainer" => NotebookRun,
        "notebook.cell.executeAndInsertBelow" => NotebookRunInsert,
        "notebook.cell.executeAndSelectBelow" => NotebookRunAdvance,
        "notebook.cell.executeCellsAbove" => NotebookRunAbove,
        "notebook.cell.executeCellAndBelow" => NotebookRunBelow,
        "notebook.cell.cancelExecution" | "notebook.cancelExecution" => NotebookStop,
        "notebook.cell.insertCodeCellAbove" => NotebookAbove,
        "notebook.cell.insertCodeCellBelow" => NotebookCode,
        "notebook.cell.insertMarkdownCellBelow" => NotebookMarkdown,
        "notebook.cell.clearOutputs" => NotebookClear,
        "notebook.clearAllCellsOutputs" => NotebookClearAll,
        "notebook.cell.edit" => NotebookEdit,
        "notebook.cell.quitEdit" => NotebookQuitEdit,
        "notebook.cell.delete" => NotebookDelete,
        "notebook.cell.split" => NotebookSplit,
        "workbench.action.files.openFile" => Open,
        "workbench.action.files.openFolder" => Folder,
        "workbench.action.openRecent" => Recent,
        "workbench.action.files.save" => Save,
        "workbench.action.files.saveAs" => SaveAs,
        "workbench.action.files.saveAll" | "saveAll" => SaveAll,
        "workbench.action.files.revert" => RevertFile,
        "workbench.action.closeActiveEditor" => Close,
        "undo" => Undo,
        "redo" => Redo,
        "editor.action.clipboardCutAction" => Cut,
        "editor.action.clipboardCopyAction" => Copy,
        "editor.action.clipboardPasteAction" => Paste,
        "editor.action.selectAll" => SelectAll,
        "editor.action.addSelectionToNextFindMatch" => NextMatch,
        "editor.action.addSelectionToPreviousFindMatch" => PreviousMatch,
        "editor.action.moveSelectionToNextFindMatch" => MoveNextMatch,
        "editor.action.moveSelectionToPreviousFindMatch" => MovePreviousMatch,
        "editor.action.insertCursorAtEndOfEachLineSelected"=>CursorsLineEnds,
        "editor.action.addCursorsToTop"=>CursorsTop,
        "editor.action.addCursorsToBottom"=>CursorsBottom,
        "editor.action.selectHighlights" | "editor.action.changeAll" => AllMatches,
        "editor.action.insertCursorAbove" => Above,
        "editor.action.insertCursorBelow" => Below,
        "editor.action.commentLine" => Comment,
        "editor.action.copyLinesDownAction" => Duplicate,
        "editor.action.deleteLines" => DeleteLine,
        "actions.find" => Find,
        "editor.action.startFindReplaceAction" => Replace,
        "workbench.action.findInFiles" | "workbench.view.search" => Search,
        "workbench.action.showCommands" => Palette,
        "workbench.view.explorer" => Explorer,
        "workbench.view.extensions" => Extensions,
        "workbench.view.testing" => Testing,
        "workbench.view.extension.test" => Testing,
        "testing.refreshTests" => TestRefresh,
        "testing.runAll" => TestRunAll,
        "testing.runAtCursor" => TestRunCursor,
        "testing.runCurrentFile" => TestRunFile,
        "testing.reRunLastRun" => TestRerun,
        "testing.reRunFailTests" => TestFailed,
        "testing.debugAll" => TestDebugAll,
        "testing.debugAtCursor" => TestDebugCursor,
        "testing.debugCurrentFile" => TestDebugFile,
        "testing.debugLastRun" => TestDebugLast,
        "testing.debugFailTests" => TestDebugFailed,
        "testing.coverageAll" => TestCoverageAll,
        "testing.coverageAtCursor" => TestCoverageCursor,
        "testing.coverageCurrentFile" => TestCoverageFile,
        "testing.coverageLastRun" => TestCoverageLast,
        "testing.cancelRun" => TestCancel,
        "testing.showMostRecentOutput" => TestResults,
        "testing.clearTestResults" => TestClear,
        "workbench.action.newWindow" => NewWindow,
        "workbench.view.scm" => Git,
        "workbench.actions.view.problems" => Problems,
        "outline.focus" => Outline,
        "workbench.action.toggleSidebarVisibility" => Sidebar,
        "workbench.action.splitEditor" => Split,
        "workbench.action.splitEditorRight" => SplitRight,
        "workbench.action.splitEditorDown" => SplitDown,
        "workbench.action.joinAllGroups" => JoinGroups,
        "workbench.action.focusFirstEditorGroup" => FirstGroup,
        "workbench.action.focusSecondEditorGroup" => SecondGroup,
        "workbench.action.toggleZenMode" => Zen,
        "workbench.action.toggleCenteredLayout" => Centered,
        "editor.action.toggleMinimap" => Minimap,
        "editor.action.toggleStickyScroll" => StickyScroll,
        "workbench.action.addComment"=>ReviewAdd,
        "workbench.action.focusCommentOnCurrentLine"=>ReviewFocus,
        "editor.action.nextCommentThreadAction"=>ReviewNextThread,
        "editor.action.previousCommentThreadAction"=>ReviewPreviousThread,
        "editor.action.nextCommentedRangeAction"=>ReviewNextCommented,
        "editor.action.previousCommentedRangeAction"=>ReviewPreviousCommented,
        "editor.action.nextCommentingRange"=>ReviewNextRange,
        "editor.action.previousCommentingRange"=>ReviewPreviousRange,
        "editor.action.wordHighlight.next"=>NextHighlight,
        "editor.action.wordHighlight.prev"=>PreviousHighlight,
        "editor.action.wordHighlight.trigger"=>TriggerHighlight,
        "editor.action.toggleInlayHints"=>ToggleHints,
        "editor.action.inlineSuggest.trigger"=>InlineTrigger,
        "editor.action.inlineSuggest.commit"=>InlineAccept,
        "editor.action.inlineSuggest.acceptNextWord"=>InlineWord,
        "editor.action.inlineSuggest.acceptNextLine"=>InlineLine,
        "editor.action.inlineSuggest.showPrevious"=>InlinePrevious,
        "editor.action.inlineSuggest.showNext"=>InlineNext,
        "editor.action.inlineSuggest.hide"=>InlineHide,
        "editor.action.toggleCodeLens"=>ToggleLenses,
        "editor.fold" => Fold,
        "editor.unfold" => Unfold,
        "editor.toggleFold" => ToggleFold,
        "editor.foldAll" => FoldAll,
        "editor.unfoldAll" => UnfoldAll,
        "editor.foldRecursively" => FoldRecursively,
        "editor.unfoldRecursively" => UnfoldRecursively,
        "editor.foldAllBlockComments" => FoldComments,
        "editor.foldAllMarkerRegions" => FoldRegions,
        "editor.unfoldAllMarkerRegions" => UnfoldRegions,
        "editor.toggleFoldRecursively" => ToggleRecursive,
        "editor.foldAllExcept" => FoldAllExcept,
        "editor.unfoldAllExcept" => UnfoldAllExcept,
        "editor.toggleImportFold" => ToggleImports,
        "editor.gotoParentFold" => GotoParentFold,
        "editor.gotoPreviousFold" => GotoPreviousFold,
        "editor.gotoNextFold" => GotoNextFold,
        "editor.createFoldingRangeFromSelection" => CreateManualFold,
        "editor.removeManualFoldingRanges" => RemoveManualFold,
        "editor.foldLevel1" => FoldLevel1,
        "editor.foldLevel2" => FoldLevel2,
        "editor.foldLevel3" => FoldLevel3,
        "editor.foldLevel4" => FoldLevel4,
        "editor.foldLevel5" => FoldLevel5,
        "editor.foldLevel6" => FoldLevel6,
        "editor.foldLevel7" => FoldLevel7,
        "workbench.action.openSettings" => Settings,
        "workbench.action.navigateBack" => Back,
        "workbench.action.navigateForward" => Forward,
        "workbench.action.quickOpen" => Quick,
        "workbench.action.gotoSymbol" => Symbol,
        "breadcrumbs.focusAndSelect" | "breadcrumbs.focus" => FocusBreadcrumbs,
        "workbench.action.editor.changeLanguageMode" => ChangeLanguage,
        "workbench.action.editor.changeEncoding" => ChangeEncoding,
        "workbench.action.editor.changeEOL" => ChangeEol,
        "changeEditorIndentation" => ChangeIndent,
        "workbench.action.gotoLine" => Line,
        "editor.action.marker.nextInFiles" => NextProblem,
        "editor.action.marker.prevInFiles" => PreviousProblem,
        "workbench.action.toggleScreencastMode" => Keystrokes,
        "editor.action.revealDefinition" => Definition,
        "editor.action.revealDeclaration" => Declaration,
        "editor.action.goToTypeDefinition" => TypeDefinition,
        "editor.action.goToImplementation" => Implementations,
        "editor.action.goToReferences" | "editor.action.referenceSearch.trigger" => References,
        "editor.action.rename" => Rename,
        "editor.action.quickFix" | "editor.action.codeAction" => QuickFix,
        "editor.action.formatSelection" => FormatSelection,
        "editor.action.formatDocument" => Format,
        "workbench.action.selectTheme" => ColorTheme,
        "editor.action.showHover" => Hover,
        "editor.action.insertSnippet" => Snippets,
        "editor.action.triggerParameterHints" => ParamHints,
        "editor.action.triggerSuggest" => Suggest,
        "workbench.action.terminal.toggleTerminal" => Terminal,
        "workbench.action.toggleFullScreen"=>FullScreen,
        "workbench.action.debug.start" | "workbench.action.debug.continue"=>DebugStart,
        "workbench.action.debug.pause"=>DebugPause,
        "workbench.action.debug.stop"=>DebugStop,
        "workbench.action.debug.restart"=>DebugRestart,
        "workbench.action.debug.stepOver"=>DebugStepOver,
        "workbench.action.debug.stepInto"=>DebugStepInto,
        "workbench.action.debug.stepOut"=>DebugStepOut,
        "editor.debug.action.toggleBreakpoint"=>Breakpoint,
        "workbench.debug.viewlet.action.removeAllBreakpoints"=>ClearBreakpoints,
        "workbench.action.debug.configure"=>DebugConfig,
        "workbench.action.terminal.new"=>NewTerminal,
        "workbench.action.togglePanel"=>TogglePanel,
        "workbench.action.toggleMaximizedPanel"=>PanelSize,
        "workbench.action.output.toggleOutput"=>OutputPanel,
        "workbench.debug.action.toggleRepl"=>DebugConsole,
        "~remote.forwardedPortsContainer"=>Ports,
        "workbench.files.action.refreshFilesExplorer" => Refresh,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stroke {
    key: Key,
    command: bool,
    alt: bool,
    shift: bool,
}

impl Stroke {
    pub(crate) fn new(key: Key, mods: Modifiers) -> Self {
        Self {
            key,
            command: mods.command || mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
        }
    }

    pub(crate) fn parse(input: &str) -> Option<Self> {
        let lower = input.to_ascii_lowercase();
        let mut mods = Modifiers::NONE;
        let mut rest = lower.as_str();
        while let Some((modifier, tail)) = rest.split_once('+') {
            let flag = match modifier {
                "ctrl" | "control" | "cmd" | "command" => &mut mods.command,
                "shift" => &mut mods.shift,
                "alt" | "option" => &mut mods.alt,
                _ => return None,
            };
            if *flag {
                return None;
            }
            *flag = true;
            rest = tail;
        }
        let key = match rest {
            "esc" => Key::Escape,
            "return" => Key::Enter,
            "oem_1" => Key::Semicolon,
            "oem_2" => Key::Slash,
            "oem_3" => Key::Backtick,
            "oem_4" => Key::OpenBracket,
            "oem_5" => Key::Backslash,
            "oem_6" => Key::CloseBracket,
            "oem_7" => Key::Quote,
            _ => Key::from_name(rest).or_else(|| {
                Key::ALL
                    .iter()
                    .copied()
                    .find(|k| k.name().eq_ignore_ascii_case(rest))
            })?,
        };
        Some(Self::new(key, mods))
    }
}

// Each supported context corresponds to a bit. Evaluate the expression
// once at import time. Unknown predicates must never broaden a shortcut.
const EDITOR: u8 = 1;
const SELECTION: u8 = 2;
const TERMINAL: u8 = 4;
const OTHER: u8 = 8;
const ALL: u8 = EDITOR | SELECTION | TERMINAL | OTHER;

fn contexts(when: &str) -> Option<u8> {
    if when.trim().is_empty() {
        return Some(ALL);
    }
    let mut result = 0;
    for group in when.split("||") {
        let mut mask = ALL;
        for term in group.split("&&") {
            let term = term.trim();
            let (invert, name) = match term.strip_prefix('!') {
                Some(s) => (true, s.trim()),
                None => (false, term),
            };
            let predicate = match name {
                "editorTextFocus" | "editorFocus" | "textInputFocus" => EDITOR | SELECTION,
                "editorHasSelection" => SELECTION,
                "terminalFocus" => TERMINAL,
                "true" => ALL,
                "false" | "editorReadonly" | "isWeb" => 0,
                "isWindows" => u8::from(cfg!(windows)) * ALL,
                "isLinux" => u8::from(cfg!(target_os = "linux")) * ALL,
                "isMac" => u8::from(cfg!(target_os = "macos")) * ALL,
                _ => return None,
            };
            mask &= if invert { !predicate } else { predicate };
        }
        result |= mask;
    }
    Some(result)
}

struct Binding {
    source: Value,
    sequence: Vec<Stroke>,
    mask: u8,
    action: Option<Action>,
    remove: bool,
}

impl Binding {
    fn parse(mut source: Value) -> Option<Self> {
        if source.get("args").is_some() {
            return None;
        }
        source
            .as_object_mut()?
            .retain(|k, _| matches!(k.as_str(), "key" | "command" | "when"));
        let key = source.get("key")?.as_str()?;
        if key.len() > 128 {
            return None;
        }
        let sequence = key
            .split_whitespace()
            .map(Stroke::parse)
            .collect::<Option<Vec<_>>>()?;
        let first = *sequence.first()?;
        // A printable, unmodified first stroke would steal ordinary typing.
        if sequence.len() > 4
            || (!first.command
                && !first.alt
                && (first.key.symbol_or_name().chars().count() == 1
                    || matches!(first.key, Key::Space | Key::Quote)))
        {
            return None;
        }
        // egui provides paste as a text payload, not a physical key event.
        if sequence
            .iter()
            .any(|s| s.key == Key::V && s.command && !s.alt && !s.shift)
        {
            return None;
        }
        let id = source.get("command")?.as_str()?;
        let remove = id.starts_with('-');
        let action = if id.is_empty() {
            None
        } else {
            let mapped = action(id.strip_prefix('-').unwrap_or(id))?;
            if remove && (sequence.len() != 1 || Stroke::parse(mapped.info().1) != Some(first)) {
                return None;
            }
            Some(mapped)
        };
        let mut mask = match source.get("when") {
            None => ALL,
            Some(condition) => contexts(condition.as_str()?)?,
        };
        // These actions always target the document. Never modify it while
        // another text box or terminal has focus.
        use Action::*;
        if matches!(
            action,
            Some(
                Undo | Redo
                    | Cut
                    | Copy
                    | Paste
                    | SelectAll
                    | NextMatch | PreviousMatch | MoveNextMatch | MovePreviousMatch
                    | NextHighlight | PreviousHighlight | TriggerHighlight
                    | ReviewAdd|ReviewFocus|ReviewNextThread|ReviewPreviousThread|ReviewNextCommented|ReviewPreviousCommented|ReviewNextRange|ReviewPreviousRange
                    | InlineTrigger | InlineAccept | InlineWord | InlineLine | InlinePrevious | InlineNext | InlineHide
                    | CursorsLineEnds | CursorsTop | CursorsBottom
                    | Fold | Unfold | ToggleFold | FoldAll | UnfoldAll | FoldRecursively | UnfoldRecursively
                    | FoldComments | FoldRegions | UnfoldRegions | FoldLevel1 | FoldLevel2 | FoldLevel3
                    | FoldLevel4 | FoldLevel5 | FoldLevel6 | FoldLevel7
                    | ToggleRecursive | FoldAllExcept | UnfoldAllExcept | ToggleImports | GotoParentFold
                    | GotoPreviousFold | GotoNextFold | CreateManualFold | RemoveManualFold
                    | AllMatches
                    | Above
                    | Below
                    | Comment
                    | Duplicate
                    | DeleteLine
                    | Format
                    | Snippets
                    | Suggest
            )
        ) {
            mask &= EDITOR | SELECTION;
        }
        Some(Self {
            source,
            sequence,
            mask,
            action,
            remove,
        })
    }
}

#[derive(Default)]
pub struct Keymap {
    rules: Vec<Binding>,
    index: HashMap<Stroke, Vec<usize>>,
    prefix: Vec<Stroke>,
    expires: f64,
    focus: u8,
}

// Persist the supported source rules only. Revalidate on load and never
// persist pending chords or compiled indices.
impl Serialize for Keymap {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.rules.iter().map(|r| &r.source))
    }
}

impl<'de> Deserialize<'de> for Keymap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::compile(Vec::<Value>::deserialize(deserializer)?))
    }
}

impl Keymap {
    fn compile(entries: Vec<Value>) -> Self {
        let mut map = Self::default();
        for rule in entries.into_iter().filter_map(Binding::parse) {
            map.index
                .entry(rule.sequence[0])
                .or_default()
                .push(map.rules.len());
            map.rules.push(rule);
        }
        map
    }

    pub fn import(&mut self, path: &Path) -> Result<(usize, usize), String> {
        let entries = crate::import::read_array(path)?;
        let total = entries.len();
        let next = Self::compile(entries);
        let count = next.len();
        if count > 0 || total == 0 {
            *self = next;
        }
        Ok((count, total - count))
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn press(
        &mut self,
        key: Key,
        mods: Modifiers,
        now: f64,
        editor: bool,
        terminal: bool,
        selected: bool,
    ) -> Outcome {
        let focus = if terminal {
            TERMINAL
        } else if editor {
            if selected { SELECTION } else { EDITOR }
        } else {
            OTHER
        };
        if now >= self.expires || self.focus != focus {
            self.prefix.clear();
        }
        if !self.prefix.is_empty() && key == Key::Escape {
            self.prefix.clear();
            return Outcome::Consumed;
        }
        let stroke = Stroke::new(key, mods);
        let first = self.prefix.first().copied().unwrap_or(stroke);
        let Some(indices) = self.index.get(&first) else {
            return Outcome::Pass;
        };
        self.prefix.push(stroke);
        let mut consume = self.prefix.len() > 1;
        for &index in indices.iter().rev() {
            let binding = &self.rules[index];
            if binding.mask & focus == 0 || !binding.sequence.starts_with(&self.prefix) {
                continue;
            }
            if binding.remove {
                consume = true;
                continue;
            }
            if binding.sequence.len() > self.prefix.len() {
                self.expires = now + 5.0;
                self.focus = focus;
                let keys = binding.source["key"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .take(self.prefix.len())
                    .collect::<Vec<_>>()
                    .join(" ");
                return Outcome::Pending(format!(
                    "({keys}) was pressed. Waiting for the next key…"
                ));
            }
            self.prefix.clear();
            return binding.action.map_or(Outcome::Consumed, Outcome::Run);
        }
        self.prefix.clear();
        if consume {
            Outcome::Consumed
        } else {
            Outcome::Pass
        }
    }
}
impl Keymap{
    pub(crate) fn label(&self,action:Action)->&str {
        match self.rules.iter().rev().find(|rule|rule.action==Some(action)) {
            Some(rule) if rule.remove => "",
            Some(rule)=>rule.source["key"].as_str().unwrap_or_default(),
            None=>action.info().1,
        }
    }
    pub(crate) fn assigned(&self,action:Action)->bool{
        self.rules.iter().any(|rule|rule.source["command"]==action.local_id())
    }
    pub(crate) fn conflict(&self,action:Action,shortcut:&str)->Option<&'static str>{
        let keys=|s:&str|s.split_ascii_whitespace().map(Stroke::parse).collect::<Option<Vec<_>>>();
        let seq=keys(shortcut)?;
        if let Some(binding)=self.rules.iter().rev().find(|r|r.sequence==seq && !r.remove){
            return binding.action.filter(|other|*other!=action).map(|other|other.info().0);
        }
        Action::ALL.iter().copied().find(|&other|other!=action && keys(other.info().1).is_some_and(|s|s==seq)).map(|a|a.info().0)
    }
    pub(crate) fn can_assign(action:Action,shortcut:&str)->bool{
        Binding::parse(serde_json::json!({"key":shortcut,"command":action.local_id()})).is_some()
    }
    pub(crate) fn assign(&mut self,action:Action,shortcut:Option<&str>)->bool{
        if shortcut.is_some_and(|s|!Self::can_assign(action,s)){return false;}
        let mut entries:Vec<_>=self.rules.iter()
            .filter(|rule|rule.source["command"]!=action.local_id()).map(|r|r.source.clone()).collect();
        if let Some(s)=shortcut{
            entries.push(serde_json::json!({"key":s,"command":action.local_id()}));
        }
        *self=Self::compile(entries);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctrl(map: &mut Keymap, key: Key, now: f64) -> Outcome {
        map.press(key, Modifiers::COMMAND, now, true, false, false)
    }

    #[test]
    fn single_chord_conflicts_cancellation_and_timeout() {
        let mut map = Keymap::compile(vec![
            json!({"key":"Ctrl+K","command":"actions.find"}),
            json!({"key":"ctrl+k ctrl+c","command":"editor.action.commentLine"}),
            json!({"key":"ctrl+k ctrl+i","command":"editor.action.showHover"}),
            json!({"key":"ctrl+i","command":"workbench.action.gotoLine"}),
        ]);
        assert!(matches!(ctrl(&mut map,Key::K,0.),Outcome::Pending(s) if s.contains("ctrl+k")));
        assert!(matches!(
            ctrl(&mut map, Key::C, 1.),
            Outcome::Run(Action::Comment)
        ));
        assert!(matches!(ctrl(&mut map, Key::K, 2.), Outcome::Pending(_)));
        assert!(matches!(
            ctrl(&mut map, Key::I, 3.),
            Outcome::Run(Action::Hover)
        ));
        assert!(matches!(ctrl(&mut map, Key::K, 4.), Outcome::Pending(_)));
        assert!(matches!(ctrl(&mut map, Key::S, 5.), Outcome::Consumed));
        assert!(matches!(ctrl(&mut map, Key::K, 6.), Outcome::Pending(_)));
        assert!(matches!(ctrl(&mut map, Key::Escape, 7.), Outcome::Consumed));
        assert!(matches!(
            ctrl(&mut map, Key::I, 8.),
            Outcome::Run(Action::Line)
        ));
        assert!(matches!(ctrl(&mut map, Key::K, 9.), Outcome::Pending(_)));
        assert!(matches!(
            ctrl(&mut map, Key::I, 15.),
            Outcome::Run(Action::Line)
        ));
    }

    #[test]
    fn context_override_removal_and_editor_focus() {
        let mut map = Keymap::compile(vec![
            json!({"key":"ctrl+s","command":"-workbench.action.files.save"}),
            json!({"key":"ctrl+s","command":"editor.action.formatDocument","when":"editorTextFocus && editorHasSelection && !editorReadonly"}),
            json!({"key":"ctrl+k","command":"editor.action.deleteLines"}),
            json!({"key":"ctrl+k","command":"workbench.action.terminal.toggleTerminal","when":"terminalFocus"}),
            json!({"key":"ctrl+/","command":""}),
        ]);
        assert!(matches!(ctrl(&mut map, Key::S, 0.), Outcome::Consumed));
        assert!(matches!(
            map.press(Key::S, Modifiers::CTRL, 0., true, false, true),
            Outcome::Run(Action::Format)
        ));
        assert!(matches!(
            map.press(Key::K, Modifiers::CTRL, 0., false, true, false),
            Outcome::Run(Action::Terminal)
        ));
        assert!(matches!(
            map.press(Key::K, Modifiers::CTRL, 0., false, false, false),
            Outcome::Pass
        ));
        assert!(matches!(ctrl(&mut map, Key::Slash, 0.), Outcome::Consumed));
    }

    #[test]
    fn read_keybindings_jsonc_and_persist_only_supported_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keybindings.json");
        std::fs::write(&path, r#"[
            // keybindings with comments
            {"key":"ctrl+shift+down", "command":"editor.action.copyLinesDownAction", "extra":"discard",},
            {"key":"ctrl+s", "command":"workbench.action.tasks.runTask", "args":"do not run"},
            {"key":"ctrl+s", "command":"workbench.action.tasks.reRunTask"},
            {"key":"ctrl+s", "command":"extension.unknown"},
            {"key":"ctrl+s", "command":"actions.find", "when":"!unknownCondition"},
            {"key":"x", "command":"editor.action.deleteLines"},
            {"key":"ctrl+q", "command":"editor.action.insertSnippet", "args":{"snippet":"unsafe"}},
            {"key":"ctrl+v", "command":"actions.find"},
            {"key":"f10", "command":"workbench.action.quickOpen"},
        ]"#).unwrap();
        let mut map = Keymap::default();
        assert_eq!(map.import(&path).unwrap(), (2, 7));
        let saved = serde_json::to_string(&map).unwrap();
        assert!(!saved.contains("extra") && !saved.contains("args"));
        let mut loaded: Keymap = serde_json::from_str(&saved).unwrap();
        assert!(matches!(
            loaded.press(
                Key::ArrowDown,
                Modifiers::CTRL | Modifiers::SHIFT,
                0.,
                true,
                false,
                false
            ),
            Outcome::Run(Action::Duplicate)
        ));
        assert!(matches!(
            loaded.press(Key::F10, Modifiers::NONE, 0., true, false, false),
            Outcome::Run(Action::Quick)
        ));
        std::fs::write(&path, "[").unwrap();
        assert!(loaded.import(&path).is_err());
        assert_eq!(loaded.len(), 2);
        loaded.reset();
        assert_eq!(loaded.len(), 0);
    }
}
