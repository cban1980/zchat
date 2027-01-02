//! Attaching to a bouncer core: its welcome snapshot and the end of
//! the backlog replay.

use std::collections::HashMap;

use gtk::glib;

use crate::event::{ClientCommand, NetId};
use crate::format;

use super::*;

/// Attached (or re-attached) to the core: rebuild networks from its state.
///
/// A network we already show (same id and name) keeps its buffers, drafts
/// and scroll position: the replay that follows only adds what is newer
/// than what each buffer already shows. Networks that are gone or changed
/// are dropped.
pub(in crate::ui) fn core_welcome(state: &Shared, w: crate::core::proto::Welcome) {
    let old: Vec<(NetId, String)> = state
        .borrow()
        .nets
        .iter()
        .map(|(id, n)| (*id, n.name.clone()))
        .collect();
    for (net, name) in old {
        let same = w.nets.iter().any(|n| n.id == net && n.name == name);
        if same {
            for b in state
                .borrow_mut()
                .buffers
                .values_mut()
                .filter(|b| b.net == net)
            {
                b.wm.start_reconcile();
            }
            continue;
        }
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
        st.core_revision = Some(w.revision);
        if w.revision >= 4 {
            // The core left out the ones it knows; it may since have been
            // told (by another client) that one is open again.
            st.closed_queries.retain(|_, c| !c.sent);
        }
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
        // Keys of the replayed buffers follow the network's casemapping.
        if known_isupport(n) {
            update_net_isupport(state, n.id, &n.info.isupport);
        }
    }
    // The networks may have other ids now than when a query was closed.
    {
        let mut st = state.borrow_mut();
        st.closed_queries = std::mem::take(&mut st.closed_queries)
            .into_values()
            .filter_map(|mut c| {
                c.net = w.nets.iter().find(|n| n.name == c.network)?.id;
                Some((bkey(c.net, &c.nick), c))
            })
            .collect();
    }
    for n in &w.nets {
        ensure_buffer(state, n.id, STATUS, BufKind::Status);
        if let Some(b) = state.borrow().buffer(n.id, STATUS) {
            b.label.set_text(&n.name);
        }
        for c in &n.channels {
            ensure_buffer(state, n.id, &c.name, BufKind::Channel);
        }
        for q in &n.queries {
            if !state.borrow().closed_queries.contains_key(&bkey(n.id, q)) {
                ensure_buffer(state, n.id, q, BufKind::Query);
            }
        }
    }
    send_closed_queries(state);
    // The client's behavior settings (CTCP replies, away on detach, nick
    // keeping…) are what the core uses while no client is attached: bring
    // it up to date, in case they changed while it wasn't reachable.
    {
        let st = state.borrow();
        let _ = st.cmd_tx.send_blocking((
            GLOBAL,
            ClientCommand::CoreSync {
                identity: w.identity.clone(),
                networks: w.networks.clone(),
                behavior: Some(st.config.behavior.clone()),
            },
        ));
    }
    state.borrow_mut().pending_welcome = Some(w);
    rebuild_networks_menu(state);
}

/// Has the core seen this network's ISUPPORT (it resets on disconnect)?
fn known_isupport(n: &crate::core::proto::NetSnap) -> bool {
    n.connected || n.info.isupport != crate::irc::Isupport::default()
}

/// Backlog replayed: apply the core's current channel state on top.
pub(in crate::ui) fn core_replay_done(state: &Shared) {
    for b in state.borrow_mut().buffers.values_mut() {
        b.wm.reconcile = false;
    }
    let Some(w) = state.borrow_mut().pending_welcome.take() else {
        return;
    };
    for n in &w.nets {
        if known_isupport(n) {
            update_net_isupport(state, n.id, &n.info.isupport);
        }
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
                    b.topic_raw = c.topic.clone();
                    b.joined = c.joined;
                    b.users = c
                        .users
                        .iter()
                        .map(|u| (fold(n.id, strip_prefix(n.id, u)), u.clone()))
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
        // Re-attached: stay where we are (scroll position, draft); only
        // the member list may have changed.
        _ if state.borrow().cur().is_some() => {
            refresh_users(state);
            mark_current_read(state);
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
