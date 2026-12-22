'use strict';
const assert = require('node:assert/strict');
const { test } = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const features = ['tabs', 'document', 'workspaceEdits', 'editAck', 'dialogs', 'saveAs'];
module.exports = createFixture => {
    test('language selectors, provider priority and ownership, trigger handling and completion resolution', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const { languages: l, window, workspace: w } = v;
            const d = window.activeTextEditor.document;
            const p = new v.Position(0, 4);
            const selector = {
                scheme: 'file',
                language: 'abc',
                pattern: new v.RelativePattern(w.workspaceFolders[0], '*.abc')
            };
            assert.equal(l.match(selector, d), 10);
            assert.equal(l.match({ scheme: 'untitled', language: 'abc' }, d), 0);
            assert.equal(l.match(['*', { language: 'ts' }], d), 5);
            assert.equal(l.match({ language: 'abc', notebookType: 'abc' }, d), 0);
            const languageConfig = l.setLanguageConfiguration('abc', { wordPattern: /\S+/ });
            assert.equal(d.getText(d.getWordRangeAtPosition(p)), '😀one');
            assert.ok((await l.getLanguages()).includes('abc'));
            languageConfig.dispose();
            const calls = [];
            const generic = l.registerCompletionItemProvider(
                '*',
                {
                    provideCompletionItems() {
                        calls.push('*');
                        return [{ label: 'fallback' }];
                    }
                },
                '.'
            );
            const specific = l.registerCompletionItemProvider(
                selector,
                {
                    provideCompletionItems(doc, pos, token, context) {
                        assert.equal(context.triggerKind, v.CompletionTriggerKind.TriggerCharacter);
                        assert.equal(context.triggerCharacter, '.');
                        assert.equal(doc, d);
                        assert.equal(pos, p);
                        assert.equal(token.isCancellationRequested, false);
                        calls.push('specific');
                        return new v.CompletionList([new v.CompletionItem('z'), new v.CompletionItem('a')], true);
                    },
                    resolveCompletionItem(c) {
                        calls.push(c.label);
                        c.documentation = new v.MarkdownString('resolved');
                        return c;
                    }
                },
                '.'
            );
            const execute = (id, ...args) => v.commands.executeCommand('vscode.' + id, d.uri, ...args);
            const completion = await execute('executeCompletionItemProvider', p, '.', 1);
            assert.equal(completion.isIncomplete, true);
            assert.deepEqual(
                completion.items.map(c => c.label),
                ['a', 'z']
            );
            assert.equal(completion.items[0].documentation.value, 'resolved');
            assert.equal(completion.items[1].documentation, undefined);
            assert.deepEqual(calls, ['specific', 'a']);
            assert.deepEqual((await execute('executeCompletionItemProvider', p, '!')).items, []);
            specific.dispose();
            assert.equal((await execute('executeCompletionItemProvider', p, '.')).items[0].label, 'fallback');
            generic.dispose();
            const signature = new v.SignatureHelp();
            l.registerSignatureHelpProvider(
                selector,
                {
                    provideSignatureHelp(_, arg, tok, ctx) {
                        assert.equal(arg, p);
                        assert.equal(ctx.triggerKind, v.SignatureHelpTriggerKind.TriggerCharacter);
                        assert.equal(ctx.triggerCharacter, '(');
                        return signature;
                    }
                },
                { triggerCharacters: ['('] }
            );
            assert.equal(await execute('executeSignatureHelpProvider', p, '('), signature);
            assert.equal(await execute('executeSignatureHelpProvider', p, ';'), undefined);
        });
        start();
        await take('ready');
    });
    test('diagnostic collections merge by URI and publish changes across active editor switches', async t => {
        const { extension, start, take, send, doc, root } = createFixture(t);
        const second = path.join(root, 'second.abc');
        fs.writeFileSync(second, '12');
        extension(async (v, assert) => {
            const l = v.languages;
            const a = l.createDiagnosticCollection('a'),
                b = l.createDiagnosticCollection('b');
            const uri = v.window.activeTextEditor.document.uri,
                other = v.Uri.joinPath(uri, '..', 'second.abc');
            const changes = [];
            l.onDidChangeDiagnostics(evt => changes.push(evt.uris.map(u => u.toString())));
            const d1 = new v.Diagnostic(new v.Range(0, 2, 0, 5), 'check', v.DiagnosticSeverity.Warning);
            d1.source = 'fixture';
            const d2 = new v.Diagnostic(new v.Range(1, 0, 1, 3), 'two', v.DiagnosticSeverity.Information);
            const d3 = new v.Diagnostic(new v.Range(0, 0, 0, 1), 'secondary');
            a.set([
                [uri, [d1]],
                [uri, [d2]],
                [other, [d3]]
            ]);
            assert.equal(changes.length, 1);
            assert.equal(changes[0].length, 2);
            b.set(uri, [d3]);
            assert.deepEqual(l.getDiagnostics(uri), [d1, d2, d3]);
            assert.equal(l.getDiagnostics().length, 2);
            assert.equal(a.has(other), true);
            b.delete(uri);
            assert.equal(b.has(uri), false);
            a.set([
                [uri, [d1]],
                [uri, undefined],
                [uri, [d2]]
            ]);
            assert.deepEqual(a.get(uri), [d2]);
            v.commands.registerCommand('clear', () => {
                a.dispose();
                b.dispose();
                assert.deepEqual(l.getDiagnostics(), []);
            });
        });
        start(doc, features);
        await take('ready');
        const first = await take('diagnostics', r => r.items.length === 3);
        assert.deepEqual(first.items[0], { start: 2, end: 5, message: 'check', source: 'fixture', severity: 2 });
        assert.equal(first.items[1].start, 7);
        send({ op: 'sync', document: { ...doc, path: second, text: '12', head: 0, anchor: 0 } });
        const fresh = await take('diagnostics', r => r.path === second);
        assert.equal(fresh.items[0].message, 'secondary');
        send({ op: 'command', id: 'clear' });
        await take('diagnostics', r => r.path === second && !r.items.length);
    });
    test('navigation, hierarchy objects and symbol resolution retain URI and provider identity', async t => {
        const { extension, start, take, send, doc, reply } = createFixture(t);
        extension(async (v, assert) => {
            const l = v.languages,
                d = v.window.activeTextEditor.document;
            const p = new v.Position(0, 3),
                range = new v.Range(0, 2, 0, 5);
            const destination = new v.Range(1, 0, 1, 3),
                target = new v.Location(d.uri, destination);
            const go = (...args) => v.commands.executeCommand(...args);
            for (const kind of ['Definition', 'Implementation', 'Declaration', 'TypeDefinition']) {
                const provider = {
                    ['provide' + kind]() {
                        return target;
                    }
                };
                l['register' + kind + 'Provider']('abc', provider);
                assert.deepEqual(await go('vscode.execute' + kind + 'Provider', d.uri, p), [target]);
            }
            l.registerReferenceProvider('abc', {
                provideReferences(doc, pos, ctx) {
                    assert.equal(ctx.includeDeclaration, true);
                    return [target, new v.Location(d.uri, range)];
                }
            });
            const symbol = new v.DocumentSymbol(
                'both',
                'test',
                v.SymbolKind.Module,
                new v.Range(0, 0, 1, 3),
                range
            );
            symbol.children.push(new v.DocumentSymbol('second', '', v.SymbolKind.Method, destination, destination));
            l.registerDocumentSymbolProvider('abc', {
                provideDocumentSymbols() {
                    return [symbol];
                }
            });
            const [result] = await go('vscode.executeDocumentSymbolProvider', d.uri);
            assert.ok(result instanceof v.SymbolInformation);
            assert.equal(result.children[0].selectionRange, destination);
            l.registerWorkspaceSymbolProvider({
                provideWorkspaceSymbols(q) {
                    return q === 'bo' ? [result] : [];
                }
            });
            assert.deepEqual(await go('vscode.executeWorkspaceSymbolProvider', 'bo'), [result]);
            const ctor = Type => new Type(v.SymbolKind.Function, 'test', '', d.uri, range, range);
            const one = ctor(v.CallHierarchyItem),
                two = ctor(v.CallHierarchyItem);
            l.registerCallHierarchyProvider('abc', {
                prepareCallHierarchy() {
                    return one;
                },
                provideCallHierarchyIncomingCalls(item) {
                    assert.equal(item, one);
                    return [new v.CallHierarchyIncomingCall(two, [range])];
                },
                provideCallHierarchyOutgoingCalls(item) {
                    assert.equal(item, two);
                    return [new v.CallHierarchyOutgoingCall(one, [range])];
                }
            });
            const [incoming] = await go('vscode.prepareCallHierarchy', d.uri, p);
            const [caller] = await go('vscode.provideIncomingCalls', incoming);
            assert.equal((await go('vscode.provideOutgoingCalls', caller.from))[0].to, one);
            const a = ctor(v.TypeHierarchyItem),
                b = ctor(v.TypeHierarchyItem);
            l.registerTypeHierarchyProvider('abc', {
                prepareTypeHierarchy() {
                    return [a];
                },
                provideTypeHierarchySupertypes() {
                    return [b];
                },
                provideTypeHierarchySubtypes(item) {
                    assert.equal(item, b);
                    return [a];
                }
            });
            const [item] = await go('vscode.prepareTypeHierarchy', d.uri, p);
            const [parent] = await go('vscode.provideSupertypes', item);
            assert.deepEqual(await go('vscode.provideSubtypes', parent), [a]);
        });
        start(doc, features);
        await take('ready');
        for (const op of ['definition', 'declaration', 'implementation', 'typeDefinition']) {
            send({ op, offset: 3 });
            const target = await take('definition');
            assert.equal(target.target, doc.path);
            assert.equal(target.line, 1);
        }
        send({ op: 'references', offset: 3 });
        const pick = await take('prompt');
        assert.equal(pick.items[1].detail, '😀one');
        reply(pick, 1);
        const target = await take('definition');
        assert.equal(target.column, 2);
        send({ op: 'symbols', offset: 3 });
        const symbols = await take('prompt');
        assert.equal(symbols.items[1].label, 'second');
        reply(symbols, 1);
        assert.equal((await take('select')).head, 10);
    });
    test('native rename and quick fixes use captured versions, filtered diagnostics and lazy command resolution', async t => {
        const { extension, start, take, send, doc, reply } = createFixture(t);
        extension(async (v, assert) => {
            const l = v.languages;
            const d = v.window.activeTextEditor.document;
            const r = new v.Range(0, 2, 0, 5);
            const first = new v.Diagnostic(r, 'bad');
            l.createDiagnosticCollection('checks').set(d.uri, [
                first,
                new v.Diagnostic(new v.Range(1, 0, 1, 1), 'elsewhere')
            ]);
            l.registerRenameProvider('abc', {
                prepareRename() {
                    return r;
                },
                provideRenameEdits(doc, p, name) {
                    const e = new v.WorkspaceEdit();
                    e.replace(doc.uri, r, name);
                    return e;
                }
            });
            const prep = await v.commands.executeCommand('vscode.prepareRename', d.uri, r.start);
            assert.equal(prep.placeholder, 'one');
            const kind = v.CodeActionKind.QuickFix.append('test');
            l.registerCodeActionsProvider(
                'abc',
                {
                    provideCodeActions(doc, range, ctx) {
                        assert.ok(ctx.only.contains(kind));
                        assert.equal(ctx.diagnostics[0].message, 'bad');
                        assert.equal(ctx.diagnostics.length, 1);
                        const action = new v.CodeAction('Correct', kind);
                        return [action, new v.CodeAction('Other', v.CodeActionKind.Refactor)];
                    },
                    resolveCodeAction(action) {
                        const e = new v.WorkspaceEdit();
                        e.replace(d.uri, r, 'fix');
                        action.edit = e;
                        action.command = { command: 'check', arguments: [123] };
                        return action;
                    }
                },
                { providedCodeActionKinds: [kind] }
            );
            v.commands.registerCommand('check', n => v.window.showInformationMessage('after ' + n));
        });
        start(doc, features);
        await take('ready');
        send({ op: 'rename', offset: 2 });
        const rename = await take('prompt');
        assert.equal(rename.kind, 'input');
        assert.equal(rename.value, 'one');
        reply(rename, 'new');
        const changes = await take('edit');
        assert.deepEqual(changes.edits, [{ start: 2, end: 5, text: 'new' }]);
        assert.equal(changes.version, doc.version);
        send({ op: 'sync', document: { ...doc, text: doc.text.replace('one', 'new'), version: 4 } });
        reply(changes);
        send({ op: 'codeActions', kind: 'quickfix', offset: 2 });
        const fix = await take('prompt');
        assert.deepEqual(
            fix.items.map(i => i.label),
            ['Correct']
        );
        reply(fix, 0);
        const apply = await take('edit');
        assert.equal(apply.version, 4);
        assert.deepEqual(apply.edits, [{ start: 2, end: 5, text: 'fix' }]);
        reply(apply);
        await take('message', x => x.text === 'after 123');
    });
    test('document, range and on-type formatting with selection changes, cancellation and extension options', async t => {
        const { extension, start, take, send, doc, reply } = createFixture(t);
        extension(async (v, assert) => {
            const l = v.languages,
                d = v.window.activeTextEditor.document;
            l.registerOnTypeFormattingEditProvider(
                'abc',
                {
                    provideOnTypeFormattingEdits(doc, pos, trigger, options) {
                        assert.equal(trigger, ';');
                        assert.equal(options.tabSize, 2);
                        return [v.TextEdit.insert(pos, '\n')];
                    }
                },
                ';',
                '.'
            );
            const go = (...args) => v.commands.executeCommand('vscode.executeFormatOnTypeProvider', d.uri, ...args);
            const pos = new v.Position(0, 2);
            assert.equal(await go(pos, ']'), undefined);
            assert.equal((await go(pos, ';'))[0].newText, '\n');
            l.registerDocumentRangeFormattingEditProvider('abc', {
                provideDocumentRangeFormattingEdits(_, range, opts) {
                    return [v.TextEdit.replace(range, ' '.repeat(opts.tabSize))];
                }
            });
            const format = await v.commands.executeCommand('vscode.executeFormatDocumentProvider', d.uri, {
                tabSize: 3
            });
            assert.equal(d.getText(format[0].range), d.getText());
            l.registerDocumentFormattingEditProvider('abc', {
                async provideDocumentFormattingEdits(_, opts, token) {
                    const done = new Promise(resolve => token.onCancellationRequested(resolve));
                    await v.window.showInformationMessage('waiting');
                    await done;
                    await v.window.showInformationMessage('cancelled');
                    return [v.TextEdit.insert(pos, 'STALE')];
                }
            });
        });
        start({ ...doc, tabSize: 2 }, features);
        await take('ready');
        send({ op: 'formatSelection', tabSize: 3, offset: 2 });
        const edit = await take('edit');
        assert.deepEqual(edit.edits, [{ start: 2, end: 5, text: '   ' }]);
        reply(edit);
        send({ op: 'format' });
        await take('message', x => x.text === 'waiting');
        send({ op: 'sync', document: { ...doc, head: 2 } });
        await take('message', x => x.text === 'cancelled');
        send({ op: 'formatSelection' });
        const next = await take('edit');
        assert.deepEqual(next.edits, [{ start: 2, end: 2, text: '    ' }]);
        reply(next);
    });
    test('semantic token ordering, selection trees, lenses, highlights, links and color presentations', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const l = v.languages,
                d = v.window.activeTextEditor.document;
            const exec = (id, ...args) => v.commands.executeCommand('vscode.' + id, d.uri, ...args);
            const r = new v.Range(0, 2, 0, 5),
                other = new v.Range(1, 0, 1, 3);
            const legend = new v.SemanticTokensLegend(['variable', 'other'], ['static', 'const']);
            const builder = new v.SemanticTokensBuilder(legend);
            builder.push(other, 'variable', ['const']);
            builder.push(0, 2, 3, 1);
            builder.push(0, 0, 2, 0, 1);
            assert.throws(() => builder.push(r, 'bad'));
            const tokens = builder.build('a');
            assert.deepEqual([...tokens.data], [0, 0, 2, 0, 1, 0, 2, 3, 1, 0, 1, 0, 3, 0, 2]);
            l.registerDocumentSemanticTokensProvider(
                'abc',
                { provideDocumentSemanticTokens: () => tokens },
                legend
            );
            l.registerDocumentRangeSemanticTokensProvider(
                'abc',
                { provideDocumentRangeSemanticTokens: () => tokens },
                legend
            );
            for (const id of ['provideDocumentSemanticTokens', 'provideDocumentRangeSemanticTokens']) {
                assert.equal(await exec(id + 'Legend', r), legend);
                assert.equal(await exec(id, r), tokens);
            }
            l.registerSelectionRangeProvider('abc', {
                provideSelectionRanges(doc, positions) {
                    assert.deepEqual(positions, [r.start, other.start]);
                    return [r, other].map(
                        range => new v.SelectionRange(range, new v.SelectionRange(r.union(other)))
                    );
                }
            });
            const sels = await exec('executeSelectionRangeProvider', [r.start, other.start]);
            assert.equal(sels[1].range, other);
            assert.ok(sels[0].parent.range.contains(other));
            l.registerDocumentHighlightProvider('abc', {
                provideDocumentHighlights() {
                    return [new v.DocumentHighlight(r, v.DocumentHighlightKind.Write)];
                }
            });
            assert.equal((await exec('executeDocumentHighlights', r.start))[0].kind, v.DocumentHighlightKind.Write);
            l.registerCodeLensProvider('abc', {
                provideCodeLenses() {
                    return [new v.CodeLens(r), new v.CodeLens(other)];
                },
                resolveCodeLens(lens) {
                    lens.command = { command: 'test', title: 'Test' };
                    return lens;
                }
            });
            assert.deepEqual(
                (await exec('executeCodeLensProvider', 1)).map(x => x.isResolved),
                [true, false]
            );
            l.registerDocumentLinkProvider('abc', {
                provideDocumentLinks: () => [new v.DocumentLink(r)],
                resolveDocumentLink(link) {
                    link.target = d.uri;
                    return link;
                }
            });
            assert.equal((await exec('executeLinkProvider', 1))[0].target, d.uri);
            const color = new v.Color(1, 0, 0, 1);
            l.registerColorProvider('abc', {
                provideDocumentColors: () => [new v.ColorInformation(r, color)],
                provideColorPresentations(c, ctx) {
                    assert.equal(ctx.document, d);
                    assert.equal(c, color);
                    assert.equal(ctx.range, r);
                    return [new v.ColorPresentation('#FF0000')];
                }
            });
            assert.equal((await exec('executeDocumentColorProvider'))[0].color, color);
            const [result] = await v.commands.executeCommand('vscode.executeColorPresentationProvider', color, {
                uri: d.uri,
                range: r
            });
            assert.equal(result.label, '#FF0000');
        });
        start();
        await take('ready');
    });
    test('inline completions, linked editing, hints, values, evaluation, drop and paste data dispatch', async t => {
        const { extension, start, take } = createFixture(t);
        extension(async (v, assert) => {
            const l = v.languages,
                d = v.window.activeTextEditor.document;
            const exec = (id, ...args) => v.commands.executeCommand(id, d.uri, ...args);
            const r = new v.Range(0, 2, 0, 5),
                p = r.start;
            l.registerInlineCompletionItemProvider('abc', {
                provideInlineCompletionItems(doc, pos, ctx) {
                    assert.equal(ctx.triggerKind, v.InlineCompletionTriggerKind.Invoke);
                    return new v.InlineCompletionList([new v.InlineCompletionItem('once', r)]);
                }
            });
            assert.equal((await exec('oxide.executeInlineCompletionProvider', p))[0].insertText, 'once');
            l.registerLinkedEditingRangeProvider('abc', {
                provideLinkedEditingRanges: () => new v.LinkedEditingRanges([r])
            });
            assert.equal((await exec('oxide.executeLinkedEditingRangeProvider', p)).ranges[0], r);
            const label = new v.InlayHintLabelPart('int');
            l.registerInlayHintsProvider('abc', {
                provideInlayHints: () => [new v.InlayHint(p, [label], v.InlayHintKind.Type)]
            });
            assert.equal((await exec('vscode.executeInlayHintProvider', r))[0].label[0], label);
            l.registerInlineValuesProvider('abc', { provideInlineValues: () => [new v.InlineValueText(r, 'one')] });
            assert.equal(
                (await exec('vscode.executeInlineValueProvider', r, { frameId: 2, stoppedLocation: r }))[0].text,
                'one'
            );
            l.registerEvaluatableExpressionProvider('abc', {
                provideEvaluatableExpression: () => new v.EvaluatableExpression(r, 'one')
            });
            assert.equal((await exec('oxide.executeEvaluatableExpressionProvider', p)).expression, 'one');
            const transfer = new v.DataTransfer();
            transfer.set('Text/Plain', new v.DataTransferItem('sample'));
            const kind = v.DocumentDropOrPasteEditKind.Text;
            l.registerDocumentPasteEditProvider(
                'abc',
                {
                    async provideDocumentPasteEdits(doc, ranges, data) {
                        return [new v.DocumentPasteEdit(await data.get('text/plain').asString(), 'Paste', kind)];
                    }
                },
                { pasteMimeTypes: ['text/plain'], providedPasteEditKinds: [kind] }
            );
            l.registerDocumentDropEditProvider('abc', {
                async provideDocumentDropEdits(doc, pos, data) {
                    return new v.DocumentDropEdit(await data.get('text/plain').asString());
                }
            });
            assert.equal(
                (await exec('oxide.executeDocumentPasteProvider', [r], transfer, {}))[0].insertText,
                'sample'
            );
            assert.equal((await exec('oxide.executeDocumentDropProvider', p, transfer))[0].insertText, 'sample');
        });
        start();
        await take('ready');
    });
    test('native completion ranges, additional edits and opaque single-use commands survive acceptance sync', async t => {
        const f = createFixture(t);
        f.extension(async (v, assert) => {
            const id = { source: 'private' };
            let count = 0;
            v.languages.registerCompletionItemProvider('abc', {
                provideCompletionItems() {
                    const good = new v.CompletionItem(
                        { label: 'Create', description: 'Method' },
                        v.CompletionItemKind.Method
                    );
                    good.filterText = 'one';
                    good.sortText = 'a';
                    good.preselect = true;
                    good.range = { inserting: new v.Range(0, 2, 0, 4), replacing: new v.Range(0, 2, 0, 5) };
                    const bad = new v.CompletionItem('only');
                    bad.range = new v.Range(0, 2, 0, 5);
                    bad.additionalTextEdits = [v.TextEdit.delete(new v.Range(0, 3, 0, 5))];
                    return [bad, good];
                },
                resolveCompletionItem(c) {
                    if (c.filterText) {
                        c.additionalTextEdits = [v.TextEdit.insert(new v.Position(1, 0), 'import\n')];
                        c.command = { command: 'accept', arguments: [id] };
                        c.documentation = 'Loaded';
                    }
                    return c;
                }
            });
            v.commands.registerCommand('accept', arg => {
                assert.equal(arg, id);
                assert.equal(++count, 1);
                v.window.showInformationMessage('accepted');
            });
            v.commands.registerCommand('check', () => v.window.showInformationMessage('verified'));
        });
        f.start(f.doc, features);
        await f.take('ready');
        f.send({ op: 'complete', offset: 4 });
        const result = await f.take('complete');
        assert.equal(result.items.length, 1);
        const item = result.items[0];
        assert.equal(item.start, 2);
        assert.equal(item.end, 5);
        assert.equal(item.insertEnd, 4);
        assert.deepEqual(item.additionalEdits, [{ start: 7, end: 7, text: 'import\n' }]);
        assert.equal(item.documentation, 'Loaded');
        assert.equal(item.preselect, true);
        assert.ok(!JSON.stringify(result).includes('private'));
        assert.ok(Number.isSafeInteger(item.acceptKey));
        f.send({ op: 'sync', document: { ...f.doc, text: '😀Create\r\nimport\ntwo', version: 4 } });
        f.send({ op: 'completionAccepted', key: item.acceptKey });
        await f.take('message', x => x.text === 'accepted');
        f.send({ op: 'completionAccepted', key: item.acceptKey });
        f.send({ op: 'command', id: 'check' });
        await f.take('message', x => x.text === 'verified');
    });
};
