//! Explicit, data-only import. Based on microsoft/vscode
//! src/vs/workbench/contrib/snippets/browser/snippetsFile.ts.
//! Copyright (c) Microsoft Corporation. MIT license, see LICENSE.txt.

use crate::Settings;
use serde_json::{Map, Value};
use std::{fs::File, io::Read, path::Path};

const FILE_LIMIT: usize = 1024 * 1024;
type Entry = (String, String, String);
type Object = Map<String, Value>;

/// Remove comments and trailing commas outside strings. Replacing with
/// spaces preserves source lines and columns in serde_json's diagnostics.
pub(crate) fn jsonc<T: serde::de::DeserializeOwned>(input: &str) -> Result<T, String> {
    let mut bytes = input.trim_start_matches('\u{feff}').as_bytes().to_owned();
    let mut i = 0;
    let mut comma = None;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                comma = None;
                i += 1;
                while i < bytes.len() {
                    let ch = bytes[i];
                    i += 1;
                    if ch == b'\\' {
                        i += 1;
                    } else if ch == b'"' {
                        break;
                    }
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    bytes[i] = b' ';
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let from = i;
                i += 2;
                while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                    i += 1;
                }
                if i + 1 >= bytes.len() {
                    return Err("Unclosed block comment".into());
                }
                i += 2;
                for ch in &mut bytes[from..i] {
                    if !matches!(*ch, b'\r' | b'\n') {
                        *ch = b' ';
                    }
                }
            }
            b',' => {
                comma = Some(i);
                i += 1;
            }
            b'}' | b']' => {
                if let Some(c) = comma.take() {
                    bytes[c] = b' ';
                }
                i += 1;
            }
            c => {
                if !c.is_ascii_whitespace() {
                    comma = None;
                }
                i += 1;
            }
        }
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid JSONC file. {e}"))
}

pub(crate) fn read(path: &Path) -> Result<Object, String> {
    read_json(path)
}
pub(crate) fn read_array(path: &Path) -> Result<Vec<Value>, String> {
    read_json(path)
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Select a regular file".into());
    }
    let mut buf = Vec::new();
    file.take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > FILE_LIMIT {
        return Err("Import supports files up to 1 MiB".into());
    }
    jsonc(std::str::from_utf8(&buf).map_err(|_| "Expected UTF-8 JSONC")?)
}

fn toggle(value: &Value) -> Option<bool> {
    match value.as_str() {
        Some("off" | "none" | "hidden") => Some(false),
        Some("on" | "relative" | "interval" | "selection" | "explicit" | "inline") => Some(true),
        _ => value.as_bool(),
    }
}

fn apply(obj: &Object, p: &mut Settings) -> usize {
    let mut count = p.languages.import(obj) + p.annotations.import(obj);
    if let Some(size) = obj
        .get("editor.fontSize")
        .and_then(Value::as_f64)
        .filter(|n| *n > 0.)
    {
        p.size = size.clamp(10., 32.) as f32;
        count += 1;
    }
    for (name,target) in [
        ("workbench.colorTheme",&mut p.color_theme),
        ("workbench.preferredLightColorTheme",&mut p.preferred_light_theme),
        ("workbench.preferredDarkColorTheme",&mut p.preferred_dark_theme),
    ] {
        if let Some(theme)=obj.get(name).and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty() && s.len() <= 256){
            *target=theme.trim().to_owned();
            count+=1;
        }
    }
    let motion = obj
        .get("editor.cursorSmoothCaretAnimation")
        .and_then(toggle)
        .or_else(|| obj.get("editor.smoothScrolling").and_then(Value::as_bool));
    let minimap = obj
        .get("editor.minimap.enabled")
        .and_then(Value::as_bool)
        .or_else(|| obj.get("editor.minimap")?.get("enabled")?.as_bool());
    let sticky = obj
        .get("editor.stickyScroll.enabled")
        .and_then(Value::as_bool)
        .or_else(|| obj.get("editor.stickyScroll")?.get("enabled")?.as_bool());
    let occurrences=obj.get("editor.occurrencesHighlight").and_then(|v|match v.as_str() {
        Some("off")=>Some(false),
        Some("singleFile"|"multiFile")=>Some(true),
        _=>v.as_bool(),
    });
    if occurrences.is_some() {
        p.occurrences_multi_file=obj.get("editor.occurrencesHighlight").and_then(Value::as_str)==Some("multiFile");
    }
    if let Some(delay)=obj.get("editor.occurrencesHighlightDelay").and_then(Value::as_u64) {
        p.occurrences_delay=delay.min(2000) as u16;
        count+=1;
    }
    let numbers = obj.get("editor.lineNumbers").and_then(toggle);
    if numbers.is_some() {
        p.relative = obj.get("editor.lineNumbers").and_then(Value::as_str) == Some("relative");
    }
    let suggest = obj
        .get("editor.quickSuggestions")
        .and_then(|v| toggle(v).or_else(|| toggle(v.get("other")?)));
    let vim = obj.get("vim.enable").and_then(Value::as_bool);
    for (field, val) in [
        (&mut p.auto_detect_color_scheme,obj.get("window.autoDetectColorScheme").and_then(Value::as_bool)),
        (&mut p.motion, motion),
        (&mut p.minimap, minimap),
        (&mut p.sticky_scroll, sticky),
        (&mut p.occurrences_highlight,occurrences),
        (&mut p.selection_highlight,obj.get("editor.selectionHighlight").and_then(Value::as_bool)),
        (&mut p.numbers, numbers),
        (&mut p.suggest, suggest),
        (&mut p.vim, vim),
    ] {
        if let Some(v) = val {
            *field = v;
            count += 1;
        }
    }
    count
}

