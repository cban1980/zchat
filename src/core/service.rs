//! Keeping the daemon running, per operating system, without root:
//!
//! | OS | `zchat-core install` |
//! |---|---|
//! | Linux with a systemd user instance | user unit + lingering |
//! | macOS | LaunchAgent in `~/Library/LaunchAgents` |
//! | Linux without systemd, FreeBSD, OpenBSD, NetBSD, DragonFly | `@reboot` crontab entry |
//! | illumos / Solaris | started now; SMF manifest in packaging/illumos for boot |
//! | Windows | Task Scheduler task at logon |
//!
//! Without a service manager the core runs detached and logs to
//! `<data dir>/core.log`. Packages also ship system services (rc.d, OpenRC,
//! runit, SMF, systemd templates) under `packaging/`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Result};

use super::ipc;
use super::server::data_dir;

/// Where a core started without a service manager writes its log.
pub fn log_path() -> PathBuf {
    data_dir().join("core.log")
}

/// Run `args`, echoing stderr indented; whether it succeeded.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn run(args: &[&str]) -> bool {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]);
    crate::platform::no_console(&mut c);
    match c.output() {
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                println!("  {}", err.trim());
            }
            o.status.success()
        }
        Err(e) => {
            println!("  {}: {e}", args[0]);
            false
        }
    }
}

