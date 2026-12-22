//! Public catalogs. Reading metadata never installs or starts an executable.
//! Icons are limited to specific first-party CDNs, and skill contents are
//! staged separately so the user can inspect them before installation.
use super::*;
use serde_json::Value;
use sha2::{Digest,Sha256};
use std::io::{Cursor,Read,Write};
use url::Url;

const ACP:&str="https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const MCP:&str="https://registry.modelcontextprotocol.io/v0.1/servers";
const SKILLS:&str="https://skills.sh/api/search";
const MIB:u64=1024*1024;
type Result<T>=std::result::Result<T,String>;

#[derive(Debug,Clone,Copy,PartialEq,Eq,Default,Serialize,Deserialize)]
pub enum Kind { #[default] Agent, Mcp, Skill }
impl Kind {
    pub fn label(self)->&'static str{match self{Self::Agent=>"Agents",Self::Mcp=>"MCP Servers",Self::Skill=>"Skills"}}
    pub fn source(self)->&'static str{match self{Self::Agent=>"ACP Registry",Self::Mcp=>"MCP Registry",Self::Skill=>"skills.sh"}}
    pub fn symbol(self)->&'static str{match self{Self::Agent=>icons::AGENT,Self::Mcp=>"\u{ec47}",Self::Skill=>icons::LIBRARY}}
}
#[derive(Debug,Clone,Default,Serialize,Deserialize,PartialEq,Eq)]
pub struct Input{
    pub name:String,
    pub required:bool,
    pub description:String,
    pub secret:bool,
}
#[derive(Debug,Clone,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="type",rename_all="camelCase")]
pub enum Source {
    Npx{package:String},
    Uvx{package:String},
    Http{url:String},
    Download{url:String,digest:String,entry:String},
    Local{program:PathBuf},
    Skill{repo:String,slug:String},
    #[default] Manual,
}
impl Source{
    pub fn label(&self)->&'static str{
        match self {
            Self::Npx{..}=>"npm",
            Self::Uvx{..}=>"uvx",
            Self::Http{..}=>"HTTPS",
            Self::Download{..}=>"Binary",
            Self::Local{..}=>"Local",
            Self::Skill{..}=>"GitHub",
            Self::Manual=>"Manual",
        }
    }
    pub fn display(&self,args:&[String])->String {
        let start=match self{
            Self::Npx{package}=>format!("npx --yes {package}"),
            Self::Uvx{package}=>format!("uvx {package}"),
            Self::Http{url}=>url.clone(),
            Self::Download{entry,..}=>entry.clone(),
            Self::Local{program}=>program.display().to_string(),
            Self::Skill{repo,slug}=>format!("{repo} / {slug}"),
            Self::Manual=>"Choose an installed executable".into(),
        };
        if args.is_empty(){return start;}
        format!("{start}  {}",args.iter().map(|arg|format!("{arg:?}")).collect::<Vec<_>>().join(" "))
    }
}
#[derive(Debug,Clone,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(default)]
pub struct Item {
    pub kind:Kind,
    pub id:String,
    pub name:String,
    pub description:String,
    pub version:String,
    pub repository:Option<String>,
    pub icon:Option<String>,
    pub source:Source,
    pub args:Vec<String>,
    pub inputs:Vec<Input>,
    pub installs:Option<u64>,
    pub note:String,
}
impl Item{
    pub fn key(&self)->String{ format!("{:?}/{}",self.kind,self.id) }
}
#[derive(Default)]
pub struct Page{
    pub items:Vec<Item>,
    pub next:Option<String>,
}
pub fn data_root()->Result<PathBuf>{
    let p=Settings::path().ok_or("Cannot find local settings")?;
    Ok(p.parent().ok_or("No settings directory")?.join("agents"))
}
fn clean(value:&Value,n:usize)->String{
    value.as_str().unwrap_or("").trim().chars().filter(|c|!c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(n).collect()
}
fn word(s:&str)->bool{
    !s.is_empty() && s.len()<=150 && !s.starts_with(['-','.']) && !s.ends_with('.') &&
        s.chars().all(|c|c.is_ascii_alphanumeric() || matches!(c,'.'|'-'|'_'))
}
fn slug(s:&str)->bool{
    s.split_once('/').is_some_and(|(a,b)|word(a)&&word(b))
}
pub fn valid_npm(s:&str)->bool {
    let Some((name,version))=s.rsplit_once('@') else{return false;};
    let npm_name=if let Some(scoped)=name.strip_prefix('@'){slug(scoped)}else{word(name)};
    npm_name && version.starts_with(|c:char|c.is_ascii_digit()) && version.len()<=128 &&
        version.chars().all(|c|c.is_ascii_alphanumeric() || matches!(c,'-'|'+'|'.'|'_'))
}
pub fn remote(s:&str)->Option<Url>{
    let url=Url::parse(s).ok()?;
    (url.scheme()=="https" && url.host_str().is_some() && url.username().is_empty() &&
        url.password().is_none() && url.fragment().is_none() && s.len()<=2048 &&
        !s.contains(['{','}','\n','\r','\\'])).then_some(url)
}
fn repository(s:&Value)->Option<String>{
    let url=remote(s.as_str()?)?;
    (url.query().is_none() && url.port().is_none()).then(||url.to_string())
}
fn github_icon(repo:&str)->Option<String>{
    let url=remote(repo)?;
    if url.host_str()!=Some("github.com"){return None;}
    let owner=url.path_segments()?.next()?;
    word(owner).then(||format!("https://avatars.githubusercontent.com/{owner}?s=96"))
}
fn value_args(v:&Value)->Vec<String>{
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
        .filter(|s|s.len()<=2048 && !s.contains('\0')).take(64).map(str::to_owned).collect()
}
fn parse_acp(value:&Value,query:&str)->Page{
    let platform=match std::env::consts::OS {"macos"=>"darwin",other=>other};
    let target=format!("{platform}-{}",std::env::consts::ARCH);
    let query=query.to_lowercase();
    let mut items:Vec<_>=value["agents"].as_array().into_iter().flatten().take(2000).filter_map(|v|{
        let id=clean(&v["id"],128);
        let name=clean(&v["name"],100);
        let description=clean(&v["description"],750);
        if !word(&id) || name.is_empty() || !format!("{name} {id} {description}").to_lowercase().contains(&query){return None;}
        let d=&v["distribution"];
        let binary=&d["binary"][&target];
        let npx=clean(&d["npx"]["package"],260);
        let uvx=clean(&d["uvx"]["package"],260);
        let mut note=String::new();
        let (source,args)=if valid_npm(&npx){
            (Source::Npx{package:npx},value_args(&d["npx"]["args"]))
        }else if let Some((p,ver))=uvx.split_once("==").or_else(||uvx.split_once('@'))
            && word(p) && word(ver) && ver.starts_with(|c:char|c.is_ascii_digit()){
            (Source::Uvx{package:format!("{p}=={ver}")},value_args(&d["uvx"]["args"]))
        }else if let Some(url)=binary["archive"].as_str().and_then(remote)
            && let Some(digest)=binary["sha256"].as_str().filter(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit()))
            && let Some(entry)=binary["cmd"].as_str().map(|s|s.trim_start_matches("./").replace('\\',"/")).filter(|s|safe_name(s)) {
            (Source::Download{url:url.to_string(),digest:digest.to_ascii_lowercase(),entry},value_args(&binary["args"]))
        }else{
            note="No pinned download available for this platform. Select the local executable from its publisher.".into();
            (Source::Manual,value_args(&binary["args"]))
        };
        let repo=repository(&v["repository"]);
        let icon=repository(&v["icon"]).filter(|s|s.starts_with("https://cdn.agentclientprotocol.com/registry/"))
            .or_else(||github_icon(repo.as_deref()?));
        Some(Item{kind:Kind::Agent,id,name,description,version:clean(&v["version"],64),source,args,
                  icon,repository:repo,note,..Default::default()})
    }).collect();
    items.sort_by_key(|i|match i.id.as_str(){"codex-acp"=>0,"claude-acp"=>1,"gemini"=>2,"github-copilot-cli"=>3,"opencode"=>4,_=>5});
    Page{items,next:None}
}
pub fn valid_env(s:&str)->bool{
    !s.is_empty() && s.len()<128 && !s.starts_with(|c:char|c.is_ascii_digit()) &&
        s.bytes().all(|c|c.is_ascii_alphanumeric() || c==b'_')
}
fn inputs(v:&Value,is_header:bool)->Vec<Input>{
    v.as_array().into_iter().flatten().take(32).filter_map(|i|{
        let name=clean(&i["name"],128);
        if !valid_env(&name) && !(is_header && word(&name)){return None;}
        Some(Input{name,required:i["isRequired"].as_bool().unwrap_or(false),description:clean(&i["description"],250),
            secret:i["isSecret"].as_bool().unwrap_or(is_header)})
    }).collect()
}
fn parse_mcp(value:&Value)->Page{
    let mut ids=HashSet::new();
    let items=value["servers"].as_array().into_iter().flatten().take(100).filter_map(|entry|{
        let v=&entry["server"];
        let id=clean(&v["name"],200);
        if id.is_empty() || !ids.insert(id.clone()){return None;}
        let mut name=clean(&v["title"],120);
        if name.is_empty(){name=id.rsplit('/').next().unwrap_or(&id).replace('-', " ");}
        let repo=repository(&v["repository"]["url"]).or_else(||repository(&v["websiteUrl"]));
        let icon=v["icons"].as_array().into_iter().flatten().find_map(|e|repository(&e["src"]).filter(|s|safe_icon(s)))
            .or_else(||github_icon(repo.as_deref()?));
        let mut item=Item{kind:Kind::Mcp,id,name,description:clean(&v["description"],800),version:clean(&v["version"],72),
            repository:repo,icon,..Default::default()};
        for p in v["packages"].as_array().into_iter().flatten(){
            if p["registryType"]!="npm" || p["transport"]["type"]!="stdio" {continue;}
            if p["registryBaseUrl"].as_str().is_some_and(|s|s.trim_end_matches('/')!="https://registry.npmjs.org"){continue;}
            let pack=format!("{}@{}",clean(&p["identifier"],192),clean(&p["version"],128));
            if !valid_npm(&pack){continue;}
            item.source=Source::Npx{package:pack};
            item.inputs=inputs(&p["environmentVariables"],false);
            for arg in p["packageArguments"].as_array().into_iter().flatten().take(48){
                if arg["type"]=="named" && let Some(key)=arg["name"].as_str().filter(|s|s.starts_with('-')){item.args.push(key.to_owned());}
                if let Some(s)=arg["value"].as_str().filter(|s| !s.contains(['{','}']) && !s.is_empty()){item.args.push(s.to_owned());}
                else if arg["isRequired"]==true {item.note="This server needs arguments. Review its documentation and fill them in before connecting.".into();}
            }
            return Some(item);
        }
        for r in v["remotes"].as_array().into_iter().flatten() {
            if r["type"]=="streamable-http" && let Some(url)=r["url"].as_str().and_then(remote)
                && url.query().is_none(){
                item.source=Source::Http{url:url.to_string()};
                item.inputs=inputs(&r["headers"],true);
                return Some(item);
            }
        }
        item.note="This package needs a custom local installation. Choose its executable after installing it.".into();
        Some(item)
    }).collect();
    Page{items,next:value["metadata"]["nextCursor"].as_str().filter(|s|!s.is_empty() && s.len()<=1024).map(str::to_owned)}
}
fn parse_skills(value:&Value)->Page{
    let items=value["skills"].as_array().into_iter().flatten().take(100).filter_map(|v|{
        let repo=clean(&v["source"],220);
        let id=clean(&v["skillId"],120);
        if !slug(&repo) || !word(&id){return None;}
        let url=format!("https://github.com/{repo}");
        Some(Item{kind:Kind::Skill,id:format!("{repo}/{id}"),name:id.clone(),
            description:repo.clone(),version:"HEAD".into(),icon:github_icon(&url),
            repository:Some(url),installs:v["installs"].as_u64(),source:Source::Skill{repo,slug:id},
            ..Default::default()})
    }).collect();
    Page{items,next:None}
}

