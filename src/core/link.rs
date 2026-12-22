//! Client side of bouncer mode: runs `ssh host zchat-core attach`, speaks the
//! [`super::proto`] protocol over its stdin/stdout, and presents the core to
//! the UI exactly like the local IRC core (same command/event channels).
//! Reconnects with backoff when the link drops.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

use super::proto::{line, read_line, FromCore, ToCore, MAX_FROM_CORE, PROTOCOL, REVISION};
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
    let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
    let mut buf = Vec::new();
    let stderr = child.stderr.take().expect("piped");
    let err_task = tokio::spawn(async move {
        // Only the tail matters (the last line is shown); cap what we keep.
        let mut s = Vec::new();
        let _ = stderr.take(64 * 1024).read_to_end(&mut s).await;
        String::from_utf8_lossy(&s).into_owned()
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
            l = read_line(&mut stdout, &mut buf, MAX_FROM_CORE) => {
                let l = match l {
                    Ok(Some(l)) => l,
                    Ok(None) => break,
                    Err(e) => { core_error = Some(format!("bad data from the core: {e}")); break }
                };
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
                    FromCore::Backlog { net, ts, ev } if accepted_from_core(&ev) => (net, AppEvent::Replay { ts, ev: Box::new(ev) }),
                    FromCore::BacklogDone => (0, AppEvent::ReplayDone),
                    FromCore::Event { net, ev, .. } if accepted_from_core(&ev) => (net, ev),
                    FromCore::Backlog { ev, .. } | FromCore::Event { ev, .. } => {
                        log::warn!("ignoring a {} event from the core", variant_name(&ev));
                        continue;
                    }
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

/// The bouncer protocol is a privilege boundary: the core (or whoever
/// controls the account it runs under) may only send events that describe
/// IRC — never ones the UI would execute (`RunCommand`, `ScriptCommand`),
/// script output, link control, or config changes the core handles itself.
fn accepted_from_core(ev: &AppEvent) -> bool {
    use AppEvent as E;
    match ev {
        // History: one level, and only of acceptable events.
        E::Replay { ev, .. } => !matches!(**ev, E::Replay { .. }) && accepted_from_core(ev),
        E::Connecting { .. }
        | E::Connected { .. }
        | E::Registered { .. }
        | E::Disconnected { .. }
        | E::Reconnecting { .. }
        | E::NickInUse { .. }
        | E::Sasl { .. }
        | E::Kick { .. }
        | E::Mode { .. }
        | E::Privmsg { .. }
        | E::Notice { .. }
        | E::Join { .. }
        | E::Part { .. }
        | E::Quit { .. }
        | E::NickChange { .. }
        | E::Topic { .. }
        | E::Names { .. }
        | E::Numeric { .. }
        | E::ServerText(_)
        | E::TlsInfo { .. }
        | E::CertRejected { .. }
        | E::Invite { .. }
        | E::Away { .. }
        | E::Isupport(_)
        | E::Caps(_)
        | E::Lag { .. }
        | E::UserState { .. }
        | E::Monitor { .. }
        | E::Netsplit { .. }
        | E::Error(_) => true,
        // The core persists TOFU pins and STS itself.
        E::CertTrusted { .. }
        | E::StsUpgrade { .. }
        | E::RunCommand(_)
        | E::Script { .. }
        | E::ScriptCommand { .. }
        | E::CoreStatus { .. }
        | E::CoreWelcome(_)
        | E::ReplayDone => false,
    }
}

fn variant_name(ev: &AppEvent) -> String {
    serde_json::to_value(ev)
        .ok()
        .and_then(|v| match v {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Object(m) => m.keys().next().cloned(),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_cannot_make_the_client_run_commands() {
        let bad = [
            AppEvent::RunCommand("rb system('x')".into()),
            AppEvent::ScriptCommand {
                buffer: None,
                line: "/rb 1".into(),
            },
            AppEvent::Replay {
                ts: 0,
                ev: Box::new(AppEvent::RunCommand("x".into())),
            },
            AppEvent::Replay {
                ts: 0,
                ev: Box::new(AppEvent::Replay {
                    ts: 0,
                    ev: Box::new(AppEvent::Error("x".into())),
                }),
            },
            AppEvent::ReplayDone,
            AppEvent::CertTrusted {
                network: "n".into(),
                fingerprint: "aa".into(),
            },
        ];
        for ev in bad {
            assert!(!accepted_from_core(&ev), "{ev:?}");
        }
        assert!(accepted_from_core(&AppEvent::Replay {
            ts: 0,
            ev: Box::new(AppEvent::Error("x".into())),
        }));
        assert_eq!(variant_name(&AppEvent::ReplayDone), "ReplayDone");
        assert_eq!(variant_name(&AppEvent::Lag { ms: 1 }), "Lag");
    }
}
