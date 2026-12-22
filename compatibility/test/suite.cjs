'use strict';
const vscode = require('vscode');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { randomBytes } = require('node:crypto');
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
async function eventually(label,read,timeout=8000) {
    const until=Date.now()+timeout;
    do {
        const result=await read();
        if (result) return result;
        await wait(60);
    } while (Date.now()<until);
    assert.fail('Timed out waiting for '+label);
}
function record(disposables,event,map=e=>e) {
    const values=[];
    disposables.push(event(e=>values.push(map(e))));
    return values;
}
const text=bytes=>Buffer.from(bytes).toString('utf8');
const label=item=>item.label?.label ?? item.label;
exports.run = async () => {
    const v = vscode, {window,workspace,languages,commands,Uri,Position,Range} = v;
    const root=workspace.workspaceFolders?.[0]?.uri;
    assert.ok(root && path.relative(root.fsPath,process.env.OXIDE_TEST_FIXTURE)==='');
    const results={version:v.version, telemetry:v.env.isTelemetryEnabled, checks:[], apis:{},metrics:{}};
    const save=()=>fs.writeFileSync(process.env.OXIDE_TEST_RESULTS, JSON.stringify(results,null,2));
    const pass=label=>{results.checks.push(label);save();};
    const disposables=[];
    const fixture={root,pass,disposables,metrics:results.metrics};
    try {
        save();
        assert.equal(v.env.isTelemetryEnabled,false);
        assert.equal(workspace.getConfiguration('telemetry').get('telemetryLevel'),'off');
        assert.equal(workspace.getConfiguration('workbench').get('iconTheme'),'oxide-material');
        assert.equal(workspace.getConfiguration('workbench').get('colorTheme'),'Dark 2026');
        assert.equal(workspace.getConfiguration('editor').get('cursorSmoothCaretAnimation'),'on');
        assert.equal(workspace.getConfiguration('editor').get('quickSuggestions').other,'on');
        assert.equal(workspace.getConfiguration('editor').get('inlineSuggest.enabled'),true);
        assert.match(v.version,/^1\.151\.1/);
        pass('Product defaults, telemetry and Material icons');
        require('./privacy.cjs').verifyPrivacy();
        pass('Extension telemetry logger and private host environment');
        for (const ns of ['window','workspace','languages','commands','authentication','comments','env',
            'tasks','notebooks','chat','lm','scm','debug','tests','extensions','l10n']) {
            assert.ok(v[ns], ns);
            results.apis[ns]=Object.keys(v[ns]).sort();
        }
        pass('Extension API namespaces');
        const ext=v.extensions.getExtension('oxide.workbench-defaults');
        assert.ok(ext, 'built-in Oxide extension');
        await ext.activate();
        const available = await commands.getCommands(true);
        assert.ok(available.includes('oxide.openNative'));
        pass('Built-in activation and command registration');
        verifyMaterialTheme(fixture,ext);
        await testInstalledPackage(fixture);
        const uri=Uri.joinPath(root,'probe.ts');
        await workspace.fs.writeFile(uri,Buffer.from('const title: string = "Oxide";\ntitle.toU\n'));
        const doc=await workspace.openTextDocument(uri);
        const editor=await window.showTextDocument(doc);
        assert.equal(doc.languageId,'typescript');
        const ts = v.extensions.getExtension('vscode.typescript-language-features');
        assert.ok(ts,'TypeScript built-in available');
        await ts.activate();
        let completions;
        for (let i=0;i<40;i++) {
            await wait(300);
            completions=await commands.executeCommand('vscode.executeCompletionItemProvider',uri,new Position(1,9));
            if (completions?.items.some(item=>(item.label.label||item.label)==='toUpperCase')) break;
        }
        assert.ok(completions?.items.some(item=>(item.label.label||item.label)==='toUpperCase'),'TypeScript IntelliSense');
        results.completions=completions.items.length;
        pass('TypeScript completions in the real extension host');
        const changes=record(disposables,workspace.onDidChangeTextDocument,e=>e.document===doc && e.contentChanges.length);
        const saves=record(disposables,workspace.onDidSaveTextDocument,d=>d===doc);
        const edits=new v.WorkspaceEdit();
        edits.replace(uri,new Range(1,0,1,9),'title.toUpperCase();');
        assert.ok(await workspace.applyEdit(edits));
        assert.ok(await doc.save());
        assert.match(Buffer.from(await workspace.fs.readFile(uri)).toString(),/toUpperCase\(\)/);
        assert.ok(await editor.edit(b=>b.insert(new Position(2,0),'// test\n')));
        assert.ok(doc.isDirty);
        assert.ok(await doc.save());
        await eventually('two edit and save events',()=>changes.filter(Boolean).length>=2 && saves.filter(Boolean).length>=2);
        pass('Editor changes, workspace edits, file system and save events');
        await testTypeScript(fixture,doc);
        await testAutomaticIntelliSense(fixture,editor);
        const collection=languages.createDiagnosticCollection('oxide-test');
        disposables.push(collection);
        const error=new v.Diagnostic(new Range(0,0,0,5),'Test diagnostic',v.DiagnosticSeverity.Warning);
        collection.set(uri,[error]);
        assert.equal(collection.get(uri)[0].message,error.message);
        disposables.push(languages.registerHoverProvider('typescript',{provideHover(){return new v.Hover('Oxide hover');}}));
        const hover=await commands.executeCommand('vscode.executeHoverProvider',uri,new Position(0,8));
        assert.ok(hover.some(h=>h.contents.some(c=>String(c.value ?? c).includes('Oxide hover'))));
        pass('Language provider registration and diagnostics');
        const scheme='oxide-probe';
        const updates=new v.EventEmitter();
        let contents='Read only';
        disposables.push(updates,workspace.registerTextDocumentContentProvider(scheme,{
            onDidChange:updates.event,provideTextDocumentContent(){return contents;}
        }));
        const preview=await workspace.openTextDocument(Uri.parse(scheme+':/hello.txt'));
        assert.equal(preview.getText(),'Read only');
        contents='Updated virtual content';
        updates.fire(preview.uri);
        await eventually('virtual document update',()=>preview.getText()===contents);
        pass('Virtual document open and provider refresh');
        const out=window.createOutputChannel('Oxide probe');
        out.appendLine('Smoke test');
        disposables.push(out, window.createStatusBarItem(v.StatusBarAlignment.Left,2));
        const decoration=window.createTextEditorDecorationType({color:'#f07851',isWholeLine:true});
        editor.setDecorations(decoration,[new Range(0,0,0,1)]);
        disposables.push(decoration);
        await testWebview(fixture);
        pass('Status bar, output and text decoration');
        const controller=v.tests.createTestController('oxide-test','Oxide Tests');
        controller.items.add(controller.createTestItem('sample','Sample',uri));
        assert.equal(controller.items.size,1);
        disposables.push(controller);
        await testReviews(fixture,controller,uri);
        await testConfiguration(fixture);
        await testFileEvents(fixture);
        await testLanguages(fixture);
        await testNotebook(fixture);
        await testTask(fixture);
        await testDebugger(fixture);
        results.success=true;
        save();
    } catch (e) {
        results.error = String(e.stack||e);
        save();
        throw e;
    } finally {
        for(const item of disposables.reverse())item.dispose();
    }
};

