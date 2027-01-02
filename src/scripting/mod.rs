//! Ruby scripting.
//!
//! Scripts run either in MRI embedded through `magnus` ([`embedded`], the
//! default) or in a separate `ruby` process of the user's choice
//! ([`external`]); both sit behind [`ScriptBackend`], so everything here —
//! the script registry used by the Script Manager, the hook functions the UI
//! calls (events, modifiers, status items, completion, script buffers) and
//! the handling of what scripts ask for — is shared.
//!
//! All of it runs on the GTK main thread. The public Ruby API lives in
//! `data/prelude.rb`, which builds on two primitives: `Zchat.__emit` (fire
//! and forget, handled by [`handle_emit`]) and `Zchat.__host` (queries,
//! answered by [`host_query`]). The hook functions reach the backend through
//! a thread-local, so they work while the UI's `Engine` cell is borrowed.

mod backend;
mod bus;
#[cfg(unix)]
mod embedded;
mod examples;
mod external;
mod host;
mod theme_api;

pub use backend::ScriptBackend;
pub use examples::{install_example, EXAMPLES};
pub use host::{set_host, BufferInfo, Focus, Host, HostAction, NetInfo, UserInfo};

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use serde_json::{json, Value as Json};

use backend::{EVAL_TIMEOUT, HOOK_TIMEOUT, LOAD_TIMEOUT};

use crate::event::{AppEvent, ClientCommand, NetId};
pub use bus::install_globals;
use bus::{emit_app_event, emit_command};

const PRELUDE: &str = include_str!("../../data/prelude.rb");
/// Lines kept in the script console log.
const LOG_LIMIT: usize = 1000;

thread_local! {
    static BACKEND: RefCell<Option<Rc<dyn ScriptBackend>>> = const { RefCell::new(None) };
    static SETTINGS_PATH: RefCell<String> = const { RefCell::new(String::new()) };
    static TIMERS: RefCell<HashMap<i64, glib::SourceId>> = RefCell::new(HashMap::new());
    /// Id of the timer whose block is running right now.
    static FIRING: Cell<Option<i64>> = const { Cell::new(None) };
    static LOG: RefCell<VecDeque<LogEntry>> = const { RefCell::new(VecDeque::new()) };
    static LOG_LISTENER: RefCell<Option<LogListener>> = const { RefCell::new(None) };
}

// ---- Script console log ----------------------------------------------------

/// One line of the script console (errors, `Zchat.log`, REPL results).
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub time: String,
    /// "info", "warn", "error", "input" or "result".
    pub level: String,
    pub script: String,
    pub text: String,
}

/// Called for each new console line (the open Script Manager).
pub type LogListener = Rc<dyn Fn(&LogEntry)>;

/// Append to the console log (and tell the open Script Manager).
pub fn log(level: &str, script: &str, text: &str) {
    let entry = LogEntry {
        time: chrono::Local::now().format("%H:%M:%S").to_string(),
        level: level.to_string(),
        script: script.to_string(),
        text: text.to_string(),
    };
    LOG.with(|l| {
        let mut l = l.borrow_mut();
        l.push_back(entry.clone());
        while l.len() > LOG_LIMIT {
            l.pop_front();
        }
    });
    if level == "error" {
        log::warn!("script {script}: {text}");
    }
    let listener = LOG_LISTENER.with(|l| l.borrow().clone());
    if let Some(f) = listener {
        f(&entry);
    }
}

pub fn log_entries() -> Vec<LogEntry> {
    LOG.with(|l| l.borrow().iter().cloned().collect())
}

pub fn clear_log() {
    LOG.with(|l| l.borrow_mut().clear());
}

/// Receive new log lines as they are written (`None` to stop).
pub fn set_log_listener(f: Option<LogListener>) {
    LOG_LISTENER.with(|l| *l.borrow_mut() = f);
}

// ---- What scripts ask of zchat ---------------------------------------------

