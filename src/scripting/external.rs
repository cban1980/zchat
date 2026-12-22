//! The external backend: scripts run in a separate `ruby` process.
//!
//! zchat starts `scripting.ruby` (any command line — `ruby`,
//! `~/.rbenv/versions/3.2.4/bin/ruby`, `mise exec ruby@3.3 -- ruby`…) with
//! `data/script_host.rb`, which loads the same prelude and talks
//! line-delimited JSON over stdin/stdout:
//!
//! ```text
//! zchat → ruby  {"t":"call","id":7,"m":"__dispatch","a":["privmsg",{…}]}
//!               {"t":"cast","m":"__set_context","a":[…]}
//!               {"t":"res","id":3,"v":[…]}            (answer to a query)
//! ruby → zchat  {"t":"hello","ruby":"ruby 3.3.6 …"}
//!               {"t":"ret","id":7,"v":false}           (or "err":"…")
//!               {"t":"emit","op":"print","a":[…]}
//!               {"t":"query","id":3,"m":"buffers","a":[]}
//! ```
//!
//! Calls wait at most their timeout; a call that times out leaves the
//! process "busy" (later calls are skipped, so a hung script can't freeze
//! the UI) and if it stays busy it is killed. A process that exits is
//! restarted with backoff and the scripts that were loaded are reloaded.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gtk::glib;
use serde_json::{json, Value as Json};

use super::backend::ScriptBackend;

const HOST_RB: &str = include_str!("../../data/script_host.rb");
/// A call that timed out may finish late; after this long it counts as hung.
const HUNG_AFTER: Duration = Duration::from_secs(5);
const BACKOFF: [u64; 6] = [1, 2, 5, 10, 30, 60];

enum Msg {
    Out(u64, String),
    Err(u64, String),
    Eof(u64),
}

enum Got {
    Nothing,
    Ret(Option<Json>),
}

pub struct External {
    cmd: String,
    prelude: String,
    tx: mpsc::Sender<Msg>,
    rx: RefCell<mpsc::Receiver<Msg>>,
    stdin: RefCell<Option<mpsc::Sender<String>>>,
    child: RefCell<Option<Child>>,
    gen: Cell<u64>,
    alive: Cell<bool>,
    next_id: Cell<u64>,
    /// A call that timed out: (id, when).
    late: Cell<Option<(u64, Instant)>>,
    ruby: RefCell<String>,
    started: Cell<Instant>,
    failures: Cell<u32>,
    /// Last stderr lines, for start-up errors.
    stderr_tail: RefCell<Vec<String>>,
    /// Loaded script paths, reloaded after a restart.
    loaded: RefCell<Vec<String>>,
    me: RefCell<Weak<External>>,
}

/// Expand a leading `~/` in the interpreter command.
fn expand_cmd(cmd: &str) -> String {
    let cmd = cmd.trim();
    match cmd.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()
            .map(|h| format!("{}/{rest}", h.display()))
            .unwrap_or_else(|| cmd.to_string()),
        None if cmd.is_empty() => "ruby".into(),
        None => cmd.to_string(),
    }
}

/// A private (0700) directory for the host script.
fn runtime_dir() -> Result<PathBuf, String> {
    let d = glib::user_runtime_dir().join("zchat");
    let err = |e: std::io::Error| format!("{}: {e}", d.display());
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        b.mode(0o700);
        b.create(&d).map_err(err)?;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    #[cfg(not(unix))]
    b.create(&d).map_err(err)?;
    Ok(d)
}