fn safe_icon(s:&str)->bool{
    remote(s).is_some_and(|url|url.port().is_none() && match url.host_str(){
        Some("cdn.agentclientprotocol.com")=>url.path().starts_with("/registry/"),
        Some("avatars.githubusercontent.com"|"raw.githubusercontent.com")=>true,
        _=>false,
    })
}
fn bytes(url:&str,limit:u64,seconds:u64)->Result<Vec<u8>>{
    let response=marketplace::agent(seconds).get(url).call().map_err(|_|"Could not reach the registry over HTTPS")?;
    if !response.status().is_success(){return Err(format!("Registry returned HTTP {}",response.status().as_u16()));}
    response.into_body().with_config().limit(limit).read_to_vec().map_err(|_|"Download incomplete or too large".into())
}
pub fn search(kind:Kind,q:&str,cursor:Option<&str>)->Result<Page>{
    let query=q.trim();
    if query.len()>250{return Err("Use a shorter search".into());}
    let mut url=Url::parse(match kind{Kind::Agent=>ACP,Kind::Mcp=>MCP,Kind::Skill=>SKILLS}).unwrap();
    match kind{
        Kind::Agent=>{},
        Kind::Mcp=>{
            url.query_pairs_mut().append_pair("limit","40").append_pair("version","latest");
            if !query.is_empty(){url.query_pairs_mut().append_pair("search",query);}
            if let Some(cursor)=cursor {url.query_pairs_mut().append_pair("cursor",cursor);}
        }
        Kind::Skill=>{
            if query.is_empty(){return Ok(Page::default());}
            url.query_pairs_mut().append_pair("q",query).append_pair("limit","40");
        }
    }
    let body=bytes(url.as_str(),6*MIB,25)?;
    let v:Value=serde_json::from_slice(&body).map_err(|_|"Unexpected registry response")?;
    match kind{
        Kind::Agent if v["agents"].is_array()=>Ok(parse_acp(&v,query)),
        Kind::Mcp if v["servers"].is_array()=>Ok(parse_mcp(&v)),
        Kind::Skill if v["skills"].is_array()=>Ok(parse_skills(&v)),
        _=>Err("Registry response is missing its results".into()),
    }
}
pub fn icon(url:&str)->Option<ColorImage>{
    if !safe_icon(url){return None;}
    let data=bytes(url,MIB,9).ok()?;
    crate::art::decode(&data,112)
}

