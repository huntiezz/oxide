//! File detection and per-language settings. The bundled dictionary comes
//! from the same Code – OSS tag as the compatibility workbench.
use super::*;
use globset::{GlobBuilder,GlobMatcher};
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub(crate) struct Mode {
    pub id:String,
    pub ext:String,
    pub aliases:Vec<String>,
    extensions:Vec<String>,
    filenames:Vec<String>,
    patterns:Vec<String>,
}
impl Mode{
    pub(crate) fn label(&self)->&str{&self.aliases[0]}

}

struct Catalog {
    modes:Vec<Mode>,
    ids:HashMap<String,usize>,
    filenames:HashMap<String,usize>,
    extensions:HashMap<String,usize>,
    patterns:Vec<(GlobMatcher,bool,usize)>,
    suffixes:Vec<(String,usize)>,
}

fn matcher(pattern:&str)->Option<GlobMatcher>{
    if pattern.is_empty() || pattern.len()>512 || pattern.contains('\0'){return None;}
    GlobBuilder::new(pattern).case_insensitive(true).literal_separator(true)
        .backslash_escape(false).build().ok().map(|g|g.compile_matcher())
}
static CATALOG:LazyLock<Catalog>=LazyLock::new(||{
    let mut c=Catalog{
        modes:serde_json::from_str(include_str!("../assets/languages.json")).expect("bundled languages"),
        ids:HashMap::new(),filenames:HashMap::new(),extensions:HashMap::new(),
        patterns:Vec::new(),suffixes:Vec::new(),
    };
    for (i,mode) in c.modes.iter().enumerate(){
        c.ids.insert(mode.id.clone(),i);
        for f in &mode.filenames{c.filenames.insert(f.to_ascii_lowercase(),i);}
        for ext in &mode.extensions{
            let lower=ext.to_ascii_lowercase();
            if let Some(key)=lower.strip_prefix('.') && !key.contains('.') {
                c.extensions.entry(key.to_owned()).or_insert(i);
            }
            c.suffixes.push((lower,i));
        }
        for pat in &mode.patterns{
            if let Some(glob)=matcher(pat){
                c.patterns.push((glob,pat.contains('/'),i));
            }
        }
    }
    for (i,mode) in c.modes.iter().enumerate(){c.extensions.insert(mode.ext.clone(),i);}
    c.suffixes.sort_by_key(|(name,_)|std::cmp::Reverse(name.len()));
    c
});

pub(crate) fn all()->&'static [Mode]{&CATALOG.modes}
pub(crate) fn by_id(id:&str)->Option<&'static Mode>{
    CATALOG.ids.get(id).map(|&i|&CATALOG.modes[i])
}
pub(crate) fn by_extension(ext:&str)->Option<&'static Mode>{
    CATALOG.extensions.get(ext).map(|&i|&CATALOG.modes[i])
}

pub(crate) fn detect(path:&Path)->Option<&'static Mode>{
    let name=path.file_name()?.to_str()?.to_ascii_lowercase();
    let c=&*CATALOG;
    if let Some(&ix)=c.filenames.get(&name){return Some(&c.modes[ix]);}
    let normalized=path.to_string_lossy().replace('\\',"/");
    for (pat,relative,i) in &c.patterns{
        if pat.is_match(if *relative{&normalized}else{&name}) {return Some(&c.modes[*i]);}
    }
    c.suffixes.iter().find(|(ext,_)|name.ends_with(ext)).map(|(_,i)|&c.modes[*i])
}

