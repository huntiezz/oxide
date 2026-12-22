use super::super::tests::Workbench;
use super::*;
fn sample() -> Value {
    json!({"action":"snapshot","seq":5,"threads":[
        {"key":7,"controller":"Review","resource":"src/lib.rs","filename":"lib.rs","start":3,"end":5,"state":0,"count":2,
         "comments":[{"key":11,"body":"Please add an example","author":"Ari","timestamp":30},
                     {"key":12,"body":"Added a test","author":"Robin","timestamp":60}]},
        {"key":8,"controller":"Review","resource":"src/lib.rs","filename":"lib.rs","start":1,"end":1,"state":1,"count":1,
         "comments":[{"key":13,"body":"Resolved","author":"Kai","timestamp":40}]},
        {"key":9,"controller":"Review","resource":"main.rs","filename":"main.rs","count":1,
         "comments":[{"key":14,"body":"Final suggestion","author":"Devon","timestamp":50}]}
    ]})
}
#[test]
fn comment_groups_filter_by_author_replies_resolution_sort_and_generation() {
    let mut state = State::default();
    state.receive(&sample());
    assert!(state.groups.is_empty());
    state.watching = true;
    state.receive(&sample());
    assert_eq!(state.groups.len(), 2);
    assert_eq!(state.groups[1].rows, [1, 0]);
    assert_eq!(state.threads[0].location(), "[Ln 3-5]");
    state.ui.filter.recent = true;
    state.rebuild();
    assert_eq!(state.groups[0].rows, [0, 1]);
    state.ui.filter.text = "Robin".into();
    state.rebuild();
    assert_eq!(state.groups.len(), 1);
    assert_eq!(state.groups[0].rows, [0]);
    state.ui.filter.text = "!example".into();
    state.rebuild();
    assert_eq!(state.groups.len(), 2);
    state.ui.filter.hide_resolved = true;
    state.rebuild();
    assert_eq!(state.groups.len(), 1);
    assert_eq!(state.groups[0].rows, [2]);
    state.receive(&json!({"action":"snapshot","seq":4,"threads":[]}));
    assert_eq!(state.threads.len(), 3);
    state.receive(&json!({"action":"snapshot","seq":6,"threads":[{"key":9},{"key":9}]}));
    assert_eq!(state.threads.len(), 3);
    state.receive(&json!({"action":"snapshot","seq":7,"threads":[]}));
    assert!(state.groups.is_empty());
}

fn provider(root: &Path) -> Value {
    if let Some(dir) = std::env::var_os("OXIDE_COMMENT_SAMPLE") {
        let dir = PathBuf::from(dir);
        assert!(
            dir.join("out/extension.js").is_file(),
            "Build the pinned sample first"
        );
        return json!({"id":"vscode-samples.vscode-comment-api-example","dir":dir});
    }
    let dir = root.join("provider");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("package.json"),json!({
        "publisher":"fixture","name":"comments","version":"1.0.0","main":"./main.cjs","activationEvents":["*"],
        "contributes":{
            "commands":[{"command":"fixture.create","title":"Create Note","enablement":"!commentIsEmpty"},{"command":"fixture.reply","title":"Reply","enablement":"!commentIsEmpty"}],
            "menus":{"comments/commentThread/context":[
                {"command":"fixture.create","when":"commentThreadIsEmpty"},
                {"command":"fixture.reply","when":"!commentThreadIsEmpty"}
            ]}
        }
    }).to_string()).unwrap();
    fs::write(dir.join("main.cjs"),r#"
const v=require('vscode');
exports.activate=()=>{
    const controller=v.comments.createCommentController('review','Fixture Review');
    controller.commentingRangeProvider={provideCommentingRanges:()=>[new v.Range(0,0,0,0)]};
    for (const id of ['fixture.create','fixture.reply']) {
        v.commands.registerCommand(id,({thread,text})=>{
            thread.comments=[...thread.comments,{author:{name:'vscode'},body:text,mode:v.CommentMode.Preview}];
        });
    }
};
"#).unwrap();
    json!({"id":"fixture.comments","dir":dir})
}

