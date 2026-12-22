//! Resolve declarative debugger configurations without invoking workspace
//! commands, shells or extension activation. Only a reviewed launch may run.
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAX_CONFIG: usize = 1024 * 1024;
const PLATFORM: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "osx"
} else {
    "linux"
};
pub(super) type Contribution = (PathBuf, Value);

#[derive(Clone, Debug)]
pub(super) struct Config {
    pub name: String,
    pub kind: String,
    request: String,
    root: PathBuf,
    file: Option<PathBuf>,
    values: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Launch {
    pub name: String,
    pub kind: String,
    pub request: String,
    pub root: PathBuf,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub arguments: Value,
    pub origin: String,
    pub console_changed: bool,
    pub js_debug: bool,
}

fn platform_values(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        let override_fields = fields.remove(PLATFORM);
        for key in ["windows", "linux", "osx"] {
            fields.remove(key);
        }
        if let Some(Value::Object(m)) = override_fields {
            fields.extend(m);
        }
    }
    value
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.trim().is_empty())
}

fn key(value: &Value, name: &str) -> Result<String, String> {
    text(value, name)
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing {name} in the launch configuration."))
}

fn list(value: &Value, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = value.get(key) else {
        return Ok(vec![]);
    };
    let Some(args) = value.as_array().filter(|a| a.len() <= 256) else {
        return Err(format!("Expected an array of strings for {key}."));
    };
    args.iter()
        .map(|arg| {
            arg.as_str()
                .filter(|s| !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid argument in {key}."))
        })
        .collect()
}

fn safe_config(root: &Path, path: &Path) -> Result<(), String> {
    if !path
        .canonicalize()
        .ok()
        .zip(root.canonicalize().ok())
        .is_some_and(|(file, root)| file.starts_with(root))
    {
        return Err("The debugger configuration must be inside the trusted folder.".into());
    }
    Ok(())
}

pub(super) fn path(root: &Path) -> PathBuf {
    root.join(".vscode/launch.json")
}

fn starter(root: &Path, file: Option<&Path>) -> Option<Value> {
    let extension = file
        .and_then(Path::extension)
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    Some(match extension.as_str() {
        "js" | "cjs" | "mjs" | "ts" | "cts" | "mts" => {
            json!({"name":"Node.js: Current File","type":"node","request":"launch","program":"${file}","cwd":"${workspaceFolder}"})
        }
        "c" | "cc" | "cpp" | "rs" | "h" | "hpp" | "go" | "zig" => {
            let suffix = std::env::consts::EXE_SUFFIX;
            let name = root.file_name().unwrap_or_default().to_string_lossy();
            let target = if extension == "rs" {
                format!("${{workspaceFolder}}/target/debug/{name}{suffix}")
            } else {
                format!("${{fileDirname}}/${{fileBasenameNoExtension}}{suffix}")
            };
            json!({"name":"LLDB: Launch Program","type":"lldb","request":"launch","program":target,"cwd":"${workspaceFolder}"})
        }
        "py" | "pyw" => {
            json!({"name":"Python: Current File","type":"debugpy","request":"launch","program":"${file}","console":"internalConsole","cwd":"${workspaceFolder}","justMyCode":true})
        }
        _ => return None,
    })
}

pub(super) fn open_or_create(root: &Path, file: Option<&Path>) -> Result<PathBuf, String> {
    let path = path(root);
    let folder = root.join(".vscode");
    if !folder.exists() {
        std::fs::create_dir(&folder).map_err(|e| format!("Could not create .vscode. {e}"))?;
    }
    safe_config(root, &folder)?;
    if path.exists() {
        safe_config(root, &path)?;
        if !path.is_file() {
            return Err("Expected .vscode/launch.json to be a file.".into());
        }
    } else {
        let body = serde_json::to_string_pretty(
            &json!({"version":"0.2.0","configurations":starter(root,file).into_iter().collect::<Vec<_>>()}),
        )
        .map_err(|e| e.to_string())?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|e| format!("Cannot create launch.json. {e}"))?;
        writeln!(output, "{body}").map_err(|e| format!("Cannot write launch.json. {e}"))?;
    }
    Ok(path)
}