fn arg_str(a: &[Json], i: usize) -> String {
    match a.get(i) {
        Some(Json::String(s)) => s.clone(),
        Some(Json::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

fn arg_opt(a: &[Json], i: usize) -> Option<String> {
    match a.get(i) {
        Some(Json::Null) | None => None,
        _ => Some(arg_str(a, i)),
    }
}

fn arg_net(a: &[Json], i: usize) -> NetId {
    a.get(i)
        .and_then(Json::as_u64)
        .and_then(|n| NetId::try_from(n).ok())
        .unwrap_or(0)
}

/// `Zchat.__emit(op, *args)`: fire-and-forget requests from Ruby.
pub(crate) fn handle_emit(op: &str, a: &[Json]) {
    match op {
        "send_raw" => emit_command(arg_net(a, 0), ClientCommand::Raw(arg_str(a, 1))),
        "print" => emit_app_event(
            arg_net(a, 0),
            AppEvent::Script {
                buffer: arg_opt(a, 1),
                text: arg_str(a, 2),
            },
        ),
        "exec" => emit_app_event(
            arg_net(a, 0),
            AppEvent::ScriptCommand {
                buffer: arg_opt(a, 1),
                line: arg_str(a, 2),
            },
        ),
        "log" => log(&arg_str(a, 0), &arg_str(a, 1), &arg_str(a, 2)),
        "timer_add" => timer_add(
            a.first().and_then(Json::as_i64).unwrap_or(0),
            a.get(1).and_then(Json::as_u64).unwrap_or(1000),
            a.get(2).and_then(Json::as_bool).unwrap_or(false),
        ),
        "timer_cancel" => timer_cancel(a.first().and_then(Json::as_i64).unwrap_or(0)),
        "act" => match parse_action(a) {
            Some(action) => host::with_host((), |h| h.act(action)),
            None => log(
                "error",
                "zchat",
                &format!("unknown action {}", arg_str(a, 0)),
            ),
        },
        other => log("error", "zchat", &format!("unknown request {other}")),
    }
}

fn parse_action(a: &[Json]) -> Option<HostAction> {
    Some(match arg_str(a, 0).as_str() {
        "switch_to" => HostAction::SwitchTo {
            net: arg_net(a, 1),
            name: arg_str(a, 2),
        },
        "open_query" => HostAction::OpenQuery {
            net: arg_net(a, 1),
            nick: arg_str(a, 2),
        },
        "create_buffer" => HostAction::CreateBuffer {
            name: arg_str(a, 1),
        },
        "close_buffer" => HostAction::CloseBuffer {
            net: arg_net(a, 1),
            name: arg_str(a, 2),
        },
        "clear_buffer" => HostAction::ClearBuffer {
            net: arg_net(a, 1),
            name: arg_str(a, 2),
        },
        "notify" => HostAction::Notify {
            title: arg_str(a, 1),
            body: arg_str(a, 2),
        },
        "clipboard" => HostAction::Clipboard(arg_str(a, 1)),
        "open_url" => HostAction::OpenUrl(arg_str(a, 1)),
        "refresh_status" => HostAction::RefreshStatus,
        "preview_sites" => HostAction::PreviewSites(a.get(1).cloned().unwrap_or_default()),
        "script_settings" => HostAction::ScriptSettings(arg_str(a, 1)),
        "popup" => HostAction::Popup {
            net: arg_net(a, 1),
            buffer: arg_str(a, 2),
            id: arg_str(a, 3),
            title: arg_str(a, 4),
            text: arg_str(a, 5),
        },
        "popup_close" => HostAction::PopupClose(arg_str(a, 1)),
        _ => return None,
    })
}

/// `Zchat.__host(name, *args)`: synchronous state queries from Ruby.
pub(crate) fn host_query(name: &str, a: &[Json]) -> Json {
    match name {
        "buffers" => Json::Array(
            host::with_host(Vec::new(), |h| h.buffers())
                .into_iter()
                .map(|b| {
                    json!({
                        "net": b.net, "network": b.network, "name": b.name, "kind": b.kind,
                        "topic": b.topic, "modes": b.modes, "unread": b.unread,
                        "highlights": b.highlights, "current": b.current,
                        "joined": b.joined, "users": b.users,
                    })
                })
                .collect(),
        ),
        "users" => {
            let (net, chan) = (arg_net(a, 0), arg_str(a, 1));
            Json::Array(
                host::with_host(Vec::new(), |h| h.users(net, &chan))
                    .into_iter()
                    .map(|u| json!({"nick": u.nick, "prefix": u.prefix, "host": u.host}))
                    .collect(),
            )
        }
        "networks" => Json::Array(
            host::with_host(Vec::new(), |h| h.networks())
                .into_iter()
                .map(|n| {
                    json!({
                        "id": n.id, "name": n.name, "nick": n.nick, "connected": n.connected,
                        "away": n.away, "usermodes": n.usermodes,
                    })
                })
                .collect(),
        ),
        "highlight" => Json::Bool(host::with_host(false, |h| {
            h.is_highlight(arg_net(a, 0), &arg_str(a, 1), &arg_str(a, 2))
        })),
        "ignored" => Json::Bool(host::with_host(false, |h| {
            h.is_ignored(arg_net(a, 0), &arg_str(a, 1), &arg_str(a, 2))
        })),
        "settings_path" => Json::String(SETTINGS_PATH.with(|p| p.borrow().clone())),
        "backend" => backend()
            .map(|b| Json::String(b.kind().into()))
            .unwrap_or(Json::Null),
        other => theme_api::query(other, a).unwrap_or(Json::Null),
    }
}

fn timer_add(id: i64, ms: u64, repeat: bool) {
    let src = glib::timeout_add_local(Duration::from_millis(ms.max(1)), move || {
        FIRING.set(Some(id));
        sync_context();
        cast("__timer_fire", vec![json!(id)]);
        FIRING.set(None);
        // Ruby cancels via timer_cancel (one-shots too, once they've run).
        let alive = TIMERS.with(|t| t.borrow().contains_key(&id));
        if repeat && alive {
            glib::ControlFlow::Continue
        } else {
            TIMERS.with(|t| t.borrow_mut().remove(&id));
            glib::ControlFlow::Break
        }
    });
    if let Some(old) = TIMERS.with(|t| t.borrow_mut().insert(id, src)) {
        old.remove();
    }
}

fn timer_cancel(id: i64) {
    let src = TIMERS.with(|t| t.borrow_mut().remove(&id));
    // A timer cancelled from its own block ends by returning Break instead.
    if let Some(src) = src {
        if FIRING.get() != Some(id) {
            src.remove();
        }
    }
}

fn clear_timers() {
    let all: Vec<glib::SourceId> =
        TIMERS.with(|t| t.borrow_mut().drain().map(|(_, s)| s).collect());
    for src in all {
        src.remove();
    }
}

// ---- Calling into Ruby -------------------------------------------------------

fn backend() -> Option<Rc<dyn ScriptBackend>> {
    BACKEND.with(|b| b.borrow().clone())
}

fn call(method: &str, args: Vec<Json>, timeout: Duration) -> Option<Json> {
    backend()?.call(method, args, timeout)
}

fn cast(method: &str, args: Vec<Json>) {
    if let Some(b) = backend() {
        b.cast(method, args);
    }
}

fn fields_json(fields: &[(&str, String)]) -> serde_json::Map<String, Json> {
    fields
        .iter()
        .map(|(k, v)| (k.to_string(), Json::String(v.clone())))
        .collect()
}

fn as_bool(v: Option<Json>) -> bool {
    matches!(v, Some(Json::Bool(true)))
}

/// Point scripts at a network/buffer before running their code.
pub fn set_context(net: NetId, network: &str, buffer: &str, nick: &str) {
    cast(
        "__set_context",
        vec![json!(buffer), json!(nick), json!(network), json!(net)],
    );
}

/// Set the context to wherever the user is (for timers and the console).
pub fn sync_context() {
    if let Some(f) = host::with_host(None, |h| h.focus()) {
        set_context(f.net, &f.network, &f.buffer, &f.nick);
    }
}

/// Set the context to `buffer` on `net`, looking the names up in the host.
fn context_for(net: NetId, buffer: &str) {
    let n = host::with_host(None, |h| h.networks().into_iter().find(|n| n.id == net));
    let (network, nick) = n.map(|n| (n.name, n.nick)).unwrap_or_default();
    set_context(net, &network, buffer, &nick);
}

/// Run the `kind` modifiers (`"input"`, `"send"`, `"display"`) over `text`.
/// Returns the (possibly rewritten) text, or `None` if a script dropped it.
/// Without scripts, or when they fail or time out, the text passes through.
pub fn modify(
    kind: &str,
    net: NetId,
    buffer: &str,
    text: &str,
    info: &[(&str, String)],
) -> Option<String> {
    if backend().is_none() {
        return Some(text.to_string());
    }
    context_for(net, buffer);
    let mut data = fields_json(info);
    data.insert("buffer".into(), json!(buffer));
    data.insert("net".into(), json!(net));
    match call(
        "__modify",
        vec![json!(kind), json!(text), Json::Object(data)],
        HOOK_TIMEOUT,
    ) {
        Some(Json::String(s)) => Some(s),
        Some(Json::Null) => None,
        _ => Some(text.to_string()),
    }
}

/// `${script:name}` status bar items: `("script:name", text)` pairs.
pub fn status_items() -> Vec<(String, String)> {
    let Some(Json::Array(items)) = call("__status_items", vec![], HOOK_TIMEOUT) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|i| {
            let i = i.as_array()?;
            Some((arg_str(i, 0), arg_str(i, 1)))
        })
        .collect()
}

/// Let scripts adjust the Tab-completion candidates for `word`.
pub fn complete(net: NetId, buffer: &str, word: &str, candidates: Vec<String>) -> Vec<String> {
    if backend().is_none() {
        return candidates;
    }
    context_for(net, buffer);
    let data = json!({"buffer": buffer, "word": word});
    match call(
        "__complete",
        vec![json!(word), json!(candidates), data],
        HOOK_TIMEOUT,
    ) {
        Some(Json::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => candidates,
    }
}

/// Input typed into a script-owned buffer. Returns true if a script took it.
pub fn buffer_input(net: NetId, buffer: &str, text: &str) -> bool {
    if net != 0 || backend().is_none() {
        return false;
    }
    context_for(net, buffer);
    as_bool(call(
        "__buffer_input",
        vec![json!(net), json!(buffer), json!(text)],
        HOOK_TIMEOUT,
    ))
}

// ---- The engine and its script registry -------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptStatus {
    Loaded,
    /// In `scripting.disabled`; not loaded.
    Disabled,
    /// Loading failed (message + start of the backtrace).
    Failed(String),
    /// Found on disk but not loaded (new, or unloaded by hand).
    Unloaded,
}

/// A script as listed in the Script Manager.
#[derive(Clone, Debug)]
pub struct ScriptInfo {
    /// File name without `.rb`; the script's identity.
    pub name: String,
    pub path: PathBuf,
    pub status: ScriptStatus,
    /// From `Zchat.register` (empty when not given).
    pub title: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// Commands it registered, e.g. "/np /slap".
    pub commands: String,
}

/// An option a script declared with `Zchat.config.declare`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptOption {
    pub key: String,
    /// "bool", "int", "float", "string" or "choice".
    pub kind: String,
    pub value: String,
    pub default: String,
    pub description: String,
    pub choices: Vec<String>,
}

struct Entry {
    name: String,
    path: PathBuf,
    status: ScriptStatus,
    /// The file as it was when it was last (tried to be) loaded.
    stamp: Option<Stamp>,
    /// Unloaded on purpose (by hand, or not autoloaded at startup): the
    /// folder watcher doesn't load it again.
    held: bool,
}

/// What a script file looked like: modified time, size and permission bits
/// (so fixing a refused script's mode retries it).
type Stamp = (std::time::SystemTime, u64, u32);

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len(), zchat::platform::mode(&m)))
}

