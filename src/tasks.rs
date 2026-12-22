//! Manual VS Code tasks. Based on microsoft/vscode
//! src/vs/workbench/contrib/tasks/{common/taskConfiguration,browser/terminalTaskSystem}.ts.
//! Copyright (c) Microsoft Corporation. Licensed under MIT, see LICENSE.txt.
//!
//! Parsing never runs commands. The picker should show the resulting command
//! for review and send it to the terminal only upon explicit selection.
use serde_json::Value;
use std::path::{MAIN_SEPARATOR_STR, Path, PathBuf};

const MAX_COMMAND: usize = 24 * 1024;
const PLATFORM: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "osx"
} else {
    "linux"
};

#[derive(Debug)]
pub struct Task {
    pub label: String,
    /// Picker text starts with the actual command, even when a workspace
    /// provides its own description.
    pub detail: String,
    pub command: String,
    pub cwd: PathBuf,
}

pub fn load(root: &Path, file: Option<&Path>) -> Result<Vec<Task>, String> {
    let path = root.join(".vscode/tasks.json");
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(vec![]);
    }
    let cfg = Value::Object(crate::import::read(&path)?);
    let list = cfg[PLATFORM]
        .get("tasks")
        .or_else(|| cfg.get("tasks"))
        .and_then(Value::as_array)
        .ok_or("Expected a tasks array in .vscode/tasks.json")?;
    let vars = Variables { root, file };
    let mut tasks = vec![];
    let mut remaining = 4usize * 1024 * 1024;
    for item in list {
        if let Some(task) = parse(&cfg, item, &vars) {
            // Even a small configuration can reuse large global args many times.
            remaining = remaining
                .checked_sub(task.command.len() + task.cwd.as_os_str().len() + task.detail.len())
                .ok_or("Expanded tasks exceed 4 MiB")?;
            tasks.push(task);
        }
    }
    Ok(tasks)
}

struct Variables<'a> {
    root: &'a Path,
    file: Option<&'a Path>,
}

impl Variables<'_> {
    fn value(&self, name: &str) -> Option<String> {
        let root = self.root;
        let file = self.file;
        Some(
            match name {
                "workspaceFolder" | "workspaceRoot" | "cwd" => root.to_str()?,
                "workspaceFolderBasename" => root.file_name()?.to_str()?,
                "fileWorkspaceFolder" if file?.starts_with(root) => root.to_str()?,
                "file" => file?.to_str()?,
                "fileDirname" => file?.parent()?.to_str()?,
                "fileDirnameBasename" => file?.parent()?.file_name()?.to_str()?,
                "fileBasename" => file?.file_name()?.to_str()?,
                "fileBasenameNoExtension" => file?.file_stem()?.to_str()?,
                "fileExtname" => {
                    return match file?.extension() {
                        Some(ext) => Some(format!(".{}", ext.to_str()?)),
                        None => Some(String::new()),
                    };
                }
                "relativeFile" => file?.strip_prefix(root).ok()?.to_str()?,
                "relativeFileDirname" => {
                    let dir = file?.parent()?.strip_prefix(root).ok()?.to_str()?;
                    if dir.is_empty() { "." } else { dir }
                }
                "/" | "pathSeparator" => MAIN_SEPARATOR_STR,
                // No extension code, interactive variables or environment secrets.
                _ => return None,
            }
            .to_owned(),
        )
    }

    fn expand(&self, mut text: &str) -> Option<String> {
        if text.len() > MAX_COMMAND {
            return None;
        }
        let mut out = String::new();
        while let Some((before, rest)) = text.split_once("${") {
            let (name, after) = rest.split_once('}')?;
            out.push_str(before);
            out.push_str(&self.value(name)?);
            if out.len() > MAX_COMMAND {
                return None;
            }
            text = after;
        }
        out.push_str(text);
        (out.len() <= MAX_COMMAND && !out.contains(char::is_control)).then_some(out)
    }
}

