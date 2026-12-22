use super::tests::fixture;
use super::*;

#[test]
fn same_document_group_sync_preserves_utf16_selection_and_rejects_stale_targets(){
    let (_dir,_ctx,mut app,a,b)=fixture();
    app.has_folder=true;
    let (tx,recv)=mpsc::sync_channel(20);
    let (_send,rx)=mpsc::channel();
    app.extensions.host=Some(Host {tx:Some(tx),rx,child:None,dir:None});
    app.doc_mut().b.insert("🦀 ");
    let version=app.doc().b.revision;
    app.duplicate_group(false);
    app.doc_mut().go(0,0);
    app.sync_extensions();
    let tabs=recv.try_recv().unwrap().0;
    assert_eq!(tabs["tabs"].as_array().unwrap().len(),1);
    assert_eq!(tabs["groups"][0]["tabs"][0]["head"],3);
    assert_eq!(tabs["groups"][1]["tabs"][0]["head"],0);
    assert_eq!(tabs["activeGroup"],2);
    assert_eq!(recv.try_recv().unwrap().0["document"]["group"],2);
    app.apply_extension_selection(&json!({"path":a,"group":1,"version":version,"anchor":0,"head":2}));
    assert_eq!(app.doc().b.primary().head,0);
    app.focus_group(false);
    assert_eq!(app.doc().b.primary().head,1);
    app.sync_extensions();
    assert_eq!(recv.try_recv().unwrap().0["activeGroup"],1);
    assert_eq!(recv.try_recv().unwrap().0["document"]["head"],2);
    app.doc_mut().go(0,0);
    app.sync_extensions();
    while recv.try_recv().is_ok(){}
    app.focus_group(true);
    app.sync_extensions();
    assert_eq!(recv.try_recv().unwrap().0["activeGroup"],2);
    assert_eq!(recv.try_recv().unwrap().0["document"]["group"],2);
    assert!(app.host_document(&json!({"path":b,"action":"open","viewColumn":1,"preserveFocus":true})).unwrap());
    assert_eq!(app.doc().path.as_deref(),Some(a.as_path()));
    let edit=json!({"path":a,"version":version,"group":1,"edits":[{"start":0,"end":2,"text":"oops"}]});
    assert_eq!(app.apply_host_request("edit",&edit).unwrap(),false);
    assert!(app.doc().b.text().starts_with("🦀 "));
    let edit=json!({"path":b,"version":0,"group":1,"edits":[{"start":0,"end":2,"text":"//ok"}]});
    assert_eq!(app.apply_host_request("edit",&edit).unwrap(),true);
    assert_eq!(app.doc().path.as_deref(),Some(a.as_path()));
    assert!(app.docs[app.active].b.text().starts_with("//ok"));
}

#[test]
#[ignore="requires installed Node.js"]
fn real_host_split_groups_share_one_document_and_keep_focus(){
    let (dir,ctx,mut app,_a,_b)=fixture();
    let demo=dir.path().join("tab-probe");
    fs::create_dir(&demo).unwrap();
    fs::write(demo.join("package.json"),json!({"name":"tabs","publisher":"oxide",
        "version":"1.0.0","engines":{"vscode":"^1.100.0"},"main":"./extension.cjs",
        "activationEvents":["onStartupFinished"],"contributes":{"commands":[{"command":"oxide.tabs","title":"Tabs"}]}
    }).to_string()).unwrap();
    fs::write(demo.join("extension.cjs"),r#"
const v=require("vscode"),assert=require("node:assert/strict");
exports.activate=c=>c.subscriptions.push(v.commands.registerCommand('oxide.tabs',async()=>{
    try {
        const first=v.window.activeTextEditor;
        const second=await v.window.showTextDocument(first.document,{
            viewColumn:v.ViewColumn.Beside,preserveFocus:true,selection:new v.Range(0,6,0,7)
        });
        assert.notEqual(first,second);
        assert.equal(second.document,first.document);
        assert.equal(v.window.activeTextEditor,first);
        assert.equal(second.viewColumn,2);
        assert.equal(v.window.tabGroups.all.length,2);
        assert.equal(v.window.visibleTextEditors.length,2);
        assert.equal(v.window.tabGroups.activeTabGroup.viewColumn,1);
        assert.equal(second.selection.active.character,7);
        assert.equal(first.selection.active.character,0);
        const ok=await second.edit(edit=>edit.replace(new v.Range(0,6,0,7),'modified'));
        assert.ok(ok);
        assert.match(first.document.getText(),/modified/);
        assert.equal(v.window.activeTextEditor,first);
        const [left,right]=v.window.tabGroups.all;
        assert.notEqual(left.activeTab,right.activeTab);
        assert.equal(await v.window.tabGroups.close(right.activeTab,true),true);
        assert.equal(v.window.tabGroups.all.length,1);
        assert.equal(v.window.visibleTextEditors.length,1);
        assert.equal(v.window.activeTextEditor,first);
        v.window.showInformationMessage('native-group-tests-passed');
    }catch(e){v.window.showErrorMessage('native-group-failed '+e.message);}
}));
"#).unwrap();
    app.extensions.host=Some(Host::start(&ctx,dir.path(),&dir.path().join("storage"),
        vec![json!({"id":"oxide.tabs","dir":demo})]).unwrap());
    let start=Instant::now();
    let mut sent=false;
    loop {
        app.extension_tick(&ctx);
        if app.extensions.ready && !sent{app.run_extension_command(&ctx,"oxide.tabs");sent=true;}
        if app.notices.iter().any(|s|s.contains("native-group-tests-passed")){break;}
        assert!(!app.notices.iter().any(|s|s.contains("native-group-failed"))
            && start.elapsed()<Duration::from_secs(12),"{:?} / {:?} {}",app.notices,app.second,app.doc().b.text());
        thread::sleep(Duration::from_millis(8));
    }
    assert!(app.second.is_none());
    assert_eq!(app.docs.len(),1);
    assert_eq!(app.doc().b.text(),"const modified = 1;\n");
    assert!(app.doc().dirty());
}

