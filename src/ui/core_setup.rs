//! Bouncer setup: the remote operations (upload the core, install its
//! service, copy networks, install an SSH key), the step-by-step setup
//! assistant, the `zchat --setup-core` CLI, and the hooks that surface the
//! link's state in the main window (failure toasts, "update core").
//!
//! The settings page lives in [`crate::ui::prefs::bouncer`].

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gio, glib};

use super::window::{apply_config, Engine, Shared};
use crate::config::{Config, CoreAuth, CoreLink};
use crate::sshauth::{self, Session};

// ---------------------------------------------------------------------------
// Progress log
// ---------------------------------------------------------------------------

pub(super) enum Log {
    Line(String),
    Err(String),
    Step(String),
}

/// Sends progress from a worker thread.
#[derive(Clone)]
pub(super) struct Logger(async_channel::Sender<Log>);

/// Drop control characters (terminal escapes) from remote output.
pub(super) fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| *c == '\t' || !c.is_control())
        .collect()
}

impl Logger {
    pub fn line(&self, s: impl Into<String>) {
        let _ = self.0.send_blocking(Log::Line(clean(&s.into())));
    }
    pub fn err(&self, s: impl Into<String>) {
        let _ = self.0.send_blocking(Log::Err(clean(&s.into())));
    }
    pub fn step(&self, s: impl Into<String>) {
        let _ = self.0.send_blocking(Log::Step(clean(&s.into())));
    }
    fn output(&self, o: &sshauth::Output) {
        o.out.iter().for_each(|l| self.line(l.clone()));
        o.err
            .iter()
            .filter(|l| !l.starts_with("Warning: Permanently added"))
            .for_each(|l| self.err(l.clone()));
    }
}

/// A read-only monospace log.
#[derive(Clone)]
pub(super) struct LogView {
    pub widget: gtk::ScrolledWindow,
    view: gtk::TextView,
}

impl LogView {
    pub fn new(height: i32) -> Self {
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(10)
            .right_margin(10)
            .build();
        let widget = gtk::ScrolledWindow::builder()
            .child(&view)
            .min_content_height(height)
            .vexpand(true)
            .build();
        widget.add_css_class("card");
        let buf = view.buffer();
        buf.create_tag(Some("err"), &[("foreground", &"#ff7b72")]);
        buf.create_tag(Some("step"), &[("weight", &700)]);
        buf.create_tag(Some("ok"), &[("foreground", &"#56d364"), ("weight", &700)]);
        Self { widget, view }
    }

    pub fn clear(&self) {
        self.view.buffer().set_text("");
    }

    pub fn push(&self, m: &Log) {
        let (text, tag) = match m {
            Log::Line(l) => (format!("  {l}\n"), None),
            Log::Err(l) => (format!("  {l}\n"), Some("err")),
            Log::Step(l) => (format!("▸ {l}\n"), Some("step")),
        };
        self.insert(&text, tag);
    }

    pub fn result(&self, ok: bool, text: &str) {
        self.insert(
            &format!("{} {text}\n", if ok { "✓" } else { "✗" }),
            Some(if ok { "ok" } else { "err" }),
        );
    }

    fn insert(&self, text: &str, tag: Option<&str>) {
        let buf = self.view.buffer();
        let mut end = buf.end_iter();
        match tag {
            Some(t) => buf.insert_with_tags_by_name(&mut end, text, &[t]),
            None => buf.insert(&mut end, text),
        }
        let mark = buf.create_mark(None, &buf.end_iter(), false);
        self.view.scroll_mark_onscreen(&mark);
        buf.delete_mark(&mark);
    }
}

enum Msg<T> {
    Log(Log),
    Done(T),
}