// Use single-quoted literals even for values without spaces. PowerShell
// interprets typographic quotes as delimiters too. Refuse ambiguous inputs.
fn quote(text: &str) -> Option<String> {
    if cfg!(windows) && text.contains(['\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}']) {
        return None;
    }
    let escaped = text.replace('\'', if cfg!(windows) { "''" } else { "'\\''" });
    Some(format!("'{escaped}'"))
}

fn literal(v: &Value) -> Option<&str> {
    if let Some(s) = v.as_str() {
        return Some(s);
    }
    if let Some(q) = v.get("quoting")
        && q != "strong"
    {
        return None;
    }
    v["value"].as_str()
}

fn executable(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return None;
    }
    let prefix = if cfg!(windows) { "& " } else { "" };
    Some(format!("{prefix}{}", quote(name)?))
}

// A plain shell line belongs to the task author. For a templated line,
// substitute only in simple arguments, never into shell syntax. Reject
// compound expressions instead of inserting a file path into executable code.
fn shell(raw: &str, vars: &Variables<'_>, has_args: bool) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_COMMAND || raw.contains(char::is_control) {
        return None;
    }
    // VS Code accepts unquoted paths containing spaces as the command field.
    if cfg!(windows)
        && (Path::new(raw).is_absolute()
            || raw.starts_with("${workspaceFolder}")
            || raw.starts_with("${fileDirname}"))
        && let Some(ext) = Path::new(raw).extension().and_then(|e| e.to_str())
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "exe" | "cmd" | "bat" | "ps1"
        )
    {
        return executable(&vars.expand(raw)?);
    }
    if !has_args && !raw.contains("${") {
        return Some(raw.to_string());
    }
    let mut out = String::new();
    let mut rest = raw;
    while !rest.is_empty() {
        let (token, tail) = if let Some(q @ ('"' | '\'')) = rest.chars().next() {
            let (tok, tail) = rest[1..].split_once(q)?;
            if !tail.is_empty() && !tail.starts_with(' ') {
                return None;
            }
            (tok, tail)
        } else {
            rest.split_once(' ').unwrap_or((rest, ""))
        };
        if token.contains(['"', '\'', '(', ')', ';', '|', '>', '<', '&', '`']) {
            return None;
        }
        let expanded = vars.expand(token)?;
        if out.is_empty() {
            out = executable(&expanded)?;
        } else {
            out.push(' ');
            out.push_str(&quote(&expanded)?);
        }
        if out.len() > MAX_COMMAND {
            return None;
        }
        rest = tail.trim_start();
    }
    Some(out)
}