function verifyMaterialTheme({pass,metrics},ext) {
    const theme=ext.packageJSON.contributes.iconThemes.find(x=>x.id==='oxide-material');
    assert.ok(theme);
    const file=ext.extensionPath+path.sep+theme.path;
    const manifest=JSON.parse(fs.readFileSync(file,'utf8'));
    const definitions=Object.values(manifest.iconDefinitions).filter(d=>d.iconPath);
    const icons=new Set();
    for (const definition of definitions) {
        const icon=path.resolve(path.dirname(file),definition.iconPath);
        assert.equal(path.dirname(icon),path.join(ext.extensionPath,'icons'));
        assert.equal(path.extname(icon),'.svg');
        assert.ok(fs.statSync(icon).size>20);
        icons.add(icon);
    }
    assert.ok(icons.size>500);
    for (const [map,key,expected] of [
        ['fileExtensions','rs','rust'],['fileExtensions','ts','typescript'],
        ['languageIds','rust','rust'],['folderNames','node_modules','folder-node']
    ]) {
        assert.equal(manifest[map][key],expected);
        const icon=manifest.iconDefinitions[expected];
        assert.match(fs.readFileSync(path.resolve(path.dirname(file),icon.iconPath),'utf8'),/<svg\b/);
    }
    metrics.materialIcons=icons.size;
    pass('Material file and folder mappings with all bundled SVG files');
}