/// What [`ScriptEngine::sync_dir`] did to a script.
#[derive(Clone, Debug, PartialEq)]
pub enum DirChange {
    /// A new file was loaded.
    Loaded(String),
    /// A changed file was reloaded.
    Reloaded(String),
    /// Its file went away, so it was unloaded.
    Unloaded(String),
    /// Loading a new or changed file failed (the error was already shown).
    Failed(String),
}

pub struct ScriptEngine {
    backend: Rc<dyn ScriptBackend>,
    scripts: Vec<Entry>,
}

/// A script's name: its file name without the extension.
pub fn script_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Refuse to run code others could have written: the script and its
/// directory must be owned by us (or root) and not group/world-writable.
#[cfg(unix)]
fn check_trusted(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { geteuid() };
    let dir = path.parent().unwrap_or(Path::new("."));
    for p in [path, dir] {
        let m = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
        if m.uid() != me && m.uid() != 0 {
            return Err(format!(
                "refusing {}: owned by another user (uid {})",
                p.display(),
                m.uid()
            ));
        }
        if m.mode() & 0o022 != 0 {
            return Err(format!(
                "refusing {}: writable by group/others (chmod go-w)",
                p.display()
            ));
        }
    }
    Ok(())
}

/// The scripts folder is in the user's profile, which others can't write to.
#[cfg(windows)]
fn check_trusted(_: &Path) -> Result<(), String> {
    Ok(())
}

