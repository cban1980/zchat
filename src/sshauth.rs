//! SSH plumbing for bouncer mode, shared by the client's setup screens and
//! the runtime link.
//!
//! * **Prompts.** When a GUI is running it registers an [askpass](Askpass)
//!   helper: ssh is started with `SSH_ASKPASS=<zchat>`, `SSH_ASKPASS_REQUIRE=
//!   force`, and zchat — re-run by ssh as the helper — forwards each prompt
//!   (password, key passphrase, "unknown host key, continue?") over a private
//!   Unix socket to the running app, which answers it with a dialog. Secrets
//!   never appear on a command line or in a file; the socket lives in a
//!   0700 directory under `$XDG_RUNTIME_DIR` and requests must carry a random
//!   token handed to ssh in its environment.
//! * **Sessions.** [`Session`] keeps one authenticated ssh master connection
//!   (ControlMaster) so a multi-step setup asks for a password only once.
//! * **Keys.** Detecting, generating and installing (`authorized_keys`) a key.
//! * **Keyring.** Optional password storage in the Secret Service via
//!   `secret-tool` (the password is passed on its stdin).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as AskListener, UnixStream as AskStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::{Config, CoreAuth, CoreLink};
use crate::platform;
use crate::util::expand_tilde;

// Windows: std has no Unix sockets, so the askpass channel is a loopback TCP
// socket. It is just as private in practice: every request must carry the
// random token, which only reaches ssh (and so the helper) in its environment.
#[cfg(windows)]
use std::net::{TcpListener as AskListener, TcpStream as AskStream};

// ---------------------------------------------------------------------------
// Askpass
// ---------------------------------------------------------------------------

/// Environment variables that turn a zchat process into the askpass helper.
pub const ENV_SOCK: &str = "ZCHAT_ASKPASS_SOCK";
const ENV_TOKEN: &str = "ZCHAT_ASKPASS_TOKEN";
const ENV_ID: &str = "ZCHAT_ASKPASS_ID";
const ENV_TARGET: &str = "ZCHAT_ASKPASS_TARGET";
const ENV_KEYRING: &str = "ZCHAT_ASKPASS_KEYRING";

/// A registered askpass endpoint (see the module docs).
#[derive(Clone, Debug)]
pub struct Askpass {
    /// The program ssh runs as `SSH_ASKPASS` (zchat itself).
    pub program: PathBuf,
    pub socket: PathBuf,
    token: String,
}

static ASKPASS: OnceLock<Askpass> = OnceLock::new();
static SPAWN_ID: AtomicU64 = AtomicU64::new(1);

/// Whether ssh prompts can be answered (an askpass server is running).
pub fn interactive() -> bool {
    ASKPASS.get().is_some()
}

/// What ssh is asking for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PromptKind {
    Password,
    Passphrase,
    /// "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
    HostKey,
    /// A yes/no confirmation (e.g. ssh-agent key use).
    Confirm,
    /// Anything else, e.g. a one-time code.
    Other,
}

impl PromptKind {
    pub fn of(prompt: &str, askpass_prompt: Option<&str>) -> Self {
        let l = prompt.to_lowercase();
        if l.contains("(yes/no") {
            PromptKind::HostKey
        } else if askpass_prompt == Some("confirm") {
            PromptKind::Confirm
        } else if l.contains("passphrase") {
            PromptKind::Passphrase
        } else if l.contains("password") {
            PromptKind::Password
        } else {
            PromptKind::Other
        }
    }
}

/// One prompt from ssh, as shown to the user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    token: String,
    /// Which ssh process asked (one id per spawn).
    pub id: String,
    /// `user@host:port` of the login.
    pub target: String,
    /// The link wants passwords kept in the keyring.
    pub keyring: bool,
    pub prompt: String,
    pub kind: PromptKind,
}

impl Request {
    /// True if this is a password prompt for the core login itself
    /// (`user@host's password:` naming our target), not for a jump host or
    /// a generic keyboard-interactive question. Only then may a remembered
    /// or saved password be sent, or a typed one be remembered.
    pub fn is_core_login(&self) -> bool {
        self.kind == PromptKind::Password && prompt_names_target(&self.prompt, &self.target)
    }
}