pub fn settings(path: &Path, prefs: &mut Settings) -> Result<usize, String> {
    read(path).map(|obj| apply(&obj, prefs))
}

pub(crate) fn language(ext: &str) -> &str {
    match ext {
        "bat" | "cmd" => "bat",
        "coffee" => "coffeescript",
        "h" => "c",
        "cc" | "cxx" | "hpp" | "hxx" => "cpp",
        "cs" => "csharp",
        "fs" | "fsi" | "fsx" => "fsharp",
        "htm" => "html",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "tsx" => "typescriptreact",
        "ts" | "mts" | "cts" => "typescript",
        "md" | "mdx" => "markdown",
        "rs" => "rust",
        "py" | "pyw" => "python",
        "yml" => "yaml",
        "rb" => "ruby",
        "ps1" => "powershell",
        "sh" | "bash" => "shellscript",
        "txt" | "" => "plaintext",
        other => crate::languages::by_extension(other).map_or(other,|mode|mode.id.as_str()),
    }
}

fn joined(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_owned());
    }
    let lines = v.as_array()?;
    Some(
        lines
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?
            .join("\n"),
    )
}

fn matches_scope(snippet: &Value, lang: &str) -> bool {
    let Some(scope) = snippet.get("scope").and_then(Value::as_str) else {
        return true;
    };
    let mut any = false;
    for s in scope.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        any = true;
        if s == lang
            || lang
                .strip_prefix(s)
                .is_some_and(|tail| tail.starts_with('.'))
        {
            return true;
        }
    }
    !any
}

pub(crate) fn collect(obj: &Object, scope: Option<&str>) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    let mut size = 0;
    let mut add = |name: &str, s: &Value| -> Result<(), String> {
        if scope.is_some_and(|lang| !matches_scope(s, lang)) {
            return Ok(());
        }
        let Some(body) = s.get("body").and_then(joined) else {
            return Ok(());
        };
        let desc = s
            .get("description")
            .and_then(joined)
            .unwrap_or_else(|| name.to_owned());
        if body.len() > 65536 || desc.len() > 4096 {
            return Err("Snippet body or description is too long".into());
        }
        let mut push = |prefix: &str| -> Result<(), String> {
            size += prefix.len() + body.len() + desc.len();
            if prefix.len() > 256 || out.len() >= 2048 || size > 4 * FILE_LIMIT {
                return Err("Snippet import exceeds the trigger or catalog size limit".into());
            }
            out.push((prefix.to_owned(), desc.clone(), body.clone()));
            Ok(())
        };
        match s.get("prefix") {
            Some(Value::Array(values)) => {
                for p in values.iter().filter_map(Value::as_str) {
                    push(p)?;
                }
            }
            Some(Value::String(p)) => push(p)?,
            None => push("")?,
            _ => {}
        }
        Ok(())
    };
    for (name, item) in obj {
        if item.get("body").is_some() {
            add(name, item)?;
        } else if let Some(group) = item.as_object() {
            for (name, s) in group {
                add(name, s)?;
            }
        }
    }
    Ok(out)
}