/// A `*.rb` file name that isn't hidden (editors keep `.name.rb.swp`-style
/// and `.#name.rb` lock files next to the ones being edited).
pub fn is_script_file(path: &Path) -> bool {
    path.extension().is_some_and(|x| x == "rb")
        && path
            .file_name()
            .is_some_and(|n| !n.to_string_lossy().starts_with('.'))
}

fn rb_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| is_script_file(p) && p.is_file())
        .collect();
    files.sort();
    files
}

impl ScriptEngine {
    /// Start the configured backend and evaluate the prelude. Only one
    /// engine may exist at a time (the embedded VM can start only once per
    /// process).
    pub fn new(cfg: &crate::config::Scripting) -> Result<ScriptEngine, String> {
        SETTINGS_PATH.with(|p| {
            *p.borrow_mut() = crate::config::Config::config_dir()
                .join("script_settings.json")
                .display()
                .to_string()
        });
        #[cfg(unix)]
        let backend: Rc<dyn ScriptBackend> = if cfg.backend == "external" {
            external::External::start(&cfg.ruby, PRELUDE)?
        } else {
            Rc::new(embedded::Embedded::new(PRELUDE)?)
        };
        // No Ruby is linked into the Windows client.
        #[cfg(windows)]
        let backend: Rc<dyn ScriptBackend> = external::External::start(&cfg.ruby, PRELUDE)
            .map_err(|e| format!("{e}. Scripts need Ruby: install it from https://rubyinstaller.org and restart zchat"))?;
        BACKEND.with(|b| *b.borrow_mut() = Some(backend.clone()));
        Ok(ScriptEngine {
            backend,
            scripts: Vec::new(),
        })
    }

