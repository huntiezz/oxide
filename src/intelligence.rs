//! Shared workbench client for the Language Server Protocol and TypeScript's native protocol.
use super::*;
use lsp::Completion;
#[path = "completion_accept.rs"]
mod completion_accept;
pub(crate) use completion_accept::extension_completions;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// One managed service per workbench. A failed discovery stays idle until
/// the language changes or the user explicitly retries.
#[derive(Default, Clone, PartialEq, Eq)]
enum Service {
    #[default]
    None,
    TypeScript {
        restricted: bool,
    },
    Css,
    Html,
    Json,
    Rust,
    RestrictedRust,
    Luau(PathBuf),
}

impl Service {
    fn for_file(ext: &str, trusted: bool) -> Self {
        match ext {
            e if js(e) => Self::TypeScript {
                restricted: !trusted,
            },
            "css" | "less" | "scss" => Self::Css,
            "html" | "htm" => Self::Html,
            "json" | "jsonc" => Self::Json,
            "rs" if trusted => Self::Rust,
            "rs" => Self::RestrictedRust,
            _ => Self::None,
        }
    }

    fn start(&self, root: &Path, ctx: &Context, partial: bool) -> Result<Client, String> {
        let server = match self {
            Self::TypeScript { restricted } => {
                return typescript::Client::start(root, ctx, *restricted || partial)
                    .map(Client::TypeScript);
            }
            Self::Luau(dir) => {
                let (exe, args) = luau::server(dir)?;
                return Ok(Client::Luau(lsp::Client::start_luau(
                    &exe, &args, root, ctx,
                )));
            }
            Self::Rust => local_analyzer().map(|p| (p, Vec::new())),
            Self::RestrictedRust => {
                return Err(
                    "Rust · Local suggestions only. Trust this folder to enable rust-analyzer."
                        .into(),
                );
            }
            Self::Css => lsp::bundled("css"),
            Self::Html => lsp::bundled("html"),
            Self::Json => lsp::bundled("json"),
            Self::None => None,
        };
        let (exe, args) =
            server.ok_or("Local suggestions only. No installed server found for this language.")?;
        Ok(if *self == Self::Rust {
            Client::Protocol(lsp::Client::start(&exe, &args, root, ctx))
        } else {
            Client::Web(lsp::Client::start_web(&exe, &args, root, ctx))
        })
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Delay(f64),
    Loading(Receiver<Result<Client, String>>),
    // User-selected executable or explicit disconnect. Never override either.
    Manual,
}

#[derive(Default)]
pub struct Auto {
    service: Service,
    scope: Option<PathBuf>,
    // Auto-starting before project discovery finishes uses the lightweight
    // TypeScript server until the file count is known. Recheck only once.
    pending_index: bool,
    phase: Phase,
    checked: std::cell::RefCell<Option<(PathBuf, bool)>>,
}

impl Auto {
    pub(crate) fn loading(&self) -> bool {
        matches!(self.phase, Phase::Delay(_) | Phase::Loading(_))
    }
}

pub enum Client {
    Protocol(lsp::Client),
    Web(lsp::Client),
    Luau(lsp::Client),
    TypeScript(typescript::Client),
}
macro_rules! dispatch {
    ($name:ident($($arg:ident:$ty:ty),*) $(-> $ret:ty)?) => {
        pub fn $name(&mut self, $($arg:$ty),*) $(-> $ret)? {
            match self{
                Self::Protocol(client)|Self::Web(client)|Self::Luau(client)=>client.$name($($arg),*),
                Self::TypeScript(client)=>client.$name($($arg),*),
            }
        }
    };
}
impl Client {
    dispatch!(sync(path: &Path, language: &str, text: &str));
    dispatch!(close(path: &Path));
    dispatch!(complete(path: &Path, line: usize, column: usize, revision: u64));
    dispatch!(resolve(path: &Path, request: lsp::completion::Resolver));
    dispatch!(semantic(path: &Path, request: crate::semantic::Request));
    dispatch!(annotations(path: &Path, request: crate::annotations::Request));
    dispatch!(highlights(path: &Path, request: crate::document_highlights::Request));
    dispatch!(signature(path: &Path, line: usize, column: usize, ticket: u64));
    dispatch!(hover(path: &Path, line: usize, column: usize));
    dispatch!(definition(path: &Path, line: usize, column: usize));
    dispatch!(format(path: &Path, tab: usize, spaces: bool));
    dispatch!(provider(path: &Path, request: lsp::ProviderRequest));
    dispatch!(poll()->Vec<lsp::Event>);
}
pub fn js(ext: &str) -> bool {
    matches!(
        ext,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts"
    )
}
pub fn matches(client: &Client, active: &str, ext: &str) -> bool {
    active == ext
        || matches!(client, Client::TypeScript(_)) && js(ext)
        || matches!(client, Client::Luau(_)) && luau::supports(ext)
        || matches!(client, Client::Web(_))
            && Service::for_file(active, false) == Service::for_file(ext, false)
}
impl Language {
    pub fn supports(&self, ext: &str) -> bool {
        self.client
            .as_ref()
            .is_some_and(|c| matches(c, &self.ext, ext))
    }
}
fn local_analyzer() -> Option<PathBuf> {
    // Use real toolchain binaries, never rustup proxies which could install
    // a toolchain named in a project's rust-toolchain.toml.
    let target = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else if cfg!(windows) {
        if cfg!(target_env = "gnu") {
            "pc-windows-gnu"
        } else {
            "pc-windows-msvc"
        }
    } else if cfg!(target_env = "musl") {
        "unknown-linux-musl"
    } else {
        "unknown-linux-gnu"
    };
    let server = format!(
        "toolchains/stable-{}-{target}/bin/rust-analyzer{}",
        std::env::consts::ARCH,
        std::env::consts::EXE_SUFFIX
    );
    let built = option_env!("RUSTUP_HOME").map(PathBuf::from);
    let configured = std::env::var_os("RUSTUP_HOME").map(PathBuf::from);
    let user = std::env::home_dir().map(|p| p.join(".rustup"));
    let rustup = [configured, built, user]
        .into_iter()
        .flatten()
        .find_map(|base| lsp::installed_file(&base, &server));
    #[cfg(not(windows))]
    let rustup = rustup.or_else(|| {
        ["/opt/homebrew", "/usr/local", "/usr"]
            .into_iter()
            .find_map(|base| lsp::installed_file(Path::new(base), "bin/rust-analyzer"))
    });
    rustup
}
pub fn snippet_item((label, detail, insert): (String, String, String)) -> Completion {
    Completion {
        label,
        detail,
        insert,
        kind: 15,
        documentation: String::new(),
        snippet: true,
        edit: None,
    }
}

// Work directly on the open buffer in restricted mode. Only turn simple
// declarations into call snippets; more complex patterns stay word matches.
fn rust_functions(d: &Doc, head: usize, prefix: &str, list: &mut Vec<Completion>) {
    let rope = &d.b.rope;
    let text = rope
        .slice(head.saturating_sub(24_000)..(head + 8_000).min(rope.len_chars()))
        .to_string();
    let add_parentheses = rope.get_char(head) != Some('(');
    let identifier = |s: &str| !s.is_empty() && s.chars().all(|c| c == '_' || c.is_alphanumeric());
    let mut previous = "";
    for line in text.lines() {
        let docs = previous;
        previous = line.trim();
        if line.len() > 512 || !line.contains(prefix) {
            continue;
        }
        let Some((before, decl)) = line.split_once("fn ") else {
            continue;
        };
        if !before
            .split_whitespace()
            .all(|s| matches!(s, "pub" | "pub(crate)" | "unsafe" | "async" | "const"))
        {
            continue;
        }
        let Some((name, rest)) = decl.split_once('(') else {
            continue;
        };
        if !name.starts_with(prefix) || !identifier(name) || list.iter().any(|i| i.label == name) {
            continue;
        }
        let Some((args, _)) = rest.split_once(')') else {
            continue;
        };
        let fields = args
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .enumerate()
            .map(|(i, param)| {
                let arg = param.split_once(':')?.0.trim();
                let arg = arg.strip_prefix("mut ").unwrap_or(arg);
                (identifier(arg) && arg != "self").then(|| format!("${{{}:{arg}}}", i + 1))
            })
            .collect::<Option<Vec<_>>>();
        let Some(fields) = fields else {
            continue;
        };
        let signature = decl.split(['{', ';']).next().unwrap_or(decl).trim();
        list.push(Completion {
            label: name.into(),
            detail: format!("fn {signature}"),
            kind: 3,
            insert: if add_parentheses {
                format!("{name}({})$0", fields.join(", "))
            } else {
                name.into()
            },
            documentation: docs.strip_prefix("///").unwrap_or_default().trim().into(),
            snippet: add_parentheses,
            edit: None,
        });
        if list.len() >= 32 {
            break;
        }
    }
}
pub(crate) fn keywords(ext: &str) -> &'static str {
    match ext {
        "rs" | "rust" => {
            "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while"
        }
        "py" | "pyi" | "python" => {
            "and as assert async await break case class continue def del elif else except False finally for from global if import in is lambda match None nonlocal not or pass raise return True try while with yield"
        }
        "go" => {
            "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var"
        }
        "r" | "R" => "break else FALSE for function if in Inf NA NaN next NULL repeat TRUE while",
        "jl" | "julia" => {
            "abstract baremodule begin break catch const continue do else elseif end export false finally for function global if import let local macro module mutable primitive quote return struct true try type using where while"
        }
        "sql" => {
            "add all alter and as asc avg begin between by case cast check column commit constraint count create cross database default delete desc distinct drop else end except exists false fetch foreign from full grant group having in index inner insert intersect into is join key left like limit max min not null offset on or order outer over partition primary recursive references returning right rollback row rows select set sum table then transaction true union unique update values view when where window with"
        }
        "lua" => {
            "and break do else elseif end false for function goto if in local nil not or repeat return then true until while"
        }
        "luau" => {
            "and break continue do else elseif end export false for function if in local nil not or repeat return then true type until while"
        }
        "c" | "h" => {
            "auto break case char const continue default do double else enum extern float for goto if inline int long register restrict return short signed sizeof static struct switch typedef union unsigned void volatile while"
        }
        "cpp" | "cc" | "cxx" | "hpp" | "hxx" => {
            "alignas alignof auto bool break case catch char class concept const constexpr consteval constinit const_cast continue co_await co_return co_yield decltype default delete do double dynamic_cast else enum explicit export extern false float for friend goto if inline int long mutable namespace new noexcept nullptr operator override private protected public register reinterpret_cast requires return short signed sizeof static static_assert static_cast struct switch template this thread_local throw true try typedef typeid typename union unsigned using virtual void volatile while"
        }
        "java" => {
            "abstract assert boolean break byte case catch char class const continue default do double else enum extends false final finally float for if implements import instanceof int interface long native new null package private protected public record return short static strictfp super switch synchronized this throw throws transient true try var void volatile while yield"
        }
        "cs" | "csharp" => {
            "abstract as async await base bool break byte case catch char checked class const continue decimal default delegate do double else enum event explicit extern false finally fixed float for foreach get if implicit in int interface internal is lock long namespace new null object operator out override params private protected public readonly record ref return sealed set short static string struct switch this throw true try typeof uint ulong unchecked unsafe using var virtual void while yield"
        }
        "rb" | "ruby" => {
            "alias and begin break case class def defined do else elsif end ensure false for if in module next nil not or redo rescue retry return self super then true undef unless until when while yield"
        }
        "sh" | "bash" | "zsh" => {
            "case do done elif else esac fi for function if in select then time until while"
        }
        "ps1" | "powershell" => {
            "begin break catch class continue data do dynamicparam else elseif end enum exit filter finally for foreach function if in param process return switch throw trap try until while"
        }
        "json" | "jsonc" | "yaml" | "yml" => "false null true",
        e if js(e) || matches!(e, "javascript" | "typescript") => {
            "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function if implements import in instanceof interface let new null of private protected public readonly return static super switch this throw true try type typeof undefined var void while yield"
        }
        _ => "",
    }
}