/// Does an ssh password prompt name `target` (`user@host:port` or
/// `host:port`)? Two forms are written by ssh itself:
/// - password auth: `alice@example.org's password: `
/// - keyboard-interactive: `(alice@example.org) <text from the server>`;
///   only the part in parentheses is ssh's, the rest is the server's and
///   can't be trusted (a jump host could send "alice@core's password:").
fn prompt_names_target(prompt: &str, target: &str) -> bool {
    let p = prompt.trim();
    let who = if let Some(rest) = p.strip_prefix('(') {
        match rest.split_once(')') {
            Some((who, _)) => who,
            None => return false,
        }
    } else {
        match p
            .strip_suffix(':')
            .map(str::trim_end)
            .and_then(|p| p.strip_suffix("'s password"))
        {
            // Exactly one user@host and nothing else.
            Some(who) if !who.is_empty() && !who.contains(char::is_whitespace) => who,
            _ => return false,
        }
    };
    let dest = target.rsplit_once(':').map_or(target, |t| t.0);
    let dest = dest.replace(['[', ']'], "");
    let host_of = |s: &str| s.rsplit_once('@').map_or(s, |t| t.1).to_ascii_lowercase();
    if dest.contains('@') {
        who.eq_ignore_ascii_case(&dest)
    } else {
        host_of(who) == dest.to_ascii_lowercase()
    }
}

/// The user's answer to a [`Request`].
pub struct Reply {
    pub text: String,
    /// Store this password in the keyring.
    pub save: bool,
}

#[derive(Serialize, Deserialize)]
struct Answer {
    ok: bool,
    text: String,
}

/// Asks the user. Runs on the askpass server thread; may block.
pub type Handler = Box<dyn Fn(&Request) -> Option<Reply> + Send + Sync>;

/// Passwords typed this session, so reconnects don't ask again; and which
/// ssh processes already got the remembered one (asking twice = it's wrong).
#[derive(Default)]
struct Memory {
    passwords: HashMap<String, String>,
    tried: HashSet<(String, String)>,
}

impl Memory {
    /// A remembered answer for `req`, unless this ssh already rejected it.
    fn recall(
        &mut self,
        req: &Request,
        keyring: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        if !req.is_core_login() {
            return None;
        }
        let key = (req.id.clone(), req.target.clone());
        if self.tried.contains(&key) {
            // Same ssh asks again: the remembered password was refused.
            self.passwords.remove(&req.target);
            return None;
        }
        let pw = self
            .passwords
            .get(&req.target)
            .cloned()
            .or_else(|| req.keyring.then(|| keyring(&req.target)).flatten())?;
        self.tried.insert(key);
        Some(pw)
    }

    fn remember(&mut self, req: &Request, text: &str) {
        if req.is_core_login() {
            self.passwords.insert(req.target.clone(), text.to_string());
            self.tried.insert((req.id.clone(), req.target.clone()));
        }
    }
}

static MEMORY: Mutex<Option<Memory>> = Mutex::new(None);

/// Forget the in-memory password for `target` (e.g. after editing the login).
pub fn forget_password(target: &str) {
    if let Some(m) = MEMORY.lock().unwrap().as_mut() {
        m.passwords.remove(target);
    }
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if getrandom::getrandom(&mut b).is_err() {
        // Not expected (OS RNG unavailable); still unguessable enough for a 0700 dir.
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        b = format!("{t:x}{}", std::process::id()).into_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A private (0700) per-user runtime directory for sockets.
pub fn runtime_dir() -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    // (Windows: %TEMP% is already inside the user's private profile.)
    let dir = if base == std::env::temp_dir() {
        // Shared /tmp: our own unpredictable directory.
        base.join(format!("zchat-{}-{}", std::process::id(), random_hex(6)))
    } else {
        base.join("zchat")
    };
    platform::create_private_dir(&dir)?;
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other("runtime dir is not a directory"));
    }
    platform::set_private_dir(&dir)?;
    Ok(dir)
}

/// Start the askpass server and register it, so ssh started through
/// [`command`] sends its prompts to `handler`. Call once per process.
pub fn start_server(program: PathBuf, handler: Handler) -> std::io::Result<()> {
    let (listener, socket) = bind_askpass()?;
    let token = random_hex(24);
    *MEMORY.lock().unwrap() = Some(Memory::default());
    let ap = Askpass {
        program,
        socket,
        token: token.clone(),
    };
    if ASKPASS.set(ap).is_err() {
        return Err(std::io::Error::other("askpass already running"));
    }
    let handler = Arc::new(handler);
    std::thread::Builder::new()
        .name("zchat-askpass".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let handler = handler.clone();
                let token = token.clone();
                // One thread per prompt: a dialog may stay open a while.
                std::thread::spawn(move || serve_one(conn, &token, &handler));
            }
        })?;
    Ok(())
}