fn shebang(d:&Doc)->Option<&'static Mode>{
    let first=d.b.rope.get_line(0)?;
    let first=first.slice(..first.len_chars().min(160)).to_string();
    let mut words=first.strip_prefix("#!")?.split_whitespace();
    let mut exe=words.next()?.rsplit('/').next()?;
    if exe=="env" {exe=words.find(|s|!s.starts_with('-') && !s.contains('='))?;}
    let id=match exe.trim_end_matches(|c:char|c.is_ascii_digit()||c=='.'){
        "python"|"pypy"=>"python","node"|"nodejs"|"bun"=>"javascript","ruby"=>"ruby",
        "sh"|"bash"|"zsh"|"fish"|"ksh"|"dash"=>"shellscript","pwsh"=>"powershell",
        "perl"=>"perl","php"=>"php","lua"=>"lua",_=>return None,
    };
    by_id(id)
}

#[derive(Clone,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default)]
pub(crate) struct Preferences{
    pub tab_size:Option<usize>,
    pub insert_spaces:Option<bool>,
    pub quick_suggestions:Option<bool>,
    pub minimap:Option<bool>,
    pub sticky_scroll:Option<bool>,
    pub line_numbers:Option<bool>,
}
#[derive(Default,Serialize,Deserialize)]
#[serde(default)]
pub(crate) struct Modes{
    pub associations:BTreeMap<String,String>,
    pub overrides:BTreeMap<String,Preferences>,
}

pub(crate) fn pattern_for(doc:&Doc)->Option<String>{
    let filename=doc.path.as_deref()?.file_name()?.to_str()?;
    if filename.contains(['?','*','[',']','{','}']) {return None;}
    Some(match Path::new(filename).extension().and_then(|s|s.to_str()).filter(|s|!s.is_empty()){
        Some(ext)=>format!("*.{ext}"),None=>filename.to_owned(),
    })
}

