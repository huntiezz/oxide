//! Single-stroke editor shortcuts contributed by enabled extensions.
//! Compile the supported 'when' grammar once on a manifest refresh. A rule
//! containing an unknown context, including a negated one, is never enabled.
use crate::{import, keymap::Stroke, packages::Package};
use eframe::egui::{Key, Modifiers};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub struct Binding {
    stroke: Stroke,
    id: String,
    when: Condition,
}

impl Binding {
    // The caller handles editor focus, workspace trust, and user overrides.
    pub fn command(
        &self,
        key: Key,
        modifiers: Modifiers,
        language: &str,
        selected: bool,
    ) -> Option<&str> {
        (self.stroke == Stroke::new(key, modifiers) && self.when.matches(language, selected))
            .then_some(self.id.as_str())
    }
}

#[derive(Clone)]
enum Condition {
    Constant(bool),
    Selection,
    Language(String),
    Not(Box<Self>),
    All(Vec<Self>),
    Any(Vec<Self>),
}

impl Condition {
    fn matches(&self, language: &str, selected: bool) -> bool {
        match self {
            Self::Constant(v) => *v,
            Self::Selection => selected,
            Self::Language(id) => id == language,
            Self::Not(term) => !term.matches(language, selected),
            Self::All(terms) => terms.iter().all(|term| term.matches(language, selected)),
            Self::Any(terms) => terms.iter().any(|term| term.matches(language, selected)),
        }
    }

    fn parse(value: Option<&Value>, contexts:&HashMap<String,Value>) -> Option<Self> {
        let Some(value) = value else {
            return Some(Self::Constant(true));
        };
        let text = value.as_str()?.trim();
        if text.is_empty() {
            return Some(Self::Constant(true));
        }
        if text.len() > 1024 {
            return None;
        }
        let mut parser = Parser(text,contexts);
        let expr = parser.or(0)?;
        parser.0.is_empty().then_some(expr)
    }
}

struct Parser<'a>(&'a str, &'a HashMap<String,Value>);

impl<'a> Parser<'a> {
    fn eat(&mut self, token: &str) -> bool {
        if let Some(tail) = self.0.strip_prefix(token) {
            self.0 = tail.trim_start();
            return true;
        }
        false
    }

    fn word(&mut self) -> Option<&'a str> {
        let n = self
            .0
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"._+-#".contains(b))
            .count();
        let (word, rest) = self.0.split_at(n);
        self.0 = rest.trim_start();
        (!word.is_empty()).then_some(word)
    }

    fn or(&mut self, depth: u8) -> Option<Condition> {
        let first = self.and(depth)?;
        if !self.0.starts_with("||") {
            return Some(first);
        }
        let mut terms = vec![first];
        while self.eat("||") {
            terms.push(self.and(depth)?);
        }
        Some(Condition::Any(terms))
    }

    fn and(&mut self, depth: u8) -> Option<Condition> {
        let first = self.term(depth)?;
        if !self.0.starts_with("&&") {
            return Some(first);
        }
        let mut terms = vec![first];
        while self.eat("&&") {
            terms.push(self.term(depth)?);
        }
        Some(Condition::All(terms))
    }

    fn term(&mut self, depth: u8) -> Option<Condition> {
        use Condition::*;
        if depth >= 16 {
            return None;
        }
        if self.eat("!") {
            return Some(Not(Box::new(self.term(depth + 1)?)));
        }
        if self.eat("(") {
            let group = self.or(depth + 1)?;
            return self.eat(")").then_some(group);
        }
        let name = self.word()?;
        let negated = self.eat("!==") || self.eat("!=");
        let compare = negated || self.eat("===") || self.eat("==");
        let value = if compare {
            if let Some(quote @ ('\'' | '"')) = self.0.chars().next() {
                let (literal, rest) = self.0[1..].split_once(quote)?;
                if literal.contains('\\') {
                    return None;
                }
                self.0 = rest.trim_start();
                Some(literal)
            } else {
                Some(self.word()?)
            }
        } else {
            None
        };
        let mut term = match name {
            "editorLangId" | "resourceLangId" => Language(value?.to_owned()),
            "resourceScheme" => Constant(value? == "file"),
            _ => {
                let base = match name {
                    "editorHasSelection" => Selection,
                    "editorTextFocus" | "editorFocus" | "textInputFocus" | "inputFocus"
                    | "isWorkspaceTrusted" | "true" => Constant(true),
                    "terminalFocus" | "editorReadonly" | "isWeb" | "false" => Constant(false),
                    "isWindows" => Constant(cfg!(windows)),
                    "isLinux" => Constant(cfg!(target_os = "linux")),
                    "isMac" => Constant(cfg!(target_os = "macos")),
                    _ => {
                        let current=self.1.get(name)?;
                        let matches=match (current,value){
                            (Value::Bool(b),Some(raw))=>raw==b.to_string(),
                            (Value::String(s),Some(raw))=>s==raw,
                            (Value::Number(n),Some(raw))=>raw==n.to_string(),
                            (Value::Bool(b),None)=>*b,
                            (Value::String(s),None)=>!s.is_empty(),
                            (Value::Number(n),None)=>n.as_f64()!=Some(0.0),
                            _=>return None,
                        };
                        return Some(Constant(matches!=negated));
                    }
                };
                match value {
                    None | Some("true") => base,
                    Some("false") => Not(Box::new(base)),
                    _ => return None,
                }
            }
        };
        if negated {
            term = Not(Box::new(term));
        }
        Some(term)
    }
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(values) => values,
        Value::Object(_) => std::slice::from_ref(value),
        _ => &[],
    }
}