async function testInstalledPackage({root,pass}) {
    const {extensions,commands,workspace,window,Uri,Position}=vscode;
    const demo=extensions.getExtension('oxide-examples.hello-oxide');
    assert.ok(demo,'hello-oxide in temporary --extensions-dir');
    assert.equal(path.relative(demo.extensionPath,process.env.OXIDE_TEST_DEMO),'');
    assert.equal(demo.packageJSON.version,'1.0.0');
    const uri=Uri.joinPath(root,'greeting.txt');
    await workspace.fs.writeFile(uri,Buffer.alloc(0));
    const editor=await window.showTextDocument(uri,{preview:false});
    await commands.executeCommand('hello-oxide.greet');
    assert.equal(demo.isActive,true);
    assert.equal(editor.document.getText(),'Hello, world!');
    await eventually('snippet placeholder selection',()=>editor.document.getText(editor.selection)==='world');
    const completions=await commands.executeCommand('vscode.executeCompletionItemProvider',uri,new Position(0,0));
    const greeting=completions?.items.find(i=>label(i)==='oxhello');
    assert.ok(greeting?.insertText instanceof vscode.SnippetString);
    assert.match(greeting.insertText.value,/world/);
    await commands.executeCommand('jumpToNextSnippetPlaceholder');
    assert.ok(await editor.document.save());
    pass('Installed example activation, command, snippet placeholders and completion');
}

async function testTypeScript({pass,metrics},doc) {
    const {commands,Position,Range,languages,workspace}=vscode;
    const at=new Position(1,2);
    const invoke=(name,...args)=>commands.executeCommand('vscode.execute'+name+'Provider',doc.uri,at,...args);
    const definitions=await invoke('Definition');
    assert.ok(definitions.some(item=>(item.targetUri ?? item.uri)?.toString()===doc.uri.toString() &&
        (item.targetSelectionRange ?? item.range).start.line===0));
    const references=await invoke('Reference');
    assert.ok(references.some(item=>item.range.start.line===1));
    const rename=await invoke('DocumentRename','caption');
    const changes=rename.get(doc.uri);
    assert.equal(changes.length,2);
    assert.ok(changes.every(edit=>edit.newText==='caption'));
    const hover=await invoke('Hover');
    assert.ok(hover.some(h=>h.contents.some(c=>String(c.value ?? c).includes('title: string'))));
    metrics.typeScriptRenameEdits=changes.length;
    pass('TypeScript definition, references, rename and quick info');

    const before=doc.getText();
    const trigger=new vscode.WorkspaceEdit();
    trigger.insert(doc.uri,doc.positionAt(before.length),'const impossible: number = title;');
    assert.ok(await workspace.applyEdit(trigger));
    const hasError=()=>languages.getDiagnostics(doc.uri).some(d=>(d.code?.value ?? d.code)===2322);
    await eventually('TypeScript assignment diagnostic',hasError,12000);
    const revert=new vscode.WorkspaceEdit();
    revert.delete(doc.uri,new Range(doc.positionAt(before.length),doc.positionAt(doc.getText().length)));
    assert.ok(await workspace.applyEdit(revert));
    assert.equal(doc.getText(),before);
    assert.ok(await doc.save());
    await eventually('stale TypeScript diagnostics to clear',()=>!hasError());
    pass('Live TypeScript type errors and diagnostic removal after editing');
}