#[cfg(unix)]
fn bind_askpass() -> std::io::Result<(AskListener, PathBuf)> {
    let socket = runtime_dir()?.join(format!("askpass-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = AskListener::bind(&socket)?;
    platform::set_private_path(&socket)?;
    Ok((listener, socket))
}

/// Loopback only; the "socket" handed to the helper is `127.0.0.1:<port>`.
#[cfg(windows)]
fn bind_askpass() -> std::io::Result<(AskListener, PathBuf)> {
    let listener = AskListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    Ok((listener, PathBuf::from(addr.to_string())))
}

/// A socket path (Unix) or `127.0.0.1:<port>` (Windows).
fn connect_askpass(socket: &str) -> std::io::Result<AskStream> {
    AskStream::connect(socket)
}

/// Remove the socket file (at exit).
pub fn stop_server() {
    if let Some(a) = ASKPASS.get() {
        let _ = std::fs::remove_file(&a.socket);
    }
}

fn serve_one(conn: AskStream, token: &str, handler: &Handler) {
    let mut line = String::new();
    if BufReader::new(&conn).read_line(&mut line).is_err() {
        return;
    }
    let Ok(req) = serde_json::from_str::<Request>(&line) else {
        return;
    };
    if req.token != token {
        return;
    }
    let answer = answer(&req, handler);
    let mut out = serde_json::to_string(&answer).unwrap_or_default();
    out.push('\n');
    let _ = (&conn).write_all(out.as_bytes());
}

fn answer(req: &Request, handler: &Handler) -> Answer {
    let recalled = MEMORY
        .lock()
        .unwrap()
        .get_or_insert_with(Memory::default)
        .recall(req, keyring_lookup);
    if let Some(text) = recalled {
        return Answer { ok: true, text };
    }
    match handler(req) {
        Some(r) => {
            if let Some(m) = MEMORY.lock().unwrap().as_mut() {
                m.remember(req, &r.text);
            }
            if r.save && req.is_core_login() {
                if let Err(e) = keyring_store(&req.target, &r.text) {
                    log::warn!("could not save the password in the keyring: {e}");
                }
            }
            Answer {
                ok: true,
                text: r.text,
            }
        }
        None => Answer {
            ok: false,
            text: String::new(),
        },
    }
}

/// The askpass helper: ssh ran us with the prompt as the only argument.
/// Forward it to the app and print the answer. Returns the exit code.
pub fn askpass_main(prompt: &str) -> i32 {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let ask = env("SSH_ASKPASS_PROMPT");
    let req = Request {
        token: env(ENV_TOKEN),
        id: env(ENV_ID),
        target: env(ENV_TARGET),
        keyring: env(ENV_KEYRING) == "1",
        prompt: prompt.to_string(),
        kind: PromptKind::of(prompt, Some(ask.as_str()).filter(|s| !s.is_empty())),
    };
    let Ok(mut conn) = connect_askpass(&env(ENV_SOCK)) else {
        eprintln!("zchat askpass: zchat is not running");
        return 1;
    };
    let mut line = serde_json::to_string(&req).unwrap_or_default();
    line.push('\n');
    if conn.write_all(line.as_bytes()).is_err() {
        return 1;
    }
    let mut reply = String::new();
    if BufReader::new(&conn).read_line(&mut reply).is_err() {
        return 1;
    }
    match serde_json::from_str::<Answer>(&reply) {
        Ok(a) if a.ok => {
            println!("{}", a.text);
            0
        }
        _ => 1,
    }
}

// ---------------------------------------------------------------------------
// Running ssh
// ---------------------------------------------------------------------------

/// `ssh` (on Windows: the built-in OpenSSH `ssh.exe`, without a console window).
fn ssh() -> Command {
    // In the Flatpak ~/.ssh is read-only; the bundled ssh_config stores new
    // host keys in $XDG_DATA_HOME/ssh/known_hosts, whose folder ssh won't
    // create itself.
    if std::env::var_os("FLATPAK_ID").is_some() {
        if let Some(d) = dirs::data_dir() {
            let _ = platform::create_private_dir(&d.join("ssh"));
        }
    }
    let mut c = Command::new("ssh");
    platform::no_console(&mut c);
    c
}

/// An `ssh` command for `remote_cmd` on the core host. With an askpass
/// server registered, prompts go to the app; otherwise `tty` decides whether
/// ssh may prompt on the terminal or runs in BatchMode.
pub fn command(link: &CoreLink, remote_cmd: &str, mux: Option<&Path>, tty: bool) -> Command {
    let mut c = ssh();
    let interactive = interactive() || tty;
    c.args(link.ssh_options(interactive));
    if let Some(p) = mux {
        c.arg("-o").arg("ControlMaster=no").arg("-S").arg(p);
    }
    c.args(link.destination_args()).arg(remote_cmd);
    set_askpass_env(&mut c, link);
    c
}

/// Try logging in without any prompts and run `true` (to test a key).
pub fn try_login(link: &CoreLink) -> Output {
    if let Err(e) = link.validate() {
        return Output {
            ok: false,
            out: vec![],
            err: vec![e],
        };
    }
    let mut c = ssh();
    c.args(link.ssh_options(false))
        .args(link.destination_args())
        .arg("true");
    run(c, None)
}

/// What a server said before any login was attempted.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    /// Login methods it offers ("publickey", "password", …).
    pub methods: Vec<String>,
}

impl Probe {
    pub fn password_allowed(&self) -> bool {
        self.methods.is_empty()
            || self
                .methods
                .iter()
                .any(|m| m == "password" || m == "keyboard-interactive")
    }
}

/// Reach the server without logging in: confirms an unknown host key
/// (through the askpass dialog, or on the terminal with `tty`) and learns
/// which login methods it accepts. Fails with plain-words advice.
pub fn probe(link: &CoreLink, tty: bool) -> Result<Probe, String> {
    link.validate()?;
    let mut c = ssh();
    c.args(link.ssh_args.split_whitespace());
    let batch = if interactive() || tty {
        "BatchMode=no"
    } else {
        "BatchMode=yes"
    };
    for o in [
        batch,
        "ConnectTimeout=15",
        "PubkeyAuthentication=no",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "GSSAPIAuthentication=no",
        "HostbasedAuthentication=no",
    ] {
        c.arg("-o").arg(o);
    }
    c.arg("-T")
        .arg("-p")
        .arg(link.port.to_string())
        .args(link.destination_args())
        .arg("true");
    set_askpass_env(&mut c, link);
    let o = run(c, None);
    if o.ok {
        return Ok(Probe::default());
    }
    match o.err.iter().find(|l| l.contains("Permission denied (")) {
        Some(l) => Ok(Probe {
            methods: auth_methods(l),
        }),
        None => Err(o.reason(link.port)),
    }
}

fn set_askpass_env(c: &mut Command, link: &CoreLink) {
    if let Some(a) = ASKPASS.get() {
        let id = SPAWN_ID.fetch_add(1, Ordering::Relaxed);
        c.env("SSH_ASKPASS", &a.program)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(ENV_SOCK, &a.socket)
            .env(ENV_TOKEN, &a.token)
            .env(ENV_ID, format!("{}-{id}", std::process::id()))
            .env(ENV_TARGET, link.target())
            .env(
                ENV_KEYRING,
                if link.auth == CoreAuth::Password && link.save_password {
                    "1"
                } else {
                    "0"
                },
            );
    }
}

/// Output of a remote command.
#[derive(Clone, Debug, Default)]
pub struct Output {
    pub ok: bool,
    pub out: Vec<String>,
    pub err: Vec<String>,
}

impl Output {
    /// The most useful error line, explained.
    pub fn reason(&self, port: u16) -> String {
        // ssh's own error (not a warning) is usually the last line.
        self.err
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty() && !l.starts_with("Warning: Permanently added"))
            .map(|l| explain(l, port))
            .unwrap_or_else(|| "the command failed".into())
    }
}