fn stroke(row: &Value) -> Option<Stroke> {
    let platform = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    };
    let key = row.get(platform).unwrap_or(&row["key"]).as_str()?.trim();
    if key.len() > 128 || key.contains(char::is_whitespace) {
        return None;
    }
    let parsed = Stroke::parse(key)?;
    // Never consume ordinary typing, cursor movement, or a clipboard paste.
    let lower = key.to_ascii_lowercase();
    let mut parts = lower.rsplit('+');
    let main = parts.next()?;
    let function_key = main
        .strip_prefix('f')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if !function_key
        && !parts.any(|m| matches!(m, "ctrl" | "control" | "alt" | "option" | "cmd" | "command"))
    {
        return None;
    }
    (parsed != Stroke::new(Key::V, Modifiers::COMMAND)).then_some(parsed)
}

#[cfg(test)]
fn compile(contributes: &Value, commands: &[(String, String)]) -> Vec<Binding> {
    compile_with(contributes,commands,&HashMap::new())
}
fn compile_with(contributes: &Value, commands: &[(String, String)],contexts:&HashMap<String,Value>) -> Vec<Binding> {
    let approved: HashSet<_> = commands.iter().map(|(id, _)| id.as_str()).collect();
    let declarations: HashMap<_, _> = items(&contributes["commands"])
        .iter()
        .filter_map(|row| {
            let id = row.get("command")?.as_str()?;
            if !approved.contains(id) || id.is_empty() || id.starts_with('-') || id.len() > 512 {
                return None;
            }
            Some((id, row))
        })
        .collect();
    items(&contributes["keybindings"])
        .iter()
        .take(2048)
        // The resolver uses the first match. Later, more specific rules
        // in a package should override earlier defaults.
        .rev()
        .filter_map(|row| {
            let id = row.get("command")?.as_str()?;
            let declaration = declarations.get(id)?;
            if row.get("args").is_some() || declaration.get("args").is_some() {
                return None;
            }
            Some(Binding {
                stroke: stroke(row)?,
                id: id.to_owned(),
                when: Condition::All(vec![
                    Condition::parse(declaration.get("enablement"),contexts)?,
                    Condition::parse(row.get("when"),contexts)?,
                ]),
            })
        })
        .collect()
}