async function testWebview({disposables,pass}) {
    const v=vscode;
    const panel=v.window.createWebviewPanel('oxide-test','Oxide',v.ViewColumn.Beside,{
        enableScripts:true,localResourceRoots:[]
    });
    disposables.push(panel);
    const received=record(disposables,panel.webview.onDidReceiveMessage);
    const closed=record(disposables,panel.onDidDispose);
    const nonce=randomBytes(18).toString('base64');
    // No remote or local resources. Exercise the real sandbox and message port.
    panel.webview.html='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" '+
        'content="default-src \'none\'; script-src \'nonce-'+nonce+'\'"></head><body>'+
        '<script nonce="'+nonce+'">'+
        'const api=acquireVsCodeApi();api.setState({name:"Oxide"});'+
        'window.addEventListener("message",e=>api.postMessage({kind:"echo",text:e.data.text,state:api.getState().name}));'+
        'api.postMessage({kind:"ready"});</script></body></html>';
    await eventually('the webview script to run',()=>received.some(i=>i.kind==='ready'));
    assert.equal(await panel.webview.postMessage({text:'hello ⚙'}),true);
    const reply=await eventually('webview reply',()=>received.find(i=>i.kind==='echo'));
    assert.equal(reply.text,'hello ⚙');
    assert.equal(reply.state,'Oxide');
    panel.dispose();
    await eventually('webview disposal',()=>closed.length===1);
    pass('Embedded webview script, state, bidirectional messaging and disposal');
}

async function testAutomaticIntelliSense({pass},editor) {
    const {commands,Selection,window,Range}=vscode;
    const doc=editor.document;
    const before=doc.getText();
    const cursor=doc.positionAt(before.length);
    assert.equal(window.activeTextEditor?.document,doc);
    editor.selection=new Selection(cursor,cursor);
    await eventually('cursor at end of TypeScript file',()=>editor.selection.active.isEqual(cursor));
    // Let the workbench trigger IntelliSense from typing. Do not invoke the
    // completion provider or the manual trigger command in this test.
    for (const text of 'title.toUpperC') await commands.executeCommand('type',{text});
    assert.equal(doc.getText(),before+'title.toUpperC');
    await eventually('automatic member suggestions after typing',async()=>{
        await commands.executeCommand('acceptSelectedSuggestion');
        return doc.getText().slice(before.length).startsWith('title.toUpperCase');
    });
    assert.ok(await editor.edit(edit=>edit.delete(new Range(cursor,doc.positionAt(doc.getText().length)))));
    assert.equal(doc.getText(),before);
    assert.ok(await doc.save());
    pass('Typing triggers TypeScript IntelliSense and accepts a member without a manual trigger');
}


async function testReviews({disposables,root,pass},controller,uri) {
    const v=vscode;
    const source=v.scm.createSourceControl('oxide-test','Example',root);
    const group=source.createResourceGroup('modified','Changes');
    const review=v.comments.createCommentController('oxide','Oxide');
    disposables.push(source,group,review);
    source.inputBox.value='Test commit text';
    group.resourceStates=[{resourceUri:uri,decorations:{tooltip:'Modified'}}];
    assert.equal(group.resourceStates[0].resourceUri.toString(),uri.toString());
    assert.equal(source.inputBox.value,'Test commit text');
    const thread=review.createCommentThread(uri,new v.Range(0,0,0,5),[{
        body:new v.MarkdownString('Check **title**'),author:{name:'Oxide'},mode:v.CommentMode.Preview
    }]);
    thread.state=v.CommentThreadState.Resolved;
    assert.equal(thread.comments[0].author.name,'Oxide');
    assert.equal(thread.state,v.CommentThreadState.Resolved);
    thread.dispose();
    pass('SCM groups, comment threads and resolution state');

    const item=controller.items.get('sample');
    const run=controller.createTestRun(new v.TestRunRequest([item]),'Oxide integration',true);
    assert.equal(run.name,'Oxide integration');
    assert.equal(run.isPersisted,true);
    run.enqueued(item);
    run.started(item);
    run.appendOutput('fixture output\r\n',undefined,item);
    run.passed(item,1);
    run.addCoverage(new v.FileCoverage(uri,new v.TestCoverageCount(1,1)));
    run.end();
    pass('Test controller, test lifecycle, output and file coverage');
}

