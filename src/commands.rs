use super::*;
use egui::Event;
use egui::Key as K;

macro_rules! actions {
    ($($id:ident,$label:literal,$key:literal;)*)=>{
        #[derive(PartialEq,Eq,Clone,Copy)]
        pub enum Action{$($id),*}
        impl Action{
            pub fn info(self)->(&'static str,&'static str){match self{$(Self::$id=>($label,$key)),*}}
            pub fn local_id(self)->&'static str{match self{$(Self::$id=>concat!("oxide.command.",stringify!($id))),*}}
            pub const ALL:&'static[Action]=&[$(Self::$id),*];
        }
    }
}
actions! {
    New,"File: New Text File","Ctrl+N";
    Open,"File: Open File…","Ctrl+O";
    Folder,"File: Open Folder…","Ctrl+K Ctrl+O";
    OpenWorkspace,"File: Open Workspace from File…","";
    SaveWorkspace,"File: Save Workspace As…","";
    AddFolder,"File: Add Folder to Workspace…","";
    OpenEditors,"Explorer: Toggle Open Editors","";
    Recent,"File: Open Recent Project…","Ctrl+R";
    Save,"File: Save","Ctrl+S";
    SaveAs,"File: Save As…","Ctrl+Shift+S";
    SaveAll,"File: Save All","Ctrl+Alt+S";
    RevertFile,"File: Revert File","";
    Close,"File: Close Editor","Ctrl+W";
    Quit,"File: Exit","Alt+F4";
    Undo,"Edit: Undo","Ctrl+Z";
    Redo,"Edit: Redo","Ctrl+Y";
    Cut,"Edit: Cut","Ctrl+X";
    Copy,"Edit: Copy","Ctrl+C";
    Paste,"Edit: Paste","Ctrl+V";
    SelectAll,"Selection: Select All","Ctrl+A";
    NextMatch,"Add Selection to Next Find Match","Ctrl+D";
    PreviousMatch,"Add Selection to Previous Find Match","";
    MoveNextMatch,"Move Last Selection to Next Find Match","Ctrl+K Ctrl+D";
    MovePreviousMatch,"Move Last Selection to Previous Find Match","";
    AllMatches,"Select All Occurrences of Find Match","Ctrl+Shift+L";
    Above,"Add Cursor Above","Ctrl+Alt+Up";
    Below,"Add Cursor Below","Ctrl+Alt+Down";
    CursorsLineEnds,"Add Cursors to Line Ends","Shift+Alt+I";
    CursorsTop,"Add Cursors to Top","";
    CursorsBottom,"Add Cursors to Bottom","";
    Comment,"Edit: Toggle Line Comment","Ctrl+/";
    Duplicate,"Edit: Copy Line Down","Alt+Shift+Down";
    DeleteLine,"Edit: Delete Line","Ctrl+Shift+K";
    Find,"Edit: Find","Ctrl+F";
    Replace,"Edit: Replace","Ctrl+H";
    Search,"Search: Find in Files","Ctrl+Shift+F";
    Multi,"Search: Edit Results in Multibuffer","";
    Palette,"View: Command Palette…","Ctrl+Shift+P";
    Explorer,"View: Explorer","Ctrl+Shift+E";
    Blame,"Git: Show Line Blame","";
    FileHistory,"Git: Show File History","";
    ImportSettings,"Preferences: Import VS Code Settings…","";
    ImportSnippets,"Preferences: Import Snippets for Current Language…","";
    Git,"View: Source Control","Ctrl+Shift+G";
    GitRefresh,"Git: Refresh","";
    GitStageAll,"Git: Stage All Changes","";
    GitUnstageAll,"Git: Unstage All Changes","";
    GitCommit,"Git: Commit Staged…","";
    GitCheckout,"Git: Checkout to…","";
    GitOpenChanges,"Git: Open Changes","";
    Problems,"View: Problems","Ctrl+Shift+M";
    Outline,"View: Outline","";
    Sidebar,"View: Toggle Primary Side Bar","Ctrl+B";
    SplitDown,"View: Split Editor Down","";
    SplitRight,"View: Split Editor Right","";
    JoinGroups,"View: Join All Editor Groups","";
    FirstGroup,"View: Focus First Editor Group","Ctrl+1";
    SecondGroup,"View: Focus Second Editor Group","Ctrl+2";
    Split,"View: Toggle Split Editor","Ctrl+\\";
    Zen,"View: Toggle Zen Mode","Ctrl+K Z";
    FullScreen,"View: Toggle Full Screen","F11";
    Minimap,"View: Toggle Minimap","";
    StickyScroll,"View: Toggle Sticky Scroll","";
    ToggleHighlights,"View: Toggle Occurrence Highlighting","";
    ToggleHints,"View: Toggle Inlay Hints","";
    InlineTrigger,"Trigger Inline Suggestion","";
    InlineAccept,"Accept Inline Suggestion","Tab";
    InlineWord,"Accept Next Word Of Inline Suggestion","Ctrl+Right";
    InlineLine,"Accept Next Line Of Inline Suggestion","";
    InlinePrevious,"Show Previous Inline Suggestion","Alt+[";
    InlineNext,"Show Next Inline Suggestion","Alt+]";
    InlineHide,"Hide Inline Suggestion","Escape";
    InlineToggle,"View: Toggle Inline Suggestions","";
    ToggleLenses,"View: Toggle CodeLens","";
    ToggleTypeHints,"JavaScript and TypeScript: Toggle Inferred Types and Parameter Names","";
    ToggleReferenceLenses,"JavaScript and TypeScript: Toggle References CodeLens","";
    ToggleImplementationLenses,"JavaScript and TypeScript: Toggle Implementations CodeLens","";
    ReviewAdd,"Comments: Add Comment on Current Selection","Ctrl+K Ctrl+Alt+C";
    ReviewFocus,"Comments: Focus Comment on Current Line","";
    ReviewNextThread,"Comments: Go to Next Comment Thread","Alt+F9";
    ReviewPreviousThread,"Comments: Go to Previous Comment Thread","Shift+Alt+F9";
    ReviewNextCommented,"Comments: Go to Next Commented Range","Alt+F10";
    ReviewPreviousCommented,"Comments: Go to Previous Commented Range","Shift+Alt+F10";
    ReviewNextRange,"Comments: Go to Next Commenting Range","Ctrl+K Ctrl+Alt+Down";
    ReviewPreviousRange,"Comments: Go to Previous Commenting Range","Ctrl+K Ctrl+Alt+Up";
    TriggerHighlight,"Trigger Symbol Highlight","";
    NextHighlight,"Go to Next Symbol Highlight","F7";
    PreviousHighlight,"Go to Previous Symbol Highlight","Shift+F7";
    Fold,"Fold","Ctrl+Shift+[";
    Unfold,"Unfold","Ctrl+Shift+]";
    ToggleFold,"Toggle Fold","Ctrl+K Ctrl+L";
    FoldAll,"Fold All","Ctrl+K Ctrl+0";
    UnfoldAll,"Unfold All","Ctrl+K Ctrl+J";
    FoldRecursively,"Fold Recursively","Ctrl+K Ctrl+[";
    UnfoldRecursively,"Unfold Recursively","Ctrl+K Ctrl+]";
    FoldComments,"Fold All Block Comments","Ctrl+K Ctrl+/";
    FoldRegions,"Fold All Regions","Ctrl+K Ctrl+8";
    UnfoldRegions,"Unfold All Regions","Ctrl+K Ctrl+9";
    ToggleRecursive,"Toggle Fold Recursively","Ctrl+K Ctrl+Shift+L";
    FoldAllExcept,"Fold All Except Selected","Ctrl+K Ctrl+-";
    UnfoldAllExcept,"Unfold All Except Selected","Ctrl+K Ctrl+=";
    ToggleImports,"Toggle Import Fold","";
    GotoParentFold,"Go to Parent Fold","";
    GotoPreviousFold,"Go to Previous Folding Range","";
    GotoNextFold,"Go to Next Folding Range","";
    CreateManualFold,"Create Folding Range from Selection","Ctrl+K Ctrl+,";
    RemoveManualFold,"Remove Manual Folding Ranges","Ctrl+K Ctrl+.";
    FoldLevel1,"Fold Level 1","Ctrl+K Ctrl+1";
    FoldLevel2,"Fold Level 2","Ctrl+K Ctrl+2";
    FoldLevel3,"Fold Level 3","Ctrl+K Ctrl+3";
    FoldLevel4,"Fold Level 4","Ctrl+K Ctrl+4";
    FoldLevel5,"Fold Level 5","Ctrl+K Ctrl+5";
    FoldLevel6,"Fold Level 6","Ctrl+K Ctrl+6";
    FoldLevel7,"Fold Level 7","Ctrl+K Ctrl+7";
    Animation,"View: Toggle Typing Motion","";
    FrameMeter,"View: Toggle FPS Counter","";
    Centered,"View: Toggle Centered Layout","";
    Keystrokes,"View: Toggle Keystroke Overlay","";
    Relative,"View: Toggle Relative Line Numbers","";
    InlineDiagnostics,"View: Toggle Inline Diagnostics","";
    NextProblem,"Go: Next Problem","F8";
    PreviousProblem,"Go: Previous Problem","Shift+F8";
    ColorTheme,"Preferences: Color Theme","Ctrl+K Ctrl+T";
    Settings,"Preferences: Settings","Ctrl+,";
    Vim,"Preferences: Toggle Vim Mode","";
    Back,"Go: Back","Alt+Left";
    Forward,"Go: Forward","Alt+Right";
    Quick,"Go: Quick Open…","Ctrl+P";
    Symbol,"Go: Go to Symbol in Editor…","Ctrl+Shift+O";
    FocusBreadcrumbs,"View: Focus and Select Breadcrumbs","Ctrl+Shift+.";
    ChangeLanguage,"View: Change Language Mode","Ctrl+K M";
    ChangeIndent,"View: Change Indentation","";
    ChangeEol,"File: Change End of Line Sequence","";
    ChangeEncoding,"File: Change File Encoding","";
    Line,"Go: Go to Line/Column…","Ctrl+G";
    Definition,"Go: Go to Definition","F12";
    Declaration,"Go: Go to Declaration","";
    TypeDefinition,"Go: Go to Type Definition","";
    Implementations,"Go: Go to Implementations","Ctrl+F12";
    References,"Go: Go to References","Shift+F12";
    ProviderSymbols,"Go: Go to Symbol via Extension…","";
    Rename,"Edit: Rename Symbol","F2";
    QuickFix,"Edit: Quick Fix…","Ctrl+.";
    FormatSelection,"Edit: Format Selection","Ctrl+K Ctrl+F";
    Format,"Edit: Format Document","Shift+Alt+F";
    Hover,"Edit: Show Symbol Information","Ctrl+K Ctrl+I";
    Snippets,"Insert Snippet…","Ctrl+Alt+Space";
    ParamHints,"Edit: Trigger Parameter Hints","Ctrl+Shift+Space";
    Suggest,"Edit: Trigger Suggest","Ctrl+Space";
    TogglePanel,"View: Toggle Panel","Ctrl+J";
    PanelSize,"View: Toggle Maximized Panel","";
    OutputPanel,"View: Toggle Output","Ctrl+Shift+U";
    DebugConsole,"View: Toggle Debug Console","Ctrl+Shift+Y";
    Ports,"View: Ports","";
    NewTerminal,"Terminal: Create New Terminal","Ctrl+Shift+\u{60}";
    Terminal,"Terminal: Toggle Integrated Terminal","Ctrl+\u{60}";
    Task,"Terminal: Run Task…","Ctrl+Shift+B";
    Repeat,"Terminal: Rerun Last Task","";
    DebugStart,"Debug: Start Debugging","F5";
    DebugPause,"Debug: Pause","F6";
    DebugStop,"Debug: Stop","Shift+F5";
    DebugRestart,"Debug: Restart","Ctrl+Shift+F5";
    DebugStepOver,"Debug: Step Over","F10";
    DebugStepInto,"Debug: Step Into","F11";
    DebugStepOut,"Debug: Step Out","Shift+F11";
    Breakpoint,"Debug: Toggle Breakpoint","F9";
    ClearBreakpoints,"Debug: Remove All Breakpoints","";
    DebugConfig,"Debug: Open launch.json","";
    Refresh,"Explorer: Refresh Files and Git","";
    RunView,"View: Run and Debug","Ctrl+Shift+D";
    Testing,"View: Testing","";
    TestRefresh,"Testing: Refresh Tests","";
    TestRunAll,"Testing: Run All Tests","Ctrl+; A";
    TestRunCursor,"Testing: Run Test at Cursor","Ctrl+; C";
    TestRunFile,"Testing: Run Tests in Current File","Ctrl+; F";
    TestRerun,"Testing: Rerun Last Run","Ctrl+; L";
    TestFailed,"Testing: Rerun Failed Tests","Ctrl+; E";
    TestDebugAll,"Testing: Debug All Tests","Ctrl+; Ctrl+A";
    TestDebugCursor,"Testing: Debug Test at Cursor","Ctrl+; Ctrl+C";
    TestDebugFile,"Testing: Debug Tests in Current File","Ctrl+; Ctrl+F";
    TestDebugLast,"Testing: Debug Last Run","Ctrl+; Ctrl+L";
    TestDebugFailed,"Testing: Debug Failed Tests","Ctrl+; Ctrl+E";
    TestCoverageAll,"Testing: Run All Tests with Coverage","Ctrl+; Ctrl+Shift+A";
    TestCoverageCursor,"Testing: Run Test at Cursor with Coverage","Ctrl+; Ctrl+Shift+C";
    TestCoverageFile,"Testing: Run Current File with Coverage","Ctrl+; Ctrl+Shift+F";
    TestCoverageLast,"Testing: Run Last Run with Coverage","Ctrl+; Ctrl+Shift+L";
    TestCancel,"Testing: Cancel Test Run","Ctrl+; Ctrl+X";
    TestResults,"Testing: Show Most Recent Output","Ctrl+; Ctrl+O";
    TestClear,"Testing: Clear All Results","";
    NotebookText,"Notebook: Reopen With Text Editor","";
    NotebookOpen,"Notebook: Reopen With Jupyter Notebook","";
    NotebookNew,"Jupyter: Create New Jupyter Notebook","";
    NotebookSelect,"Notebook: Select Notebook Kernel","";
    NotebookRun,"Notebook: Execute Cell","Ctrl+Enter";
    NotebookRunAdvance,"Notebook: Execute Cell and Select Below","Shift+Enter";
    NotebookRunInsert,"Notebook: Execute Cell and Insert Below","Alt+Enter";
    NotebookRunAbove,"Notebook: Execute Cells Above","";
    NotebookRunBelow,"Notebook: Execute Cell and Below","";
    NotebookRunAll,"Notebook: Run All","";
    NotebookStop,"Notebook: Stop Kernel","";
    NotebookCode,"Notebook: Insert Code Cell Below","";
    NotebookAbove,"Notebook: Insert Code Cell Above","";
    NotebookMarkdown,"Notebook: Insert Markdown Cell Below","";
    NotebookMoveUp,"Notebook: Move Cell Up","Alt+Up";
    NotebookMoveDown,"Notebook: Move Cell Down","Alt+Down";
    NotebookToCode,"Notebook: Change Cell to Code","";
    NotebookToMarkdown,"Notebook: Change Cell to Markdown","";
    NotebookClear,"Notebook: Clear Cell Outputs","";
    NotebookClearAll,"Notebook: Clear All Outputs","";
    NotebookEdit,"Notebook: Edit Cell","";
    NotebookQuitEdit,"Notebook: Stop Editing Cell","";
    NotebookDelete,"Notebook: Delete Cell","";
    NotebookSplit,"Notebook: Split Cell","";
    MarkdownPreview,"Markdown: Open Preview","";
    MarkdownToggle,"Markdown: Toggle Preview","Ctrl+Shift+V";
    MarkdownBeside,"Markdown: Open Preview to the Side","Ctrl+K V";
    MarkdownSource,"Markdown: Show Source","";
    ImageOpen,"Image Preview: Open Image","";
    ImageFit,"Image Preview: Fit Whole Image","";
    ImageActual,"Image Preview: Actual Size","";
    ImageZoomIn,"Image Preview: Zoom In","";
    ImageZoomOut,"Image Preview: Zoom Out","";
    BinaryHex,"Hex Editor: View Hexadecimal Bytes","";
    BinaryBits,"Hex Editor: View Binary Digits","";
    BinaryArchive,"Hex Editor: Toggle ZIP Explorer","";
    BinaryGoto,"Hex Editor: Go to Offset","Ctrl+G";
    BinaryFind,"Hex Editor: Find Bytes","Ctrl+F";
    BinaryCopy,"Hex Editor: Copy Selection as Hex","";
    BinaryCopyBits,"Hex Editor: Copy Selection as Binary","";
    BinaryCopyText,"Hex Editor: Copy Selection as Text","";
    BinaryCopyOffset,"Hex Editor: Copy Offset","";
    BinarySave,"Hex Editor: Save Selection As…","";
    BinaryReload,"Hex Editor: Reload File","";
    BinaryInspector,"Hex Editor: Toggle Data Inspector","";
    BinaryText,"Hex Editor: Reopen With Text Editor","";
    Chat,"Chat: Open Chat","Ctrl+Alt+I";
    Ask,"Chat: Ask About Selection","Ctrl+I";
    AgentRegistry,"Chat: Browse Agent Registry","";
    McpRegistry,"MCP: Browse Server Registry","";
    SkillRegistry,"Chat: Browse Skills","";
    InstalledSkills,"Chat: Manage Installed Skills","";
    McpTools,"MCP: Show Tools, Prompts and Resources","";
    Tools,"View: Language Tools","";
    Extensions,"View: Extensions","Ctrl+Shift+X";
    Workbench,"Extensions: Open Oxide Workbench","";
    InstallVsix,"Extensions: Install from VSIX…","";
    RefreshExtensions,"Extensions: Refresh Installed Extensions","";
    RestartExtensions,"Extensions: Restart Extension Host","";
    NewWindow,"File: New Window","Ctrl+Shift+N";
    Notes,"Help: Show Release Notes","";
    ProfileView,"View: Local Profile","";
    Trust,"Workspaces: Manage Workspace Trust","";
    RightSide,"View: Toggle Secondary Side Bar","Ctrl+Alt+B";
    LayoutMenu,"View: Customize Layout…","";
    Welcome,"Help: Welcome","";
    Help,"Help: About Oxide","";
    Review,"File: Compare Active File with Saved","";
    Shortcuts,"Preferences: Open Keyboard Shortcuts","Ctrl+K Ctrl+S";
    ImportKeys,"Preferences: Import VS Code Keyboard Shortcuts…","";
    StartTools,"IntelliSense: Start for Current Language","";
    Connect,"Language Server: Configure…","";
    Disconnect,"Language Server: Stop","";
}
use Action::*;
pub struct PaletteState {
    pub mode: Action,
    pub query: String,
    pub index: usize,
    pub focus: bool,
    pub navigation: crate::outline::Navigation,
    pub status:crate::status_menu::Page,
}

