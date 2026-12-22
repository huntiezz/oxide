//! Native adapter for JohnnyMorganz.luau-lsp. A trusted folder and an
//! explicitly enabled installation are both required. Launch only the bundled
//! server over stdio. The JS extension's downloader, Studio HTTP listener,
//! sourcemap generator and crash reporter aren't part of this adapter.
use crate::lsp::installed_file as contained_file;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const ID: &str = "johnnymorganz.luau-lsp";

pub fn supports(ext: &str) -> bool {
    matches!(ext, "lua" | "luau")
}

fn executable(dir: &Path) -> Option<PathBuf> {
    let path = if cfg!(windows) {
        "bin/server.exe"
    } else {
        "bin/server"
    };
    contained_file(dir, path)
}

pub fn server(dir: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let exe = executable(dir)
        .ok_or("Luau LSP · This extension has no bundled server for this platform.")?;
    let cache = directories::BaseDirs::new()
        .map(|base| base.config_dir().join("Code/User/globalStorage").join(ID));
    Ok((exe, arguments(cache.as_deref())))
}

fn arguments(cache: Option<&Path>) -> Vec<String> {
    let mut args = vec!["lsp".into(), "--no-flags-enabled".into()];
    let Some(cache) = cache else { return args };
    // VS Code may already have local types and documentation. These names
    // match the extension's default permission level and built-in @roblox key.
    let docs = if let Some(defs) = contained_file(cache, "globalTypes.PluginSecurity.d.luau") {
        args.push(format!("--definitions:@roblox={}", defs.display()));
        "api-docs.json"
    } else {
        "luau-api-docs.json"
    };
    if let Some(docs) = contained_file(cache, docs) {
        args.push(format!("--docs={}", docs.display()));
    }
    args
}

pub fn configuration(root: &Path, args: &[String]) -> Value {
    let mapped = contained_file(root, "sourcemap.json").is_some();
    let roblox = mapped
        || args
            .iter()
            .any(|arg| arg.starts_with("--definitions:@roblox="));
    json!({
        "platform":{"type":if roblox { "roblox" } else { "standard" }},
        "sourcemap":{"enabled":mapped, "autogenerate":false},
        "plugins":{"enabled":false},
        "fflags":{"sync":false},
        "completion":{
            "enabled":true, "addParentheses":true, "addTabstopAfterParentheses":true,
            "fillCallArguments":true, "imports":{"enabled":false}
        },
        "signatureHelp":{"enabled":true},
        "hover":{"enabled":true}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn luau_requires_the_bundled_binary_and_never_uses_workspace_overrides() {
        let package = tempfile::tempdir().unwrap();
        let dir = package.path();
        assert!(executable(dir).is_none());
        assert!(executable(Path::new(".")).is_none());
        fs::create_dir(dir.join("bin")).unwrap();
        let exe = dir
            .join("bin")
            .join(format!("server{}", std::env::consts::EXE_SUFFIX));
        fs::write(&exe, "").unwrap();
        assert_eq!(executable(dir).unwrap(), exe);
        fs::write(dir.join("outside"), "").unwrap();
        assert!(contained_file(&dir.join("bin"), "../outside").is_none());
    }

    #[test]
    fn luau_uses_existing_files_only_with_no_network_or_code_generation() {
        let cache = tempfile::tempdir().unwrap();
        let dir = cache.path();
        let args = arguments(Some(dir));
        assert_eq!(args, ["lsp", "--no-flags-enabled"]);
        let options = configuration(dir, &args);
        assert_eq!(options["platform"]["type"], "standard");
        assert_eq!(options["sourcemap"]["enabled"], false);
        assert_eq!(options["plugins"]["enabled"], false);
        assert_eq!(options["fflags"]["sync"], false);
        fs::write(dir.join("globalTypes.PluginSecurity.d.luau"), "").unwrap();
        fs::write(dir.join("api-docs.json"), "{}").unwrap();
        let args = arguments(Some(dir));
        assert_eq!(args.len(), 4);
        assert!(args[2].starts_with("--definitions:@roblox="));
        assert!(args[3].starts_with("--docs="));
        assert_eq!(configuration(dir, &args)["platform"]["type"], "roblox");
        fs::write(dir.join("sourcemap.json"), "{}").unwrap();
        let options = configuration(dir, &[]);
        assert_eq!(options["sourcemap"]["enabled"], true);
        assert_eq!(options["sourcemap"]["autogenerate"], false);
    }
}
