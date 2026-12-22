//! User-scoped agent configuration. Environment mappings store names only.
//! Executable plans are passed to Command directly, never to a shell parser.
use crate::{lsp, mcp, registry::{self, Item, Kind, Source}};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use std::{collections::BTreeMap,env,fs,io::Write,path::{Path,PathBuf},process::Command};

type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,Default)]
#[serde(default)]
pub struct Connection {
    pub item: Item,
    pub attach: bool,
    pub variables:BTreeMap<String,String>,
}
impl Connection {
    pub fn from_item(item:Item)->Self{
        let mut variables=BTreeMap::new();
        for input in &item.inputs{
            variables.insert(input.name.clone(), String::new());
        }
        Self{item,variables,attach:false}
    }
    pub fn label(&self)->String{self.item.source.display(&self.item.args)}
    pub fn validate(&self)->Result<()>{
        if self.item.name.trim().is_empty() || self.item.name.len()>128{return Err("Enter a name up to 128 characters.".into());}
        if self.item.args.len()>96 || self.item.args.iter().any(|a|a.len()>4096 || a.contains('\0')){return Err("Invalid launch arguments.".into());}
        match &self.item.source{
            Source::Npx{package} if registry::valid_npm(package)=>{}
            Source::Uvx{package} if package.contains("==") && !package.starts_with('-') && package.chars().all(|c|c.is_ascii_alphanumeric() || matches!(c,'-'|'_'|'.'|'='))=>{}
            Source::Http{url} if self.item.kind==Kind::Mcp && registry::remote(url).is_some_and(|url|url.query().is_none())=>{}
            Source::Local{program} if program.is_absolute() && program.is_file() =>{
                #[cfg(windows)]
                if !program.extension().is_some_and(|e|e.eq_ignore_ascii_case("exe")){
                    return Err("Choose an executable (.exe). Pass a script as an argument to its interpreter.".into());
                }
            }
            _=>return Err("Choose a local program or a supported secure endpoint.".into()),
        }
        if self.variables.len()>48{return Err("Too many environment variables.".into());}
        for (k,v) in &self.variables{
            if !v.is_empty() && !registry::valid_env(v){return Err("Use an environment variable name, never a secret value.".into());}
            let valid=if matches!(self.item.source,Source::Http{..}){
                !k.is_empty() && k.len()<=128 && k.bytes().all(|c|c.is_ascii_alphanumeric() || c==b'-' || c==b'_')
                    && !matches!(k.to_ascii_lowercase().as_str(),"host"|"origin"|"content-length"|"cookie"|"transfer-encoding"|"connection"|"accept"|"content-type"|"mcp-session-id"|"mcp-protocol-version")
            }else{
                registry::valid_env(k) && !matches!(k.to_ascii_uppercase().as_str(),"PATH"|"LD_PRELOAD"|"DYLD_INSERT_LIBRARIES"|"NODE_OPTIONS"|"NODE_PATH"|"COMSPEC"|"SHELL"|"BASH_ENV"|"ENV")
            };
            if !valid{return Err(format!("Unsupported variable name {k}."));}
        }
        Ok(())
    }
    fn values(&self)->Result<Vec<(String,String)>> {
        let mut list=Vec::new();
        for (k,mapped) in &self.variables{
            let required=self.item.inputs.iter().any(|i|i.name==*k && i.required);
            if mapped.is_empty(){
                if required {return Err(format!("Map {k} to an environment variable in the registry first."));}
                continue;
            }
            let val=env::var(mapped).map_err(|_|format!("{mapped} is not set. Restart Oxide after configuring it."))?;
            if val.len()>16384 || val.contains(['\r','\n','\0']) {return Err(format!("Unsupported value for {mapped}."));}
            list.push((k.clone(),val));
        }
        Ok(list)
    }
    fn plan(&self) -> Result<(PathBuf,Vec<String>)> {
        self.validate()?;
        let mut args=Vec::new();
        let executable=match &self.item.source{
            Source::Local{program}=>program.clone(),
            Source::Npx{package}=>{
                let node=lsp::node().ok_or("Install Node.js or use an Oxide bundle with Node included.")?;
                let npx=locate_npx(&node).ok_or("Install npm with Node.js to start packages.")?;
                args.push(npx.display().to_string());
                args.extend(["--yes".into(),"--registry=https://registry.npmjs.org/".into(),"--".into(),package.clone()]);
                node
            }
            Source::Uvx{package}=>{
                args.push(package.clone());
                let home=env::home_dir().ok_or("No home directory")?;
                let dir=if cfg!(windows){".local/bin/uvx.exe"}else{".local/bin/uvx"};
                lsp::installed_file(&home,dir)
                    .or_else(||lsp::installed_file(Path::new("/usr"),"bin/uvx"))
                    .or_else(||lsp::installed_file(Path::new("/opt/homebrew"),"bin/uvx"))
                    .or_else(||lsp::installed_file(Path::new("/usr/local"),"bin/uvx"))
                    .ok_or("Install uvx or choose a local executable.")?
            }
            _=>return Err("Select a local agent or server first.".into()),
        };
        args.extend_from_slice(&self.item.args);
        Ok((executable,args))
    }
    pub fn command(&self,root:&Path)->Result<Command>{
        let (program,args)=self.plan()?;
        let mut c=Command::new(&program);
        c.args(&args).current_dir(root).env_remove("NODE_OPTIONS").env_remove("NODE_PATH")
            .env("DO_NOT_TRACK","1").env("VSCODE_TELEMETRY_LEVEL","off").env("NO_TELEMETRY","1")
            .env("NPM_CONFIG_FUND","false").env("NPM_CONFIG_AUDIT","false").env("NPM_CONFIG_UPDATE_NOTIFIER","false")
            .env("DISABLE_TELEMETRY","1").env("POWERSHELL_TELEMETRY_OPTOUT","1").env("OTEL_SDK_DISABLED","true");
        if matches!(self.item.source,Source::Npx{..}){
            let path=env::var_os("PATH").unwrap_or_default();
            if let Some(prefix)=program.parent() && let Ok(path)=env::join_paths(
                std::iter::once(prefix.to_owned()).chain(env::split_paths(&path).filter(|p|p.is_absolute()))) {
                c.env("PATH",path);
            }
        }
        c.envs(self.values()?);
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        Ok(c)
    }
    pub fn mcp_target(&self,root:&Path)->Result<mcp::Target>{
        if self.item.kind!=Kind::Mcp{return Err("Not an MCP server.".into());}
        self.validate()?;
        if let Source::Http{url}=&self.item.source {
            return Ok(mcp::Target::Http{url:url.clone(),headers:self.values()?});
        }
        Ok(mcp::Target::Stdio(self.command(root)?))
    }
    pub fn acp_server(&self)->Result<Value>{
        self.validate()?;
        let mapped:Vec<_>=self.values()?.into_iter().map(|(name,value)|json!({"name":name,"value":value})).collect();
        if let Source::Http{url}=&self.item.source {
            return Ok(json!({"type":"http","name":self.item.name,"url":url,"headers":mapped}));
        }
        let (command,args)=self.plan()?;
        let mut vars=mapped;
        for key in ["DO_NOT_TRACK","NO_TELEMETRY","DISABLE_TELEMETRY"]{
            vars.push(json!({"name":key,"value":"1"}));
        }
        Ok(json!({"name":self.item.name,"command":command,"args":args,"env":vars}))
    }
}
fn locate_npx(node:&Path)->Option<PathBuf>{
    let bundled=if cfg!(windows){"node_modules/npm/bin/npx-cli.js"}else{"lib/node_modules/npm/bin/npx-cli.js"};
    lsp::runtime_file(bundled).or_else(||{
        let bin=node.parent()?;
        let prefix=if cfg!(windows){bin}else{bin.parent()?};
        lsp::installed_file(prefix,bundled).or_else(||lsp::installed_file(prefix,"share/nodejs/npm/bin/npx-cli.js"))
    })
}

