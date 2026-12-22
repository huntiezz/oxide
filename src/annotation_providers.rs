//! Protocol decoding for editor adornments. UTF-16 locations must be exact,
//! including both sides of supplementary characters and the final line end.
use super::*;

fn label(value: &str) -> Option<String> {
    let s = value.trim();
    (!s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
        .then(|| s.replace(['\r', '\n', '\t'], " "))
}
fn tooltip(value: &Value) -> String {
    let text = value
        .as_str()
        .or_else(|| value["value"].as_str())
        .unwrap_or_default();
    text[..text.floor_char_boundary(text.len().min(4096))]
        .trim()
        .to_owned()
}

fn edits(rope: &Rope, changes: &Value, extension: bool) -> Option<Vec<(Range<usize>, String)>> {
    let edits = changes.as_array()?;
    if edits.len() > 128 {
        return None;
    }
    let mut total = 0usize;
    let mut result = Vec::with_capacity(edits.len());
    for edit in edits {
        let (range, text) = if extension {
            let range =
                completion::offset(rope, &edit["start"])?..completion::offset(rope, &edit["end"])?;
            (range, edit["text"].as_str()?)
        } else {
            (
                completion::span(rope, &edit["range"], false)?,
                edit["newText"].as_str()?,
            )
        };
        total = total.checked_add(text.len())?;
        if total > 128 * 1024 || range.start > range.end || text.contains('\0') {
            return None;
        }
        result.push((range, completion::normalized(text)));
    }
    result.sort_by_key(|(r, _)| (r.start, r.end));
    if result
        .windows(2)
        .any(|p| p[0].0.end > p[1].0.start || p[0].0.start == p[1].0.start)
    {
        return None;
    }
    Some(result)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wire {
    Lsp,
    TypeScript,
    Extension,
}
fn hint(rope: &Rope, req: Request, v: &Value, wire: Wire) -> Option<Hint> {
    let ts = wire == Wire::TypeScript;
    let ext = wire == Wire::Extension;
    let at = if ext {
        completion::offset(rope, &v["offset"])?
    } else {
        completion::point(rope, &v["position"], ts)?
    };
    if !req.contains(rope.char_to_line(at)) {
        return None;
    }
    let parts = if ts { &v["displayParts"] } else { &v["label"] };
    let text = if let Some(parts) = parts.as_array().filter(|a| !a.is_empty() && a.len() <= 256) {
        let mut text = String::new();
        for part in parts {
            text.push_str(part[if ts { "text" } else { "value" }].as_str()?);
            if text.len() > 4096 {
                return None;
            }
        }
        label(&text)?
    } else {
        label(v[if ts { "text" } else { "label" }].as_str()?)?
    };
    let kind = if ts {
        match v["kind"].as_str() {
            Some("Type") => 1,
            Some("Parameter") => 2,
            _ => 0,
        }
    } else {
        v["kind"].as_u64().filter(|v| *v <= 2).unwrap_or_default() as usize
    };
    let mut help = tooltip(&v["tooltip"]);
    if help.is_empty()
        && let Some(part) = parts
            .as_array()
            .and_then(|a| a.iter().find(|p| p.get("tooltip").is_some()))
    {
        help = tooltip(&part["tooltip"]);
    }
    let edits = edits(rope, &v[if ext { "edits" } else { "textEdits" }], ext).unwrap_or_default();
    Some(Hint {
        row: rope.char_to_line(at),
        at,
        text,
        kind,
        left: v[if ts {
            "whitespaceBefore"
        } else {
            "paddingLeft"
        }] == true,
        right: v[if ts {
            "whitespaceAfter"
        } else {
            "paddingRight"
        }] == true,
        tooltip: help,
        edits,
    })
}

fn hints(rope: &Rope, request: Request, items: &Value, wire: Wire) -> Data {
    let mut output: Vec<_> = items
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_HINTS)
        .filter_map(|v| hint(rope, request, v, wire))
        .collect();
    output.sort_by_key(|h| h.at);
    output.dedup_by(|a, b| a.at == b.at && a.text == b.text);
    Data::Hints(output)
}
pub(crate) fn ts_hints(text: &str, request: Request, body: &Value) -> Data {
    hints(&Rope::from_str(text), request, body, Wire::TypeScript)
}
pub(crate) fn lsp_hints(text: &str, request: Request, body: &Value) -> Data {
    hints(&Rope::from_str(text), request, body, Wire::Lsp)
}
fn finish_lenses(mut output: Vec<Lens>) -> Data {
    output.sort_by_key(|l| (l.row, l.at));
    output.dedup_by(|a, b| a.at == b.at && a.title == b.title);
    output.truncate(MAX_LENSES);
    Data::Lenses(output)
}
pub(super) fn extension(rope: &Rope, req: Request, items: &Value) -> Data {
    if matches!(req.kind, Kind::Hints(_)) {
        return hints(rope, req, items, Wire::Extension);
    }
    let output = items
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_LENSES)
        .filter_map(|v| {
            let at = completion::offset(rope, &v["offset"])?;
            let row = rope.char_to_line(at);
            if !req.contains(row) {
                return None;
            }
            let command = req
                .host
                .zip(v["key"].as_u64())
                .map(|(host, key)| Command::Extension(host, key));
            Some(Lens {
                at,
                row,
                title: label(v["title"].as_str()?)?,
                tooltip: tooltip(&v["tooltip"]),
                command,
            })
        })
        .collect();
    finish_lenses(output)
}