fn safe_name(path:&str)->bool {
    !path.is_empty() && path.len()<=500 && !path.contains(['\\',':','\0']) && path.split('/').count()<=16 &&
        path.split('/').all(|c|{
            let stem=c.split('.').next().unwrap_or("").to_ascii_uppercase();
            !c.is_empty() && c!="." && c!=".." && !c.ends_with(['.',' ']) && c.len()<=200
                && !c.eq_ignore_ascii_case(".git") && !c.chars().any(|c|c.is_control() || matches!(c,'*'|'?'|'"'|'<'|'>'|'|'))
                && !matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|"LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9")
        })
}
fn io_error(e:impl std::fmt::Display)->String{e.to_string()}
fn hex_digest(bytes:&[u8])->String {use std::fmt::Write;let mut s=String::new();for b in bytes{let _=write!(s,"{b:02x}");}s}
fn digest_id(id:&str)->String{hex_digest(&Sha256::digest(id.as_bytes()))[..18].into()}
fn safe_child(base:&Path,path:&Path)->bool{
    matches!((base.canonicalize(),path.canonicalize()),(Ok(base),Ok(full)) if full.starts_with(&base))
}
fn child_dir(base:&Path,name:&str)->Result<PathBuf>{
    let path=base.join(name);
    fs::create_dir_all(&path).map_err(io_error)?;
    if !safe_child(base,&path){return Err("Directory points outside the installation".into());}
    Ok(path)
}