    /// "embedded" or "external".
    pub fn backend_kind(&self) -> &'static str {
        self.backend.kind()
    }

    pub fn running(&self) -> bool {
        self.backend.running()
    }

    /// Ruby version string, for banners and the Script Manager.
    pub fn ruby_version(&self) -> String {
        self.backend.ruby_description()
    }

    /// Load every `*.rb` in `dir` (sorted, so `00-foo.rb` style ordering
    /// works) except the `disabled` names. Returns how many loaded.
    pub fn load_dir(&mut self, dir: &Path, disabled: &[String]) -> usize {
        self.rescan(dir, disabled);
        let todo: Vec<PathBuf> = self
            .scripts
            .iter()
            .filter(|e| e.status != ScriptStatus::Disabled)
            .map(|e| e.path.clone())
            .collect();
        todo.iter().filter(|p| self.load_file(p).is_ok()).count()
    }

    /// Sync the registry with `dir`: new files are listed (not loaded),
    /// vanished files that aren't loaded are dropped.
    pub fn rescan(&mut self, dir: &Path, disabled: &[String]) {
        let files = rb_files(dir);
        self.scripts.retain(|e| {
            e.status == ScriptStatus::Loaded || files.contains(&e.path) || !e.path.starts_with(dir)
        });
        for f in files {
            let name = script_name(&f);
            let off = disabled.iter().any(|d| d == &name);
            match self.scripts.iter_mut().find(|e| e.name == name) {
                Some(e) => {
                    if off && e.status != ScriptStatus::Loaded {
                        e.status = ScriptStatus::Disabled;
                    } else if !off && e.status == ScriptStatus::Disabled {
                        e.status = ScriptStatus::Unloaded;
                    }
                }
                None => self.scripts.push(Entry {
                    name,
                    path: f,
                    status: if off {
                        ScriptStatus::Disabled
                    } else {
                        ScriptStatus::Unloaded
                    },
                    stamp: None,
                    held: false,
                }),
            }
        }
        self.scripts.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// Load (or reload) one script. Errors are also reported to the status
    /// buffer and the console by the prelude.
    pub fn load_file(&mut self, path: &Path) -> Result<(), String> {
        let name = script_name(path);
        let result = if !path.is_file() {
            let e = format!("{}: no such file", path.display());
            log("error", &name, &e);
            Err(e)
        } else if let Err(e) = check_trusted(path) {
            log("error", &name, &e);
            emit_app_event(
                0,
                AppEvent::Script {
                    buffer: Some("status".into()),
                    text: format!("\x0304[script {name}]\x0F {e}"),
                },
            );
            Err(e)
        } else {
            sync_context();
            match self
                .backend
                .call("__load", vec![json!(path.to_string_lossy())], LOAD_TIMEOUT)
            {
                Some(Json::Null) => Ok(()),
                Some(Json::String(e)) => Err(e),
                _ => Err("Ruby did not answer (see the console)".into()),
            }
        };
        let status = match &result {
            Ok(()) => ScriptStatus::Loaded,
            Err(e) => ScriptStatus::Failed(e.clone()),
        };
        let stamp = stamp(path);
        match self.scripts.iter_mut().find(|e| e.name == name) {
            Some(e) => {
                e.path = path.to_path_buf();
                e.status = status;
                e.stamp = stamp;
                e.held = false;
            }
            None => self.scripts.push(Entry {
                name: name.clone(),
                path: path.to_path_buf(),
                status,
                stamp,
                held: false,
            }),
        }
        if result.is_ok() {
            log("info", &name, &format!("loaded {}", path.display()));
        }
        result
    }

    /// Unload a script by name: its handlers, commands, menus, timers,
    /// buffers… are removed and its `on_unload` hooks run.
    pub fn unload(&mut self, name: &str) -> bool {
        let Some(e) = self.scripts.iter_mut().find(|e| e.name == name) else {
            return false;
        };
        self.backend
            .call("__unload", vec![json!(name)], HOOK_TIMEOUT);
        if e.status != ScriptStatus::Disabled {
            e.status = ScriptStatus::Unloaded;
        }
        e.held = true;
        log("info", name, "unloaded");
        true
    }

    /// Mark every script that isn't loaded as unloaded on purpose, so the
    /// folder watcher leaves it alone (startup without autoload).
    pub fn hold_unloaded(&mut self) {
        for e in &mut self.scripts {
            if e.status == ScriptStatus::Unloaded {
                e.held = true;
            }
        }
    }

    /// Follow `dir` after its files changed: unload scripts whose file is
    /// gone, reload loaded (or failed) scripts whose file changed, and, with
    /// `load_new`, load files nobody unloaded on purpose (new ones). Disabled
    /// scripts and scripts unloaded by hand are left alone.
    pub fn sync_dir(&mut self, dir: &Path, disabled: &[String], load_new: bool) -> Vec<DirChange> {
        let mut out = Vec::new();
        let files = rb_files(dir);
        let gone: Vec<String> = self
            .scripts
            .iter()
            .filter(|e| {
                e.status == ScriptStatus::Loaded
                    && e.path.starts_with(dir)
                    && !files.contains(&e.path)
            })
            .map(|e| e.name.clone())
            .collect();
        for name in gone {
            self.unload(&name);
            out.push(DirChange::Unloaded(name));
        }
        self.rescan(dir, disabled);
        let todo: Vec<(String, PathBuf, bool)> = self
            .scripts
            .iter()
            .filter(|e| files.contains(&e.path))
            .filter_map(|e| {
                let changed = e.stamp != stamp(&e.path);
                match e.status {
                    ScriptStatus::Loaded | ScriptStatus::Failed(_) if changed => {
                        Some((e.name.clone(), e.path.clone(), true))
                    }
                    ScriptStatus::Unloaded if load_new && !e.held => {
                        Some((e.name.clone(), e.path.clone(), false))
                    }
                    _ => None,
                }
            })
            .collect();
        for (name, path, again) in todo {
            out.push(match self.load_file(&path) {
                Ok(()) if again => DirChange::Reloaded(name),
                Ok(()) => DirChange::Loaded(name),
                Err(_) => DirChange::Failed(name),
            });
        }
        out
    }

    /// Reload a script from its file.
    pub fn reload(&mut self, name: &str) -> Result<(), String> {
        let path = self
            .path_of(name)
            .ok_or_else(|| format!("no script named {name}"))?;
        self.load_file(&path)
    }

    /// Unload everything (for `/reload`).
    pub fn unload_all(&mut self) {
        self.backend.call("__unload_all", vec![], LOAD_TIMEOUT);
        for e in &mut self.scripts {
            if e.status == ScriptStatus::Loaded {
                e.status = ScriptStatus::Unloaded;
                e.held = true;
            }
        }
    }

    pub fn path_of(&self, name: &str) -> Option<PathBuf> {
        self.scripts
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.path.clone())
    }

    /// Everything the Script Manager lists.
    pub fn scripts(&self) -> Vec<ScriptInfo> {
        self.scripts
            .iter()
            .map(|e| {
                let meta = match e.status {
                    ScriptStatus::Loaded => {
                        self.backend
                            .call("__script_meta", vec![json!(e.name)], HOOK_TIMEOUT)
                    }
                    _ => None,
                };
                let meta = match meta {
                    Some(Json::Array(a)) => a,
                    _ => Vec::new(),
                };
                ScriptInfo {
                    name: e.name.clone(),
                    path: e.path.clone(),
                    status: e.status.clone(),
                    title: arg_str(&meta, 0),
                    version: arg_str(&meta, 1),
                    author: arg_str(&meta, 2),
                    description: arg_str(&meta, 3),
                    commands: arg_str(&meta, 4),
                }
            })
            .collect()
    }

    /// Options a (loaded) script declared.
    pub fn options(&self, name: &str) -> Vec<ScriptOption> {
        let Some(Json::Array(rows)) =
            self.backend
                .call("__options", vec![json!(name)], HOOK_TIMEOUT)
        else {
            return Vec::new();
        };
        rows.iter()
            .filter_map(|r| {
                let r = r.as_array()?;
                Some(ScriptOption {
                    key: arg_str(r, 0),
                    kind: arg_str(r, 1),
                    value: arg_str(r, 2),
                    default: arg_str(r, 3),
                    description: arg_str(r, 4),
                    choices: arg_str(r, 5).lines().map(String::from).collect(),
                })
            })
            .collect()
    }

    /// Set a declared option from its string form (as edited in the UI).
    pub fn set_option(&self, name: &str, key: &str, value: &str) -> bool {
        sync_context();
        as_bool(self.backend.call(
            "__set_option",
            vec![json!(name), json!(key), json!(value)],
            HOOK_TIMEOUT,
        ))
    }

    /// Update the context scripts see: current buffer, own nick and network.
    pub fn set_context(&self, net: NetId, network: &str, buffer: &str, nick: &str) {
        set_context(net, network, buffer, nick);
    }

    /// Script-registered menu items for a context (`"nick"`, `"channel"`, …):
    /// `(id, label)` pairs; labels may contain `/` for submenus.
    pub fn menu_items(&self, context: &str) -> Vec<(i64, String)> {
        let Some(Json::Array(items)) =
            self.backend
                .call("__menu_items", vec![json!(context)], HOOK_TIMEOUT)
        else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|i| {
                let i = i.as_array()?;
                Some((i.first()?.as_i64()?, arg_str(i, 1)))
            })
            .collect()
    }

    /// Run a script menu item with the popup's context fields.
    pub fn run_menu(&self, id: i64, fields: &[(&str, String)]) {
        self.backend.call(
            "__run_menu",
            vec![json!(id), Json::Object(fields_json(fields))],
            EVAL_TIMEOUT,
        );
    }

    /// Does any loaded script have a handler for `event`?
    pub fn has_handlers(&self, event: &str) -> bool {
        as_bool(
            self.backend
                .call("__has_handlers", vec![json!(event)], HOOK_TIMEOUT),
        )
    }

    /// Fire an event at Ruby handlers. Returns true if a handler returned `:eat`.
    pub fn dispatch(&self, event: &str, fields: &[(&str, String)]) -> bool {
        as_bool(self.backend.call(
            "__dispatch",
            vec![json!(event), Json::Object(fields_json(fields))],
            HOOK_TIMEOUT,
        ))
    }

    /// Try a `/command` registered by a script. Returns true if handled.
    pub fn run_command(&self, name: &str, args: &str) -> bool {
        as_bool(self.backend.call(
            "__run_command",
            vec![json!(name), json!(args)],
            EVAL_TIMEOUT,
        ))
    }

    /// Evaluate Ruby in the console binding (locals persist between calls).
    /// Returns `(ok, inspect-of-result or error)`.
    pub fn eval_console(&self, code: &str) -> (bool, String) {
        match self.backend.call("__eval", vec![json!(code)], EVAL_TIMEOUT) {
            Some(Json::Array(a)) => (matches!(a.first(), Some(Json::Bool(true))), arg_str(&a, 1)),
            _ => (false, "Ruby did not answer (see the console)".into()),
        }
    }

    /// Evaluate arbitrary Ruby (for `/rb <code>`); returns `inspect` of the
    /// result or the error.
    pub fn eval(&self, code: &str) -> String {
        self.eval_console(code).1
    }

    /// Names and help strings of script-registered commands.
    pub fn commands(&self) -> Vec<(String, Option<String>)> {
        let Some(Json::Object(h)) = self.backend.call("commands", vec![], HOOK_TIMEOUT) else {
            return Vec::new();
        };
        let mut out: Vec<(String, Option<String>)> = h
            .into_iter()
            .map(|(k, v)| (k, v.as_str().map(String::from)))
            .collect();
        out.sort();
        out
    }
}

