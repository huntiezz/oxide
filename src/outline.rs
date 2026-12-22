//! Shared declaration index for Go to Symbol, the Outline and local navigation.
//! A provider supplies exact selection positions and enclosing ranges. While
//! it's starting up, keep the bounded syntax scanner available offline.
use super::*;
use std::cmp::Reverse;
use crate::style::palette as colors;
use crate::lsp::Target;

type Point = (usize,usize);

pub struct Symbol {
    pub label: String,
    pub kind:u32,
    pub line:usize,
    pub column:usize,
    pub parent:Option<usize>,
    depth:usize,
    range:Option<(Point,Point)>,
}

pub(super) fn from_provider(items:&[Target]) -> Vec<Symbol> {
    let mut list=Vec::with_capacity(items.len());
    let mut stack:Vec<(usize,Point)>=Vec::new();
    for target in items {
        let start=target.scope.map_or((target.line,target.column),|s|s.0);
        let end=target.scope.map_or((target.end_line,target.end_column),|s|s.1);
        while stack.last().is_some_and(|(_,limit)|start>=*limit || end>*limit)
            || target.tree_depth.is_some_and(|depth|stack.len()>depth) {
            stack.pop();
        }
        let parent=stack.last().map(|(i,_)|*i);
        let depth=stack.len();
        if start<end && depth<60 && target.scope.is_some(){
            stack.push((list.len(),end));
        }
        list.push(Symbol{
            label:target.label.clone(),kind:target.kind,line:target.line,column:target.column,
            range:(start<end).then_some((start,end)),parent,depth,
        });
    }
    list
}

pub(super) fn local(doc:&Doc)->Vec<Symbol>{
    let mut stack=Vec::new();
    let mut list=Vec::new();
    for (line,keyword,label) in syntax::symbols(&doc.b.rope) {
        let text=doc.b.line(line);
        let indent=text.len()-text.trim_start().len();
        while stack.last().is_some_and(|(level,_)|*level>=indent){
            stack.pop();
        }
        let kind=match keyword.as_str(){
            "mod"|"module"|"namespace"=>3,
            "class"|"impl"=>5,
            "def"|"fn"|"func"|"function"=>12,
            "struct"|"union"=>23,"enum"=>10,"type"=>26,"trait"|"interface"=>11,
            "const"=>14,_=>13,
        };
        let column=text.find(&keyword).and_then(|i|{
            let after=i+keyword.len();
            text[after..].find(&label).map(|p|text[..after+p].chars().count())
        }).unwrap_or(0);
        list.push(Symbol{kind,line,column,label,range:None,parent:stack.last().map(|(_,i)|*i),depth:stack.len()});
        if stack.len()<60 {stack.push((indent,list.len()-1));}
    }
    list
}

pub fn group(kind:u32)->&'static str {
    match kind {
        1=>"files",2=>"modules",3=>"namespaces",4=>"packages",5=>"classes",6=>"methods",
        7=>"properties",8=>"fields",9=>"constructors",10=>"enums",11=>"interfaces",12=>"functions",
        13=>"variables",14=>"constants",15=>"strings",16=>"numbers",17=>"booleans",18=>"arrays",
        19=>"objects",20=>"keys",21=>"null",22=>"enum members",23=>"structs",24=>"events",
        25=>"operators",26=>"type parameters",_=>"symbols",
    }
}

pub fn enclosing(items:&[Symbol],position:Point)->Option<usize>{
    items.iter().rposition(|t|t.range.map_or(
        (t.line,t.column)<=position, |(start,end)|start<=position && position<=end))
}

pub fn matches(items:&[Symbol],query:&str)->Vec<usize>{
    let (by_kind,q)=match query.strip_prefix(':'){
        Some(rest)=>(true,rest.trim()),None=>(false,query.trim()),
    };
    let mut found:Vec<_>=items.iter().enumerate().filter_map(|(i,t)|{
        let mut score=0_i32;
        if !q.is_empty(){
            let container=t.parent.map(|p|items[p].label.as_str()).unwrap_or_default();
            score=project::fuzzy_score(q,&t.label).or_else(|| {
                let (name,parent)=q.split_once(char::is_whitespace)?;
                Some(project::fuzzy_score(name,&t.label)?.saturating_add(project::fuzzy_score(parent.trim(),container)?))
            })?;
        }
        Some((if by_kind{group(t.kind)}else{""},Reverse(score),i))
    }).collect();
    if by_kind || !q.is_empty(){found.sort_unstable();}
    found.into_iter().map(|(_,_,i)|i).collect()
}

