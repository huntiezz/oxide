//! Asynchronous DAP request and event state. A pause epoch prevents late
//! responses from a prior frame or stop from replacing the current inspector.
use super::{
    Breakpoints, Command,
    config::Launch,
    wire::{Event, Transport},
};
use eframe::egui::Context;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc::TryRecvError};
use std::time::{Duration, Instant};

const PAGE: usize = 100;
const MAX_VARIABLES: usize = 5000;
const MAX_LOG: usize = 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Starting,
    Running,
    Paused,
    Stopping,
    Finished,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Channel {
    Info,
    Error,
    Input,
    Output,
    Value,
}
pub(super) struct Line {
    pub channel: Channel,
    pub text: String,
}
#[derive(Default)]
pub(super) struct Console {
    pub lines: VecDeque<Line>,
    bytes: usize,
    continuation: bool,
}
impl Console {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn add(&mut self, channel: Channel, message: &str) {
        self.continuation = false;
        self.output(channel, message);
        self.continuation = false;
    }
    fn output(&mut self, channel: Channel, output: &str) {
        for line in output.split_inclusive('\n') {
            let text = clip(line.trim_end_matches(['\r', '\n']), 4096);
            if self.continuation
                && let Some(previous) = self.lines.back_mut()
                && previous.channel == channel
                && previous.text.len() + text.len() < 8192
            {
                previous.text.push_str(&text);
            } else {
                self.lines.push_back(Line {
                    channel,
                    text: text.clone(),
                });
            }
            self.continuation = !line.ends_with('\n');
            self.bytes += text.len();
            while self.bytes > MAX_LOG || self.lines.len() > 2500 {
                let Some(row) = self.lines.pop_front() else {
                    break;
                };
                self.bytes = self.bytes.saturating_sub(row.text.len());
            }
        }
    }
}

fn clip(input: &str, limit: usize) -> String {
    let mut value: String = input
        .chars()
        .take(limit)
        .filter(|c| !c.is_control() || *c == '\t')
        .collect();
    if input.len() > limit && input.chars().nth(limit).is_some() {
        value.push('…')
    }
    value
}
fn number(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or_default()
}
fn label<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

pub(super) struct Thread {
    pub id: i64,
    pub name: String,
}
pub(super) struct StackFrame {
    pub id: i64,
    pub name: String,
    pub file: Option<PathBuf>,
    pub source: String,
    pub row: usize,
    pub column: usize,
}
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub name: String,
    pub value: String,
    pub kind: String,
    pub reference: i64,
    pub expensive: bool,
}
impl Item {
    fn parse(value: &Value) -> Self {
        Self {
            name: clip(label(value, "name"), 256),
            value: clip(label(value, "value"), 2048),
            kind: clip(label(value, "type"), 128),
            reference: number(value, "variablesReference"),
            expensive: flag(value, "expensive"),
        }
    }
}

#[derive(Debug)]
enum Request {
    Initialize,
    Launch,
    Configuration,
    Points(PathBuf, u64),
    Threads(u64),
    Stack(u64),
    Scopes(u64),
    Variables(u64, i64, usize),
    Resume(u64),
    Pause,
    Evaluate,
}

pub(super) struct Session {
    pub launch: Launch,
    pub phase: Phase,
    pub reason: String,
    pub console: Console,
    pub threads: Vec<Thread>,
    pub thread_id: Option<i64>,
    pub frames: Vec<StackFrame>,
    pub frame_id: Option<i64>,
    pub scopes: Vec<Item>,
    pub variables: HashMap<i64, Vec<Item>>,
    pub more: HashSet<i64>,
    pub location: Option<(PathBuf, usize)>,
    pub navigation: Option<(PathBuf, usize, usize)>,
    pub pending_variables: HashSet<i64>,
    pub exit_code: Option<i64>,
    pub epoch: u64,
    wire: Option<Transport>,
    next_seq: i64,
    requests: HashMap<i64, Request>,
    revisions: HashMap<PathBuf, u64>,
    initialized: bool,
    launch_sent: bool,
    configuration_done: bool,
    supports_configuration_done: bool,
    pause_requested: bool,
    started_at: Instant,
}

