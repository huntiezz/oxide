//! Navigation for breadcrumbs and cached document symbols.
//! Keep ranges separate from the selection used for Go To Symbol. Providers
//! may answer after a rename, another edit or even after a tab has closed.
use super::*;
use lsp::{Provider,ProviderRequest,ProviderResult,Target};
use std::sync::LazyLock;
use icons as i;
type Point=(usize,usize);

#[derive(Default)]
pub(crate) struct Index {
    pending:Option<(u64,u64)>,
    revision:Option<u64>,
    entries:Vec<Target>,
    current:Option<Point>,
    parents:Vec<usize>,
    fallback:Option<Fallback>,
}

struct Fallback {
    revision:u64,
    line:usize,
    headers:Vec<usize>,
    labels:Vec<Node>,
}

#[derive(Clone,Debug)]
struct Node {
    label:String,
    line:usize,
    column:usize,
    kind:u32,
}

impl From<&Target> for Node {
    fn from(t:&Target)->Self{Self{label:t.label.clone(),line:t.line,column:t.column,kind:t.kind}}
}

impl Index {
    pub(super) fn current_symbols(&self,revision:u64)->Option<&[Target]>{
        (self.revision == Some(revision) && !self.entries.is_empty()).then_some(self.entries.as_slice())
    }
    pub(super) fn pending(&self,id:u64)->bool{self.pending.is_some_and(|(key,_)|key==id)}
    pub(super) fn answer(&mut self,id:u64,path:&Path,source:Option<&Path>,revision:u64,result:ProviderResult){
        if !self.pending(id){return;}
        let Some((_,version))=self.pending.take() else{return};
        if version!=revision || Some(path)!=source{return;}
        self.revision=Some(version);
        self.current=None;
        self.entries.clear();
        self.parents.clear();
        if let ProviderResult::Locations(mut entries)=result {
            entries.retain(|t|t.path==path && !t.label.is_empty());
            entries.sort_by_key(|t|(t.scope.map_or((t.line,t.column),|s|s.0),std::cmp::Reverse(t.scope.map(|s|s.1))));
            self.entries=entries;
        }
    }
    fn ancestors(&mut self,point:Point){
        if self.current==Some(point){return;}
        self.current=Some(point);
        self.parents.clear();
        for (i,t) in self.entries.iter().enumerate(){
            let (start,end)=t.scope.unwrap_or(((t.line,t.column),(t.end_line,t.end_column)));
            if start>point {break;}
            if point<end && self.parents.len()<24 {self.parents.push(i);}
        }
    }
}

// Bounded, local fallback while a service is starting, or when tools are off.
// Only parse the caret line and headers that the folding model already found.
fn local_node(b:&buffer::Buffer,row:usize)->Option<Node>{
    static DECL:LazyLock<regex::Regex>=LazyLock::new(||regex::Regex::new(
        r"^\s*(?:(?:pub(?:\([^)]{1,40}\))?|export|default|final|abstract|async|unsafe|static|protected|private|public|override|local|declare|readonly|open)\s+)*(?:(?P<kind>function\*?|class|interface|enum|trait|def|fn|func|struct|union|impl|namespace|mod|module|type|const|let|var|constructor|get|set)\s+)?(?P<name>[\p{L}_$][\w$]*)(?P<tail>.*)$"
    ).unwrap());
    let line=b.rope.get_line(row)?;
    if line.len_bytes()>1536{return None;}
    let line=line.to_string();
    let m=DECL.captures(line.trim_end())?;
    let token=m.name("name")?;
    let label=token.as_str();
    let tail=m.name("tail")?.as_str().trim_start();
    let kind=match m.name("kind").map(|v|v.as_str()){
        Some("class"|"impl")=>5,
        Some("struct"|"union")=>23,
        Some("trait"|"interface")=>11,
        Some("namespace"|"module"|"mod")=>3,
        Some("type")=>26,
        Some("enum")=>10,
        Some("const"|"let"|"var") if tail.contains("=>")=>12,
        Some("const")=>14,
        Some("var"|"let")=>13,
        Some("get"|"set")=>7,
        Some(_)=>12,
        None if tail.starts_with(':') && !tail.starts_with("::")=>7,
        None if label=="constructor" && tail.starts_with('(')=>9,
        None if tail.starts_with('(') && tail.contains('{') &&
            !matches!(label, "if"|"else"|"while"|"switch"|"catch"|"for"|"do"|"match"|"return"|"loop"|"with")=>6,
        _=>return None,
    };
    Some(Node{label:label.to_owned(),kind,line:row,column:line[..token.start()].chars().count()})
}
fn nodes(doc:&mut Doc)->Vec<Node>{
    let point=doc.b.row_col(doc.b.primary().head);
    let source=&mut doc.navigation;
    if source.revision==Some(doc.b.revision) {
        source.ancestors(point);
        if !source.parents.is_empty(){
            return source.parents.iter().map(|&ix|Node::from(&source.entries[ix])).collect();
        }
    }
    let mut headers=doc.view.scope_headers(point.0);
    if headers.last()!=Some(&point.0){headers.push(point.0);}
    if let Some(cache)=&source.fallback
        && cache.revision==doc.b.revision && cache.line==point.0 && cache.headers==headers {
        return cache.labels.clone();
    }
    let labels:Vec<_>=headers.iter().filter_map(|row|local_node(&doc.b,*row)).collect();
    source.fallback=Some(Fallback{revision:doc.b.revision,line:point.0,headers,labels:labels.clone()});
    labels
}
pub(super) fn glyph(kind:u32)->(&'static str,Color32){
    let completion_kind=match kind {
        2..=4=>9,5=>7,6=>2,7=>10,8=>5,9=>4,10=>13,11=>8,12=>3,13=>6,14=>21,22=>20,23=>22,24=>23,25=>24,26=>25,_=>1,
    };
    style::symbol(completion_kind)
}