/// Run `f` on a worker thread, streaming its log into `log` (if any), then
/// call `done` with its result on the main thread.
pub(super) fn work<T: Send + 'static>(
    log: Option<&LogView>,
    f: impl FnOnce(&Logger) -> T + Send + 'static,
    done: impl FnOnce(T) + 'static,
) {
    let (tx, rx) = async_channel::unbounded::<Msg<T>>();
    let (ltx, lrx) = async_channel::unbounded::<Log>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(l) = lrx.recv_blocking() {
                let _ = tx.send_blocking(Msg::Log(l));
            }
        });
    }
    std::thread::spawn(move || {
        let r = f(&Logger(ltx));
        let _ = tx.send_blocking(Msg::Done(r));
    });
    let log = log.cloned();
    glib::spawn_future_local(async move {
        while let Ok(m) = rx.recv().await {
            match m {
                Msg::Log(l) => {
                    if let Some(v) = &log {
                        v.push(&l);
                    }
                }
                Msg::Done(r) => {
                    // Let log lines still queued arrive first.
                    glib::timeout_future(std::time::Duration::from_millis(30)).await;
                    while let Ok(Msg::Log(l)) = rx.try_recv() {
                        if let Some(v) = &log {
                            v.push(&l);
                        }
                    }
                    done(r);
                    return;
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Remote operations
// ---------------------------------------------------------------------------

/// The core build for a server's `uname -m`: (file suffix, Rust target).
fn core_target(uname_m: &str) -> Option<(&'static str, &'static str)> {
    Some(match uname_m.trim() {
        "x86_64" | "amd64" => ("x86_64", "x86_64-unknown-linux-musl"),
        "aarch64" | "arm64" => ("aarch64", "aarch64-unknown-linux-musl"),
        // armv8l: 32-bit userland on a 64-bit ARM kernel.
        "armv7l" | "armv7" | "armv8l" => ("armv7", "armv7-unknown-linux-musleabihf"),
        "riscv64" => ("riscv64", "riscv64gc-unknown-linux-musl"),
        "ppc64le" => ("ppc64le", "powerpc64le-unknown-linux-musl"),
        "loongarch64" => ("loongarch64", "loongarch64-unknown-linux-musl"),
        "s390x" => ("s390x", "s390x-unknown-linux-gnu"),
        _ => return None,
    })
}

/// Where to find a zchat-core binary to upload for a server whose `uname -m`
/// is `arch`: an explicit override, the packaged static builds
/// (`<prefix>/lib/zchat/zchat-core-<arch>`), or a dev build.
/// See packaging/README.md for the search order.
fn find_core_binary(arch: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ZCHAT_CORE_BINARY")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Some(p);
    }
    let (arch, triple) = core_target(arch)?;
    let native =
        arch == std::env::consts::ARCH || (arch == "armv7" && std::env::consts::ARCH == "arm");
    let name = format!("zchat-core-{arch}");
    let exe = std::env::current_exe().ok();
    let dir = exe.as_deref().and_then(|e| e.parent());
    let mut cands = vec![PathBuf::from("/usr/lib/zchat").join(&name)];
    if let Some(dir) = dir {
        cands.push(dir.join(&name));
        // <prefix>/bin/zchat → <prefix>/lib/zchat (/usr/local, ~/.local, Flatpak /app),
        // and target/<profile>/zchat → target/<triple>/<profile>/zchat-core.
        if let Some(up) = dir.parent() {
            cands.push(up.join("lib/zchat").join(&name));
            cands.push(up.join(triple).join("release/zchat-core"));
            cands.push(up.join(triple).join("debug/zchat-core"));
        }
    }
    if native {
        cands.push(PathBuf::from("/usr/lib/zchat/zchat-core"));
        if let Some(dir) = dir {
            cands.push(dir.join("zchat-core-static"));
            // A dynamically linked dev build: works if the server's libc fits.
            cands.push(dir.join("zchat-core"));
        }
    }
    cands.into_iter().find(|p| p.is_file())
}

/// Why there is nothing to upload for `arch`.
fn no_build_message(arch: &str) -> String {
    match core_target(arch) {
        Some((_, triple)) => format!(
            "No zchat-core build for {arch} found. zchat's packages put one in /usr/lib/zchat; if yours didn't, download zchat-core-<version>-linux-{arch} from the zchat release page, or build one (cargo build --release --target {triple} --no-default-features --bin zchat-core), and set ZCHAT_CORE_BINARY to it."
        ),
        None => format!(
            "zchat has no core build for {arch} servers (supported: x86_64, aarch64, armv7, riscv64, ppc64le, loongarch64, s390x). Build zchat-core on the server or cross-compile it, and set ZCHAT_CORE_BINARY to it."
        ),
    }
}

/// The version a local core binary reports (when it can run here).
fn binary_version(bin: &std::path::Path) -> Option<String> {
    let o = std::process::Command::new(bin)
        .arg("version")
        .output()
        .ok()?;
    parse_version(&String::from_utf8_lossy(&o.stdout))
}

/// "zchat-core 0.1.0 (x86_64)" → "0.1.0".
fn parse_version(s: &str) -> Option<String> {
    s.lines()
        .find_map(|l| l.trim().strip_prefix("zchat-core "))
        .and_then(|r| r.split_whitespace().next())
        .map(String::from)
}

/// The core version this zchat would install on `arch`.
pub(super) fn shipped_version(arch: &str) -> Option<String> {
    let bin = find_core_binary(arch)?;
    Some(if arch == std::env::consts::ARCH {
        binary_version(&bin).unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
    } else {
        env!("CARGO_PKG_VERSION").into()
    })
}

/// What's on the server.
#[derive(Clone, Debug, Default)]
pub(super) struct RemoteInfo {
    pub arch: String,
    /// `uname -s`: Linux, FreeBSD, OpenBSD, NetBSD, Darwin, SunOS, …
    pub os: String,
    /// A `zchat-core` on the server's PATH (e.g. from its package manager).
    pub packaged: Option<String>,
    pub user: String,
    /// Installed core version.
    pub version: Option<String>,
    /// `zchat-core status` output.
    pub status: Vec<String>,
    pub running: bool,
    /// systemd's ActiveState / ActiveEnterTimestamp for the service.
    pub service: String,
    pub since: String,
    /// Lingering (keeps user services running after logout).
    pub linger: Option<bool>,
}

impl RemoteInfo {
    /// Networks configured on the core (from its status line).
    fn configured_networks(&self) -> usize {
        self.status
            .first()
            .and_then(|l| l.split(", ").nth(1))
            .and_then(|s| s.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }
    pub fn linger_command(&self) -> String {
        format!(
            "sudo loginctl enable-linger {}",
            if self.user.is_empty() {
                "\"$USER\"".to_string()
            } else if self
                .user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            {
                self.user.clone()
            } else {
                // Shown to copy into a root shell: quote anything unusual.
                format!("'{}'", self.user.replace('\'', "'\\''"))
            }
        )
    }
}

fn parse_remote_info(out: &[String]) -> RemoteInfo {
    let mut sec: Vec<Vec<String>> = vec![vec![]];
    for l in out {
        if l.trim() == "@@" {
            sec.push(vec![]);
        } else if let Some(s) = sec.last_mut() {
            s.push(clean(l));
        }
    }
    sec.resize(8, vec![]);
    let kv = |k: &str| {
        sec[3]
            .iter()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or("")
            .to_string()
    };
    RemoteInfo {
        arch: sec[0].first().cloned().unwrap_or_default().trim().into(),
        version: parse_version(&sec[1].join("\n")),
        running: sec[2].first().is_some_and(|l| l.contains("running")),
        status: sec[2].clone(),
        service: kv("ActiveState"),
        since: kv("ActiveEnterTimestamp"),
        linger: sec[4].first().map(|l| l.trim() == "yes"),
        user: sec[5].first().cloned().unwrap_or_default().trim().into(),
        // Older probes had no OS section: those only ever set up Linux.
        os: sec[6]
            .first()
            .map(|l| l.trim().to_string())
            .unwrap_or_else(|| "Linux".into()),
        packaged: sec[7]
            .first()
            .map(|l| l.trim().to_string())
            .filter(|l| l.starts_with('/')),
    }
}

/// Look at the server: architecture, installed core, service, lingering.
pub(super) fn remote_info(sess: &Session) -> Result<RemoteInfo, String> {
    let p = sess.link.remote_bin();
    let script = format!(
        "p={p}; uname -m; echo @@; [ -x \"$p\" ] && \"$p\" version 2>&1; echo @@; \
         [ -x \"$p\" ] && \"$p\" status 2>&1; echo @@; \
         systemctl --user show zchat-core.service -p ActiveState -p ActiveEnterTimestamp 2>/dev/null; echo @@; \
         loginctl show-user \"$(id -un)\" -p Linger --value 2>/dev/null; echo @@; id -un; echo @@; \
         uname -s; echo @@; command -v zchat-core 2>/dev/null; true"
    );
    let o = sess.run(&script, None);
    if !o.ok {
        return Err(o.reason(sess.link.port));
    }
    Ok(parse_remote_info(&o.out))
}

/// Upload the core binary for `arch` and check that it runs there.
fn upload(sess: &Session, arch: &str, log: &Logger) -> bool {
    let Some(bin) = find_core_binary(arch) else {
        log.err(no_build_message(arch));
        return false;
    };
    let data = match std::fs::read(&bin) {
        Ok(d) => d,
        Err(e) => {
            log.err(format!("reading {}: {e}", bin.display()));
            return false;
        }
    };
    log.step(format!(
        "Uploading {} ({:.1} MB)…",
        bin.display(),
        data.len() as f64 / 1e6
    ));
    let p = sess.link.remote_bin();
    let cmd = format!("set -e; mkdir -p \"$(dirname {p})\"; cat > {p}.new; chmod 755 {p}.new; mv -f {p}.new {p}; {p} version");
    let o = sess.run(&cmd, Some(&data));
    log.output(&o);
    if !o.ok {
        log.err("The upload failed or the binary doesn't run on the server — it needs a static (musl) build for its architecture.");
    }
    o.ok
}

/// Get a core to the configured path on the server. Linux servers get the
/// static (musl) build uploaded. Other systems (BSDs, macOS, illumos) can't
/// run those: use the one their package manager installed, linked to the
/// configured path so attaching works unchanged.
fn put_core(sess: &Session, info: &RemoteInfo, log: &Logger) -> bool {
    if info.os.is_empty() || info.os == "Linux" {
        return upload(sess, &info.arch, log);
    }
    let Some(pkg) = &info.packaged else {
        if let Some(v) = &info.version {
            // Installed by hand at the configured path.
            log.line(format!("using the zchat-core {v} already on the server"));
            return true;
        }
        log.err(format!(
            "The server runs {}, and zchat only carries Linux builds of zchat-core. Install it there first, then run this again: {}",
            info.os,
            package_hint(&info.os)
        ));
        return false;
    };
    let p = sess.link.remote_bin();
    log.step(format!("Using the server's own zchat-core ({pkg})…"));
    let cmd = format!(
        "set -e; t={}; [ \"$t\" = {p} ] || {{ mkdir -p \"$(dirname {p})\"; ln -sf \"$t\" {p}; }}; {p} version",
        crate::config::shell_quote(pkg)
    );
    let o = sess.run(&cmd, None);
    log.output(&o);
    o.ok
}

/// How to install zchat-core on a server that isn't Linux (`uname -s`).
fn package_hint(os: &str) -> &'static str {
    match os {
        "FreeBSD" => "pkg install zchat-core (or the net-im/zchat port without GUI)",
        "OpenBSD" => "pkg_add zchat (no_gui flavor) or build net/zchat from packaging/openbsd",
        "NetBSD" => "pkgin install zchat (pkgsrc chat/zchat without the gui option)",
        "DragonFly" => "pkg install zchat-core (DPorts)",
        "Darwin" => "brew install zchat-core (formula in packaging/macos)",
        "SunOS" => "build it with cargo build --release --no-default-features --bin zchat-core",
        _ => "build it there with cargo build --release --no-default-features --bin zchat-core and put it on the PATH",
    }
}

/// Install + (re)start the systemd user service. Returns success and, when
/// lingering could not be enabled, the command an admin must run.
fn install_service(sess: &Session, log: &Logger) -> (bool, Option<String>) {
    log.step("Installing and starting the service…");
    let o = sess.run(&format!("{} install", sess.link.remote_bin()), None);
    log.output(&o);
    let linger = o.out.iter().find_map(|l| {
        l.split_once("ask an admin to run: ")
            .map(|(_, c)| c.trim().to_string())
    });
    (o.ok, linger)
}

/// Upload + install in one go (also "update core").
pub(super) fn install_core(sess: &Session, log: &Logger) -> Result<Option<String>, String> {
    let info = remote_info(sess)?;
    if !put_core(sess, &info, log) {
        return Err("upload failed".into());
    }
    match install_service(sess, log) {
        (true, linger) => Ok(linger),
        (false, _) => Err("the service did not start — see the log (or journalctl --user -u zchat-core on the server)".into()),
    }
}

/// Replace the core's identity, networks and behaviour with `profile`'s.
fn import_profile(sess: &Session, profile: &Config, log: &Logger) -> bool {
    log.step("Copying your identity and networks to the core…");
    let c = Config {
        identity: profile.identity.clone(),
        networks: profile.networks.clone(),
        behavior: profile.behavior.clone(),
        ..Config::default()
    };
    let toml = toml::to_string(&c).unwrap_or_default();
    let o = sess.run(
        &format!("{} import-config", sess.link.remote_bin()),
        Some(toml.as_bytes()),
    );
    log.output(&o);
    if o.ok {
        // The core reads its config at startup.
        // `restart` exists since cores learnt other service managers.
        sess.run(
            &format!(
                "{} restart >/dev/null 2>&1 || systemctl --user try-restart zchat-core.service 2>/dev/null; true",
                sess.link.remote_bin()
            ),
            None,
        );
    }
    o.ok
}

/// Add `key`'s public half to the server's authorized_keys.
fn install_key(sess: &Session, key: &std::path::Path, log: &Logger) -> bool {
    let pubkey = match sshauth::public_key(key) {
        Ok(k) => k,
        Err(e) => {
            log.err(e);
            return false;
        }
    };
    log.step("Adding the key to ~/.ssh/authorized_keys on the server…");
    let o = sess.run(
        sshauth::INSTALL_KEY_SCRIPT,
        Some(format!("{pubkey}\n").as_bytes()),
    );
    log.output(&o);
    o.ok
}

/// Parse "ssh://user@host:port", "user@host:port", "host:port", "[v6]:port".
/// Returns (user, host, port).
pub(super) fn parse_address(s: &str) -> (Option<String>, String, Option<u16>) {
    let s = s.trim();
    let s = s.strip_prefix("ssh://").unwrap_or(s).trim_end_matches('/');
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) if !u.is_empty() => (Some(u.to_string()), r),
        Some((_, r)) => (None, r),
        None => (None, s),
    };
    if let Some(v6) = rest.strip_prefix('[') {
        if let Some((h, after)) = v6.split_once(']') {
            let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
            return (user, h.to_string(), port);
        }
    }
    match rest.split_once(':') {
        // One colon: host:port. More: a bare IPv6 address.
        Some((h, p)) if !p.contains(':') => match p.parse() {
            Ok(port) => (user, h.to_string(), Some(port)),
            Err(_) => (user, rest.to_string(), None),
        },
        _ => (user, rest.to_string(), None),
    }
}

/// How a link's address is shown in the single address field.
pub(super) fn format_address(link: &CoreLink) -> String {
    let host = if link.host.contains(':') && link.port != 22 {
        format!("[{}]", link.host)
    } else {
        link.host.clone()
    };
    let mut s = String::new();
    if !link.user.is_empty() {
        s.push_str(&link.user);
        s.push('@');
    }
    s.push_str(&host);
    if link.port != 22 {
        s.push_str(&format!(":{}", link.port));
    }
    s
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

/// Headless `zchat --setup-core [--copy-networks] [--password]` and
/// `--test-core`: the assistant's steps, printed. ssh may prompt on the
/// terminal (password, unknown host key). Returns success.
pub fn cli(config: &Config, test_only: bool, copy: bool) -> bool {
    use std::io::IsTerminal;
    let tty = std::io::stdin().is_terminal();
    let (tx, rx) = async_channel::unbounded::<Log>();
    let log = Logger(tx);
    let link = config.core.clone();
    let profile = config.clone();
    let worker = std::thread::spawn(move || -> bool {
        log.step(format!("Connecting to {}…", format_address(&link)));
        let sess = match Session::open(&link, tty) {
            Ok(s) => s,
            Err(e) => {
                log.err(e);
                return false;
            }
        };
        let info = match remote_info(&sess) {
            Ok(i) => i,
            Err(e) => {
                log.err(e);
                return false;
            }
        };
        log.line(format!(
            "server: {} as {}; core: {}",
            info.arch,
            info.user,
            info.version.as_deref().unwrap_or("not installed")
        ));
        if !test_only {
            if !put_core(&sess, &info, &log) {
                return false;
            }
            if copy && !import_profile(&sess, &profile, &log) {
                return false;
            }
            let (ok, linger) = install_service(&sess, &log);
            if !ok {
                return false;
            }
            if let Some(cmd) = linger {
                log.err(format!("Lingering needs root. So the core keeps running after you log out of the server, run there: {cmd}"));
            }
        }
        log.step("Checking the core…");
        let o = sess.run(&format!("{} status", link.remote_bin()), None);
        log.output(&o);
        if !o.ok {
            log.err(o.reason(link.port));
        }
        o.ok
    });
    while let Ok(m) = rx.recv_blocking() {
        match m {
            Log::Line(l) => println!("  {l}"),
            Log::Err(l) => println!("  ! {l}"),
            Log::Step(l) => println!("▸ {l}"),
        }
    }
    let ok = worker.join().unwrap_or(false);
    println!("{}", if ok { "✓ done" } else { "✗ failed" });
    ok
}

// ---------------------------------------------------------------------------
// Restarting
// ---------------------------------------------------------------------------

/// Quit and start zchat again (to switch between direct and bouncer mode).
pub(super) fn restart_app() {
    crate::RESTART.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(app) = gio::Application::default() {
        app.quit();
    }
}

/// Ask whether to restart now; `on_restart` runs before restarting.
pub(super) fn ask_restart(
    parent: &impl IsA<gtk::Widget>,
    enabled: bool,
    on_restart: impl Fn() + 'static,
) {
    let alert = adw::AlertDialog::builder()
        .heading("Restart zchat?")
        .body(if enabled {
            "zchat will close its own IRC connections and attach to the bouncer."
        } else {
            "zchat will detach from the bouncer (which keeps running) and connect to IRC directly."
        })
        .build();
    alert.add_responses(&[("later", "Later"), ("restart", "Restart Now")]);
    alert.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("restart"));
    alert.connect_response(None, move |_, r| {
        if r == "restart" {
            on_restart();
        }
    });
    alert.present(Some(parent));
}

// ---------------------------------------------------------------------------
// Main-window entry points and hooks
// ---------------------------------------------------------------------------

/// Open the Bouncer settings (main menu → Bouncer…, `/core`). Starts the
/// setup assistant right away when nothing is set up yet.
pub(super) fn present(state: &Shared, engine: &Engine) {
    let (window, cfg) = {
        let st = state.borrow();
        (st.w.window.clone(), st.config.clone())
    };
    let unset = cfg.core.host.trim().is_empty();
    let original = cfg.clone();
    let cfg = Rc::new(RefCell::new(cfg));
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Bouncer");
    let (page, open_wizard) = crate::ui::prefs::bouncer::build(&dialog, &cfg);
    dialog.add(&page);
    {
        let (state, engine, cfg) = (state.clone(), engine.clone(), cfg.clone());
        dialog.connect_closed(move |_| {
            let edited = cfg.borrow().clone();
            if edited != original {
                apply_config(&state, &engine, edited);
            }
        });
    }
    dialog.present(Some(&window));
    if unset {
        open_wizard();
    }
}

thread_local! {
    static LAST_FAILURE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Hook for `AppEvent::CoreStatus`: a refused login or a missing core gets
/// a toast that leads to the bouncer settings (once per distinct problem).
pub(super) fn on_status(state: &Shared, connected: bool, message: &str) {
    if connected {
        LAST_FAILURE.with(|l| l.borrow_mut().clear());
        return;
    }
    let low = message.to_lowercase();
    let serious = low.contains("not retrying")
        || low.contains("not installed")
        || low.contains("not running on the server");
    if !serious || LAST_FAILURE.with(|l| l.replace(message.to_string())) == message {
        return;
    }
    let t = adw::Toast::builder()
        .title("Can't attach to the bouncer — see the status buffer")
        .button_label("Bouncer Settings")
        .action_name("win.core-setup")
        .timeout(0)
        .build();
    state.borrow().w.toasts.add_toast(t);
}

/// Hook for `AppEvent::CoreWelcome`: offer to update a core whose version
/// differs from this zchat's.
pub(super) fn on_welcome(state: &Shared, w: &crate::core::proto::Welcome) {
    let mine = env!("CARGO_PKG_VERSION");
    if !versions_differ(&w.core_version, mine) {
        return;
    }
    // Once per core version while zchat runs, not on every reattach.
    thread_local! {
        static OFFERED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    if OFFERED.with(|o| o.replace(w.core_version.clone()) == w.core_version) {
        return;
    }
    let window = state.borrow().w.window.clone();
    if window.lookup_action("core-update").is_none() {
        let action = gio::SimpleAction::new("core-update", None);
        let state = state.clone();
        action.connect_activate(move |a, _| {
            a.set_enabled(false);
            let link = state.borrow().config.core.clone();
            let toasts = state.borrow().w.toasts.clone();
            toasts.add_toast(adw::Toast::new("Updating the bouncer core…"));
            let a = a.clone();
            work(
                None,
                move |log| {
                    let sess = Session::open(&link, false)?;
                    install_core(&sess, log)
                },
                move |r: Result<Option<String>, String>| {
                    a.set_enabled(true);
                    let msg = match r {
                        Ok(_) => "Core updated — reattaching".to_string(),
                        Err(e) => format!("Core update failed: {e}"),
                    };
                    // The error may quote the server's output: not markup.
                    toasts.add_toast(
                        adw::Toast::builder()
                            .title(super::esc(&msg))
                            .timeout(6)
                            .build(),
                    );
                },
            );
        });
        window.add_action(&action);
    }
    let t = adw::Toast::builder()
        .title(format!(
            "The bouncer runs zchat-core {}, this is zchat {mine}",
            super::esc(&w.core_version)
        ))
        .button_label("Update Core")
        .action_name("win.core-update")
        .timeout(0)
        .build();
    state.borrow().w.toasts.add_toast(t);
}

/// Whether a core reporting `core` ("0.2.1 (f2a5959)") is another release
/// than this zchat (`mine`, "0.2.1"): only the version numbers count.
fn versions_differ(core: &str, mine: &str) -> bool {
    core.split_whitespace().next() != Some(mine)
}

/// Startup hook: point people at the bouncer until they've set one up.
pub(super) fn first_run_hint(state: &Shared) {
    let core = state.borrow().config.core.clone();
    if core.enabled || !core.host.trim().is_empty() {
        return;
    }
    super::window::sys(
        state,
        super::window::GLOBAL,
        super::window::STATUS,
        "Tip: a bouncer keeps you online and collects messages while zchat is closed. Set one up on any Linux server you can SSH to: main menu → Bouncer…, or /core.",
    );
    if core.setup_hint {
        let t = adw::Toast::builder()
            .title("Stay online while zchat is closed: set up a bouncer")
            .button_label("Set Up…")
            .action_name("win.core-setup")
            .timeout(10)
            .build();
        state.borrow().w.toasts.add_toast(t);
        // Only once.
        state.borrow_mut().config.core.setup_hint = false;
        super::window::save_config_quiet(state);
    }
}

// ---------------------------------------------------------------------------
// Setup assistant
// ---------------------------------------------------------------------------

/// How the user chose to log in.
#[derive(Clone, Debug)]
enum Login {
    /// A key that works (empty = agent / ssh defaults).
    Key(String),
    /// Generate zchat's own key and install it with the password.
    MakeKey,
    /// Use this key file; offer to install it with the password if refused.
    KeyFile(PathBuf),
    /// Install this key with the password, then use it.
    InstallKey(PathBuf),
    Password {
        save: bool,
    },
}

struct Wizard {
    dialog: adw::Dialog,
    nav: adw::NavigationView,
    link: RefCell<CoreLink>,
    session: RefCell<Option<Arc<Session>>>,
    info: RefCell<Option<RemoteInfo>>,
    /// The identity + networks to copy.
    profile: Config,
    password_ok: Cell<bool>,
    fresh: Cell<bool>,
    on_finish: Box<dyn Fn(CoreLink, bool)>,
}

/// Open the setup assistant. `on_finish(link, use_bouncer)` gets the
/// working settings.
pub(super) fn wizard(
    parent: &impl IsA<gtk::Widget>,
    link: CoreLink,
    profile: Config,
    on_finish: impl Fn(CoreLink, bool) + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title("Set Up a Bouncer")
        .content_width(560)
        .content_height(640)
        .build();
    let nav = adw::NavigationView::new();
    dialog.set_child(Some(&nav));
    let w = Rc::new(Wizard {
        dialog: dialog.clone(),
        nav,
        link: RefCell::new(link),
        session: RefCell::new(None),
        info: RefCell::new(None),
        profile,
        password_ok: Cell::new(true),
        fresh: Cell::new(false),
        on_finish: Box::new(on_finish),
    });
    w.nav.add(&address_page(&w));
    {
        let w = w.clone();
        dialog.connect_closed(move |_| {
            if let Some(s) = w.session.take() {
                std::thread::spawn(move || s.close());
            }
        });
    }
    dialog.present(Some(parent));
}

/// A wizard page: title, optional intro, content, and a bottom button.
fn wiz_page(
    title: &str,
    tag: &str,
    content: &impl IsA<gtk::Widget>,
    button: &gtk::Button,
) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(520)
        .child(content)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    scroll.set_child(Some(&clamp));
    tv.set_content(Some(&scroll));
    button.add_css_class("pill");
    button.add_css_class("suggested-action");
    button.set_halign(gtk::Align::Center);
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bottom.set_halign(gtk::Align::Center);
    bottom.set_margin_top(6);
    bottom.set_margin_bottom(12);
    bottom.append(button);
    tv.add_bottom_bar(&bottom);
    adw::NavigationPage::with_tag(&tv, title, tag)
}

fn intro(icon: &str, title: &str, text: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    b.set_margin_bottom(18);
    let img = gtk::Image::from_icon_name(icon);
    img.set_pixel_size(56);
    img.add_css_class("dim-label");
    let t = gtk::Label::new(Some(title));
    t.add_css_class("title-2");
    t.set_wrap(true);
    let d = gtk::Label::new(Some(text));
    d.set_wrap(true);
    d.set_justify(gtk::Justification::Center);
    d.add_css_class("dim-label");
    b.append(&img);
    b.append(&t);
    b.append(&d);
    b
}

fn error_label() -> gtk::Label {
    let l = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .selectable(true)
        .visible(false)
        .margin_top(12)
        .build();
    l.add_css_class("error");
    l
}

fn box_v() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 12)
}

// Step 1: where.
fn address_page(w: &Rc<Wizard>) -> adw::NavigationPage {
    let content = box_v();
    content.append(&intro(
        "network-server-symbolic",
        "Set Up a Bouncer",
        "A bouncer is a small program on a server that stays connected to IRC for you and keeps your messages while zchat is closed. All you need is a Linux server you can log in to with SSH.",
    ));
    let link = w.link.borrow().clone();
    let g = adw::PreferencesGroup::builder()
        .description("For example: me@example.org, example.org:2222 or ssh://me@example.org")
        .build();
    let addr = adw::EntryRow::builder()
        .title("Server address")
        .text(format_address(&link))
        .activates_default(true)
        .build();
    g.add(&addr);
    content.append(&g);

    let adv = adw::PreferencesGroup::new();
    let exp = adw::ExpanderRow::builder()
        .title("Advanced")
        .subtitle("Where the core lives on the server, backlog, extra ssh options")
        .build();
    let remote_path = adw::EntryRow::builder()
        .title("zchat-core path on the server")
        .text(&link.remote_path)
        .build();
    let backlog = adw::SpinRow::with_range(0.0, 5000.0, 100.0);
    backlog.set_title("Backlog to fetch");
    backlog.set_subtitle("Past events per network shown when attaching");
    backlog.set_value(f64::from(link.backlog_lines));
    let extra = adw::EntryRow::builder()
        .title("Extra ssh arguments (e.g. -J jumphost)")
        .text(&link.ssh_args)
        .build();
    exp.add_row(&remote_path);
    exp.add_row(&backlog);
    exp.add_row(&extra);
    adv.add(&exp);
    content.append(&adv);
    let err = error_label();
    content.append(&err);

    let next = gtk::Button::with_label("Next");
    let page = wiz_page("Server", "address", &content, &next);
    {
        let w = w.clone();
        let go = move || {
            let (user, host, port) = parse_address(&addr.text());
            if host.is_empty() {
                err.set_text("Enter the address of your server.");
                err.set_visible(true);
                return;
            }
            let probe_link = CoreLink {
                host: host.clone(),
                user: user.clone().unwrap_or_default(),
                ..CoreLink::default()
            };
            if let Err(e) = probe_link.validate() {
                err.set_text(&e);
                err.set_visible(true);
                return;
            }
            err.set_visible(false);
            {
                let mut l = w.link.borrow_mut();
                l.host = host;
                l.user = user.unwrap_or_default();
                l.port = port.unwrap_or(22);
                l.remote_path = remote_path.text().trim().to_string();
                l.backlog_lines = backlog.value() as u32;
                l.ssh_args = extra.text().trim().to_string();
            }
            w.nav.push(&signin_page(&w));
        };
        next.connect_clicked(move |_| go());
    }
    // Enter in the address field = Next.
    page.connect_shown(move |p| {
        if let Some(win) = p.root().and_downcast::<gtk::Window>() {
            win.set_default_widget(Some(&next));
        }
    });
    page
}

/// Keys worth trying, as identity_file values ("" = agent / ssh defaults).
fn key_candidates() -> Vec<String> {
    let mut v = vec![String::new()];
    v.extend(sshauth::local_keys().iter().map(|p| sshauth::tilde_path(p)));
    v
}

fn key_label(k: &str) -> String {
    if k.is_empty() {
        let n = sshauth::agent_keys().len();
        if n > 0 {
            format!("your ssh agent ({n} key{})", if n == 1 { "" } else { "s" })
        } else {
            "your default SSH setup".into()
        }
    } else {
        k.to_string()
    }
}

struct Checked {
    probe: sshauth::Probe,
    working: Option<String>,
}

// Step 2: how to log in. Contacts the server first (host key, methods,
// trying the user's keys).
fn signin_page(w: &Rc<Wizard>) -> adw::NavigationPage {
    let content = box_v();
    let spinner_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    spinner_box.set_margin_top(48);
    let spinner = adw::Spinner::new();
    spinner.set_size_request(32, 32);
    let status = gtk::Label::new(Some("Contacting the server…"));
    status.set_wrap(true);
    status.add_css_class("dim-label");
    spinner_box.append(&spinner);
    spinner_box.append(&status);
    content.append(&spinner_box);
    let err = error_label();
    content.append(&err);
    let choices = gtk::Box::new(gtk::Orientation::Vertical, 0);
    choices.set_visible(false);
    content.append(&choices);

    let next = gtk::Button::with_label("Next");
    next.set_sensitive(false);
    let page = wiz_page("Log In", "signin", &content, &next);
    let choice: Rc<RefCell<Option<Login>>> = Rc::new(RefCell::new(None));

    let check = {
        let (w, spinner_box, status, err, choices, next, choice) = (
            w.clone(),
            spinner_box.clone(),
            status.clone(),
            err.clone(),
            choices.clone(),
            next.clone(),
            choice.clone(),
        );
        Rc::new(move || {
            spinner_box.set_visible(true);
            status.set_text("Contacting the server… (if it asks, confirm the server's identity)");
            err.set_visible(false);
            choices.set_visible(false);
            next.set_sensitive(false);
            next.set_label("Next");
            let link = w.link.borrow().clone();
            let (w, spinner_box, err, choices, next, choice) = (
                w.clone(),
                spinner_box.clone(),
                err.clone(),
                choices.clone(),
                next.clone(),
                choice.clone(),
            );
            work(
                None,
                move |_| -> Result<Checked, String> {
                    let probe = sshauth::probe(&link, false)?;
                    let working = key_candidates().into_iter().find(|k| {
                        let l = CoreLink {
                            auth: CoreAuth::Key,
                            identity_file: k.clone(),
                            ..link.clone()
                        };
                        sshauth::try_login(&l).ok
                    });
                    Ok(Checked { probe, working })
                },
                move |r| {
                    spinner_box.set_visible(false);
                    match r {
                        Err(e) => {
                            err.set_text(&e);
                            err.set_visible(true);
                            next.set_label("Try Again");
                            next.set_sensitive(true);
                            *choice.borrow_mut() = None;
                        }
                        Ok(c) => {
                            w.password_ok.set(c.probe.password_allowed());
                            fill_choices(&w, &choices, &c, &choice);
                            choices.set_visible(true);
                            next.set_sensitive(true);
                        }
                    }
                },
            );
        })
    };
    {
        let check = check.clone();
        let w = w.clone();
        let choice = choice.clone();
        next.connect_clicked(move |_| {
            let c = choice.borrow().clone();
            match c {
                None => check(),
                Some(c) => w.nav.push(&connect_page(&w, c)),
            }
        });
    }
    page.connect_shown(move |_| check());
    page
}

fn fill_choices(
    w: &Rc<Wizard>,
    container: &gtk::Box,
    c: &Checked,
    choice: &Rc<RefCell<Option<Login>>>,
) {
    // Rebuild from scratch on every check.
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    let group = adw::PreferencesGroup::builder()
        .title("How should zchat log in?")
        .build();
    container.append(&group);
    let group = &group;
    let lead = gtk::CheckButton::new();
    let mut first: Option<(gtk::CheckButton, Login)> = None;
    let radio = |title: &str, sub: &str, login: Login| -> (adw::ActionRow, gtk::CheckButton) {
        let cb = gtk::CheckButton::new();
        cb.set_group(Some(&lead));
        cb.set_valign(gtk::Align::Center);
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(sub)
            .activatable_widget(&cb)
            .build();
        row.add_prefix(&cb);
        let choice = choice.clone();
        cb.connect_toggled(move |b| {
            if b.is_active() {
                *choice.borrow_mut() = Some(login.clone());
            }
        });
        group.add(&row);
        (row, cb)
    };

    if let Some(k) = &c.working {
        let (_, cb) = radio(
            &format!("Use {}", key_label(k)),
            "✓ Tested — this key already logs in to the server",
            Login::Key(k.clone()),
        );
        first.get_or_insert((cb, Login::Key(k.clone())));
    }
    if w.password_ok.get() {
        let (_, cb) = radio(
            "Let zchat create a key for me",
            "Recommended. Makes a key just for zchat and installs it on the server — you type your password once.",
            Login::MakeKey,
        );
        first.get_or_insert((cb, Login::MakeKey));
    }
    // A key file of the user's choosing.
    {
        let (row, cb) = radio(
            "Use a key file…",
            "Pick a private key. If the server doesn't know it yet, zchat can install it with your password.",
            Login::KeyFile(PathBuf::new()),
        );
        let pick = gtk::Button::from_icon_name("document-open-symbolic");
        pick.set_valign(gtk::Align::Center);
        pick.add_css_class("flat");
        pick.set_tooltip_text(Some("Choose key file"));
        row.add_suffix(&pick);
        let choice = choice.clone();
        let row_c = row.clone();
        pick.connect_clicked(move |b| {
            let fd = gtk::FileDialog::builder()
                .title("Choose SSH private key")
                .build();
            if let Some(home) = dirs::home_dir() {
                fd.set_initial_folder(Some(&gio::File::for_path(home.join(".ssh"))));
            }
            let (choice, row, cb) = (choice.clone(), row_c.clone(), cb.clone());
            let parent = b.root().and_downcast::<gtk::Window>();
            fd.open(parent.as_ref(), None::<&gio::Cancellable>, move |r| {
                if let Some(p) = r.ok().and_then(|f| f.path()) {
                    row.set_subtitle(&p.to_string_lossy());
                    cb.set_active(true);
                    *choice.borrow_mut() = Some(Login::KeyFile(p));
                }
            });
        });
    }
    if w.password_ok.get() {
        let save = sshauth::keyring_available();
        let (row, _) = radio(
            "Use my password",
            if save {
                "zchat asks for it when it connects. Optionally kept in your desktop keyring."
            } else {
                "zchat asks for it each time it connects."
            },
            Login::Password { save: false },
        );
        if save {
            let sw = gtk::Switch::new();
            sw.set_valign(gtk::Align::Center);
            sw.set_tooltip_text(Some(
                "Remember the password in the keyring (Secret Service)",
            ));
            row.add_suffix(&gtk::Label::new(Some("Keyring")));
            row.add_suffix(&sw);
            let choice = choice.clone();
            sw.connect_active_notify(move |s| {
                if let Some(Login::Password { .. }) = &*choice.borrow() {
                    *choice.borrow_mut() = Some(Login::Password {
                        save: s.is_active(),
                    });
                }
            });
        }
    } else if c.working.is_none() {
        let row = adw::ActionRow::builder()
            .title("This server only accepts keys")
            .subtitle("None of your keys was accepted. Add your public key (e.g. ~/.ssh/id_ed25519.pub) to ~/.ssh/authorized_keys on the server, then press Back and Next to check again — or pick the right key file above.")
            .build();
        row.add_css_class("error");
        group.add(&row);
    }
    if let Some((cb, login)) = first {
        cb.set_active(true);
        *choice.borrow_mut() = Some(login);
    }
}

// Step 3: log in for real (installing a key if asked), look at the server.
fn connect_page(w: &Rc<Wizard>, login: Login) -> adw::NavigationPage {
    let content = box_v();
    content.append(&intro(
        "channel-secure-symbolic",
        "Logging In",
        "zchat may ask for your password here.",
    ));
    let log = LogView::new(180);
    content.append(&log.widget);
    let err = error_label();
    content.append(&err);
    let next = gtk::Button::with_label("Next");
    next.set_sensitive(false);
    let page = wiz_page("Log In", "connect", &content, &next);
    // After a refused key: offer to install it with the password.
    let offer_install: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));

    let run = {
        let (w, log, err, next) = (w.clone(), log.clone(), err.clone(), next.clone());
        let offer_install = offer_install.clone();
        Rc::new(move |login: Login| {
            log.clear();
            err.set_visible(false);
            next.set_sensitive(false);
            next.set_label("Next");
            offer_install.set(None);
            let base = w.link.borrow().clone();
            let password_ok = w.password_ok.get();
            let (w, log_c, err, next, offer_install) = (
                w.clone(),
                log.clone(),
                err.clone(),
                next.clone(),
                offer_install.clone(),
            );
            let login_c = login.clone();
            work(
                Some(&log),
                move |log| connect_worker(&base, &login_c, password_ok, log),
                move |r| match r {
                    Ok((link, sess, info)) => {
                        log_c.result(
                            true,
                            &format!(
                                "Logged in as {} on {} ({})",
                                info.user, link.host, info.arch
                            ),
                        );
                        *w.link.borrow_mut() = link;
                        *w.session.borrow_mut() = Some(Arc::new(sess));
                        *w.info.borrow_mut() = Some(info);
                        next.set_sensitive(true);
                        w.nav.push(&install_page(&w));
                    }
                    Err((msg, refused_key)) => {
                        log_c.result(false, "Could not log in");
                        err.set_text(&msg);
                        err.set_visible(true);
                        let installable = match &login {
                            Login::KeyFile(_) => true,
                            Login::Key(k) => !k.is_empty(),
                            _ => false,
                        };
                        if refused_key && password_ok && installable {
                            next.set_label("Install the Key with My Password");
                            offer_install.set(Some(true));
                        } else {
                            next.set_label("Try Again");
                        }
                        next.set_sensitive(true);
                    }
                },
            );
        })
    };
    {
        let run = run.clone();
        let login = login.clone();
        page.connect_shown(move |_| run(login.clone()));
    }
    {
        let w = w.clone();
        next.connect_clicked(move |_| {
            if w.session.borrow().is_some() && offer_install.get().is_none() {
                w.nav.push(&install_page(&w));
                return;
            }
            let l = match (&login, offer_install.get()) {
                (Login::KeyFile(p), Some(true)) => Login::InstallKey(p.clone()),
                (Login::Key(k), Some(true)) if !k.is_empty() => {
                    Login::InstallKey(sshauth::key_path(k))
                }
                _ => login.clone(),
            };
            run(l);
        });
    }
    page
}