pub struct Manifest{
    contributes: Value,
    commands: Vec<(String,String)>,
}
impl Manifest{
    pub fn from_package(package:&Package)->Option<Self>{
        if !package.enabled || package.main.is_none() || package.commands.is_empty() {return None;}
        let root=package.path.canonicalize().ok()?;
        let path=root.join("package.json").canonicalize().ok()?;
        if !path.starts_with(&root){return None;}
        let manifest=import::read(&path).ok()?;
        let mut contributes=manifest.get("contributes")?.clone();
        contributes.get("keybindings")?;
        contributes.as_object_mut()?.retain(|k,_|matches!(k.as_str(),"commands"|"keybindings"));
        Some(Self{contributes,commands:package.commands.clone()})
    }
    pub fn resolve(&self,ctx:&HashMap<String,Value>)->Vec<Binding>{
        compile_with(&self.contributes,&self.commands,ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rules(keys: Value) -> Vec<Binding> {
        compile(
            &json!({
                "commands":[{"command":"demo.greet","enablement":"editorTextFocus && !editorReadonly"},
                            {"command":"not.approved"}],
                "keybindings":keys
            }),
            &[("demo.greet".into(), "Greet".into())],
        )
    }

    #[test]
    fn language_selection_and_modifiers_are_checked_on_every_press() {
        let b = rules(json!({"command":"demo.greet","key":"ctrl+shift+g",
            "when":"(editorLangId == 'luau' || resourceLangId === lua) && !editorHasSelection"}));
        assert_eq!(b.len(), 1);
        let m = Modifiers::CTRL | Modifiers::SHIFT;
        for lang in ["lua", "luau"] {
            assert_eq!(b[0].command(Key::G, m, lang, false), Some("demo.greet"));
        }
        assert_eq!(b[0].command(Key::G, m, "rust", false), None);
        assert_eq!(b[0].command(Key::G, m, "lua", true), None);
        assert_eq!(b[0].command(Key::G, Modifiers::CTRL, "lua", false), None);
        assert_eq!(b[0].command(Key::F, m, "lua", false), None);
    }

    #[test]
    fn defaults_use_platform_override_and_respect_precedence() {
        let b = rules(
            json!([{"command":"demo.greet","key":"ctrl+a","win":"F7","linux":"F7","mac":"F7",
            "when":"editorLangId != rust && editorHasSelection || (editorLangId == rust && !terminalFocus)"}]),
        );
        assert_eq!(b.len(), 1);
        let pressed =
            |language, selected| b[0].command(Key::F7, Modifiers::NONE, language, selected);
        assert_eq!(pressed("lua", false), None);
        assert_eq!(pressed("lua", true), Some("demo.greet"));
        assert_eq!(pressed("rust", false), Some("demo.greet"));
        assert_eq!(b[0].command(Key::A, Modifiers::CTRL, "rust", false), None);
    }

    #[test]
    fn a_later_language_rule_can_override_a_default_without_ignoring_enablement() {
        let b = compile(
            &json!({
                "commands":[{"command":"demo.all"},{"command":"demo.rs","enablement":"editorHasSelection"}],
                "keybindings":[
                    {"key":"alt+g","command":"demo.all"},
                    {"key":"alt+g","command":"demo.rs","when":"editorLangId == 'rust'"}
                ]
            }),
            &[
                ("demo.all".into(), "All".into()),
                ("demo.rs".into(), "Rust".into()),
            ],
        );
        let resolve = |lang, selected| {
            b.iter()
                .find_map(|r| r.command(Key::G, Modifiers::ALT, lang, selected))
        };
        assert_eq!(resolve("rust", true), Some("demo.rs"));
        assert_eq!(resolve("rust", false), Some("demo.all"));
        assert_eq!(resolve("luau", true), Some("demo.all"));
    }

    #[test]
    fn rejects_bad_conditions_args_other_commands_and_printable_strokes() {
        for when in [
            "!unknown",
            "true || unknown",
            "editorLangId = javascript",
            "editorLangId == 'lua",
            "editorTextFocus &&",
            "(editorFocus",
            "",
            "editorLangId =~ /lua/",
            "editorLangId ==",
        ] {
            let result = rules(json!({"command":"demo.greet","key":"ctrl+g","when":when}));
            assert_eq!(result.len(), usize::from(when.is_empty()), "{when}");
        }
        assert!(
            rules(json!([
                {"key":"ctrl+g","command":"other.command"},
                {"key":"ctrl+g","command":"not.approved"},
                {"key":"ctrl+g","command":"demo.greet","args":null},
                {"key":"ctrl+k ctrl+g","command":"demo.greet"},
                {"key":"ctrl+v","command":"demo.greet"},
                {"key":"a","command":"demo.greet"},
                {"key":"shift+space","command":"demo.greet"}
            ]))
            .is_empty()
        );
    }
}
