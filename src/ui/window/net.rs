//! Talking to the IRC core: sending, connecting, certificates.

use std::collections::HashMap;

use crate::config::TlsVerify;
use crate::event::{ClientCommand, ConnectParams, NetId};
use crate::irc::tls::{normalize_fp, pretty_fp};

use super::*;

/// The server's ISUPPORT settings for `net` (defaults if unknown), as
/// last announced: the same ones buffer and member keys are folded with.
pub(in crate::ui) fn isupport(_state: &Shared, net: NetId) -> crate::irc::Isupport {
    (*net_isupport(net)).clone()
}

/// Remember that zchat itself asked for `target`'s modes, so the reply
/// only updates the status bar instead of being printed.
pub(in crate::ui) fn quiet_query(state: &Shared, net: NetId, target: &str) {
    state
        .borrow_mut()
        .quiet_modes
        .insert(format!("{net}/{}", fold(net, target)));
}

pub(in crate::ui) fn take_quiet(state: &Shared, net: NetId, target: &str) -> bool {
    state
        .borrow_mut()
        .quiet_modes
        .remove(&format!("{net}/{}", fold(net, target)))
}

pub(in crate::ui) fn send_to(state: &Shared, net: NetId, cmd: ClientCommand) {
    if net == GLOBAL {
        sys_err(
            state,
            GLOBAL,
            STATUS,
            "Not connected to a network here — switch to a network's buffer or /server.",
        );
        return;
    }
    // Scripts may rewrite or drop the IRC lines zchat sends.
    let cmd = match cmd {
        ClientCommand::Raw(_) | ClientCommand::Privmsg { .. } | ClientCommand::Notice { .. } => {
            let line = cmd.to_line().unwrap_or_default();
            let target = match &cmd {
                ClientCommand::Privmsg { target, .. } | ClientCommand::Notice { target, .. } => {
                    target.clone()
                }
                _ => STATUS.to_string(),
            };
            match crate::scripting::modify("send", net, &target, &line, &[]) {
                None => return,
                Some(new) if new == line => cmd,
                Some(new) => ClientCommand::Raw(new),
            }
        }
        other => other,
    };
    if let ClientCommand::Privmsg { target, text } = &cmd {
        crate::ui::talk::said(state, net, target, text);
    }
    expect_echo(state, net, &cmd);
    let tx = state.borrow().cmd_tx.clone();
    let _ = tx.send_blocking((net, cmd));
}

/// Bouncer mode: the core echoes our own messages back with its timestamp.
/// Remember what we sent so the echo isn't printed a second time.
fn expect_echo(state: &Shared, net: NetId, cmd: &ClientCommand) {
    let (ClientCommand::Privmsg { target, text } | ClientCommand::Notice { target, text }) = cmd
    else {
        return;
    };
    let mut st = state.borrow_mut();
    // Same rules as the core's: CTCP replies and the like aren't echoed.
    if !st.remote || (text.starts_with('\x01') && !text.starts_with("\x01ACTION ")) {
        return;
    }
    let shown = crate::automation::mask_secrets(target, text).unwrap_or_else(|| text.clone());
    let q = &mut st.pending_own;
    while q.front().is_some_and(|e| e.3.elapsed().as_secs() > 60) || q.len() >= 64 {
        q.pop_front();
    }
    q.push_back((net, fold(net, target), shown, Instant::now()));
}