type Connected = (CoreLink, Session, RemoteInfo);

fn connect_worker(
    base: &CoreLink,
    login: &Login,
    password_ok: bool,
    log: &Logger,
) -> Result<Connected, (String, bool)> {
    let password_link = CoreLink {
        auth: CoreAuth::Password,
        save_password: false,
        ..base.clone()
    };
    // Install `key` using a password session, then log in with it.
    let install_with_password = |key: &std::path::Path| -> Result<CoreLink, (String, bool)> {
        log.step("Logging in with your password to install the key…");
        let sess = Session::open(&password_link, false).map_err(|e| (e, false))?;
        if !install_key(&sess, key, log) {
            return Err((
                "Could not add the key on the server (see above).".into(),
                false,
            ));
        }
        sess.close();
        Ok(sshauth::with_key(base, key))
    };
    let link = match login {
        Login::Key(k) => CoreLink {
            auth: CoreAuth::Key,
            identity_file: k.clone(),
            ..base.clone()
        },
        Login::MakeKey => {
            let key = sshauth::zchat_key_path();
            log.step(format!(
                "Creating a key for zchat in {}…",
                sshauth::tilde_path(&key)
            ));
            sshauth::generate_key(&key).map_err(|e| (e, false))?;
            install_with_password(&key)?
        }
        Login::KeyFile(p) if p.as_os_str().is_empty() => {
            return Err(("Choose a key file first (the folder button).".into(), false));
        }
        Login::KeyFile(p) => sshauth::with_key(base, p),
        Login::InstallKey(p) => install_with_password(p)?,
        Login::Password { save } => CoreLink {
            auth: CoreAuth::Password,
            save_password: *save,
            ..base.clone()
        },
    };
    log.step(format!(
        "Logging in to {} with {}…",
        format_address(&link),
        match link.auth {
            CoreAuth::Password => "your password".to_string(),
            CoreAuth::Key => key_label(&link.identity_file),
        }
    ));
    let sess = Session::open(&link, false).map_err(|e| {
        let refused = e.starts_with("Permission denied");
        let hint = if refused && link.auth == CoreAuth::Key && password_ok {
            "\nThe server doesn't know this key yet — zchat can install it using your password."
        } else {
            ""
        };
        (format!("{e}{hint}"), refused && link.auth == CoreAuth::Key)
    })?;
    log.step("Looking at the server…");
    let info = remote_info(&sess).map_err(|e| (e, false))?;
    log.line(format!(
        "architecture {}, zchat-core {}",
        info.arch,
        info.version.as_deref().unwrap_or("not installed")
    ));
    Ok((link, sess, info))
}