impl Drop for ScriptEngine {
    fn drop(&mut self) {
        BACKEND.with(|b| *b.borrow_mut() = None);
        clear_timers();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_is_bounded_and_notifies() {
        clear_log();
        let seen = Rc::new(Cell::new(0));
        let s = seen.clone();
        set_log_listener(Some(Rc::new(move |_e: &LogEntry| s.set(s.get() + 1))));
        for i in 0..(LOG_LIMIT + 5) {
            log("info", "t", &i.to_string());
        }
        set_log_listener(None);
        let entries = log_entries();
        assert_eq!(entries.len(), LOG_LIMIT);
        assert_eq!(entries[0].text, "5");
        assert_eq!(seen.get(), LOG_LIMIT + 5);
    }

    #[test]
    fn script_names_and_scan() {
        assert_eq!(script_name(Path::new("/x/00-greet.rb")), "00-greet");
        let dir = std::env::temp_dir().join(format!("zchat-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.rb"), "").unwrap();
        std::fs::write(dir.join("a.rb"), "").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        let files = rb_files(&dir);
        assert_eq!(
            files.iter().map(|p| script_name(p)).collect::<Vec<_>>(),
            ["a", "b"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_writable_scripts() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("zchat-trust-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let f = dir.join("a.rb");
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(check_trusted(&f).is_ok());
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(check_trusted(&f).unwrap_err().contains("writable"));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(check_trusted(&f).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A stand-in for Ruby: a script "loads" unless its text contains
    /// `boom`; every load and unload is recorded.
    struct FakeRuby(RefCell<Vec<String>>);

    impl backend::ScriptBackend for FakeRuby {
        fn call(&self, method: &str, args: Vec<Json>, _t: Duration) -> Option<Json> {
            let arg = args.first().and_then(|a| a.as_str()).unwrap_or("");
            let name = script_name(Path::new(arg));
            self.0.borrow_mut().push(format!("{method} {name}"));
            match method {
                "__load"
                    if std::fs::read_to_string(arg)
                        .unwrap_or_default()
                        .contains("boom") =>
                {
                    Some(json!("boom"))
                }
                _ => Some(Json::Null),
            }
        }
        fn cast(&self, _m: &str, _a: Vec<Json>) {}
        fn kind(&self) -> &'static str {
            "fake"
        }
        fn ruby_description(&self) -> String {
            String::new()
        }
    }

    #[test]
    fn follows_the_scripts_folder() {
        use DirChange::*;
        let dir = std::env::temp_dir().join(format!("zchat-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = Rc::new(FakeRuby(RefCell::new(Vec::new())));
        let mut eng = ScriptEngine {
            backend: fake.clone(),
            scripts: Vec::new(),
        };
        let off = vec!["off".to_string()];
        let write = |n: &str, body: &str| std::fs::write(dir.join(n), body).unwrap();
        write("a.rb", "1");
        write("off.rb", "1");
        assert_eq!(eng.load_dir(&dir, &off), 1);
        assert!(eng.sync_dir(&dir, &off, true).is_empty(), "nothing changed");

        // Added, edited, an editor's hidden swap file, a broken new file.
        write("b.rb", "1");
        write("a.rb", "22");
        write(".a.rb.swp.rb", "1");
        write("bad.rb", "boom");
        let mut got = eng.sync_dir(&dir, &off, true);
        got.sort_by_key(|c| format!("{c:?}"));
        assert_eq!(
            got,
            [
                Failed("bad".into()),
                Loaded("b".into()),
                Reloaded("a".into())
            ]
        );
        // The failed one is retried only once its file changes.
        assert!(eng.sync_dir(&dir, &off, true).is_empty());
        write("bad.rb", "fixed!");
        assert_eq!(eng.sync_dir(&dir, &off, true), [Reloaded("bad".into())]);

        // Unloaded by hand: an edit doesn't bring it back.
        eng.unload("b");
        write("b.rb", "333");
        assert!(eng.sync_dir(&dir, &off, true).is_empty());

        // Removed: unloaded. Disabled scripts are never touched.
        std::fs::remove_file(dir.join("a.rb")).unwrap();
        write("off.rb", "22");
        assert_eq!(eng.sync_dir(&dir, &off, true), [Unloaded("a".into())]);
        assert!(eng.path_of("a").is_none());

        // Without autoload new files are listed, not loaded.
        write("c.rb", "1");
        assert!(eng.sync_dir(&dir, &off, false).is_empty());
        assert_eq!(
            eng.scripts()
                .iter()
                .find(|s| s.name == "c")
                .map(|s| s.status.clone()),
            Some(ScriptStatus::Unloaded)
        );
        let calls = fake.0.borrow().join(", ");
        assert!(!calls.contains("off") && !calls.contains("swp"), "{calls}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hooks_are_inert_without_a_vm() {
        assert_eq!(
            modify("input", 1, "#c", "hello", &[]),
            Some("hello".to_string())
        );
        assert!(status_items().is_empty());
        assert_eq!(complete(1, "#c", "al", vec!["alice".into()]), ["alice"]);
        assert!(!buffer_input(0, "notes", "x"));
    }

    fn run_ruby_suite(file: &str) {
        let spec = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/scripting")
            .join(file);
        let out = match std::process::Command::new("ruby").arg(&spec).output() {
            Ok(o) => o,
            Err(_) => return, // no ruby installed: nothing to run
        };
        assert!(
            out.status.success(),
            "{file} failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The Ruby side of the API, run in a plain `ruby` with stubbed
    /// primitives (skipped when no `ruby` is installed).
    #[test]
    fn prelude_ruby_suite() {
        run_ruby_suite("prelude_test.rb");
    }

    /// The external backend's host script, driven over its JSON protocol.
    #[test]
    fn script_host_protocol_suite() {
        run_ruby_suite("host_test.rb");
    }

    /// Boots the embedded VM against whatever libruby this was built with
    /// (CI runs it with several distro Rubies). The VM can only start once
    /// per process, so this is the only test that boots it.
    #[cfg(unix)]
    #[test]
    fn embedded_ruby_vm_boots() {
        let cfg = crate::config::Scripting::default();
        let engine = ScriptEngine::new(&cfg).expect("prelude");
        assert_eq!(engine.backend_kind(), "embedded");
        assert!(engine.ruby_version().starts_with("ruby "));
        assert_eq!(engine.eval("1 + 1"), "2");
    }
}