/// Connect `params`. `net`: reuse that network slot (reconnect/switch server);
/// `None`: reuse a slot with the same network name, or open a new one.
pub(in crate::ui) fn start_connect(
    state: &Shared,
    net: Option<NetId>,
    params: ConnectParams,
) -> NetId {
    let id = {
        let mut st = state.borrow_mut();
        let id = net
            .filter(|n| *n != GLOBAL)
            .or_else(|| {
                st.nets
                    .iter()
                    .find(|(_, n)| n.name.eq_ignore_ascii_case(&params.network.name))
                    .map(|(id, _)| *id)
            })
            .unwrap_or_else(|| {
                let id = st.next_net;
                st.next_net += 1;
                id
            });
        let ns = st.nets.entry(id).or_insert_with(|| NetState {
            name: params.network.name.clone(),
            nick: params.nick.clone(),
            connected: false,
            auto_away: false,
            rejected_fp: None,
            params: None,
            usermodes: String::new(),
            hosts: HashMap::new(),
            away: false,
            info: Default::default(),
        });
        ns.name = params.network.name.clone();
        ns.nick = params.nick.clone();
        ns.params = Some(params.clone());
        id
    };
    ensure_buffer(state, id, STATUS, BufKind::Status);
    if let Some(b) = state.borrow().buffer(id, STATUS) {
        b.label.set_text(&params.network.name);
    }
    switch_to(state, id, STATUS);
    let tx = state.borrow().cmd_tx.clone();
    let _ = tx.send_blocking((id, ClientCommand::Connect(params)));
    update_tray(state);
    id
}

/// Connect a configured network by name. `new_slot` forces a separate
/// connection even if one with the same name exists.
pub(in crate::ui) fn connect_network(state: &Shared, name: &str, new_slot: bool) -> bool {
    let cfg = state.borrow().config.clone();
    let Some(netcfg) = cfg.network(name) else {
        return false;
    };
    if netcfg.servers.is_empty() {
        sys_err(
            state,
            GLOBAL,
            STATUS,
            &format!(
                "{} has no servers — add one in the Network List.",
                netcfg.name
            ),
        );
        return false;
    }
    let params = ConnectParams::new(&cfg, netcfg);
    let slot = if new_slot {
        let mut st = state.borrow_mut();
        let id = st.next_net;
        st.next_net += 1;
        Some(id)
    } else {
        None
    };
    start_connect(state, slot, params);
    true
}

/// Pin the last rejected (or given) fingerprint for `net`'s network.
pub(in crate::ui) fn trust_cert(state: &Shared, engine: &Engine, net: NetId, fp: Option<&str>) {
    let (name, rejected) = {
        let st = state.borrow();
        let Some(n) = st.nets.get(&net) else {
            drop(st);
            return sys_err(
                state,
                net,
                STATUS,
                "/trustcert must be used in a network's buffer.",
            );
        };
        (n.name.clone(), n.rejected_fp.clone())
    };
    let Some(fp) = fp.map(normalize_fp).filter(|f| f.len() == 64).or(rejected) else {
        return sys_err(
            state,
            net,
            STATUS,
            "usage: /trustcert [sha256-fingerprint] — no rejected certificate to trust yet",
        );
    };
    let mut cfg = state.borrow().config.clone();
    let Some(n) = cfg.network_mut(&name) else {
        return sys_err(state, net, STATUS, &format!("{name} is not a configured network — add it in the Network List to pin certificates."));
    };
    let old: Vec<String> = n
        .tls_fingerprints
        .iter()
        .map(|f| pretty_fp(&normalize_fp(f)))
        .collect();
    if n.tls_fingerprints.iter().any(|f| normalize_fp(f) == fp) {
        return sys(
            state,
            net,
            STATUS,
            &format!("{} is already pinned for {name}.", pretty_fp(&fp)),
        );
    }
    n.tls_fingerprints.push(pretty_fp(&fp));
    if n.tls_verify == TlsVerify::Insecure {
        n.tls_verify = TlsVerify::System;
    }
    apply_config(state, engine, cfg);
    sys_err(
        state,
        net,
        STATUS,
        "Warning: a pinned certificate is accepted even if it fails normal verification (wrong host name, unknown CA). \
         Only keep this pin if you checked the fingerprint with the network operators — otherwise someone may be intercepting \
         the connection. Remove it under Network List → TLS.",
    );
    if old.is_empty() {
        sys(state, net, STATUS, "Previously pinned: none");
    } else {
        for o in &old {
            sys(state, net, STATUS, &format!("Previously pinned: {o}"));
        }
    }
    sys(
        state,
        net,
        STATUS,
        &format!(
            "Newly pinned:      {} for {name}. /reconnect to use it.",
            pretty_fp(&fp)
        ),
    );
}
