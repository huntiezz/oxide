//! Coordinate native language requests with the exact editor state they came from.
use super::*;
use lsp::{EditAction,Provider,ProviderRequest,ProviderResult,Target};

struct Origin {
    path: PathBuf,
    ix: usize,
    version: u64,
    anchor: usize,
    head: usize,
    id: u64,
    action: Action,
}
impl Origin {
    fn valid(&self,app:&App)->bool {
        let d=app.doc();
        app.current()==self.ix && d.path.as_ref()==Some(&self.path) &&
            d.b.revision==self.version && d.b.primary().anchor==self.anchor &&
            d.b.primary().head==self.head && !app.welcome && app.multiple.is_none() &&
            app.extensions.selected.is_none()
    }
}
enum Mode{
    Rename,
    Locations(Vec<Target>),
    Fixes(Vec<EditAction>),
}
#[derive(Default)]
pub(super) struct State{
    pub(super) serial:u64,
    pub(super) indent_mode: Option<bool>,
    origin:Option<Origin>,
    mode:Option<Mode>,
    query:String,
    index:usize,
    focus:bool,
    started:Option<Instant>,
}
impl State {
    pub fn modal(&self)->bool { self.mode.is_some() }
    pub(super) fn busy(&self)->bool {self.modal() || self.started.is_some()}
    fn open(&mut self,mode:Mode,query:String){
        self.query=query;
        self.index=0;
        self.mode=Some(mode);
        self.focus=true;
        self.started=None;
    }
}
fn operation(action:Action)->Option<&'static str>{
    use Action::*;
    Some(match action{
        Declaration=>"declaration",
        TypeDefinition=>"typeDefinition",
        Implementations=>"implementation",
        References=>"references",
        ProviderSymbols=>"symbols",
        Rename=>"rename",
        QuickFix=>"codeActions",
        FormatSelection=>"formatSelection",
        _=>return None,
    })
}
impl App {
    pub(super) fn provider_command(&mut self,ctx:&Context,action:Action){
        if self.welcome || self.multiple.is_some() {
            self.notice("Open a document to use language features.");
            return;
        }
        let doc=self.doc();
        if doc.path.is_none() || !self.language.supports(&doc.ext) || doc.b.rope.len_bytes()>2*1024*1024 {
            self.provider_fallback(ctx,action,None);
            return;
        }
        self.provider.serial=self.provider.serial.wrapping_add(1);
        let doc=self.doc();
        let cursor=doc.b.primary();
        self.provider.origin=Some(Origin{path:doc.path.clone().unwrap(),ix:self.current(),
            version:doc.b.revision, anchor:cursor.anchor,head:cursor.head,id:self.provider.serial,action});
        if action==Action::Rename {
            let b=&self.doc().b;
            let mut start=b.primary().head;
            let mut end=start;
            let ident=|c:char|c.is_alphanumeric() || c=='_' || c=='$';
            while start>0 && ident(b.rope.char(start-1)) {start-=1;}
            while end<b.len() && ident(b.rope.char(end)) {end+=1;}
            self.provider.open(Mode::Rename,b.rope.slice(start..end).to_string());
        } else {
            self.send_provider(ctx,None);
        }
    }
    fn provider_fallback(&mut self,ctx:&Context,action:Action,error:Option<String>){
        if let Some(op)=operation(action) && self.extension_provider(op,self.doc().b.primary().head) {return;}
        if action==Action::ProviderSymbols {self.action(ctx,Action::Symbol);}
        else if let Some(error)=error {self.notice(error);}
        else if !self.trusted {self.trust_dialog=true;}
        else{self.notice("This command needs a matching language tool or extension.");}
    }
    fn send_provider(&mut self,ctx:&Context,new_name:Option<String>){
        use Action::*;
        self.sync_language(ctx,true);
        let Some(origin)=self.provider.origin.as_ref().filter(|o|o.valid(self)) else {return;};
        let b=&self.doc().b;
        let kind=match origin.action {
            Declaration=>Provider::Declaration,
            TypeDefinition=>Provider::TypeDefinition,
            Implementations=>Provider::Implementation,
            References=>Provider::References,
            ProviderSymbols=>Provider::DocumentSymbols,
            Rename=>Provider::Rename(new_name.unwrap_or_default()),
            QuickFix=>Provider::QuickFix,
            FormatSelection=>Provider::FormatSelection{tab:b.tab_size,spaces:b.spaces},
            _=>return,
        };
        let cursor=b.primary();
        let (start,end)=if matches!(origin.action,QuickFix | FormatSelection){
            (cursor.start(),cursor.end())
        }else{ (cursor.head,cursor.head) };
        let (line,column)=b.row_col(start);
        let (end_line,end_column)=b.row_col(end);
        let req=ProviderRequest{id:origin.id,kind,line,column,end_line,end_column,trusted:self.trusted_file()};
        if let Some(client)=&mut self.language.client{
            client.provider(&origin.path,req);
            self.provider.started=Some(Instant::now());
            ctx.request_repaint_after(Duration::from_secs(12));
        }else{
            self.notice("Language service stopped.");
        }
    }
    pub(super) fn provider_response(&mut self,path:PathBuf,id:u64,result:ProviderResult){
        if let Some(ix)=self.docs.iter().position(|d|d.navigation.pending(id)) {
            let doc=&mut self.docs[ix];
            doc.navigation.answer(id,&path,doc.path.as_deref(),doc.b.revision,result);
            return;
        }
        let Some(origin)=self.provider.origin.as_ref() else{return;};
        if id!=origin.id || path!=origin.path || !origin.valid(self) {return;}
        self.provider.started=None;
        match result {
            ProviderResult::Locations(mut results)=>{
                if results.is_empty(){ self.notice("No matching symbols found."); }
                else if results.len()==1 && origin.action!=Action::ProviderSymbols {
                    self.go_to_target(&results.remove(0));
                }else{self.provider.open(Mode::Locations(results),String::new());}
            }
            ProviderResult::Actions(mut results)=>{
                if results.is_empty(){self.notice("No edits are available here.");}
                else if results.len()==1 && origin.action!=Action::QuickFix {
                    self.apply_provider_edits(results.remove(0));
                }else{self.provider.open(Mode::Fixes(results),String::new());}
            }
            ProviderResult::Error(error)=>{
                if let Some(op)=operation(origin.action) && self.extension_provider(op,self.doc().b.primary().head) {return;}
                self.notice(error);
            }
        }
    }
    fn go_to_target(&mut self,target:&Target){
        if target.path!=self.doc().path.clone().unwrap_or_default() &&
            !self.docs.iter().any(|d| d.path.as_ref()==Some(&target.path)) &&
            (!self.trusted_file() || !contained(&self.project,&target.path)) {
            self.notice("The target is outside the trusted workspace.");
            return;
        }
        self.remember();
        self.open(target.path.clone());
        if self.doc().path.as_deref()==Some(target.path.as_path()) {
            self.doc_mut().go(target.line,target.column);
            if target.line==target.end_line && target.end_column>target.column {
                let b=&mut self.doc_mut().b;
                b.set_cursor(b.pos(target.line.min(b.lines()-1),target.end_column),true);
            }
        }
    }
    fn apply_provider_edits(&mut self,action:EditAction){
        if let Err(message)=self.stage_edits(action) { self.notice(message); }
    }
    fn stage_edits(&mut self,action:EditAction)->Result<(),String>{
        if action.files.is_empty() || action.files.len()>256 {return Err("Invalid workspace edit size.".into());}
        let mut budget=32*1024*1024usize;
        let mut seen=HashSet::new();
        let mut pending=Vec::new();
        for f in action.files {
            let f:lsp::FileEdit=f;
            budget=budget.checked_sub(f.before.len().saturating_add(f.after.len())).ok_or("Edit exceeds the workspace limit.")?;
            let ix=self.docs.iter().position(|d|d.path.as_deref()==Some(f.path.as_path()));
            if ix!=Some(self.current()) && (!self.trusted_file() || !contained(&self.project,&f.path)){
                return Err("Workspace edits must stay inside the trusted folder.".into());
            }
            if f.before.len()>2*1024*1024 || f.after.len()>2*1024*1024 || f.after.contains('\0') ||
                !seen.insert(f.path.canonicalize().map_err(|e|e.to_string())?) {
                return Err("Invalid or conflicting language service edits.".into());
            }
            let mut fresh=None;
            let d=if let Some(ix)=ix {&self.docs[ix]}else{
                fresh=Some(Doc::open(&f.path).map_err(|e|e.to_string())?);
                fresh.as_ref().unwrap()
            };
            if d.b.read_only || d.b.rope!=f.before.as_str() {
                return Err(format!("{} changed before the operation finished. Run it again.",d.title));
            }
            if f.before!=f.after { pending.push((ix,fresh,f.after)); }
        }
        let count=pending.len();
        for (ix,doc,text) in pending {
            let ix=ix.unwrap_or_else(|| {self.docs.push(doc.unwrap()); self.docs.len()-1});
            let d=&mut self.docs[ix];
            let (row,col)=d.b.row_col(d.b.primary().head);
            d.b.replace_range(0,d.b.len(),&text);
            d.go(row,col);
            d.listed=true;
        }
        self.snippet=None;
        self.suggest=Default::default();
        self.notice(format!("{} · {count} changed files",action.title));
        Ok(())
    }
    pub(super) fn provider_picker(&mut self,ctx:&Context) {
        if self.provider.started.is_some_and(|t|t.elapsed()>Duration::from_secs(12)) {
            self.provider.started=None;
            self.provider.origin=None;
            self.notice("Language service took too long to respond.");
        }
        if self.provider.mode.is_none(){return;}
        let Some(origin)=self.provider.origin.as_ref().filter(|o|o.valid(self)) else{
            self.provider.mode=None;
            return;
        };
        let mut accept=None;
        let mut cancel=false;
        let title=origin.action.info().0;
        let state=&mut self.provider;
        let mode=state.mode.as_ref().unwrap();
        let response=egui::Modal::new(Id::new("language-picker")).show(ctx,|ui|{
            ui.set_width(ctx.content_rect().width().min(548.)-32.);
            ui.spacing_mut().item_spacing=vec2(4.,4.);
            ui.label(RichText::new(title).font(style::semibold(13.)));
            let resp=ui.add(TextEdit::singleline(&mut state.query).desired_width(f32::INFINITY).hint_text("Type to filter"));
            if std::mem::take(&mut state.focus) {
                resp.request_focus();
                if let Some(mut text)=TextEdit::load_state(ctx,resp.id) {
                    text.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0),egui::text::CCursor::new(state.query.chars().count()))));
                    text.store(ctx,resp.id);
                }
            }
            if resp.changed(){state.index=0;}
            let key=|key|ctx.input(|i|i.key_pressed(key));
            cancel=key(Key::Escape);
            let enter=key(Key::Enter);
            if matches!(mode,Mode::Rename){
                ui.horizontal(|ui|{
                    ui.weak("Enter to rename · Escape to cancel");
                    if (ui.button("Rename").clicked() || enter) && !state.query.trim().is_empty(){accept=Some(0);}
                });
                return;
            }
            let query=state.query.to_lowercase();
            let list:Vec<_>=match mode{
                Mode::Locations(targets)=>targets.iter().enumerate().map(|(i,t)|{
                    let path=self.project.relative_path(&t.path);
                    (i, format!("{}   {}:{}:{}",t.label,path.display(),t.line+1,t.column+1),t.kind)
                }).collect(),
                Mode::Fixes(edits)=>edits.iter().enumerate().map(|(i,e)|(i,e.title.clone(),0)).collect(),
                _=>unreachable!(),
            };
            let rows:Vec<_>=list.iter().filter(|(_,name,_)|name.to_lowercase().contains(&query)).collect();
            let down=key(Key::ArrowDown);
            let up=key(Key::ArrowUp);
            if down {state.index=(state.index+1).min(rows.len().saturating_sub(1));}
            if up {state.index=state.index.saturating_sub(1);}
            if rows.is_empty(){ui.weak("No results");}
            ScrollArea::vertical().max_height((ctx.content_rect().height()-190.).clamp(90.,380.)).show(ui,|ui|{
                for (n,(ix,label,kind)) in rows.into_iter().enumerate(){
                    let current=n==state.index;
                    let prefix=if *kind>0 {style::symbol(*kind).0}else{""};
                    let row=ui.add(Button::selectable(current,format!("{prefix}  {label}")).truncate().min_size(vec2(ui.available_width(),24.)));
                    if current && (up || down){row.scroll_to_me(None);}
                    if row.clicked() || (enter && current){accept=Some(*ix);}
                }
            });
        });
        if accept.is_some() || cancel || response.should_close(){
            let mode=self.provider.mode.take();
            clear_focus(ctx);
            if let Some(ix)=accept {
                match mode.unwrap(){
                    Mode::Rename=>self.send_provider(ctx,Some(self.provider.query.trim().to_owned())),
                    Mode::Locations(targets)=>self.go_to_target(&targets[ix]),
                    Mode::Fixes(mut edits)=>self.apply_provider_edits(edits.remove(ix)),
                }
            }
        }
    }
}
fn contained(project:&Project,target:&Path)->bool{
    target.is_absolute() && target.is_file() && project.contains(target)
}
