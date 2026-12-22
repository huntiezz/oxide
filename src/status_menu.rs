//! Status bar pickers share focus, filtering and keyboard behavior with Quick Open.
use super::*;

impl App {
    pub(super) fn pick_language(&mut self,ctx:&Context){self.pick_status(ctx, Action::ChangeLanguage);}
    pub(super) fn pick_status(&mut self,ctx:&Context,action:Action){
        if self.welcome || self.multiple.is_some() || self.extensions.selected.is_some() || self.review.is_some(){
            self.notice("Open a document to change its settings.");
            return;
        }
        clear_focus(ctx);
        self.provider.indent_mode=None;
        self.suggest=Default::default();
        self.palette=Some(PaletteState{mode:action,query:String::new(),index:0,focus:true,navigation:Default::default(),status:Page::Select});
    }
}

use document::Encoding;

#[derive(Default)]
pub(crate) enum Page {
    #[default] Select,
    Association(String),
    Options(String),
    TabSize(String),
}
impl Page{
    pub(crate) fn hint(&self)->String{
        match self {
            Self::Select=>"Select Language Mode".into(),
            Self::Association(pattern)=>format!("Select Language Mode to Associate with '{pattern}'"),
            Self::Options(id)=>format!("{} · Language Settings",languages::by_id(id).map_or(id.as_str(),|m|m.label())),
            Self::TabSize(id)=>format!("Select Tab Size for {}",languages::by_id(id).map_or(id.as_str(),|m|m.label())),
        }
    }
}

pub(super) enum Rule{
    Reset,Size(usize),Spaces(bool),Suggestions(bool),Minimap(bool),Sticky(bool),Lines(bool),
}

impl App {
    fn status_page(&mut self,ctx:&Context,page:Page){
        self.pick_status(ctx,Action::ChangeLanguage);
        if let Some(pal)=&mut self.palette{pal.status=page;}
    }

    pub(super) fn apply_language_preferences(&mut self){
        for ix in 0..self.docs.len(){
            let d=&mut self.docs[ix];
            if d.path.is_some() && !self.prefs.languages.associations.is_empty() {
                self.set_document_language(ix,"");
            }else{
                self.prefs.languages.apply_indentation(d);
            }
        }
        self.suggest=Default::default();
    }

    fn set_rule(&mut self,id:String,rule:Rule){
        let settings=self.prefs.languages.overrides.entry(id.clone()).or_default();
        match rule{
            Rule::Reset=>{self.prefs.languages.overrides.remove(&id);}
            Rule::Size(n)=>settings.tab_size=Some(n),
            Rule::Spaces(on)=>settings.insert_spaces=Some(on),
            Rule::Suggestions(on)=>settings.quick_suggestions=Some(on),
            Rule::Minimap(on)=>settings.minimap=Some(on),
            Rule::Sticky(on)=>settings.sticky_scroll=Some(on),
            Rule::Lines(on)=>settings.line_numbers=Some(on),
        }
        for d in &mut self.docs{
            if self.extensions.language(d)!=id{continue;}
            if matches!(rule,Rule::Reset){
                let b=&mut d.b;
                let sample=b.rope.slice(..b.len().min(1024*1024)).to_string();
                (b.spaces,b.tab_size)=buffer::guess_indentation(&sample,true,4);
            }
            self.prefs.languages.apply_indentation(d);
        }
        self.suggest=Default::default();
    }

    pub(crate) fn set_document_language(&mut self,ix:usize,language_id:&str){
        let Some(doc)=self.docs.get_mut(ix) else{return;};
        self.prefs.languages.configure(doc,language_id);
        doc.syntax=Default::default();
        doc.navigation=Default::default();
        if let Some(path)=&doc.path{
            if let Some(client)=&mut self.language.client
                && self.language.synced.remove(path).is_some(){
                client.close(path);
            }
            self.language.diags.remove(path);
            self.extensions.diags.remove(path);
        }
        if ix==self.current() {
            self.outline_source=None;
            self.suggest=Default::default();
            self.reset_tools();
        }
        self.extensions.invalidate_document();
    }
}