#[derive(Default)]
pub struct Navigation {
    pub manual:bool,
    pub provider:bool,
    origin:Option<(usize,u64,Vec2)>,
    last:Option<Point>,
}

impl Navigation {
    pub fn preview(&mut self,app:&mut App,point:Option<Point>){
        let key=(app.current(),app.doc().b.revision);
        if self.origin.is_some_and(|(doc,revision,_)|(doc,revision)!=key){
            self.origin=None;
            self.last=None;
        }
        if point==self.last{return;}
        self.last=point;
        if let Some((line,_))=point{
            let view=&mut app.doc_mut().view;
            self.origin.get_or_insert((key.0,key.1,view.navigation_scroll()));
            view.reveal_range(line,line,1);
        }else if let Some((_,_,position))=self.origin.take(){
            app.doc_mut().view.restore_navigation_scroll(position);
        }
    }
}

impl App {
    pub(super) fn outline_panel(&mut self,ui:&mut Ui){
        self.update_breadcrumbs(ui.ctx(),self.current());
        self.update_outline();
        if self.outline.is_empty(){
            ui.indent("empty", |ui| {ui.label("No symbols in this file");});
            return;
        }
        let doc=self.doc();
        let pointer=doc.b.row_col(doc.b.primary().head);
        let nearest=enclosing(&self.outline,pointer);
        let key=ui.make_persistent_id(("outline",self.current()));
        let mut state=ui.data_mut(|d|d.get_temp::<(u64,bool,HashSet<usize>)>(key)).unwrap_or_default();
        let provider=doc.navigation.current_symbols(doc.b.revision).is_some();
        if state.0!=doc.b.revision || state.1!=provider{
            state=(doc.b.revision,provider,HashSet::new());
        }
        let mut visible=Vec::with_capacity(self.outline.len());
        let mut skip=None;
        for (i,t) in self.outline.iter().enumerate(){
            if skip.is_some_and(|level|t.depth>level){continue;}
            skip=state.2.contains(&i).then_some(t.depth);
            visible.push(i);
        }
        ui.spacing_mut().item_spacing.y=0.;
        let mut go=None;
        ScrollArea::vertical().id_salt(key).show_rows(ui,22.,visible.len(),|ui,range|{
            for n in range{
                let i=visible[n];
                let t=&self.outline[i];
                let nested=self.outline.get(i+1).is_some_and(|s|s.parent==Some(i));
                let (rect,response)=ui.allocate_exact_size(vec2(ui.available_width(),22.),Sense::click());
                let x=rect.left()+14.+12.*(t.depth.min(14) as f32);
                let y=rect.center().y;
                let paint=ui.painter_at(rect);
                if response.hovered() || Some(i)==nearest {
                    paint.rect_filled(rect.shrink2(vec2(5.,0.)),4,if Some(i)==nearest{colors().quick_selected}else{colors().hover});
                }
                let fg=if Some(i)==nearest{colors().quick_selected_fg}else{colors().text};
                if nested{
                    let arrow=if state.2.contains(&i){icons::CHEVRON_RIGHT}else{icons::CHEVRON_DOWN};
                    paint.text(pos2(x,y),Align2::CENTER_CENTER,arrow,FontId::proportional(14.),fg);
                }
                let (icon,tint)=breadcrumbs::glyph(t.kind);
                paint.text(pos2(x+16.,y),Align2::CENTER_CENTER,icon,FontId::proportional(16.),if Some(i)==nearest{fg}else{tint});
                paint.text(pos2(x+30.,y),Align2::LEFT_CENTER,&t.label,FontId::proportional(13.),fg);
                if response.clicked(){
                    if nested && response.interact_pointer_pos().is_some_and(|p|p.x<=x+8.){
                        if !state.2.remove(&i){state.2.insert(i);}
                    }else{go=Some((t.line,t.column));}
                }
                response.on_hover_cursor(CursorIcon::PointingHand);
            }
        });
        ui.data_mut(|d|d.insert_temp(key,state));
        if let Some((r,c))=go{
            self.remember();
            self.doc_mut().go(r,c);
            clear_focus(ui.ctx());
        }
    }
}