#[derive(Clone,Debug)]
pub struct Skill{
    pub name:String,
    pub description:String,
    pub path:PathBuf,
    pub source:String,
}
impl Skill{
    pub fn read(&self)->Result<String>{read_skill(&self.path)}
}
fn read_skill(path:&Path)->Result<String>{
    let meta=path.symlink_metadata().map_err(io_error)?;
    if !meta.file_type().is_file() || meta.len()>512*1024{return Err("Expected a text SKILL.md under 512 KiB".into());}
    let text=fs::read_to_string(path).map_err(io_error)?;
    if text.contains('\0'){return Err("Invalid skill contents".into());}
    Ok(text)
}
fn skill_meta(text:&str)->Result<(String,String)>{
    let text=text.trim_start_matches('\u{feff}').replace("\r\n","\n");
    let header=text.strip_prefix("---\n").and_then(|s|s.split_once("\n---").map(|v|v.0))
        .filter(|s|s.len()<=16_384).ok_or("Missing SKILL.md front matter")?;
    let docs=yaml_rust::YamlLoader::load_from_str(header).map_err(|_|"Invalid skill metadata")?;
    let first=docs.first().ok_or("Missing skill information")?;
    let name=first["name"].as_str().filter(|n|word(n)).ok_or("Unsupported skill name")?;
    let description=first["description"].as_str().filter(|s|!s.trim().is_empty()).ok_or("Missing skill description")?;
    Ok((name.into(),description.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(1200).collect()))
}
pub fn discover(workspace:Option<&Path>)->Vec<Skill>{
    let mut paths=Vec::new();
    if let Some(root)=workspace{
        for which in [".agents/skills",".github/skills",".claude/skills"]{
            let d=root.join(which);
            if safe_child(root,&d){paths.push((d,"Project"));}
        }
    }
    if let Ok(base)=data_root(){paths.push((base.join("skills"),"Oxide"));}
    if let Some(home)=std::env::home_dir(){
        for which in [".agents/skills",".claude/skills"]{paths.push((home.join(which),"Personal"));}
    }
    let mut out=Vec::new();
    let mut used=HashSet::new();
    for (base,source) in paths{
        let Ok(entries)=fs::read_dir(&base) else{continue;};
        for entry in entries.flatten().take(400) {
            let path=entry.path().join("SKILL.md");
            if !entry.file_type().is_ok_and(|t|t.is_dir()) || !safe_child(&base,&path){continue;}
            if let Ok(text)=read_skill(&path) && let Ok((name,description))=skill_meta(&text)
                && used.insert(path.clone()){
                out.push(Skill{name,description,path,source:source.into()});
            }
        }
    }
    out.sort_by_key(|s|s.name.to_lowercase());
    out
}
pub struct Preview{
    pub name:String,
    pub description:String,
    pub body:String,
    pub repository:String,
    pub commit:String,
    pub files:Vec<(String,Vec<u8>)>,
}
impl Preview{
    pub fn install(self,root:&Path)->Result<Skill>{
        let base=child_dir(root,"skills")?;
        let dir=base.join(format!("{}-{}",self.name,digest_id(&self.repository)));
        if dir.exists(){return Err("This skill is already installed. Remove it first to install a new revision.".into());}
        let stage=tempfile::Builder::new().prefix(".skill-").tempdir_in(&base).map_err(io_error)?;
        for (rel,content) in &self.files {
            if !safe_name(rel){return Err("Unsafe skill file name".into());}
            let dst=stage.path().join(rel);
            fs::create_dir_all(dst.parent().unwrap()).map_err(io_error)?;
            let mut f=fs::OpenOptions::new().create_new(true).write(true).open(dst).map_err(io_error)?;
            f.write_all(content).map_err(io_error)?;
        }
        let source=serde_json::json!({"repository":self.repository,"revision":self.commit});
        let mut stamp=fs::OpenOptions::new().create_new(true).write(true).open(stage.path().join(".oxide-origin.json")).map_err(io_error)?;
        stamp.write_all(source.to_string().as_bytes()).map_err(io_error)?;
        drop(stamp);
        fs::rename(stage.path(),&dir).map_err(io_error)?;
        Ok(Skill{name:self.name,description:self.description,path:dir.join("SKILL.md"),source:"Oxide".into()})
    }
}
pub fn remove_skill(skill:&Skill)->Result<()> {
    let owned=data_root()?.join("skills");
    let dir=skill.path.parent().ok_or("Missing skill folder")?;
    if skill.source!="Oxide" || dir.parent()!=Some(&owned) || !safe_child(&owned,dir)
        || !dir.join(".oxide-origin.json").is_file() || dir.symlink_metadata().map_err(io_error)?.file_type().is_symlink(){
        return Err("Only skills installed by Oxide can be removed here.".into());
    }
    // Move the entire folder into a local recovery directory, including user edits.
    let recovery=child_dir(&data_root()?,"removed-skills")?;
    let name=format!("{}-{}",skill.name,std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    fs::rename(dir,recovery.join(name)).map_err(io_error)
}
pub fn preview(repo:&str,id:&str)->Result<Preview>{
    if !slug(repo) || !word(id){return Err("Unsupported skill source".into());}
    let zip=bytes(&format!("https://codeload.github.com/{repo}/zip/HEAD"),64*MIB,60)?;
    preview_zip(repo,id,zip)
}
fn preview_zip(repo:&str,id:&str,data:Vec<u8>)->Result<Preview>{
    let mut zip=zip::ZipArchive::new(Cursor::new(data)).map_err(io_error)?;
    if zip.len()>25_000 {return Err("Repository contains too many files".into());}
    let commit=String::from_utf8_lossy(zip.comment()).chars().filter(char::is_ascii_hexdigit).take(64).collect();
    let mut roots:Vec<String>=zip.file_names().filter_map(|path|{
        let path=path.ok()?;
        let path=path.strip_suffix("/SKILL.md")?;
        let dir=path.rsplit('/').next()?;
        (dir.eq_ignore_ascii_case(id) || path.split('/').count()==1 && repo.rsplit('/').next()==Some(id))
            .then(||format!("{path}/"))
    }).collect();
    roots.sort_by_key(|s|(!s.contains("/skills/"),s.len()));
    let prefix=roots.first().ok_or("The selected skill is missing from this repository revision")?.clone();
    let mut files=Vec::new();
    let mut used=HashSet::new();
    let mut size=0;
    for n in 0..zip.len(){
        let mut file=zip.by_index(n).map_err(io_error)?;
        if file.is_dir(){continue;}
        let Some(rel)=file.name().map_err(io_error)?.strip_prefix(&prefix).map(str::to_owned) else{continue;};
        if !safe_name(&rel) || file.unix_mode().is_some_and(|m|m & 0o170000 == 0o120000)
            || !used.insert(rel.to_lowercase()) {return Err("Unsafe, linked or duplicate skill file".into());}
        if files.len()>=256 || file.size()>4*MIB || file.enclosed_name().is_none(){return Err("Skill package exceeds file limits".into());}
        let mut body=Vec::new();
        (&mut file).take(4*MIB+1).read_to_end(&mut body).map_err(io_error)?;
        size+=body.len();
        if size>16*1024*1024 || body.len() as u64!=file.size(){return Err("Skill package exceeds size limits".into());}
        files.push((rel,body));
    }
    let raw=files.iter().find(|f|f.0=="SKILL.md").map(|f|&f.1).filter(|b|b.len()<=512*1024).ok_or("Missing or oversized SKILL.md")?;
    let body=std::str::from_utf8(raw).map_err(io_error)?.to_owned();
    let (name,description)=skill_meta(&body)?;
    Ok(Preview{name,description,body,files,commit,repository:repo.into()})
}

/// Fetch a checksum-pinned executable. Extract only the one declared executable.
/// No archive-controlled path is used as a destination.
pub fn install_binary(item:&Item)->Result<PathBuf>{
    let Source::Download{url,digest,entry}=&item.source else{return Err("Not a binary release".into());};
    if !safe_name(entry) || digest.len()!=64 || !digest.bytes().all(|c|c.is_ascii_hexdigit()) {return Err("Invalid release metadata".into());}
    let mut address=remote(url).ok_or("Expected an HTTPS release URL")?;
    let root=data_root()?;
    let dir=child_dir(&root,"binaries")?;
    let client=marketplace::agent(150);
    let mut archive=tempfile::tempfile_in(&dir).map_err(io_error)?;
    let mut network=false;
    for _ in 0..5{
        let res=client.get(address.as_str()).call().map_err(|_|"Release download failed")?;
        if res.status().is_redirection(){
            let dest=res.headers().get("location").and_then(|v|v.to_str().ok()).and_then(remote).ok_or("Invalid release redirect")?;
            if dest.host_str()!=address.host_str() && !matches!(dest.host_str(),Some("release-assets.githubusercontent.com"|"objects.githubusercontent.com")){
                return Err("Redirected to an unexpected release host".into());
            }
            address=dest;
            continue;
        }
        if res.status().as_u16()!=200{return Err(format!("Release returned HTTP {}",res.status().as_u16()));}
        let mut reader=res.into_body().into_reader().take(384*MIB+1);
        let mut chunk=[0;65536];
        let mut total=0u64;
        let mut hasher=Sha256::new();
        loop{
            let n=reader.read(&mut chunk).map_err(io_error)?;
            if n==0{break;}
            total+=n as u64;
            if total>384*MIB{return Err("The release exceeds 384 MiB".into());}
            hasher.update(&chunk[..n]);
            archive.write_all(&chunk[..n]).map_err(io_error)?;
        }
        if hex_digest(&hasher.finalize())!=*digest{return Err("Release failed SHA-256 verification".into());}
        network=true;
        break;
    }
    if !network{return Err("Too many release redirects".into());}
    let mut temp=tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
    extract_binary(archive,entry,temp.as_file_mut())?;
    temp.as_file_mut().sync_all().map_err(io_error)?;
    #[cfg(unix)]{
        use std::os::unix::fs::PermissionsExt;
        temp.as_file().set_permissions(fs::Permissions::from_mode(0o755)).map_err(io_error)?;
    }
    let file=dir.join(format!("{}-{}{}",digest_id(&item.id),digest,std::env::consts::EXE_SUFFIX));
    temp.persist(&file).map_err(|e|io_error(e.error))?;
    Ok(file)
}
fn extract_binary(mut file:fs::File,entry:&str,out:&mut fs::File)->Result<()> {
    use std::io::Seek;
    let mut header=[0;4];
    file.rewind().map_err(io_error)?;
    file.read_exact(&mut header).map_err(io_error)?;
    file.rewind().map_err(io_error)?;
    let copy=|src:&mut dyn Read, dest:&mut fs::File|->Result<()>{
        let size=std::io::copy(&mut src.take(600*MIB+1),dest).map_err(io_error)?;
        if size==0 || size>600*MIB {return Err("Unexpected executable size".into());}
        Ok(())
    };
    if header.starts_with(b"PK"){
        let mut z=zip::ZipArchive::new(file).map_err(io_error)?;
        if z.len()>20_000{return Err("Too many archive entries".into());}
        let mut item=z.by_name(entry)
            .map_err(|_|"Agent executable is missing from this ZIP")?;
        if !item.is_file() || item.unix_mode().is_some_and(|m|m & 0o170000 == 0o120000){
            return Err("Agent release does not point to a regular file".into());
        }
        return copy(&mut item,out);
    }
    if header.starts_with(&[0x1f,0x8b]){
        let mut tar=tar::Archive::new(flate2::read::GzDecoder::new(file).take(850*MIB));
        for f in tar.entries().map_err(io_error)?.take(20_000){
            let mut item=f.map_err(io_error)?;
            if item.header().entry_type().is_file() && item.path().map_err(io_error)?.as_ref()==Path::new(entry) {
                return copy(&mut item,out);
            }
        }
        return Err("Agent executable is missing from this archive".into());
    }
    if header.starts_with(b"MZ") || header==*b"\x7fELF" || header==[0xcf,0xfa,0xed,0xfe] || header==[0xca,0xfe,0xba,0xbe]{
        return copy(&mut file,out);
    }
    Err("Unsupported release format. Choose an installed executable.".into())
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn catalogs_must_not_be_interpreted_as_commands(){
        for bad in ["-foo@1.2.3","sh -c@1.0", "bar@latest","foo;curl@1","file:///tmp/archive@2","@foo/bar@1&calc"]{
            assert!(!valid_npm(bad));
        }
        for good in ["@agentclientprotocol/codex-acp@2.16.1","sample@1.3.2-alpha.4"]{assert!(valid_npm(good));}
        let catalog=json!({"agents":[{"name":"Sample","id":"sample","distribution":{"npx":{"package":"x@latest"}}}]});
        assert_eq!(parse_acp(&catalog,"sam").items[0].source,Source::Manual);
        assert!(parse_acp(&catalog,"absent").items.is_empty());
        assert!(!safe_icon("https://127.0.0.1/logo.png"));
        assert!(!safe_icon("https://raw.githubusercontent.com@a.bad/icon.png"));
        assert!(remote("file:///tmp/server").is_none());
    }
    #[test]
    fn registry_parses_streamable_http_and_package_server(){
        let catalog=json!({"servers":[{"server":{"name":"io.example/tool","remotes":[{"type":"streamable-http","url":"https://example.org/tools"}]}},
            {"server":{"name":"io.example/npm","packages":[{"registryType":"npm","identifier":"@sample/mcp","version":"2.1.0","transport":{"type":"stdio"},
            "environmentVariables":[{"name":"TOKEN","isSecret":true,"isRequired":true}]}]}}],"metadata":{"nextCursor":"next"}});
        let p=parse_mcp(&catalog);
        assert!(matches!(p.items[0].source,Source::Http{..}));
        assert_eq!(p.items[1].source,Source::Npx{package:"@sample/mcp@2.1.0".into()});
        assert!(p.items[1].inputs[0].required);
        assert_eq!(p.next.as_deref(),Some("next"));
    }
    fn archive(extra:&str)->Vec<u8>{
        let mut z=zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (f,data) in [("SKILL.md","---\nname: sample\ndescription: Check files\n---\n# Test"),(extra,"reference")] {
            z.start_file(format!("demo-HEAD/skills/sample/{f}"),zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }
    #[test]
    fn skill_package_is_inspected_before_install(){
        for path in ["../other","/absolute","..\\outside","con.txt","scripts/.git/config","folder/other:BAD"]{
            assert!(preview_zip("oxide/demo","sample",archive(path)).is_err(),"{path}");
        }
        let p=preview_zip("oxide/demo","sample",archive("docs/about.md")).unwrap();
        assert_eq!(p.name,"sample");assert_eq!(p.files.len(),2);
        let dir=tempfile::tempdir().unwrap();
        let skill=p.install(dir.path()).unwrap();
        assert!(skill.read().unwrap().ends_with("# Test"));
        assert!(skill.path.parent().unwrap().join("docs/about.md").is_file());
    }
    #[test]
    #[ignore="Read-only metadata, public image and skill archive requests"]
    fn public_catalogs_live(){
        let agents=search(Kind::Agent,"",None).unwrap();
        let servers=search(Kind::Mcp,"filesystem",None).unwrap();
        let skills=search(Kind::Skill,"rust",None).unwrap();
        let code=agents.items.iter().find(|i|i.id=="codex-acp").unwrap();
        assert!(matches!(code.source,Source::Npx{..}));
        assert!(icon(code.icon.as_ref().unwrap()).is_some());
        assert!(servers.items.iter().any(|i|!matches!(i.source,Source::Manual)));
        assert!(!skills.items.is_empty());
        let p=preview("anthropics/skills","pdf").unwrap();
        assert_eq!(p.name,"pdf");
        println!("{} agents, {} servers for filesystem, {} Rust skills. Preview has {} files.",
            agents.items.len(),servers.items.len(),skills.items.len(),p.files.len());
    }
}
