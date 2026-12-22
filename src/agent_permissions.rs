//! Per-request file previews and explicit permission decisions for ACP.
use super::*;
use std::io::Write;
use acp::Permission;
type Result<T>=std::result::Result<T,String>;
const LIMIT:usize=2*1024*1024;

pub(super) struct Review {
    id:Value,
    target:Option<PathBuf>,
    payload:Request,
}
enum Request {
    Tool,
    Read(String),
    Write{before:Option<String>,proposed:String,comparison:Box<diff::Diff>},
}
fn path_in(project:&Project,req:&Permission)->Result<PathBuf>{
    let p=req.path().filter(|p|p.is_absolute()).ok_or("Expected an absolute workspace file path.")?;
    if !project.contains(&p){return Err("The file is outside the trusted workspace.".into());}
    if p.symlink_metadata().is_ok_and(|m|!m.is_file()) || !p.parent().is_some_and(Path::is_dir) {
        return Err("Choose a regular file in an existing workspace directory.".into());
    }
    if p.exists() && p.metadata().map_or(true,|m|m.len()>LIMIT as u64){
        return Err("File is too large to review (limit 2 MiB).".into());
    }
    Ok(p)
}
fn slice(text:&str,params:&Value)->Result<String>{
    let natural=|key:&str,default:usize|->Result<usize>{
        if params[key].is_null(){return Ok(default);}
        params[key].as_u64().and_then(|n|usize::try_from(n).ok()).filter(|n|*n>0)
            .ok_or_else(||format!("Invalid {key}."))
    };
    let start=natural("line",1)?;
    let limit=natural("limit",usize::MAX)?;
    Ok(text.split_inclusive('\n').skip(start-1).take(limit).collect())
}
fn opened<'a>(docs:&'a [Doc],path:&Path)->Option<(usize,&'a Doc)>{
    let canonical=path.canonicalize().ok();
    docs.iter().enumerate().find(|(_,d)|d.path.as_ref().is_some_and(|p|p==path ||
        canonical.as_ref().is_some_and(|c|p.canonicalize().is_ok_and(|v|v==*c))))
}
fn state(path:&Path,docs:&[Doc])->Result<Option<String>>{
    let disk=match fs::read_to_string(path){
        Ok(text) if text.len()<=LIMIT && !text.contains('\0')=>Some(text),
        Ok(_)=>return Err("Choose a UTF-8 text file up to 2 MiB.".into()),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound && path.symlink_metadata().is_err()=>None,
        Err(e)=>return Err(e.to_string()),
    };
    if let Some((_,d))=opened(docs,path)
        && (d.dirty() || d.b.read_only || disk.as_deref()!=Some(&d.b.encoded())) {
        return Err("The editor has unsaved changes, is read-only, or differs from disk. Resolve this first.".into());
    }
    Ok(disk)
}
impl Review {
    fn new(project:&Project,docs:&[Doc],req:&Permission)->Result<Self>{
        let id=req.id.clone();
        if req.method=="session/request_permission"{
            return Ok(Self{id,target:None,payload:Request::Tool});
        }
        let path=path_in(project,req)?;
        let payload=match req.method.as_str(){
            "fs/read_text_file"=>{
                let text=if let Some((_,d))=opened(docs,&path){
                    if d.b.rope.len_bytes()>LIMIT{return Err("Buffer exceeds 2 MiB.".into());}
                    d.b.text()
                }else{fs::read_to_string(&path).map_err(|e|e.to_string())?};
                if text.contains('\0') || text.len()>LIMIT{return Err("Choose a UTF-8 text file up to 2 MiB.".into());}
                Request::Read(slice(&text,&req.params)?)
            }
            "fs/write_text_file"=>{
                let before=state(&path,docs)?;
                let proposed=req.params["content"].as_str().filter(|s|s.len()<=LIMIT && !s.contains('\0'))
                    .ok_or("Changed text exceeds 2 MiB or is not valid UTF-8 text.")?.to_owned();
                let doc=Doc::new(name(&path),&proposed,Some(path.clone()));
                let disk=Doc::new(name(&path),before.as_deref().unwrap_or_default(),Some(path.clone()));
                let comparison=Box::new(diff::Diff::compare(&doc,disk)?);
                Request::Write{before,proposed,comparison}
            }
            _=>return Err("Unsupported request.".into()),
        };
        Ok(Self{id,target:Some(path),payload})
    }
    fn commit(self,app:&mut App,request:&Permission,choice:Option<String>)->Result<Value>{
        if request.id!=self.id || !app.trusted{return Err("Agent request expired.".into());}
        if let Some(target)=&self.target && path_in(&app.project,request)?!=*target{return Err("The file path changed.".into());}
        match self.payload{
            Request::Tool=>{
                let Some(choice)=choice.filter(|v|request.options().iter().any(|e|&e.id==v))else{return Ok(cancelled());};
                Ok(json!({"outcome":{"outcome":"selected","optionId":choice}}))
            }
            Request::Read(text)=>Ok(json!({"content":text})),
            Request::Write{before,proposed,..}=>{
                let path=self.target.ok_or("Missing path.")?;
                if state(&path,&app.docs)?!=before{return Err("File changed during review. Request a new preview.".into());}
                let content=buffer::Buffer::new(&proposed);
                if let Some(before)=before {
                    let mut doc=Doc::new(name(&path),&before,Some(path.clone()));
                    doc.b.replace_range(0,doc.b.len(),&content.text());
                    doc.b.bom=content.bom;doc.b.crlf=content.crlf;
                    doc.write(&path,false).map_err(|e|e.to_string())?;
                }else{
                    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing parent.")?).map_err(|e|e.to_string())?;
                    tmp.write_all(content.encoded().as_bytes()).and_then(|_|tmp.as_file().sync_all()).map_err(|e|e.to_string())?;
                    tmp.persist_noclobber(&path).map_err(|e|e.error.to_string())?;
                }
                if let Some((index,_))=opened(&app.docs,&path){
                    let d=&mut app.docs[index];
                    let cursor=d.b.primary().head;
                    d.b.replace_range(0,d.b.len(),&content.text());
                    d.b.bom=content.bom;d.b.crlf=content.crlf;
                    d.b.set_cursor(cursor.min(d.b.len()),false);
                    d.accept_saved();
                }
                app.project.refresh();
                app.sync_extensions();
                app.extensions.saved(&path);
                app.notice(format!("Applied changes to {}",name(&path)));
                Ok(json!({}))
            }
        }
    }
}
fn cancelled()->Value{ json!({"outcome":{"outcome":"cancelled"}}) }
pub(super) fn clean(raw:&str)->String{
    raw.chars().flat_map(|ch|match ch {
        '\n'|'\t'=>ch.to_string(),
        '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'=>ch.escape_unicode().to_string(),
        c if c.is_control()=>c.escape_unicode().to_string(),
        c=>c.to_string(),
    }.chars().collect::<Vec<_>>()).collect()
}
fn preview(ui:&mut Ui,body:&str,height:f32){
    let mut text=body;
    egui::ScrollArea::both().max_height(height).show(ui,|ui|{
        ui.add(TextEdit::multiline(&mut text).font(TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(1));
    });
}
impl App{
    pub(super) fn agent_permission(&mut self,ctx:&Context) {
        let hub=&mut self.agents;
        let Some(client)=&mut hub.client else{return;};
        let Some(req)=client.permissions.front()else{hub.review=None;return;};
        if hub.review.as_ref().is_none_or(|r|r.id!=req.id) {
            match Review::new(&self.project,&self.docs,req) {
                Ok(review)=>hub.review=Some(review),
                Err(e)=>{
                    hub.problem=e.clone();
                    let _=client.answer(&req.id,Err(e));
                    client.permissions.pop_front();
                    return;
                }
            }
        }
        let review=hub.review.as_mut().unwrap();
        let mut accept=false;let mut cancel=false;let mut selection=None;
        let modal=egui::Modal::new(Id::new("agent-permission")).show(ctx,|ui|{
            let width=if matches!(review.payload,Request::Write{..}){810.}else{565.};
            let height=(ctx.content_rect().height()-250.).clamp(115.,530.);
            ui.set_width((ctx.content_rect().width()-60.).min(width).max(170.));
            ui.spacing_mut().item_spacing.y=9.;
            ui.weak(clean(&client.agent));
            ui.label(RichText::new(clean(&req.title())).font(semibold(17.)));
            if let Some(p)=&review.target{ui.monospace(clean(&p.display().to_string()));}
            ui.separator();
            match &mut review.payload{
                Request::Tool=>{
                    let raw=serde_json::to_string_pretty(&req.params["toolCall"]).unwrap_or_default();
                    preview(ui,&clean(&raw),height);
                }
                Request::Read(text)=>{
                    ui.label("The following text will be sent to this agent, including unsaved edits.");
                    preview(ui,text,height);
                }
                Request::Write{comparison,..}=>{
                    ui.label("Accepting writes these changes to disk.");
                    ui.allocate_ui_with_layout(vec2(ui.available_width(),height),Layout::top_down(Align::Min),|ui|{
                        cancel=comparison.show(ui);
                    });
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui|{
                if ui.button("Cancel").clicked(){cancel=true;}
                if matches!(review.payload,Request::Tool){
                    for option in req.options(){
                        if ui.button(clean(&option.name)).clicked(){accept=true;selection=Some(option.id);}
                    }
                }else if button(ui,if matches!(review.payload,Request::Read(_)){"Send Once"}else{"Apply and Save"}){
                    accept=true;
                }
            });
        });
        cancel|=modal.should_close();
        if !cancel && !accept{return;}
        let req=client.permissions.pop_front().unwrap();
        let review=hub.review.take().unwrap();
        let answer=if cancel{
            if req.method=="session/request_permission"{Ok(cancelled())}else{Err("User declined.".into())}
        }else{review.commit(self,&req,selection)};
        if !cancel && let Err(e)=&answer{self.agents.problem=e.clone();}
        if let Some(client)=&self.agents.client && let Err(e)=client.answer(&req.id,answer){self.agents.problem=e;}
        clear_focus(ctx);
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn request(path:&Path,method:&str,content:&str)->Permission{
        Permission{id:json!(3),method:method.into(),params:json!({"content":content,"path":path,"sessionId":"fixture"})}
    }
    fn fixture()->(tempfile::TempDir,App,PathBuf){
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("hello.rs");
        fs::write(&path,"let x = 1;\r\n").unwrap();
        let mut app=App::new(&Context::default(),dir.path().to_owned(),vec![path.clone()],None);
        app.trusted=true;
        (dir,app,path)
    }
    #[test]
    fn read_requires_scoped_path_and_returns_only_approved_snapshot(){
        let (_dir,mut app,path)=fixture();
        app.doc_mut().b.insert("start\n");
        let mut req=request(&path,"fs/read_text_file","");
        req.params["line"]=json!(2);req.params["limit"]=json!(1);
        let review=Review::new(&app.project,&app.docs,&req).unwrap();
        app.doc_mut().b.insert("private!");
        assert_eq!(review.commit(&mut app,&req,None).unwrap(),json!({"content":"let x = 1;\n"}));
        let outside=tempfile::tempdir().unwrap();
        let path=outside.path().join("out");
        fs::write(&path,"private").unwrap();
        assert!(Review::new(&app.project,&app.docs,&request(&path,"fs/read_text_file","")).is_err());
        assert!(slice("x",&json!({"line":0})).is_err());
    }
    #[test]
    fn write_declines_dirty_stale_or_untrusted_documents(){
        let (_dir,mut app,path)=fixture();
        let req=request(&path,"fs/write_text_file","let x = 3;\n");
        let review=Review::new(&app.project,&app.docs,&req).unwrap();
        app.trusted=false;
        assert!(review.commit(&mut app,&req,None).is_err());
        app.trusted=true;
        let review=Review::new(&app.project,&app.docs,&req).unwrap();
        fs::write(&path,"external").unwrap();
        assert!(review.commit(&mut app,&req,None).is_err());
        assert!(Review::new(&app.project,&app.docs,&req).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(),"external");
        fs::write(&path,"let x = 1;\r\n").unwrap();
        app.doc_mut().b.insert("x");
        assert!(Review::new(&app.project,&app.docs,&req).is_err());
    }
    #[test]
    fn accepting_a_write_preserves_undo_and_save_baseline(){
        let (_dir,mut app,path)=fixture();
        let after="let value = 2;\r\n";
        let req=request(&path,"fs/write_text_file",after);
        let review=Review::new(&app.project,&app.docs,&req).unwrap();
        assert_ne!(fs::read_to_string(&path).unwrap(),after);
        review.commit(&mut app,&req,None).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(),after);
        assert_eq!(app.doc().b.encoded(),after);
        assert!(!app.doc().dirty());
        app.doc_mut().b.undo();
        assert_eq!(app.doc().b.encoded(),"let x = 1;\r\n");
        assert!(app.doc().dirty());
        app.doc_mut().write(&path,false).unwrap();
    }
    #[test]
    fn new_file_never_overwrites_a_concurrent_create(){
        let (_dir,mut app,_path)=fixture();
        let path=app.project.root.join("new.txt");
        let req=request(&path,"fs/write_text_file","new content");
        let review=Review::new(&app.project,&app.docs,&req).unwrap();
        fs::write(&path,"keep me").unwrap();
        assert!(review.commit(&mut app,&req,None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(),"keep me");
        let path=app.project.root.join("added.txt");
        let req=request(&path,"fs/write_text_file","text");
        Review::new(&app.project,&app.docs,&req).unwrap().commit(&mut app,&req,None).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(),"text");
    }
    #[test]
    fn tool_approval_cannot_select_an_unoffered_command(){
        let (_dir,mut app,path)=fixture();
        let mut req=request(&path,"session/request_permission","");
        req.params["options"]=json!([{"optionId":"once","name":"Allow once"}]);
        let mut review=|choice:&str|Review::new(&app.project,&app.docs,&req).unwrap()
            .commit(&mut app,&req,Some(choice.into())).unwrap();
        assert_eq!(review("always"),cancelled());
        assert_eq!(review("once")["outcome"]["optionId"],"once");
    }
}
