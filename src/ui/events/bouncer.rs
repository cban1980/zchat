//! Attaching to a bouncer core: its welcome snapshot and the end of
//! the backlog replay.

use std::collections::HashMap;

use gtk::glib;

use crate::event::{ClientCommand, NetId};
use crate::ui::format;

use super::*;

/// Attached (or re-attached) to the core: rebuild networks from its state.
pub(in crate::ui) fn core_welcome(state: &Shared, w: zchat::core::proto::Welcome) {
    // Drop whatever we showed for the core's networks before.
    let old: Vec<NetId> = state.borrow().nets.keys().copied().collect();
    for net in old {
        let names: Vec<String> = state
            .borrow()
            .buffers
            .values()
            .filter(|b| b.net == net)
            .map(|b| b.name.clone())
            .collect();
        for n in names.iter().filter(|n| *n != STATUS) {
            remove_buffer(state, net, n);
        }
        remove_buffer(state, net, STATUS);
        state.borrow_mut().nets.remove(&net);
    }
    {
        let mut st = state.borrow_mut();
        st.config.identity = w.identity.clone();
        st.config.networks = w.networks.clone();
        st.next_net = w.nets.iter().map(|n| n.id + 1).max().unwrap_or(1).max(1);
        for n in &w.nets {
            st.nets.insert(
                n.id,
                NetState {
                    name: n.name.clone(),
                    nick: n.nick.clone(),
                    connected: false,
                    auto_away: false,
                    rejected_fp: None,
                    params: n.params.clone(),
                    usermodes: String::new(),
                    hosts: HashMap::new(),
                    away: false,
                    info: Default::default(),
                },
            );
        }
    }
    for n in &w.nets {
        ensure_buffer(state, n.id, STATUS, BufKind::Status);
        if let Some(b) = state.borrow().buffer(n.id, STATUS) {
            b.label.set_text(&n.name);
        }
        for c in &n.channels {
            ensure_buffer(state, n.id, &c.name, BufKind::Channel);
        }
    }
    state.borrow_mut().pending_welcome = Some(w);
    rebuild_networks_menu(state);
}

/// Backlog replayed: apply the core's current channel state on top.
pub(in crate::ui) fn core_replay_done(state: &Shared) {
    let Some(w) = state.borrow_mut().pending_welcome.take() else {
        return;
    };
    for n in &w.nets {
        {
            let mut st = state.borrow_mut();
            if let Some(ns) = st.nets.get_mut(&n.id) {
                ns.connected = n.connected;
                ns.nick = n.nick.clone();
                ns.info = n.info.clone();
            }
            for c in &n.channels {
                if let Some(b) = st.buffer_mut(n.id, &c.name) {
                    b.topic = format::strip(&c.topic);
                    b.joined = c.joined;
                    b.users = c
                        .users
                        .iter()
                        .map(|u| (strip_prefix(u).to_lowercase(), u.clone()))
                        .collect();
                }
            }
        }
        update_dot(state, n.id);
        if n.connected {
            // Modes aren't part of the core's snapshot: ask the server (via
            // the core) so the status bar can show them.
            quiet_query(state, n.id, &n.nick);
            send_to(state, n.id, ClientCommand::Raw(format!("MODE {}", n.nick)));
            for c in n.channels.iter().filter(|c| c.joined) {
                quiet_query(state, n.id, &c.name);
                send_to(state, n.id, ClientCommand::Raw(format!("MODE {}", c.name)));
            }
        }
    }
    let up = w.nets.iter().filter(|n| n.connected).count();
    sys(
        state,
        GLOBAL,
        STATUS,
        &format!(
            "Core state restored: {} network(s), {up} connected.",
            w.nets.len()
        ),
    );
    if !w.missed.is_empty() {
        sys(
            state,
            GLOBAL,
            STATUS,
            &format!(
                "While you were away ({} mention(s) / private message(s)):",
                w.missed.len()
            ),
        );
        for m in &w.missed {
            let when = glib::DateTime::from_unix_local(m.ts)
                .ok()
                .and_then(|d| d.format("%a %H:%M").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let line = format!(
                "{when}  [{} {}] <{}> {}",
                m.network, m.buffer, m.from, m.text
            );
            print(
                state,
                GLOBAL,
                STATUS,
                &[Part::T("★", "action"), Part::Tab, Part::Body(&line, "")],
                false,
            );
            if let Some(b) = state.borrow_mut().buffer_mut(m.net, &m.buffer) {
                b.highlights += 1;
                update_badge(b);
            }
        }
    }
    // Show something useful: the first joined channel.
    let first = w.nets.iter().find_map(|n| {
        n.channels
            .iter()
            .find(|c| c.joined)
            .map(|c| (n.id, c.name.clone()))
    });
    let cur_net = state.borrow().cur().map(|b| b.net);
    match first {
        Some((net, ch)) if cur_net == Some(GLOBAL) || cur_net.is_none() => {
            switch_to(state, net, &ch)
        }
        _ => {
            let key = state.borrow().current.clone();
            switch_to_key(state, &key);
        }
    }
    update_nick_button(state);
    rebuild_networks_menu(state);
    update_tray(state);
}
