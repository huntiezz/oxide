//! Normalize trusted extension location lists in the same worker-side format
//! as native language servers. Never read project files on the render thread.
use super::*;
use lsp::providers::{self, Wire};
use ropey::Rope;
use serde_json::{Value, json};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Snapshot = (PathBuf, Rope, u64);
const MAX_ITEMS: usize = 2048;
const MAX_INPUT: usize = 16 * 1024 * 1024;

pub(super) struct Pending {
    id: u64,
    host: u32,
    goto: bool,
    answer: Receiver<ProviderResult>,
}

struct Location {
    path: PathBuf,
    start: (u32, u32),
    end: (u32, u32),
}

impl Location {
    fn parse(item: &Value) -> Option<Self> {
        let path = Path::new(item["path"].as_str()?);
        if !path.is_absolute() || path.as_os_str().len() > 32768 {
            return None;
        }
        let number = |key: &str| u32::try_from(item[key].as_u64()?).ok();
        let start = (number("line")?, number("column")?);
        let end = (number("endLine")?, number("endColumn")?);
        (start <= end).then(|| Self {
            path: path.to_owned(),
            start,
            end,
        })
    }
    fn wire(&self) -> Option<Value> {
        let uri = lsp::file_uri(&self.path).ok()?;
        Some(json!({"uri":uri,"range":{
            "start":{"line":self.start.0,"character":self.start.1},
            "end":{"line":self.end.0,"character":self.end.1}
        }}))
    }
}

fn locations(items: &[Value]) -> Vec<Location> {
    let mut budget = 2 * 1024 * 1024usize;
    let mut valid = vec![];
    for item in items.iter().take(MAX_ITEMS).filter_map(Location::parse) {
        let Some(left) = budget.checked_sub(item.path.as_os_str().len() + 100) else {
            break;
        };
        budget = left;
        valid.push(item);
    }
    valid
}

fn decode(
    id: u64,
    origin: &Path,
    root: &Path,
    open: Vec<Snapshot>,
    items: &[Location],
) -> ProviderResult {
    let input = Value::Array(items.iter().filter_map(Location::wire).collect());
    let request = ProviderRequest {
        id,
        kind: Provider::References,
        line: 0,
        column: 0,
        end_line: 0,
        end_column: 0,
        trusted: true,
    };
    let names: std::collections::HashSet<_> = items
        .iter()
        .take(MAX_ITEMS)
        .filter_map(|item| providers::path_key(&item.path))
        .collect();
    let mut budget = MAX_INPUT;
    let mut files = vec![];
    for (path, rope, version) in open {
        if !providers::path_key(&path).is_some_and(|p| names.contains(&p)) {
            continue;
        }
        let Some(left) = budget.checked_sub(rope.len_bytes()) else {
            return ProviderResult::Locations(vec![]);
        };
        budget = left;
        files.push((path, rope.to_string(), version));
    }
    providers::decode(
        Wire::Lsp,
        &request,
        origin,
        root,
        files.iter().map(|(p, s, v)| (p, s.as_str(), Some(*v))),
        &input,
    )
}

impl App {
    pub(crate) fn extension_locations(&mut self, at: usize, event: &Value) {
        let Some(host) = self.extensions.completion_host() else {
            return;
        };
        if !self.trusted_file()
            || self.provider.extension_locations.is_some()
            || self.provider.modal()
            || self.doc().b.len() < at
        {
            return;
        }
        let Some(items) = event["items"].as_array() else {
            return;
        };
        if items.is_empty() {
            self.notice("No matching symbols found.");
            return;
        }
        // The bridge already has a transfer limit. Check again before copying
        // location payloads from potentially third-party extension messages.
        let items = locations(items);
        let root = self.language_root().to_owned();
        let open = self
            .docs
            .iter()
            .filter_map(|d| {
                let path = d.path.as_ref()?;
                if !path.starts_with(&root) {
                    return None;
                }
                Some((path.clone(), d.b.rope.clone(), d.b.revision))
            })
            .collect();
        self.doc_mut().b.set_cursor(at, false);
        self.provider_origin(Action::References);
        let id = self.provider.serial;
        let origin = self.doc().path.clone().unwrap();
        let (sender, answer) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("extension locations".into())
            .spawn(move || {
                let result = decode(id, &origin, &root, open, &items);
                let _ = sender.send(result);
            });
        if worker.is_err() {
            self.notice("Could not read the extension's locations.");
            return;
        }
        self.provider.started = Some(Instant::now());
        self.provider.extension_locations = Some(Pending {
            id,
            host,
            goto: event["mode"] == "goto",
            answer,
        });
    }

    pub(super) fn poll_extension_locations(&mut self, ctx: &Context) {
        let Some(pending) = self.provider.extension_locations.take() else {
            return;
        };
        let result = match pending.answer.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => ProviderResult::Locations(vec![]),
            Err(TryRecvError::Empty) => {
                self.provider.extension_locations = Some(pending);
                ctx.request_repaint_after(Duration::from_millis(12));
                return;
            }
        };
        if pending.id != self.provider.serial {
            return;
        }
        self.provider.started = None;
        let Some(origin) = self.provider.origin.as_ref() else {
            return;
        };
        if !self.trusted_file()
            || self.extensions.completion_host() != Some(pending.host)
            || !origin.valid(self)
        {
            return;
        }
        if pending.goto
            && let ProviderResult::Locations(items) = &result
            && items.len() == 1
        {
            self.go_to_target(&items[0]);
        } else {
            self.provider_response(origin.path.clone(), pending.id, result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_locations_use_utf16_unsaved_sources_and_keep_closed_reads_inside_the_root() {
        let folder = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = folder.path().join("active.ts");
        let other = folder.path().join("other.ts");
        let hidden = outside.path().join("external.ts");
        std::fs::write(&path, "disk is behind").unwrap();
        std::fs::write(&other, "const a = 1;\r\nlet b = a;").unwrap();
        std::fs::write(&hidden, "external").unwrap();
        let loc = |p: &Path, line: usize, column: usize| {
            json!({
                "path":p,"line":line,"column":column,"endLine":line,"endColumn":column+1
            })
        };
        let result = decode(
            7,
            &path,
            folder.path(),
            vec![(path.clone(), Rope::from_str("🙂 x"), 2)],
            &locations(&[
                loc(&path, 0, 3),
                loc(&path, 0, 1),
                loc(&other, 1, 8),
                loc(&hidden, 0, 1),
                loc(Path::new("../foo"), 0, 2),
            ]),
        );
        let ProviderResult::Locations(items) = result else {
            panic!()
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "🙂 x");
        assert_eq!(items[0].column, 2);
        assert_eq!(items[1].line, 1);
        assert_eq!(items[1].column, 8);
        assert_eq!(items[1].label, "let b = a;");
    }
}
