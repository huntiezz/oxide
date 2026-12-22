//! Static discovery never runs a package, build script, or package manager.
//! Only the workspace index is consulted. Dynamic tests remain runnable
//! through an explicit file or controller run.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;

pub(super) const NODE: u64 = 1;
pub(super) const RUST: u64 = 2;
const MAX_SOURCE: usize = 1024 * 1024;
const MAX_TOTAL: usize = 96 * 1024 * 1024;
const MAX_FILES: usize = 12_000;
const MAX_TOKENS: usize = 120_000;

#[derive(Clone, Debug)]
pub(super) enum Runner {
    Node,
    Cargo {
        manifest: PathBuf,
        target: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Case {
    pub key: u64,
    pub name: String,
    pub ignored: bool,
}
#[derive(Clone, Debug)]
pub(super) struct Unit {
    pub key: u64,
    pub root: PathBuf,
    pub file: PathBuf,
    pub runner: Runner,
    pub cases: Vec<Case>,
}
impl Unit {
    pub fn provider(&self) -> u64 {
        match self.runner {
            Runner::Node => NODE,
            Runner::Cargo { .. } => RUST,
        }
    }
}
#[derive(Default)]
pub(super) struct Discovery {
    pub controllers: Vec<Controller>,
    pub files: Vec<Unit>,
    pub truncated: bool,
}

pub(super) struct Scan {
    pub result: mpsc::Receiver<Discovery>,
    stop: Arc<AtomicBool>,
}
impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
pub(super) fn scan(
    ctx: &Context,
    paths: Arc<Vec<PathBuf>>,
    roots: Vec<PathBuf>,
) -> Result<Scan, String> {
    let ctx = ctx.clone();
    let (tx, result) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    thread::Builder::new()
        .name("oxide-test-index".into())
        .spawn(move || {
            let complete = discover(&paths, &roots, &cancelled);
            if !cancelled.load(Ordering::Acquire) && tx.send(complete).is_ok() {
                ctx.request_repaint();
            }
        })
        .map_err(|err| format!("Cannot start test discovery. {err}"))?;
    Ok(Scan { result, stop })
}

fn extension(path: &Path) -> &str {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}
fn script(path: &Path) -> bool {
    matches!(extension(path), "js" | "cjs" | "mjs" | "ts" | "cts" | "mts")
}
pub(super) fn likely(path: &Path) -> bool {
    if path.file_name().is_some_and(|p| p == "Cargo.toml") {
        return true;
    }
    if !script(path) {
        return false;
    }
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    stem == "test"
        || stem.starts_with("test-")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || stem.ends_with("-test")
        || stem.ends_with("_test")
        || path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|p| p == "test" || p == "tests" || p == "__tests__")
}

pub(super) fn inside(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
        && path
            .canonicalize()
            .ok()
            .zip(root.canonicalize().ok())
            .is_some_and(|(file, base)| file.starts_with(base))
}

fn read_source(path: &Path, root: &Path, remaining: &mut usize) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() as usize > MAX_SOURCE.min(*remaining) || !inside(path, root) {
        return None;
    }
    let mut source = String::new();
    fs::File::open(path)
        .ok()?
        .take((MAX_SOURCE + 1) as u64)
        .read_to_string(&mut source)
        .ok()?;
    if source.len() > MAX_SOURCE.min(*remaining) {
        return None;
    }
    *remaining -= source.len();
    Some(source)
}
fn key(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

#[derive(Clone, Debug)]
struct Found {
    name: String,
    groups: Vec<String>,
    line: usize,
    column: usize,
    ignored: bool,
}

#[derive(Debug)]
struct Token<'a> {
    value: &'a str,
    string: bool,
    line: usize,
    column: usize,
    end: usize,
}