fn server_lens(at: usize, row: usize, cmd: &Value) -> Option<Lens> {
    let title = label(cmd["title"].as_str()?)?;
    let command = cmd["command"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() < 512)
        .and_then(|id| {
            let mut params = json!({"command":id});
            if let Some(args) = cmd.get("arguments") {
                params["arguments"] = args.clone();
            }
            (params.to_string().len() <= 65536).then_some(Command::Server(params))
        });
    Some(Lens {
        at,
        row,
        title,
        tooltip: tooltip(&cmd["tooltip"]),
        command,
    })
}

#[derive(Debug)]
struct Task {
    at: usize,
    row: usize,
    method: &'static str,
    params: Value,
}
#[derive(Debug)]
pub struct Batch {
    pub request: Request,
    output: Vec<Lens>,
    tasks: Vec<Task>,
}
const MAX_RESOLVE: usize = 64;
impl Batch {
    pub fn protocol(request: Request, text: &str, body: &Value, resolve: bool) -> Self {
        let rope = Rope::from_str(text);
        let mut batch = Self {
            request,
            output: vec![],
            tasks: vec![],
        };
        let mut bytes = 0;
        for v in body.as_array().into_iter().flatten().take(16384) {
            let Some(range) = completion::span(&rope, &v["range"], false) else {
                continue;
            };
            let row = rope.char_to_line(range.start);
            if !request.contains(row) || rope.char_to_line(range.end) != row {
                continue;
            }
            if let Some(lens) = server_lens(range.start, row, &v["command"]) {
                batch.output.push(lens);
                if batch.output.len() == MAX_LENSES {
                    break;
                }
            } else if resolve && batch.tasks.len() < MAX_RESOLVE {
                let len = v.to_string().len();
                if len > 65536 || bytes + len > 1024 * 1024 {
                    continue;
                }
                bytes += len;
                batch.tasks.push(Task {
                    at: range.start,
                    row,
                    method: "codeLens/resolve",
                    params: v.clone(),
                });
            }
        }
        batch.tasks.reverse();
        batch
    }
    pub fn typescript(request: Request, path: &Path, text: &str, tree: &Value) -> Self {
        let mut batch = Self {
            request,
            output: vec![],
            tasks: vec![],
        };
        let Kind::Lenses(options) = request.kind else {
            return batch;
        };
        let rope = Rope::from_str(text);
        let mut todo = vec![(tree, "")];
        let mut inspected = 0;
        while let Some((v, parent)) = todo.pop() {
            inspected += 1;
            if inspected > 16384 {
                break;
            }
            let kind = v["kind"].as_str().unwrap_or_default();
            if let Some(items) = v["childItems"].as_array() {
                todo.extend(
                    items
                        .iter()
                        .take(16384usize.saturating_sub(todo.len()))
                        .map(|item| (item, kind)),
                );
            }
            let name = &v["nameSpan"];
            let Some(range) = completion::span(&rope, name, true) else {
                continue;
            };
            let row = rope.char_to_line(range.start);
            if !request.contains(row) {
                continue;
            }
            let modifiers = v["kindModifiers"].as_str().unwrap_or_default();
            let has = |m| modifiers.split([',', ' ']).any(|s| s == m);
            let references = parent == "enum"
                || match kind {
                    "function" => options.all_functions || has("export"),
                    "const" | "let" | "var" => has("export"),
                    "class" | "interface" | "type" | "enum" => true,
                    "method" | "getter" | "setter" | "constructor" | "property" => {
                        matches!(parent, "class" | "interface")
                    }
                    _ => false,
                };
            let implementations = kind == "interface"
                || has("abstract")
                    && matches!(kind, "class" | "method" | "property" | "getter" | "setter");
            for (enabled, method) in [
                (options.references && references, "references"),
                (options.implementations && implementations, "implementation"),
            ] {
                if !enabled {
                    continue;
                }
                let params = json!({"file":path,"line":row+1,"offset":name["start"]["offset"]});
                batch.tasks.push(Task {
                    at: range.start,
                    row,
                    method,
                    params,
                });
            }
        }
        batch.tasks.sort_by_key(|t| (t.row, t.at));
        batch.tasks.truncate(MAX_RESOLVE);
        batch.tasks.reverse();
        batch
    }
    pub fn next_task(&mut self) -> Option<(&'static str, Value)> {
        let task = self.tasks.last_mut()?;
        Some((task.method, task.params.take()))
    }
    pub fn resolve(&mut self, body: &Value) {
        let Some(Task {
            at, row, method, ..
        }) = self.tasks.pop()
        else {
            return;
        };
        if method == "codeLens/resolve" {
            if let Some(lens) = server_lens(at, row, &body["command"]) {
                self.output.push(lens)
            }
            return;
        }
        let (count, word, command) = if method == "references" {
            let Some(items) = body["refs"].as_array() else {
                return;
            };
            (
                items.iter().filter(|v| v["isDefinition"] != true).count(),
                "reference",
                Command::References,
            )
        } else {
            let Some(items) = body.as_array() else { return };
            (items.len(), "implementation", Command::Implementations)
        };
        self.output.push(Lens {
            at,
            row,
            title: format!("{count} {word}{}", if count == 1 { "" } else { "s" }),
            tooltip: String::new(),
            command: (count > 0).then_some(command),
        });
    }
    pub fn finish(self) -> Data {
        finish_lenses(self.output)
    }
}