pub(super) fn load(root: &Path, file: Option<&Path>) -> Result<Vec<Config>, String> {
    let path = path(root);
    let rows = if path.exists() {
        safe_config(root, &path)?;
        if !path.is_file() {
            return Err("Expected .vscode/launch.json to be a file.".into());
        }
        let mut input = String::new();
        File::open(&path)
            .and_then(|f| f.take(MAX_CONFIG as u64 + 1).read_to_string(&mut input))
            .map_err(|e| format!("Cannot read launch.json. {e}"))?;
        if input.len() > MAX_CONFIG {
            return Err("launch.json exceeds 1 MiB.".into());
        }
        let mut parsed: Value =
            crate::import::jsonc(&input).map_err(|e| format!("launch.json · {e}"))?;
        let items = parsed
            .get_mut("configurations")
            .and_then(Value::as_array_mut)
            .ok_or("Expected a configurations array in launch.json.")?;
        std::mem::take(items)
    } else {
        starter(root, file).into_iter().collect()
    };
    let mut result = Vec::new();
    for row in rows.into_iter().take(256) {
        let values = platform_values(row);
        if values
            .pointer("/presentation/hidden")
            .and_then(Value::as_bool)
            == Some(true)
        {
            continue;
        }
        let name = key(&values, "name")?;
        let kind = key(&values, "type")?;
        let request = key(&values, "request")?;
        result.push(Config {
            name,
            kind,
            request,
            root: root.to_owned(),
            file: file.map(Path::to_owned),
            values,
        });
    }
    Ok(result)
}

fn executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
}

fn installed(name: &str, root: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    // Resolve only known names and never take an adapter from the current
    // directory or an implicit workspace entry on the search path.
    let mut candidates = Vec::new();
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if !dir.is_absolute() {
            continue;
        }
        candidates.push(dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)));
    }
    #[cfg(windows)]
    if name == "python"
        && let Some(local) = std::env::var_os("LOCALAPPDATA")
    {
        let base = PathBuf::from(local).join("Programs/Python");
        for version in (9..=16).rev() {
            candidates.push(base.join(format!("Python3{version}/python.exe")));
        }
    }
    candidates.into_iter().find(|p| {
        executable(p)
            && p.canonicalize()
                .is_ok_and(|full| !full.starts_with(&root) && full.parent() != cwd.as_deref())
    })
}

fn python(root: &Path, config: &Value) -> Result<PathBuf, String> {
    if let Some(path) = text(config, "python")
        .or_else(|| text(config, "pythonPath"))
        .or_else(|| config.get("python")?.as_array()?.first()?.as_str())
    {
        let p = PathBuf::from(path);
        if executable(&p) {
            return Ok(p);
        }
        if !matches!(
            path,
            "python" | "python3" | "${command:python.interpreterPath}"
        ) {
            return Err(
                "Set python to the absolute path of an installed Python interpreter.".into(),
            );
        }
    }
    let venv = if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    };
    let local = root.join(venv);
    if executable(&local) {
        return Ok(local);
    }
    let names = if cfg!(windows) {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    };
    names
        .iter()
        .find_map(|name| installed(name, root))
        .ok_or_else(|| {
            "Install Python and debugpy, or set python to an absolute interpreter path.".into()
        })
}

fn extension_file(base: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = relative
        .strip_prefix("${extensionPath}/")
        .unwrap_or(relative);
    let path = Path::new(relative);
    if !base.is_absolute()
        || path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::Prefix(_)
                    | std::path::Component::RootDir
            )
        })
    {
        return Err("The debugger executable must be inside its installed extension.".into());
    }
    let path = base.join(path);
    if !path.is_file()
        || !path
            .canonicalize()
            .ok()
            .zip(base.canonicalize().ok())
            .is_some_and(|(f, b)| f.starts_with(b))
    {
        return Err(
            "The extension debugger program is missing or outside its installation.".into(),
        );
    }
    Ok(path)
}