// Strip comments and retain bracket pairs. Ignore raw Rust strings so source
// samples embedded in tests cannot create additional runnable test items.
fn lex(source: &str, rust: bool) -> Vec<Token<'_>> {
    let s = source.as_bytes();
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let (mut i, mut line, mut column) = (0, 0, 0);
    while i < s.len() && tokens.len() < MAX_TOKENS {
        let first = i;
        let byte = s[i];
        let mut emit = true;
        let mut string = false;
        if byte.is_ascii_whitespace() {
            i += 1;
            emit = false;
        } else if s[i..].starts_with(b"//") {
            i += s[i..]
                .iter()
                .position(|b| *b == b'\n')
                .unwrap_or(s.len() - i);
            emit = false;
        } else if s[i..].starts_with(b"/*") {
            i += 2;
            let mut depth = 1;
            while i < s.len() && depth > 0 {
                if s[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else if rust && s[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            emit = false;
        } else if rust
            && byte == b'r'
            && (s.get(i + 1) == Some(&b'#') || s.get(i + 1) == Some(&b'"'))
            && let Some(n) = s[i + 1..].iter().position(|b| *b != b'#')
            && s.get(i + 1 + n) == Some(&b'"')
        {
            i += 2 + n;
            while i < s.len() {
                if s[i] == b'"'
                    && s.get(i + 1..i + 1 + n)
                        .is_some_and(|tail| tail.iter().all(|b| *b == b'#'))
                {
                    i += 1 + n;
                    break;
                }
                i += 1;
            }
            emit = false;
        } else if byte == b'"'
            || (!rust && matches!(byte, b'\'' | b'`'))
            || (rust
                && byte == b'\''
                && (s.get(i + 2) == Some(&b'\'') || s.get(i + 1) == Some(&b'\\')))
        {
            i += 1;
            while i < s.len() {
                let b = s[i];
                i += 1;
                if b == byte {
                    break;
                }
                if b == b'\\' && i < s.len() {
                    i += 1;
                }
            }
            string = true;
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 128 {
            i += 1;
            while i < s.len()
                && (s[i].is_ascii_alphanumeric() || matches!(s[i], b'_' | b'$') || s[i] >= 128)
            {
                i += 1;
            }
        } else {
            i += 1;
        }
        if emit {
            let at = tokens.len();
            if matches!(byte, b'(' | b'[' | b'{') {
                stack.push(at);
            }
            if matches!(byte, b')' | b']' | b'}')
                && let Some(opener) = stack.pop()
            {
                tokens[opener].end = at;
            }
            tokens.push(Token {
                value: &source[first..i],
                line,
                column,
                string,
                end: at,
            });
        }
        for ch in source[first..i].chars() {
            if ch == '\n' {
                line += 1;
                column = 0;
            } else {
                column += ch.len_utf16();
            }
        }
    }
    tokens
}
fn value<'a>(tokens: &[Token<'a>], i: usize) -> &'a str {
    tokens.get(i).map_or("", |t| t.value)
}
fn quoted(token: &Token<'_>) -> Option<String> {
    if !token.string || token.value.len() < 2 || token.value.len() > 4096 {
        return None;
    }
    let s = token.value;
    let quote = *s.as_bytes().first()?;
    if s.as_bytes().last() != Some(&quote) {
        return None;
    }
    let inside = &s[1..s.len() - 1];
    if quote == b'`' && inside.contains("${") {
        return None;
    }
    let mut out = String::new();
    let mut chars = inside.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '\\' => '\\',
            '\'' => '\'',
            '"' => '"',
            '`' => '`',
            'u' => char::from_u32(
                u32::from_str_radix(&chars.by_ref().take(4).collect::<String>(), 16).ok()?,
            )?,
            'x' => char::from_u32(
                u32::from_str_radix(&chars.by_ref().take(2).collect::<String>(), 16).ok()?,
            )?,
            _ => return None,
        });
    }
    (!out.is_empty() && !out.contains('\0')).then_some(out)
}

