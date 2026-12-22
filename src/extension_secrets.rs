//! SecretStorage requests are distinct from the consent prompt, which carries
//! only an enabled extension id. The profile and vault backend are native.
use super::*;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
#[path = "extension_secret_tests.rs"]
mod tests;
#[path = "extension_vault.rs"]
mod vault;

enum Operation {
    Get(Zeroizing<String>),
    Keys,
    Store(Zeroizing<String>, Zeroizing<String>),
    Delete(Zeroizing<String>),
}
impl Operation {
    fn parse(v: &Value) -> Option<Self> {
        let text = |field: &str, limit| {
            v[field]
                .as_str()
                .filter(|s| s.len() <= limit)
                .map(|s| Zeroizing::new(s.to_owned()))
        };
        Some(match v["action"].as_str()? {
            "keys" if v["name"].is_null() && v["data"].is_null() => Self::Keys,
            "get" if v["data"].is_null() => Self::Get(text("name", 512)?),
            "store" => Self::Store(text("name", 512)?, text("data", 65536)?),
            "delete" if v["data"].is_null() => Self::Delete(text("name", 512)?),
            _ => return None,
        })
    }
}
struct Job {
    key: u64,
    scope: vault::Scope,
    operation: Operation,
    at: Instant,
}
struct Running {
    key: u64,
    active: Arc<AtomicBool>,
    output: Receiver<Value>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}
#[derive(Default)]
pub(super) struct Broker {
    eligible: HashMap<String, vault::Scope>,
    granted: HashSet<String>,
    store: Option<Arc<dyn vault::KeyStore>>,
    pending: VecDeque<Job>,
    running: Option<Running>,
}
impl Broker {
    pub(super) fn session(base: &Path, entries: &[Value]) -> Self {
        #[cfg(not(test))]
        let store = Arc::new(vault::OperatingSystem);
        #[cfg(test)]
        let store = Arc::new(tests::Memory::default());
        let mut eligible = HashMap::new();
        for item in entries {
            if item["manifestOnly"] == true {
                continue;
            }
            let Some(id) = item["id"]
                .as_str()
                .filter(|id| crate::marketplace::valid_id(id))
            else {
                continue;
            };
            let Some(origin) = item["dir"]
                .as_str()
                .map(Path::new)
                .filter(|dir| dir.is_absolute())
            else {
                continue;
            };
            let signed = item["signed"] == true;
            let namespace = if signed {
                origin.parent().unwrap_or(origin)
            } else {
                origin
            };
            let id = id.to_ascii_lowercase();
            let scope = vault::Scope::new(base, &id, namespace, signed);
            eligible.insert(id, scope);
        }
        Self {
            eligible,
            store: Some(store),
            ..Default::default()
        }
    }
    pub(super) fn eligible(&self, v: &Value) -> bool {
        v["extension"]
            .as_str()
            .is_some_and(|s| self.eligible.contains_key(s))
    }
    pub(super) fn allow(&mut self, v: &Value) -> bool {
        if !self.eligible(v) {
            return false;
        }
        self.granted.insert(string(&v["extension"]));
        true
    }
    pub(super) fn request(&mut self, v: &Value) -> Option<()> {
        let key = v["key"].as_u64().filter(|key| *key > 0)?;
        let owner = v["extension"].as_str()?;
        if !self.granted.contains(owner)
            || self.pending.len() >= 16
            || self.pending.iter().any(|j| j.key == key)
            || self.running.as_ref().is_some_and(|r| r.key == key)
        {
            return None;
        }
        let scope = self.eligible.get(owner)?.clone();
        let operation = Operation::parse(v)?;
        self.pending.push_back(Job {
            key,
            scope,
            operation,
            at: Instant::now(),
        });
        Some(())
    }
    pub(super) fn revoke(&mut self) -> (bool, Vec<u64>) {
        let any = !self.granted.is_empty();
        self.granted.clear();
        let keys = self
            .running
            .take()
            .map(|r| r.key)
            .into_iter()
            .chain(self.pending.drain(..).map(|j| j.key))
            .collect();
        (any, keys)
    }
    pub(super) fn poll(&mut self, ctx: &Context) -> Option<Value> {
        let mut reply = None;
        if let Some(task) = &self.running {
            let result = match task.output.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Value::Bool(false),
                Err(TryRecvError::Empty) => return None,
            };
            let mut message = json!({"op":"reply","key":task.key});
            message["value"] = result;
            reply = Some(message);
            self.running = None;
        }
        if let Some(job) = self.pending.pop_front() {
            let ctx = ctx.clone();
            let (send, output) = mpsc::sync_channel(1);
            let key = job.key;
            let active = Arc::new(AtomicBool::new(true));
            let live = Arc::clone(&active);
            let store = self.store.clone();
            thread::spawn(move || {
                let result = store
                    .filter(|_| job.at.elapsed() < Duration::from_secs(90))
                    .and_then(|store| {
                        job.scope
                            .execute(store.as_ref(), &job.operation, &live)
                            .ok()
                    })
                    .unwrap_or(Value::Bool(false));
                if live.load(Ordering::Acquire) {
                    let _ = send.send(result);
                    ctx.request_repaint();
                }
            });
            self.running = Some(Running {
                key,
                active,
                output,
            });
        }
        reply
    }
}