fn extension_adapter(
    root: &Path,
    base: &Path,
    spec: &Value,
) -> Result<(PathBuf, Vec<String>), String> {
    let program = extension_file(base, &key(spec, "program")?)?;
    let mut args = list(spec, "runtimeArgs")?;
    let executable_path = if let Some(runtime) = text(spec, "runtime") {
        let runtime = match runtime {
            "node" | "node.exe" => {
                crate::lsp::node().ok_or("Install Node.js for this debug extension.")?
            }
            "python" | "python3" => python(root, &Value::Null)?,
            _ => extension_file(base, runtime)?,
        };
        args.push(program.to_string_lossy().into_owned());
        runtime
    } else {
        program
    };
    args.extend(list(spec, "args")?);
    if !executable(&executable_path) {
        return Err("The extension debugger is not executable.".into());
    }
    for arg in &mut args {
        *arg = arg.replace("${extensionPath}", &base.to_string_lossy());
    }
    Ok((executable_path, args))
}

fn js_adapter(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let node = if let Some(path) = std::env::var_os("OXIDE_JS_DEBUG_NODE") {
        let path = PathBuf::from(path);
        if !executable(&path) {
            return Err("OXIDE_JS_DEBUG_NODE must be an absolute path to Node.js.".into());
        }
        path
    } else {
        crate::lsp::node()
            .or_else(|| installed("node", root))
            .ok_or("Install Node.js or use an Oxide package with the bundled runtime.")?
    };
    // The override is inherited from the editor process, never from the
    // workspace's launch environment. It must name the actual DAP entry point.
    let server=match std::env::var_os("OXIDE_JS_DEBUG_SERVER"){
        Some(path)=>PathBuf::from(path),
        None=>crate::lsp::runtime_file("js-debug/src/dapDebugServer.js")
            .ok_or("Use an Oxide package with the JavaScript debugger, or set OXIDE_JS_DEBUG_SERVER to an installed dapDebugServer.js.")?
    };
    if !server.is_absolute()
        || !server.is_file()
        || server.file_name() != Some(std::ffi::OsStr::new("dapDebugServer.js"))
    {
        return Err(
            "The JavaScript debugger must be an absolute path to dapDebugServer.js.".into(),
        );
    }
    Ok((node, server))
}

