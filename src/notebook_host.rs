//! Translate Jupyter outputs to the negotiated notebook extension API. Keep
//! rich MIME bundles as data. The renderer never executes scripts or HTML.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const MAX_SNAPSHOT: usize = 3 * 1024 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const STDOUT: &str = "application/vnd.code.notebook.stdout";
const STDERR: &str = "application/vnd.code.notebook.stderr";
const ERROR: &str = "application/vnd.code.notebook.error";

fn metadata(value: &Value) -> Value {
    if value.is_object() && value.to_string().len() <= 65536 {
        value.clone()
    } else {
        json!({})
    }
}
fn item(mime: &str, bytes: &[u8], left: &mut usize) -> Option<Value> {
    if bytes.len() > *left || mime.len() > 255 || !mime.contains('/') {
        return None;
    }
    *left -= bytes.len();
    Some(json!({"mime":mime,"data":STANDARD.encode(bytes)}))
}
fn binary(mime: &str) -> bool {
    (mime.starts_with("image/") && mime != "image/svg+xml")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || matches!(mime, "application/pdf" | "application/octet-stream")
}
fn to_items(output: &Value, left: &mut usize) -> Vec<Value> {
    let mut list = Vec::new();
    match output["output_type"].as_str() {
        Some("stream") => {
            let mime = if output["name"] == "stderr" {
                STDERR
            } else {
                STDOUT
            };
            if let Some(text) = model::lines(&output["text"])
                && let Some(part) = item(mime, text.as_bytes(), left)
            {
                list.push(part);
            }
        }
        Some("error") => {
            let stack = output["traceback"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            let body = json!({"name":output["ename"],"message":output["evalue"],"stack":stack})
                .to_string();
            if let Some(part) = item(ERROR, body.as_bytes(), left) {
                list.push(part);
            }
        }
        Some("display_data" | "execute_result") => {
            if let Some(data) = output["data"].as_object() {
                for (mime, v) in data.iter().take(256) {
                    let bytes = if binary(mime) {
                        let Some(text) = model::lines(v) else {
                            continue;
                        };
                        if text.len() > 2 * MAX_OUTPUT {
                            continue;
                        }
                        let Ok(bytes) = STANDARD.decode(text.trim()) else {
                            continue;
                        };
                        bytes
                    } else if mime.ends_with("json") {
                        v.to_string().into_bytes()
                    } else {
                        model::lines(v)
                            .unwrap_or_else(|| v.to_string())
                            .into_bytes()
                    };
                    if let Some(part) = item(mime, &bytes, left) {
                        list.push(part);
                    }
                }
            }
        }
        _ => {}
    }
    list
}
pub(super) fn output_list(cell: &model::Cell) -> Vec<Value> {
    let mut left = MAX_OUTPUT;
    let mut values = Vec::new();
    let mut total = 0;
    for output in cell.data["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .take(512)
    {
        let items = to_items(output, &mut left);
        if items.is_empty() {
            continue;
        }
        let value = json!({"items":items,"metadata":metadata(&output["metadata"])});
        total += value.to_string().len();
        if total > MAX_SNAPSHOT {
            break;
        }
        values.push(value);
        if left == 0 {
            break;
        }
    }
    values
}
pub(super) fn from_outputs(value: &Value) -> Result<Vec<Value>, &'static str> {
    let mut left = MAX_OUTPUT;
    let mut out = Vec::new();
    let parts = value
        .as_array()
        .filter(|v| v.len() <= 512)
        .ok_or("Malformed notebook outputs.")?;
    for bundle in parts {
        let mut data = serde_json::Map::new();
        let items = bundle["items"]
            .as_array()
            .filter(|v| v.len() <= 256)
            .ok_or("Malformed notebook MIME items.")?;
        for entry in items {
            let mime = entry["mime"]
                .as_str()
                .filter(|s| s.len() <= 255 && s.contains('/') && !s.chars().any(char::is_control))
                .ok_or("Invalid notebook output MIME type.")?;
            let encoded = entry["data"]
                .as_str()
                .filter(|s| s.len() <= 2 * MAX_OUTPUT)
                .ok_or("Invalid notebook bytes.")?;
            let bytes = STANDARD
                .decode(encoded)
                .map_err(|_| "Invalid notebook output encoding.")?;
            left = left
                .checked_sub(bytes.len())
                .ok_or("Notebook output is larger than 1 MiB.")?;
            match mime {
                STDOUT | STDERR => {
                    out.push(json!({"output_type":"stream","name":if mime==STDERR{"stderr"}else{"stdout"},
                         "text":String::from_utf8_lossy(&bytes)}));
                }
                ERROR => {
                    let err = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
                    let stack = err["stack"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .collect::<Vec<_>>();
                    out.push(json!({"output_type":"error","ename":err["name"].as_str().unwrap_or("Error"),
                        "evalue":err["message"].as_str().unwrap_or("Notebook execution failed."),"traceback":stack}));
                }
                _ => {
                    let v = if binary(mime) {
                        Value::String(encoded.to_owned())
                    } else if mime.ends_with("json") {
                        serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                            Value::String(String::from_utf8_lossy(&bytes).into_owned())
                        })
                    } else {
                        Value::String(String::from_utf8_lossy(&bytes).into_owned())
                    };
                    data.insert(mime.to_owned(), v);
                }
            }
            if out.len() > 512 {
                return Err("Too many notebook outputs.");
            }
        }
        if !data.is_empty() {
            out.push(json!({"output_type":"display_data","data":data,"metadata":metadata(&bundle["metadata"])}));
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct Controller {
    pub key: u64,
    pub label: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub languages: Vec<String>,
}
#[derive(Default)]
pub(super) struct Host {
    pub pid: Option<u32>,
    pub sent: Option<u64>,
    pub controllers: Vec<Controller>,
    pub blocked: Option<u64>,
    active: bool,
    selected: usize,
    dirty: bool,
    pub saved_pending: bool,
}
impl Host {
    pub fn close(&mut self, path: &Path, ext: &crate::extensions::Manager) {
        if let Some(version) = self.sent
            && self.pid == ext.completion_host()
        {
            ext.send(
                json!({"op":"notebookControl","action":"close","path":path,"version":version}),
            );
        }
        *self = Self::default();
    }
    pub fn accepts(&self, pid: Option<u32>, value: &Value) -> bool {
        pid.is_some()
            && self.pid == pid
            && self.sent.is_some()
            && self.sent == value["version"].as_u64()
    }
    pub fn receive(&mut self, v: &Value) {
        self.controllers = v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .take(128)
            .filter_map(|e| serde_json::from_value::<Controller>(e.clone()).ok())
            .filter(|c| {
                c.key > 0
                    && c.label.len() < 1024
                    && c.owner.len() < 1024
                    && c.languages.len() <= 128
            })
            .collect();
    }
}
fn snapshot(path: &Path, book: &Book, active: bool, dirty: bool) -> Option<Value> {
    let model = &book.data;
    if model.cells.len() > 512 {
        return None;
    }
    let mut cells = Vec::new();
    let mut size = 0;
    for cell in &model.cells {
        let language = cell.language(&model.language);
        if language.is_empty() || language.len() > 128 {
            return None;
        }
        let mut data = json!({"id":cell.id,"kind":if cell.kind==Kind::Markdown{1}else{2},"language":language,
            "text":cell.text,"metadata":metadata(&cell.data["metadata"])});
        if let Some(n) = cell.data["execution_count"].as_u64() {
            data["executionOrder"] = json!(n);
        }
        let outputs = output_list(cell);
        if !outputs.is_empty() {
            data["outputs"] = Value::Array(outputs);
        }
        size += data.to_string().len();
        if size > MAX_SNAPSHOT {
            return None;
        }
        cells.push(data);
    }
    let envelope = json!({"op":"notebookControl","action":"sync","notebookType":"jupyter-notebook","path":path,
        "version":model.revision,"dirty":dirty,"active":active,"selected":book.selected,"cells":cells,"metadata":metadata(&model.metadata)});
    (envelope.to_string().len() <= MAX_SNAPSHOT).then_some(envelope)
}
pub(super) fn sync(
    path: &Path,
    book: &mut Book,
    active: bool,
    dirty: bool,
    ext: &crate::extensions::Manager,
) {
    let pid = ext.completion_host().filter(|_| ext.ready);
    if book.host.pid != pid {
        book.host = Host {
            pid,
            ..Default::default()
        };
        if matches!(book.target, Some(Target::Controller(..))) {
            book.stop(path, ext);
            book.target = None;
        }
    }
    if pid.is_none() {
        return;
    }
    let version = book.data.revision;
    if book.flight.is_none() && book.host.sent!=Some(version) && book.host.blocked!=Some(version) {
        let Some(msg)=snapshot(path,book,active,dirty)else{
            book.host.close(path,ext);
            book.host.pid=pid;
            book.host.blocked=Some(version);
            return;
        };
        if ext.send(msg){
            book.host.sent=Some(version);
            book.host.blocked=None;
            book.host.active=active;
            book.host.selected=book.selected;
            book.host.dirty=dirty;
        }
    }else if let Some(sent)=book.host.sent && (book.host.active!=active||book.host.selected!=book.selected)
        && ext.send(json!({"op":"notebookControl","action":"focus","path":path,"version":sent,"active":active,"selected":book.selected})){
        book.host.active=active;
        book.host.selected=book.selected;
    }
    if let Some(sent) = book.host.sent
        && sent == version
        && (book.host.dirty || book.host.saved_pending)
        && !dirty
        && book.flight.is_none()
        && ext.send(json!({"op":"notebookControl","action":"save","path":path,"version":sent}))
    {
        book.host.dirty = false;
        book.host.saved_pending = false;
    }
}