pub(super) enum Setting {
    Page(Page),
    Rule(String,Rule),
    Associate(String,String),
    Marketplace(String),
    Language(String),
    Eol(bool),
    Codec(Encoding,bool),
    Spaces(bool,usize),
    Indent(bool),
    Detect,
    Convert(bool),
    Trim,
}
impl Setting{
    pub(super) fn is_mode(&self)->bool{
        matches!(self,Self::Language(id)|Self::Associate(_,id) if !id.is_empty())
    }
    pub(super) fn language_id(&self)->Option<&str>{
        match self {
            Self::Language(id)|Self::Associate(_,id) if !id.is_empty()=>Some(id),
            _=>None,
        }
    }
}
pub(super) fn choices(app:&App,mode:Action,q:&str,page:&Page)->Vec<(String,String,Setting)>{
    let doc=app.doc();
    let b=&doc.b;
    let mut list=Vec::new();
    let mut put=|label:&str,tip:&str,selected:bool,value:Setting|{
        if q.is_empty() || project::fuzzy_score(q,label).is_some() || project::fuzzy_score(q,tip).is_some(){
            list.push((label.to_owned(), if selected{format!("{}  {tip}",icons::CHECK)}else{tip.to_owned()},value));
        }
    };
    match mode{
        Action::ChangeLanguage=>{
            let selected=app.extensions.language(doc);
            let mode=languages::by_id(&selected);
            let label=mode.map_or(selected.as_str(),|m|m.label());
            match page{
                Page::Options(id)=>{
                    let rules=app.prefs.languages.overrides.get(id);
                    let opts=[
                        ("Insert Spaces",rules.and_then(|m|m.insert_spaces).unwrap_or(b.spaces),Rule::Spaces as fn(bool)->Rule),
                        ("Quick Suggestions",rules.and_then(|m|m.quick_suggestions).unwrap_or(app.prefs.suggest),Rule::Suggestions),
                        ("Minimap",rules.and_then(|m|m.minimap).unwrap_or(app.prefs.minimap),Rule::Minimap),
                        ("Sticky Scroll",rules.and_then(|m|m.sticky_scroll).unwrap_or(app.prefs.sticky_scroll),Rule::Sticky),
                        ("Line Numbers",rules.and_then(|m|m.line_numbers).unwrap_or(app.prefs.numbers),Rule::Lines),
                    ];
                    put("Tab Size",&b.tab_size.to_string(),false,Setting::Page(Page::TabSize(id.clone())));
                    for (title,on,change) in opts{
                        put(title,if on{"On"}else{"Off"},false,Setting::Rule(id.clone(),change(!on)));
                    }
                    if rules.is_some(){put("Reset Language Settings","",false,Setting::Rule(id.clone(),Rule::Reset));}
                    return list;
                }
                Page::TabSize(id)=>{
                    for n in 1..=16{
                        put(&n.to_string(),"",n==b.tab_size,Setting::Rule(id.clone(),Rule::Size(n)));
                    }
                    return list;
                }
                Page::Select=>{
                    put("Auto Detect","",false,Setting::Language(String::new()));
                    if let Some(pattern)=languages::pattern_for(doc) {
                        let suffix=pattern.trim_start_matches('*');
                        put(&format!("Configure File Association for '{suffix}'..."),"",false,
                            Setting::Page(Page::Association(pattern.clone())));
                        if q.is_empty() || q.to_ascii_lowercase().starts_with("config") || q.to_ascii_lowercase().contains("settings"){
                            put(&format!("Configure '{label}' language based settings..."),"",false,
                                Setting::Page(Page::Options(selected.clone())));
                        }
                        let search=if mode.is_some(){label.to_owned()}else{suffix.trim_start_matches('.').to_owned()};
                        put(&format!("Search Marketplace Extensions for '{suffix}'..."),"",false,Setting::Marketplace(search));
                    }else{
                        put(&format!("Configure '{label}' language based settings..."),"",false,
                            Setting::Page(Page::Options(selected.clone())));
                    }
                }
                Page::Association(pattern)=>{
                    if let Some(id)=app.prefs.languages.associations.get(pattern){
                        put("Remove File Association",id,false,Setting::Associate(pattern.clone(),String::new()));
                    }
                }
            }
            let mut ids=HashSet::new();
            let mut modes=Vec::new();
            let query=q.to_lowercase();
            let mut push=|id:&str,name:&str,aliases:&[String]|{
                if id.is_empty() || id.len()>128 || !ids.insert(id.to_owned()){return;}
                let score=if q.is_empty(){0}else if id.eq_ignore_ascii_case(q) || name.eq_ignore_ascii_case(q){i32::MAX}
                    else if let Some(s)=std::iter::once(id).chain(std::iter::once(name)).chain(aliases.iter().map(String::as_str))
                        .filter_map(|s|project::fuzzy_score(&query,s)).max(){s}
                    else{return;};
                let active=if let Page::Association(pattern)=page{
                    app.prefs.languages.associations.get(pattern).is_some_and(|p|p==id)
                }else{selected==id};
                let suffix=if active{" · Current"}else{""};
                let value=if let Page::Association(pattern)=page{Setting::Associate(pattern.clone(),id.into())}else{Setting::Language(id.into())};
                modes.push((std::cmp::Reverse(score),name.to_lowercase(),name.to_owned(),format!("({id}){suffix}"),value));
            };
            for mode in languages::all(){push(&mode.id,mode.label(),&mode.aliases);}
            for package in app.extensions.packages.iter().filter(|p|p.enabled){
                for id in &package.languages{push(id,id,&[]);}
            }
            modes.sort_by(|a,b|a.0.cmp(&b.0).then_with(||a.1.cmp(&b.1)));
            if modes.first().is_some_and(|m|m.0.0==i32::MAX){
                list.insert(0,{let (_,_,label,detail,value)=modes.remove(0);(label,detail,value)});
            }
            list.extend(modes.into_iter().map(|(_,_,label,detail,value)|(label,detail,value)));
        },
        Action::ChangeEncoding=>{
            for (mode,bom) in [(Encoding::Utf8,false),(Encoding::Utf8,true),(Encoding::Utf16Le,true),(Encoding::Utf16Be,true)]{
                put(mode.label(bom),"Save with encoding",doc.encoding==mode && b.bom==bom,Setting::Codec(mode,bom));
            }
        },
        Action::ChangeEol=>{
            put("LF","\\n",!b.crlf,Setting::Eol(false));
            put("CRLF","\\r\\n",b.crlf,Setting::Eol(true));
        },
        Action::ChangeIndent=>{
            if let Some(spaces)=app.provider.indent_mode{
                for n in 1..=16{
                    put(&n.to_string(),if spaces{"Spaces"}else{"Tab Size"},n==b.tab_size,Setting::Spaces(spaces,n));
                }
            }else{
                put("Indent Using Spaces","",b.spaces,Setting::Indent(true));
                put("Indent Using Tabs","",!b.spaces,Setting::Indent(false));
                put("Detect Indentation from Content","",false,Setting::Detect);
                put("Convert Indentation to Spaces","",false,Setting::Convert(true));
                put("Convert Indentation to Tabs","",false,Setting::Convert(false));
                put("Trim Trailing Whitespace","",false,Setting::Trim);
            }
        },
        _=>{},
    }
    list
}
enum Transform { Trim, Convert(bool) }
// Calculate the displayed width of each indentation run. A tab advances to
// the next stop even when tabs and spaces are mixed. Apply as one undo step.
fn transform(b:&mut buffer::Buffer,op:Transform)->Result<(),&'static str>{
    if b.read_only {return Err("This document is read-only.");}
    let mut edits=Vec::new();
    let mut offset=0;
    let tab=b.tab_size.clamp(1,16);
    for line in b.rope.lines(){
        let chars=line.len_chars();
        let mut len=chars;
        if chars>0 && line.char(chars-1)=='\n' {len-=1;}
        match op{
            Transform::Trim=>{
                let mut start=len;
                while start>0 && matches!(line.char(start-1),' '|'\t'){start-=1;}
                if start!=len {edits.push((offset+start..offset+len,String::new()));}
            },
            Transform::Convert(spaces)=>{
                let (mut indent,mut columns)=(0,0);
                for ch in line.chars(){
                    match ch{
                        ' '=>columns+=1,
                        '\t'=>columns+=tab-columns%tab,
                        _=>break,
                    }
                    indent+=1;
                }
                if indent>0 {
                    let replacement=if spaces{" ".repeat(columns)}else{"\t".repeat(columns/tab)+&" ".repeat(columns%tab)};
                    if line.slice(..indent)!=replacement.as_str(){edits.push((offset..offset+indent,replacement));}
                }
            },
        }
        offset+=chars;
    }
    if !edits.is_empty() && !b.replace_ranges(edits) {return Err("Indentation was not changed.");}
    if let Transform::Convert(spaces)=op{b.spaces=spaces;}
    Ok(())
}
impl App{
    pub(super) fn apply_status(&mut self,ctx:&Context,value:Setting){
        self.provider.indent_mode=None;
        let ix=self.current();
        if self.docs[ix].b.read_only && matches!(value,Setting::Eol(_)|Setting::Codec(_,_)){
            self.notice("This document is read-only."); return;
        }
        match value{
            Setting::Language(id)=>self.set_document_language(ix,&id),
            Setting::Page(page)=>self.status_page(ctx,page),
            Setting::Marketplace(term)=>{
                self.side(Side::Extensions);
                self.extensions.query=term;
                self.extensions.focus=true;
                self.extensions.search_market(ctx,false);
            }
            Setting::Associate(pattern,id)=>{
                if id.is_empty(){self.prefs.languages.associations.remove(&pattern);}
                else{self.prefs.languages.associations.insert(pattern.clone(),id);}
                for n in 0..self.docs.len(){
                    if languages::pattern_for(&self.docs[n]).is_some_and(|p|p.eq_ignore_ascii_case(&pattern)){
                        self.set_document_language(n,"");
                    }
                }
            }
            Setting::Rule(id,rule)=>{
                self.set_rule(id.clone(),rule);
                self.status_page(ctx,Page::Options(id));
            }
            Setting::Codec(encoding,bom)=>{
                let doc=&mut self.docs[ix];
                doc.encoding=encoding;doc.b.bom=bom;
            }
            Setting::Eol(crlf)=>self.docs[ix].b.crlf=crlf,
            Setting::Spaces(spaces,size)=>{
                let b=&mut self.docs[ix].b;
                b.spaces=spaces;b.tab_size=size;
            }
            Setting::Indent(spaces)=>{
                self.pick_status(ctx,Action::ChangeIndent);
                self.provider.indent_mode=Some(spaces);
            }
            Setting::Detect=>{
                let b=&mut self.docs[ix].b;
                let sample=b.rope.slice(..b.len().min(1024*1024)).to_string();
                (b.spaces,b.tab_size)=buffer::guess_indentation(&sample,b.spaces,b.tab_size);
            }
            Setting::Trim|Setting::Convert(_)=>{
                let op=if let Setting::Convert(spaces)=value{Transform::Convert(spaces)}else{Transform::Trim};
                if let Err(message)=transform(&mut self.docs[ix].b,op){self.notice(message);}
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn mixed_indentation_and_unicode_round_trip_as_one_undo(){
        let input=" \t🌱  \n        é\n  \t   child \t\n\t";
        let mut b=buffer::Buffer::new(input);
        b.tab_size=4;
        transform(&mut b,Transform::Convert(false)).unwrap();
        assert_eq!(b.text(),"\t🌱  \n\t\té\n\t   child \t\n\t");
        b.undo(); assert_eq!(b.text(),input);
        transform(&mut b,Transform::Convert(true)).unwrap();
        assert_eq!(b.text(),"    🌱  \n        é\n       child \t\n    ");
        transform(&mut b,Transform::Trim).unwrap();
        assert_eq!(b.text(),"    🌱\n        é\n       child\n");
        b.undo(); b.undo();assert_eq!(b.text(),input);
    }
}
