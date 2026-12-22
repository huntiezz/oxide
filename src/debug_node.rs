//! Microsoft js-debug's standalone server speaks DAP over one local IPC
//! connection per target. The server belongs to the reviewed launch. Child
//! requests can only join that server and never spawn an adapter or a shell.
use super::*;
use std::collections::HashSet;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Endpoint {
    address: String,
    scratch: tempfile::TempDir,
    targets: Mutex<HashSet<String>>,
    ctx: Context,
}

impl Endpoint {
    fn new(ctx: &Context) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("oxide-js-").rand_bytes(20);
        #[cfg(unix)]
        let (scratch, address) = {
            use std::os::unix::fs::PermissionsExt;
            // Keep the address short even with a long per-user TMPDIR.
            let scratch = builder.tempdir_in("/tmp")?;
            std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700))?;
            let address = scratch
                .path()
                .join("adapter.sock")
                .to_string_lossy()
                .into_owned();
            (scratch, address)
        };
        #[cfg(windows)]
        let (scratch, address) = {
            let scratch = builder.tempdir()?;
            let name = scratch
                .path()
                .file_name()
                .ok_or_else(|| io::Error::other("Missing private socket name"))?;
            let address = format!(r"\\.\pipe\{}", name.to_string_lossy());
            (scratch, address)
        };
        Ok(Self {
            address,
            scratch,
            targets: Mutex::new(HashSet::new()),
            ctx: ctx.clone(),
        })
    }
}

pub(super) fn spawn(mut command: Command, ctx: &Context) -> io::Result<Transport> {
    let endpoint = Arc::new(Endpoint::new(ctx)?);
    command
        .arg(&endpoint.address)
        .stdin(Stdio::null())
        .env("TMP", endpoint.scratch.path())
        .env("TEMP", endpoint.scratch.path())
        .env("TMPDIR", endpoint.scratch.path())
        .env_remove("VSCODE_INSPECTOR_OPTIONS")
        .env_remove("L10N_FSPATH_TO_BUNDLE")
        .env_remove("NODE_V8_COVERAGE");
    start(endpoint, Some(command))
}

pub(super) fn child(endpoint: Arc<Endpoint>, target: &str) -> io::Result<Transport> {
    {
        let mut seen = endpoint
            .targets
            .lock()
            .map_err(|_| io::Error::other("Target registry is closed"))?;
        if seen.len() >= 32 || !seen.insert(target.to_owned()) {
            return Err(io::Error::other(
                "Duplicate or excessive JavaScript debug target",
            ));
        }
    }
    start(endpoint, None)
}

fn start(endpoint: Arc<Endpoint>, command: Option<Command>) -> io::Result<Transport> {
    let (requests, queue) = mpsc::sync_channel(256);
    let (events, input) = mpsc::sync_channel(24);
    let (shutdown, stop) = mpsc::channel();
    let sink = Sink {
        events,
        ctx: endpoint.ctx.clone(),
    };
    let worker = endpoint.clone();
    let owns_server = command.is_some();
    let supervisor = thread::Builder::new()
        .name("oxide-js-dap".into())
        .spawn(move || {
            let result = if let Some(mut command) = command {
                serve(&worker, &mut command, &sink, queue, stop)
            } else {
                connection(&worker, &sink, queue, stop, None)
            };
            if let Err(error) = result {
                sink.emit(Event::Error(format!("JavaScript debugger failed. {error}")));
            }
            sink.emit(Event::Closed);
        })?;
    Ok(Transport {
        requests,
        events: input,
        shutdown,
        endpoint: Some(endpoint),
        supervisor: owns_server.then_some(supervisor),
    })
}

fn serve(
    endpoint: &Endpoint,
    command: &mut Command,
    sink: &Sink,
    queue: Receiver<Value>,
    stop: Receiver<()>,
) -> io::Result<()> {
    if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Ok(());
    }
    let mut child = command.spawn()?;
    let result = (|| -> io::Result<()> {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing server stdout"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("Missing server stderr"))?;
        let (tx, ready) = mpsc::sync_channel(1);
        let expected = format!("Debug server listening at {}", endpoint.address);
        thread::Builder::new()
            .name("oxide-js-startup".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                if reader.by_ref().take(4096).read_line(&mut line).is_ok()
                    && line.trim_end() == expected
                {
                    let _ = tx.send(());
                    let _ = io::copy(&mut reader, &mut io::sink());
                }
            })?;
        let log = sink.clone();
        thread::Builder::new()
            .name("oxide-js-stderr".into())
            .spawn(move || {
                let mut data = [0; 4096];
                while let Ok(count) = stderr.read(&mut data) {
                    if count == 0
                        || !log.emit(Event::Stderr(
                            String::from_utf8_lossy(&data[..count]).into_owned(),
                        ))
                    {
                        break;
                    }
                }
            })?;
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                return Ok(());
            }
            match ready.recv_timeout(Duration::from_millis(40)) {
                Ok(()) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other(
                        "The JavaScript debugger did not announce its local socket.",
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                    return Err(io::Error::other(
                        "The JavaScript debugger did not start in time.",
                    ));
                }
                _ => {}
            }
        }
        connection(endpoint, sink, queue, stop, Some(&mut child))
    })();
    // The standalone server normally remains available for more clients.
    // Oxide owns exactly one server per reviewed launch, so reap it here.
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(windows)]
struct PipeReader {
    handle: std::fs::File,
    cancel: Arc<AtomicBool>,
}