impl Config {
    fn substitute(&self, input: &str) -> Result<String, String> {
        let mut rest = input;
        let mut result = String::new();
        while let Some((before, after)) = rest.split_once("${") {
            result.push_str(before);
            let Some((name, remaining)) = after.split_once('}') else {
                return Err("Unclosed launch variable.".into());
            };
            let file = || {
                self.file
                    .as_deref()
                    .ok_or_else(|| format!("Save the current file before using ${{{name}}}."))
            };
            let rel = || {
                file()?
                    .strip_prefix(&self.root)
                    .map_err(|_| "The file is outside the selected workspace folder.".to_owned())
            };
            let replacement = match name {
                "workspaceFolder" | "workspaceRoot" | "cwd" => self.root.to_string_lossy(),
                "workspaceFolderBasename" => {
                    self.root.file_name().unwrap_or_default().to_string_lossy()
                }
                "file" => file()?.to_string_lossy(),
                "fileDirname" => file()?.parent().unwrap_or(&self.root).to_string_lossy(),
                "fileBasename" => file()?.file_name().unwrap_or_default().to_string_lossy(),
                "fileBasenameNoExtension" => {
                    file()?.file_stem().unwrap_or_default().to_string_lossy()
                }
                "fileExtname" => file()?
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy()))
                    .unwrap_or_default()
                    .into(),
                "relativeFile" => rel()?.to_string_lossy(),
                "relativeFileDirname" => {
                    rel()?.parent().unwrap_or(Path::new(".")).to_string_lossy()
                }
                "pathSeparator" | "/" => std::path::MAIN_SEPARATOR_STR.into(),
                "command:python.interpreterPath" => python(&self.root, &Value::Null)?
                    .to_string_lossy()
                    .into_owned()
                    .into(),
                _ => {
                    return Err(format!(
                        "Unsupported launch variable ${{{name}}}. Use an explicit value."
                    ));
                }
            };
            result.push_str(&replacement);
            if result.len() > MAX_CONFIG {
                return Err("Expanded launch argument is too large.".into());
            }
            rest = remaining;
        }
        result.push_str(rest);
        Ok(result)
    }

    fn expand(&self, value: &mut Value, budget: &mut usize) -> Result<(), String> {
        match value {
            Value::String(s) => {
                *s = self.substitute(s)?;
                *budget = budget
                    .checked_sub(s.len())
                    .ok_or("Expanded launch configuration is too large.")?;
            }
            Value::Array(values) => {
                for v in values {
                    self.expand(v, budget)?
                }
            }
            Value::Object(object) => {
                for v in object.values_mut() {
                    self.expand(v, budget)?
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn resolve(&self, adapters: &[Contribution]) -> Result<Launch, String> {
        if !matches!(self.request.as_str(), "launch" | "attach") {
            return Err("Only launch and attach requests are supported.".into());
        }
        let mut arguments = self.values.clone();
        let mut budget = MAX_CONFIG;
        self.expand(&mut arguments, &mut budget)?;
        let object = arguments
            .as_object_mut()
            .ok_or("Invalid debugger settings.")?;
        if object.contains_key("preLaunchTask") || object.contains_key("postDebugTask") {
            return Err("Run tasks separately and remove preLaunchTask or postDebugTask from this launch configuration.".into());
        }
        let custom = object.remove("oxideAdapter");
        object.remove("presentation");
        let mut console_changed = false;
        let mut js_debug = false;
        let (program, args, origin) = if let Some(adapter) = custom {
            let program = PathBuf::from(key(&adapter, "program")?);
            if !executable(&program) {
                return Err("Set oxideAdapter.program to an absolute executable path.".into());
            }
            (program, list(&adapter, "args")?, "launch.json".into())
        } else if matches!(self.kind.as_str(), "node" | "pwa-node" | "node2")
            && (crate::lsp::runtime_file("js-debug/src/dapDebugServer.js").is_some()
                || std::env::var_os("OXIDE_JS_DEBUG_SERVER").is_some()
                || !adapters.iter().any(|(_, spec)| {
                    text(spec, "type") == Some(self.kind.as_str())
                        && text(spec, "program").is_some()
                }))
        {
            if object.keys().any(|k| k.starts_with("__")) || object.contains_key("debugServer") {
                return Err(
                    "Remove private adapter settings from the JavaScript configuration.".into(),
                );
            }
            let (node, server) = js_adapter(&self.root)?;
            js_debug = true;
            object.insert("type".into(), json!("pwa-node"));
            object.entry("cwd").or_insert_with(|| json!(self.root));
            object.entry("rootPath").or_insert_with(|| json!(self.root));
            object.entry("sourceMaps").or_insert(json!(true));
            if self.request == "launch" {
                console_changed = object
                    .get("console")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c != "internalConsole");
                object.insert("console".into(), json!("internalConsole"));
                let runtime = object.get("runtimeExecutable").and_then(Value::as_str);
                if matches!(runtime, None | Some("node" | "node.exe" | "")) {
                    object.insert("runtimeExecutable".into(), json!(node));
                }
                if !object.contains_key("program")
                    && !object.contains_key("runtimeArgs")
                    && let Some(file) = &self.file
                {
                    object.insert("program".into(), json!(file));
                }
                // The first generated script can run to completion before its
                // map is loaded. Pause map resolution for that entry script
                // only. Explicit launch settings always take precedence.
                if object.get("sourceMaps").and_then(Value::as_bool) == Some(true)
                    && object.get("pauseForSourceMap").and_then(Value::as_bool) != Some(false)
                    && !object.contains_key("runtimeSourcemapPausePatterns")
                    && let Some(entry) = object.get("program").and_then(Value::as_str)
                    && Path::new(entry)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| matches!(ext, "js" | "cjs" | "mjs"))
                {
                    // js-debug matches URLs. Passing raw filesystem paths skips
                    // projects with spaces, Unicode or a literal # in a name.
                    let cwd = object
                        .get("cwd")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if let Ok(url) = url::Url::from_file_path(self.root.join(cwd).join(entry)) {
                        object.insert(
                            "runtimeSourcemapPausePatterns".into(),
                            json!([url.as_str()]),
                        );
                    }
                }
            }
            (
                node,
                vec![server.to_string_lossy().into_owned()],
                "JavaScript · Microsoft js-debug".into(),
            )
        } else if let Some((base, spec)) = adapters
            .iter()
            .map(|(base, spec)| (base, platform_values(spec.clone())))
            .find(|(_, spec)| {
                text(spec, "type") == Some(self.kind.as_str()) && text(spec, "program").is_some()
            })
        {
            let (program, args) = extension_adapter(&self.root, base, &spec)?;
            (
                program,
                args,
                format!(
                    "Extension · {}",
                    base.file_name().unwrap_or_default().to_string_lossy()
                ),
            )
        } else {
            match self.kind.as_str() {
                "debugpy" | "python" => {
                    let program = python(&self.root, &arguments)?;
                    if self.request == "launch" {
                        if arguments.get("python").is_none() {
                            arguments["python"] =
                                Value::String(program.to_string_lossy().into_owned())
                        }
                        console_changed =
                            text(&arguments, "console").is_some_and(|c| c != "internalConsole");
                        arguments["console"] = json!("internalConsole");
                        arguments["redirectOutput"] = json!(true);
                    }
                    (
                        program,
                        vec!["-I".into(), "-m".into(), "debugpy.adapter".into()],
                        "Python · debugpy".into(),
                    )
                }
                "lldb" | "lldb-dap" => {
                    let program = ["lldb-dap", "lldb-vscode"]
                        .into_iter()
                        .find_map(|n| installed(n, &self.root))
                        .ok_or("Install lldb-dap or specify oxideAdapter.program.")?;
                    (program, vec![], "LLDB".into())
                }
                "gdb" => {
                    let program = installed("gdb", &self.root)
                        .ok_or("Install a GDB build with DAP support.")?;
                    (program, vec!["-i".into(), "dap".into()], "GDB".into())
                }
                _ => {
                    return Err(format!(
                        "No installed stdio adapter for {}. Install a debugger or set oxideAdapter.program and args.",
                        self.kind
                    ));
                }
            }
        };
        Ok(Launch {
            name: self.name.clone(),
            kind: if js_debug {
                "pwa-node".into()
            } else {
                self.kind.clone()
            },
            request: self.request.clone(),
            root: self.root.clone(),
            program,
            args,
            origin,
            arguments,
            console_changed,
            js_debug,
        })
    }
}

/// Test Explorer launches use the standard JavaScript adapter and review.
pub(super) fn node_test_launch(
    root: &Path,
    file: &Path,
    flags: Vec<String>,
    additional: &[PathBuf],
) -> Result<Launch, String> {
    Config{
        name:"Debug Node.js Tests".into(),kind:"node".into(),request:"launch".into(),
        root:root.to_owned(),file:Some(file.to_owned()),
        values:json!({"name":"Debug Node.js Tests","type":"node","request":"launch","program":file,"cwd":root,
            "runtimeArgs":flags,"args":additional,"console":"internalConsole","skipFiles":["<node_internals>/**"]})
    }.resolve(&[])
}