pub fn local_items(d: &Doc, head: usize, prefix: &str) -> Vec<Completion> {
    let mut list = Vec::new();
    if !prefix.is_empty() {
        let sql = d.ext == "sql";
        let uppercase = sql && prefix.as_bytes()[0].is_ascii_uppercase();
        for word in keywords(&d.ext).split_whitespace().filter(|s| {
            s.len() > prefix.len()
                && if sql {
                    s.get(..prefix.len())
                        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
                } else {
                    s.starts_with(prefix)
                }
        }) {
            let upper;
            let label = if uppercase {
                upper = word.to_ascii_uppercase();
                upper.as_str()
            } else {
                word
            };
            list.push(Completion {
                label: label.into(),
                detail: "keyword".into(),
                kind: 14,
                insert: label.into(),
                snippet: false,
                edit: None,
                documentation: String::new(),
            });
        }
        list.extend(
            snippet::suggestions(&d.ext, prefix)
                .into_iter()
                .map(snippet_item),
        );
        if d.ext == "rs" {
            rust_functions(d, head, prefix, &mut list);
        }
    }
    for w in syntax::completions(&d.b.rope, head, prefix) {
        if list.iter().any(|i| i.label == w) {
            continue;
        }
        list.push(Completion {
            label: w.clone(),
            detail: String::new(),
            kind: 1,
            insert: w,
            snippet: false,
            edit: None,
            documentation: String::new(),
        });
    }
    list
}
impl App {
    pub(crate) fn trusted_file(&self) -> bool {
        if !self.trusted || self.doc().binary.is_some() {
            return false;
        }
        let Some(path) = self.doc().path.as_ref() else {
            return false;
        };
        // A linked file may be outside the trusted folder. Check on tab
        // changes, keeping filesystem I/O off the per-frame typing path.
        let mut checked = self.language.auto.checked.borrow_mut();
        if let Some((previous, allowed)) = checked.as_ref()
            && previous == path
        {
            return *allowed;
        }
        let allowed = path.is_file() && self.project.contains(path);
        *checked = Some((path.clone(), allowed));
        allowed
    }