pub fn snippets(path: &Path, ext: &str) -> Result<Vec<Entry>, String> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let lang = language(&ext);
    let obj = read(path)?;
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        if !path
            .file_stem()
            .is_some_and(|s| s.eq_ignore_ascii_case(lang))
        {
            return Ok(vec![]);
        }
        collect(&obj, None)
    } else {
        collect(&obj, Some(lang))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comments_strings_and_imports() {
        let mut p = Settings::default();
        let data = jsonc::<Object>(
            r#"{
            // settings
            "editor.fontSize":17,
            "editor.cursorSmoothCaretAnimation":"off",
            "editor.quickSuggestions":{"other":"off",},
            "editor.lineNumbers":"relative","editor.minimap.enabled":false,
            "vim.enable":true, /* block */
            "message":"https://host/*hi*/,} \"//still quoted", // trailing comment
        }"#,
        )
        .unwrap();
        assert_eq!(apply(&data, &mut p), 6);
        assert!(p.vim && !p.motion && !p.minimap && p.numbers && p.relative && !p.suggest);
        assert_eq!(p.size, 17.);
        assert!(jsonc::<Object>("{/*").is_err());
    }
    #[test]
    fn system_theme_preferences_and_nested_sticky_scroll() {
        let mut p = Settings::default();
        let data = jsonc::<Object>(
            r#"{
            "workbench.colorTheme": "Abyss",
            "window.autoDetectColorScheme": true,
            "workbench.preferredDarkColorTheme":"Default Dark",
            "workbench.preferredLightColorTheme":"Quiet Light",
            "editor.stickyScroll": {"enabled": false}
        }"#,
        )
        .unwrap();
        assert_eq!(apply(&data, &mut p), 5);
        assert!(p.auto_detect_color_scheme && !p.sticky_scroll);
        assert_eq!(p.color_theme, "Abyss");
        assert_eq!(p.preferred_dark_theme, "Default Dark");
        assert_eq!(p.preferred_light_theme, "Quiet Light");
    }

    #[test]
    fn occurrence_and_selection_flags_are_independent() {
        let mut p = Settings::default();
        let data=jsonc::<Object>(r#"{"editor.occurrencesHighlight":"off","editor.occurrencesHighlightDelay":4000,"editor.selectionHighlight":true}"#).unwrap();
        assert_eq!(apply(&data,&mut p),3);
        assert!(!p.occurrences_highlight && p.selection_highlight);
        assert_eq!(p.occurrences_delay,2000);
        let data=jsonc::<Object>(r#"{"editor.occurrencesHighlight":"multiFile"}"#).unwrap();
        assert_eq!(apply(&data,&mut p),1);
        assert!(p.occurrences_highlight && p.occurrences_multi_file);
        let data=jsonc::<Object>(r#"{"editor.occurrencesHighlight":"singleFile"}"#).unwrap();
        assert_eq!(apply(&data,&mut p),1);
        assert!(p.occurrences_highlight && !p.occurrences_multi_file);
    }

    #[test]
    fn grouped_snippets_scope_and_multiple_prefixes() {
        let data=jsonc::<Object>(r#"{"group":{
            "one":{"scope":" javascript, rust ","prefix":["run","start",],"body":["$1","$0"],"description":["a","b"]},
            "two":{"scope":"python","prefix":"other","body":"hidden"}
        }}"#).unwrap();
        let found = collect(&data, Some("rust")).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], ("run".into(), "a\nb".into(), "$1\n$0".into()));
        assert_eq!(found[1].0, "start");
        assert_eq!(collect(&data, Some("javascript.ts")).unwrap().len(), 2);
    }
    #[test]
    fn cap_prefix_fan_out() {
        let mut obj = Object::new();
        obj.insert(
            "n".into(),
            serde_json::json!({"body":"text", "prefix":vec!["x";2049]}),
        );
        assert!(collect(&obj, None).is_err());
    }
}