async function testConfiguration({disposables,root,pass}) {
    const {workspace,commands,extensions,ConfigurationTarget,ExtensionMode}=vscode;
    const current=extensions.getExtension('oxide.oxide-integration-tests');
    assert.equal((await current.activate()).activated,true);
    const stored=await commands.executeCommand('oxideProbe.persist',{text:'shared'});
    assert.deepEqual(stored.global,{text:'shared'});
    assert.deepEqual(stored.workspace,stored.global);
    assert.equal(stored.mode,ExtensionMode.Test);
    for (const storage of [stored.storage,stored.globalStorage]) {
        const rel=path.relative(path.dirname(root.fsPath),storage);
        assert.ok(!rel.startsWith('..') && !path.isAbsolute(rel),'fixture-local extension storage');
    }
    const key='oxideProbe.feedback';
    const events=record(disposables,workspace.onDidChangeConfiguration,e=>e.affectsConfiguration(key,root));
    const config=()=>workspace.getConfiguration('oxideProbe',root);
    assert.equal(config().inspect('feedback').defaultValue,'off');
    await config().update('feedback','local',ConfigurationTarget.Workspace);
    await eventually('setting update',()=>events.includes(true) && config().get('feedback')==='local');
    assert.equal(config().inspect('feedback').workspaceValue,'local');
    await config().update('feedback',undefined,ConfigurationTarget.Workspace);
    await eventually('setting reset',()=>config().get('feedback')==='off');
    pass('Manifest settings, configuration changes and isolated global and workspace state');
}

async function testFileEvents({disposables,pass,root}) {
    const {workspace,window,Uri,WorkspaceEdit,Position,TabInputText}=vscode;
    const a=Uri.joinPath(root,'left.txt'),b=Uri.joinPath(root,'right.txt'),c=Uri.joinPath(root,'other.txt');
    const created=record(disposables,workspace.onDidCreateFiles,e=>e.files.map(u=>u.toString()));
    const renamed=record(disposables,workspace.onDidRenameFiles,e=>e.files.map(f=>f.newUri.toString()));
    const deleted=record(disposables,workspace.onDidDeleteFiles,e=>e.files.map(u=>u.toString()));
    const create=new WorkspaceEdit();
    create.createFile(a,{contents:Buffer.from('😀left')});
    create.createFile(b,{contents:Buffer.from('right')});
    assert.ok(await workspace.applyEdit(create));
    await eventually('created files',()=>[a,b].every(uri=>created.flat().includes(uri.toString())));
    const opened=record(disposables,window.tabGroups.onDidChangeTabs,e=>e.opened.map(tab=>tab.input.uri?.toString()));
    const left=await window.showTextDocument(a,{preview:false});
    const right=await window.showTextDocument(b,{preview:false});
    await eventually('both text tabs',()=>[a,b].every(uri=>opened.flat().includes(uri.toString())));
    assert.equal(left.document.offsetAt(new Position(0,2)),2);
    const update=new WorkspaceEdit();
    update.insert(a,new Position(0,2),'#');
    update.insert(b,new Position(0,0),'@');
    assert.ok(await workspace.applyEdit(update));
    await eventually('two dirty editors',()=>left.document.isDirty && right.document.isDirty);
    assert.ok(await left.document.save());
    assert.ok(await right.document.save());
    assert.equal(text(await workspace.fs.readFile(a)),'😀#left');
    assert.equal(text(await workspace.fs.readFile(b)),'@right');
    const tabs=window.tabGroups.all.flatMap(g=>g.tabs).filter(t=>t.input instanceof TabInputText &&
        [a,b].some(uri=>t.input.uri.toString()===uri.toString()));
    assert.equal(tabs.length,2);
    assert.ok(await window.tabGroups.close(tabs));
    pass('Multi-file UTF-16 edits, dirty buffers, saves and tab lifecycle');
    const move=new WorkspaceEdit();
    move.renameFile(b,c);
    assert.ok(await workspace.applyEdit(move));
    await eventually('rename event',()=>renamed.flat().includes(c.toString()));
    const remove=new WorkspaceEdit();
    remove.deleteFile(c);
    assert.ok(await workspace.applyEdit(remove));
    await eventually('delete event',()=>deleted.flat().includes(c.toString()));
    await assert.rejects(workspace.fs.stat(c),e=>e.code==='FileNotFound');
    pass('Create, rename and delete events with local filesystem changes');
}