fn node_tests(source: &str) -> Option<Vec<Found>> {
    if !source.contains("node:test") {
        return None;
    }
    let tokens = lex(source, false);
    let at = |i| value(&tokens, i);
    let mut imports = HashMap::<&str, bool>::new();
    for (i, t) in tokens.iter().enumerate() {
        if !matches!(t.value, "'node:test'" | "\"node:test\"") {
            continue;
        }
        let (start, end) = if i >= 2 && at(i - 1) == "from" {
            let Some(first) = (i.saturating_sub(64)..i - 1)
                .rev()
                .find(|&n| at(n) == "import")
            else {
                continue;
            };
            (first + 1, i - 1)
        } else if i >= 4 && at(i - 1) == "(" && at(i - 2) == "require" && at(i - 3) == "=" {
            let Some(first) = (i.saturating_sub(64)..i - 3)
                .rev()
                .find(|&n| matches!(at(n), "let" | "var" | "const"))
            else {
                continue;
            };
            (first + 1, i - 3)
        } else {
            continue;
        };
        if start < end && !matches!(at(start), "{" | "*") {
            imports.insert(at(start), false);
        }
        for n in start..end {
            if !matches!(at(n), "test" | "it" | "describe" | "suite" | "*") {
                continue;
            }
            let alias = if matches!(at(n + 1), "as" | ":") && n + 2 < end {
                at(n + 2)
            } else {
                at(n)
            };
            imports.insert(alias, matches!(at(n), "describe" | "suite"));
        }
    }
    if imports.is_empty() {
        return None;
    }
    let mut scopes: Vec<(usize, String)> = Vec::new();
    let mut found = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        while scopes.last().is_some_and(|(end, _)| *end < i) {
            scopes.pop();
        }
        if found.len() >= MAX_ITEMS {
            break;
        }
        if i > 0 && at(i - 1) == "." {
            continue;
        }
        let Some(mut suite) = imports.get(token.value).copied() else {
            continue;
        };
        let mut n = i + 1;
        if at(n) == "." && matches!(at(n + 1), "test" | "it" | "describe" | "suite") {
            suite = matches!(at(n + 1), "describe" | "suite");
            n += 2;
        }
        let mut ignored = false;
        if at(n) == "." && matches!(at(n + 1), "skip" | "todo" | "only") {
            ignored = at(n + 1) != "only";
            n += 2;
        }
        if at(n) != "(" || !matches!(at(n + 2), "," | ")") {
            continue;
        }
        let Some(name) = tokens.get(n + 1).and_then(quoted) else {
            continue;
        };
        if suite {
            if tokens[n].end > n && scopes.len() < 12 {
                scopes.push((tokens[n].end, clip(&name, 256)));
            }
        } else {
            found.push(Found {
                name,
                groups: scopes.iter().map(|(_, name)| name.clone()).collect(),
                line: token.line,
                column: token.column,
                ignored,
            });
        }
    }
    Some(found)
}
fn rust_tests(source: &str) -> Vec<Found> {
    if !source.contains("test") {
        return Vec::new();
    }
    let tokens = lex(source, true);
    let at = |i| value(&tokens, i);
    let mut found = Vec::new();
    let mut modules: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() && found.len() < MAX_ITEMS {
        while modules.last().is_some_and(|(end, _)| *end < i) {
            modules.pop();
        }
        if at(i) == "mod" && at(i + 2) == "{" && modules.len() < 12 {
            modules.push((tokens[i + 2].end, clip(at(i + 1), 256)));
            i += 3;
            continue;
        }
        if at(i) != "#" || at(i + 1) != "[" {
            i += 1;
            continue;
        }
        let mut test = false;
        let mut ignored = false;
        while at(i) == "#" && at(i + 1) == "[" {
            let end = tokens[i + 1].end;
            let mut j = i + 2;
            while j + 3 < end && at(j + 1) == ":" && at(j + 2) == ":" {
                j += 3;
            }
            if j < end {
                test |= at(j) == "test";
                ignored |= at(j) == "ignore";
            }
            i = end + 1;
        }
        if !test {
            continue;
        }
        if at(i) == "pub" {
            i += 1;
            if at(i) == "(" {
                i = tokens[i].end + 1;
            }
        }
        while matches!(at(i), "async" | "unsafe" | "const") {
            i += 1;
        }
        if at(i) != "fn" || at(i + 1).is_empty() {
            continue;
        }
        let token = &tokens[i];
        let name = at(i + 1);
        if name.len() < 1024 {
            found.push(Found {
                name: name.to_owned(),
                groups: modules.iter().map(|(_, name)| name.clone()).collect(),
                line: token.line,
                column: token.column,
                ignored,
            });
        }
        i += 2;
    }
    found
}

