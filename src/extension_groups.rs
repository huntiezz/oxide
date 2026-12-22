//! Describe independent native text editor views without duplicating buffers
//! or serializing the same source twice. Only eligible, in-workspace docs
//! which passed the host's document filter can appear in the group list.
use super::*;

#[derive(Clone,Copy,PartialEq,Eq)]
struct Pane {
    index:usize,
    selection:crate::buffer::Cursor,
    lines:u64,
}

#[derive(Default,Clone,Copy,PartialEq,Eq)]
pub(super) struct Layout {
    panes:[Option<Pane>;2],
    pub(super) right:bool,
    below:bool,
}

fn visible(d:&Doc,right:bool)->Vec<Value>{
    let Some((_,view))=d.group_cursor(right) else{return vec![];};
    let mut ranges:Vec<(usize,usize)>=vec![];
    for row in view.visible_editor_rows().filter(|row|*row<d.b.lines()){
        if let Some((_,hi))=ranges.last_mut().filter(|(_,end)|*end+1==row){
            *hi=row;
        }else{
            ranges.push((row,row));
        }
    }
    let b=&d.b;
    let pos=|n|b.rope.char_to_utf16_cu(n);
    ranges.into_iter().map(|(a,z)|json!({"start":pos(b.pos(a,0)),"end":pos(b.pos(z,usize::MAX))})).collect()
}

impl Layout {
    pub fn new(app:&App)->Self{
        let pane=|ix:usize,right:bool|{
            let (selection,view)=app.docs.get(ix)?.group_cursor(right)?;
            let lines=view.visible_editor_rows().fold(0u64,|acc,n|acc.wrapping_mul(65599).wrapping_add(n as u64+1));
            Some(Pane{index:ix,selection,lines})
        };
        Self{panes:[pane(app.active,false),app.second.and_then(|ix|pane(ix,true))],right:app.focus_right,below:app.groups_below}
    }

    pub fn json(&self,app:&App,seen:&[Tab],active:Option<&Path>)->Vec<Value>{
        let mut groups=Vec::new();
        for (slot,pane) in self.panes.iter().enumerate(){
            let right=slot==1;
            if right && app.second.is_none(){break;}
            let mut tabs=Vec::new();
            let mut current=None;
            for (ix,(tab,d)) in seen.iter().zip(&app.docs).enumerate(){
                if !tab.visible || !tab.groups[slot]{continue;}
                let Some(path)=tab.path.as_deref() else{continue;};
                let Some((cursor,_))=d.group_cursor(right) else{continue;};
                let selected=pane.is_some_and(|p|p.index==ix) &&
                    (self.right!=right || Some(path)==active);
                let ranges=if selected{
                    current=Some(path);
                    visible(d,right)
                }else{Vec::new()};
                let pos=|p:usize|d.b.rope.char_to_utf16_cu(p.min(d.b.len()));
                tabs.push(json!({"path":path,"anchor":pos(cursor.anchor),"head":pos(cursor.head),
                    "pinned":false,"preview":false,"visible":ranges}));
            }
            groups.push(json!({"id":slot+1,"viewColumn":slot+1,"active":current,"tabs":tabs}));
        }
        groups
    }
}

impl App {
    /// Resolve a live editor handle. A delayed request addressed to a pane
    /// that has navigated elsewhere must never mutate its replacement.
    pub(crate) fn extension_editor_target(&self,v:&Value)->Option<(usize,bool)> {
        if !self.trusted || !self.has_folder || self.welcome || self.extensions.selected.is_some()
            || self.review.is_some() || self.multiple.is_some(){return None;}
        let right=match v.get("group"){
            None|Some(Value::Null)=>self.focus_right,
            Some(g)=>match g.as_u64()?{1=>false,2=>true,_=>return None},
        };
        let ix=if right{self.second?}else{self.active};
        let d=self.docs.get(ix)?;
        let path=Path::new(v["path"].as_str()?);
        (d.host_path()==Some(path) && d.contains_group(right) && eligible(&self.project,d)
            && v["version"].as_u64()==Some(d.b.revision)
            && v["language"].as_str().is_none_or(|language|self.extensions.language(d)==language)).then_some((ix,right))
    }

    pub(crate) fn apply_extension_selection(&mut self,v:&Value){
        let Some((ix,right))=self.extension_editor_target(v) else{return;};
        let doc=&mut self.docs[ix];
        let (Some(a),Some(h))=(offset(&doc.b.rope,&v["anchor"]),offset(&doc.b.rope,&v["head"])) else{return;};
        doc.in_group(right,|d|{d.b.select(a,h); d.view.reveal=true;});
    }

    pub(super) fn host_activate_in(&mut self,index:usize,right:bool){
        if right && self.second.is_none(){
            self.second=Some(index);
        }
        if self.focus_right!=right{self.focus_group(right);}
        self.activate(index);
    }
}