impl App {
    pub(super) fn update_breadcrumbs(&mut self,ctx:&Context,ix:usize){
        let doc=&self.docs[ix];
        let Some(path)=&doc.path else{return;};
        let version=doc.b.revision;
        if doc.navigation.revision==Some(version)
            || doc.navigation.pending.is_some_and(|(_,v)|v==version)
            || self.provider.busy() || !self.suggest.items.is_empty()
            || self.language.synced.get(path)!=Some(&version) || !self.language.supports(&doc.ext)
            || doc.b.rope.len_bytes()>2*1024*1024 {return;}
        let idle=ctx.input(|i|i.time)-doc.view.input_time;
        if idle<0.30 {
            ctx.request_repaint_after(Duration::from_secs_f64((0.31-idle).min(1.0)));
            return;
        }
        let Some(client)=&mut self.language.client else{return;};
        self.provider.serial=self.provider.serial.wrapping_add(1);
        let id=self.provider.serial;
        client.provider(path,ProviderRequest{id,kind:Provider::DocumentSymbols,line:0,column:0,end_line:0,end_column:0,trusted:false});
        self.docs[ix].navigation.pending=Some((id,version));
    }
    pub(super) fn breadcrumbs(&mut self,ui:&mut Ui, ix:usize,active:bool){
        if active {self.update_breadcrumbs(ui.ctx(),ix);}
        let scopes=nodes(&mut self.docs[ix]);
        self.draw_breadcrumbs(ui,ix,active,&scopes);
    }
}

enum Kind {
    Directory(PathBuf),
    File,
    Scope(Node),
}
struct Part{
    label:String,
    kind:Kind,
}
impl Part {
    fn has_icon(&self)->bool { !matches!(self.kind,Kind::Directory(_)) }
}

fn parts(doc:&Doc,project:&Project,scopes:&[Node])->Vec<Part>{
    let mut items=Vec::new();
    if let Some(path)=&doc.path{
        let path_view=project.relative_path(path);
        let mut current=path.parent();
        let mut components:Vec<_>=path_view.parent().into_iter()
           .flat_map(|p|p.iter()).filter(|s|*s!=std::path::MAIN_SEPARATOR_STR).collect();
        if path_view.is_absolute() && components.len()>6 {components.drain(..components.len()-6);}
        for label in components.into_iter().rev() {
            if let Some(dir)=current {
                items.push(Part{label:label.to_string_lossy().to_string(),kind:Kind::Directory(dir.to_owned())});
                current=dir.parent();
            }
        }
        items.reverse();
    }
    items.push(Part{label:doc.title.clone(),kind:Kind::File});
    items.extend(scopes.iter().map(|node|Part{label:node.label.clone(),kind:Kind::Scope(node.clone())}));
    items
}