fn info_row(title: &str) -> adw::ActionRow {
    // Subtitles show what the server reported (user, arch, versions): text,
    // not Pango markup.
    let r = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    r.add_css_class("property");
    r
}

// Step 4: install or update the core.
fn install_page(w: &Rc<Wizard>) -> adw::NavigationPage {
    let content = box_v();
    content.append(&intro(
        "system-software-install-symbolic",
        "Install the Core",
        "zchat copies zchat-core to the server and starts it as a systemd user service, so it runs on its own.",
    ));
    let g = adw::PreferencesGroup::new();
    let server = info_row("Server");
    let installed = info_row("zchat-core on the server");
    let service = info_row("Service");
    let linger = info_row("Keeps running after you log out");
    for r in [&server, &installed, &service, &linger] {
        g.add(r);
    }
    content.append(&g);

    let linger_group = adw::PreferencesGroup::builder()
        .title("One more step on the server")
        .description("Without “lingering”, systemd stops your services when you log out of the server. Enabling it needs root — run this there, then press Check Again:")
        .visible(false)
        .build();
    // A shell command (with the server's user name), copied verbatim.
    let cmd_row = adw::ActionRow::builder().use_markup(false).build();
    cmd_row.add_css_class("monospace");
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.set_valign(gtk::Align::Center);
    copy.add_css_class("flat");
    copy.set_tooltip_text(Some("Copy"));
    let recheck = gtk::Button::with_label("Check Again");
    recheck.set_valign(gtk::Align::Center);
    cmd_row.add_suffix(&copy);
    cmd_row.add_suffix(&recheck);
    linger_group.add(&cmd_row);
    content.append(&linger_group);
    {
        let cmd_row = cmd_row.clone();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&cmd_row.title());
        });
    }

    let log = LogView::new(140);
    log.widget.set_visible(false);
    content.append(&log.widget);
    let err = error_label();
    content.append(&err);

    let reinstall = gtk::Button::with_label("Reinstall");
    reinstall.add_css_class("flat");
    reinstall.set_halign(gtk::Align::Center);
    reinstall.set_visible(false);
    content.append(&reinstall);

    let next = gtk::Button::with_label("Install");
    let page = wiz_page("Install", "install", &content, &next);

    let want = Rc::new(Cell::new(false)); // next = install (true) or continue
    let refresh = {
        let (w, want, next, reinstall, err) = (
            w.clone(),
            want.clone(),
            next.clone(),
            reinstall.clone(),
            err.clone(),
        );
        let (linger_group, cmd_row) = (linger_group.clone(), cmd_row.clone());
        Rc::new(move || {
            let Some(i) = w.info.borrow().clone() else {
                return;
            };
            server.set_subtitle(&format!("{} — logged in as {}", i.arch, i.user));
            let ship = shipped_version(&i.arch);
            installed.set_subtitle(&match (&i.version, &ship) {
                (None, _) => "not installed".to_string(),
                (Some(v), Some(s)) if v != s => format!("{v} (this zchat has {s})"),
                (Some(v), _) => format!("{v} — up to date"),
            });
            service.set_subtitle(&if i.service.is_empty() {
                "—".to_string()
            } else if i.since.is_empty() {
                i.service.clone()
            } else {
                format!("{} since {}", i.service, i.since)
            });
            linger.set_subtitle(match i.linger {
                Some(true) => "yes (lingering is enabled)",
                Some(false) => "no — see below",
                None => "unknown (no systemd-logind?)",
            });
            cmd_row.set_title(&i.linger_command());
            linger_group.set_visible(i.linger == Some(false) && i.version.is_some());
            if ship.is_none() {
                err.set_text(&no_build_message(&i.arch));
                err.set_visible(true);
            }
            let needs = i.version.is_none() || (ship.is_some() && i.version != ship);
            want.set(needs && ship.is_some());
            next.set_label(match (&i.version, needs) {
                (None, _) => "Install",
                (Some(_), true) => "Update",
                (Some(_), false) => "Next",
            });
            next.set_sensitive(ship.is_some() || i.version.is_some());
            reinstall.set_visible(!needs && ship.is_some());
        })
    };
    refresh();

    let do_install = {
        let (w, log, err, next, refresh) = (
            w.clone(),
            log.clone(),
            err.clone(),
            next.clone(),
            refresh.clone(),
        );
        let reinstall = reinstall.clone();
        Rc::new(move || {
            let Some(sess) = w.session.borrow().clone() else {
                return;
            };
            log.widget.set_visible(true);
            log.clear();
            err.set_visible(false);
            next.set_sensitive(false);
            reinstall.set_sensitive(false);
            let was_installed = w
                .info
                .borrow()
                .as_ref()
                .is_some_and(|i| i.version.is_some());
            let (w, log_c, err, next, refresh, reinstall) = (
                w.clone(),
                log.clone(),
                err.clone(),
                next.clone(),
                refresh.clone(),
                reinstall.clone(),
            );
            work(
                Some(&log),
                move |log| {
                    let r = install_core(&sess, log);
                    (r, remote_info(&sess))
                },
                move |(r, info)| {
                    reinstall.set_sensitive(true);
                    if let Ok(i) = info {
                        *w.info.borrow_mut() = Some(i);
                    }
                    match r {
                        Ok(_) => {
                            log_c.result(true, "The core is installed and running");
                            if !was_installed {
                                w.fresh.set(true);
                            }
                        }
                        Err(e) => {
                            log_c.result(false, "Installing failed");
                            err.set_text(&e);
                            err.set_visible(true);
                        }
                    }
                    refresh();
                    next.set_sensitive(true);
                },
            );
        })
    };
    {
        let (w, want, do_install) = (w.clone(), want.clone(), do_install.clone());
        next.connect_clicked(move |_| {
            if want.get() {
                do_install();
            } else {
                w.nav.push(&networks_page(&w));
            }
        });
    }
    reinstall.connect_clicked(move |_| do_install());
    {
        let (w, refresh) = (w.clone(), refresh.clone());
        recheck.connect_clicked(move |b| {
            let Some(sess) = w.session.borrow().clone() else {
                return;
            };
            b.set_sensitive(false);
            let (w, refresh, b) = (w.clone(), refresh.clone(), b.clone());
            work(
                None,
                move |_| remote_info(&sess),
                move |r| {
                    b.set_sensitive(true);
                    if let Ok(i) = r {
                        *w.info.borrow_mut() = Some(i);
                    }
                    refresh();
                },
            );
        });
    }
    page
}