/// Write a file only we can read or replace (0600, fresh inode).
fn write_private(path: &std::path::Path, body: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
        .and_then(|mut f| f.write_all(body.as_bytes()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

impl External {
    /// Start the interpreter and wait (up to 15 s) for it to report in.
    pub fn start(cmd: &str, prelude: &str) -> Result<Rc<External>, String> {
        let (tx, rx) = mpsc::channel();
        let ext = Rc::new(External {
            cmd: expand_cmd(cmd),
            prelude: prelude.to_string(),
            tx,
            rx: RefCell::new(rx),
            stdin: RefCell::new(None),
            child: RefCell::new(None),
            gen: Cell::new(0),
            alive: Cell::new(false),
            next_id: Cell::new(1),
            late: Cell::new(None),
            ruby: RefCell::new(String::new()),
            started: Cell::new(Instant::now()),
            failures: Cell::new(0),
            stderr_tail: RefCell::new(Vec::new()),
            loaded: RefCell::new(Vec::new()),
            me: RefCell::new(Weak::new()),
        });
        *ext.me.borrow_mut() = Rc::downgrade(&ext);
        ext.spawn()?;
        ext.wait_hello(Duration::from_secs(15))?;
        // Drain asynchronous output (emits from timers, threads, stderr).
        let weak = Rc::downgrade(&ext);
        glib::timeout_add_local(Duration::from_millis(30), move || match weak.upgrade() {
            Some(e) => {
                e.poll();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        Ok(ext)
    }

    fn spawn(&self) -> Result<(), String> {
        let dir = runtime_dir()?;
        let host = dir.join("script_host.rb");
        let prelude = dir.join("prelude.rb");
        write_private(&host, HOST_RB)?;
        write_private(&prelude, &self.prelude)?;
        let mut child = Command::new("sh")
            .arg("-c")
            // `env` so the command may start with VAR=value assignments.
            .arg(format!("exec env {} \"$@\"", self.cmd))
            .arg("zchat-ruby")
            .arg(&host)
            .arg(&prelude)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start `{}`: {e}", self.cmd))?;
        let gen = self.gen.get() + 1;
        self.gen.set(gen);

        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let mut stdin = child.stdin.take().expect("piped stdin");
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(Msg::Out(gen, line)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::Eof(gen));
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if tx.send(Msg::Err(gen, line)).is_err() {
                    return;
                }
            }
        });
        // A separate writer so a stuck child (full pipe) can't block the UI.
        let (in_tx, in_rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in in_rx {
                if stdin
                    .write_all(line.as_bytes())
                    .and_then(|_| stdin.write_all(b"\n"))
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        *self.stdin.borrow_mut() = Some(in_tx);
        *self.child.borrow_mut() = Some(child);
        self.stderr_tail.borrow_mut().clear();
        self.alive.set(true);
        self.late.set(None);
        self.started.set(Instant::now());
        Ok(())
    }

    fn wait_hello(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        while self.ruby.borrow().is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            let msg = self.rx.borrow().recv_timeout(left);
            match msg {
                Ok(Msg::Eof(g)) if g == self.gen.get() => {
                    self.alive.set(false);
                    let status = self.reap();
                    let tail = self.stderr_tail.borrow().join("\n");
                    return Err(format!("`{}` exited ({status}): {tail}", self.cmd));
                }
                Ok(m) => {
                    self.handle(m, None);
                }
                Err(_) => {
                    self.kill();
                    return Err(format!("`{}` did not start within {timeout:?}", self.cmd));
                }
            }
        }
        Ok(())
    }

    fn send(&self, msg: Json) {
        if let Some(tx) = self.stdin.borrow().as_ref() {
            let _ = tx.send(msg.to_string());
        }
    }

    fn kill(&self) {
        self.alive.set(false);
        if let Some(c) = self.child.borrow_mut().as_mut() {
            let _ = c.kill();
        }
    }

    fn reap(&self) -> String {
        *self.stdin.borrow_mut() = None;
        match self.child.borrow_mut().take() {
            Some(mut c) => match c.wait() {
                Ok(s) => s.to_string(),
                Err(e) => e.to_string(),
            },
            None => "gone".into(),
        }
    }

    fn poll(&self) {
        loop {
            let msg = self.rx.borrow().try_recv();
            match msg {
                Ok(m) => {
                    self.handle(m, None);
                }
                Err(_) => break,
            }
        }
    }

    fn handle(&self, msg: Msg, waiting: Option<u64>) -> Got {
        let gen = self.gen.get();
        match msg {
            Msg::Out(g, line) if g == gen => {
                let Ok(v) = serde_json::from_str::<Json>(&line) else {
                    super::log("warn", "ruby", &line);
                    return Got::Nothing;
                };
                let args = |k: &str| {
                    v.get(k)
                        .and_then(Json::as_array)
                        .cloned()
                        .unwrap_or_default()
                };
                let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
                match s("t").as_str() {
                    "hello" => {
                        *self.ruby.borrow_mut() = s("ruby");
                        super::log("info", "zchat", &format!("external Ruby: {}", s("ruby")));
                    }
                    "emit" => super::handle_emit(&s("op"), &args("a")),
                    "query" => {
                        let r = super::host_query(&s("m"), &args("a"));
                        self.send(json!({"t": "res", "id": v.get("id"), "v": r}));
                    }
                    "ret" => {
                        let id = v.get("id").and_then(Json::as_u64);
                        if let Some(e) = v.get("err").and_then(Json::as_str) {
                            super::log("error", "zchat", e);
                        }
                        if id.is_some() && id == waiting {
                            let out = match v.get("err") {
                                Some(_) => None,
                                None => Some(v.get("v").cloned().unwrap_or(Json::Null)),
                            };
                            return Got::Ret(out);
                        }
                        if let (Some(id), Some((late, _))) = (id, self.late.get()) {
                            if id == late {
                                self.late.set(None);
                            }
                        }
                    }
                    other => super::log("warn", "zchat", &format!("unknown message {other}")),
                }
            }
            Msg::Err(g, line) if g == gen => {
                let mut tail = self.stderr_tail.borrow_mut();
                tail.push(line.clone());
                if tail.len() > 20 {
                    tail.remove(0);
                }
                drop(tail);
                super::log("info", "stdout", &line);
            }
            Msg::Eof(g) if g == gen => self.crashed(),
            _ => {} // from an earlier process
        }
        Got::Nothing
    }

    fn crashed(&self) {
        self.alive.set(false);
        let status = self.reap();
        let lived = self.started.get().elapsed();
        let n = if lived > Duration::from_secs(60) {
            0
        } else {
            self.failures.get()
        };
        self.failures.set(n + 1);
        let delay = BACKOFF[(n as usize).min(BACKOFF.len() - 1)];
        let msg = format!(
            "external Ruby `{}` exited ({status}); restarting in {delay}s",
            self.cmd
        );
        super::log("error", "zchat", &msg);
        super::handle_emit(
            "print",
            &[
                json!(0),
                json!("status"),
                json!(format!("\x0304[scripts]\x0F {msg}")),
            ],
        );
        let weak = self.me.borrow().clone();
        glib::timeout_add_local_once(Duration::from_secs(delay), move || {
            if let Some(e) = weak.upgrade() {
                e.restart();
            }
        });
    }

    fn restart(&self) {
        if self.alive.get() {
            return;
        }
        self.ruby.borrow_mut().clear();
        if let Err(e) = self.spawn() {
            super::log("error", "zchat", &e);
            return;
        }
        super::sync_context();
        let paths = self.loaded.borrow().clone();
        for p in paths {
            self.cast("__load", vec![json!(p)]);
        }
        super::log(
            "info",
            "zchat",
            &format!(
                "external Ruby restarted; {} script(s) reloaded",
                self.loaded.borrow().len()
            ),
        );
    }

    /// Remember what is loaded so a restart can bring it back.
    fn track(&self, method: &str, args: &[Json], ok: bool) {
        let first = args
            .first()
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        let mut loaded = self.loaded.borrow_mut();
        match method {
            "__load" if ok => {
                if !loaded.contains(&first) {
                    loaded.push(first);
                }
            }
            "__unload" => loaded.retain(|p| super::script_name(std::path::Path::new(p)) != first),
            "__unload_all" => loaded.clear(),
            _ => {}
        }
    }
}

impl ScriptBackend for External {
    fn call(&self, method: &str, args: Vec<Json>, timeout: Duration) -> Option<Json> {
        if !self.alive.get() {
            return None;
        }
        if let Some((id, since)) = self.late.get() {
            // Catch up: the late answer may be waiting already.
            self.poll();
            if self.late.get().is_some() {
                if since.elapsed() > HUNG_AFTER {
                    super::log(
                        "error",
                        "zchat",
                        &format!("external Ruby unresponsive (call {id}); killing it"),
                    );
                    self.kill();
                }
                return None;
            }
        }
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        self.send(json!({"t": "call", "id": id, "m": method, "a": &args}));
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let msg = self.rx.borrow().recv_timeout(left);
            match msg {
                Ok(m) => {
                    if let Got::Ret(v) = self.handle(m, Some(id)) {
                        let ok = matches!(v, Some(Json::Null));
                        self.track(method, &args, ok);
                        return v;
                    }
                    if !self.alive.get() {
                        return None;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.late.set(Some((id, Instant::now())));
                    super::log(
                        "warn",
                        "zchat",
                        &format!("{method} took longer than {timeout:?}; skipped"),
                    );
                    if method == "__load" {
                        // It may still finish loading; reload it after a restart.
                        self.track(method, &args, true);
                    }
                    return None;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn cast(&self, method: &str, args: Vec<Json>) {
        if !self.alive.get() {
            return;
        }
        self.track(method, &args, true);
        self.send(json!({"t": "cast", "m": method, "a": args}));
    }

    fn kind(&self) -> &'static str {
        "external"
    }

    fn ruby_description(&self) -> String {
        let r = self.ruby.borrow();
        if r.is_empty() {
            "ruby (not running)".into()
        } else {
            r.clone()
        }
    }

    fn running(&self) -> bool {
        self.alive.get()
    }
}

impl Drop for External {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_interpreter_command() {
        assert_eq!(expand_cmd(""), "ruby");
        assert_eq!(
            expand_cmd(" mise exec ruby@3.3 -- ruby "),
            "mise exec ruby@3.3 -- ruby"
        );
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            expand_cmd("~/.rbenv/versions/3.2.4/bin/ruby"),
            format!("{}/.rbenv/versions/3.2.4/bin/ruby", home.display())
        );
    }
}