#[cfg(windows)]
impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use std::{ffi::c_void, os::windows::io::AsRawHandle, ptr::null_mut};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn PeekNamedPipe(
                pipe: *mut c_void,
                buffer: *mut c_void,
                size: u32,
                read: *mut u32,
                available: *mut u32,
                remaining: *mut u32,
            ) -> i32;
        }
        // Cloned synchronous pipe handles share the kernel file object.
        // Never block a request write on a read waiting for that very reply.
        // This is the sole reader and never consumes more than is available.
        while !self.cancel.load(Ordering::Acquire) && !buf.is_empty() {
            let mut available = 0;
            // SAFETY: the File owns a valid pipe for this call, available is
            // writable, and zero bytes are requested from the null buffer.
            let ok = unsafe {
                PeekNamedPipe(
                    self.handle.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                return if error.kind() == io::ErrorKind::BrokenPipe {
                    Ok(0)
                } else {
                    Err(error)
                };
            }
            if available > 0 {
                let len = buf.len().min(available as usize);
                return self.handle.read(&mut buf[..len]);
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(0)
    }
}

fn connection(
    endpoint: &Endpoint,
    sink: &Sink,
    queue: Receiver<Value>,
    stop: Receiver<()>,
    mut server: Option<&mut std::process::Child>,
) -> io::Result<()> {
    if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Ok(());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let channel = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&endpoint.address)?;
    #[cfg(unix)]
    let channel = std::os::unix::net::UnixStream::connect(&endpoint.address)?;
    #[cfg(windows)]
    let input = PipeReader {
        handle: channel.try_clone()?,
        cancel: cancel.clone(),
    };
    #[cfg(unix)]
    let input = channel.try_clone()?;
    let mut output = channel.try_clone()?;
    let (finish, done) = mpsc::channel();
    let mut reader = BufReader::new(input);
    let receivers = sink.clone();
    let finished = finish.clone();
    let closed = cancel.clone();
    thread::Builder::new()
        .name("oxide-js-read".into())
        .spawn(move || {
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(value)) => {
                        let disconnected =
                            value["type"] == "response" && value["command"] == "disconnect";
                        if !receivers.emit(Event::Message(value)) || disconnected {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        if !closed.load(Ordering::Acquire) {
                            receivers.emit(Event::Error(format!(
                                "Could not read the JavaScript debugger response. {e}"
                            )));
                        }
                        break;
                    }
                }
            }
            let _ = finished.send(());
        })?;
    let writer = sink.clone();
    let closed = cancel.clone();
    thread::Builder::new()
        .name("oxide-js-write".into())
        .spawn(move || {
            while !closed.load(Ordering::Acquire) {
                match queue.recv_timeout(Duration::from_millis(175)) {
                    Ok(message) => {
                        if let Err(e) = write_frame(&mut output, &message) {
                            if !closed.load(Ordering::Acquire) {
                                writer.emit(Event::Error(format!(
                                    "Could not send the JavaScript debugger request. {e}"
                                )));
                            }
                            let _ = finish.send(());
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        })?;
    let result = (|| -> io::Result<()> {
        loop {
            if done.try_recv().is_ok() {
                return Ok(());
            }
            if let Some(child) = server.as_deref_mut()
                && let Some(status) = child.try_wait()?
            {
                if !status.success() {
                    return Err(io::Error::other(format!(
                        "The JavaScript debugger exited with {status}."
                    )));
                }
                return Ok(());
            }
            if !matches!(
                stop.recv_timeout(Duration::from_millis(40)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                // disconnect is already in the request queue. Give it enough
                // time to kill a launch or detach cleanly from an attach.
                let _ = done.recv_timeout(Duration::from_secs(2));
                return Ok(());
            }
        }
    })();
    cancel.store(true, Ordering::Release);
    #[cfg(unix)]
    let _ = channel.shutdown(std::net::Shutdown::Both);
    result
}
