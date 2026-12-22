//! Explicit loopback-only port forwarding. A route is local to this window.
//! Tearing it down also closes established connections. No port scanning or
//! third-party tunnel service is involved.
use super::*;
use icons as i;
use std::io;
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const LIMIT: usize = 48;

#[derive(Default)]
struct Connections {
    stopping: AtomicBool,
    next: AtomicUsize,
    active: Mutex<HashMap<usize, (TcpStream, TcpStream)>>,
}

struct Route {
    local: u16,
    target: u16,
    label: String,
    connections: Arc<Connections>,
    worker: Option<thread::JoinHandle<()>>,
    issue: Arc<Mutex<String>>,
}
impl Route {
    fn start(local: u16, target: u16) -> io::Result<Self> {
        if target == 0 || local == target {
            return Err(io::Error::other(
                "Choose two distinct ports in the range 1–65535.",
            ));
        }
        let listener = TcpListener::bind((LOCAL, local))?;
        let local = listener.local_addr()?.port();
        if target == local {
            return Err(io::Error::other("Choose a different local port."));
        }
        listener.set_nonblocking(true)?;
        let connections = Arc::new(Connections::default());
        let pool = connections.clone();
        let issue = Arc::new(Mutex::new(String::new()));
        let status = issue.clone();
        let worker = thread::Builder::new()
            .name("oxide-local-port".into())
            .spawn(move || {
                while !pool.stopping.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((socket, peer)) if peer.ip().is_loopback() => {
                            let Ok(active) = pool.active.lock() else {
                                break;
                            };
                            if active.len() >= LIMIT {
                                continue;
                            }
                            drop(active);
                            let address = SocketAddrV4::new(LOCAL, target);
                            match TcpStream::connect_timeout(
                                &address.into(),
                                Duration::from_millis(750),
                            ) {
                                Ok(other) => {
                                    if let Ok(mut last) = status.lock() {
                                        last.clear();
                                    }
                                    if let Err(e) = relay(socket, other, &pool)
                                        && let Ok(mut last) = status.lock()
                                    {
                                        *last = e.to_string();
                                    }
                                }
                                Err(e) => {
                                    if let Ok(mut last) = status.lock() {
                                        *last = e.to_string();
                                    }
                                }
                            }
                        }
                        Ok(_) => continue,
                        Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::park_timeout(Duration::from_millis(45))
                        }
                        Err(e) => {
                            if let Ok(mut last) = status.lock() {
                                *last = e.to_string();
                            }
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            local,
            target,
            label: String::new(),
            worker: Some(worker),
            connections,
            issue,
        })
    }
}
fn relay(mut input: TcpStream, mut output: TcpStream, pool: &Arc<Connections>) -> io::Result<()> {
    // Winsock inherits the listener's nonblocking flag on accept. The
    // short-lived stream workers use blocking copies, like Unix accepts.
    input.set_nonblocking(false)?;
    output.set_nonblocking(false)?;
    let id = pool.next.fetch_add(1, Ordering::Relaxed);
    let mut left = input.try_clone()?;
    let mut right = output.try_clone()?;
    let pool = pool.clone();
    {
        let mut active = pool
            .active
            .lock()
            .map_err(|_| io::Error::other("Forward closed."))?;
        if pool.stopping.load(Ordering::Acquire) {
            return Ok(());
        }
        active.insert(id, (input.try_clone()?, output.try_clone()?));
    }
    let links = pool.clone();
    let spawned = thread::Builder::new()
        .name("oxide-local-stream".into())
        .spawn(move || {
            let forward = thread::Builder::new()
                .name("oxide-local-reply".into())
                .spawn(move || {
                    let _ = io::copy(&mut right, &mut left);
                    let _ = left.shutdown(Shutdown::Write);
                });
            if let Ok(join) = forward {
                let _ = io::copy(&mut input, &mut output);
                let _ = output.shutdown(Shutdown::Write);
                let _ = join.join();
            }
            if let Ok(mut active) = links.active.lock() {
                active.remove(&id);
            }
        });
    if let Err(e) = spawned {
        if let Ok(mut active) = pool.active.lock() {
            active.remove(&id);
        }
        return Err(e);
    }
    Ok(())
}
impl Drop for Route {
    fn drop(&mut self) {
        self.connections.stopping.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
        }
        if let Ok(mut active) = self.connections.active.lock() {
            for (_, (a, b)) in active.drain() {
                let _ = a.shutdown(Shutdown::Both);
                let _ = b.shutdown(Shutdown::Both);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Model {
    routes: Vec<Route>,
    adding: bool,
    focus: bool,
    target: String,
    local: String,
    notice: String,
}
impl Model {
    pub(super) fn empty(&self) -> bool {
        self.routes.is_empty() && !self.adding
    }
    pub(crate) fn open(&mut self) {
        self.adding = true;
        self.focus = true;
        self.notice.clear();
    }
    fn create(&mut self) -> io::Result<()> {
        if self.routes.len() >= 16 {
            return Err(io::Error::other("Close another port before adding one."));
        }
        let target = self
            .target
            .trim()
            .parse::<u16>()
            .map_err(|_| io::Error::other("Enter the port of a local service."))?;
        let local = if self.local.trim().is_empty() {
            0
        } else {
            self.local
                .trim()
                .parse::<u16>()
                .map_err(|_| io::Error::other("Enter a local port, or leave it empty."))?
        };
        if self
            .routes
            .iter()
            .any(|r| r.local == target || r.target == local)
        {
            return Err(io::Error::other(
                "A route cannot point to another forwarded port.",
            ));
        }
        let route = Route::start(local, target)?;
        if self.routes.iter().any(|r| r.target == route.local) {
            return Err(io::Error::other(
                "This port is the target of an existing forward.",
            ));
        }
        self.routes.push(route);
        self.adding = false;
        self.local.clear();
        self.target.clear();
        self.notice.clear();
        Ok(())
    }
    pub(crate) fn show(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        Frame::NONE.inner_margin(Margin::symmetric(20,14)).show(ui,|ui|{
            ui.set_width(ui.available_width());
            if self.empty() {
                ui.label("No forwarded ports. Forward a local service to a different port on this computer.");
                ui.add_space(7.);
                if wide_primary_button(ui,"Forward a Port",ui.available_width().min(300.)).clicked(){self.open();}
                return;
            }
            if self.adding{
                ui.horizontal_wrapped(|ui|{
                    ui.label("Service port");
                    let target=ui.add(TextEdit::singleline(&mut self.target).hint_text("3000").desired_width(80.).char_limit(5));
                    if std::mem::take(&mut self.focus){target.request_focus();}
                    ui.label("Local port");
                    let local=ui.add(TextEdit::singleline(&mut self.local).hint_text("Automatic").desired_width(96.).char_limit(5));
                    let submit=(target.lost_focus() || local.lost_focus()) && ui.input(|i|i.key_pressed(Key::Enter));
                    if (action_button(ui,"Forward",true).clicked()||submit) && let Err(e)=self.create(){self.notice=e.to_string();}
                    if action_button(ui,"Cancel",false).clicked() || ui.input(|i|i.key_pressed(Key::Escape)){
                        self.adding=false;self.notice.clear();
                    }
                });
                ui.weak("Only local connections to 127.0.0.1 are accepted. Routes close with the window.");
                if !self.notice.is_empty(){ui.colored_label(colors().red,&self.notice);}
            }
            let mut remove=None;
            ScrollArea::both().id_salt("routes").show(ui,|ui|{
                for (n,item) in self.routes.iter_mut().enumerate(){
                    ui.horizontal(|ui|{
                        ui.label(RichText::new(i::FORWARD_PORT).size(16.).color(colors().green));
                        ui.monospace(item.target.to_string());
                        ui.add(TextEdit::singleline(&mut item.label).hint_text("Label").desired_width(108.));
                        let url=format!("http://127.0.0.1:{}",item.local);
                        if ui.link(&url).clicked(){ui.ctx().open_url(OpenUrl::new_tab(url.clone()));}
                        if btn(ui,i::COPY,"Copy Local Address"){ui.ctx().copy_text(url);}
                        if btn(ui,i::CLOSE,"Stop Forwarding Port"){remove=Some(n);}
                        if let Ok(issue)=item.issue.try_lock() && !issue.is_empty(){ui.colored_label(colors().orange,issue.as_str());}
                        else if let Ok(active)=item.connections.active.try_lock(){ui.weak(format!("{} connections",active.len()));}
                    });
                    ui.separator();
                }
            });
            if let Some(n)=remove{self.routes.remove(n);}
            if !self.routes.is_empty(){ui.ctx().request_repaint_after(Duration::from_secs(2));}
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    fn loopback_stream_closes_with_workspace() {
        let service = TcpListener::bind((LOCAL, 0)).unwrap();
        let target = service.local_addr().unwrap().port();
        let route = Route::start(0, target).unwrap();
        let mut browser = TcpStream::connect((LOCAL, route.local)).unwrap();
        service.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut server = loop {
            if let Ok((conn, _)) = service.accept() {
                break conn;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(15));
        };
        server.set_nonblocking(false).unwrap();
        let timeout = Some(Duration::from_secs(3));
        browser.set_read_timeout(timeout).unwrap();
        server.set_read_timeout(timeout).unwrap();
        browser.write_all(b"hello").unwrap();
        let mut bytes = [0; 5];
        server.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"hello");
        server.write_all(b"world").unwrap();
        browser.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"world");
        drop(route);
        assert!(matches!(browser.read(&mut bytes), Ok(0) | Err(_)));
        assert!(Route::start(target, target).is_err());
    }
}
