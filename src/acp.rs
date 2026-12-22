//! Agent Client Protocol v1 over a private stdio channel.
//! No workspace is sent until the user starts a session. An agent process has
//! ordinary user permissions. ACP permission requests are an additional check.
use eframe::egui::Context;
use serde_json::{Value,json};
use std::{
    collections::{HashMap,VecDeque},io::{BufRead,BufReader,Read,Write},
    path::PathBuf,process::{Child,Command,Stdio},sync::mpsc::{self,Receiver,SyncSender,TryRecvError},
    thread,time::{Duration,Instant}
};
type Result<T>=std::result::Result<T,String>;
const MAX_LINE:usize=8*1024*1024;
const MAX_PROMPT:usize=1024*1024;
const MAX_TRANSCRIPT:usize=8*1024*1024;

struct Pipe{
    child:Option<Child>,
    tx:Option<SyncSender<Value>>,
    rx:Receiver<Result<Value>>,
}
impl Pipe{
    fn start(ctx:&Context,mut command:Command)->Result<Self>{
        let mut child=command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().map_err(|e|format!("Could not start the agent. {e}"))?;
        let mut input=child.stdin.take().ok_or("Missing agent stdin")?;
        let mut output=BufReader::new(child.stdout.take().ok_or("Missing agent stdout")?);
        let (tx,queue)=mpsc::sync_channel::<Value>(24);
        let (events,rx)=mpsc::sync_channel(128);
        thread::spawn(move||{
            for message in queue {
                if serde_json::to_writer(&mut input,&message).is_err() ||
                    input.write_all(b"\n").and_then(|_|input.flush()).is_err(){break;}
            }
        });
        let ui=ctx.clone();
        thread::spawn(move||{
            let mut line=Vec::new();
            loop{
                line.clear();
                match output.by_ref().take(MAX_LINE as u64+1).read_until(b'\n',&mut line) {
                    Ok(0)|Err(_)=>break,
                    Ok(n) if n>MAX_LINE=>{
                        let _=events.send(Err("Agent message exceeds the 8 MiB limit.".into()));
                        break;
                    }
                    Ok(_)=>{},
                }
                if let Ok(value)=serde_json::from_slice::<Value>(&line)
                    && value["jsonrpc"]=="2.0" {
                    if events.send(Ok(value)).is_err(){return;}
                    ui.request_repaint();
                }
            }
            drop(events);
            ui.request_repaint();
        });
        Ok(Self{child:Some(child),tx:Some(tx),rx})
    }
    fn send(&self,msg:Value)->Result<()> {
        self.tx.as_ref().ok_or("Agent unavailable")?.try_send(msg).map_err(|_|"Agent message queue is full or disconnected.".into())
    }
}
impl Drop for Pipe {
    fn drop(&mut self){
        self.tx.take();
        if let Some(mut child)=self.child.take(){
            thread::spawn(move||{
                for _ in 0..15{
                    if matches!(child.try_wait(),Ok(Some(_))){return;}
                    thread::sleep(Duration::from_millis(40));
                }
                let _=child.kill();
                let _=child.wait();
            });
        }
    }
}