    pub fn lightweight_ts(&self) -> bool {
        !self.trusted_file()
            || self.ts_partial.unwrap_or_else(|| {
                self.project.indexing
                    || self.project.files.len() >= 5000
                        && self
                            .project
                            .files
                            .iter()
                            .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(js))
                            .nth(4999)
                            .is_some()
            })
    }
    pub(crate) fn language_root(&self) -> &Path {
        // Multi-root scopes are chosen lexically only after trusted_file
        // validates the canonical path on activation.
        if self.project.folders().len() > 1
            && self.trusted_file()
            && let Some(file) = &self.doc().path
            && let Some(folder) = self
                .project
                .folders()
                .iter()
                .filter(|f| file.starts_with(&f.path))
                .max_by_key(|f| f.path.as_os_str().len())
        {
            return &folder.path;
        }
        &self.project.root
    }
    pub fn reset_tools(&mut self) {
        let path = std::mem::take(&mut self.language.path);
        let args = std::mem::take(&mut self.language.args);
        self.language = Language {
            path,
            args,
            ..Default::default()
        };
    }

    pub fn manual_tools(&mut self) {
        self.reset_tools();
        self.language.auto.scope = Some(self.language_root().to_owned());
        self.language.auto.phase = Phase::Manual;
    }

    /// The active tab may change after the start-of-frame service selection
    /// (for example via Go to Definition). Check again before sending text.
    pub(crate) fn retain_language_scope(&mut self) {
        if self.language.client.is_none() {
            return;
        }
        let auto = &self.language.auto;
        let wrong_root = auto
            .scope
            .as_deref()
            .is_some_and(|p| p != self.language_root());
        let requires_trust = matches!(
            auto.service,
            Service::None
                | Service::Rust
                | Service::Luau(_)
                | Service::TypeScript { restricted: false }
        );
        if wrong_root || (requires_trust && self.doc().path.is_some() && !self.trusted_file()) {
            let manual = matches!(auto.phase, Phase::Manual);
            if manual {
                self.disconnect_tools();
            } else {
                self.reset_tools();
            }
        }
    }

    pub(crate) fn queue_manual_completion(&mut self, ctx: &Context) {
        if !self.language.auto.loading() {
            return;
        }
        let d = self.doc();
        if d.path.is_none() || d.b.cursors.len() != 1 {
            return;
        }
        let at = ctx.input(|i| i.time);
        self.language.pending = Some((self.current(), d.b.revision, d.b.primary().head, at));
        ctx.request_repaint();
    }

    pub fn disconnect_tools(&mut self) {
        self.manual_tools();
        self.suggest = Default::default();
    }

    fn attach_tools(&mut self, ctx: &Context, client: Client) {
        self.language.auto.scope = Some(self.language_root().to_owned());
        self.language.ext = self.doc().ext.clone();
        self.language.client = Some(client);
        self.language.status = "Starting IntelliSense…".into();
        self.sync_language(ctx, true);
    }

    fn active_service(&self) -> Service {
        // A byte viewer may be showing any extension, including .ts or .rs.
        // Never start language tools on its empty backing buffer.
        if self.doc().binary.is_some() {
            return Service::None;
        }
        let ext = &self.doc().ext;
        if luau::supports(ext) {
            return if self.has_folder && self.trusted_file() {
                self.extensions
                    .enabled_dir(luau::ID)
                    .map_or(Service::None, Service::Luau)
            } else {
                Service::None
            };
        }
        Service::for_file(ext, self.trusted_file())
    }

    pub fn start_tools(&mut self, ctx: &Context) {
        if self.doc().path.is_none() {
            self.notice("Save the current file before starting IntelliSense.");
            return;
        }
        let service = self.active_service();
        if service == Service::None && luau::supports(&self.doc().ext) {
            self.notice("Enable Luau LSP in Extensions and open a file inside a trusted folder.");
            return;
        }
        let partial = matches!(service, Service::TypeScript { .. }) && self.lightweight_ts();
        match service.start(self.language_root(), ctx, partial) {
            Ok(client) => {
                self.reset_tools();
                self.language.auto.pending_index =
                    matches!(service, Service::TypeScript { restricted: false })
                        && partial
                        && self.project.indexing
                        && self.ts_partial.is_none();
                self.language.auto.service = service;
                if !self.prefs.auto_tools {
                    self.language.auto.phase = Phase::Manual;
                }
                self.attach_tools(ctx, client);
            }
            Err(message) => self.notice(message),
        }
    }

    pub fn autostart(&mut self, ctx: &Context) {
        if !self.prefs.auto_tools
            || self.bench.is_some()
            || matches!(self.language.auto.phase, Phase::Manual)
        {
            self.retain_language_scope();
            // A manually started Luau adapter has the same scope as an
            // automatically started one, even with automatic startup off.
            if matches!(self.language.auto.service, Service::Luau(_))
                && self.active_service() != self.language.auto.service
            {
                self.reset_tools();
            }
            return;
        }
        let doc = self.doc();
        let service = if doc.path.is_some() && doc.b.rope.len_bytes() <= 2 * 1024 * 1024 {
            self.active_service()
        } else {
            Service::None
        };
        let now = ctx.input(|i| i.time);
        let upgrade = self.language.auto.pending_index && !self.project.indexing;
        if upgrade {
            self.language.auto.pending_index = false;
        }
        let restart = upgrade
            && matches!(service, Service::TypeScript { restricted: false })
            && !self.lightweight_ts();
        if restart
            || service != self.language.auto.service
            || self
                .language
                .auto
                .scope
                .as_deref()
                .is_some_and(|p| p != self.language_root())
        {
            // Preserve a request typed during project discovery. Other root,
            // trust and language changes still invalidate all pending work.
            let replay = if restart {
                self.language.pending.or_else(|| {
                    let origin = self.suggest.origin?;
                    (Some(origin) == self.language.requested)
                        .then_some((origin.0, origin.1, origin.2, now))
                })
            } else {
                None
            };
            let rehint = restart && self.language.hints.is_active();
            self.reset_tools();
            self.language.pending = replay;
            if rehint {
                self.queue_hints(ctx, 0.);
            }
            self.language.auto.service = service.clone();
            self.language.auto.scope = Some(self.language_root().to_owned());
            match service {
                Service::None => return,
                Service::RestrictedRust => {
                    self.language.status =
                        "Rust · Local suggestions only. Trust this folder to enable rust-analyzer."
                            .into();
                    return;
                }
                _ => {}
            }
            self.language.auto.phase = Phase::Delay(now + 0.15);
            self.language.status = "Starting IntelliSense…".into();
        }
        match &self.language.auto.phase {
            Phase::Idle | Phase::Manual => {}
            Phase::Delay(at) if now < *at => {
                ctx.request_repaint_after(Duration::from_secs_f64(*at - now))
            }
            Phase::Delay(_) => {
                let partial =
                    matches!(service, Service::TypeScript { .. }) && self.lightweight_ts();
                self.language.auto.pending_index =
                    matches!(service, Service::TypeScript { restricted: false })
                        && partial
                        && self.project.indexing
                        && self.ts_partial.is_none();
                let root = self.language_root().to_owned();
                let context = ctx.clone();
                let (out, rx) = mpsc::channel();
                self.language.auto.phase = Phase::Loading(rx);
                std::thread::spawn(move || {
                    // Dropping the receiver on a subsequent tab switch also
                    // drops any late client, sending its worker a stop request.
                    let _ = out.send(service.start(&root, &context, partial));
                    context.request_repaint();
                });
            }
            Phase::Loading(rx) => {
                let result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => Err("IntelliSense startup failed.".into()),
                };
                self.language.auto.phase = Phase::Idle;
                match result {
                    Ok(client) => self.attach_tools(ctx, client),
                    Err(error) => {
                        self.language.pending = None;
                        self.language.status = error;
                    }
                }
            }
        }
    }
    pub fn defer_completion(&mut self, now: f64, ctx: &Context) {
        self.language.pending = None;
        let d = self.doc();
        if (!self.extensions.running()
            && !self.language.supports(&d.ext)
            && !self.language.auto.loading())
            || d.path.is_none()
            || d.b.rope.len_bytes() > 2 * 1024 * 1024
            || d.b.cursors.len() != 1
        {
            return;
        }
        let h = d.b.primary().head;
        if h == 0 {
            return;
        }
        let ch = d.b.rope.char(h - 1);
        if matches!(ch, '(' | ',') {
            self.queue_hints(ctx, 0.045);
            return;
        }
        if !matches!(ch, '.' | ':' | '_' | '$' | '<' | '"' | '#') && !ch.is_alphanumeric() {
            return;
        }
        self.language.pending = Some((self.current(), d.b.revision, h, now + 0.065));
        ctx.request_repaint_after(Duration::from_millis(67));
    }
    pub fn autocomplete(&mut self, ctx: &Context) {
        self.update_hints(ctx);
        if self.language.auto.loading() {
            return;
        }
        let Some((ix, revision, head, at)) = self.language.pending else {
            return;
        };
        let now = ctx.input(|i| i.time);
        if now < at {
            ctx.request_repaint_after(Duration::from_secs_f64(at - now));
            return;
        }
        self.language.pending = None;
        let d = self.doc();
        if (ix, revision, head) != (self.current(), d.b.revision, d.b.primary().head)
            || self.multiple.is_some()
            || self.palette.is_some()
            || ctx.wants_keyboard_input()
        {
            return;
        }
        let Some(path) = d.path.clone() else { return };
        let (r, c) = d.b.row_col(head);
        self.sync_language(ctx, true);
        if self.extension_provider("complete", head) {
            self.suggest.origin = Some((ix, revision, head));
        }
        if !self.language.supports(&self.doc().ext) {
            return;
        }
        let Some(client) = &mut self.language.client else {
            return;
        };
        self.suggest.origin = Some((ix, revision, head));
        self.language.requested = self.suggest.origin;
        self.language.waiting = Some(Instant::now());
        client.complete(&path, r, c, revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_requires_an_enabled_package_and_a_file_in_the_trusted_root() {
        let project = tempfile::tempdir().unwrap();
        let extension = tempfile::tempdir().unwrap();
        fs::write(
            extension.path().join("package.json"),
            r#"{
            "publisher":"JohnnyMorganz", "name":"luau-lsp", "version":"1.0.0"
        }"#,
        )
        .unwrap();
        let package = packages::Package::parse(extension.path(), false).unwrap();
        let file = project.path().join("example.luau");
        let other = project.path().join("module.lua");
        let outside = extension.path().join("outside.luau");
        for path in [&file, &other, &outside] {
            fs::write(path, "local test = 1").unwrap();
        }
        let mut app = App::new(
            &Context::default(),
            project.path().to_owned(),
            vec![file],
            None,
        );
        app.extensions.packages = vec![package];
        app.trusted = true;
        assert!(app.active_service() == Service::None);
        app.trusted = false;
        app.extensions.packages[0].enabled = true;
        assert!(app.active_service() == Service::None);
        app.trusted = true;
        let expected = Service::Luau(extension.path().to_owned());
        assert!(app.active_service() == expected);
        app.open(other);
        assert!(app.active_service() == expected);
        app.open(outside);
        assert!(app.active_service() == Service::None);
        assert!(app.language.client.is_none());
    }
}