fn parse(cfg: &Value, item: &Value, vars: &Variables<'_>) -> Option<Task> {
    let layers = [&item[PLATFORM], item, &cfg[PLATFORM], cfg];
    let field = |key: &str| layers.iter().find_map(|obj| obj.get(key));
    let option = |key: &str| layers.iter().find_map(|obj| obj["options"].get(key));
    if field("hide") == Some(&Value::Bool(true))
        || field("dependsOn").is_some()
        || option("shell").is_some()
        || option("env").is_some()
    {
        return None;
    }
    let label = item["label"].as_str()?.trim();
    if label.is_empty() || label.contains(char::is_control) {
        return None;
    }
    let cwd = match option("cwd") {
        Some(val) => vars.root.join(vars.expand(val.as_str()?)?),
        None => vars.root.to_owned(),
    };
    let value = field("command")?;
    let raw = literal(value)?;
    let args = match field("args") {
        Some(args) => args.as_array()?.as_slice(),
        None => &[],
    };
    let mut command = match field("type")?.as_str()? {
        "process" => executable(&vars.expand(raw)?)?,
        "shell" if value.is_object() => executable(&vars.expand(raw)?)?,
        "shell" => shell(raw, vars, !args.is_empty())?,
        _ => return None,
    };
    for arg in args {
        command.push(' ');
        command.push_str(&quote(&vars.expand(literal(arg)?)?)?);
        if command.len() > MAX_COMMAND {
            return None;
        }
    }
    if command.len() > MAX_COMMAND {
        return None;
    }
    let detail = match item["detail"].as_str().map(str::trim) {
        Some(s) if !s.is_empty() && s != command => format!("{command}  ·  {s}"),
        _ => command.clone(),
    };
    Some(Task {
        label: label.to_owned(),
        detail,
        command,
        cwd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn reads_jsonc_and_honors_overrides_without_running_anything() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(load(root, None).unwrap().is_empty());
        fs::create_dir(root.join(".vscode")).unwrap();
        let config = r#"{
            // Shared configuration
            "version":"2.0.0",
            "options":{"cwd":"src"},
            "tasks":[
                {"label":"Build","type":"shell","command":"make", "detail":"Build app",
                 "windows":{"command":"cmd /c \"pnpm install\"","options":{"cwd":"${workspaceFolder}/win"}},},
                {"label":"Run","type":"process","command":"${file}", "runOptions":{"runOn":"folderOpen"}},
            ],
        }"#;
        fs::write(root.join(".vscode/tasks.json"), format!("\u{feff}{config}")).unwrap();
        let items = load(root, None).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "Build");
        assert!(items[0].detail.starts_with(&items[0].command));
        assert!(items[0].detail.ends_with("Build app"));
        if cfg!(windows) {
            assert_eq!(items[0].command, r#"cmd /c "pnpm install""#);
            assert_eq!(items[0].cwd, root.join("win"));
        } else {
            assert_eq!(items[0].command, "make");
            assert_eq!(items[0].cwd, root.join("src"));
        }
    }

    #[test]
    fn literal_paths_and_file_variables() {
        let root = Path::new("workspace");
        let file = root.join("src").join("O'Brien $(x); ${input:x}.rs");
        let vars = Variables {
            root,
            file: Some(&file),
        };
        let task = json!({
            "label":"test","type":"process","command":"my compiler",
            "args":["${fileBasename}","--ext=${fileExtname}", {"value":"${relativeFileDirname}","quoting":"strong"}],
        });
        let result = parse(&Value::Null, &task, &vars).unwrap();
        if cfg!(windows) {
            assert_eq!(
                result.command,
                "& 'my compiler' 'O''Brien $(x); ${input:x}.rs' '--ext=.rs' 'src'"
            );
        } else {
            assert_eq!(
                result.command,
                "'my compiler' 'O'\\''Brien $(x); ${input:x}.rs' '--ext=.rs' 'src'"
            );
        }
        let line = shell(r#"echo "${fileBasename}""#, &vars, false).unwrap();
        assert!(line.ends_with(&quote(file.file_name().unwrap().to_str().unwrap()).unwrap()));
    }

    #[test]
    fn skips_unsupported_or_malformed_tasks() {
        let vars = Variables {
            root: Path::new("root"),
            file: None,
        };
        for attrs in [
            json!({"command":"${input:name}"}),
            json!({"command":"${command:extension.run}"}),
            json!({"command":"${file}"}),
            json!({"command":"echo '","args":["x"]}),
            json!({"args":["hello\nworld"]}),
            json!({"args":42}),
            json!({"options":{"shell":{"executable":"other"}}}),
            json!({"dependsOn":"other"}),
            json!({"hide":true}),
            json!({"type":"npm"}),
        ] {
            let mut item = json!({"type":"shell","command":"echo","label":"Task"});
            item.as_object_mut()
                .unwrap()
                .extend(attrs.as_object().unwrap().clone());
            assert!(parse(&Value::Null, &item, &vars).is_none(), "{item}");
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn shell_paths_and_arguments_use_powershell_literals() {
    let vars = Variables {
        root: Path::new(r"C:\Some Folder"),
        file: None,
    };
    assert_eq!(
        shell(r"C:\Program Files\tool.exe", &vars, false).unwrap(),
        r"& 'C:\Program Files\tool.exe'"
    );
    assert_eq!(
        shell(r"${workspaceFolder}\one tool.ps1", &vars, true).unwrap(),
        r"& 'C:\Some Folder\one tool.ps1'"
    );
    assert_eq!(
        shell(
            r"cargo build --manifest-path=${workspaceFolder}\Cargo.toml",
            &vars,
            false
        )
        .unwrap(),
        r"& 'cargo' 'build' '--manifest-path=C:\Some Folder\Cargo.toml'"
    );
    assert!(quote("ambiguous\u{2019}quote").is_none());
}
