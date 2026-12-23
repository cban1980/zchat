//! Keeping the daemon running without root: `zchat-core install` writes a
//! systemd user unit and enables lingering, or, without a systemd user
//! instance, adds an `@reboot` crontab entry.
//!
//! Without a service manager the core runs detached and logs to
//! `<data dir>/core.log`. Packages also ship a systemd template
//! (`packaging/systemd`) for running it as a system service.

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
fn run(args: &[&str]) -> bool {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]);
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
    if quiet(&["systemctl", "--user", "start", "zchat-core.service"]) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = spawn_detached(&exe);
    }
}

/// Where to look when the core does not come up.
pub fn log_hint() -> String {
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
/// run this.
pub fn control(verb: &str) -> Result<()> {
    if systemd_user()
        && dirs::config_dir().is_some_and(|c| c.join("systemd/user/zchat-core.service").is_file())
    {
        if run(&["systemctl", "--user", verb, "zchat-core.service"]) {
            return Ok(());
        }
        bail!("systemctl --user {verb} zchat-core.service failed");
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

fn systemd_user() -> bool {
    output(&["systemctl", "--user", "is-system-running"]).is_some()
        || Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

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

fn install_for(exe: &Path) -> Result<()> {
    if install_systemd(exe)? {
        return Ok(());
    }
    println!("no systemd user instance");
    install_cron(exe)?;
    restart_detached(exe)
}

// ----------------------------------------------------------------- cron ----

/// A crontab `@reboot` entry: the non-root way to start at boot without
/// systemd.
fn install_cron(exe: &Path) -> Result<()> {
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
    let _ = Command::new("pkill")
        .args([
            "-TERM",
            "-u",
            &crate::platform::user_name(),
            "-f",
            "zchat-core serve",
        ])
        .status();
    for _ in 0..25 {
        if !ipc::is_running_blocking() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unit_quotes_the_binary_path() {
        assert!(super::UNIT.contains("ExecStart=\"{exe}\" serve"));
    }
}
