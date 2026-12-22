//! Client side of bouncer mode: runs `ssh host zchat-core attach`, speaks the
//! [`super::proto`] protocol over its stdin/stdout, and presents the core to
//! the UI exactly like the local IRC core (same command/event channels).
//! Reconnects with backoff when the link drops; after a refused login it
//! waits for [`retry_now`] instead (so a password isn't asked for in a loop).

use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use super::proto::{line, FromCore, ToCore, PROTOCOL};
use crate::config::CoreLink;
use crate::event::{AppEvent, NetCommand, NetEvent};
use crate::sshauth;

/// What the link is doing right now (for the Bouncer settings page).
#[derive(Clone, Debug, Default)]
pub struct LinkStatus {
    /// Bouncer mode is running in this process.
    pub active: bool,
    pub attached: bool,
    pub message: String,
    pub core_version: Option<String>,
    /// Networks connected / configured on the core at attach time.
    pub networks: (usize, usize),
    pub since: Option<Instant>,
    /// The last attempt failed at login; waiting for [`retry_now`].
    pub auth_failed: bool,
}

static STATUS: Mutex<Option<LinkStatus>> = Mutex::new(None);
static RETRY: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The link's current state (`active == false` when not in bouncer mode).
pub fn status() -> LinkStatus {
    STATUS.lock().unwrap().clone().unwrap_or_default()
}

fn set_status(f: impl FnOnce(&mut LinkStatus)) {
    let mut s = STATUS.lock().unwrap();
    f(s.get_or_insert_with(|| LinkStatus {
        active: true,
        ..Default::default()
    }));
}

/// Reconnect now instead of waiting out the backoff (or a failed login).
pub fn retry_now() {
    RETRY.notify_one();
}

pub async fn run(
    cmd_rx: async_channel::Receiver<NetCommand>,
    ui_tx: async_channel::Sender<NetEvent>,
    link: CoreLink,
) {
    let status =
        |connected: bool, message: String| (0, AppEvent::CoreStatus { connected, message });
    let delays = [2u64, 5, 10, 30, 60];
    let mut attempt = 0usize;
    loop {
        set_status(|s| s.message = format!("Attaching to {}…", link.host));
        let _ = ui_tx
            .send(status(
                false,
                format!("Attaching to zchat core on {}…", link.host),
            ))
            .await;
        let (welcomed, reason, auth_failed) = session(&cmd_rx, &ui_tx, &link).await;
        if welcomed {
            attempt = 0;
        }
        let delay = delays[attempt.min(delays.len() - 1)];
        attempt += 1;
        set_status(|s| {
            s.attached = false;
            s.since = None;
            s.auth_failed = auth_failed;
            s.message = reason.clone();
        });
        // A refused login won't fix itself (and would ask for the password
        // again and again): wait until the user retries.
        let (msg, delay) = if auth_failed {
            (
                format!(
                    "{reason} — not retrying; fix the login in Bouncer settings, then Reconnect"
                ),
                24 * 3600,
            )
        } else {
            (format!("{reason} — retrying in {delay}s"), delay)
        };
        let _ = ui_tx.send(status(false, msg)).await;
        // Drop commands typed while detached, telling the user.
        let deadline = tokio::time::sleep(Duration::from_secs(delay));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                _ = RETRY.notified() => break,
                c = cmd_rx.recv() => match c {
                    Ok((net, _)) => { let _ = ui_tx.send((net, AppEvent::Error("Not attached to the core — command dropped".into()))).await; }
                    Err(_) => return,
                }
            }
        }
    }
}

/// One attach attempt; returns (got a Welcome, why it ended, login refused).
async fn session(
    cmd_rx: &async_channel::Receiver<NetCommand>,
    ui_tx: &async_channel::Sender<NetEvent>,
    link: &CoreLink,
) -> (bool, String, bool) {
    if let Err(e) = link.validate() {
        return (false, format!("{e} (Bouncer settings)"), true);
    }
    let remote = format!("{} attach", link.remote_bin());
    let mut child =
        match tokio::process::Command::from(sshauth::command(link, &remote, None, false))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return (false, format!("Could not run ssh: {e}"), false),
        };
    let mut stdin = child.stdin.take().expect("piped");
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut stderr = child.stderr.take().expect("piped");
    let err_task = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });

    let hello = ToCore::Hello {
        protocol: PROTOCOL,
        client: format!("zchat {}", env!("CARGO_PKG_VERSION")),
        backlog: link.backlog_lines,
    };
    if stdin.write_all(line(&hello).as_bytes()).await.is_err() {
        return (false, "ssh exited".into(), false);
    }

    let mut welcomed = false;
    let mut core_error: Option<String> = None;
    loop {
        tokio::select! {
            l = lines.next_line() => {
                let Ok(Some(l)) = l else { break };
                let msg = match serde_json::from_str::<FromCore>(&l) {
                    Ok(m) => m,
                    Err(e) => { log::warn!("bad line from core: {e}"); continue; }
                };
                let out = match msg {
                    FromCore::Welcome(w) => {
                        welcomed = true;
                        set_status(|s| {
                            s.attached = true;
                            s.auth_failed = false;
                            s.since = Some(Instant::now());
                            s.core_version = Some(w.core_version.clone());
                            s.networks = (w.nets.iter().filter(|n| n.connected).count(), w.networks.len());
                            s.message = format!("Attached to zchat-core {} on {}", w.core_version, link.host);
                        });
                        let _ = ui_tx.send((0, AppEvent::CoreStatus { connected: true, message: format!("Attached to zchat-core {} on {}", w.core_version, link.host) })).await;
                        (0, AppEvent::CoreWelcome(Box::new(w)))
                    }
                    FromCore::Backlog { net, ts, ev } => (net, AppEvent::Replay { ts, ev: Box::new(ev) }),
                    FromCore::BacklogDone => (0, AppEvent::ReplayDone),
                    FromCore::Event { net, ev, .. } => (net, ev),
                    FromCore::Error { message } => { core_error = Some(message.clone()); (0, AppEvent::Error(format!("core: {message}"))) }
                };
                if ui_tx.send(out).await.is_err() {
                    return (welcomed, "UI closed".into(), false);
                }
            }
            c = cmd_rx.recv() => {
                let Ok((net, cmd)) = c else { return (welcomed, "UI closed".into(), false) };
                if stdin.write_all(line(&ToCore::Cmd { net, cmd }).as_bytes()).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = child.wait().await;
    let err = err_task.await.unwrap_or_default();
    let auth_failed = !welcomed && err.lines().any(sshauth::is_auth_failure);
    let reason = core_error
        .or_else(|| {
            err.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| format!("ssh: {}", sshauth::explain(l, link.port)))
        })
        .unwrap_or_else(|| "Link to the core closed".into());
    (welcomed, reason, auth_failed)
}
