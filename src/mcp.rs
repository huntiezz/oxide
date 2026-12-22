//! Explicit, interactive MCP client. The caller owns launch approval and command
//! construction. Only discovery and protocol housekeeping happen automatically.
//! https://modelcontextprotocol.io/specification/2025-11-25/basic/transports
use eframe::egui::Context;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use ureq::http::{HeaderMap, HeaderName, HeaderValue, Request, Response};

const VERSION: &str = "2025-11-25";
const LIMIT: usize = 8 * 1024 * 1024;
const MAX_INPUT: usize = 1024 * 1024;
const REQUEST_TIME: Duration = Duration::from_secs(90);
const TICK: Duration = Duration::from_millis(60);
const LISTS: [&str; 3] = ["tools", "prompts", "resources"];

pub enum Target {
    Stdio(Command),
    Http {
        url: String,
        headers: Vec<(String, String)>,
    },
}

#[derive(Clone, Debug)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

#[derive(Clone, Debug)]
pub struct Resource {
    pub uri: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug)]
pub enum Event {
    Ready(String),
    Tools(Vec<Tool>),
    Prompts(Vec<Tool>),
    Resources(Vec<Resource>),
    Result(String),
    Error(String),
    Stopped(String),
}

struct Action {
    list: usize,
    key: String,
    args: Value,
}

type Process = Arc<Mutex<Option<Child>>>;
pub struct Client {
    process: Process,
    actions: mpsc::SyncSender<Action>,
    events: mpsc::Receiver<Event>,
    stopped: Arc<AtomicBool>,
}

impl Client {
    pub fn start(ctx: &Context, target: Target) -> Result<Self, String> {
        Self::launch(ctx, move |process| match target {
            Target::Stdio(cmd) => Ok(Transport::Pipe(Pipe::spawn(cmd, process)?)),
            Target::Http { url, headers } => Ok(Transport::Web(Box::new(Http::new(url, headers)?))),
        })
    }

    fn launch(
        ctx: &Context,
        open: impl FnOnce(Process) -> Result<Transport, String> + Send + 'static,
    ) -> Result<Self, String> {
        let (actions, inbox) = mpsc::sync_channel(4);
        let (out, events) = mpsc::sync_channel(16);
        let stopped = Arc::new(AtomicBool::new(false));
        let process = Process::default();
        let worker_process = process.clone();
        let ui = Ui {
            ctx: ctx.clone(),
            out,
            stopped: stopped.clone(),
        };
        thread::Builder::new()
            .name("oxide-mcp".into())
            .spawn(move || {
                if ui.cancelled() {
                    return;
                }
                let transport = match open(worker_process) {
                    Ok(transport) => transport,
                    Err(e) => {
                        let _ = ui.emit(Event::Stopped(e));
                        return;
                    }
                };
                let mut session = Session::new(transport, &ui);
                let end = match session.run(&inbox) {
                    Ok(()) => "MCP client stopped".to_string(),
                    Err(Failure::Expired) => "MCP session expired again".to_string(),
                    Err(Failure::Rpc(e) | Failure::Fatal(e)) => e,
                };
                // A slow DELETE must not delay reporting an error to the UI.
                drop(inbox);
                let _ = ui.emit(Event::Stopped(end));
                session.shutdown();
            })
            .map_err(|_| "Could not start the MCP worker")?;
        Ok(Self {
            process,
            actions,
            events,
            stopped,
        })
    }

    pub fn call(&self, name: &str, args: Value) -> Result<(), String> {
        self.queue(0, name, args)
    }

    pub fn prompt(&self, name: &str, args: Value) -> Result<(), String> {
        self.queue(1, name, args)
    }

    pub fn read(&self, uri: &str) -> Result<(), String> {
        self.queue(2, uri, json!({}))
    }

    fn queue(&self, list: usize, key: &str, args: Value) -> Result<(), String> {
        if !valid_key(key) {
            return Err("Invalid MCP name or URI".into());
        }
        let object = args.as_object().ok_or("Arguments must be a JSON object")?;
        if list == 1 && !object.values().all(Value::is_string) {
            return Err("Prompt arguments must be strings".into());
        }
        if args.to_string().len() > MAX_INPUT {
            return Err("MCP arguments exceed 1 MiB".into());
        }
        self.actions
            .try_send(Action {
                list,
                key: key.to_owned(),
                args,
            })
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => "The MCP request queue is full".to_string(),
                mpsc::TrySendError::Disconnected(_) => {
                    "The MCP server is no longer connected".to_string()
                }
            })
    }
    pub fn poll(&mut self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // The application may exit before another worker tick. Signal the
        // process now and leave waiting and reaping to the worker thread.
        if let Ok(mut handle) = self.process.lock()
            && let Some(child) = handle.as_mut()
        {
            let _ = child.kill();
        }
    }
}

struct Ui {
    ctx: Context,
    out: mpsc::SyncSender<Event>,
    stopped: Arc<AtomicBool>,
}
impl Ui {
    fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    fn check(&self, deadline: Instant) -> Wire<()> {
        if self.cancelled() {
            return Err("MCP client stopped".into());
        }
        if Instant::now() >= deadline {
            return Err("MCP request timed out".into());
        }
        Ok(())
    }
    fn emit(&self, event: Event) -> Wire<()> {
        // Keep memory bounded if the UI is paused, including during shutdown.
        let mut pending = event;
        loop {
            if self.cancelled() {
                return Err("MCP client stopped".into());
            }
            match self.out.try_send(pending) {
                Ok(()) => {
                    self.ctx.request_repaint();
                    return Ok(());
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return Err("MCP client stopped".into()),
                Err(mpsc::TrySendError::Full(event)) => {
                    pending = event;
                    thread::sleep(TICK);
                }
            }
        }
    }
}

#[derive(Debug)]
enum Failure {
    Expired,
    Rpc(String),
    Fatal(String),
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self::Fatal(message.to_owned())
    }
}
type Wire<T> = Result<T, Failure>;