#[test]
#[ignore = "Uses a local Node.js host with a disposable or explicitly specified sample extension"]
fn native_comments_live_host_new_thread_reply_filter_geometry_and_keyboard() {
    let mut w = Workbench::new();
    let root = w._tmp.path();
    let package = provider(root);
    w.app.has_folder = true;
    w.app.welcome = false;
    w.app
        .extensions
        .start_test_host(&w.ctx, root, &root.join("storage"), vec![package]);
    w.app.sync_extensions();
    w.until(|a| a.extensions.ready && a.extensions.views.comments.can_add);
    assert!(!w.app.comments_visible());
    w.until(|a| {
        a.comment_gutter(a.current()).and_then(|g| g.marker(0)) == Some(CommentMarker::Add)
    });
    w.app.comment_gutter_click(&w.ctx, w.app.current(), 0, 0);
    w.until(|a| {
        a.extensions
            .views
            .comments
            .threads
            .first()
            .is_some_and(|t| t.temporary)
    });
    assert_eq!(w.app.panel.tab, PanelTab::Comments);
    w.label("Create Note");
    let key = w.app.extensions.views.comments.threads[0].key;
    assert!(w.ctx.memory(|m| m.has_focus(input_id(key, 0))));
    w.frame(vec![Event::Text("Add a regression test".into())]);
    w.key(Key::Enter, Modifiers::COMMAND);
    w.until(|a| {
        a.extensions
            .views
            .comments
            .threads
            .first()
            .is_some_and(|t| t.count == 1)
    });
    w.click("Write a reply");
    assert!(w.ctx.memory(|m| m.has_focus(input_id(key, 0))));
    w.frame(vec![Event::Text("Covered now".into())]);
    assert_eq!(
        &w.app.extensions.views.comments.ui.drafts[&(key, 0)],
        "Covered now"
    );
    let reply = w.label("Reply");
    assert!(
        reply.y < 760.,
        "Reply button below visible panel at {reply:?}"
    );
    w.click("Reply");
    w.until(|a| {
        a.extensions
            .views
            .comments
            .threads
            .first()
            .is_some_and(|t| t.count == 2)
    });
    let thread = &w.app.extensions.views.comments.threads[0];
    assert_eq!(thread.comments[0].body, "Add a regression test");
    assert_eq!(thread.comments[1].body, "Covered now");
    w.until(|a| {
        a.comment_gutter(a.current()).and_then(|g| g.marker(0)) == Some(CommentMarker::Comment)
    });
    w.ctx.memory_mut(|m| m.request_focus(list_id()));
    w.frame(vec![]);
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.app.extensions.views.comments.ui.open.is_none());
    let first = w.label("Add a regression test");
    let reply = w.label("1 reply");
    assert!(
        (reply.y - first.y - ROW).abs() < 1.5,
        "first {first:?}, reply {reply:?}"
    );
    w.key(Key::Space, Modifiers::NONE);
    w.label("Covered now");
    w.key(Key::F, Modifiers::COMMAND);
    assert!(w.ctx.memory(|m| m.has_focus(filter_id())));
    w.frame(vec![Event::Text("nomatch123".into())]);
    w.label("No comments match the current filters.");
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.app.extensions.views.comments.ui.filter.text.is_empty());
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.ctx.memory(|m| m.has_focus(list_id())));
    w.key(Key::ArrowLeft, Modifiers::NONE);
    w.key(Key::ArrowLeft, Modifiers::NONE);
    w.key(Key::ArrowLeft, Modifiers::NONE);
    assert_eq!(w.app.extensions.views.comments.ui.folded.len(), 1);
    w.key(Key::ArrowRight, Modifiers::NONE);
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::F10, Modifiers::SHIFT);
    w.click("Show Conversation");
    w.label("Covered now");
    w.click("Problems");
    w.until(|a| !a.extensions.views.comments.watching);
    assert!(w.app.extensions.views.comments.threads.is_empty());
    w.app.comment_gutter_click(&w.ctx, w.app.current(), 0, 0);
    w.until(|a| {
        a.extensions.views.comments.watching && a.extensions.views.comments.ui.open == Some(key)
    });
    assert_eq!(w.app.doc().b.text(), "let a = 1;");
    w.app.extensions.stop();
    assert!(!w.app.comments_visible());
}