fn lines(b: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(b)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(String::from)
        .collect()
}

/// Run `cmd`, feeding `stdin` (on a thread, so a full pipe can't deadlock).
pub fn run(mut cmd: Command, stdin: Option<&[u8]>) -> Output {
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Output {
                ok: false,
                out: vec![],
                err: vec![format!("could not run {:?}: {e}", cmd.get_program())],
            }
        }
    };
    if let (Some(data), Some(mut si)) = (stdin, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }
    match child.wait_with_output() {
        Ok(o) => Output {
            ok: o.status.success(),
            out: lines(&o.stdout),
            err: lines(&o.stderr),
        },
        Err(e) => Output {
            ok: false,
            out: vec![],
            err: vec![e.to_string()],
        },
    }
}

/// Turn an ssh error line into plain words and what to do about it.
/// `port` is the SSH port that was used.
pub fn explain(line: &str, port: u16) -> String {
    let l = line.trim();
    let low = l.to_lowercase();
    if low.contains("permission denied") {
        let methods = auth_methods(l);
        return if !methods.is_empty()
            && !methods
                .iter()
                .any(|m| m == "password" || m == "keyboard-interactive")
        {
            "Permission denied — the server only accepts keys, and the key wasn't accepted. Add your public key to ~/.ssh/authorized_keys on the server, or choose another key.".into()
        } else {
            "Permission denied — wrong user name or password, or that kind of login is disabled on the server. Check them, or switch between key and password login.".into()
        };
    }
    if low.contains("remote host identification has changed") {
        return "WARNING: the server's identity key changed since the last connection. Someone may be intercepting it — or the server was reinstalled. Only if you are sure it's the latter, run `ssh-keygen -R <host>` and try again.".into();
    }
    if low.contains("host key verification failed") {
        return "The server's identity (host key) was not confirmed, so zchat did not connect."
            .into();
    }
    if low.contains("could not resolve hostname") || low.contains("name or service not known") {
        return "Unknown host name — check the server address for typos.".into();
    }
    if low.contains("connection refused") {
        return format!("Connection refused on port {port} — is SSH running on the server, or does it use another port?");
    }
    if low.contains("timed out")
        || low.contains("no route to host")
        || low.contains("network is unreachable")
    {
        return format!("The server did not answer on port {port} — check the address, your network connection and any firewall.");
    }
    if low.contains("too many authentication failures") {
        return "Too many authentication failures — your ssh agent offered too many keys. Pick one key file in the bouncer settings.".into();
    }
    if low.contains("command not found") || low.contains("no such file") {
        return "zchat-core is not installed on the server yet — run the bouncer setup assistant."
            .into();
    }
    l.to_string()
}