impl Session {
    pub fn new(launch: Launch, ctx: &Context) -> Result<Self, String> {
        let wire = Transport::spawn(&launch, ctx)
            .map_err(|e| format!("Could not start the adapter. {e}"))?;
        let mut session = Self {
            launch,
            phase: Phase::Starting,
            reason: String::new(),
            console: Console::default(),
            threads: Vec::new(),
            thread_id: None,
            frames: Vec::new(),
            frame_id: None,
            scopes: Vec::new(),
            variables: HashMap::new(),
            more: HashSet::new(),
            location: None,
            navigation: None,
            pending_variables: HashSet::new(),
            exit_code: None,
            epoch: 0,
            wire: Some(wire),
            next_seq: 1,
            requests: HashMap::new(),
            revisions: HashMap::new(),
            initialized: false,
            launch_sent: false,
            configuration_done: false,
            supports_configuration_done: false,
            pause_requested: false,
            started_at: Instant::now(),
        };
        session
            .console
            .add(Channel::Info, &format!("Starting {}", session.launch.name));
        let arguments = json!({
            "adapterID":session.launch.kind,"clientID":"oxide","clientName":"Oxide","locale":"en-US",
            "pathFormat":"path","linesStartAt1":true,"columnsStartAt1":true,"supportsVariableType":true,
            "supportsVariablePaging":true,"supportsRunInTerminalRequest":false,
            "supportsStartDebuggingRequest":false,"supportsProgressReporting":false
        });
        session.request("initialize", arguments, Request::Initialize)?;
        Ok(session)
    }

    pub fn active(&self) -> bool {
        self.phase != Phase::Finished
    }
    pub fn paused(&self) -> bool {
        self.phase == Phase::Paused
    }
    pub fn label(&self) -> &str {
        match self.phase {
            Phase::Starting => "Starting",
            Phase::Running => "Running",
            Phase::Paused => "Paused",
            Phase::Stopping => "Stopping",
            Phase::Finished => "Ended",
        }
    }
    fn send(&mut self, mut message: Value) -> Result<i64, String> {
        let seq = self.next_seq;
        message["seq"] = json!(seq);
        self.wire
            .as_ref()
            .ok_or("The debug session ended.")?
            .send(message)?;
        self.next_seq += 1;
        Ok(seq)
    }
    fn request(&mut self, name: &str, args: Value, kind: Request) -> Result<(), String> {
        if self.requests.len() >= 512 {
            return Err("Too many pending debug adapter requests.".into());
        }
        let seq = self.send(json!({"type":"request","command":name,"arguments":args}))?;
        self.requests.insert(seq, kind);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.disconnect(self.launch.request == "launch")
    }
    fn disconnect(&mut self, terminate: bool) {
        if matches!(self.phase, Phase::Stopping | Phase::Finished) {
            return;
        }
        self.phase = Phase::Stopping;
        self.clear_frame();
        let _=self.send(json!({"type":"request","command":"disconnect","arguments":{"restart":false,"terminateDebuggee":terminate}}));
        if let Some(wire) = &self.wire {
            wire.close()
        }
    }

    fn finish(&mut self, points: &mut Breakpoints) {
        self.phase = Phase::Finished;
        self.clear_frame();
        self.threads.clear();
        self.thread_id = None;
        self.requests.clear();
        self.wire = None;
        for lines in points.values_mut() {
            for point in Arc::make_mut(lines).values_mut() {
                point.reset();
            }
        }
        if self.exit_code.is_none() {
            self.console.add(Channel::Info, "Debug session ended.");
        }
    }