#[derive(Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Settings {
    pub entries:Vec<Connection>,
    pub selected:Option<String>,
}
impl Settings {
    fn path()->Result<PathBuf>{Ok(registry::data_root()?.join("connections.json"))}
    pub fn load()->Result<Self>{
        let p=Self::path()?;
        if !p.exists(){return Ok(Self::default());}
        if p.metadata().map_err(|e|e.to_string())?.len()>2*1024*1024{return Err("Agent settings exceed 2 MiB.".into());}
        let data=fs::read(&p).map_err(|e|e.to_string())?;
        let settings:Self=serde_json::from_slice(&data).map_err(|_|"Could not load connections.json. Repair the file before editing the registry.")?;
        Ok(settings)
    }
    pub fn save(&self)->Result<()>{
        let path=Self::path()?;
        let parent=path.parent().unwrap();
        fs::create_dir_all(parent).map_err(|e|e.to_string())?;
        let mut tmp=tempfile::NamedTempFile::new_in(parent).map_err(|e|e.to_string())?;
        let data=serde_json::to_vec_pretty(self).map_err(|e|e.to_string())?;
        if data.len()>2*1024*1024{return Err("Agent settings exceed 2 MiB.".into());}
        tmp.write_all(&data).and_then(|_|tmp.as_file().sync_all()).map_err(|e|e.to_string())?;
        tmp.persist(&path).map_err(|e|e.error.to_string())?;
        Ok(())
    }
    pub fn selected(&self)->Option<&Connection>{
        self.entries.iter().find(|c|c.item.kind==Kind::Agent && self.selected.as_deref()==Some(c.item.id.as_str()))
            .or_else(||self.entries.iter().find(|c|c.item.kind==Kind::Agent))
    }
    pub fn attached(&self)->impl Iterator<Item=&Connection>{
        self.entries.iter().filter(|c|c.item.kind==Kind::Mcp && c.attach)
    }
    pub fn upsert(&mut self,c:Connection){
        let key=c.item.key();
        if c.item.kind==Kind::Agent {self.selected=Some(c.item.id.clone());}
        if let Some(i)=self.entries.iter().position(|old|old.item.key()==key){self.entries[i]=c;}
        else{self.entries.push(c);}
    }
}