/// The login methods listed in "Permission denied (publickey,password)."
pub fn auth_methods(line: &str) -> Vec<String> {
    line.split_once("denied (")
        .and_then(|(_, r)| r.split_once(')'))
        .map(|(m, _)| {
            m.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether an ssh failure was about logging in (retrying won't help).
pub fn is_auth_failure(line: &str) -> bool {
    let low = line.to_lowercase();
    low.contains("permission denied")
        || low.contains("host key verification failed")
        || low.contains("remote host identification has changed")
        || low.contains("too many authentication failures")
}

/// One authenticated ssh connection that later commands reuse
/// (ControlMaster), so a password is asked for once per session.
pub struct Session {
    pub link: CoreLink,
    master: Mutex<Option<Child>>,
    path: PathBuf,
    tty: bool,
}

static SESSION_N: AtomicU64 = AtomicU64::new(1);

impl Session {
    /// Log in (prompting as needed). `tty`: no askpass; ssh may prompt on the
    /// terminal. Fails with ssh's explained error.
    pub fn open(link: &CoreLink, tty: bool) -> Result<Session, String> {
        link.validate()?;
        // Windows' OpenSSH has no ControlMaster: log in once to check, then
        // every command logs in again (prompts are answered from memory).
        if cfg!(windows) {
            let o = run(command(link, "true", None, tty), None);
            if !o.ok {
                return Err(o.reason(link.port));
            }
            return Ok(Session {
                link: link.clone(),
                master: Mutex::new(None),
                path: PathBuf::new(),
                tty,
            });
        }
        let dir = runtime_dir().map_err(|e| format!("runtime dir: {e}"))?;
        let path = dir.join(format!(
            "ssh-{}-{}",
            std::process::id(),
            SESSION_N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        let mut c = ssh();
        c.args(link.ssh_options(interactive() || tty))
            .arg("-M")
            .arg("-N")
            .arg("-S")
            .arg(&path)
            .arg("-o")
            .arg("ControlPersist=no")
            .args(link.destination_args());
        set_askpass_env(&mut c, link);
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| format!("could not run ssh: {e}"))?;
        // Collect stderr as it comes (warnings must not fill the pipe).
        let err_lines = Arc::new(Mutex::new(Vec::<String>::new()));
        if let Some(se) = child.stderr.take() {
            let err_lines = err_lines.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(se).lines().map_while(Result::ok) {
                    if !l.trim().is_empty() {
                        err_lines.lock().unwrap().push(l);
                    }
                }
            });
        }
        // A person may be typing a password: wait generously.
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                std::thread::sleep(Duration::from_millis(50));
                let errs = err_lines.lock().unwrap().clone();
                let o = Output {
                    ok: false,
                    out: vec![],
                    err: errs,
                };
                return Err(if o.err.is_empty() {
                    "ssh exited without connecting".into()
                } else {
                    o.reason(link.port)
                });
            }
            if path.exists() && Self::check(link, &path) {
                break;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                return Err("timed out logging in".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(Session {
            link: link.clone(),
            master: Mutex::new(Some(child)),
            path,
            tty,
        })
    }

    fn check(link: &CoreLink, path: &Path) -> bool {
        ssh()
            .args(link.ssh_args.split_whitespace())
            .arg("-S")
            .arg(path)
            .arg("-O")
            .arg("check")
            .args(link.destination_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Whether the master connection is still up.
    pub fn alive(&self) -> bool {
        if self.path.as_os_str().is_empty() {
            return true; // no master connection (Windows)
        }
        let mut m = self.master.lock().unwrap();
        match m.as_mut().map(|c| c.try_wait()) {
            Some(Ok(None)) => true,
            _ => {
                *m = None;
                false
            }
        }
    }

    /// Run a shell command on the host over the session.
    pub fn run(&self, cmd: &str, stdin: Option<&[u8]>) -> Output {
        let mux = Some(self.path.as_path()).filter(|p| !p.as_os_str().is_empty());
        run(command(&self.link, cmd, mux, self.tty), stdin)
    }

    /// Close the connection.
    pub fn close(&self) {
        if let Some(mut c) = self.master.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// The key zchat generates for itself: `~/.config/zchat/ssh/id_ed25519`.
pub fn zchat_key_path() -> PathBuf {
    Config::config_dir().join("ssh").join("id_ed25519")
}

/// Private keys in `~/.ssh` (those with a `.pub` next to them) and zchat's own.
pub fn local_keys() -> Vec<PathBuf> {
    let mut keys = vec![];
    let z = zchat_key_path();
    if z.is_file() {
        keys.push(z);
    }
    if let Some(dir) = dirs::home_dir().map(|h| h.join(".ssh")) {
        keys.extend(keys_in(&dir));
    }
    keys
}

fn keys_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with("id_")
                && !name.ends_with(".pub")
                && p.is_file()
                && p.with_file_name(format!("{name}.pub")).is_file()
        })
        .collect();
    v.sort();
    v
}

/// Keys loaded in the ssh agent (`ssh-add -l` lines), if one runs.
pub fn agent_keys() -> Vec<String> {
    if std::env::var_os("SSH_AUTH_SOCK").is_none() {
        return vec![];
    }
    let o = run(
        {
            let mut c = Command::new("ssh-add");
            c.arg("-l");
            c
        },
        None,
    );
    if o.ok {
        o.out
    } else {
        vec![]
    }
}

/// Create the dedicated zchat key (ed25519, no passphrase) unless it exists.
pub fn generate_key(path: &Path) -> Result<(), String> {
    if path.is_file() && PathBuf::from(format!("{}.pub", path.display())).is_file() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        platform::create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let host = std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    let comment = if host.is_empty() {
        "zchat".to_string()
    } else {
        format!("zchat@{host}")
    };
    let mut c = Command::new("ssh-keygen");
    c.args(["-q", "-t", "ed25519", "-N", "", "-C", &comment, "-f"])
        .arg(path);
    let o = run(c, None);
    if o.ok {
        Ok(())
    } else {
        Err(o.reason(0))
    }
}

/// The public key (one line) for a private key file.
pub fn public_key(private: &Path) -> Result<String, String> {
    let pubfile = PathBuf::from(format!("{}.pub", private.display()));
    let text = match std::fs::read_to_string(&pubfile) {
        Ok(t) => t,
        Err(_) => {
            let mut c = Command::new("ssh-keygen");
            c.arg("-y").arg("-f").arg(private);
            let o = run(c, None);
            if !o.ok {
                return Err(o.reason(0));
            }
            o.out.join("\n")
        }
    };
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("ssh-") || l.starts_with("ecdsa-") || l.starts_with("sk-"))
        .ok_or_else(|| format!("{} is not a public key", pubfile.display()))?;
    Ok(line.to_string())
}

/// Shell script that appends the public key on stdin to
/// `~/.ssh/authorized_keys` unless it's already there (like ssh-copy-id).
pub const INSTALL_KEY_SCRIPT: &str = r#"set -e
umask 077
key=$(cat)
case "$key" in ssh-*|ecdsa-*|sk-*) ;; *) echo "not a public key" >&2; exit 1;; esac
mkdir -p "$HOME/.ssh"
chmod 700 "$HOME/.ssh"
f="$HOME/.ssh/authorized_keys"
touch "$f"
chmod 600 "$f"
if grep -qxF "$key" "$f"; then
  echo "key already installed"
else
  if [ -s "$f" ] && [ -n "$(tail -c1 "$f")" ]; then echo >> "$f"; fi
  printf '%s\n' "$key" >> "$f"
  echo "key installed"
fi"#;

/// The link with its auth switched to `key`.
pub fn with_key(link: &CoreLink, key: &Path) -> CoreLink {
    CoreLink {
        auth: CoreAuth::Key,
        identity_file: tilde_path(key),
        ..link.clone()
    }
}

/// `~/…` form of a path under the home directory.
pub fn tilde_path(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => s,
    }
}

/// Resolve a configured key path.
pub fn key_path(identity_file: &str) -> PathBuf {
    PathBuf::from(expand_tilde(identity_file.trim()))
}

// ---------------------------------------------------------------------------
// Keyring (Secret Service via secret-tool)
// ---------------------------------------------------------------------------

/// Whether `secret-tool` is installed.
pub fn keyring_available() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join("secret-tool").is_file()))
}