// Step 5: copy networks and identity.
fn networks_page(w: &Rc<Wizard>) -> adw::NavigationPage {
    let content = box_v();
    content.append(&intro(
        "system-users-symbolic",
        "Your Networks",
        "The bouncer connects to IRC with its own copy of your nick and network list. You can change them later in Preferences — while attached, edits go to the bouncer.",
    ));
    let existing = w
        .info
        .borrow()
        .as_ref()
        .map_or(0, RemoteInfo::configured_networks);
    let names: Vec<String> = w.profile.networks.iter().map(|n| n.name.clone()).collect();
    let g = adw::PreferencesGroup::new();
    let copy = adw::SwitchRow::builder()
        .title("Copy my nick and networks to the bouncer")
        .subtitle(if names.is_empty() {
            "You have no networks yet".to_string()
        } else if existing > 0 && !w.fresh.get() {
            format!(
                "{} — replaces the {existing} network(s) the bouncer has now",
                names.join(", ")
            )
        } else {
            names.join(", ")
        })
        .active(!names.is_empty())
        .build();
    g.add(&copy);
    content.append(&g);
    let log = LogView::new(100);
    log.widget.set_visible(false);
    content.append(&log.widget);
    let err = error_label();
    content.append(&err);
    let next = gtk::Button::with_label("Next");
    let page = wiz_page("Networks", "networks", &content, &next);
    {
        let w = w.clone();
        next.connect_clicked(move |b| {
            if !copy.is_active() {
                w.nav.push(&done_page(&w));
                return;
            }
            let Some(sess) = w.session.borrow().clone() else { return };
            b.set_sensitive(false);
            log.widget.set_visible(true);
            log.clear();
            err.set_visible(false);
            let profile = w.profile.clone();
            let (w, b, err) = (w.clone(), b.clone(), err.clone());
            work(
                Some(&log),
                move |log| import_profile(&sess, &profile, log),
                move |ok| {
                    b.set_sensitive(true);
                    if ok {
                        w.nav.push(&done_page(&w));
                    } else {
                        err.set_text("Copying failed (see above). You can skip this step by switching it off.");
                        err.set_visible(true);
                    }
                },
            );
        });
    }
    page
}