#[derive(Clone,Debug)]
pub struct Choice{
    pub id:String,
    pub name:String,
}
#[derive(Clone,Debug)]
pub enum Event {
    Message{role:String, text:String},
    Tool{id:String,title:String,status:String,detail:String},
    Plan(String),
    Status(String),
    Failed(String),
    Ready,
    Done(String),
    Closed,
}
#[derive(Debug)]
pub struct Permission{
    pub id:Value,
    pub method:String,
    pub params:Value,
}
impl Permission{
    pub fn path(&self)->Option<PathBuf>{self.params["path"].as_str().map(PathBuf::from)}
    pub fn options(&self)->Vec<Choice>{
        self.params["options"].as_array().into_iter().flatten().take(12)
            .filter_map(|v|Some(Choice{id:v["optionId"].as_str()?.into(),name:v["name"].as_str()?.into()})).collect()
    }
    pub fn title(&self)->String{
        match self.method.as_str(){
            "fs/read_text_file"=>"Read file contents?".into(),
            "fs/write_text_file"=>"Apply changes to this file?".into(),
            _=>self.params["toolCall"]["title"].as_str().unwrap_or("Allow this tool call?").chars().take(256).collect(),
        }
    }
}
#[derive(Default,Debug)]
pub struct Conversation{
    pub entries:VecDeque<Line>,
    bytes:usize,
}
#[derive(Debug)]
pub struct Line{
    pub key:String,
    pub label:String,
    pub text:String,
    pub activity:bool,
}
impl Conversation{
    pub fn push(&mut self,label:impl Into<String>,text:impl Into<String>){
        self.upsert(String::new(),label.into(),text.into(),false,false)
    }
    pub fn upsert(&mut self,key:String,label:String,mut text:String,activity:bool,append:bool){
        if !key.is_empty() && let Some(entry)=self.entries.iter_mut().rev().find(|e|e.key==key){
            self.bytes=self.bytes.saturating_sub(entry.text.len());
            if append {
                if entry.text.len()+text.len()<MAX_TRANSCRIPT/2 {entry.text.push_str(&text);}
            }else{
                entry.text=text;
            }
            entry.label=label;
            self.bytes+=entry.text.len();
        }else{
            if text.len()>MAX_TRANSCRIPT/2{text.truncate(text.floor_char_boundary(MAX_TRANSCRIPT/2));}
            self.bytes+=text.len();
            self.entries.push_back(Line{key,label,text,activity});
        }
        while self.entries.len()>600 || self.bytes>MAX_TRANSCRIPT {
            let Some(entry)=self.entries.pop_front()else{break;};
            self.bytes=self.bytes.saturating_sub(entry.text.len());
        }
    }
}
fn choices(values:&Value)->Vec<Choice>{
    values.as_array().into_iter().flatten().take(200).filter_map(|v|{
        let id=v["id"].as_str().or_else(||v["modelId"].as_str())?.to_owned();
        let name=v["name"].as_str().unwrap_or(&id).chars().take(120).collect();
        Some(Choice{id,name})
    }).collect()
}
pub struct Client{
    pipe:Pipe,
    root:PathBuf,
    servers:Vec<Value>,
    next:u64,
    outstanding:HashMap<u64,String>,
    initialized:Instant,
    pub permissions:VecDeque<Permission>,
    pub methods:Vec<Choice>,
    pub modes:Vec<Choice>,
    pub mode:String,
    pub models:Vec<Choice>,
    pub model:String,
    pub commands:Vec<String>,
    pub session:Option<String>,
    pub can_load:bool,
    pub busy:bool,
    pub closed:bool,
    pub status:String,
    pub tokens:Option<(u64,u64)>,
    pub agent:String,
    resume:Option<String>,
}
impl Client{
    pub fn start(ctx:&Context,agent:String,command:Command,root:PathBuf,servers:Vec<Value>,resume:Option<String>)->Result<Self>{
        let mut c=Self{
            pipe:Pipe::start(ctx,command)?,root,servers,next:1,outstanding:Default::default(),initialized:Instant::now(),
            permissions:Default::default(),methods:vec![],modes:vec![],models:vec![],mode:String::new(),model:String::new(),commands:vec![],
            session:None,can_load:false,busy:false,closed:false,status:"Starting agent…".into(),tokens:None,agent,resume
        };
        c.request("initialize",json!({
            "protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},"terminal":false},
            "clientInfo":{"name":"oxide","title":"Oxide","version":env!("CARGO_PKG_VERSION")}
        }))?;
        ctx.request_repaint_after(Duration::from_secs(60));
        Ok(c)
    }
    fn request(&mut self,method:&str,params:Value)->Result<()>{
        if self.outstanding.len()>64{return Err("Too many pending agent requests.".into());}
        let id=self.next;self.next+=1;
        self.pipe.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        self.outstanding.insert(id,method.into());
        Ok(())
    }
    pub fn answer(&self,id:&Value,result:Result<Value>)->Result<()>{
        self.pipe.send(match result{
            Ok(data)=>json!({"jsonrpc":"2.0","id":id,"result":data}),
            Err(reason)=>json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":reason}}),
        })
    }
    fn new_session(&mut self)->Result<()>{
        self.status="Opening session…".into();
        let mut params=json!({"cwd":self.root,"mcpServers":self.servers});
        if let Some(id)=&self.resume{
            if !self.can_load{return Err("This agent cannot restore an earlier session.".into());}
            params["sessionId"]=json!(id);
            self.request("session/load",params)
        }else{self.request("session/new",params)}
    }
    pub fn authenticate(&mut self,id:&str)->Result<()>{
        if !self.methods.iter().any(|m|m.id==id){return Err("Unknown sign-in method.".into());}
        self.status="Waiting for sign-in…".into();
        self.request("authenticate",json!({"methodId":id}))
    }
    pub fn prompt(&mut self,text:&str)->Result<()>{
        if self.busy || self.closed {return Err("Wait for the current agent response.".into());}
        if text.trim().is_empty() || text.len()>MAX_PROMPT {return Err("Prompts must be between 1 byte and 1 MiB.".into());}
        let id=self.session.as_ref().ok_or("The agent is still connecting.")?;
        self.request("session/prompt",json!({"sessionId":id,"prompt":[{"type":"text","text":text}]}))?;
        self.busy=true;
        self.status="Working…".into();
        Ok(())
    }
    pub fn cancel(&mut self)->Result<()> {
        if let Some(id)=&self.session {
            self.pipe.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":id}}))?;
            while let Some(p)=self.permissions.pop_front(){
                let result=if p.method=="session/request_permission"{Ok(json!({"outcome":{"outcome":"cancelled"}}))}else{Err("Cancelled".into())};
                self.answer(&p.id,result)?;
            }
            self.status="Stopping…".into();
        }
        Ok(())
    }
    pub fn select_mode(&mut self,id:String)->Result<()>{
        self.request("session/set_mode",json!({"sessionId":self.session,"modeId":id}))?;
        self.mode=id;
        Ok(())
    }
    pub fn select_model(&mut self,id:String)->Result<()>{
        self.request("session/set_model",json!({"sessionId":self.session,"modelId":id}))?;
        self.model=id;
        Ok(())
    }
    pub fn poll(&mut self,ctx:&Context)->Vec<Event>{
        let mut out=Vec::new();
        if self.closed{return out;}
        for n in 0..96 {
            match self.pipe.rx.try_recv() {
                Ok(Ok(v))=>if let Err(e)=self.receive(v,&mut out){out.push(Event::Failed(e));},
                Ok(Err(e))=>out.push(Event::Failed(e)),
                Err(TryRecvError::Disconnected)=>{
                    self.closed=true;self.busy=false;self.permissions.clear();
                    self.status="Agent disconnected.".into();
                    out.push(Event::Closed);
                    break;
                }
                Err(TryRecvError::Empty)=>break,
            }
            if n==95{ctx.request_repaint();}
        }
        if self.session.is_none() && self.initialized.elapsed()>Duration::from_secs(60) && !self.outstanding.is_empty() {
            self.status="Waiting for the agent to start. Check its installation or sign-in.".into();
        }
        out
    }
    fn receive(&mut self,value:Value,out:&mut Vec<Event>)->Result<()> {
        if let Some(method)=value["method"].as_str(){
            let params=&value["params"];
            if let Some(id)=value.get("id").filter(|id|id.is_string() || id.is_number()){
                if !matches!(method,"session/request_permission"|"fs/read_text_file"|"fs/write_text_file"){
                    return self.pipe.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client capability"}}));
                }
                if self.session.is_none() || self.session.as_deref()!=params["sessionId"].as_str() || self.permissions.len()>=8{
                    return self.answer(id,Err("Unknown session or too many permission requests".into()));
                }
                self.permissions.push_back(Permission{id:id.clone(),method:method.into(),params:params.clone()});
            } else if method=="session/update" && params["sessionId"].as_str().is_some() &&
                    (self.session.as_deref()==params["sessionId"].as_str() || self.resume.as_deref()==params["sessionId"].as_str()) {
                self.update(&params["update"],out);
            }
            return Ok(());
        }
        let Some(method)=value["id"].as_u64().and_then(|id|self.outstanding.remove(&id)) else{return Ok(());};
        if method=="session/prompt" {self.busy=false;}
        if let Some(error)=value.get("error"){
            self.status=if self.session.is_some(){"Ready".into()}else{"Connection needs attention.".into()};
            let text=error["message"].as_str().unwrap_or("The agent rejected this request.");
            return Err(text.chars().take(2000).collect());
        }
        let data=&value["result"];
        match method.as_str(){
            "initialize"=>{
                if data["protocolVersion"]!=1 {return Err("This agent does not offer ACP version 1.".into());}
                self.can_load=data["agentCapabilities"]["loadSession"]==true;
                self.methods=choices(&data["authMethods"]);
                if self.servers.iter().any(|s|s["type"]=="http") && data["agentCapabilities"]["mcpCapabilities"]["http"]!=true{
                    return Err("The agent cannot attach HTTP MCP servers. Detach those servers and reconnect.".into());
                }
                self.new_session()?;
            }
            "authenticate"=>self.new_session()?,
            "session/new"|"session/load"=>{
                let sid=data["sessionId"].as_str().map(str::to_owned).or_else(||self.resume.take())
                    .filter(|s|!s.is_empty() && s.len()<=1024).ok_or("Missing ACP session ID.")?;
                self.session=Some(sid);
                self.resume=None;
                self.modes=choices(&data["modes"]["availableModes"]);
                self.mode=data["modes"]["currentModeId"].as_str().unwrap_or("").into();
                self.models=choices(&data["models"]["availableModels"]);
                self.model=data["models"]["currentModelId"].as_str().unwrap_or("").into();
                self.status="Ready".into();
                out.push(Event::Ready);
            }
            "session/prompt"=>{
                self.status="Ready".into();
                self.permissions.clear();
                out.push(Event::Done(data["stopReason"].as_str().unwrap_or("end_turn").to_owned()));
            }
            "session/set_mode"|"session/set_model"=>out.push(Event::Status("Agent settings updated.".into())),
            _=>{}
        }
        Ok(())
    }
    fn update(&mut self,u:&Value,out:&mut Vec<Event>){
        let s=|k:&str|u[k].as_str().unwrap_or_default().to_owned();
        let kind=s("sessionUpdate");
        match kind.as_str(){
            "agent_message_chunk" | "user_message_chunk"=>{
                let content=&u["content"];
                let text=match content["type"].as_str(){
                    Some("text")=>content["text"].as_str().unwrap_or("").into(),
                    Some("resource_link")=>content["uri"].as_str().unwrap_or("").into(),
                    Some("resource")=>content["resource"]["text"].as_str().unwrap_or("").into(),
                    Some("image")=>"[Image attachment]".into(),
                    _=>return,
                };
                out.push(Event::Message{role:if kind=="user_message_chunk"{"You".into()}else{self.agent.clone()},text});
            }
            "tool_call"|"tool_call_update"=>{
                let mut detail=Vec::new();
                for c in u["content"].as_array().into_iter().flatten().take(8){
                    match c["type"].as_str(){
                        Some("content")=>if let Some(text)=c["content"]["text"].as_str(){detail.push(text.to_owned());}
                        Some("diff")=>{
                            let path=c["path"].as_str().unwrap_or_default();
                            let old=c["oldText"].as_str().unwrap_or_default().lines().count();
                            let new=c["newText"].as_str().unwrap_or_default().lines().count();
                            detail.push(format!("{path}   {old} → {new} lines"));
                        }
                        _=>{}
                    }
                }
                out.push(Event::Tool{id:s("toolCallId"),title:s("title"),status:s("status"),detail:detail.join("\n").chars().take(16_384).collect()});
            }
            "plan"=>{
                let rows=u["entries"].as_array().into_iter().flatten().take(64).map(|p|{
                    let status=match p["status"].as_str(){Some("completed")=>"[x]",Some("in_progress")=>"[>]",_=>"[ ]"};
                    format!("{status} {}",p["content"].as_str().unwrap_or_default())
                }).collect::<Vec<_>>();
                out.push(Event::Plan(rows.join("\n")));
            }
            "available_commands_update"=>self.commands=u["availableCommands"].as_array().into_iter().flatten()
                .filter_map(|v|v["name"].as_str().map(str::to_owned)).take(256).collect(),
            "current_mode_update"=>self.mode=s("currentModeId"),
            "usage_update"=>if let (Some(used),Some(size))=(u["used"].as_u64(),u["size"].as_u64()){
                self.tokens=Some((used,size));
            }
            _=>{}
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn transcript_streams_into_one_entry_and_stays_bounded(){
        let mut c=Conversation::default();
        for word in ["a","b","c"] {c.upsert("m1".into(),"Assistant".into(),word.into(),false,true);}
        assert_eq!(c.entries.len(),1);assert_eq!(c.entries[0].text,"abc");
        for i in 0..1000{c.push("user",i.to_string());}
        assert_eq!(c.entries.len(),600);assert_eq!(c.entries[0].text,"400");
    }
    #[test]
    fn fixture(){
        if std::env::var("OXIDE_ACP_TEST_SERVER").is_err(){return;}
        for l in std::io::stdin().lock().lines().map_while(|r|r.ok()){
            let v:Value=serde_json::from_str(&l).unwrap();
            let response=|id:&Value,r:Value|println!("{}",json!({"jsonrpc":"2.0","id":id,"result":r}));
            let update=|data:Value|println!("{}",json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":data}}));
            match v["method"].as_str(){
                Some("initialize")=>{
                    assert!(v["params"]["clientCapabilities"]["fs"]["readTextFile"]==true);
                    response(&v["id"],json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}));
                }
                Some("session/new")=>{
                    assert!(v["params"]["mcpServers"].as_array().unwrap().is_empty());
                    response(&v["id"],json!({"sessionId":"fixture","modes":{"currentModeId":"ask","availableModes":[{"id":"ask","name":"Ask"}]}}));
                }
                Some("session/prompt")=>{
                    assert_eq!(v["params"]["prompt"][0]["text"],"hello");
                    update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi!"}}));
                    println!("{}",json!({"jsonrpc":"2.0","method":"session/request_permission","id":"p","params":{
                        "sessionId":"fixture","toolCall":{"title":"Action"},"options":[{"optionId":"deny","name":"Reject","kind":"reject_once"}]}}));
                }
                None if v["id"]=="p"=>{
                    assert_eq!(v["result"]["outcome"]["optionId"],"deny");
                    update(json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"failed"}));
                    response(&json!(3),json!({"stopReason":"end_turn"}));
                }
                _=>{}
            }
        }
    }
    #[test]
    fn stdio_roundtrip_stream_and_permissions(){
        let dir=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let mut cmd=Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact","acp::tests::fixture","--nocapture"]).env("OXIDE_ACP_TEST_SERVER","1");
        let mut c=Client::start(&ctx,"Sample".into(),cmd,dir.path().to_owned(),vec![],None).unwrap();
        let start=Instant::now();
        let mut replied=false;
        let mut received=false;
        let mut done=false;
        while !done {
            assert!(start.elapsed()<Duration::from_secs(8),"timeout {}",c.status);
            for event in c.poll(&ctx){
                match event{
                    Event::Ready=>{assert_eq!(c.mode,"ask");c.prompt("hello").unwrap();}
                    Event::Message{text,..}=>received=text=="Hi!",
                    Event::Done(reason)=>done=reason=="end_turn",
                    Event::Failed(s)=>panic!("{s}"),
                    _=>{}
                }
            }
            if let Some(req)=c.permissions.pop_front(){
                assert_eq!(req.options()[0].id,"deny");
                c.answer(&req.id,Ok(json!({"outcome":{"outcome":"selected","optionId":"deny"}}))).unwrap();
                replied=true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(received && replied && !c.busy);
    }
}