fn secret_tool(args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut c = Command::new("secret-tool");
    c.args(args);
    run(c, stdin)
}

/// The saved password for `target`, if any.
pub fn keyring_lookup(target: &str) -> Option<String> {
    if !keyring_available() {
        return None;
    }
    let mut c = Command::new("secret-tool");
    c.args(["lookup", "service", "zchat-core", "target", target]);
    c.stdin(Stdio::null()).stderr(Stdio::null());
    let o = c.output().ok()?;
    let pw = String::from_utf8(o.stdout).ok()?;
    (o.status.success() && !pw.is_empty()).then_some(pw)
}

/// Save the password for `target` (it goes to secret-tool's stdin).
pub fn keyring_store(target: &str, password: &str) -> Result<(), String> {
    let label = format!("zchat: SSH password for {target}");
    let o = secret_tool(
        &[
            "store",
            "--label",
            &label,
            "service",
            "zchat-core",
            "target",
            target,
        ],
        Some(password.as_bytes()),
    );
    if o.ok {
        Ok(())
    } else {
        Err(o.reason(0))
    }
}

/// Delete the saved password for `target`.
pub fn keyring_clear(target: &str) -> bool {
    forget_password(target);
    keyring_available()
        && secret_tool(&["clear", "service", "zchat-core", "target", target], None).ok
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_core_login_prompt_gets_the_saved_password() {
        let r = |prompt: &str, target: &str| Request {
            token: String::new(),
            id: "1".into(),
            target: target.into(),
            keyring: false,
            prompt: prompt.into(),
            kind: PromptKind::of(prompt, None),
        };
        assert!(r("alice@core.example's password: ", "alice@core.example:22").is_core_login());
        assert!(r("Alice@Core.example's password: ", "alice@core.example:22").is_core_login());
        assert!(!r("bob@jump.example's password: ", "alice@core.example:22").is_core_login());
        assert!(!r("Password:", "alice@core.example:22").is_core_login());
        assert!(r("alice@::1's password: ", "alice@[::1]:22").is_core_login());
        // Keyboard-interactive: only ssh's own "(user@host)" part counts.
        assert!(r("(alice@core.example) Password: ", "alice@core.example:22").is_core_login());
        assert!(!r(
            "(bob@jump.example) alice@core.example's password: ",
            "alice@core.example:22"
        )
        .is_core_login());
        assert!(!r("x alice@core.example's password: ", "alice@core.example:22").is_core_login());
        let mut m = Memory::default();
        m.remember(
            &r("alice@core.example's password: ", "alice@core.example:22"),
            "pw",
        );
        let jump = Request {
            id: "2".into(),
            ..r("bob@jump.example's password: ", "alice@core.example:22")
        };
        assert_eq!(m.recall(&jump, |_| Some("kr".into())), None);
        let core = Request {
            id: "2".into(),
            ..r("alice@core.example's password: ", "alice@core.example:22")
        };
        assert_eq!(m.recall(&core, |_| None).as_deref(), Some("pw"));
    }

    use super::*;

    fn req(id: &str, kind: PromptKind) -> Request {
        Request {
            token: String::new(),
            id: id.into(),
            target: "me@host:22".into(),
            keyring: false,
            prompt: "me@host's password: ".into(),
            kind,
        }
    }

    #[test]
    fn classifies_prompts() {
        assert_eq!(
            PromptKind::of("me@h's password: ", None),
            PromptKind::Password
        );
        assert_eq!(PromptKind::of("Password:", None), PromptKind::Password);
        assert_eq!(
            PromptKind::of("Enter passphrase for key '/x/id_ed25519': ", None),
            PromptKind::Passphrase
        );
        assert_eq!(
            PromptKind::of(
                "The authenticity of host 'h (1.2.3.4)' can't be established.\nED25519 key fingerprint is SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ",
                None
            ),
            PromptKind::HostKey
        );
        assert_eq!(
            PromptKind::of("Allow use of key x?", Some("confirm")),
            PromptKind::Confirm
        );
        assert_eq!(
            PromptKind::of("Verification code: ", None),
            PromptKind::Other
        );
    }

    #[test]
    fn remembered_password_is_dropped_when_refused() {
        let mut m = Memory::default();
        let none = |_: &str| None;
        // First ssh: nothing known, user types it.
        let r1 = req("1", PromptKind::Password);
        assert_eq!(m.recall(&r1, none), None);
        m.remember(&r1, "pw");
        // A reconnect (new ssh) gets it without asking.
        let r2 = req("2", PromptKind::Password);
        assert_eq!(m.recall(&r2, none).as_deref(), Some("pw"));
        // The same ssh asking again means it was wrong: ask the user.
        assert_eq!(m.recall(&r2, none), None);
        let r3 = req("3", PromptKind::Password);
        assert_eq!(m.recall(&r3, none), None);
        // Host keys are never answered from memory.
        assert_eq!(m.recall(&req("4", PromptKind::HostKey), none), None);
    }

    #[test]
    fn keyring_used_only_when_asked() {
        let mut m = Memory::default();
        let kr = |_: &str| Some("saved".to_string());
        assert_eq!(m.recall(&req("1", PromptKind::Password), kr), None);
        let mut r = req("2", PromptKind::Password);
        r.keyring = true;
        assert_eq!(m.recall(&r, kr).as_deref(), Some("saved"));
    }

    #[cfg(unix)]
    #[test]
    fn askpass_round_trip_over_socket() {
        // A server + the helper's client side, in-process.
        let dir = std::env::temp_dir().join(format!("zchat-ap-test-{}", random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s");
        let listener = AskListener::bind(&sock).unwrap();
        let handler: Handler = Box::new(|r: &Request| {
            (r.kind == PromptKind::HostKey).then(|| Reply {
                text: "yes".into(),
                save: false,
            })
        });
        let t = std::thread::spawn(move || {
            let (c, _) = listener.accept().unwrap();
            serve_one(c, "tok", &handler);
            let (c, _) = listener.accept().unwrap();
            serve_one(c, "tok", &handler);
        });
        let ask = |token: &str| {
            let mut c = AskStream::connect(&sock).unwrap();
            let r = Request {
                token: token.into(),
                id: "x".into(),
                target: "t".into(),
                keyring: false,
                prompt: "continue (yes/no)?".into(),
                kind: PromptKind::HostKey,
            };
            c.write_all(format!("{}\n", serde_json::to_string(&r).unwrap()).as_bytes())
                .unwrap();
            let mut s = String::new();
            BufReader::new(&c).read_line(&mut s).unwrap();
            s
        };
        assert!(ask("tok").contains("\"yes\""));
        // Wrong token: dropped without an answer.
        assert_eq!(ask("bad"), "");
        t.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_keys_with_public_halves() {
        let dir = std::env::temp_dir().join(format!("zchat-keys-test-{}", random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "id_ed25519",
            "id_ed25519.pub",
            "id_rsa",
            "known_hosts",
            "id_x.pub",
        ] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        assert_eq!(keys_in(&dir), vec![dir.join("id_ed25519")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn generates_a_private_key() {
        use std::os::unix::fs::PermissionsExt;
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("zchat-kg-test-{}", random_hex(4)));
        let key = dir.join("ssh").join("id_ed25519");
        generate_key(&key).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(key.parent().unwrap()), 0o700);
        assert_eq!(mode(&key), 0o600);
        let pubkey = public_key(&key).unwrap();
        assert!(pubkey.starts_with("ssh-ed25519 "));
        // Again: kept, not replaced.
        generate_key(&key).unwrap();
        assert_eq!(public_key(&key).unwrap(), pubkey);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explains_common_errors() {
        assert!(explain("me@h: Permission denied (publickey).", 22).contains("only accepts keys"));
        assert!(explain("me@h: Permission denied (publickey,password).", 22).contains("password"));
        assert!(explain("ssh: Could not resolve hostname x: Name", 22).contains("Unknown host"));
        assert!(
            explain("ssh: connect to host x port 2222: Connection refused", 2222)
                .contains("port 2222")
        );
        assert_eq!(
            auth_methods("u@h: Permission denied (publickey,password)."),
            ["publickey", "password"]
        );
        assert!(is_auth_failure("Host key verification failed."));
        assert!(!is_auth_failure("Connection refused"));
    }
}