async function testLanguages({root,pass}) {
    const {workspace,window,commands,Uri,Position,extensions}=vscode;
    const run=async (extension,name,language,contents,action,accept,...args)=>{
        const uri=Uri.joinPath(root,name);
        await workspace.fs.writeFile(uri,Buffer.from(contents));
        const editor=await window.showTextDocument(uri,{preview:true});
        assert.equal(editor.document.languageId,language);
        const installed=extensions.getExtension('vscode.'+extension);
        assert.ok(installed,extension+' built-in available');
        await installed.activate();
        return eventually(extension+' '+action,async()=>{
            const result=await commands.executeCommand('vscode.execute'+action+'Provider',uri,...args);
            return result && accept(result) && result;
        });
    };
    await run('css-language-features','colors.css','css','.demo { color: #ff0000; }','DocumentColor',
        colors=>colors.some(c=>c.color.red===1 && c.color.green===0 && c.color.blue===0));
    pass('Built-in CSS language server finds color values');
    await run('html-language-features','greeting.html','html','<div cla','CompletionItem',
        results=>results.items?.some(i=>label(i)==='class'),new Position(0,8));
    pass('Built-in HTML language server offers attribute completions');
    const json=await run('json-language-features','example.json','json','{"project":{"nested":true}}','DocumentSymbol',
        symbols=>symbols.some(s=>s.name==='project'));
    assert.ok(json.find(s=>s.name==='project').range || json.find(s=>s.name==='project').location);
    pass('Built-in JSON server returns document symbols');
    await run('markdown-language-features','readme.md','markdown','# Alpha\n\n## Beta\n','DocumentSymbol',
        symbols=>symbols.some(s=>s.name.includes('Alpha')));
    pass('Built-in Markdown server indexes headings');
}

async function testNotebook({root,pass,disposables}) {
    const {workspace,Uri,NotebookCellKind,NotebookCellData,NotebookData,NotebookEdit,WorkspaceEdit}=vscode;
    function cell(value) { return new NotebookCellData(NotebookCellKind.Code,value,'plaintext'); }
    const uri=Uri.joinPath(root,'cells.oxidebook');
    let encoded=0,decoded=0;
    disposables.push(workspace.registerNotebookSerializer('oxide-probe',{
        deserializeNotebook(bytes) {
            decoded++;
            return new NotebookData(JSON.parse(text(bytes)).map(cell));
        },
        serializeNotebook(data) {
            encoded++;
            return Buffer.from(JSON.stringify(data.cells.map(c=>c.value)));
        }
    }));
    const events=record(disposables,workspace.onDidChangeNotebookDocument,e=>e.notebook.uri.toString());
    const saves=record(disposables,workspace.onDidSaveNotebookDocument,d=>d.uri.toString());
    await workspace.fs.writeFile(uri,Buffer.from('["first"]'));
    const notebook=await workspace.openNotebookDocument(uri);
    assert.equal(notebook.notebookType,'oxide-probe');
    assert.equal(notebook.cellAt(0).document.getText(),'first');
    const change=new WorkspaceEdit();
    change.set(uri,[NotebookEdit.insertCells(1,[cell('second')])]);
    assert.ok(await workspace.applyEdit(change));
    await eventually('notebook insert',()=>notebook.isDirty && events.includes(uri.toString()));
    assert.equal(notebook.cellCount,2);
    assert.equal(notebook.cellAt(1).document.getText(),'second');
    assert.ok(await notebook.save());
    await eventually('notebook save event',()=>saves.includes(uri.toString()));
    assert.deepEqual(JSON.parse(text(await workspace.fs.readFile(uri))),['first','second']);
    assert.ok(encoded>0 && decoded>0);
    pass('Notebook serialization, cell edits, change events and disk save');
}