// Step 6: done.
fn done_page(w: &Rc<Wizard>) -> adw::NavigationPage {
    let content = box_v();
    content.append(&intro(
        "emblem-ok-symbolic",
        "Your Bouncer Is Ready",
        "zchat-core now stays connected for you. When zchat attaches it shows what you missed. Close zchat (or /detach) whenever you like — the bouncer keeps going.",
    ));
    let g = adw::PreferencesGroup::new();
    let use_it = adw::SwitchRow::builder()
        .title("Use the bouncer")
        .subtitle("zchat restarts and attaches to it instead of connecting directly")
        .active(true)
        .build();
    g.add(&use_it);
    content.append(&g);
    let finish = gtk::Button::with_label("Finish");
    let page = wiz_page("Done", "done", &content, &finish);
    {
        let w = w.clone();
        finish.connect_clicked(move |_| {
            let mut link = w.link.borrow().clone();
            link.enabled = use_it.is_active();
            link.setup_hint = false;
            w.dialog.close();
            (w.on_finish)(link, use_it.is_active());
        });
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_offer_ignores_the_commit() {
        assert!(!versions_differ("0.2.1 (f2a5959)", "0.2.1"));
        assert!(!versions_differ("0.2.1", "0.2.1"));
        assert!(versions_differ("0.2.0 (e754d9c)", "0.2.1"));
        assert!(versions_differ("", "0.2.1"));
    }

    #[test]
    fn core_targets_by_uname() {
        assert_eq!(core_target("x86_64\n").unwrap().0, "x86_64");
        assert_eq!(core_target("arm64").unwrap().0, "aarch64");
        assert_eq!(
            core_target("aarch64").unwrap().1,
            "aarch64-unknown-linux-musl"
        );
        assert_eq!(
            core_target("armv7l").unwrap().1,
            "armv7-unknown-linux-musleabihf"
        );
        assert_eq!(core_target("armv8l").unwrap().0, "armv7");
        assert!(core_target("armv6l").is_none());
        assert_eq!(
            core_target("riscv64").unwrap().1,
            "riscv64gc-unknown-linux-musl"
        );
        assert_eq!(core_target("ppc64le").unwrap().0, "ppc64le");
        assert!(core_target("mips").is_none());
        assert!(no_build_message("armv6l").contains("no core build"));
    }

    #[test]
    fn strips_escapes() {
        assert_eq!(clean("ok\x1b[2Jhi\x07\tx"), "ok[2Jhi\tx");
    }

    #[test]
    fn parses_addresses() {
        assert_eq!(
            parse_address("example.org"),
            (None, "example.org".into(), None)
        );
        assert_eq!(
            parse_address(" me@example.org:2222 "),
            (Some("me".into()), "example.org".into(), Some(2222))
        );
        assert_eq!(
            parse_address("ssh://me@example.org:22/"),
            (Some("me".into()), "example.org".into(), Some(22))
        );
        assert_eq!(
            parse_address("[::1]:2200"),
            (None, "::1".into(), Some(2200))
        );
        assert_eq!(parse_address("fe80::1"), (None, "fe80::1".into(), None));
        let l = CoreLink {
            host: "h".into(),
            user: "u".into(),
            port: 2222,
            ..CoreLink::default()
        };
        assert_eq!(format_address(&l), "u@h:2222");
        assert_eq!(
            parse_address(&format_address(&l)),
            (Some("u".into()), "h".into(), Some(2222))
        );
    }

    #[test]
    fn parses_remote_info() {
        let out: Vec<String> = [
            "x86_64",
            "@@",
            "zchat-core 0.1.0 (x86_64)",
            "@@",
            "zchat-core 0.1.0 running — 1 network(s) connected, 2 configured",
            "  ● Libera as me (3 channels)",
            "@@",
            "ActiveState=active",
            "ActiveEnterTimestamp=Mon 2026-12-21 10:00:00 CET",
            "@@",
            "no",
            "@@",
            "me",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let i = parse_remote_info(&out);
        assert_eq!(i.arch, "x86_64");
        assert_eq!(i.version.as_deref(), Some("0.1.0"));
        assert!(i.running);
        assert_eq!(i.configured_networks(), 2);
        assert_eq!(i.service, "active");
        assert_eq!(i.linger, Some(false));
        assert_eq!(i.linger_command(), "sudo loginctl enable-linger me");
        // Nothing installed: empty sections.
        let i = parse_remote_info(&[
            "aarch64".into(),
            "@@".into(),
            "@@".into(),
            "@@".into(),
            "@@".into(),
            "@@".into(),
            "u".into(),
        ]);
        assert_eq!(i.version, None);
        assert!(!i.running);
        assert_eq!(i.user, "u");
        assert_eq!(i.os, "Linux");
        assert_eq!(i.packaged, None);
        // A FreeBSD server with a packaged core.
        let i = parse_remote_info(&[
            "amd64".into(),
            "@@".into(),
            "@@".into(),
            "@@".into(),
            "@@".into(),
            "@@".into(),
            "u".into(),
            "@@".into(),
            "FreeBSD".into(),
            "@@".into(),
            "/usr/local/bin/zchat-core".into(),
        ]);
        assert_eq!(i.os, "FreeBSD");
        assert_eq!(i.packaged.as_deref(), Some("/usr/local/bin/zchat-core"));
    }
}