enum Transport {
    Pipe(Pipe),
    Web(Box<Http>),
}

struct Session<'a> {
    transport: Transport,
    ui: &'a Ui,
    next_id: u64,
    list_changes: [bool; 3],
    changed: [bool; 3],
    known: [HashSet<String>; 3],
}
impl<'a> Session<'a> {
    fn new(transport: Transport, ui: &'a Ui) -> Self {
        Self {
            transport,
            ui,
            next_id: 0,
            list_changes: [false; 3],
            changed: [false; 3],
            known: Default::default(),
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Wire<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let deadline = Instant::now() + REQUEST_TIME;
        self.ui.check(deadline)?;
        match &mut self.transport {
            Transport::Pipe(pipe) => {
                pipe.send(&msg)?;
                loop {
                    self.ui.check(deadline)?;
                    if let Some(value) = pipe.receive(Some(id), &mut self.changed, TICK)? {
                        return Ok(value);
                    }
                }
            }
            Transport::Web(http) => http.request(&msg, id, &mut self.changed, self.ui, deadline),
        }
    }

    fn initialize(&mut self) -> Wire<()> {
        self.changed = [false; 3];
        self.known = Default::default();
        let data = self.request(
            "initialize",
            json!({
                "protocolVersion":VERSION, "capabilities":{},
                "clientInfo":{"name":"Oxide","version":env!("CARGO_PKG_VERSION")}
            }),
        )?;
        let version = data["protocolVersion"]
            .as_str()
            .ok_or("Missing MCP protocol version")?;
        if !matches!(version, VERSION | "2025-06-18" | "2025-03-26") {
            return Err("Unsupported MCP protocol version".into());
        }
        let caps = data["capabilities"]
            .as_object()
            .ok_or("Missing MCP capabilities")?;
        self.list_changes = LISTS.map(|key| data["capabilities"][key]["listChanged"] == true);
        let name = data["serverInfo"]["name"]
            .as_str()
            .filter(|s| valid_key(s))
            .ok_or("Missing MCP server name")?;
        let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        match &mut self.transport {
            Transport::Pipe(pipe) => pipe.send(&ready)?,
            Transport::Web(http) => {
                http.version = Some(version.to_owned());
                http.notify(&ready)?;
            }
        }
        self.ui.emit(Event::Ready(name.to_owned()))?;
        for (i, key) in LISTS.iter().enumerate() {
            if caps.get(*key).is_some_and(Value::is_object) {
                match self.refresh(i) {
                    // A broken optional listing need not disable the other capabilities.
                    Err(Failure::Rpc(e)) => self.ui.emit(Event::Error(e))?,
                    result => result?,
                }
            }
        }
        Ok(())
    }

    fn refresh(&mut self, list: usize) -> Wire<()> {
        self.changed[list] = false;
        // A failed refresh must not silently authorize calls to stale names.
        self.known[list].clear();
        let key = LISTS[list];
        let mut params = json!({});
        let mut cursors = HashSet::new();
        let mut rows = Vec::new();
        let mut size = 0;
        loop {
            let result = self.request(&format!("{key}/list"), params)?;
            let items = result[key].as_array().ok_or("Malformed MCP list")?;
            size += result.to_string().len();
            if size > LIMIT || rows.len() + items.len() > 4096 {
                return Err("MCP list is too large".into());
            }
            rows.extend(items.iter().cloned());
            match result.get("nextCursor") {
                None | Some(Value::Null) => break,
                Some(Value::String(cursor))
                    if !cursor.is_empty()
                        && cursor.len() <= 8192
                        && cursors.len() < 128
                        && cursors.insert(cursor.clone()) =>
                {
                    params = json!({"cursor":cursor});
                }
                _ => return Err("Invalid or repeated MCP pagination cursor".into()),
            }
        }
        let mut known = HashSet::new();
        let mut tools = Vec::new();
        let mut resources = Vec::new();
        for row in rows {
            let name = key_value(&row, "name")?;
            let description = row["description"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(8192)
                .collect();
            let id = if list == 2 {
                key_value(&row, "uri")?
            } else {
                name
            };
            if !known.insert(id.to_owned()) {
                return Err("Duplicate name or URI in MCP list".into());
            }
            if list == 2 {
                resources.push(Resource {
                    uri: id.to_owned(),
                    name: name.to_owned(),
                    description,
                });
            } else {
                let schema = if list == 1 {
                    prompt_schema(&row)?
                } else {
                    let schema = &row["inputSchema"];
                    if !schema.is_object() {
                        return Err("Missing MCP tool schema".into());
                    }
                    schema.clone()
                };
                tools.push(Tool {
                    name: name.to_owned(),
                    description,
                    schema,
                });
            }
        }
        self.known[list] = known;
        self.ui.emit(match list {
            0 => Event::Tools(tools),
            1 => Event::Prompts(tools),
            _ => Event::Resources(resources),
        })
    }

    fn dispatch(&mut self, action: Action) -> Wire<()> {
        let Action { list, key, args } = action;
        if !self.known[list].contains(&key) {
            return Err(Failure::Rpc(
                "This item is unavailable on the active MCP server".into(),
            ));
        }
        let result = match list {
            0 => self.request("tools/call", json!({"name":key,"arguments":args}))?,
            1 => self.request("prompts/get", json!({"name":key,"arguments":args}))?,
            _ => self.request("resources/read", json!({"uri":key}))?,
        };
        let text = render(&result);
        if result["isError"] == true {
            return Err(Failure::Rpc(text));
        }
        self.ui.emit(Event::Result(text))
    }

    fn step(&mut self, inbox: &mpsc::Receiver<Action>, refresh_at: &mut Instant) -> Wire<()> {
        if Instant::now() >= *refresh_at
            && let Some(i) = (0..LISTS.len()).find(|&i| self.list_changes[i] && self.changed[i])
        {
            *refresh_at = Instant::now() + Duration::from_secs(1);
            return self.refresh(i);
        }
        match inbox.recv_timeout(TICK) {
            Ok(action) => self.dispatch(action),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("MCP client stopped".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Transport::Pipe(pipe) = &mut self.transport {
                    // Answer server pings and notice list changes even while idle.
                    for _ in 0..32 {
                        if !pipe.idle(&mut self.changed)? {
                            break;
                        }
                    }
                }
                Ok(())
            }
        }
    }

    fn run(&mut self, inbox: &mpsc::Receiver<Action>) -> Wire<()> {
        match self.initialize() {
            Err(Failure::Expired) => self.initialize()?,
            result => result?,
        }
        let mut refresh_at = Instant::now();
        while !self.ui.cancelled() {
            match self.step(inbox, &mut refresh_at) {
                Ok(()) => {}
                Err(Failure::Rpc(e)) => self.ui.emit(Event::Error(e))?,
                Err(Failure::Expired) => {
                    // A tool can have side effects. Renegotiate without replaying it.
                    self.ui.emit(Event::Error(
                        "MCP session expired. Reconnecting without repeating the request."
                            .to_string(),
                    ))?;
                    self.initialize()?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        if let Transport::Web(http) = &mut self.transport
            && http.session.is_some()
        {
            let _ = http.send("DELETE", None, None);
        }
    }
}

fn valid_key(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 8192 && !s.chars().any(char::is_control)
}
fn key_value<'a>(item: &'a Value, key: &str) -> Wire<&'a str> {
    item[key]
        .as_str()
        .filter(|s| valid_key(s))
        .ok_or_else(|| "Invalid MCP name or URI".into())
}
fn prompt_schema(prompt: &Value) -> Wire<Value> {
    let mut schema = json!({"type":"object","properties":{},"additionalProperties":false});
    let mut required = Vec::new();
    if let Some(args) = prompt.get("arguments") {
        for arg in args.as_array().ok_or("Invalid MCP prompt arguments")? {
            let name = key_value(arg, "name")?;
            schema["properties"][name] =
                json!({"type":"string","description":arg["description"].as_str().unwrap_or("")});
            if arg["required"] == true {
                required.push(name);
            }
        }
    }
    schema["required"] = json!(required);
    Ok(schema)
}

// Render as plain text. Resource links and media are never fetched or opened.
fn render(result: &Value) -> String {
    let mut blocks = Vec::new();
    for field in ["content", "messages", "contents"] {
        if let Some(items) = result[field].as_array() {
            for item in items {
                let data = item.get("content").unwrap_or(item);
                let mut text = if let Some(s) = data["text"]
                    .as_str()
                    .or_else(|| data["resource"]["text"].as_str())
                {
                    s.to_owned()
                } else if let Some(uri) = data["uri"].as_str() {
                    uri.to_owned()
                } else {
                    format!(
                        "[{}]",
                        data["mimeType"]
                            .as_str()
                            .or_else(|| data["type"].as_str())
                            .unwrap_or("binary content")
                    )
                };
                if let Some(role) = item["role"].as_str() {
                    text = format!("{role}: {text}");
                }
                blocks.push(text);
            }
        }
    }
    if let Some(data) = result.get("structuredContent") {
        blocks.push(data.to_string());
    }
    if blocks.is_empty() {
        return result.to_string();
    }
    blocks.join("\n")
}

enum Inbound {
    Response(Value),
    Reply(Value),
    Ignored,
}

fn incoming(payload: &[u8], wanted: Option<u64>, changed: &mut [bool; 3]) -> Wire<Inbound> {
    let mut msg: Value = serde_json::from_slice(payload).map_err(|_| "Invalid MCP JSON")?;
    if msg["jsonrpc"] != "2.0" {
        return Err("Invalid MCP JSON-RPC envelope".into());
    }
    if let Some(method) = msg.get("method") {
        let method = method.as_str().ok_or("Malformed MCP method")?;
        if let Some(id) = msg.get("id") {
            if !id.is_string() && !id.is_i64() && !id.is_u64() {
                return Err("Invalid MCP request ID".into());
            }
            // No capabilities grant the server access to local files, a model,
            // credentials, or other tools. Only ping is handled on its behalf.
            let reply = if method == "ping" {
                json!({"jsonrpc":"2.0","id":id,"result":{}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
            };
            return Ok(Inbound::Reply(reply));
        }
        match method {
            "notifications/tools/list_changed" => changed[0] = true,
            "notifications/prompts/list_changed" => changed[1] = true,
            "notifications/resources/list_changed" => changed[2] = true,
            _ => {}
        }
        return Ok(Inbound::Ignored);
    }
    if wanted.is_none() || msg["id"].as_u64() != wanted {
        return Err("Unexpected MCP response ID".into());
    }
    if msg.get("result").is_some() == msg.get("error").is_some() {
        return Err("Malformed MCP response".into());
    }
    if let Some(error) = msg.get("error") {
        return Err(Failure::Rpc(
            error["message"]
                .as_str()
                .unwrap_or("MCP request failed")
                .chars()
                .take(8192)
                .collect(),
        ));
    }
    if !msg["result"].is_object() {
        return Err("Malformed MCP result".into());
    }
    Ok(Inbound::Response(msg["result"].take()))
}

// Separate bounded I/O lets the worker cancel a request even when a server
// stops reading stdin or never finishes writing a line.
struct Pipe {
    process: Process,
    input: mpsc::SyncSender<Vec<u8>>,
    output: mpsc::Receiver<Wire<Vec<u8>>>,
}

impl Pipe {
    fn spawn(mut cmd: Command, process: Process) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Cannot launch the MCP server ({})", e.kind()))?;
        let stdin = child.stdin.take().expect("piped MCP stdin");
        let stdout = child.stdout.take().expect("piped MCP stdout");
        match Self::connect(stdin, stdout, process) {
            Ok(pipe) => {
                *pipe.process.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                Ok(pipe)
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }

    fn connect(
        mut writer: impl Write + Send + 'static,
        reader: impl Read + Send + 'static,
        process: Process,
    ) -> Result<Self, String> {
        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(8);
        let (reads, output) = mpsc::sync_channel(2);
        thread::Builder::new()
            .name("mcp-stdin".into())
            .spawn(move || {
                while let Ok(bytes) = writes.recv() {
                    if writer
                        .write_all(&bytes)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| "Cannot start MCP writer")?;
        thread::Builder::new()
            .name("mcp-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                loop {
                    let frame = read_frame(&mut reader);
                    let failed = frame.is_err();
                    if reads.send(frame).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|_| "Cannot start MCP reader")?;
        Ok(Self {
            process,
            input,
            output,
        })
    }

    fn send(&self, msg: &Value) -> Wire<()> {
        let mut data = msg.to_string().into_bytes();
        data.push(b'\n');
        self.input
            .try_send(data)
            .map_err(|_| "MCP server stopped accepting requests".into())
    }
    fn receive(
        &self,
        wanted: Option<u64>,
        changed: &mut [bool; 3],
        wait: Duration,
    ) -> Wire<Option<Value>> {
        let frame = match self.output.recv_timeout(wait) {
            Ok(bytes) => bytes?,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("MCP output closed".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(None),
        };
        match incoming(&frame, wanted, changed)? {
            Inbound::Response(result) => Ok(Some(result)),
            Inbound::Reply(reply) => {
                self.send(&reply)?;
                Ok(None)
            }
            Inbound::Ignored => Ok(None),
        }
    }
    fn idle(&self, changed: &mut [bool; 3]) -> Wire<bool> {
        match self.output.try_recv() {
            Err(mpsc::TryRecvError::Disconnected) => Err("MCP output closed".into()),
            Err(mpsc::TryRecvError::Empty) => Ok(false),
            Ok(bytes) => {
                if let Inbound::Reply(reply) = incoming(&bytes?, None, changed)? {
                    self.send(&reply)?;
                }
                Ok(true)
            }
        }
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        let mut handle = self.process.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = handle.take() {
            let _ = child.kill();
            drop(handle);
            let _ = child.wait();
        }
    }
}
fn read_frame(reader: &mut impl BufRead) -> Wire<Vec<u8>> {
    let mut data = Vec::new();
    let n = reader
        .take(LIMIT as u64 + 1)
        .read_until(b'\n', &mut data)
        .map_err(|_| "MCP output read failed")?;
    if n == 0 {
        return Err("MCP server closed its output".into());
    }
    if n > LIMIT || !data.ends_with(b"\n") {
        return Err("Oversized or incomplete MCP message".into());
    }
    Ok(data)
}

struct Http {
    agent: ureq::Agent,
    url: String,
    headers: HeaderMap,
    version: Option<String>,
    session: Option<String>,
}
impl Http {
    fn new(url: String, headers: Vec<(String, String)>) -> Result<Self, String> {
        let parsed = url::Url::parse(&url).map_err(|_| "Invalid MCP endpoint")?;
        if parsed.scheme() != "https"
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some()
            || url.chars().any(|c| c.is_control() || c.is_whitespace())
            || url.len() > 16384
        {
            return Err(
                "MCP requires an HTTPS URL without embedded credentials or fragments".into(),
            );
        }
        let mut checked = HeaderMap::new();
        if headers.len() > 64 {
            return Err("Too many MCP request headers".into());
        }
        for (name, value) in headers {
            let name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| "Invalid MCP header name")?;
            if matches!(
                name.as_str(),
                "host"
                    | "connection"
                    | "upgrade"
                    | "origin"
                    | "referer"
                    | "content-type"
                    | "content-length"
                    | "transfer-encoding"
                    | "expect"
                    | "te"
                    | "trailer"
                    | "keep-alive"
                    | "accept"
                    | "accept-encoding"
                    | "mcp-session-id"
                    | "mcp-protocol-version"
                    | "last-event-id"
            ) || name.as_str().starts_with("proxy-")
                || checked.contains_key(&name)
                || value.len() > 16384
            {
                return Err("Reserved, duplicate or oversized MCP request header".into());
            }
            let mut value =
                HeaderValue::from_str(&value).map_err(|_| "Invalid MCP header value")?;
            value.set_sensitive(true);
            checked.insert(name, value);
        }
        Ok(Self {
            agent: crate::marketplace::agent(REQUEST_TIME.as_secs()),
            url: parsed.to_string(),
            headers: checked,
            version: None,
            session: None,
        })
    }

    fn send(
        &mut self,
        method: &str,
        msg: Option<&Value>,
        last: Option<&str>,
    ) -> Wire<Response<ureq::Body>> {
        let mut req = Request::builder().method(method).uri(&self.url).header(
            "Accept",
            if method == "GET" {
                "text/event-stream"
            } else {
                "application/json, text/event-stream"
            },
        );
        if msg.is_some() {
            req = req.header("Content-Type", "application/json");
        }
        if let Some(version) = &self.version {
            req = req.header("MCP-Protocol-Version", version);
        }
        if let Some(session) = &self.session {
            let mut value = HeaderValue::from_str(session).map_err(|_| "Invalid MCP session")?;
            value.set_sensitive(true);
            req = req.header("Mcp-Session-Id", value);
        }
        if let Some(last) = last {
            req = req.header("Last-Event-ID", last);
        }
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        let req = req
            .body(msg.map(Value::to_string).unwrap_or_default())
            .map_err(|_| "Invalid MCP HTTP request")?;
        // Never surface URLs, headers, response bodies, or backend errors with credentials.
        let response = self
            .agent
            .run(req)
            .map_err(|_| "MCP HTTPS request failed")?;
        let status = response.status();
        if status.as_u16() == 404 && self.session.is_some() {
            self.session = None;
            self.version = None;
            return Err(Failure::Expired);
        }
        if !status.is_success() {
            return Err(Failure::Fatal(format!(
                "MCP returned HTTP {}",
                status.as_u16()
            )));
        }
        if self.version.is_none()
            && msg.is_some_and(|m| m["method"] == "initialize")
            && let Some(header) = response.headers().get("Mcp-Session-Id")
        {
            let id = header.as_bytes();
            if id.is_empty() || id.len() > 4096 || !id.iter().all(|b| (0x21..=0x7e).contains(b)) {
                return Err("Invalid MCP session ID".into());
            }
            self.session = Some(
                header
                    .to_str()
                    .map_err(|_| "Invalid MCP session ID")?
                    .to_owned(),
            );
        }
        Ok(response)
    }

    fn notify(&mut self, message: &Value) -> Wire<()> {
        let response = self.send("POST", Some(message), None)?;
        if response.status().as_u16() != 202 {
            return Err("MCP server did not acknowledge a notification or reply".into());
        }
        Ok(())
    }

    fn request(
        &mut self,
        msg: &Value,
        id: u64,
        changed: &mut [bool; 3],
        ui: &Ui,
        deadline: Instant,
    ) -> Wire<Value> {
        let mut response = self.send("POST", Some(msg), None)?;
        let mut last = String::new();
        let mut retry = Duration::from_secs(1);
        for attempt in 0..=8 {
            ui.check(deadline)?;
            let mime = response
                .headers()
                .get("Content-Type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let mut body = response.into_body().into_reader().take(LIMIT as u64 + 1);
            if mime == "application/json" && attempt == 0 {
                let mut data = Vec::new();
                body.read_to_end(&mut data)
                    .map_err(|_| "Cannot read MCP response")?;
                if data.len() > LIMIT {
                    return Err("MCP response too large".into());
                }
                if let Inbound::Response(result) = incoming(&data, Some(id), changed)? {
                    return Ok(result);
                }
                return Err("Expected an MCP response".into());
            }
            if mime != "text/event-stream" {
                return Err("Unsupported MCP response format".into());
            }
            let mut reader = BufReader::new(body);
            let mut data = Vec::new();
            let mut first = true;
            let mut after_cr = false;
            while let Some(mut line) = event_line(&mut reader, &mut after_cr)? {
                ui.check(deadline)?;
                if first {
                    if line.starts_with(&[0xef, 0xbb, 0xbf]) {
                        line.drain(..3);
                    }
                    first = false;
                }
                if line.is_empty() {
                    if !data.iter().all(u8::is_ascii_whitespace) {
                        match incoming(&data, Some(id), changed)? {
                            Inbound::Response(result) => return Ok(result),
                            Inbound::Reply(reply) => self.notify(&reply)?,
                            Inbound::Ignored => {}
                        }
                    }
                    data.clear();
                    continue;
                }
                let line = std::str::from_utf8(&line).map_err(|_| "Invalid MCP event encoding")?;
                let (field, value) = line.split_once(':').unwrap_or((line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "data" => {
                        data.extend_from_slice(value.as_bytes());
                        data.push(b'\n');
                    }
                    "id" if value.len() <= 4096
                        && value.bytes().all(|b| (0x20..=0x7e).contains(&b)) =>
                    {
                        last = value.to_owned()
                    }
                    "retry"
                        if value.bytes().all(|b| b.is_ascii_digit())
                            && let Ok(ms) = value.parse::<u64>() =>
                    {
                        retry = Duration::from_millis(ms)
                    }
                    _ => {}
                }
            }
            if reader.get_ref().limit() == 0 {
                return Err("MCP event stream too large".into());
            }
            if last.is_empty() || attempt == 8 {
                return Err("MCP stream ended before the response".into());
            }
            if retry >= deadline.saturating_duration_since(Instant::now()) {
                return Err("MCP stream retry exceeds the request timeout".into());
            }
            let resume_at = Instant::now() + retry;
            while Instant::now() < resume_at {
                ui.check(deadline)?;
                thread::sleep(TICK.min(resume_at.saturating_duration_since(Instant::now())));
            }
            // Resume the same event stream; never send a second tools/call.
            ui.check(deadline)?;
            response = self.send("GET", None, Some(&last))?;
        }
        Err("MCP event stream retry limit reached".into())
    }
}

// Read one SSE line, accepting CR, LF and CRLF. Avoid waiting for another
// event after a terminal CR, since a server may keep the stream open.
fn event_line(reader: &mut impl BufRead, after_cr: &mut bool) -> Wire<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let bytes = reader
            .fill_buf()
            .map_err(|_| "MCP event stream interrupted")?;
        if bytes.is_empty() {
            return Ok(None);
        }
        if std::mem::take(after_cr) && bytes[0] == b'\n' {
            reader.consume(1);
            continue;
        }
        let end = bytes.iter().position(|b| matches!(*b, b'\r' | b'\n'));
        if let Some(i) = end {
            line.extend_from_slice(&bytes[..i]);
            *after_cr = bytes[i] == b'\r';
            reader.consume(i + 1);
            return Ok(Some(line));
        }
        let len = bytes.len();
        line.extend_from_slice(bytes);
        reader.consume(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::{TcpListener, TcpStream};

    const WAIT: Duration = Duration::from_secs(8);
    fn event(client: &mut Client) -> Event {
        let deadline = Instant::now() + WAIT;
        loop {
            let got = client.events.recv_timeout(Duration::from_millis(100));
            if let Ok(event) = got {
                return event;
            }
            assert!(Instant::now() < deadline, "MCP event timed out");
        }
    }

    fn init(caps: Value) -> Value {
        json!({"protocolVersion":VERSION,"capabilities":caps,"serverInfo":{"name":"fixture","version":"1"}})
    }
    fn resp(id: u64, result: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }
    fn tool(name: &str) -> Value {
        json!({"name":name,"inputSchema":{"type":"object"},"description":"Fixture"})
    }

    // Launch only this test binary in an isolated child. No installed server,
    // shell, interpreter, remote endpoint or user configuration is needed.
    fn child_fixture() {
        let mut input = std::io::stdin().lock();
        let mut receive = |method: &str| {
            let value: Value = serde_json::from_slice(&read_frame(&mut input).unwrap()).unwrap();
            assert_eq!(value["method"].as_str().unwrap_or_default(), method);
            value
        };
        println!("fixture-ready");
        let init_req = receive("initialize");
        assert_eq!(init_req["params"]["protocolVersion"], VERSION);
        assert_eq!(init_req["params"]["capabilities"], json!({}));
        println!(
            "{}",
            resp(
                1,
                init(json!({"tools":{"listChanged":true},"resources":{},"prompts":{}}))
            )
        );
        assert!(receive("notifications/initialized").get("id").is_none());
        receive("tools/list");
        println!("{}", json!({"jsonrpc":"2.0","method":"ping","id":"p"}));
        assert_eq!(receive("")["result"], json!({}));
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"roots/list","id":"blocked"})
        );
        assert_eq!(receive("")["error"]["code"], -32601);
        println!(
            "{}",
            resp(2, json!({"tools":[tool("foo")],"nextCursor":"page2"}))
        );
        assert_eq!(receive("tools/list")["params"]["cursor"], "page2");
        println!("{}", resp(3, json!({"tools":[tool("bar")]})));
        receive("prompts/list");
        println!(
            "{}",
            resp(
                4,
                json!({"prompts":[{"name":"explain","arguments":[{"name":"what","required":true}]}]})
            )
        );
        receive("resources/list");
        println!(
            "{}",
            resp(
                5,
                json!({"resources":[{"name":"Notes","uri":"fixture://notes"}]})
            )
        );
        let call = receive("tools/call");
        assert_eq!(
            call["params"],
            json!({"name":"bar","arguments":{"value":"é\nλ"}})
        );
        println!(
            "{}",
            resp(
                6,
                json!({"content":[{"type":"text","text":"ok"}],"structuredContent":{"count":7}})
            )
        );
        assert_eq!(
            receive("prompts/get")["params"],
            json!({"name":"explain","arguments":{"what":"hello"}})
        );
        println!(
            "{}",
            resp(
                7,
                json!({"messages":[{"role":"user","content":{"type":"text","text":"Explain hello"}}]})
            )
        );
        assert_eq!(
            receive("resources/read")["params"]["uri"],
            "fixture://notes"
        );
        println!(
            "{}",
            resp(
                8,
                json!({"contents":[{"uri":"fixture://notes","text":"notes"}]})
            )
        );
        receive("tools/call");
        println!(
            "{}",
            resp(
                9,
                json!({"content":[{"type":"text","text":"tool rejected"}],"isError":true})
            )
        );
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
        );
        receive("tools/list");
        println!("{}", resp(10, json!({"tools":[tool("new")]})));
        // A server stuck waiting for input must not keep the client alive.
        let mut ignored = String::new();
        let _ = input.read_line(&mut ignored);
    }

    #[test]
    fn stdio_round_trip() {
        const VAR: &str = "OXIDE_MCP_OWN_STDIO_TEST";
        if std::env::var_os(VAR).is_some() {
            return child_fixture();
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        let module = module_path!().split_once("::").unwrap().1;
        command.env(VAR, "1").args([
            "--exact",
            &format!("{module}::stdio_round_trip"),
            "--nocapture",
            "--quiet",
        ]);
        let mut client = Client::launch(&Context::default(), move |process| {
            let pipe = Pipe::spawn(command, process)?;
            // libtest writes a banner to stdout before the fixture starts.
            for _ in 0..10 {
                let frame = pipe
                    .output
                    .recv_timeout(WAIT)
                    .map_err(|_| "No test banner")?
                    .map_err(|_| "Test fixture closed")?;
                if frame == b"fixture-ready\n" || frame == b"fixture-ready\r\n" {
                    return Ok(Transport::Pipe(pipe));
                }
            }
            Err("Missing test fixture banner".into())
        })
        .unwrap();
        assert!(matches!(event(&mut client),Event::Ready(name) if name=="fixture"));
        assert!(
            matches!(event(&mut client),Event::Tools(t) if t.len()==2 && t[1].name=="bar" && t[1].description=="Fixture")
        );
        assert!(
            matches!(event(&mut client),Event::Prompts(p) if p[0].schema["required"]==json!(["what"]))
        );
        assert!(matches!(event(&mut client),Event::Resources(r) if r[0].uri=="fixture://notes"));
        assert!(client.call("bar", json!(false)).is_err());
        assert!(client.prompt("explain", json!({"what":3})).is_err());
        client.call("unknown", json!({})).unwrap();
        assert!(matches!(event(&mut client), Event::Error(_)));
        client.call("bar", json!({"value":"é\nλ"})).unwrap();
        assert!(matches!(event(&mut client),Event::Result(s) if s=="ok\n{\"count\":7}"));
        client.prompt("explain", json!({"what":"hello"})).unwrap();
        assert!(matches!(event(&mut client),Event::Result(s) if s=="user: Explain hello"));
        client.read("fixture://notes").unwrap();
        assert!(matches!(event(&mut client),Event::Result(s) if s=="notes"));
        client.call("foo", json!({})).unwrap();
        assert!(matches!(event(&mut client),Event::Error(e) if e=="tool rejected"));
        assert!(matches!(event(&mut client),Event::Tools(t) if t.len()==1 && t[0].name=="new"));
        client.call("bar", json!({})).unwrap();
        assert!(matches!(event(&mut client), Event::Error(_)));
        let process = client.process.clone();
        assert!(process.lock().unwrap().is_some());
        drop(client);
        let deadline = Instant::now() + WAIT;
        while process.lock().unwrap().is_some() {
            assert!(Instant::now() < deadline, "MCP subprocess was not reaped");
            thread::sleep(Duration::from_millis(5));
        }
    }

    struct Local {
        server: TcpListener,
    }
    struct Exchange {
        socket: TcpStream,
        headers: HashMap<String, String>,
        data: Value,
    }
    impl Local {
        fn open() -> (Self, Client) {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            server.set_nonblocking(true).unwrap();
            let addr = server.local_addr().unwrap();
            let mut http = Http::new(
                "https://example.invalid/mcp".into(),
                vec![("X-Fixture".into(), "yes".into())],
            )
            .unwrap();
            // The test alone substitutes a plaintext loopback agent with no proxy.
            http.url = format!("http://{addr}/mcp");
            http.agent = ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build()
                .into();
            let client = Client::launch(&Context::default(), move |_| {
                Ok(Transport::Web(Box::new(http)))
            })
            .unwrap();
            (Self { server }, client)
        }
        fn next(&self, method: &str) -> Exchange {
            let deadline = Instant::now() + WAIT;
            let socket = loop {
                match self.server.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("missing {method} ({e})"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            let mut r = BufReader::new(&socket);
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert!(line.starts_with(&format!("{method} /mcp ")));
            let mut headers = HashMap::new();
            loop {
                line.clear();
                assert_ne!(r.read_line(&mut line).unwrap(), 0);
                if line.trim().is_empty() {
                    break;
                }
                let (name, value) = line.trim().split_once(':').unwrap();
                headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
            }
            assert_eq!(headers["x-fixture"], "yes");
            let size = headers
                .get("content-length")
                .map_or(0, |s| s.parse::<usize>().unwrap());
            let mut data = vec![0; size];
            r.read_exact(&mut data).unwrap();
            let data = if size == 0 {
                Value::Null
            } else {
                serde_json::from_slice(&data).unwrap()
            };
            if method == "POST" {
                assert_eq!(headers["content-type"], "application/json");
                assert!(
                    headers["accept"].contains("application/json")
                        && headers["accept"].contains("text/event-stream")
                );
            }
            if data["method"] == "initialize" {
                assert!(!headers.contains_key("mcp-session-id"));
                assert!(!headers.contains_key("mcp-protocol-version"));
            } else {
                assert_eq!(headers["mcp-session-id"], "local-123");
                assert_eq!(headers["mcp-protocol-version"], "2025-06-18");
            }
            Exchange {
                socket,
                headers,
                data,
            }
        }
        fn initialize(&self) {
            let req = self.next("POST");
            assert_eq!(req.data["method"], "initialize");
            let id = req.data["id"].as_u64().unwrap();
            let mut info = init(json!({"tools":{}}));
            info["protocolVersion"] = json!("2025-06-18");
            req.respond(
                200,
                "application/json; charset=utf-8\r\nMcp-Session-Id: local-123",
                &resp(id, info).to_string(),
            );
            let ready = self.next("POST");
            assert_eq!(ready.data["method"], "notifications/initialized");
            ready.respond(202, "application/json", "");
        }
    }
    impl Exchange {
        fn respond(mut self, status: u16, mime: &str, data: &str) {
            write!(self.socket,"HTTP/1.1 {status} Fixture\r\nContent-Type: {mime}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{data}",data.len()).unwrap();
        }
        fn reply(self, result: Value) {
            let id = self.data["id"].as_u64().unwrap();
            self.respond(200, "application/json", &resp(id, result).to_string());
        }
    }

    #[test]
    fn streamable_http_json_sse_resume_and_delete() {
        let (local, mut client) = Local::open();
        local.initialize();
        assert!(matches!(event(&mut client), Event::Ready(_)));
        let list = local.next("POST");
        assert_eq!(list.data["method"], "tools/list");
        list.reply(json!({"tools":[tool("abc")]}));
        assert!(matches!(event(&mut client), Event::Tools(_)));
        client.call("abc", json!({"n":1})).unwrap();
        let call = local.next("POST");
        assert_eq!(call.data["method"], "tools/call");
        assert_eq!(call.data["params"]["arguments"]["n"], 1);
        call.respond(200,"text/event-stream; charset=utf-8","\u{feff}: comment\r\nid: event-4\r\nretry: 1\r\ndata:\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":\"p\",\"method\":\"ping\"}\r\n\r\n");
        let pong = local.next("POST");
        assert_eq!(pong.data, json!({"jsonrpc":"2.0","id":"p","result":{}}));
        pong.respond(202, "application/json", "");
        let get = local.next("GET");
        assert_eq!(get.headers["last-event-id"], "event-4");
        assert_eq!(get.headers["accept"], "text/event-stream");
        get.respond(200,"text/event-stream","event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\ndata: \"result\":{\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n\n");
        assert!(matches!(event(&mut client),Event::Result(s) if s=="done"));
        drop(client);
        local.next("DELETE").respond(405, "text/plain", "");
    }

    #[test]
    fn expired_session_never_replays_a_call() {
        let (local, mut client) = Local::open();
        local.initialize();
        local.next("POST").reply(json!({"tools":[tool("test")]}));
        assert!(matches!(event(&mut client), Event::Ready(_)));
        assert!(matches!(event(&mut client), Event::Tools(_)));
        client.call("test", json!({})).unwrap();
        let call = local.next("POST");
        assert_eq!(call.data["method"], "tools/call");
        call.respond(404, "text/plain", "expired");
        assert!(matches!(event(&mut client), Event::Error(_)));
        local.initialize();
        local.next("POST").reply(json!({"tools":[]}));
        assert!(matches!(event(&mut client), Event::Ready(_)));
        assert!(matches!(event(&mut client),Event::Tools(t) if t.is_empty()));
        drop(client);
        local.next("DELETE").respond(204, "text/plain", "");
    }

    #[test]
    fn repeated_cursor_fails_closed() {
        let (local, mut client) = Local::open();
        local.initialize();
        for _ in 0..2 {
            local
                .next("POST")
                .reply(json!({"tools":[],"nextCursor":"loop"}));
        }
        local.next("DELETE").respond(204, "text/plain", "");
        assert!(matches!(event(&mut client), Event::Ready(_)));
        assert!(matches!(event(&mut client),Event::Stopped(e) if e.contains("cursor")));
    }

    #[test]
    fn rpc_errors_are_recoverable_and_optional_lists_are_independent() {
        let (local, mut client) = Local::open();
        let request = local.next("POST");
        let mut info = init(json!({"tools":{},"prompts":{},"resources":{}}));
        info["protocolVersion"] = json!("2025-06-18");
        request.respond(
            200,
            "application/json\r\nMcp-Session-Id: local-123",
            &resp(1, info).to_string(),
        );
        local.next("POST").respond(202, "application/json", "");
        local.next("POST").reply(json!({"tools":[tool("test")]}));
        let prompts = local.next("POST");
        assert_eq!(prompts.data["method"], "prompts/list");
        prompts.respond(
            200,
            "application/json",
            &json!({
                "jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"No prompts"}
            })
            .to_string(),
        );
        local.next("POST").reply(json!({"resources":[]}));
        assert!(matches!(event(&mut client), Event::Ready(_)));
        assert!(matches!(event(&mut client), Event::Tools(_)));
        assert!(matches!(event(&mut client),Event::Error(s) if s=="No prompts"));
        assert!(matches!(event(&mut client),Event::Resources(r) if r.is_empty()));
        client.call("test", json!({})).unwrap();
        local
            .next("POST")
            .reply(json!({"structuredContent":{"passed":true}}));
        assert!(matches!(event(&mut client),Event::Result(s) if s=="{\"passed\":true}"));
        drop(client);
        local.next("DELETE").respond(204, "text/plain", "");
    }

    #[test]
    fn launch_errors_are_delivered_without_echoing_credentials() {
        let target = Target::Http {
            url: "https://u:private@example.invalid".into(),
            headers: vec![],
        };
        let mut client = Client::start(&Context::default(), target).unwrap();
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(event) = client.poll().pop() {
                assert!(matches!(event,Event::Stopped(message) if !message.contains("private")));
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn reject_unsafe_endpoints_and_framing_headers() {
        for url in [
            "http://localhost:5000",
            "https://u:p@example.invalid/mcp",
            "file:///tmp/x",
            "https://example.invalid/#f",
        ] {
            assert!(Http::new(url.into(), vec![]).is_err());
        }
        for (k, v) in [
            ("HOST", "other"),
            ("Mcp-Session-ID", "123"),
            ("transfer-encoding", "chunked"),
            ("X-Z", "abc\r\nHost: test"),
        ] {
            assert!(
                Http::new("https://example.invalid".into(), vec![(k.into(), v.into())]).is_err()
            );
        }
    }

    #[test]
    fn split_crlf_and_strict_response_matching() {
        let mut reader = BufReader::with_capacity(1, b"a\r\nb\rc\n\r\n".as_slice());
        let mut cr = false;
        for text in ["a", "b", "c", ""] {
            assert_eq!(
                event_line(&mut reader, &mut cr).unwrap().unwrap(),
                text.as_bytes()
            );
        }
        assert!(event_line(&mut reader, &mut cr).unwrap().is_none());
        assert!(read_frame(&mut b"truncated".as_slice()).is_err());
        assert!(read_frame(&mut vec![b'x'; LIMIT + 1].as_slice()).is_err());
        for v in [
            resp(2, json!({})),
            json!({"id":1,"result":{}}),
            json!({"jsonrpc":"2.0","id":1,"result":{},"error":{}}),
            json!([]),
        ] {
            assert!(incoming(v.to_string().as_bytes(), Some(1), &mut [false; 3]).is_err());
        }
    }
}