async function testTask({pass,disposables}) {
    const v=vscode, type='oxide-probe';
    const writes=new v.EventEmitter(), close=new v.EventEmitter();
    const status={opened:false};
    const task=new v.Task({type,name:'fixture'},v.TaskScope.Workspace,'Exercise terminal','Oxide',
        new v.CustomExecution(async()=>({
            onDidWrite:writes.event,onDidClose:close.event,
            open() {
                status.opened=true;
                writes.fire('Oxide task output\r\n');
                setTimeout(()=>close.fire(0),100);
            },
            close(){status.closed=true;}
        })));
    task.presentationOptions={reveal:v.TaskRevealKind.Never,focus:false,close:true};
    disposables.push(writes,close,v.tasks.registerTaskProvider(type,{provideTasks:()=>[task],resolveTask:()=>task}));
    const starts=record(disposables,v.tasks.onDidStartTask,e=>e.execution.task.definition.type);
    const ends=record(disposables,v.tasks.onDidEndTask,e=>e.execution.task.definition.type);
    const list=await v.tasks.fetchTasks({type});
    const provided=list.find(t=>t.name===task.name && t.definition.name==='fixture');
    assert.ok(provided,'registered task returned from workbench');
    const execution=await v.tasks.executeTask(provided);
    assert.equal(execution.task.definition.type,type);
    await eventually('task start, terminal launch and task exit',()=>status.opened && starts.includes(type) && ends.includes(type));
    pass('Task discovery, custom pseudoterminal and task completion without a shell');
}

async function testDebugger({root,pass,disposables,metrics}) {
    const v=vscode, type='oxide-probe';
    const output=new v.EventEmitter();
    const requests=[];
    let next=1;
    const event=(name,body={})=>output.fire({seq:next++,type:'event',event:name,body});
    const adapter={
        onDidSendMessage:output.event,
        handleMessage(message) {
            if(message.type!=='request') return;
            requests.push(message.command);
            let body={};
            switch(message.command) {
                case 'initialize':body={supportsConfigurationDoneRequest:true}; break;
                case 'threads':body={threads:[{id:1,name:'Main'}]};break;
                case 'setBreakpoints':
                    body={breakpoints:(message.arguments.breakpoints || []).map(b=>({verified:true,line:b.line}))};
                    break;
                case 'oxideEcho':body={echo:message.arguments.text};break;
            }
            output.fire({seq:next++,type:'response',request_seq:message.seq,success:true,command:message.command,body});
            if (message.command==='launch') event('initialized');
            if (message.command==='disconnect') event('terminated');
        },
        dispose(){output.dispose();}
    };
    const breakpoint=new v.SourceBreakpoint(new v.Location(v.Uri.joinPath(root,'greeting.txt'),new v.Position(0,0)));
    const bpEvents=record(disposables,v.debug.onDidChangeBreakpoints,e=>e.added.map(b=>b.id));
    v.debug.addBreakpoints([breakpoint]);
    await eventually('breakpoint addition',()=>bpEvents.flat().includes(breakpoint.id));
    const starts=record(disposables,v.debug.onDidStartDebugSession);
    const ends=record(disposables,v.debug.onDidTerminateDebugSession,s=>s.id);
    let resolved=false;
    disposables.push(
        v.debug.registerDebugConfigurationProvider(type,{
            resolveDebugConfiguration(folder,configuration){resolved=true;return configuration;}
        }),
        v.debug.registerDebugAdapterDescriptorFactory(type,{
            createDebugAdapterDescriptor(){return new v.DebugAdapterInlineImplementation(adapter);}
        })
    );
    let session;
    try {
        assert.ok(await v.debug.startDebugging(v.workspace.workspaceFolders[0],{type,name:'Inline fixture',request:'launch'}));
        session=await eventually('inline debug session',()=>starts.find(s=>s.type===type));
        const result=await session.customRequest('oxideEcho',{text:'hello'});
        assert.equal(result.echo,'hello');
        assert.equal(resolved,true);
        await eventually('DAP configuration',()=>requests.includes('configurationDone'));
        await v.debug.stopDebugging(session);
        await eventually('DAP shutdown',()=>ends.includes(session.id));
        session=undefined;
        assert.ok(requests.includes('initialize') && requests.includes('launch') && requests.includes('disconnect'));
        metrics.debugRequests=requests;
    } finally {
        if (session) await v.debug.stopDebugging(session);
        v.debug.removeBreakpoints([breakpoint]);
        output.dispose();
    }
    pass('Inline debug adapter, breakpoints, launch, custom request and shutdown');
}

