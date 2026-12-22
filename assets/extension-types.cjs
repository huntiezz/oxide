// Runtime value objects for the native extension host. Constant names and
// values follow microsoft/vscode 1.151.1, src/vscode-dts/vscode.d.ts.
// Copyright (c) Microsoft Corporation. MIT license, see ../LICENSE.txt.
'use strict';
const path = require('node:path');
const { pathToFileURL, fileURLToPath } = require('node:url');
class Uri {
    constructor({ scheme = '', authority = '', path = '', query = '', fragment = '' }) {
        Object.assign(this, { scheme, authority, path, query, fragment });
    }
    static file(file) {
        return Uri.parse(pathToFileURL(file).href);
    }
    static from(fields) {
        return new Uri(fields);
    }
    static parse(value, strict = false) {
        const m = /^([\w+.-]+):(?:\/\/([^/?#]*))?([^?#]*)(?:\?([^#]*))?(?:#(.*))?$/.exec(value);
        if (!m) {
            if (strict) throw new Error('Invalid URI: ' + value);
            return Uri.file(value);
        }
        const decode = s => {
            try {
                return decodeURIComponent(s || '');
            } catch {
                return s || '';
            }
        };
        return new Uri({
            scheme: m[1],
            authority: decode(m[2]),
            path: decode(m[3]),
            query: decode(m[4]),
            fragment: decode(m[5])
        });
    }
    static joinPath(base, ...segments) {
        return base.with({ path: path.posix.join(base.path, ...segments) });
    }
    get fsPath() {
        if (this.scheme === 'file') return fileURLToPath(this.with({ query: '', fragment: '' }).toString());
        return this.path;
    }
    with(changes = {}) {
        const copy = new Uri(this);
        for (const [k, v] of Object.entries(changes)) if (v !== undefined) copy[k] = v ?? '';
        return copy;
    }
    toString(raw = false) {
        const encode = v => (raw ? v : encodeURIComponent(v));
        const authority = this.authority || this.scheme === 'file' ? '//' + this.authority : '';
        const file = this.path
            .split('/')
            .map(encode)
            .join('/')
            .replace(/^\/([A-Za-z])%3A/, '/$1:');
        return (
            this.scheme +
            ':' +
            authority +
            file +
            (this.query ? '?' + encode(this.query) : '') +
            (this.fragment ? '#' + encode(this.fragment) : '')
        );
    }
    toJSON() {
        return { ...this };
    }
}
class Position {
    constructor(line, character) {
        if (!Number.isInteger(line) || line < 0 || !Number.isInteger(character) || character < 0)
            throw new RangeError('Expected a non-negative line and character');
        Object.assign(this, { line, character });
    }
    compareTo(p) {
        return this.line - p.line || this.character - p.character;
    }
    isBefore(p) {
        return this.compareTo(p) < 0;
    }
    isBeforeOrEqual(p) {
        return this.compareTo(p) <= 0;
    }
    isAfter(p) {
        return this.compareTo(p) > 0;
    }
    isAfterOrEqual(p) {
        return this.compareTo(p) >= 0;
    }
    isEqual(p) {
        return this.compareTo(p) === 0;
    }
    translate(delta = 0, columns = 0) {
        if (typeof delta === 'object') return this.translate(delta.lineDelta, delta.characterDelta);
        return new Position(this.line + delta, this.character + columns);
    }
    with(line = this.line, character = this.character) {
        if (typeof line === 'object') return this.with(line.line, line.character);
        return new Position(line, character);
    }
}
class Range {
    constructor(a, b, c, d) {
        const start = typeof a === 'number' ? new Position(a, b) : a;
        const end = typeof a === 'number' ? new Position(c, d) : b;
        [this.start, this.end] = start.isAfter(end) ? [end, start] : [start, end];
    }
    get isEmpty() {
        return this.start.isEqual(this.end);
    }
    get isSingleLine() {
        return this.start.line === this.end.line;
    }
    contains(other) {
        return this.start.isBeforeOrEqual(other.start || other) && this.end.isAfterOrEqual(other.end || other);
    }
    isEqual(other) {
        return this.start.isEqual(other.start) && this.end.isEqual(other.end);
    }
    intersection(other) {
        const first = this.start.isBefore(other.start) ? other.start : this.start;
        const last = this.end.isBefore(other.end) ? this.end : other.end;
        return first.isBeforeOrEqual(last) ? new Range(first, last) : undefined;
    }
    union(other) {
        return new Range(
            this.start.isBefore(other.start) ? this.start : other.start,
            this.end.isAfter(other.end) ? this.end : other.end
        );
    }
    with(start = this.start, end = this.end) {
        if ('start' in start || 'end' in start) return this.with(start.start, start.end);
        return new Range(start, end);
    }
}
class Selection extends Range {
    constructor(...args) {
        super(...args);
        this.anchor = args.length === 4 ? new Position(args[0], args[1]) : args[0];
        this.active = args.length === 4 ? new Position(args[2], args[3]) : args[1];
    }
    get isReversed() {
        return this.anchor.isAfter(this.active);
    }
}
class TextEdit {
    constructor(range, newText) {
        Object.assign(this, { range, newText });
    }
    static insert(at, text) {
        return new TextEdit(new Range(at, at), text);
    }
    static replace(range, text) {
        return new TextEdit(range, text);
    }
    static delete(range) {
        return new TextEdit(range, '');
    }
    static setEndOfLine(eol) {
        const edit = new TextEdit(new Range(0, 0, 0, 0), '');
        edit.newEol = eol;
        return edit;
    }
}
class MarkdownString {
    constructor(value = '', supportThemeIcons = false) {
        Object.assign(this, { value, supportThemeIcons });
    }
    appendText(text) {
        this.value += text.replace(/[\\*_{}[\]()#+.!-]/g, '\\$&');
        return this;
    }
    appendMarkdown(text) {
        this.value += text;
        return this;
    }
    appendCodeblock(code, language = '') {
        this.value += '\n' + '\x60'.repeat(3) + language + '\n' + code + '\n' + '\x60'.repeat(3) + '\n';
        return this;
    }
}
class SnippetString {
    constructor(value = '') {
        this.value = value;
        this._next = 1;
    }
    _escape(text) {
        return text.replace(/[\\$}]/g, '\\$&');
    }
    _render(v) {
        if (typeof v === 'string') return this._escape(v);
        const inner = new SnippetString();
        inner._next = this._next;
        v(inner);
        this._next = inner._next;
        return inner.value;
    }
    appendText(text) {
        this.value += this._escape(text);
        return this;
    }
    appendTabstop(n = this._next++) {
        this.value += '$' + n;
        return this;
    }
    appendPlaceholder(v, n = this._next++) {
        this.value += '$' + '{' + n + ':' + this._render(v) + '}';
        return this;
    }
    appendChoice(values, n = this._next++) {
        this.value += '$' + '{' + n + '|' + values.map(v => v.replace(/[,|\\]/g, '\\$&')).join(',') + '|}';
        return this;
    }
    appendVariable(name, fallback) {
        this.value += '$' + '{' + name + (fallback == null ? '' : ':' + this._render(fallback)) + '}';
        return this;
    }
}
class Location {
    constructor(uri, range) {
        this.uri = uri;
        this.range = range.start ? range : new Range(range, range);
    }
}
class Hover {
    constructor(contents, range) {
        this.contents = [].concat(contents);
        this.range = range;
    }
}
class VerboseHover extends Hover {
    constructor(contents, range, canIncreaseVerbosity, canDecreaseVerbosity) {
        super(contents, range);
        Object.assign(this, { canIncreaseVerbosity, canDecreaseVerbosity });
    }
}
class CompletionItem {
    constructor(label, kind) {
        Object.assign(this, { label, kind });
    }
}
class CompletionList {
    constructor(items = [], isIncomplete = false) {
        Object.assign(this, { items, isIncomplete });
    }
}
class Diagnostic {
    constructor(range, message, severity = 0) {
        Object.assign(this, { range, message, severity });
    }
}
class DiagnosticRelatedInformation {
    constructor(location, message) {
        Object.assign(this, { location, message });
    }
}
class SignatureHelp {
    constructor() {
        this.signatures = [];
        this.activeSignature = 0;
        this.activeParameter = 0;
    }
}
class SignatureInformation {
    constructor(label, documentation) {
        Object.assign(this, { label, documentation, parameters: [] });
    }
}
class ParameterInformation {
    constructor(label, documentation) {
        Object.assign(this, { label, documentation });
    }
}

// vscode-languageclient subclasses these value types even when its server
// implements only completion or hover. They carry data, not UI registrations.
class CancellationError extends Error {
    constructor() {
        super('Canceled');
        this.name = 'Canceled';
    }
}
class SymbolInformation {
    constructor(name, kind, containerName, location) {
        if (typeof containerName !== 'string') {
            const range = containerName;
            containerName = arguments[4] ?? '';
            location = new Location(location, range);
        }
        Object.assign(this, { name, kind, containerName, location });
    }
}
class CallHierarchyItem {
    constructor(kind, name, detail, uri, range, selectionRange) {
        Object.assign(this, { kind, name, detail, uri, range, selectionRange });
    }
}
class TypeHierarchyItem extends CallHierarchyItem {}
class DocumentLink {
    constructor(range, target) {
        Object.assign(this, { range, target });
    }
}
class CodeLens {
    constructor(range, command) {
        Object.assign(this, { range, command });
    }
    get isResolved() {
        return !!this.command;
    }
}
class InlayHint {
    constructor(position, label, kind) {
        Object.assign(this, { position, label, kind });
    }
}
class CodeAction {
    constructor(title, kind) {
        Object.assign(this, { title, kind });
    }
}
class CodeActionKind {
    constructor(value) {
        this.value = value;
    }
    append(part) {
        return new CodeActionKind(this.value ? this.value + '.' + part : part);
    }
    contains(other) {
        return !this.value || this.value === other.value || other.value.startsWith(this.value + '.');
    }
    intersects(other) {
        return this.contains(other) || other.contains(this);
    }
}
for (const kind of [
    '',
    'quickfix',
    'refactor',
    'refactor.extract',
    'refactor.inline',
    'refactor.move',
    'refactor.rewrite',
    'source',
    'source.organizeImports',
    'source.fixAll',
    'notebook'
]) {
    const key = kind
        .split('.')
        .map(k => k.charAt(0).toUpperCase() + k.slice(1))
        .join('');
    CodeActionKind[key === 'Quickfix' ? 'QuickFix' : key || 'Empty'] = new CodeActionKind(kind);
}
class TabInputText {
    constructor(uri) {
        this.uri = uri;
    }
}
// VS Code uses this property-free marker exclusively for instanceof checks.
class TabInputTerminal {}
class TabInputTextDiff {
    constructor(original, modified) {
        Object.assign(this, { original, modified });
    }
}
class TabInputCustom {
    constructor(uri, viewType) {
        Object.assign(this, { uri, viewType });
    }
}
class RelativePattern {
    constructor(base, pattern) {
        this.baseUri = typeof base === 'string' ? Uri.file(base) : base.uri || base;
        this.base = this.baseUri.fsPath;
        this.pattern = pattern;
    }
}
class ThemeColor {
    constructor(id) {
        this.id = id;
    }
}
class ThemeIcon {
    constructor(id, color) {
        Object.assign(this, { id, color });
    }
    static File = new ThemeIcon('file');
    static Folder = new ThemeIcon('folder');
}

// Preserve numeric reverse lookups. Keep the table in sync with the
// declaration inventory when rebasing the editor.
const enums = {
    TextEditorSelectionChangeKind: { Keyboard: 1, Mouse: 2, Command: 3 },
    TextEditorCursorStyle: { Line: 1, Block: 2, Underline: 3, LineThin: 4, BlockOutline: 5, UnderlineThin: 6 },
    TextEditorLineNumbersStyle: { Off: 0, On: 1, Relative: 2, Interval: 3 },
    TextEditorRevealType: { Default: 0, InCenter: 1, InCenterIfOutsideViewport: 2, AtTop: 3 },
    OverviewRulerLane: { Left: 1, Center: 2, Right: 4, Full: 7 },
    DecorationRangeBehavior: { OpenOpen: 0, ClosedClosed: 1, OpenClosed: 2, ClosedOpen: 3 },
    EndOfLine: { LF: 1, CRLF: 2 },
    QuickPickItemKind: { Separator: -1, Default: 0 },
    InputBoxValidationSeverity: { Info: 1, Warning: 2, Error: 3 },
    SourceControlInputBoxValidationType: { Error: 0, Warning: 1, Information: 2 },
    CodeActionTriggerKind: { Invoke: 1, Automatic: 2 },
    DocumentHighlightKind: { Text: 0, Read: 1, Write: 2 },
    HoverVerbosityAction: { Increase: 0, Decrease: 1 },
    SymbolKind: {
        File: 0,
        Module: 1,
        Namespace: 2,
        Package: 3,
        Class: 4,
        Method: 5,
        Property: 6,
        Field: 7,
        Constructor: 8,
        Enum: 9,
        Interface: 10,
        Function: 11,
        Variable: 12,
        Constant: 13,
        String: 14,
        Number: 15,
        Boolean: 16,
        Array: 17,
        Object: 18,
        Key: 19,
        Null: 20,
        EnumMember: 21,
        Struct: 22,
        Event: 23,
        Operator: 24,
        TypeParameter: 25
    },
    SymbolTag: { Deprecated: 1 },
    SignatureHelpTriggerKind: { Invoke: 1, TriggerCharacter: 2, ContentChange: 3 },
    CompletionItemKind: {
        Text: 0,
        Method: 1,
        Function: 2,
        Constructor: 3,
        Field: 4,
        Variable: 5,
        Class: 6,
        Interface: 7,
        Module: 8,
        Property: 9,
        Unit: 10,
        Value: 11,
        Enum: 12,
        Keyword: 13,
        Snippet: 14,
        Color: 15,
        File: 16,
        Reference: 17,
        Folder: 18,
        EnumMember: 19,
        Constant: 20,
        Struct: 21,
        Event: 22,
        Operator: 23,
        TypeParameter: 24,
        User: 25,
        Issue: 26
    },
    CompletionItemTag: { Deprecated: 1 },
    CompletionTriggerKind: { Invoke: 0, TriggerCharacter: 1, TriggerForIncompleteCompletions: 2 },
    InlineCompletionTriggerKind: { Invoke: 0, Automatic: 1 },
    PartialAcceptTriggerKind: { Unknown: 0, Word: 1, Line: 2, Suggest: 3 },
    InlineCompletionEndOfLifeReasonKind: { Accepted: 0, Rejected: 1, Ignored: 2 },
    InlineCompletionsDisposeReasonKind: { Other: 0, Empty: 1, TokenCancellation: 2, LostRace: 3, NotTaken: 4 },
    InlayHintKind: { Type: 1, Parameter: 2 },
    FoldingRangeKind: { Comment: 1, Imports: 2, Region: 3 },
    DocumentPasteTriggerKind: { Automatic: 0, PasteAs: 1 },
    IndentAction: { None: 0, Indent: 1, IndentOutdent: 2, Outdent: 3 },
    SyntaxTokenType: { Other: 0, Comment: 1, String: 2, RegEx: 3 },
    ConfigurationTarget: { Global: 1, Workspace: 2, WorkspaceFolder: 3 },
    DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
    DiagnosticTag: { Unnecessary: 1, Deprecated: 2 },
    LanguageStatusSeverity: { Information: 0, Warning: 1, Error: 2 },
    ViewColumn: {
        Active: -1,
        Beside: -2,
        One: 1,
        Two: 2,
        Three: 3,
        Four: 4,
        Five: 5,
        Six: 6,
        Seven: 7,
        Eight: 8,
        Nine: 9
    },
    StatusBarAlignment: { Left: 1, Right: 2 },
    TerminalLocation: { Panel: 1, Editor: 2 },
    TerminalShellExecutionCommandLineConfidence: { Low: 0, Medium: 1, High: 2 },
    ExtensionKind: { UI: 1, Workspace: 2 },
    ExtensionMode: { Production: 1, Development: 2, Test: 3 },
    ColorThemeKind: { Light: 1, Dark: 2, HighContrast: 3, HighContrastLight: 4 },
    TaskRevealKind: { Always: 1, Silent: 2, Never: 3 },
    TaskPanelKind: { Shared: 1, Dedicated: 2, New: 3 },
    ShellQuoting: { Escape: 1, Strong: 2, Weak: 3 },
    TaskScope: { Global: 1, Workspace: 2 },
    FileType: { Unknown: 0, File: 1, Directory: 2, SymbolicLink: 64 },
    FilePermission: { Readonly: 1 },
    FileChangeType: { Changed: 1, Created: 2, Deleted: 3 },
    UIKind: { Desktop: 1, Web: 2 },
    LogLevel: { Off: 0, Trace: 1, Debug: 2, Info: 3, Warning: 4, Error: 5 },
    TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
    TreeItemCheckboxState: { Unchecked: 0, Checked: 1 },
    TerminalExitReason: { Unknown: 0, Shutdown: 1, Process: 2, User: 3, Extension: 4 },
    EnvironmentVariableMutatorType: { Replace: 1, Append: 2, Prepend: 3 },
    ProgressLocation: { SourceControl: 1, Window: 10, Notification: 15 },
    QuickInputButtonLocation: { Title: 1, Inline: 2, Input: 3 },
    TextDocumentChangeReason: { Undo: 1, Redo: 2 },
    TextDocumentSaveReason: { Manual: 1, AfterDelay: 2, FocusOut: 3 },
    TimelineTriggerKind: { Invoke: 1, Automatic: 2 },
    EditSessionIdentityMatch: { Complete: 100, Partial: 50, None: 0 },
    NotebookEditorRevealType: { Default: 0, InCenter: 1, InCenterIfOutsideViewport: 2, AtTop: 3 },
    NotebookCellKind: { Markup: 1, Code: 2 },
    NotebookControllerAffinity: { Default: 1, Preferred: 2 },
    NotebookCellStatusBarAlignment: { Left: 1, Right: 2 },
    DebugConsoleMode: { Separate: 0, MergeWithParent: 1 },
    DebugConfigurationProviderTriggerKind: { Initial: 1, Dynamic: 2 },
    CommentThreadCollapsibleState: { Collapsed: 0, Expanded: 1 },
    CommentMode: { Editing: 0, Preview: 1 },
    CommentThreadState: { Unresolved: 0, Resolved: 1 },
    CommentThreadApplicability: { Current: 0, Outdated: 1 },
    CommentState: { Published: 0, Draft: 1 },
    CommentThreadFocus: { Reply: 1, Comment: 2 },
    TestRunProfileKind: { Run: 1, Debug: 2, Coverage: 3 },
    ChatResultFeedbackKind: { Unhelpful: 0, Helpful: 1 },
    LanguageModelChatMessageRole: { User: 1, Assistant: 2 },
    LanguageModelChatToolMode: { Auto: 1, Required: 2 }
};
for (const values of Object.values(enums)) {
    for (const [name, value] of Object.entries(values)) if (typeof value === 'number') values[value] = name;
    Object.freeze(values);
}

class SnippetTextEdit {
    constructor(range, snippet) {
        Object.assign(this, { range, snippet });
    }
    static replace(range, snippet) {
        return new SnippetTextEdit(range, snippet);
    }
    static insert(position, snippet) {
        return new SnippetTextEdit(new Range(position, position), snippet);
    }
}

// Preserve operation order for create/rename/delete followed by text changes.
// VS Code's public entries() only enumerates text edits grouped by URI.
class WorkspaceEdit {
    constructor() {
        this._entries = [];
    }
    get size() {
        return this.entries().length;
    }
    has(uri) {
        return this._entries.some(e => e.kind === 'text' && e.uri.toString() === uri.toString());
    }
    get(uri) {
        return this._entries
            .filter(e => e.kind === 'text' && e.uri.toString() === uri.toString())
            .map(e => e.edit);
    }
    set(uri, edits) {
        if (edits == null) {
            this._entries = this._entries.filter(e => !e.edit || e.uri.toString() !== uri.toString());
            return;
        }
        for (const raw of edits) {
            if (!raw) continue;
            const [edit, metadata] = Array.isArray(raw) ? raw : [raw, undefined];
            const kind =
                edit instanceof NotebookEdit ? 'notebook' : edit instanceof SnippetTextEdit ? 'snippet' : 'text';
            this._entries.push({ kind, uri, edit, metadata });
        }
    }
    insert(uri, pos, text, metadata) {
        this.set(uri, [[TextEdit.insert(pos, text), metadata]]);
    }
    replace(uri, range, text, metadata) {
        this.set(uri, [[TextEdit.replace(range, text), metadata]]);
    }
    delete(uri, range, metadata) {
        this.set(uri, [[TextEdit.delete(range), metadata]]);
    }
    createFile(uri, options, metadata) {
        this._entries.push({ kind: 'create', uri, options, metadata });
    }
    renameFile(oldUri, newUri, options, metadata) {
        this._entries.push({ kind: 'rename', uri: oldUri, newUri, options, metadata });
    }
    deleteFile(uri, options, metadata) {
        this._entries.push({ kind: 'delete', uri, options, metadata });
    }
    entries() {
        const grouped = new Map();
        for (const e of this._entries) {
            if (e.kind !== 'text') continue;
            const key = e.uri.toString();
            if (!grouped.has(key)) grouped.set(key, [e.uri, []]);
            grouped.get(key)[1].push(e.edit);
        }
        return [...grouped.values()];
    }
    toJSON() {
        return this.entries();
    }
}

class FileSystemError extends Error {
    constructor(messageOrUri, code = 'Unknown') {
        super(messageOrUri == null ? code : String(messageOrUri));
        this.name = 'FileSystemError';
        this.code = code;
    }
    static FileNotFound(v) {
        return new FileSystemError(v, 'FileNotFound');
    }
    static FileExists(v) {
        return new FileSystemError(v, 'FileExists');
    }
    static FileNotADirectory(v) {
        return new FileSystemError(v, 'FileNotADirectory');
    }
    static FileIsADirectory(v) {
        return new FileSystemError(v, 'FileIsADirectory');
    }
    static NoPermissions(v) {
        return new FileSystemError(v, 'NoPermissions');
    }
    static Unavailable(v) {
        return new FileSystemError(v, 'Unavailable');
    }
}
class DataTransferItem {
    constructor(value) {
        this.value = value;
    }
    async asString() {
        return typeof this.value === 'string' ? this.value : JSON.stringify(this.value);
    }
    asFile() {
        return this.value?.uri && typeof this.value.data === 'function' ? this.value : undefined;
    }
}
class DataTransfer {
    constructor() {
        this._values = new Map();
    }
    get(mimeType) {
        return this._values.get(mimeType.toLowerCase());
    }
    set(mimeType, value) {
        this._values.set(mimeType.toLowerCase(), value);
    }
    forEach(fn, self) {
        for (const [mime, item] of this) fn.call(self, item, mime, this);
    }
    [Symbol.iterator]() {
        return this._values.entries();
    }
}
class DocumentDropOrPasteEditKind {
    constructor(value) {
        this.value = value;
    }
    append(...parts) {
        return new DocumentDropOrPasteEditKind([this.value, ...parts].filter(Boolean).join('.'));
    }
    intersects(other) {
        return this.contains(other) || other.contains(this);
    }
    contains(other) {
        return this.value === '' || this.value === other.value || other.value.startsWith(this.value + '.');
    }
    static Empty = new DocumentDropOrPasteEditKind('');
    static Text = new DocumentDropOrPasteEditKind('text');
    static TextUpdateImports = new DocumentDropOrPasteEditKind('text.updateImports');
}
class DocumentDropEdit {
    constructor(insertText) {
        this.insertText = insertText;
    }
}
class DocumentPasteEdit {
    constructor(insertText, title, kind) {
        Object.assign(this, { insertText, title, kind });
    }
}
class EvaluatableExpression {
    constructor(range, expression) {
        Object.assign(this, { range, expression });
    }
}
class InlineValueText {
    constructor(range, text) {
        Object.assign(this, { range, text });
    }
}
class InlineValueVariableLookup {
    constructor(range, variableName, caseSensitiveLookup = true) {
        Object.assign(this, { range, variableName, caseSensitiveLookup });
    }
}
class InlineValueEvaluatableExpression extends EvaluatableExpression {}
class DocumentHighlight {
    constructor(range, kind = enums.DocumentHighlightKind.Text) {
        Object.assign(this, { range, kind });
    }
}
class MultiDocumentHighlight {
    constructor(uri, highlights) {
        Object.assign(this, { uri, highlights });
    }
}
class DocumentSymbol {
    constructor(name, detail, kind, range, selectionRange) {
        if (!name?.trim()) throw new TypeError('Expected a non-empty symbol name');
        if (!range.contains(selectionRange)) throw new RangeError('The symbol must contain its selection');
        Object.assign(this, { name, detail, kind, range, selectionRange, children: [] });
    }
}
class InlineCompletionList {
    constructor(items) {
        this.items = items;
    }
}
class InlineCompletionItem {
    constructor(insertText, range, command) {
        Object.assign(this, { insertText, range, command });
    }
}
class Color {
    constructor(red, green, blue, alpha) {
        for (const v of [red, green, blue, alpha])
            if (!Number.isFinite(v) || v < 0 || v > 1) throw new RangeError('Color components must be in [0, 1]');
        Object.assign(this, { red, green, blue, alpha });
    }
}
class ColorInformation {
    constructor(range, color) {
        Object.assign(this, { range, color });
    }
}
class ColorPresentation {
    constructor(label) {
        this.label = label;
    }
}
class InlayHintLabelPart {
    constructor(value) {
        this.value = value;
    }
}
class FoldingRange {
    constructor(start, end, kind) {
        Object.assign(this, { start, end, kind });
    }
}
class SelectionRange {
    constructor(range, parent) {
        if (parent && !parent.range.contains(range)) throw new RangeError('Parent selection must contain child');
        Object.assign(this, { range, parent });
    }
}
class CallHierarchyIncomingCall {
    constructor(from, fromRanges) {
        Object.assign(this, { from, fromRanges });
    }
}
class CallHierarchyOutgoingCall {
    constructor(to, fromRanges) {
        Object.assign(this, { to, fromRanges });
    }
}
class LinkedEditingRanges {
    constructor(ranges, wordPattern) {
        Object.assign(this, { ranges, wordPattern });
    }
}
class SemanticTokensLegend {
    constructor(tokenTypes, tokenModifiers = []) {
        Object.assign(this, { tokenTypes, tokenModifiers });
    }
}
class SemanticTokens {
    constructor(data, resultId) {
        Object.assign(this, { data, resultId });
    }
}
class SemanticTokensEdits {
    constructor(edits, resultId) {
        Object.assign(this, { edits, resultId });
    }
}
class SemanticTokensEdit {
    constructor(start, deleteCount, data) {
        Object.assign(this, { start, deleteCount, data });
    }
}
class SemanticTokensBuilder {
    constructor(legend) {
        this._legend = legend;
        this._tokens = [];
    }
    push(line, character, length, type, modifiers = 0) {
        if (typeof line !== 'number') {
            if (!this._legend || !line.isSingleLine)
                throw new Error('Named tokens need a legend and a single line');
            const i = this._legend.tokenTypes.indexOf(character);
            if (i < 0) throw new Error('Unknown token type: ' + character);
            const mask = (length || []).reduce((bits, name) => {
                const index = this._legend.tokenModifiers.indexOf(name);
                if (index < 0 || index > 31) throw new Error('Invalid token modifier: ' + name);
                return (bits | (1 << index)) >>> 0;
            }, 0);
            return this.push(
                line.start.line,
                line.start.character,
                line.end.character - line.start.character,
                i,
                mask
            );
        }
        const tuple = [line, character, length, type, modifiers];
        if (tuple.some(v => !Number.isInteger(v) || v < 0 || v > 0xffffffff))
            throw new RangeError('Semantic token values must be unsigned integers');
        this._tokens.push(tuple);
    }
    build(resultId) {
        const output = new Uint32Array(5 * this._tokens.length);
        this._tokens.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
        let lastLine = 0,
            lastColumn = 0,
            at = 0;
        for (const [line, column, length, type, flags] of this._tokens) {
            output[at++] = line - lastLine;
            output[at++] = line === lastLine ? column - lastColumn : column;
            output[at++] = length;
            output[at++] = type;
            output[at++] = flags;
            lastLine = line;
            lastColumn = column;
        }
        return new SemanticTokens(output, resultId);
    }
}

class FileDecoration {
    constructor(badge, tooltip, color) {
        Object.assign(this, { badge, tooltip, color });
    }
}
class QuickInputButtons {
    static Back = Object.freeze({ iconPath: new ThemeIcon('arrow-left'), tooltip: 'Back' });
}
class TreeItem {
    constructor(label, collapsibleState = enums.TreeItemCollapsibleState.None) {
        this.collapsibleState = collapsibleState;
        if (label instanceof Uri) this.resourceUri = label;
        else this.label = label;
    }
}
class TimelineItem {
    constructor(label, timestamp) {
        this.timestamp = timestamp;
        if (label instanceof Uri) this.resourceUri = label;
        else this.label = label;
    }
}
class TerminalLink {
    constructor(startIndex, length, tooltip) {
        Object.assign(this, { startIndex, length, tooltip });
    }
}
class TerminalProfile {
    constructor(options) {
        this.options = options;
    }
}
class TabInputWebview {
    constructor(viewType) {
        this.viewType = viewType;
    }
}
class TabInputNotebook {
    constructor(uri, notebookType) {
        Object.assign(this, { uri, notebookType });
    }
}
class TabInputNotebookDiff {
    constructor(original, modified, notebookType) {
        Object.assign(this, { original, modified, notebookType });
    }
}
class TelemetryTrustedValue {
    constructor(value) {
        this.value = value;
    }
}

// Notebook interchange values are also usable by serializer extensions
// without opening a native notebook UI.
class NotebookRange {
    constructor(start, end) {
        if (![start, end].every(v => Number.isInteger(v) && v >= 0)) throw new RangeError('Invalid cell index');
        this.start = Math.min(start, end);
        this.end = Math.max(start, end);
    }
    get isEmpty() {
        return this.start === this.end;
    }
    with({ start = this.start, end = this.end }) {
        return new NotebookRange(start, end);
    }
}
class NotebookEdit {
    constructor(range, newCells) {
        Object.assign(this, { range, newCells });
    }
    static replaceCells(range, cells) {
        return new NotebookEdit(range, cells);
    }
    static insertCells(index, cells) {
        return new NotebookEdit(new NotebookRange(index, index), cells);
    }
    static deleteCells(range) {
        return new NotebookEdit(range, []);
    }
    static updateCellMetadata(index, newCellMetadata) {
        return Object.assign(new NotebookEdit(new NotebookRange(index, index), []), { newCellMetadata });
    }
    static updateNotebookMetadata(newNotebookMetadata) {
        return Object.assign(new NotebookEdit(new NotebookRange(0, 0), []), { newNotebookMetadata });
    }
}
class NotebookCellOutputItem {
    constructor(data, mime) {
        if (!(data instanceof Uint8Array)) throw new TypeError('Expected encoded output');
        Object.assign(this, { data, mime });
    }
    static text(value, mime = 'text/plain') {
        return new this(new TextEncoder().encode(String(value)), mime);
    }
    static json(value, mime = 'text/x-json') {
        return this.text(JSON.stringify(value, null, '\t'), mime);
    }
    static stdout(value) {
        return this.text(value, 'application/vnd.code.notebook.stdout');
    }
    static stderr(value) {
        return this.text(value, 'application/vnd.code.notebook.stderr');
    }
    static error(error) {
        const { name, message, stack } = error;
        return this.json({ name, message, stack }, 'application/vnd.code.notebook.error');
    }
}
class NotebookCellOutput {
    constructor(items, metadata) {
        const seen = new Set();
        this.items = items.filter(item => {
            if (/^application\/vnd\.code\.notebook\.std(out|err)$/.test(item.mime)) return true;
            if (seen.has(item.mime)) return false;
            seen.add(item.mime);
            return true;
        });
        this.metadata = metadata;
    }
}
class NotebookCellData {
    constructor(kind, value, languageId) {
        Object.assign(this, { kind, value, languageId, outputs: [] });
    }
}
class NotebookData {
    constructor(cells) {
        this.cells = cells;
    }
}
class NotebookCellStatusBarItem {
    constructor(text, alignment) {
        Object.assign(this, { text, alignment });
    }
}

class TestTag {
    constructor(id) {
        this.id = id;
    }
}
class TestRunRequest {
    constructor(include, exclude, profile, continuous, preserveFocus = false) {
        Object.assign(this, { include, exclude, profile, continuous, preserveFocus });
    }
}
class TestMessageStackFrame {
    constructor(label, uri, position) {
        Object.assign(this, { label, uri, position });
    }
}
class TestMessage {
    constructor(message) {
        this.message = message;
    }
    static diff(message, expected, actual) {
        return Object.assign(new TestMessage(message), { expectedOutput: expected, actualOutput: actual });
    }
}
class TestCoverageCount {
    constructor(covered, total) {
        Object.assign(this, { covered, total });
    }
}
class BranchCoverage {
    constructor(executed, location, label) {
        Object.assign(this, { executed, location, label });
    }
}
class StatementCoverage {
    constructor(executed, location, branches = []) {
        Object.assign(this, { executed, location, branches });
    }
}
class DeclarationCoverage {
    constructor(name, executed, location) {
        Object.assign(this, { name, executed, location });
    }
}
class FileCoverage {
    constructor(uri, statementCoverage, branchCoverage, declarationCoverage, includesTests) {
        Object.assign(this, { uri, statementCoverage, branchCoverage, declarationCoverage, includesTests });
    }
    static fromDetails(uri, details) {
        const statements = details.filter(d => d instanceof StatementCoverage);
        const declarations = details.filter(d => d instanceof DeclarationCoverage);
        const branches = statements.flatMap(s => s.branches);
        const count = items => new TestCoverageCount(items.filter(d => !!d.executed).length, items.length);
        return new FileCoverage(
            uri,
            count(statements),
            branches.length ? count(branches) : undefined,
            declarations.length ? count(declarations) : undefined
        );
    }
}

module.exports = {
    ...enums,
    Uri,
    Position,
    Range,
    Selection,
    TextEdit,
    MarkdownString,
    SnippetString,
    Location,
    Hover,
    VerboseHover,
    CompletionItem,
    CompletionList,
    Diagnostic,
    DiagnosticRelatedInformation,
    SignatureHelp,
    SignatureInformation,
    ParameterInformation,
    CancellationError,
    SymbolInformation,
    CallHierarchyItem,
    TypeHierarchyItem,
    DocumentLink,
    CodeLens,
    InlayHint,
    CodeAction,
    CodeActionKind,
    TabInputText,
    TabInputTerminal,
    TabInputTextDiff,
    TabInputCustom,
    RelativePattern,
    ThemeColor,
    ThemeIcon,
    SnippetTextEdit,
    WorkspaceEdit,
    FileSystemError,
    DataTransferItem,
    DataTransfer,
    DocumentDropOrPasteEditKind,
    DocumentDropEdit,
    DocumentPasteEdit,
    EvaluatableExpression,
    InlineValueText,
    InlineValueVariableLookup,
    InlineValueEvaluatableExpression,
    DocumentHighlight,
    MultiDocumentHighlight,
    DocumentSymbol,
    InlineCompletionList,
    InlineCompletionItem,
    Color,
    ColorInformation,
    ColorPresentation,
    InlayHintLabelPart,
    FoldingRange,
    SelectionRange,
    CallHierarchyIncomingCall,
    CallHierarchyOutgoingCall,
    LinkedEditingRanges,
    SemanticTokensLegend,
    SemanticTokens,
    SemanticTokensEdits,
    SemanticTokensEdit,
    SemanticTokensBuilder,
    FileDecoration,
    QuickInputButtons,
    TreeItem,
    TimelineItem,
    TerminalLink,
    TerminalProfile,
    TabInputWebview,
    TabInputNotebook,
    TabInputNotebookDiff,
    TelemetryTrustedValue,
    NotebookRange,
    NotebookEdit,
    NotebookCellOutputItem,
    NotebookCellOutput,
    NotebookCellData,
    NotebookData,
    NotebookCellStatusBarItem,
    TestTag,
    TestRunRequest,
    TestMessageStackFrame,
    TestMessage,
    TestCoverageCount,
    BranchCoverage,
    StatementCoverage,
    DeclarationCoverage,
    FileCoverage
};