    pub fn poll(&mut self, ctx: &Context, points: &mut Breakpoints) {
        let start = Instant::now();
        for index in 0..64 {
            let Some(wire) = &self.wire else { return };
            let result = match wire.events.try_recv() {
                Ok(Event::Message(value)) => self.message(&value, points),
                Ok(Event::Stderr(data)) => {
                    self.console.output(Channel::Error, &data);
                    Ok(())
                }
                Ok(Event::Error(error)) => Err(error),
                Ok(Event::Closed) | Err(TryRecvError::Disconnected) => {
                    self.finish(points);
                    return;
                }
                Err(TryRecvError::Empty) => break,
            };
            if let Err(error) = result {
                self.console.add(Channel::Error, &error);
                self.stop();
            }
            if index == 63 || start.elapsed() > Duration::from_millis(3) {
                ctx.request_repaint();
                break;
            }
        }
        if self.phase == Phase::Starting {
            if self.started_at.elapsed() > Duration::from_secs(30) {
                self.console.add(
                    Channel::Error,
                    "The debug adapter did not complete startup within 30 seconds.",
                );
                self.stop();
            } else {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    pub fn sync_points(&mut self, path: &Path, points: &mut Breakpoints) -> Result<(), String> {
        if !self.initialized || matches!(self.phase, Phase::Finished | Phase::Stopping) {
            return Ok(());
        }
        let requested: Vec<Value> = if let Some(lines) = points.get_mut(path) {
            Arc::make_mut(lines)
                .iter_mut()
                .filter(|(_, point)| point.enabled)
                .map(|(row, point)| {
                    point.verified = false;
                    point.id = None;
                    point.message = None;
                    json!({"line":row+1})
                })
                .collect()
        } else {
            Vec::new()
        };
        let revision = self.revisions.entry(path.to_owned()).or_default();
        *revision += 1;
        let version = *revision;
        self.request("setBreakpoints",json!({
            "source":{"path":path,"name":path.file_name().unwrap_or_default().to_string_lossy()},
            "breakpoints":requested,"sourceModified":false
        }),Request::Points(path.to_owned(),version))
    }

    fn configure(&mut self) -> Result<(), String> {
        if self.configuration_done
            || !self.initialized
            || !self.launch_sent
            || self
                .requests
                .values()
                .any(|r| matches!(r, Request::Points(..)))
        {
            return Ok(());
        }
        self.configuration_done = true;
        if self.supports_configuration_done {
            self.request("configurationDone", json!({}), Request::Configuration)?;
        }
        Ok(())
    }

    fn message(&mut self, value: &Value, points: &mut Breakpoints) -> Result<(), String> {
        match label(value, "type") {
            "response" => self.response(value, points),
            "event" => self.event(label(value, "event"), &value["body"], points),
            "request" => {
                // Never execute adapter-supplied shell commands or start
                // nested sessions without a reviewed local configuration.
                let command = label(value, "command");
                let message = format!(
                    "Unsupported debug adapter request {command}. Use the internal console."
                );
                self.console.add(Channel::Error, &message);
                self.send(json!({"type":"response","command":command,"request_seq":number(value,"seq"),"success":false,"message":message}))?;
                Ok(())
            }
            _ => Err("Unknown debug adapter message type.".into()),
        }
    }

    fn event(&mut self, event: &str, body: &Value, points: &mut Breakpoints) -> Result<(), String> {
        if self.phase == Phase::Stopping && !matches!(event, "exited" | "output") {
            return Ok(());
        }
        match event {
            "initialized" if !self.initialized => {
                self.initialized = true;
                for path in points.keys().cloned().collect::<Vec<_>>() {
                    self.sync_points(&path, points)?;
                }
                self.configure()?;
            }
            "output" => {
                let channel = match label(body, "category") {
                    "telemetry" => return Ok(()),
                    "stderr" => Channel::Error,
                    "console" | "important" => Channel::Info,
                    _ => Channel::Output,
                };
                self.console.output(channel, label(body, "output"));
            }
            "thread" => {
                let id = number(body, "threadId");
                if label(body, "reason") == "started" {
                    self.thread_id.get_or_insert(id);
                } else if label(body, "reason") == "exited" {
                    self.threads.retain(|t| t.id != id);
                    if self.thread_id == Some(id) {
                        self.thread_id = self.threads.first().map(|t| t.id);
                    }
                }
            }
            "stopped" => {
                self.clear_frame();
                self.phase = Phase::Paused;
                self.pause_requested = false;
                self.thread_id = body
                    .get("threadId")
                    .and_then(Value::as_i64)
                    .or(self.thread_id);
                self.reason = clip(text_reason(body), 260);
                self.console
                    .add(Channel::Info, &format!("Paused · {}", self.reason));
                self.request("threads", json!({}), Request::Threads(self.epoch))?;
            }
            "continued" => self.running(),
            "terminated" => self.disconnect(false),
            "exited" => {
                let code = number(body, "exitCode");
                self.exit_code = Some(code);
                self.console.add(
                    if code == 0 {
                        Channel::Info
                    } else {
                        Channel::Error
                    },
                    &format!("Program exited with code {code}."),
                );
            }
            "breakpoint" => {
                let entry = &body["breakpoint"];
                if let Some(id) = entry.get("id").and_then(Value::as_i64) {
                    for lines in points.values_mut() {
                        if let Some(point) =
                            Arc::make_mut(lines).values_mut().find(|p| p.id == Some(id))
                        {
                            point.verified =
                                label(body, "reason") != "removed" && flag(entry, "verified");
                            point.message = entry
                                .get("message")
                                .and_then(Value::as_str)
                                .map(|s| clip(s, 400));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn response(&mut self, value: &Value, points: &mut Breakpoints) -> Result<(), String> {
        let Some(request) = self.requests.remove(&number(value, "request_seq")) else {
            return Ok(());
        };
        if self.phase == Phase::Stopping {
            return Ok(());
        }
        let body = &value["body"];
        if !flag(value, "success") {
            let detail = label(value, "message");
            let info = if detail.is_empty() {
                label(&body["error"], "format")
            } else {
                detail
            };
            let error = format!("{} failed · {}", label(value, "command"), clip(info, 600));
            match request {
                Request::Initialize | Request::Launch | Request::Configuration => {
                    return Err(error);
                }
                Request::Variables(epoch, reference, _) if self.epoch == epoch => {
                    self.pending_variables.remove(&reference);
                    self.variables.entry(reference).or_default();
                    self.more.remove(&reference);
                }
                Request::Points(path, revision) => {
                    if self.revisions.get(&path) == Some(&revision)
                        && let Some(lines) = points.get_mut(&path)
                    {
                        for point in Arc::make_mut(lines).values_mut().filter(|p| p.enabled) {
                            point.message = Some(error.clone());
                            point.verified = false;
                        }
                    }
                    self.configure()?;
                }
                Request::Threads(epoch)
                    if self.epoch == epoch && self.paused() && self.thread_id.is_some() =>
                {
                    self.stack()?
                }
                _ => {}
            }
            self.console.add(Channel::Error, &error);
            return Ok(());
        }
        match request {
            Request::Initialize => {
                self.supports_configuration_done = flag(body, "supportsConfigurationDoneRequest");
                self.launch_sent = true;
                let command = self.launch.request.clone();
                self.request(&command, self.launch.arguments.clone(), Request::Launch)?;
                self.configure()?;
            }
            Request::Launch => {
                if self.phase == Phase::Starting {
                    self.phase = Phase::Running;
                }
            }
            Request::Configuration => {}
            Request::Points(path, revision) => {
                if self.revisions.get(&path) == Some(&revision)
                    && let Some(lines) = points.get_mut(&path)
                {
                    let entries = list(body, "breakpoints");
                    for (n, (row, point)) in Arc::make_mut(lines)
                        .iter_mut()
                        .filter(|(_, p)| p.enabled)
                        .enumerate()
                    {
                        let reply = entries.get(n).unwrap_or(&Value::Null);
                        point.verified = flag(reply, "verified");
                        point.id = reply.get("id").and_then(Value::as_i64);
                        let actual = number(reply, "line");
                        point.message = reply
                            .get("message")
                            .and_then(Value::as_str)
                            .map(|s| clip(s, 400))
                            .or_else(|| {
                                (actual > 0 && actual as usize != row + 1)
                                    .then(|| format!("Bound to line {actual}."))
                            });
                    }
                }
                self.configure()?;
            }
            Request::Threads(epoch) if epoch == self.epoch => {
                self.threads = list(body, "threads")
                    .iter()
                    .take(256)
                    .filter_map(|v| {
                        Some(Thread {
                            id: v.get("id")?.as_i64()?,
                            name: clip(label(v, "name"), 300),
                        })
                    })
                    .collect();
                if let Some(first) = self.threads.first()
                    && !self.threads.iter().any(|t| Some(t.id) == self.thread_id)
                {
                    self.thread_id = Some(first.id);
                }
                if self.paused() {
                    self.stack()?
                } else if self.pause_requested {
                    self.pause_requested = false;
                    if let Some(id) = self.thread_id {
                        self.request("pause", json!({"threadId":id}), Request::Pause)?;
                    } else {
                        self.console
                            .add(Channel::Error, "No running threads are available.");
                    }
                }
            }
            Request::Stack(epoch) if epoch == self.epoch && self.paused() => {
                self.frames = list(body, "stackFrames")
                    .iter()
                    .take(256)
                    .filter_map(|v| {
                        let source = &v["source"];
                        let file = source
                            .get("path")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(|s| {
                                let path = PathBuf::from(s);
                                if path.is_absolute() {
                                    path
                                } else {
                                    self.launch.root.join(path)
                                }
                            });
                        Some(StackFrame {
                            id: v.get("id")?.as_i64()?,
                            name: clip(label(v, "name"), 240),
                            file,
                            source: clip(label(source, "name"), 220),
                            row: number(v, "line").saturating_sub(1).max(0) as usize,
                            column: number(v, "column").saturating_sub(1).max(0) as usize,
                        })
                    })
                    .collect();
                if let Some(first) = self.frames.first() {
                    self.select_frame(first.id)?;
                }
            }
            Request::Scopes(epoch) if epoch == self.epoch && self.paused() => {
                self.scopes = list(body, "scopes")
                    .iter()
                    .take(128)
                    .map(Item::parse)
                    .collect();
                let initial: Vec<_> = self
                    .scopes
                    .iter()
                    .filter(|scope| !scope.expensive)
                    .take(4)
                    .map(|scope| scope.reference)
                    .collect();
                for reference in initial {
                    self.expand(reference, false)?;
                }
            }
            Request::Variables(epoch, reference, offset)
                if epoch == self.epoch && self.paused() =>
            {
                self.pending_variables.remove(&reference);
                let items = list(body, "variables");
                let variables = self.variables.entry(reference).or_default();
                if variables.len() != offset {
                    return Ok(());
                }
                let cap = MAX_VARIABLES.saturating_sub(variables.len());
                // Some adapters ignore count and return the entire scope.
                // Keep that result once, never ask for the same page again.
                variables.extend(items.iter().take(cap).map(Item::parse));
                if items.len() == PAGE && variables.len() < MAX_VARIABLES {
                    self.more.insert(reference);
                } else {
                    self.more.remove(&reference);
                }
            }
            Request::Evaluate => {
                self.console.add(Channel::Value, label(body, "result"));
            }
            Request::Resume(epoch) if epoch == self.epoch => self.running(),
            _ => {}
        }
        Ok(())
    }

    fn clear_inspector(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.frame_id = None;
        self.location = None;
        self.navigation = None;
        self.scopes.clear();
        self.variables.clear();
        self.more.clear();
        self.pending_variables.clear();
    }
    fn clear_frame(&mut self) {
        self.clear_inspector();
        self.frames.clear();
        self.reason.clear();
    }
    fn running(&mut self) {
        self.phase = Phase::Running;
        self.clear_frame();
    }
    fn stack(&mut self) -> Result<(), String> {
        let Some(id) = self.thread_id else {
            self.console.add(
                Channel::Error,
                "The adapter reported a pause without a thread.",
            );
            return Ok(());
        };
        self.request(
            "stackTrace",
            json!({"threadId":id,"startFrame":0,"levels":128}),
            Request::Stack(self.epoch),
        )
    }
    pub fn select_thread(&mut self, id: i64) -> Result<(), String> {
        if !self.paused() || !self.threads.iter().any(|t| t.id == id) {
            return Ok(());
        }
        self.thread_id = Some(id);
        self.clear_frame();
        self.stack()
    }
    pub fn select_frame(&mut self, id: i64) -> Result<(), String> {
        if !self.paused() || !self.frames.iter().any(|f| f.id == id) {
            return Ok(());
        }
        self.clear_inspector();
        self.frame_id = Some(id);
        if let Some(frame) = self.frames.iter().find(|f| f.id == id)
            && let Some(path) = &frame.file
        {
            self.location = Some((path.clone(), frame.row));
            self.navigation = Some((path.clone(), frame.row, frame.column));
        }
        self.request("scopes", json!({"frameId":id}), Request::Scopes(self.epoch))
    }
    pub fn expand(&mut self, reference: i64, next: bool) -> Result<(), String> {
        if reference <= 0
            || !self.paused()
            || self.pending_variables.contains(&reference)
            || (self.variables.contains_key(&reference) && !next)
            || (next && !self.more.contains(&reference))
        {
            return Ok(());
        }
        let start = self.variables.get(&reference).map_or(0, Vec::len);
        self.request(
            "variables",
            json!({"variablesReference":reference,"start":start,"count":PAGE}),
            Request::Variables(self.epoch, reference, start),
        )?;
        self.pending_variables.insert(reference);
        Ok(())
    }
    pub fn evaluate(&mut self, expression: &str) -> Result<(), String> {
        if !matches!(self.phase, Phase::Running | Phase::Paused) {
            return Err("Start a debug session before evaluating expressions.".into());
        }
        if expression.trim().is_empty() {
            return Ok(());
        }
        if expression.len() > 16384 {
            return Err("The debug expression is too long.".into());
        }
        let mut args = json!({"expression":expression,"context":"repl"});
        if let Some(frame_id) = self.frame_id {
            args["frameId"] = json!(frame_id)
        }
        self.console.add(Channel::Input, &format!("› {expression}"));
        self.request("evaluate", args, Request::Evaluate)
    }
    pub fn control(&mut self, command: Command) -> Result<(), String> {
        if command == Command::Stop {
            self.stop();
            return Ok(());
        }
        if command == Command::Pause && self.phase == Phase::Running {
            if let Some(id) = self.thread_id {
                return self.request("pause", json!({"threadId":id}), Request::Pause);
            }
            self.pause_requested = true;
            return self.request("threads", json!({}), Request::Threads(self.epoch));
        }
        if !self.paused() {
            return Err("Pause the program to step through it.".into());
        }
        if self
            .requests
            .values()
            .any(|r| matches!(r,Request::Resume(epoch) if *epoch==self.epoch))
        {
            return Ok(());
        }
        let id = self.thread_id.ok_or("Choose a thread first.")?;
        let request = match command {
            Command::Start => "continue",
            Command::StepOver => "next",
            Command::StepInto => "stepIn",
            Command::StepOut => "stepOut",
            _ => return Err("This action requires a running program.".into()),
        };
        self.request(request, json!({"threadId":id}), Request::Resume(self.epoch))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
fn text_reason(body: &Value) -> &str {
    ["description", "text", "reason"]
        .into_iter()
        .map(|k| label(body, k))
        .find(|v| !v.is_empty())
        .unwrap_or("Paused")
}