fn shortcut(k: K, m: Modifiers) -> Option<Action> {
    Some(match (m.command, m.shift, m.alt, k) {
        (true,false,true,K::I)=>Chat,
        (true,false,false,K::I)=>Ask,
        (true,true,false,K::OpenBracket | K::OpenCurlyBracket)=>Fold,
        (true,true,false,K::CloseBracket | K::CloseCurlyBracket)=>Unfold,
        (true, false, true, K::OpenBracket) if cfg!(target_os="macos")=>Fold,
        (true, false, true, K::CloseBracket) if cfg!(target_os="macos")=>Unfold,
        (true, true, false, K::D) => RunView,
        (true, true, false, K::X) => Extensions,
        (true, true, false, K::N) => NewWindow,
        (true, false, false, K::N) => New,
        (true, false, false, K::O) => Open,
        (true, true, false, K::O) => Symbol,
        (true, false, false, K::R) => Recent,
        (true, false, false, K::S) => Save,
        (true, true, false, K::S) => SaveAs,
        (true, false, true, K::S) => SaveAll,
        (true, false, false, K::W) => Close,
        (true, false, false, K::F) => Find,
        (true, false, false, K::H) => Replace,
        (true, true, false, K::F) => Search,
        (true, true, false, K::P) | (_, _, _, K::F1) => Palette,
        (true, true, false, K::E) => Explorer,
        (true, true, false, K::G) => Git,
        (true, true, false, K::M) => Problems,
        (true, false, true, K::B) => RightSide,
        (true, false, false, K::B) => Sidebar,
        (true, false, false, K::Num1) => FirstGroup,
        (true, false, false, K::Num2) => SecondGroup,
        (true, false, false, K::Backslash) => Split,
        (false,true,false,K::F11)=>DebugStepOut,
        (false,false,false, K::F11) => FullScreen,
        (true, false, false, K::Comma) => Settings,
        (false, false, true, K::ArrowLeft) => Back,
        (false, false, true, K::ArrowRight) => Forward,
        (true, false, false, K::P) => Quick,
        (true, true, false, K::Period | K::Semicolon | K::Colon) => FocusBreadcrumbs,
        (true, false, false, K::G) => Line,
        (false, false, false, K::F8) => NextProblem,
        (false, true, false, K::F8) => PreviousProblem,
        (false, true, false, K::F12) => References,
        (true, false, false, K::F12) => Implementations,
        (false, false, false, K::F2) => Rename,
        (true, false, false, K::Period) => QuickFix,
        (_, _, _, K::F12) => Definition,
        (false, true, true, K::F) => Format,
        (true, true, false, K::Space) => ParamHints,
        (true, false, true, K::Space) => Snippets,
        (true, false, false, K::Space) => Suggest,
        (true, true, false, K::Backtick) => NewTerminal,
        (true, false, false, K::Backtick) => Terminal,
        (true,false,false,K::J)=>TogglePanel,
        (true,true,false,K::U)=>OutputPanel,
        (true,true,false,K::Y)=>DebugConsole,
        (true, true, false, K::B) => Task,
        (true,true,false,K::F5)=>DebugRestart,
        (false,true,false,K::F5)=>DebugStop,
        (false,false,false,K::F5)=>DebugStart,
        (false,false,false,K::F6)=>DebugPause,
        (false,false,false,K::F9)=>Breakpoint,
        (false,false,false,K::F10)=>DebugStepOver,
        _ => return None,
    })
}
fn editing(k: K, m: Modifiers) -> Option<Action> {
    Some(match (m.command, m.shift, m.alt, k) {
        (true, false, false, K::Z) => Undo,
        (true, true, false, K::Z) | (true, false, false, K::Y) => Redo,
        (true, false, false, K::A) => SelectAll,
        (true, false, false, K::D) => NextMatch,
        (false,false,true,K::F9)=>ReviewNextThread,
        (false,true,true,K::F9)=>ReviewPreviousThread,
        (false,false,true,K::F10)=>ReviewNextCommented,
        (false,true,true,K::F10)=>ReviewPreviousCommented,
        (false,false,false,K::F7)=>NextHighlight,
        (false,true,false,K::F7)=>PreviousHighlight,
        (true, true, false, K::L) => AllMatches,
        (false,true,true,K::I)=>CursorsLineEnds,
        (false,true,true,K::ArrowUp) | (true,true,false,K::ArrowUp) if cfg!(target_os="linux")=>Above,
        (false,true,true,K::ArrowDown) | (true,true,false,K::ArrowDown) if cfg!(target_os="linux")=>Below,
        (true, _, true, K::ArrowUp) => Above,
        (true, _, true, K::ArrowDown) => Below,
        (true, false, false, K::Slash) => Comment,
        (false, true, true, K::ArrowDown) => Duplicate,
        (true, true, false, K::K) => DeleteLine,
        _ => return None,
    })
}
impl App {
    pub fn side(&mut self, side: Side) {
        self.sidebar = true;
        self.side = side;
        self.zen = false;
        if side == Side::Search {
            self.search.focus = true
        }
        if side == Side::Git {
            self.scm.open(&mut self.project)
        }
    }
    pub fn action(&mut self, ctx: &Context, action: Action) {
        self.menu = None;
        self.palette = None;
        if self.notebook_intercept(ctx,action){return;}
        if self.preview_intercept(ctx,action){return;}
        if self.binary_intercept(ctx,action){return;}
        if !self.trusted && matches!(action, Task | Repeat | Terminal | NewTerminal | Blame | FileHistory) {
            self.trust_dialog = true;
            return;
        }
        if action==Suggest && !self.suggest.items.is_empty() &&
            self.suggest.origin==Some((self.current(),self.doc().b.revision,self.doc().b.primary().head)){
            self.suggest.details = !self.suggest.details;
            ctx.request_repaint();
            return;
        }
        self.suggest = Default::default();
        clear_focus(ctx);
        self.language.pending = None;
        if self.extensions.selected.is_some() {
            if action == Close {
                self.extensions.selected = None;
                return;
            }
            if matches!(
                action,
                Notes | Welcome | New | Quick | Review | Multi | Symbol | Line | Split
            ) {
                self.extensions.selected = None;
            } else if matches!(
                action,
                Save | SaveAs
                    | Undo
                    | Redo
                    | Copy
                    | Cut
                    | Paste
                    | SelectAll
                    | NextMatch | PreviousMatch | MoveNextMatch | MovePreviousMatch
                    | CursorsLineEnds | CursorsTop | CursorsBottom
                    | AllMatches
                    | Above
                    | Below
                    | Comment
                    | Duplicate
                    | DeleteLine
                    | Format
                    | Snippets
                    | Suggest
                    | Definition
                    | NextHighlight | PreviousHighlight | TriggerHighlight
                    | ReviewAdd|ReviewFocus|ReviewNextThread|ReviewPreviousThread|ReviewNextCommented|ReviewPreviousCommented|ReviewNextRange|ReviewPreviousRange
                    | Declaration | TypeDefinition | Implementations | References
                    | ProviderSymbols | Rename | QuickFix | FormatSelection
                    | Hover
                    | ParamHints
            ) {
                return;
            }
        }
        if self.welcome {
            match action {
                Close => {
                    self.page_open = false;
                    self.welcome = false;
                    return;
                }
                Save | SaveAs | RevertFile | Undo | Redo | Copy | Cut | Paste | SelectAll | NextMatch
                | NextHighlight | PreviousHighlight | TriggerHighlight
                | ReviewAdd|ReviewFocus|ReviewNextThread|ReviewPreviousThread|ReviewNextCommented|ReviewPreviousCommented|ReviewNextRange|ReviewPreviousRange
                | PreviousMatch | MoveNextMatch | MovePreviousMatch | CursorsLineEnds | CursorsTop | CursorsBottom
                | AllMatches | Above | Below | Comment | Duplicate | DeleteLine => return,
                Split | Zen | Review | Multi | Suggest | Snippets | Hover | Definition | Format
                | Line | Symbol | Find | Replace => self.welcome = false,
                _ => {}
            }
        }
        if self.review.is_some() && matches!(action, Close) {
            self.review = None;
            return;
        }
        if !matches!(
            action,
            Palette
                | Quick
                | Settings
                | ColorTheme
                | Explorer
                | Outline
                | Git
                | Problems
                | Extensions
                | Workbench
                | InstallVsix
                | RefreshExtensions
                | RestartExtensions
                | Tools
                | Chat | Ask | AgentRegistry | McpRegistry | SkillRegistry | InstalledSkills | McpTools
                | RunView | Testing | TestResults | TestClear | TestRefresh | TestCancel
                | Help
                | Terminal | NewTerminal | TogglePanel | OutputPanel | DebugConsole | Ports | PanelSize
                | Sidebar
                | Search
        ) {
            self.review = None;
        }
        match action {
            ProfileView => self.side(Side::Profile),
            NotebookText | NotebookOpen => self.notebook_mode(self.current(),action==NotebookOpen),
            MarkdownPreview | MarkdownToggle | MarkdownBeside | MarkdownSource | ImageOpen
                | ImageFit | ImageActual | ImageZoomIn | ImageZoomOut => self.preview_command(action),
            BinaryHex | BinaryBits | BinaryArchive | BinaryGoto | BinaryFind | BinaryCopy
                | BinaryCopyBits | BinaryCopyText | BinaryCopyOffset | BinarySave | BinaryReload
                | BinaryInspector | BinaryText => self.binary_command(ctx,action),
            NotebookNew | NotebookSelect | NotebookRun | NotebookRunAdvance | NotebookRunInsert
                | NotebookRunAbove | NotebookRunBelow | NotebookRunAll | NotebookStop | NotebookCode
                | NotebookAbove | NotebookMarkdown | NotebookMoveUp | NotebookMoveDown | NotebookToCode
                | NotebookToMarkdown | NotebookClear | NotebookClearAll | NotebookEdit | NotebookQuitEdit
                | NotebookDelete | NotebookSplit => self.notebook_command(ctx,action),
            Trust => self.trust_dialog = true,
            RightSide => self.right_bar = !self.right_bar,
            LayoutMenu => {
                self.menu_origin = pos2(ctx.content_rect().right() - 290., 30.);
                self.menu = Some(9)
            }
            Notes | Welcome => {
                self.notes = action == Notes;
                self.page_open = true;
                self.welcome = true;
                self.zen = false;
                self.multiple = None;
                self.review = None;
                self.find.visible = false;
                self.language.hover = None;
                self.focus_tab = true;
            }
            Extensions => {
                self.side(Side::Extensions);
                self.extensions.focus = true
            }
            Workbench => self.extension_workbench(ctx),
            InstallVsix => {
                self.side(Side::Extensions);
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("VS Code extension", &["vsix"])
                    .pick_file()
                {
                    self.extensions.install_vsix(ctx, path);
                }
            }
            RefreshExtensions => self.extensions.refresh(ctx),
            RestartExtensions => {
                self.extensions.stop();
                self.reset_tools();
                self.extensions.refresh(ctx);
            }
            NewWindow => {
                if let Err(e) =
                    std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn())
                {
                    self.notice(format!("Could not open a window. {e}"));
                }
            }
            Chat|Ask=>self.open_chat(action==Ask),
            AgentRegistry=>self.open_registry(ctx,registry::Kind::Agent,false),
            McpRegistry=>self.open_registry(ctx,registry::Kind::Mcp,false),
            SkillRegistry|InstalledSkills=>self.open_registry(ctx,registry::Kind::Skill,action==InstalledSkills),
            McpTools=>self.show_mcp(ctx),
            Tools => self.side(Side::Tools),
            RunView => self.side(Side::Run),
            Testing | TestRefresh | TestRunAll | TestRunCursor | TestRunFile | TestRerun | TestFailed | TestDebugAll | TestDebugCursor | TestDebugFile | TestDebugLast | TestDebugFailed | TestCoverageAll | TestCoverageCursor | TestCoverageFile | TestCoverageLast | TestCancel | TestResults | TestClear => self.test_command(ctx,action),
            Help => self.help = true,
            Review => match diff::Diff::open(self.doc()) {
                Ok(view) => {
                    self.multiple = None;
                    self.review = Some(view);
                    self.focus_tab = true;
                }
                Err(e) => self.notice(e),
            },
            ImportKeys => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose VS Code keybindings.json")
                    .add_filter("Keyboard shortcuts", &["json", "jsonc"])
                    .pick_file()
                {
                    match self.prefs.keymap.import(&path) {
                        Ok((n, skipped)) => {
                            self.notice(format!("Imported {n} shortcuts · {skipped} skipped"))
                        }
                        Err(msg) => self.notice(msg),
                    }
                }
            }
            New => {
                self.untitled += 1;
                let i = self.add(Doc::untitled(self.untitled));
                self.activate(i);
            }
            Open => {
                if let Some(files) = rfd::FileDialog::new()
                    .set_directory(&self.project.root)
                    .pick_files()
                {
                    for p in files {
                        self.open(p)
                    }
                }
            }
            OpenWorkspace=>self.choose_workspace(),
            AddFolder=>if let Err(err)=self.add_folder(){self.notice(err);},
            SaveWorkspace=>if let Err(err)=self.save_workspace_as(){self.notice(err);},
            OpenEditors=>{self.prefs.open_editors = !self.prefs.open_editors;self.side(Side::Explorer);},
            Folder => {
                if let Some(root) = rfd::FileDialog::new()
                    .set_directory(&self.project.root)
                    .pick_folder()
                {
                    self.open_folder(root)
                }
            }
            Save if self.multiple.is_none() => {
                self.save_doc(self.current(), false);
            }
            SaveAs => {
                self.save_doc(self.current(), true);
            }
            RevertFile => self.revert_file(ctx),
            Save | SaveAll => {
                for i in 0..self.docs.len() {
                    if action == Save
                        && self.multiple.as_ref().is_some_and(|view| !view.contains(i))
                    {
                        continue;
                    }
                    if self.docs[i].dirty() && !self.save_doc(i, false) {
                        break;
                    }
                }
            }
            Quit => self.quit(ctx),
            Close => {
                if self.multiple.take().is_none() {
                    self.close(self.current())
                }
            }
            Explorer => self.side(Side::Explorer),
            Git => self.side(Side::Git),
            GitRefresh | GitStageAll | GitUnstageAll | GitCommit | GitCheckout | GitOpenChanges => self.scm_command(ctx,action),
            Problems | TogglePanel | PanelSize | OutputPanel | DebugConsole | Ports | NewTerminal=>self.panel_action(ctx,action),
            Outline => self.side(Side::Outline),
            ColorTheme => self.open_theme_picker(ctx),
            Settings | Connect => self.side(Side::Settings),
            Sidebar => self.sidebar = !self.sidebar,
            Vim => {
                self.prefs.vim = !self.prefs.vim;
                self.vim.reset();
            }
            FocusBreadcrumbs => {
                if !self.welcome && self.extensions.selected.is_none() {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new("focus-breadcrumbs"), true));
                    ctx.request_repaint();
                }
            }
            ChangeLanguage => self.pick_language(ctx),
            ChangeIndent | ChangeEol | ChangeEncoding => self.pick_status(ctx, action),
            StickyScroll=>self.prefs.sticky_scroll = !self.prefs.sticky_scroll,
            ReviewAdd|ReviewFocus|ReviewNextThread|ReviewPreviousThread|ReviewNextCommented|ReviewPreviousCommented|ReviewNextRange|ReviewPreviousRange=>self.editor_comment_action(ctx,action),
            ToggleHighlights | NextHighlight | PreviousHighlight | TriggerHighlight=>self.symbol_highlight(ctx,action),
            ToggleHints | ToggleLenses | ToggleTypeHints | ToggleReferenceLenses | ToggleImplementationLenses=>self.annotation_command(ctx,action),
            InlineTrigger | InlineAccept | InlineWord | InlineLine | InlinePrevious | InlineNext | InlineHide | InlineToggle=>self.inline_command(ctx,action),
            Fold|Unfold|ToggleFold|FoldAll|UnfoldAll|FoldRecursively|UnfoldRecursively|
            FoldComments|FoldRegions|UnfoldRegions|FoldLevel1|FoldLevel2|FoldLevel3|
            ToggleRecursive|FoldAllExcept|UnfoldAllExcept|ToggleImports|GotoParentFold|
            GotoPreviousFold|GotoNextFold|CreateManualFold|RemoveManualFold|
            FoldLevel4|FoldLevel5|FoldLevel6|FoldLevel7=>{
                if !self.welcome && self.multiple.is_none() && self.extensions.selected.is_none(){
                    let d=self.doc_mut();
                    d.view.fold(ctx,&mut d.b,&d.ext,action);
                }
            }
            Animation => self.prefs.motion = !self.prefs.motion,
            Keystrokes => self.prefs.keystrokes = !self.prefs.keystrokes,
            FrameMeter => self.prefs.frame_meter = !self.prefs.frame_meter,
            Centered => self.prefs.centered = !self.prefs.centered,
            Relative => {
                self.prefs.relative = !(self.prefs.numbers && self.prefs.relative);
                self.prefs.numbers = true;
            }
            InlineDiagnostics => self.prefs.inline_diagnostics = !self.prefs.inline_diagnostics,
            NextProblem | PreviousProblem => self.visit_diagnostic(action == PreviousProblem),
            Minimap => self.prefs.minimap = !self.prefs.minimap,
            Zen => {
                self.zen = !self.zen;
                if self.zen {
                    self.terminal_open = false;
                    self.multiple = None;
                }
            }
            Split => {
                if self.second.is_some(){self.join_groups();}else{self.duplicate_group(false);}
            }
            SplitDown=>self.duplicate_group(true),
            SplitRight=>self.duplicate_group(false),
            JoinGroups=>self.join_groups(),
            FirstGroup=>self.focus_group(false),
            SecondGroup=>{
                if self.second.is_none(){self.duplicate_group(false);}else{self.focus_group(true);}
            }
            Back => self.history(true),
            Forward => self.history(false),
            Palette | Quick | Symbol | Line | Recent | Task | Shortcuts => {
                if action == Task && self.has_folder {
                    self.tasks = tasks::load(&self.project.root, self.doc().path.as_deref())
                        .unwrap_or_else(|e| {
                            self.notice(e);
                            vec![]
                        });
                }
                self.palette = Some(PaletteState {
                    mode: action,
                    query: String::new(),
                    index: 0,
                    focus: true,
                    navigation: Default::default(),
                    status:Default::default(),
                });
            }
            Repeat => {
                if self.task.is_empty() {
                    self.action(ctx, Task)
                } else {
                    self.run_at(self.task.clone(), self.task_root.clone());
                }
            }
            Terminal => self.panel_action(ctx,action),
            DebugStart=>self.debug_command(ctx,crate::debug::Command::Start),
            DebugStop=>self.debug_command(ctx,crate::debug::Command::Stop),
            DebugPause=>self.debug_command(ctx,crate::debug::Command::Pause),
            DebugRestart=>self.debug_command(ctx,crate::debug::Command::Restart),
            DebugStepOver=>self.debug_command(ctx,crate::debug::Command::StepOver),
            DebugStepInto=>self.debug_command(ctx,crate::debug::Command::StepInto),
            DebugStepOut=>self.debug_command(ctx,crate::debug::Command::StepOut),
            Breakpoint=>self.debug_command(ctx,crate::debug::Command::ToggleBreakpoint),
            ClearBreakpoints=>self.debug_command(ctx,crate::debug::Command::ClearBreakpoints),
            DebugConfig=>self.debug_command(ctx,crate::debug::Command::OpenConfig),
            FullScreen=>{let full=ctx.input(|i|i.viewport().fullscreen.unwrap_or(false));ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));}
            Refresh => self.project.refresh(),
            Search => {
                let sel = self.doc().b.selected_text();
                if !sel.is_empty() && !sel.contains('\n') {
                    self.search.text = sel;
                    self.run_search()
                }
                self.side(Side::Search);
            }
            Multi => self.edit_results(false),
            StartTools => self.start_tools(ctx),
            Find | Replace => {
                self.multiple = None;
                let sel = self.doc().b.selected_text();
                if !sel.is_empty() && !sel.contains('\n') {
                    self.find.q.text = sel;
                }
                let b=&self.doc().b;
                let c=b.primary();
                if !self.find.visible || self.find.scope.is_none(){
                    self.find.candidate=(!c.is_empty()).then(||(self.current(),b.revision,c.start()..c.end()));
                    self.find.scope=None;
                }
                self.find.visible = true;
                self.find.replace = action == Replace;
                self.find.q.focus = true;
                self.find.source = None;
            }
            Disconnect => self.disconnect_tools(),
            Blame | FileHistory => {
                let d = self.doc();
                if let Some(p) = d.path.clone() {
                    let row = d.b.row_col(d.b.primary().head).0;
                    if action == Blame {
                        if d.dirty() {
                            self.notice("Save this file before requesting line blame.");
                            return;
                        }
                        self.project.blame_line(&p, row);
                        self.git_view = Some((p, Some(row)));
                    } else {
                        self.project.history_for(&p);
                        self.git_view = Some((p, None));
                    }
                } else {
                    self.notice("Open a tracked file in this project.")
                }
            }
            ImportSettings => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("VS Code settings", &["json", "jsonc"])
                    .pick_file()
                {
                    match import::settings(&path, &mut self.prefs) {
                        Ok(n) => {
                            self.vim.reset();
                            self.apply_language_preferences();
                            self.notice(format!("Imported {n} supported preferences"));
                        }
                        Err(e) => self.notice(e),
                    }
                }
            }
            ImportSnippets => {
                let ext = self.doc().ext.clone();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("VS Code snippets", &["json", "code-snippets"])
                    .pick_file()
                {
                    match import::snippets(&path, &ext) {
                        Ok(items) if !items.is_empty() => {
                            let n = items.len();
                            self.prefs.snippets.insert(ext, items);
                            self.notice(format!(
                                "Imported {n} snippet triggers for this file type"
                            ));
                        }
                        Ok(_) => self.notice("No snippets match the current file type."),
                        Err(e) => self.notice(e),
                    }
                }
            }
            Snippets => {
                self.multiple = None;
                let d = self.doc();
                let b = &d.b;
                let head = b.primary().head;
                if b.cursors.len() != 1 {
                    self.notice("Select a single insertion point for a snippet");
                    return;
                }
                let pref = if b.primary().is_empty() {
                    syntax::prefix(&b.rope, head)
                } else {
                    String::new()
                };
                let mut items = Vec::new();
                let lower = pref.to_lowercase();
                if let Some(custom) = self.prefs.snippets.get(&d.ext) {
                    items.extend(
                        custom
                            .iter()
                            .filter(|(trigger, _, _)| trigger.to_lowercase().starts_with(&lower))
                            .cloned(),
                    );
                }
                items.extend(self.extensions.snippets(d, &pref));
                items.extend(snippet::suggestions(&d.ext, &pref));
                if items.is_empty() {
                    self.notice("No snippets for this language and prefix");
                    return;
                }
                self.suggest = super::Suggest {
                    details:false,
                    resolution:None,
                    items: items.into_iter().map(intelligence::snippet_item).collect(),
                    selected: 0,
                    is_snippet: true,
                    origin: Some((self.current(), b.revision, head)),
                };
            }
            Declaration | TypeDefinition | Implementations | References | ProviderSymbols
            | Rename | QuickFix | FormatSelection => self.provider_command(ctx,action),
            ParamHints => {
                self.queue_hints(ctx,0.);
                if !self.language.hints.is_active() || (!self.language.supports(&self.doc().ext)
                    && !self.language.auto.loading() && !self.extensions.running()) {
                    self.notice("Parameter hints need a language provider and a file up to 2 MiB.");
                }
            }
            Suggest | Definition | Hover | Format => {
                if action == Format && self.stylua_format(ctx) {
                    return;
                }
                self.sync_language(ctx, true);
                let d = self.doc();
                let (r, c) = d.b.row_col(d.b.primary().head);
                let path = d.path.clone();
                let lang_ok =
                    self.language.supports(&d.ext) && d.b.rope.len_bytes() <= 2 * 1024 * 1024;
                let (rev, tab, spaces) = (d.b.revision, d.b.tab_size, d.b.spaces);
                if action == Suggest {
                    self.complete(true);
                    self.language.requested = self.suggest.origin;
                }
                if !lang_ok && action == Suggest {
                    self.queue_manual_completion(ctx);
                }
                if action == Hover {
                    self.language.dismiss_hints();
                    self.language.mouse.clear();
                    self.language.hover = None;
                    self.language.verbosity = None;
                    if self.extension_hover(self.doc().b.primary().head,false,0) && !lang_ok {
                        return;
                    }
                }
                let ext_op = match action {
                    Suggest => Some("complete"),
                    Definition => Some("definition"),
                    Format => Some("format"),
                    _ => None,
                };
                if (action == Suggest || !lang_ok)
                    && let Some(op) = ext_op
                {
                    let head = self.doc().b.primary().head;
                    if self.extension_provider(op, head) && !lang_ok {
                        return;
                    }
                }
                if lang_ok && let (Some(p), Some(client)) = (path, &mut self.language.client) {
                    match action {
                        Definition => client.definition(&p, r, c),
                        Format => {
                            self.language.format_request = Some((p.clone(), rev));
                            client.format(&p, tab, spaces);
                        }
                        Hover => client.hover(&p, r, c),
                        _ => {
                            self.language.waiting = Some(Instant::now());
                            client.complete(&p, r, c, rev)
                        }
                    }
                } else if action == Definition {
                    self.local_definition(r);
                } else if matches!(action, Hover | Format) {
                    self.notice(
                        "This command needs a running language service and a saved file up to 2 MiB.",
                    );
                }
            }
            Undo|Redo if self.provider_history(action==Redo)=>{}
            _ => {
                self.multiple = None;
                let doc = self.doc_mut();
                let prefix = doc.comment();
                let b = &mut doc.b;
                match action {
                    Undo => b.undo(),
                    Redo => b.redo(),
                    Cut => ctx.copy_text(b.cut()),
                    Copy => ctx.copy_text(b.copy()),
                    Paste => ctx.send_viewport_cmd(ViewportCommand::RequestPaste),
                    SelectAll => b.select_all(),
                    NextMatch => b.select_next(),
                    PreviousMatch=>b.select_occurrence(true,false),
                    MoveNextMatch=>b.select_occurrence(false,true),
                    MovePreviousMatch=>b.select_occurrence(true,true),
                    AllMatches => b.select_all_occurrences(),
                    Above => doc.view.add_vertical(b,-1),
                    Below => doc.view.add_vertical(b,1),
                    CursorsLineEnds => b.cursors_to_line_ends(),
                    CursorsTop => b.cursors_to_edge(false),
                    CursorsBottom => b.cursors_to_edge(true),
                    Comment => b.toggle_comment(prefix),
                    Duplicate => b.duplicate_lines(true),
                    DeleteLine => b.delete_lines(),
                    _ => {}
                }
                doc.view.reveal = true;
                if matches!(action,NextMatch | PreviousMatch | MoveNextMatch | MovePreviousMatch | AllMatches | Above | Below | CursorsLineEnds | CursorsTop | CursorsBottom){
                    doc.view.reveal_cursors(b,matches!(action,NextMatch | PreviousMatch | MoveNextMatch | MovePreviousMatch | Above | Below));
                }
                doc.view.input_time = ctx.input(|i| i.time);
                doc.view.typed = 0;
            }
        }
        ctx.request_repaint();
    }
    fn local_definition(&mut self, row: usize) {
        let b = &self.doc().b;
        let p = b.primary().head;
        let mut prefix = syntax::prefix(&b.rope, p);
        prefix.extend(
            b.rope
                .chars_at(p)
                .take_while(|c| c.is_alphanumeric() || *c == '_'),
        );
        self.update_outline();
        if let Some(item) = self.outline.iter().find(|t| t.line != row && t.label == prefix) {
            let (r, c) = (item.line, item.column);
            self.remember();
            self.doc_mut().go(r, c);
        } else {
            self.notice("No local definition. Connect a language server in Settings for project navigation.")
        }
    }
    pub fn run_at(&mut self, cmd: String, cwd: Option<PathBuf>) {
        if !self.trusted {
            self.trust_dialog = true;
            return;
        }
        if cmd.trim().is_empty() {
            return;
        }
        self.task = cmd;
        self.select_terminal();
        self.task_root = cwd;
        self.terminal.run(
            self.task_root.as_deref().unwrap_or(&self.project.root),
            &self.task,
        );
        self.terminal.focus();
    }
    pub fn run_search(&mut self) {
        self.search_view.reset();
        let q = &self.search;
        self.project.search(&q.text, q.regex, q.case, q.word);
    }
    pub fn keyboard(&mut self, ctx: &Context) {
        if self.notebooks.modal(){return;}
        if self.workbench.open || self.recorder.is_some() || self.provider.modal() || self.debug.modal() || self.agents.modal() || self.themes.is_open()
            || self.palette.is_some()
            || self.menu.is_some()
            || self.trust_dialog
            || self.extensions.modal()
        {
            return;
        }
        if self.panel_shortcut(ctx){return;}
        let focused = ctx.memory(|m| m.focused().is_some());
        if !focused && self.multiple.is_none() {
            ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        }
        let term = self.terminal_visible() && self.terminal.has_focus(ctx);
        let (events, now) = ctx.input(|i| (i.events.clone(), i.time));
        if self.chord_until.is_some_and(|t| now > t) {
            self.chord_until = None;
            if self.status.as_ref().is_some_and(|(s,_)| s.starts_with("Waiting for second key")) {
                self.status = None;
            }
        }
        for e in events {
            let press = match e {
                Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } => Some((key, modifiers)),
                Event::Cut => Some((K::X, Modifiers::COMMAND)),
                Event::Copy => Some((K::C, Modifiers::COMMAND)),
                _ => None,
            };
            if let Some((key, m)) = press
                && self.prefs.keymap.len() > 0
            {
                let editor = !focused
                    && !term
                    && self.multiple.is_none()
                    && self.review.is_none()
                    && !self.welcome
                    && self.extensions.selected.is_none();
                let selected = !self.doc().b.primary().is_empty();
                match self.prefs.keymap.press(key, m, now, editor, term, selected) {
                    keymap::Outcome::Pass => {}
                    keymap::Outcome::Consumed => return,
                    keymap::Outcome::Pending(msg) => {
                        self.notice(msg);
                        return;
                    }
                    keymap::Outcome::Run(a) => {
                        self.action(ctx, a);
                        return;
                    }
                }
            }
            if !term && let Some((key,m))=press && self.testing_shortcut(ctx,now,key,m) {
                return;
            }
            if !term && !focused && let Some((Key::F7,m))=press && let Some(review)=&mut self.review {
                review.jump(if m.shift{-1}else{1});
                return;
            }
            if !term && let Some((key,m))=press && self.notebook_keyboard(ctx,key,m,focused){
                return;
            }
            if !term && let Some((key,m))=press && self.preview_key(ctx,key,m,focused){return;}
            if !term && let Some((key,m))=press && self.binary_keyboard(ctx,key,m,focused){return;}
            if let Event::Key {
                key,
                modifiers: m,
                pressed: true,
                ..
            } = e
            {
                if let Some(deadline) = self.chord_until.take()
                    && now <= deadline
                {
                    self.status = None;
                    if !m.command && !m.ctrl && !m.alt && !m.shift && key == K::V && self.markdown_available(self.current()) {
                        self.action(ctx,MarkdownBeside);
                    } else if !m.command && !m.ctrl && !m.alt && !m.shift && key == K::Z {
                        self.action(ctx,Zen);
                    }else if !m.command && !m.ctrl && !m.alt && !m.shift && key == K::M {
                        self.action(ctx, ChangeLanguage);
                    } else if m.command && !m.shift && m.alt && !term && !focused {
                        match key {
                            K::C=>self.action(ctx,ReviewAdd),
                            K::ArrowDown=>self.action(ctx,ReviewNextRange),
                            K::ArrowUp=>self.action(ctx,ReviewPreviousRange),
                            _=>self.notice("No matching review command for this key chord."),
                        }
                    } else if m.command && m.shift && !m.alt && key==K::L {
                        self.action(ctx,ToggleRecursive);
                    } else if m.command && !m.alt && !m.shift {
                        match key {
                            K::Minus => self.action(ctx, FoldAllExcept),
                            K::Equals => self.action(ctx, UnfoldAllExcept),
                            K::Comma => self.action(ctx, CreateManualFold),
                            K::Period => self.action(ctx, RemoveManualFold),
                            K::O => self.action(ctx, Folder),
                            K::D => self.action(ctx, MoveNextMatch),
                            K::S => self.action(ctx, Shortcuts),
                            K::T => self.action(ctx, ColorTheme),
                            K::I => self.action(ctx, Hover),
                            K::F => self.action(ctx, FormatSelection),
                            K::L => self.action(ctx, ToggleFold),
                            K::J => self.action(ctx, UnfoldAll),
                            K::OpenBracket => self.action(ctx, FoldRecursively),
                            K::CloseBracket => self.action(ctx, UnfoldRecursively),
                            K::Slash => self.action(ctx, FoldComments),
                            K::Num0 => self.action(ctx, FoldAll),
                            K::Num1 => self.action(ctx, FoldLevel1),
                            K::Num2 => self.action(ctx, FoldLevel2),
                            K::Num3 => self.action(ctx, FoldLevel3),
                            K::Num4 => self.action(ctx, FoldLevel4),
                            K::Num5 => self.action(ctx, FoldLevel5),
                            K::Num6 => self.action(ctx, FoldLevel6),
                            K::Num7 => self.action(ctx, FoldLevel7),
                            K::Num8 => self.action(ctx, FoldRegions),
                            K::Num9 => self.action(ctx, UnfoldRegions),
                            _ => self.notice("No command for that key combination."),
                        }
                    }
                    return;
                }
                if key == K::K && m.command && !m.alt && !m.shift && !term {
                    self.chord_until = Some(now + 2.0);
                    self.notice("Waiting for second key of chord…");
                    ctx.request_repaint_after(std::time::Duration::from_secs(2));
                    return;
                }
                if self.prefs.vim
                    && !focused
                    && self.vim.label() != "INSERT"
                    && key == K::R
                    && m.ctrl
                {
                    let ix = self.current();
                    if self.vim.handle(&mut self.docs[ix].b, &e) {
                        self.docs[ix].view.reveal = true;
                        continue;
                    }
                }
                if let Some(a) = shortcut(key, m)
                    && (!term
                        || matches!(
                            a,
                            Terminal | NewTerminal | TogglePanel | FullScreen
                                | DebugPause | DebugStop | DebugStepOver | DebugStepInto | DebugStepOut | DebugStart
                                | Palette
                                | Task
                                | Sidebar
                                | Zen
                                | Quick
                                | Save
                                | New
                                | Open
                                | Folder
                        ))
                {
                    let action=if a==FullScreen && self.debug.active(){DebugStepInto}else{a};
                    self.action(ctx,action);
                    return;
                }
                if term {
                    continue;
                }
                if !focused
                    && self.trusted
                    && !self.welcome
                    && self.doc().path.is_some()
                    && !self.extensions.bindings.is_empty()
                    && self.extensions.running()
                    && self.review.is_none()
                    && self.multiple.is_none()
                    && self.extensions.selected.is_none()
                {
                    let language = self.extensions.language(self.doc());
                    let selected = !self.doc().b.primary().is_empty();
                    if let Some(id) = self
                        .extensions
                        .bindings
                        .iter()
                        .find_map(|binding| binding.command(key, m, &language, selected))
                        .map(str::to_owned)
                    {
                        self.run_extension_command(ctx, &id);
                        return;
                    }
                }
                if key == K::Escape {
                    self.snippet = None;
                    self.language.pending = None;
                    if self.notifications || self.help {
                        self.notifications = false;
                        self.help = false;
                        return;
                    }
                    if self.review.take().is_some() {
                        return;
                    }
                    if self.git_view.take().is_some() {
                        return;
                    }
                    if self.suggest.origin.is_some() {
                        self.suggest = Default::default();
                        self.language.inline.clear();
                        return;
                    }
                    if self.inline_ghost(ctx).is_some(){
                        self.inline_command(ctx, Action::InlineHide);
                        return;
                    }
                    self.language.inline.clear();
                    let active = self.language.hover.is_some() || self.language.hints.is_active();
                    self.language.mouse.cancel_extension_hover();
                    self.language.dismiss_hints();
                    if active {
                        self.language.hover = None;
                        return;
                    }
                    if self.find.visible {
                        self.find.visible = false;
                        self.find.scope=None;
                        clear_focus(ctx);
                        return;
                    }
                    if focused {
                        clear_focus(ctx);
                        return;
                    }
                    if self.multiple.take().is_some() {
                        return;
                    }
                    if self.zen && !self.prefs.vim {
                        self.zen = false;
                        return;
                    }
                }
                if key == K::Tab && m.command {
                    if self.welcome {
                        self.activate(self.current());
                        clear_focus(ctx);
                        return;
                    }
                    let len = self.docs.len();
                    let delta = if m.shift { len - 1 } else { 1 };
                    if let Some(ix) = (1..=len)
                        .map(|k| (self.current() + k * delta) % len)
                        .find(|j| (self.docs[*j].listed || self.docs[*j].dirty()) &&
                            self.docs[*j].contains_group(self.focus_right))
                    {
                        self.activate(ix);
                    }
                    clear_focus(ctx);
                    return;
                }
                if key == K::F3 && self.find.visible {
                    self.find_next(m.shift);
                    return;
                }
                if self.extensions.selected.is_some()
                    || self.welcome
                    || focused
                    || self.active_notebook()
                    || self.active_binary() || self.active_preview()
                    || self.multiple.is_some()
                    || self.review.is_some()
                {
                    continue;
                }
                if self.inline_key(ctx,key,m){continue;}
                if let Some(action) = editing(key, m) {
                    self.action(ctx, action);
                    continue;
                }
                if self.suggest.items.is_empty() && matches!(key,K::ArrowUp|K::ArrowDown)
                    && m.is_none() && self.language.hover.is_some() &&
                    self.language.signature.as_ref().is_some_and(|s|s.items.len()>1) {
                    self.language.cycle_hints(if key==K::ArrowUp{-1}else{1});
                    continue;
                }
                if key == K::Tab && self.snippet.is_some() && self.suggest.items.is_empty() {
                    let n = self.current();
                    let d = &mut self.docs[n];
                    if let Some(session) = &mut self.snippet
                        && !session.advance(&mut d.b, m.shift)
                    {
                        self.snippet = None
                    }
                    d.view.reveal = true;
                    continue;
                }
                if !self.suggest.items.is_empty() {
                    let len = self.suggest.items.len();
                    match key {
                        K::PageDown => {
                            self.suggest.selected = (self.suggest.selected+11).min(len-1);
                            continue;
                        }
                        K::PageUp => {
                            self.suggest.selected = self.suggest.selected.saturating_sub(11);
                            continue;
                        }
                        K::Tab | K::Enter => {
                            self.accept_suggestion(ctx,m.shift && key==K::Enter);
                            continue;
                        }
                        K::ArrowDown => {
                            self.suggest.selected = (self.suggest.selected + 1) % len;
                            continue;
                        }
                        K::ArrowUp => {
                            self.suggest.selected = (self.suggest.selected + len - 1) % len;
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            if self.extensions.selected.is_some()
                || self.welcome
                || focused
                || self.active_notebook()
                || self.active_binary() || self.active_preview()
                || term
                || self.multiple.is_some()
                || self.review.is_some()
            {
                continue;
            }
            let ix = self.current();
            if self.prefs.vim
                && self.vim.label() != "INSERT"
                && matches!(&e,Event::Text(s) if s=="/")
            {
                self.action(ctx, Find);
                return;
            }
            let d = &mut self.docs[ix];
            let b = &mut d.b;
            let v = &mut d.view;
            let mut typed = 0;
            let before = b.revision;
            if self.prefs.vim && self.vim.handle(b, &e) {
                v.reveal = true;
                v.input_time = now;
                v.typed = 0;
                continue;
            }
            match e {
                Event::Copy => ctx.copy_text(b.copy()),
                Event::Cut => ctx.copy_text(b.cut()),
                Event::Paste(s) => b.paste(&s),
                Event::Text(s) => {
                    if !s.chars().any(char::is_control) {
                        b.type_text(&s);
                        typed = s.chars().count();
                    }
                }
                Event::Ime(ImeEvent::Commit(s)) => {
                    b.insert(&s);
                    v.ime.clear();
                }
                Event::Ime(ImeEvent::Preedit(s)) => v.ime = s,
                Event::Ime(ImeEvent::Disabled) => v.ime.clear(),
                Event::Key {
                    key,
                    modifiers: m,
                    pressed: true,
                    ..
                } => {
                    let shift = m.shift;
                    let ctrl = m.command;
                    let page = v.page.max(1) as isize;
                    match key {
                        K::Escape => {
                            let pos = b.primary().head;
                            b.set_cursor(pos, false);
                            b.single_cursor();
                        }
                        K::Backspace => b.backspace(ctrl),
                        K::Delete => b.delete(ctrl),
                        K::Enter => {
                            if ctrl {
                                if shift { b.home(false) } else { b.end(false) }
                            }
                            b.newline();
                        }
                        K::Tab => b.indent(shift),
                        K::Home if ctrl => b.set_cursor(0, shift),
                        K::End if ctrl => b.set_cursor(b.len(), shift),
                        K::Home => b.home(shift),
                        K::End => b.end(shift),
                        K::ArrowLeft => v.move_horizontal(b,false,shift,ctrl),
                        K::ArrowRight => v.move_horizontal(b,true,shift,ctrl),
                        K::ArrowUp | K::ArrowDown if m.alt => {
                            let down = key == K::ArrowDown;
                            if shift {
                                b.duplicate_lines(down)
                            } else {
                                b.move_lines(down)
                            }
                        }
                        K::ArrowUp => v.move_vertical(b,-1,shift),
                        K::ArrowDown => v.move_vertical(b,1,shift),
                        K::PageUp => v.move_vertical(b,-page,shift),
                        K::PageDown => v.move_vertical(b,page,shift),
                        _ => continue,
                    }
                }
                Event::PointerButton { pressed: true, .. } => {
                    self.snippet = None;
                    continue;
                }
                _ => continue,
            }
            v.reveal = true;
            v.input_time = now;
            v.typed = if b.revision != before { typed } else { 0 };
            self.suggest = Default::default();
            if typed>0 && self.snippet.is_none() {self.schedule_inline(ctx,false);}
            if typed>0 && self.snippet.is_none() && self.prefs.languages.rules(self.doc())
                .and_then(|p|p.quick_suggestions).unwrap_or(self.prefs.suggest) {
                self.complete(false);
                self.defer_completion(now, ctx);
            }
        }
    }
    fn complete(&mut self, manual: bool) {
        let d = self.doc();
        let b = &d.b;
        let head = b.primary().head;
        let prefix = syntax::prefix(&b.rope, head);
        if (!manual && prefix.chars().count() < 3) || b.cursors.len() != 1 {
            return;
        }
        let mut items = if prefix.is_empty() && self.language.supports(&d.ext) {
            Vec::new()
        } else {
            intelligence::local_items(d, head, &prefix)
        };
        items.extend(
            self.extensions
                .snippets(d, &prefix)
                .into_iter()
                .map(intelligence::snippet_item),
        );
        self.suggest = super::Suggest {
            details:false,
            resolution:None,
            items,
            selected: 0,
            is_snippet: false,
            origin: Some((self.current(), b.revision, head)),
        };
    }
    pub fn poll_language(&mut self) {
        let Some(client) = &mut self.language.client else {
            return;
        };
        for event in client.poll() {
            use lsp::Event as L;
            match event {
                L::Provider(path,id,result)=>self.provider_response(path,id,result),
                L::Formatted(p, s) => {
                    let valid = self.language.format_request.take()
                        == Some((p.clone(), self.doc().b.revision));
                    if valid && self.doc().path.as_ref() == Some(&p) {
                        let d = self.doc_mut();
                        let (r, c) = d.b.row_col(d.b.primary().head);
                        if d.b.rope != s.as_str() {
                            d.b.replace_range(0, d.b.len(), &s);
                            d.go(r, c);
                        }
                        self.notice("Formatted document");
                    }
                }
                L::Hover(ref p,r,c,ref text,level) if self.mouse_hover_with(p,r,c,text,level)=>{}
                L::Signature(path,ticket,help)=>{
                    if self.doc().path==Some(path) {
                        self.resolve_hints(crate::parameter_hints::Source::Native(ticket),help);
                    }
                }
                L::Hover(p,r,c,text,level)=>{
                    let d = self.doc();
                    let head = d.b.primary().head;
                    if d.path == Some(p) && d.b.row_col(head) == (r, c) {
                        let revision = d.b.revision;
                        self.language.dismiss_hints();
                        self.language.hover = Some((self.current(), revision, head, text));
                        self.language.verbosity=level;
                    }
                }
                L::Status(msg) => self.language.status = msg,
                L::Stopped(msg) => {
                    self.language.waiting = None;
                    self.language.client = None;
                    self.language.inline=Default::default();
                    self.language.status = msg.clone();
                    self.notice(msg);
                }
                L::Highlights(path,request,marks,linked)=>self.receive_highlights(&path,request,marks,linked,false),
                L::RefreshTokens=>self.language.semantic=None,
                L::RefreshAnnotations(hints)=>self.refresh_annotations(hints),
                L::InlineReady=>self.language.inline.native=true,
                L::Inline(path,request,items)=>self.receive_inline(&path,request,items),
                L::Annotations(path,request,data)=>self.receive_annotations(&path,request,data),
                L::Semantic(path,request,data)=>self.receive_tokens(&path,request,data,false),
                L::Diagnostics(p, diags) => {
                    self.language.diags.insert(p, diags);
                }
                L::Definition(p, r, c) => {
                    self.remember();
                    self.open(p.clone());
                    if self.doc().path == Some(p) {
                        self.doc_mut().go(r, c);
                    }
                }
                L::Resolved(path,ticket,detail)=>self.resolved_completion(path,ticket,detail),
                L::Completions(items) => {
                    self.language.waiting = None;
                    let b = &self.doc().b;
                    if !self.suggest.is_snippet
                        && !items.is_empty()
                        && self.language.requested == self.suggest.origin
                        && self.suggest.origin
                            == Some((self.current(), b.revision, b.primary().head))
                    {
                        self.merge_completions(items,false);
                    }
                }
            }
        }
    }
    pub fn sync_language(&mut self, ctx: &Context, force: bool) {
        self.retain_language_scope();
        let ix = self.current();
        let d = &self.docs[ix];
        if let (Some(client), Some(p)) = (&mut self.language.client, &d.path)
            && d.b.rope.len_bytes() <= 2 * 1024 * 1024
            && intelligence::matches(client, &self.language.ext, &d.ext)
            && self.language.synced.get(p) != Some(&d.b.revision)
        {
            if !force && ctx.input(|i| i.time) - d.view.input_time < 0.18 {
                ctx.request_repaint_after(Duration::from_millis(190));
                return;
            }
            let lang = d.service_language();
            client.sync(p, &lang, &d.b.text());
            self.language.synced.insert(p.clone(), d.b.revision);
        }
        if !force { self.query_tokens(ctx); self.query_highlights(ctx); self.query_annotations(ctx); }
    }
}