enum Go {
    File(PathBuf),
    Location(Point),
    QuickOpen,
    Symbols,
}
struct Choice {
    label:String,
    kind:Child,
}
enum Child{
    Path(project::Entry),
    Symbol(Node),
    Parent(PathBuf),
}
#[derive(Default)]
struct Picker {
    folder:Option<PathBuf>,
    query:String,
    focus:bool,
    select:usize,
    entries:Vec<Choice>,
    matches:Vec<usize>,
}
impl Picker{
    fn folder(project:&Project,dir:&Path,select:Option<&Path>)->Self{
        let mut entries=Vec::new();
        if let Some(parent)=dir.parent() && project.contains(parent) {
            entries.push(Choice{label:"..".into(),kind:Child::Parent(parent.into())});
        }
        entries.extend(project.children(dir).into_iter().map(|entry|Choice{label:name(&entry.path),kind:Child::Path(entry)}));
        let index=entries.iter().position(|e|matches!(&e.kind,Child::Path(p) if select==Some(p.path.as_path()))).unwrap_or_default();
        Self{folder:Some(dir.to_owned()),focus:true,select:index,matches:(0..entries.len()).collect(),entries,..Default::default()}
    }
    fn symbols(doc:&Doc,active:&Node,scopes:&[Node])->Self {
        let mut entries=Vec::new();
        if doc.navigation.revision==Some(doc.b.revision){
            entries.extend(doc.navigation.entries.iter().map(Node::from));
        }
        if entries.is_empty() {
            entries.extend(syntax::symbols(&doc.b.rope).into_iter().filter_map(|(row,_,_)|local_node(&doc.b,row)));
        }
        for item in scopes{
            if !entries.iter().any(|e|e.line==item.line && e.column==item.column){entries.push(item.clone());}
        }
        entries.sort_by_key(|e|(e.line,e.column));
        let select=entries.iter().position(|e|e.line==active.line && e.column==active.column).unwrap_or_default();
        let entries:Vec<_>=entries.into_iter().map(|node|Choice{label:node.label.clone(),kind:Child::Symbol(node)}).collect();
        Self{focus:true,select,matches:(0..entries.len()).collect(),entries,..Default::default()}
    }
    fn show(&mut self,ui:&mut Ui,project:&Project)->Option<Go> {
        ui.spacing_mut().item_spacing=vec2(0.,2.);
        let first=self.focus;
        let resp=ui.add(TextEdit::singleline(&mut self.query).desired_width(f32::INFINITY).hint_text(
            if self.folder.is_some(){"Filter files and folders"}else{"Filter symbols"}));
        if first{resp.request_focus(); self.focus=false;}
        if resp.changed(){
            self.select=0;
            let q=self.query.to_lowercase();
            self.matches=(0..self.entries.len()).filter(|n|self.entries[*n].label.to_lowercase().contains(&q)).collect();
        }
        let (up,down,enter)=ui.input(|i|(i.key_pressed(Key::ArrowUp),i.key_pressed(Key::ArrowDown),i.key_pressed(Key::Enter)));
        let mut click=None;
        if self.matches.is_empty(){ui.weak("No matches");return None;}
        if up {self.select=(self.select+self.matches.len()-1)%self.matches.len();}
        if down {self.select=(self.select+1)%self.matches.len();}
        let count=self.matches.len();
        let scroll=ScrollArea::vertical().id_salt(("breadcrumb-choices",&self.folder)).max_height(280.);
        let scroll=if first || resp.changed() {scroll.vertical_scroll_offset((self.select as f32 *24.-120.).max(0.))} else{scroll};
        scroll.show_rows(ui,22.,count,|ui,range|{
            for n in range{
                let item=&self.entries[self.matches[n]];
                let (r,hit)=ui.allocate_exact_size(vec2(ui.available_width(),22.),Sense::click());
                if (up || down) && n==self.select{hit.scroll_to_me(None);}
                let hit=hit.on_hover_cursor(CursorIcon::PointingHand);
                let p=ui.painter_at(r);
                if n==self.select || hit.hovered(){
                    p.rect_filled(r,4,if n==self.select {colors().list_selected}else{colors().hover});
                }
                let center=r.left_center()+vec2(13.,0.);
                let mut end=r.right()-6.;
                match &item.kind{
                    Child::Symbol(node)=>{
                        let (icon,color)=glyph(node.kind);
                        p.text(center,Align2::CENTER_CENTER,icon,FontId::proportional(16.),color);
                        let suffix=p.text(r.right_center()-vec2(7.,0.),Align2::RIGHT_CENTER,(node.line+1).to_string(),FontId::proportional(12.),colors().dim);
                        end=suffix.left()-6.;
                    },
                    Child::Path(e) if !e.is_dir=>paint_file(&p,center,&e.path,16.),
                    Child::Path(e)=>paint_folder(&p,center,&e.path,16.,false),
                    Child::Parent(dir)=>paint_folder(&p,center,dir,16.,true),
                }
                p.with_clip_rect(Rect::from_min_max(r.min,pos2(end,r.bottom()))).text(center+vec2(14.,0.),Align2::LEFT_CENTER,&item.label,FontId::proportional(13.),colors().text);
                if hit.clicked() || (enter && n==self.select){click=Some(self.matches[n]);}
            }
        });
        if let Some(index)=click.or_else(||enter.then(||self.matches[self.select])) {
            match &self.entries[index].kind{
                Child::Symbol(s)=>return Some(Go::Location((s.line,s.column))),
                Child::Path(e) if !e.is_dir=>return Some(Go::File(e.path.clone())),
                Child::Path(e)=>*self=Self::folder(project,&e.path,None),
                Child::Parent(parent)=>*self=Self::folder(project,parent,self.folder.as_deref()),
            }
        }
        if ui.button(if self.folder.is_some(){"Go to File…    Ctrl+P"}else{"Go to Symbol in Editor…    Ctrl+Shift+O"}).clicked(){
            return Some(if self.folder.is_some(){Go::QuickOpen}else{Go::Symbols});
        }
        None
    }
}