#[cfg(unix)]
fn output(args: &[&str]) -> Option<String> {
    let o = Command::new(args[0])
        .args(&args[1..])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Start `exe serve` in the background, detached from this session, with
/// its output appended to [`log_path`].
pub fn spawn_detached(exe: &Path) -> std::io::Result<()> {
    let dir = data_dir();
    crate::platform::create_private_dir(&dir)?;
    let log =
        crate::platform::private_options(std::fs::OpenOptions::new().create(true).append(true))
            .open(log_path())?;
    let mut c = Command::new(exe);
    c.arg("serve")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    crate::platform::detach(&mut c).spawn()?;
    Ok(())
}

/// Run `args` silently; whether it succeeded.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn quiet(args: &[&str]) -> bool {
    Command::new(args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Make sure a daemon is (being) started: ask the service manager, or
/// start one detached. Used by `attach` when nothing answers — so it must
/// not print: stdout is the protocol channel there.
pub fn start() {
    #[cfg(target_os = "linux")]
    if quiet(&["systemctl", "--user", "start", "zchat-core.service"]) {
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(uid) = uid() {
        if quiet(&[
            "launchctl",
            "kickstart",
            &format!("gui/{uid}/{LAUNCHD_LABEL}"),
        ]) || quiet(&[
            "launchctl",
            "kickstart",
            &format!("user/{uid}/{LAUNCHD_LABEL}"),
        ]) {
            return;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = spawn_detached(&exe);
    }
}

/// Where to look when the core does not come up.
pub fn log_hint() -> String {
    #[cfg(target_os = "linux")]
    if systemd_user() {
        return "journalctl --user -u zchat-core".into();
    }
    format!("{}", log_path().display())
}

/// Install (or update) the per-user service and (re)start the core.
pub fn install() -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    install_for(&exe)?;
    // Wait for the endpoint so the caller can attach right away.
    for _ in 0..25 {
        if ipc::is_running_blocking() {
            println!("core is up");
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    bail!("the core did not come up — check: {}", log_hint())
}

/// `zchat-core start|stop|restart`: through the service manager that
/// `install` used, else directly. The client's Start/Stop/Restart buttons
/// run this, so they work on every OS.
pub fn control(verb: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    if systemd_user()
        && dirs::config_dir().is_some_and(|c| c.join("systemd/user/zchat-core.service").is_file())
    {
        if run(&["systemctl", "--user", verb, "zchat-core.service"]) {
            return Ok(());
        }
        bail!("systemctl --user {verb} zchat-core.service failed");
    }
    #[cfg(target_os = "macos")]
    if let Some(uid) = uid() {
        for domain in [format!("gui/{uid}"), format!("user/{uid}")] {
            let svc = format!("{domain}/{LAUNCHD_LABEL}");
            let ok = match verb {
                "start" => quiet(&["launchctl", "kickstart", &svc]),
                "restart" => quiet(&["launchctl", "kickstart", "-k", &svc]),
                _ => quiet(&["launchctl", "kill", "TERM", &svc]),
            };
            if ok {
                return Ok(());
            }
        }
    }
    let exe = std::env::current_exe()?;
    match verb {
        "start" if ipc::is_running_blocking() => println!("already running"),
        "start" => spawn_detached(&exe)?,
        "stop" => stop_running(),
        _ => restart_detached(&exe)?,
    }
    Ok(())
}

/// `zchat-core log [N]`: the last `n` lines of the core's log (the user
/// journal under systemd, else [`log_path`]).
pub fn print_log(n: usize) -> Result<()> {
    #[cfg(target_os = "linux")]
    if systemd_user() {
        let lines = n.to_string();
        let st = Command::new("journalctl")
            .args(["--user", "-u", "zchat-core.service", "-n", &lines])
            .args(["--no-pager", "-o", "short-iso"])
            .status();
        if st.is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    let text = std::fs::read_to_string(log_path()).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    for l in &all[all.len().saturating_sub(n)..] {
        println!("{l}");
    }
    Ok(())
}

// ------------------------------------------------------------- systemd ----

#[cfg(target_os = "linux")]
pub(crate) const UNIT: &str = "[Unit]
Description=zchat IRC core (bouncer)
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=\"{exe}\" serve
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
";

#[cfg(target_os = "linux")]
fn systemd_user() -> bool {
    output(&["systemctl", "--user", "is-system-running"]).is_some()
        || Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

#[cfg(target_os = "linux")]
fn install_systemd(exe: &Path) -> Result<bool> {
    let Some(config) = dirs::config_dir() else {
        return Ok(false);
    };
    if !systemd_user() {
        return Ok(false);
    }
    let unit_dir = config.join("systemd/user");
    std::fs::create_dir_all(&unit_dir)?;
    let unit = unit_dir.join("zchat-core.service");
    // systemd: quote the path, escape '%' specifiers and quotes/backslashes.
    let exe_q = exe
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    std::fs::write(&unit, UNIT.replace("{exe}", &exe_q))?;
    println!("wrote {}", unit.display());
    if !run(&["systemctl", "--user", "daemon-reload"]) {
        return Ok(false);
    }
    run(&["systemctl", "--user", "enable", "zchat-core.service"]);
    if run(&["systemctl", "--user", "restart", "zchat-core.service"]) {
        println!("service started (systemctl --user status zchat-core)");
    } else {
        println!("could not start the service: journalctl --user -u zchat-core");
    }
    let user = crate::platform::user_name();
    let linger = output(&["loginctl", "show-user", &user, "-p", "Linger", "--value"]);
    if linger.is_some_and(|o| o.trim() == "yes") {
        println!("lingering already enabled — the core keeps running after logout");
    } else if run(&["loginctl", "enable-linger", &user]) {
        println!("enabled lingering — the core keeps running after logout and starts at boot");
    } else {
        println!("WARNING: could not enable lingering; ask an admin to run: sudo loginctl enable-linger {user}");
    }
    Ok(true)
}

#[cfg(target_os = "linux")]
fn install_for(exe: &Path) -> Result<()> {
    if install_systemd(exe)? {
        return Ok(());
    }
    println!("no systemd user instance");
    install_cron(exe)?;
    restart_detached(exe)
}

// -------------------------------------------------------------- launchd ----

#[cfg(target_os = "macos")]
const LAUNCHD_LABEL: &str = "io.github.cban1980.zchat-core";

#[cfg(target_os = "macos")]
fn uid() -> Option<String> {
    output(&["id", "-u"]).map(|s| s.trim().to_string())
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
pub(crate) fn launchd_plist(exe: &Path, log: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LAUNCHD_LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>serve</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>5</integer>
  <key>ProcessType</key><string>Background</string>
  <key>StandardOutPath</key><string>{}</string>
  <key>StandardErrorPath</key><string>{}</string>
</dict>
</plist>
"#,
        xml_escape(&exe.to_string_lossy()),
        xml_escape(&log.to_string_lossy()),
        xml_escape(&log.to_string_lossy()),
    )
}

#[cfg(target_os = "macos")]
fn install_for(exe: &Path) -> Result<()> {
    let Some(home) = dirs::home_dir() else {
        bail!("no home directory");
    };
    let dir = home.join("Library/LaunchAgents");
    std::fs::create_dir_all(&dir)?;
    crate::platform::create_private_dir(&data_dir())?;
    let plist = dir.join(format!("{LAUNCHD_LABEL}.plist"));
    std::fs::write(&plist, launchd_plist(exe, &log_path()))?;
    println!("wrote {}", plist.display());
    let uid = uid().unwrap_or_default();
    let p = plist.to_string_lossy();
    // A GUI login has the gui/<uid> domain; an ssh-only login has user/<uid>.
    for domain in [format!("gui/{uid}"), format!("user/{uid}")] {
        let _ = output(&["launchctl", "bootout", &domain, &p]);
        if run(&["launchctl", "bootstrap", &domain, &p]) {
            println!("LaunchAgent loaded in {domain} (launchctl print {domain}/{LAUNCHD_LABEL})");
            println!("note: LaunchAgents stop when you log out; on a Mac nobody logs into, use `brew services` (LaunchDaemon) instead");
            return Ok(());
        }
    }
    println!("could not load the LaunchAgent; starting the core in the background");
    restart_detached(exe)
}

// ----------------------------------------------------------------- cron ----

/// A crontab `@reboot` entry: the non-root way to start at boot on the BSDs
/// and on Linux without systemd.
#[cfg(all(unix, not(target_os = "macos")))]
fn install_cron(exe: &Path) -> Result<()> {
    if cfg!(any(target_os = "illumos", target_os = "solaris")) {
        println!("cron here has no @reboot: for start at boot, import packaging/illumos/zchat-core.xml (SMF)");
        return Ok(());
    }
    use crate::config::shell_quote;
    const MARK: &str = "# zchat-core";
    let entry = format!(
        "@reboot {} serve >>{} 2>&1 {MARK}",
        shell_quote(&exe.to_string_lossy()),
        shell_quote(&log_path().to_string_lossy())
    );
    let current = output(&["crontab", "-l"]).unwrap_or_default();
    let mut lines: Vec<&str> = current
        .lines()
        .filter(|l| !l.trim_end().ends_with(MARK))
        .collect();
    lines.push(&entry);
    let body = lines.join("\n") + "\n";
    let child = Command::new("crontab")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn();
    let ok = match child {
        Ok(mut c) => {
            use std::io::Write;
            let wrote = c
                .stdin
                .take()
                .is_some_and(|mut si| si.write_all(body.as_bytes()).is_ok());
            wrote && c.wait().is_ok_and(|s| s.success())
        }
        Err(_) => false,
    };
    if ok {
        println!("added an @reboot crontab entry — the core starts at boot (crontab -l)");
    } else {
        println!("WARNING: could not edit your crontab; the core will not start at boot");
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
fn install_for(exe: &Path) -> Result<()> {
    install_cron(exe)?;
    restart_detached(exe)
}

/// Stop a running core (so an updated binary takes over), then start it
/// detached.
fn restart_detached(exe: &Path) -> Result<()> {
    stop_running();
    spawn_detached(exe)?;
    println!(
        "started the core in the background (log: {})",
        log_path().display()
    );
    Ok(())
}

/// Ask a running core to quit (it saves state on SIGTERM). Matches
/// `… zchat-core serve` only, so this `install` process is spared.
fn stop_running() {
    if !ipc::is_running_blocking() {
        return;
    }
    #[cfg(unix)]
    let _ = Command::new("pkill")
        .args([
            "-TERM",
            "-u",
            &crate::platform::user_name(),
            "-f",
            "zchat-core serve",
        ])
        .status();
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args([
            "/F",
            "/IM",
            "zchat-core.exe",
            "/FI",
            &format!("PID ne {}", std::process::id()),
        ])
        .status();
    for _ in 0..25 {
        if !ipc::is_running_blocking() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

// -------------------------------------------------------------- Windows ----

#[cfg(windows)]
fn install_for(exe: &Path) -> Result<()> {
    let tr = format!("\"{}\" serve", exe.display());
    if run(&[
        "schtasks",
        "/Create",
        "/F",
        "/SC",
        "ONLOGON",
        "/TN",
        "zchat-core",
        "/TR",
        &tr,
    ]) {
        println!("added the scheduled task \"zchat-core\" (starts at logon)");
    } else {
        println!("WARNING: could not add a scheduled task; the core will not start at logon");
    }
    restart_detached(exe)
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn unit_quotes_the_binary_path() {
        assert!(super::UNIT.contains("ExecStart=\"{exe}\" serve"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn plist_escapes_paths() {
        let p = super::launchd_plist(
            std::path::Path::new("/a&b/zchat-core"),
            std::path::Path::new("/l"),
        );
        assert!(p.contains("<string>/a&amp;b/zchat-core</string>"));
    }
}