// Derive the libtest path from conventional Cargo target layouts. No metadata
// command or build script is needed to display the tree.
fn cargo_target(file: &Path, manifest: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let root = manifest.parent()?;
    let relative = file.strip_prefix(root).ok()?;
    let mut parts: Vec<String> = relative
        .components()
        .map(|p| p.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    *parts.last_mut()? = file.file_stem()?.to_string_lossy().into_owned();
    let kind = parts.remove(0);
    let target = match kind.as_str() {
        "tests" if parts.len() == 1 || parts.get(1).is_some_and(|p| p == "main") => {
            vec!["--test".into(), parts.remove(0)]
        }
        "src" if parts[0] == "bin" && parts.len() >= 2 => {
            parts.remove(0);
            vec!["--bin".into(), parts.remove(0)]
        }
        "src" if parts[0] == "main" => vec!["--bins".into()],
        "src" if root.join("src/lib.rs").is_file() => vec!["--lib".into()],
        "src" => vec!["--bins".into()],
        _ => return None,
    };
    if parts
        .last()
        .is_some_and(|s| matches!(s.as_str(), "lib" | "main" | "mod"))
    {
        parts.pop();
    }
    Some((target, parts))
}

fn provider(key: u64, label: &str) -> Controller {
    let mut profiles = vec![Profile {
        key: 1,
        label: format!("Run with {label}"),
        kind: 1,
        is_default: true,
        ..Default::default()
    }];
    if key == NODE {
        profiles.push(Profile {
            key: 3,
            label: "Run with Node.js Coverage".into(),
            kind: 3,
            is_default: true,
            ..Default::default()
        });
        profiles.push(Profile {
            key: 2,
            label: "Debug with Node.js".into(),
            kind: 2,
            is_default: true,
            ..Default::default()
        });
    }
    Controller {
        key,
        label: label.into(),
        profiles,
        can_refresh: true,
        ..Default::default()
    }
}

pub(super) fn discover(paths: &[PathBuf], roots: &[PathBuf], stop: &AtomicBool) -> Discovery {
    let mut result = Discovery::default();
    let mut modules = ModuleLinks::new();
    let mut node = provider(NODE, "Node.js");
    let mut rust = provider(RUST, "Cargo");
    let mut remaining = MAX_TOTAL;
    let mut seen_files = 0;
    let mut groups = HashSet::new();
    let mut workspace = roots.to_vec();
    workspace.sort_by_key(|r| std::cmp::Reverse(r.components().count()));
    let mut seen = HashSet::new();
    // Prioritize conventionally named cases before searching less obvious
    // modules. Reads and work are bounded even for generated repositories.
    for file in paths
        .iter()
        .filter(|file| likely(file))
        .chain(paths.iter().filter(|file| !likely(file)))
    {
        if stop.load(Ordering::Acquire) {
            return Discovery::default();
        }
        if remaining == 0
            || seen_files >= MAX_FILES
            || node.items.len() + rust.items.len() >= MAX_ITEMS
        {
            result.truncated = true;
            break;
        }
        let is_rust = extension(file) == "rs";
        if (!is_rust && !script(file)) || !seen.insert(file) {
            continue;
        }
        let Some(root) = workspace.iter().find(|root| file.starts_with(root)) else {
            continue;
        };
        if file.strip_prefix(root).ok().is_some_and(|path| {
            path.components().any(|dir| {
                matches!(
                    dir.as_os_str().to_str(),
                    Some("target" | "node_modules" | ".git" | ".venv")
                )
            })
        }) {
            continue;
        }
        seen_files += 1;
        let Some(text) = read_source(file, root, &mut remaining) else {
            continue;
        };
        let (controller, runner, prefix, tests, joiner) = if is_rust {
            linked_modules(file, &text, &mut modules);
            let tests = rust_tests(&text);
            if tests.is_empty() {
                continue;
            }
            let Some(manifest) = file
                .ancestors()
                .skip(1)
                .take_while(|p| p.starts_with(root))
                .map(|p| p.join("Cargo.toml"))
                .find(|m| m.is_file() && inside(m, root))
            else {
                continue;
            };
            let Some((target, prefix)) = cargo_target(file, &manifest) else {
                continue;
            };
            (
                &mut rust,
                Runner::Cargo { manifest, target },
                prefix,
                tests,
                "::",
            )
        } else {
            let Some(tests) = node_tests(&text) else {
                continue;
            };
            (&mut node, Runner::Node, Vec::new(), tests, " ")
        };
        let file_key = key((file, "file"));
        let fingerprint = key(&text);
        let mut unit = Unit {
            key: file_key,
            root: root.clone(),
            file: file.clone(),
            runner,
            cases: Vec::new(),
        };
        let relative = file.strip_prefix(root).unwrap_or(file);
        let desc = relative
            .parent()
            .map(|path| path.to_string_lossy().to_string())
            .filter(|s| !s.is_empty());
        controller.items.push(Item {
            key: file_key,
            fingerprint,
            label: file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: Some(file.clone()),
            description: desc,
            ..Default::default()
        });
        for (index, test) in tests.into_iter().enumerate() {
            if controller.items.len() + test.groups.len() + 1 > MAX_ITEMS {
                result.truncated = true;
                break;
            }
            let mut parent = file_key;
            let mut full = prefix.clone();
            for group in &test.groups {
                full.push(group.clone());
                let group_key = key((file, "group", &full));
                if groups.insert(group_key) {
                    controller.items.push(Item {
                        key: group_key,
                        fingerprint,
                        label: group.clone(),
                        parent: Some(parent),
                        path: Some(file.clone()),
                        line: Some(test.line),
                        ..Default::default()
                    });
                }
                parent = group_key;
            }
            full.push(test.name.clone());
            let name = full.join(joiner);
            let case_key = key((file, "test", &name, index));
            controller.items.push(Item {
                key: case_key,
                fingerprint,
                label: test.name,
                path: Some(file.clone()),
                parent: Some(parent),
                line: Some(test.line),
                column: Some(test.column),
                description: test.ignored.then(|| "Skipped".to_owned()),
                ..Default::default()
            });
            unit.cases.push(Case {
                key: case_key,
                name,
                ignored: test.ignored,
            });
        }
        result.files.push(unit);
    }
    apply_linked_modules(&mut result.files, &modules);
    for mut controller in [node, rust] {
        if !controller.items.is_empty() {
            controller.prepare();
            result.controllers.push(controller);
        }
    }
    result
}

// Resolve explicit #[path] modules as well as conventional filenames in a
// Cargo target. Links only name indexed sources, never trigger file reads.
type ModuleLinks = HashMap<PathBuf, (PathBuf, String)>;
fn linked_modules(file: &Path, source: &str, links: &mut ModuleLinks) {
    if !source.contains("path") || !source.contains("mod") {
        return;
    }
    let Some(parent) = file.parent() else { return };
    let tokens = lex(source, true);
    let at = |i| value(&tokens, i);
    for (i, t) in tokens.iter().enumerate() {
        if t.value != "#"
            || at(i + 1) != "["
            || at(i + 2) != "path"
            || at(i + 3) != "="
            || at(i + 5) != "]"
        {
            continue;
        }
        let Some(rel) = quoted(&tokens[i + 4]) else {
            continue;
        };
        if !Path::new(&rel).components().all(|part| {
            matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            continue;
        }
        let mut j = i + 6;
        while at(j) == "#" && at(j + 1) == "[" {
            j = tokens[j + 1].end + 1;
        }
        if at(j) == "pub" {
            j += 1;
            if at(j) == "(" {
                j = tokens[j].end + 1;
            }
        }
        if at(j) == "mod" && at(j + 2) == ";" && !at(j + 1).is_empty() && links.len() < MAX_FILES {
            links.insert(parent.join(rel), (file.to_owned(), clip(at(j + 1), 256)));
        }
    }
}
fn apply_linked_modules(files: &mut [Unit], links: &ModuleLinks) {
    if links.is_empty() {
        return;
    }
    for unit in files {
        let Runner::Cargo { manifest, target } = &mut unit.runner else {
            continue;
        };
        let mut current = &unit.file;
        let mut seen = HashSet::new();
        let mut suffix = Vec::new();
        while let Some((parent, part)) = links.get(current) {
            if suffix.len() >= 16 || !seen.insert(current) {
                suffix.clear();
                break;
            }
            suffix.push(part.clone());
            current = parent;
        }
        if suffix.is_empty() {
            continue;
        }
        let (Some((_, original)), Some((selected, mut updated))) = (
            cargo_target(&unit.file, manifest),
            cargo_target(current, manifest),
        ) else {
            continue;
        };
        updated.extend(suffix.into_iter().rev());
        let before = if original.is_empty() {
            String::new()
        } else {
            format!("{}::", original.join("::"))
        };
        let after = format!("{}::", updated.join("::"));
        *target = selected;
        for case in &mut unit.cases {
            if let Some(tail) = case.name.strip_prefix(&before) {
                case.name = format!("{after}{tail}");
            }
        }
    }
}
