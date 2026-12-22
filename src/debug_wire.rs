//! Stdio transport for the Debug Adapter Protocol. Keep process creation,
// framed I/O, backpressure, and child cleanup off the UI update thread.
use super::config::Launch;
#[path = "debug_node.rs"]
mod node;
use eframe::egui::Context;
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

const MAX_HEADER: usize = 8192;
const MAX_BODY: usize = 16 * 1024 * 1024;
const INVALID: &str = "Malformed debug adapter header";

pub(super) fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut remaining = MAX_HEADER;
    let mut length = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = reader
            .by_ref()
            .take(remaining as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 && remaining == MAX_HEADER {
            return Ok(None);
        }
        if size == 0 || size > remaining || !line.ends_with(b"\n") {
            return Err(io::Error::other(INVALID));
        }
        remaining -= size;
        let header = std::str::from_utf8(&line)
            .map_err(|_| io::Error::other(INVALID))?
            .trim_end();
        if header.is_empty() {
            break;
        }
        let (key, value) = header
            .split_once(':')
            .ok_or_else(|| io::Error::other(INVALID))?;
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err(io::Error::other(INVALID));
            }
            length = value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=MAX_BODY).contains(n));
            if length.is_none() {
                return Err(io::Error::other(INVALID));
            }
        }
    }
    let mut body = vec![0; length.ok_or_else(|| io::Error::other(INVALID))?];
    reader.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

pub(super) fn write_frame(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_BODY {
        return Err(io::Error::other("Debug adapter request is too large"));
    }
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

#[derive(Debug)]
pub(super) enum Event {
    Message(Value),
    Stderr(String),
    Error(String),
    Closed,
}

#[derive(Clone)]
struct Sink {
    events: SyncSender<Event>,
    ctx: Context,
}
impl Sink {
    fn emit(&self, event: Event) -> bool {
        let sent = self.events.send(event).is_ok();
        if sent {
            self.ctx.request_repaint();
        }
        sent
    }
}

pub(super) struct Transport {
    requests: SyncSender<Value>,
    pub events: Receiver<Event>,
    shutdown: Sender<()>,
    endpoint: Option<std::sync::Arc<node::Endpoint>>,
    supervisor: Option<thread::JoinHandle<()>>,
}
impl Transport {
    pub fn spawn(launch: &Launch, ctx: &Context) -> io::Result<Self> {
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .current_dir(&launch.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("DO_NOT_TRACK", "1")
            .env("NO_TELEMETRY", "1")
            .env("OTEL_SDK_DISABLED", "true")
            .env_remove("ELECTRON_RUN_AS_NODE")
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        if launch.js_debug {
            return node::spawn(command, ctx);
        }
        let (requests, queue) = mpsc::sync_channel(256);
        let (events, input) = mpsc::sync_channel(24);
        let (shutdown, stop) = mpsc::channel();
        let sink = Sink {
            events,
            ctx: ctx.clone(),
        };
        let supervisor = thread::Builder::new()
            .name("oxide-dap".into())
            .spawn(move || {
                if let Err(error) = supervise(command, queue, stop, &sink) {
                    sink.emit(Event::Error(format!("Debug adapter failed. {error}")));
                }
                sink.emit(Event::Closed);
            })?;
        Ok(Self {
            requests,
            events: input,
            shutdown,
            endpoint: None,
            supervisor: Some(supervisor),
        })
    }
    pub fn target(&self, id: &str) -> io::Result<Self> {
        let endpoint = self.endpoint.clone().ok_or_else(|| {
            io::Error::other("Only a local JavaScript debugger may request a target")
        })?;
        node::child(endpoint, id)
    }
    pub fn send(&self, message: Value) -> Result<(), String> {
        self.requests.try_send(message).map_err(|e| {
            match e {
                mpsc::TrySendError::Full(_) => "The debug adapter is not consuming requests.",
                mpsc::TrySendError::Disconnected(_) => "The debug adapter is disconnected.",
            }
            .to_owned()
        })
    }
    pub fn close(&self) {
        let _ = self.shutdown.send(());
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.close();
        // Normally poll() receives Closed after the adapter has been reaped.
        // On process exit or workspace revocation the UI can go away first.
        // Keep draining bounded output so the supervisor can disconnect, then
        // reap the owned adapter before the Rust process terminates.
        if let Some(worker) = self.supervisor.take() {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !worker.is_finished() && Instant::now() < deadline {
                if matches!(
                    self.events.recv_timeout(Duration::from_millis(8)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                ) {
                    break;
                }
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

fn supervise(
    mut command: Command,
    queue: Receiver<Value>,
    stop: Receiver<()>,
    sink: &Sink,
) -> io::Result<()> {
    if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Ok(());
    }
    let mut child = command.spawn()?;
    // The supervisor remains responsible for its own child even when one
    // of the pipe threads fails to start or the application closes.
    let result = (|| -> io::Result<()> {
        let mut stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing adapter stdout"))?,
        );
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Missing adapter stdin"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("Missing adapter stderr"))?;
        let reader = sink.clone();
        let (finished, done) = mpsc::channel();
        thread::Builder::new()
            .name("oxide-dap-read".into())
            .spawn(move || {
                loop {
                    match read_frame(&mut stdout) {
                        Ok(Some(value)) => {
                            if !reader.emit(Event::Message(value)) {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            reader.emit(Event::Error(format!(
                                "Debug adapter protocol error. {error}"
                            )));
                            break;
                        }
                    }
                }
                let _ = finished.send(());
            })?;
        let writer = sink.clone();
        thread::Builder::new()
            .name("oxide-dap-write".into())
            .spawn(move || {
                while let Ok(value) = queue.recv() {
                    if let Err(error) = write_frame(&mut stdin, &value) {
                        writer.emit(Event::Error(format!(
                            "Could not write to the debug adapter. {error}"
                        )));
                        break;
                    }
                }
            })?;
        let log = sink.clone();
        thread::Builder::new()
            .name("oxide-dap-log".into())
            .spawn(move || {
                let mut chunk = [0; 4096];
                while let Ok(n) = stderr.read(&mut chunk) {
                    if n == 0
                        || !log.emit(Event::Stderr(
                            String::from_utf8_lossy(&chunk[..n]).into_owned(),
                        ))
                    {
                        break;
                    }
                }
            })?;
        let mut deadline = None;
        loop {
            if let Some(status) = child.try_wait()? {
                // Drain any last framed output before notifying the UI.
                let _ = done.recv_timeout(Duration::from_millis(650));
                if !status.success() && deadline.is_none() {
                    sink.emit(Event::Error(format!("Debug adapter exited with {status}.")));
                }
                return Ok(());
            }
            if let Some(limit) = deadline {
                if Instant::now() >= limit {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            } else if done.try_recv().is_ok()
                || !matches!(
                    stop.recv_timeout(Duration::from_millis(80)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            {
                // disconnect is queued first. Give the adapter a chance to
                // terminate a launched process or detach from an existing one.
                deadline = Some(Instant::now() + Duration::from_secs(2));
            }
        }
        Ok(())
    })();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