impl Modes{
    fn association(&self,path:&Path)->Option<&str>{
        if self.associations.is_empty(){return None;}
        let name=path.file_name()?.to_str()?;
        let normalized=path.to_string_lossy().replace('\\',"/");
        self.associations.iter().filter(|(pattern,_)|{
            let p=pattern.replace('\\',"/");
            let input=if p.contains('/') {normalized.as_str()} else{name};
            matcher(&p).is_some_and(|glob|glob.is_match(input))
        }).max_by_key(|(pattern,_)|(!pattern.contains(['*','?','[','{']),pattern.len())).map(|(_,id)|id.as_str())
    }
    pub fn rules(&self,d:&Doc)->Option<&Preferences>{
        let id=d.language_id.as_deref().unwrap_or_else(||import::language(&d.ext));
        self.overrides.get(id)
    }
    pub fn apply_indentation(&self,d:&mut Doc){
        if let Some(p)=self.rules(d){
            if let Some(n)=p.tab_size{d.b.tab_size=n.clamp(1,16);}
            if let Some(spaces)=p.insert_spaces{d.b.spaces=spaces;}
        }
    }
    pub fn configure(&self,d:&mut Doc,explicit:&str){
        let path=d.path.as_deref().unwrap_or_else(||Path::new(&d.title));
        let id=if explicit.is_empty(){self.association(path)}else{Some(explicit)};
        let raw=document::extension(&d.title);
        let mode=if let Some(id)=id{by_id(id)}else{detect(path).or_else(||shebang(d))};
        d.ext=match mode{
            Some(m) if id.is_none() && !raw.is_empty() && import::language(&raw)==m.id=>raw,
            Some(m)=>m.ext.clone(),
            None if id.is_some()=>String::new(),
            None=>raw,
        };
        d.language_id=id.map(str::to_owned);
        self.apply_indentation(d);
    }
    pub fn import(&mut self,values:&serde_json::Map<String,serde_json::Value>)->usize{
        let mut count=0;
        if let Some(entries)=values.get("files.associations").and_then(|v|v.as_object()){
            for (pattern,id) in entries.iter().take(256){
                if let Some(id)=id.as_str().filter(|id|!id.is_empty() && id.len()<128)
                    && matcher(pattern).is_some(){
                    self.associations.insert(pattern.to_owned(),id.to_owned());
                    count+=1;
                }
            }
        }
        for (name,table) in values{
            let Some(ids)=name.strip_prefix('[').and_then(|s|s.strip_suffix(']')) else{continue;};
            let Some(table)=table.as_object() else{continue;};
            for id in ids.split("][").filter(|s|!s.is_empty() && s.len()<128){
                let mut p=self.overrides.get(id).cloned().unwrap_or_default();
                if let Some(t)=table.get("editor.tabSize").and_then(|v|v.as_u64()).filter(|n|(1..=16).contains(n)){
                    p.tab_size=Some(t as usize);
                    count+=1;
                }
                for (field,key) in [
                    (&mut p.insert_spaces,"editor.insertSpaces"),
                    (&mut p.minimap,"editor.minimap.enabled"),
                    (&mut p.sticky_scroll,"editor.stickyScroll.enabled"),
                    (&mut p.quick_suggestions,"editor.quickSuggestions"),
                    (&mut p.line_numbers,"editor.lineNumbers"),
                ] {
                    if let Some(enabled)=table.get(key).and_then(|v|match v.as_str(){
                        Some("on"|"relative"|"interval"|"inline")=>Some(true),
                        Some("off")=>Some(false),_=>v.as_bool(),
                    }){*field=Some(enabled);count+=1;}
                }
                if p!=Preferences::default(){self.overrides.insert(id.to_owned(),p);}
            }
        }
        count
    }
}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn pinned_catalog_is_consistent_and_prefers_specific_suffixes(){
        assert_eq!(all().len(),80);
        for m in all(){
            assert_eq!(by_extension(&m.ext).unwrap().id,m.id);
            assert_eq!(by_id(&m.id).unwrap().label(),m.label());
            for pat in &m.patterns{assert!(matcher(pat).is_some(),"{pat}");}
        }
        for (file,id) in [("sample.ts","typescript"),("hello.agent.md","chatagent"),
            ("recipe/SKILL.md","skill"),("subfolder/tsconfig.frontend.json","jsonc"),
            (".github/agents/assistant.md","chatagent"),("Dockerfile","dockerfile"),
            ("Dockerfile.prod","dockerfile"),(".env.test","dotenv"),("init.Fs","fsharp"),
            ("compose.dev.yaml","dockercompose"),("README.md","markdown"),("Makefile","makefile")]{
            assert_eq!(detect(Path::new(file)).map(|mode|mode.id.as_str()),Some(id),"{file}");
        }
    }

    #[test]
    fn preferences_round_trip_and_handle_combined_scopes(){
        let mut prefs=Settings::default();
        let data=serde_json::json!({
            "files.associations":{"*.data":"json","**/src/**/*.data":"typescript","config.data":"jsonc"},
            "[javascript][typescript]":{"editor.tabSize":2,"editor.insertSpaces":false,
                "editor.quickSuggestions":false,"editor.minimap.enabled":false},
            "[jsonc]":{"editor.tabSize":1000},
        });
        assert_eq!(prefs.languages.import(data.as_object().unwrap()),11);
        let prefs:Settings=serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        for (file,mode) in [("work/src/model.data","typescript"),("work/other.data","json"),("work/src/config.data","jsonc")]{
            let mut d=Doc::new("source.data".into(),"",Some(file.into()));
            prefs.languages.configure(&mut d,"");
            assert_eq!(d.language_id.as_deref(),Some(mode));
            if mode=="typescript"{
                assert_eq!(d.ext,"ts");
                assert_eq!(d.b.tab_size,2);
                assert!(!d.b.spaces);
                assert_eq!(prefs.languages.rules(&d).unwrap().minimap,Some(false));
            }
        }
        let mut d=Doc::new("launcher".into(),"#!/usr/bin/env python3\nprint('hi')",Some("launcher".into()));
        prefs.languages.configure(&mut d,"");
        assert_eq!(d.language(),"Python");
        assert_eq!(d.ext,"py");
        assert_eq!(pattern_for(&d).as_deref(),Some("launcher"));
    }
}

