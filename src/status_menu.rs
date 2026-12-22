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
        self.palette=Some(PaletteState{mode:action,query:String::new(),index:0,focus:true,navigation:Default::default()});
    }
}

use document::Encoding;

// Extension, VS Code language identifier and display name. Mapping the
// extension also selects the matching syntax, snippets and language service.
const LANGUAGES:&[(&str,&str,&str)]=&[
    ("bat","bat","Batch"),("c","c","C"),("cpp","cpp","C++"),("cs","csharp","C#"),
    ("css","css","CSS"),("csv","csv","CSV"),("dart","dart","Dart"),("diff","diff","Diff"),
    ("dockerfile","dockerfile","Docker"),("go","go","Go"),("graphql","graphql","GraphQL"),
    ("hbs","handlebars","Handlebars"),("html","html","HTML"),("ini","ini","Ini"),("java","java","Java"),
    ("js","javascript","JavaScript"),("jsx","javascriptreact","JavaScript React"),
    ("json","json","JSON"),("jsonc","jsonc","JSON with Comments"),("kt","kotlin","Kotlin"),
    ("less","less","Less"),("lua","lua","Lua"),("luau","luau","Luau"),("md","markdown","Markdown"),
    ("php","php","PHP"),("txt","plaintext","Plain Text"),("ps1","powershell","PowerShell"),
    ("py","python","Python"),("r","r","R"),("rb","ruby","Ruby"),("rs","rust","Rust"),
    ("scss","scss","SCSS"),("sh","shellscript","Shell Script"),("sql","sql","SQL"),
    ("svelte","svelte","Svelte"),("swift","swift","Swift"),("toml","toml","TOML"),
    ("ts","typescript","TypeScript"),("tsx","typescriptreact","TypeScript React"),
    ("vue","vue","Vue"),("xml","xml","XML"),("yaml","yaml","YAML"),("zig","zig","Zig"),
];

impl App{
    pub(crate) fn set_document_language(&mut self,ix:usize,language_id:&str){
        let Some(doc)=self.docs.get_mut(ix) else{return;};
        let reset=language_id.is_empty();
        let ext=if reset{document::extension(&doc.title)}else{
            LANGUAGES.iter().find(|(_,id,_)|*id==language_id)
                .map_or_else(String::new,|(ext,_,_)|ext.to_string())
        };
        doc.language_id=(!reset).then(||language_id.to_string());
        doc.ext=ext;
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
    pub(super) fn file(&self)->Option<String>{
        if let Self::Language(id)=self{
            LANGUAGES.iter().find(|(_,s,_)|s==id).map(|(ext,_,_)|format!("example.{ext}"))
        }else{None}
    }
}
pub(super) fn choices(app:&App,mode:Action,q:&str)->Vec<(String,String,Setting)>{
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
            let name=if doc.path.is_some() {"Auto Detect by File Name"}else{"Reset Language Mode"};
            put(name,&doc.title,false,Setting::Language(String::new()));
            let mut ids=HashSet::new();
            for (_,id,label) in LANGUAGES{
                put(label,id,selected==*id,Setting::Language(id.to_string()));
                ids.insert(*id);
            }
            for package in app.extensions.packages.iter().filter(|p|p.enabled){
                for id in &package.languages{
                    if ids.insert(id) && !id.is_empty() && id.len()<=128{
                        put(id,&package.name,selected==*id,Setting::Language(id.to_owned()));
                    }
                }
            }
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