impl App {
    fn draw_breadcrumbs(&mut self,ui:&mut Ui,ix:usize,active:bool,scopes:&[Node]){
        let doc=&self.docs[ix];
        let parts=parts(doc,&self.project,scopes);
        let (r,_)=ui.allocate_exact_size(vec2(ui.available_width(),22.),Sense::hover());
        let p=ui.painter_at(r);
        let font=FontId::proportional(13.);
        let color=if active {colors().dim}else{colors().dim.gamma_multiply(0.8)};
        let labels:Vec<_>=parts.iter().map(|item|p.layout_no_wrap(item.label.clone(),font.clone(),color)).collect();
        let width=|index:usize|labels[index].size().x + if parts[index].has_icon(){20.}else{0.};
        let mut x=r.left()+16.;
        let mut start=parts.len()-1;
        let mut used=width(start);
        while start>0 && used+18.+width(start-1)<r.right()-x-8.{
            start-=1;
            used+=18.+width(start);
        }
        let mut action=None;
        let focus=active && ui.data_mut(|d| d.remove_temp::<bool>(Id::new("focus-breadcrumbs"))).unwrap_or_default();
        if start>0 {
            let at=pos2(x+6.,r.center().y);
            p.text(at,Align2::CENTER_CENTER,i::ELLIPSIS,FontId::proportional(14.),colors().dim);
            let area=Rect::from_center_size(at,vec2(16.,21.));
            if ui.interact(area,ui.id().with(("breadcrumb-ellipsis",ix)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked(){action=Some(Go::QuickOpen);}
            x+=16.;
        }
        for (index,part) in parts.iter().enumerate().skip(start){
            if index>0{
                p.text(pos2(x+9.,r.center().y),Align2::CENTER_CENTER,i::CHEVRON_RIGHT,FontId::proportional(14.),colors().dim);
                x+=18.;
            }
            if x>=r.right() {break;}
            let bounds=Rect::from_min_max(pos2(x-2.,r.top()),pos2((x+width(index)+2.).min(r.right()),r.bottom()));
            let response=ui.interact(bounds,ui.id().with(("breadcrumb",ix,index,&doc.path)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let mark=pos2(x+6.,r.center().y);
            match &part.kind{
                Kind::Directory(_)=>{},
                Kind::File=>paint_file(&p,mark,doc.path.as_deref().unwrap_or_else(||Path::new(&doc.title)),16.),
                Kind::Scope(node)=>{
                    let (icon,fg)=glyph(node.kind);
                    p.text(mark,Align2::CENTER_CENTER,icon,FontId::proportional(16.),fg);
                },
            }
            let at=pos2(x+if part.has_icon(){20.}else{0.},r.center().y-labels[index].size().y*0.5);
            let (hover,_)=button_motion(ui,&response);
            p.galley_with_override_text_color(at,labels[index].clone(),color.lerp_to_gamma(colors().strong,hover));
            x+=width(index);
            // One picker per window. Dropping the previous one releases its directory cache.
            let data=Id::new("breadcrumb-picker");
            let popup=Popup::from_toggle_button_response(&response)
                .width(292.).close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .frame(Frame::popup(ui.style()).fill(colors().quick_bg).inner_margin(6).corner_radius(7));
            let keyboard=focus && index+1==parts.len();
            if keyboard{
                clear_focus(ui.ctx());
                Popup::open_id(ui.ctx(),Popup::default_response_id(&response));
            }
            if keyboard || response.clicked() || !Popup::is_any_open(ui.ctx()) {ui.data_mut(|d|d.remove::<std::sync::Arc<std::sync::Mutex<Picker>>>(data));}
            popup.show(|ui|{
                let cached=ui.data_mut(|d|d.get_temp::<std::sync::Arc<std::sync::Mutex<Picker>>>(data));
                let picker=if let Some(cached)=cached{cached}else{
                    let model=match &part.kind{
                        Kind::Scope(node)=>Picker::symbols(doc,node,scopes),
                        path=>{
                            let target=match path {Kind::Directory(dir)=>Some(dir),_=>doc.path.as_ref()};
                            let Some((dir,target))=target.and_then(|t|t.parent().map(|dir|(dir,t))).filter(|(dir,_)|self.project.contains(dir)) else{
                                action=Some(Go::QuickOpen);
                                ui.close();
                                return;
                            };
                            Picker::folder(&self.project,dir,Some(target))
                        }
                    };
                    let picker=std::sync::Arc::new(std::sync::Mutex::new(model));
                    ui.data_mut(|d|d.insert_temp(data,picker.clone()));
                    picker
                };
                if let Ok(mut picker)=picker.lock()
                    && let Some(go)=picker.show(ui,&self.project) {action=Some(go);ui.close();}
            });
        }
        if let Some(action)=action{
            clear_focus(ui.ctx());
            if !active {self.activate(ix);}
            match action{
                Go::QuickOpen=>self.action(ui.ctx(),Action::Quick),
                Go::Symbols=>self.action(ui.ctx(),Action::ProviderSymbols),
                Go::Location((row,col))=>{self.remember(); self.doc_mut().go(row,col);}
                Go::File(path)=>self.open(path),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(path:&Path,label:&str,start:Point,end:Point)->Target{
        Target{
            path:path.into(),line:start.0,column:start.1,end_line:start.0,end_column:start.1+1,
            label:label.into(),kind:5,scope:Some((start,end)),tree_depth:None
        }
    }

    #[test]
    fn nested_symbols_exclude_unrelated_and_stale_answers(){
        let path=Path::new("test.ts");
        let entries=||ProviderResult::Locations(vec![
            target(path,"run",(3,4),(8,5)),
            target(path,"App",(0,0),(10,1)),
            target(Path::new("other.ts"),"other",(0,0),(11,0)),
            target(path,"play",(8,5),(9,2)),
        ]);
        let mut index=Index{pending:Some((4,71)),..Default::default()};
        index.answer(3,path,Some(path),71,entries());
        assert!(index.pending(4));
        assert!(index.entries.is_empty());
        index.answer(4,path,Some(path),72,entries());
        assert!(!index.pending(4));
        assert!(index.entries.is_empty());
        index.pending=Some((5,72));
        index.answer(5,path,Some(path),72,entries());
        for (pt,expected) in [
            ((3,2),vec!["App"]),((3,4),vec!["App","run"]),
            ((7,19),vec!["App","run"]),((8,5),vec!["App","play"]),
            ((10,1),vec![]),
        ]{
            index.ancestors(pt);
            let labels:Vec<_>=index.parents.iter().map(|&ix|index.entries[ix].label.as_str()).collect();
            assert_eq!(labels,expected);
        }
    }

    #[test]
    fn bounded_offline_headers_use_source_positions_and_skip_control_flow(){
        let b=buffer::Buffer::new("export class Café {\n   async pull() {\n    if (ok) {\n     return {\n        value: last,\n    };\n }}\n}\n");
        let all:Vec<_>=(0..b.lines()).filter_map(|row|local_node(&b,row)).map(|n|(n.label,n.line,n.column,n.kind)).collect();
        assert_eq!(all,vec![("Café".into(),0,13,5),("pull".into(),1,9,6),("value".into(),4,8,7)]);
        assert!(local_node(&b,usize::MAX).is_none());
    }
}
