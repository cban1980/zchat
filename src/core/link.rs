//! Client side of bouncer mode: runs `ssh host zchat-core attach`, speaks the
//! [`super::proto`] protocol over its stdin/stdout, and presents the core to
//! the UI exactly like the local IRC core (same command/event channels).
//! Reconnects with backoff when the link drops.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use super::proto::{line, FromCore, ToCore, PROTOCOL, REVISION};
use crate::config::CoreLink;
use crate::event::{AppEvent, NetCommand, NetEvent};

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
        let _ = ui_tx
            .send(status(
                false,
                format!("Attaching to zchat core on {}…", link.host),
            ))
            .await;
        let (welcomed, reason) = session(&cmd_rx, &ui_tx, &link).await;
        if welcomed {
            attempt = 0;
        }
        let delay = delays[attempt.min(delays.len() - 1)];
        attempt += 1;
        let _ = ui_tx
            .send(status(false, format!("{reason} — retrying in {delay}s")))
            .await;
        // Drop commands typed while detached, telling the user.
        let deadline = tokio::time::sleep(Duration::from_secs(delay));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                c = cmd_rx.recv() => match c {
                    Ok((net, _)) => { let _ = ui_tx.send((net, AppEvent::Error("Not attached to the core — command dropped".into()))).await; }
                    Err(_) => return,
                }
            }
        }
    }
}

/// One attach attempt; returns (got a Welcome, why it ended).
async fn session(
    cmd_rx: &async_channel::Receiver<NetCommand>,
    ui_tx: &async_channel::Sender<NetEvent>,
    link: &CoreLink,
) -> (bool, String) {
    if link.host.trim().is_empty() {
        return (
            false,
            "No core host configured (Bouncer Core settings)".into(),
        );
    }
    let remote = format!("{} attach", link.remote_bin());
    let mut child = match tokio::process::Command::new("ssh")
        .args(link.ssh_command(&remote))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return (false, format!("Could not run ssh: {e}")),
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
        revision: REVISION,
    };
    if stdin.write_all(line(&hello).as_bytes()).await.is_err() {
        return (false, "ssh exited".into());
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
                        let _ = ui_tx.send((0, AppEvent::CoreStatus { connected: true, message: format!("Attached to zchat-core {} on {}", w.core_version, link.host) })).await;
                        (0, AppEvent::CoreWelcome(Box::new(w)))
                    }
                    FromCore::Backlog { net, ts, ev } => (net, AppEvent::Replay { ts, ev: Box::new(ev) }),
                    FromCore::BacklogDone => (0, AppEvent::ReplayDone),
                    FromCore::Event { net, ev, .. } => (net, ev),
                    FromCore::Error { message } => { core_error = Some(message.clone()); (0, AppEvent::Error(format!("core: {message}"))) }
                };
                if ui_tx.send(out).await.is_err() {
                    return (welcomed, "UI closed".into());
                }
            }
            c = cmd_rx.recv() => {
                let Ok((net, cmd)) = c else { return (welcomed, "UI closed".into()) };
                if stdin.write_all(line(&ToCore::Cmd { net, cmd }).as_bytes()).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = child.wait().await;
    let err = err_task.await.unwrap_or_default();
    let reason = core_error
        .or_else(|| {
            err.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| format!("ssh: {}", l.trim()))
        })
        .unwrap_or_else(|| "Link to the core closed".into());
    (welcomed, reason)
}
