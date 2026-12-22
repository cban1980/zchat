//! Inbound events from the IRC core (or the bouncer core) and from
//! scripts: one handler per area, behind [`handle_event`].

use adw::prelude::*;
use gtk::glib;

use crate::event::{AppEvent, ClientCommand, NetId};
use crate::irc::tls::{normalize_fp, pretty_fp};
use crate::irc::{is_channel, members};
use crate::ui::commands::Ctx;
use crate::ui::format;
use zchat::automation::is_ignored;

use crate::ui::window::*;

mod bouncer;
mod script;

use bouncer::*;
use script::*;

/// Apply a "+iw-x"-style user mode change to a mode string (user modes
/// take no parameters; channel modes use `Isupport::merge_modes`).
fn merge_modes(cur: &str, change: &str) -> String {
    let change = change.split_whitespace().next().unwrap_or("");
    let mut set: Vec<char> = cur.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let mut adding = true;
    for c in change.chars() {
        match c {
            '+' => adding = true,
            '-' => adding = false,
            c if c.is_ascii_alphabetic() => {
                set.retain(|x| *x != c);
                if adding {
                    set.push(c);
                }
            }
            _ => {}
        }
    }
    set.sort_unstable();
    if set.is_empty() {
        String::new()
    } else {
        format!("+{}", set.into_iter().collect::<String>())
    }
}

fn track_chan_modes(state: &Shared, net: NetId, chan: &str, modes: &str) {
    let isup = isupport(state, net);
    if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
        b.modes = isup.merge_modes(&b.modes, modes);
    }
    crate::ui::layout::update_status(state);
}

pub(in crate::ui) fn handle_event(state: &Shared, engine: &Engine, net: NetId, ev: AppEvent) {
    // Bouncer-mode control events.
    let ev = match ev {
        AppEvent::Replay { ts, ev } => {
            state.borrow_mut().replay_ts = Some(ts);
            handle_event(state, engine, net, *ev);
            state.borrow_mut().replay_ts = None;
            return;
        }
        AppEvent::CoreStatus { connected, message } => {
            crate::ui::core_setup::on_status(state, connected, &message);
            if connected {
                sys(state, GLOBAL, STATUS, &message);
            } else {
                sys_err(state, GLOBAL, STATUS, &message);
            }
            let st = state.borrow();
            if st.cur().map(|b| b.net) == Some(GLOBAL) {
                st.w.title.set_subtitle(if connected {
                    "attached to core"
                } else {
                    "core: not attached"
                });
            }
            return;
        }
        AppEvent::CoreWelcome(w) => {
            crate::ui::core_setup::on_welcome(state, &w);
            return core_welcome(state, *w);
        }
        AppEvent::ReplayDone => return core_replay_done(state),
        other => other,
    };
    let replaying = state.borrow().replay_ts.is_some();
    // Lag, ISUPPORT, away and notify state; true if a member's away state changed.
    let away_changed = net != GLOBAL
        && state
            .borrow_mut()
            .nets
            .get_mut(&net)
            .is_some_and(|n| n.info.apply(&ev));
    // Own messages echoed by the core (sent from another client, or replayed).
    if let AppEvent::Privmsg {
        from, target, text, ..
    }
    | AppEvent::Notice {
        from, target, text, ..
    } = &ev
    {
        if net != GLOBAL && !from.is_empty() && from.eq_ignore_ascii_case(&state.borrow().nick(net))
        {
            let notice = matches!(ev, AppEvent::Notice { .. });
            match text
                .strip_prefix("\x01ACTION ")
                .map(|t| t.trim_end_matches('\x01'))
            {
                Some(act) => print(
                    state,
                    net,
                    target,
                    &[
                        Part::T("✱", "action"),
                        Part::Tab,
                        Part::Nick(from),
                        Part::T(" ", ""),
                        Part::Body(act, "action"),
                    ],
                    false,
                ),
                None if notice => print(
                    state,
                    net,
                    target,
                    &[
                        Part::T(&format!("→ -{target}-"), "notice"),
                        Part::Tab,
                        Part::Body(text, ""),
                    ],
                    false,
                ),
                None => print(
                    state,
                    net,
                    target,
                    &[Part::Nick(from), Part::Tab, Part::Body(text, "self")],
                    false,
                ),
            }
            return;
        }
    }
    let eaten = if replaying {
        false
    } else if let Some((name, mut fields)) = script_view(&ev) {
        let buffer = script_buffer_for(&ev).unwrap_or_else(|| STATUS.into());
        fields.push(("network", state.borrow().net_name(net)));
        match engine.borrow().as_ref() {
            Some(eng) => {
                set_script_context(state, eng, net, &buffer);
                eng.dispatch(name, &fields)
            }
            None => false,
        }
    } else {
        false
    };

    // Scripts may rewrite or drop incoming messages before they are shown.
    let ev = if eaten || replaying {
        ev
    } else {
        match display_modifier(state, net, ev) {
            Some(ev) => ev,
            None => return,
        }
    };

    let me = state.borrow().nick(net);
    let bh = state.borrow().behavior(net);
    let current_name = |state: &Shared| -> String {
        let st = state.borrow();
        st.cur()
            .filter(|b| b.net == net)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| STATUS.into())
    };

    match ev {
        AppEvent::Connecting {
            server,
            port,
            tls,
            index,
            total,
        } => {
            let of = if total > 1 {
                format!(" (server {} of {total})", index + 1)
            } else {
                String::new()
            };
            sys(
                state,
                net,
                STATUS,
                &format!(
                    "Connecting to {server}:{port}{}{of}…",
                    if tls { " with TLS" } else { "" }
                ),
            )
        }
        AppEvent::Connected { server, addr } => {
            if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
                n.connected = true;
            }
            update_dot(state, net);
            sys(
                state,
                net,
                STATUS,
                &format!("Connected to {server} [{addr}], registering…"),
            );
            rebuild_networks_menu(state);
        }
        AppEvent::TlsInfo {
            summary,
            fingerprint,
        } => {
            sys(state, net, STATUS, &format!("TLS: {summary}"));
            sys(
                state,
                net,
                STATUS,
                &format!("Server certificate SHA-256: {}", pretty_fp(&fingerprint)),
            );
        }
        AppEvent::CertRejected {
            network,
            fingerprint,
            reason,
        } => {
            if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
                n.rejected_fp = Some(fingerprint.clone());
            }
            sys_err(state, net, STATUS, &format!("{network}: {reason}"));
            sys_err(
                state,
                net,
                STATUS,
                &format!("Certificate SHA-256: {}", pretty_fp(&fingerprint)),
            );
            sys(state, net, STATUS, "If you trust this certificate, type /trustcert to pin it for this network, then /reconnect.");
        }
        AppEvent::CertTrusted {
            network,
            fingerprint,
        } => {
            let mut c = state.borrow().config.clone();
            if let Some(n) = c.network_mut(&network) {
                // Trust on *first* use only: a network that already has pins
                // never gets another one added behind the user's back.
                if n.tls_fingerprints
                    .iter()
                    .any(|f| !normalize_fp(f).is_empty())
                {
                    if !n
                        .tls_fingerprints
                        .iter()
                        .any(|f| normalize_fp(f) == fingerprint)
                    {
                        sys_err(
                            state,
                            net,
                            STATUS,
                            &format!(
                                "{network} presented an unpinned certificate {} — not trusted. /trustcert only if you know it changed.",
                                pretty_fp(&fingerprint)
                            ),
                        );
                    }
                    return;
                }
                n.tls_fingerprints.push(pretty_fp(&fingerprint));
                apply_config(state, engine, c);
                sys(
                    state,
                    net,
                    STATUS,
                    &format!(
                        "Trust on first use: pinned {} for {network}",
                        pretty_fp(&fingerprint)
                    ),
                );
            }
        }
        AppEvent::StsUpgrade {
            network,
            host,
            port,
        } => {
            sys(
                state,
                net,
                STATUS,
                &format!("Server requires TLS (STS) — reconnecting to {host}:{port} with TLS"),
            );
            let mut c = state.borrow().config.clone();
            if let Some(n) = c.network_mut(&network) {
                for s in n
                    .servers
                    .iter_mut()
                    .filter(|s| s.host.eq_ignore_ascii_case(&host))
                {
                    s.tls = true;
                    s.port = port;
                }
                apply_config(state, engine, c);
            }
        }
        AppEvent::Registered { server, nick } => {
            if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
                n.nick = nick.clone();
            }
            update_nick_button(state);
            sys(
                state,
                net,
                STATUS,
                &format!("Registered on {server} as {nick}"),
            );
            let key = state.borrow().current.clone();
            switch_to_key(state, &key);
        }
        AppEvent::Disconnected { reason } => {
            let names: Vec<String> = {
                let mut st = state.borrow_mut();
                let was_connected = st.connected(net);
                if let Some(n) = st.nets.get_mut(&net) {
                    n.connected = false;
                    n.auto_away = false;
                    // Hosts and modes are refreshed on the next connection.
                    n.hosts.clear();
                    n.usermodes.clear();
                    n.away = false;
                }
                st.act.forget_net(net);
                for b in st.buffers.values_mut().filter(|b| b.net == net) {
                    b.users.clear();
                    if b.kind == BufKind::Channel {
                        b.joined = false;
                    }
                }
                // A failed connection attempt only concerns the status buffer.
                st.buffers
                    .values()
                    .filter(|b| b.net == net && (was_connected || b.kind == BufKind::Status))
                    .map(|b| b.name.clone())
                    .collect()
            };
            for n in names {
                sys_err(state, net, &n, &format!("Disconnected: {reason}"));
            }
            update_dot(state, net);
            refresh_users(state);
            rebuild_networks_menu(state);
        }
        AppEvent::Reconnecting {
            attempt,
            delay_secs,
        } => sys(
            state,
            net,
            STATUS,
            &format!("Reconnecting in {delay_secs}s (attempt {attempt})… /disconnect to cancel"),
        ),
        AppEvent::NickInUse { tried, next } => sys_err(
            state,
            net,
            STATUS,
            &format!("Nick {tried} is in use, trying {next}"),
        ),
        AppEvent::Sasl { ok, message } => {
            if ok {
                sys(state, net, STATUS, &message)
            } else {
                sys_err(state, net, STATUS, &format!("SASL: {message}"))
            }
        }
        // Connect commands run here only when IRC runs here: the core runs
        // its own, and must never run commands (e.g. /rb) in the client.
        AppEvent::RunCommand(line) if state.borrow().remote => {
            log::warn!("ignored a command from the core: {line}");
        }
        AppEvent::RunCommand(line) => crate::ui::commands::handle_input(
            state,
            engine,
            &Ctx {
                net,
                buffer: STATUS.into(),
            },
            &format!("/{line}"),
        ),

        AppEvent::Privmsg {
            from,
            mask,
            target,
            text,
        } => {
            if let Some((_, uh)) = mask.split_once('!') {
                if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                    ns.hosts.insert(from.to_lowercase(), uh.to_string());
                }
            }
            if is_ignored(&bh, &from, &mask) {
                return;
            }
            let private = !is_channel(&target);
            let buf = if !private {
                target.clone()
            } else if bh.open_query_on_privmsg
                && crate::ui::activity::may_open_query(state, net, &from)
            {
                from.clone()
            } else {
                STATUS.to_string()
            };
            if let Some(ctcp) = text
                .strip_prefix('\x01')
                .map(|t| t.trim_end_matches('\x01'))
            {
                let (cmd, rest) = ctcp.split_once(' ').unwrap_or((ctcp, ""));
                match cmd.to_ascii_uppercase().as_str() {
                    "ACTION" => {
                        if eaten {
                            return;
                        }
                        if !private {
                            crate::ui::activity::spoke(state, net, &buf, &from);
                        }
                        let hl = crate::ui::activity::is_highlight(state, &bh, &me, &from, rest);
                        print(
                            state,
                            net,
                            &buf,
                            &[
                                Part::T("✱", "action"),
                                Part::Tab,
                                Part::Nick(&from),
                                Part::T(" ", ""),
                                Part::Body(rest, "action"),
                            ],
                            hl,
                        );
                        if hl || private {
                            notify(
                                state,
                                &bh,
                                (net, &buf),
                                &format!("{from} in {buf}"),
                                &format!("* {from} {rest}"),
                                private,
                            );
                        }
                    }
                    _ if replaying => {}
                    upper => {
                        let shown = current_name(state);
                        let note = |what: &str| {
                            let msg = format!("CTCP {upper} from {from}{what}");
                            sys(state, net, STATUS, &msg);
                            if shown != STATUS {
                                sys(state, net, &shown, &msg);
                            }
                        };
                        // Channel CTCPs are never answered: one line in a big
                        // channel would make every client reply at once.
                        if !private {
                            return note(&format!(" to {target} (not answered)"));
                        }
                        if eaten {
                            return note(" (handled by a script)");
                        }
                        if !bh.reply_to_ctcp {
                            return note(" (replies are turned off)");
                        }
                        let reply = ctcp_reply(upper, rest, &bh.ctcp_version_reply);
                        match reply {
                            Some(body) => {
                                send_to(
                                    state,
                                    net,
                                    ClientCommand::Notice {
                                        target: from.clone(),
                                        text: format!("\x01{body}\x01"),
                                    },
                                );
                                note("");
                            }
                            None => note(" (unknown, not answered)"),
                        }
                    }
                }
                return;
            }
            if eaten {
                return;
            }
            if !private {
                crate::ui::activity::spoke(state, net, &buf, &from);
            }
            let hl = crate::ui::activity::is_highlight(state, &bh, &me, &from, &text);
            print(
                state,
                net,
                &buf,
                &[Part::Nick(&from), Part::Tab, Part::Body(&text, "")],
                hl,
            );
            if hl || private {
                let network = state.borrow().net_name(net);
                let title = if private {
                    format!("{from} ({network})")
                } else {
                    format!("{from} in {buf} ({network})")
                };
                notify(state, &bh, (net, &buf), &title, &text, private);
            }
        }
        AppEvent::Notice {
            from,
            mask,
            target,
            text,
        } => {
            if eaten || is_ignored(&bh, &from, &mask) {
                return;
            }
            if let Some(ctcp) = text
                .strip_prefix('\x01')
                .map(|t| t.trim_end_matches('\x01'))
            {
                let msg = ctcp_reply_text(&from, ctcp, glib::real_time());
                let shown = current_name(state);
                sys(state, net, &shown, &msg);
                if shown != STATUS {
                    sys(state, net, STATUS, &msg);
                }
                return;
            }
            let server_notice = from.is_empty() || from.contains('.');
            let buf = if is_channel(&target) {
                target.clone()
            } else if server_notice && bh.server_notices_to_status {
                STATUS.to_string()
            } else {
                current_name(state)
            };
            let who = if from.is_empty() {
                "server".to_string()
            } else {
                format!("-{from}-")
            };
            print(
                state,
                net,
                &buf,
                &[Part::T(&who, "notice"), Part::Tab, Part::Body(&text, "")],
                false,
            );
        }
        AppEvent::Join { who, channel, mask } => {
            ensure_buffer(state, net, &channel, BufKind::Channel);
            if let Some((_, uh)) = mask.split_once('!') {
                if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                    ns.hosts.insert(who.to_lowercase(), uh.to_string());
                }
            }
            let mine = who.eq_ignore_ascii_case(&me);
            if mine && !replaying {
                // Ask for channel modes (RPL_CHANNELMODEIS 324) for the status bar.
                quiet_query(state, net, &channel);
                send_to(state, net, ClientCommand::Raw(format!("MODE {channel}")));
            }
            // Auto-op list (the core does this itself in bouncer mode).
            if !mine && !replaying && !state.borrow().remote {
                let (netcfg, my_prefix) = {
                    let st = state.borrow();
                    let my = st
                        .buffer(net, &channel)
                        .and_then(|b| b.users.get(&me.to_lowercase()).cloned())
                        .unwrap_or_default();
                    (
                        st.config.network(&st.net_name(net)).cloned(),
                        members::prefix(&my).to_string(),
                    )
                };
                if let Some(m) =
                    netcfg.and_then(|n| zchat::automation::auto_mode_for(&n, &channel, &who, &mask))
                {
                    if zchat::automation::can_set(&my_prefix, m) {
                        send_to(
                            state,
                            net,
                            ClientCommand::Raw(format!("MODE {channel} +{m} {who}")),
                        );
                    }
                }
            }
            if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
                if mine {
                    b.joined = true;
                    b.users.clear();
                }
                b.users.insert(who.to_lowercase(), who.clone());
            }
            if mine && !replaying {
                switch_to(state, net, &channel);
            }
            let netjoin =
                !mine && !replaying && crate::ui::activity::netjoin(state, net, &who, &channel);
            if !eaten && !netjoin && (mine || bh.show_joins_parts) {
                let hide =
                    crate::ui::activity::smart_filtered(&state.borrow(), net, &channel, &who);
                ev_line_ex(
                    state,
                    net,
                    &channel,
                    "→",
                    &format!("{who} joined {channel}"),
                    hide.then_some(who.as_str()),
                );
            }
            refresh_if_current(state, net, &channel);
        }
        AppEvent::Part {
            who,
            channel,
            reason,
        } => {
            if who.eq_ignore_ascii_case(&me) {
                remove_buffer(state, net, &channel);
                return;
            }
            if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
                b.users.remove(&who.to_lowercase());
            }
            forget_host_if_gone(state, net, &who);
            if !eaten && bh.show_joins_parts {
                let r = reason
                    .filter(|r| !r.is_empty())
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default();
                let hide =
                    crate::ui::activity::smart_filtered(&state.borrow(), net, &channel, &who);
                ev_line_ex(
                    state,
                    net,
                    &channel,
                    "←",
                    &format!("{who} left{r}"),
                    hide.then_some(""),
                );
            }
            refresh_if_current(state, net, &channel);
        }
        AppEvent::Kick {
            channel,
            who,
            by,
            reason,
        } => {
            let r = reason
                .filter(|r| !r.is_empty())
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            if who.eq_ignore_ascii_case(&me) {
                if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
                    b.joined = false;
                    b.users.clear();
                }
                print(
                    state,
                    net,
                    &channel,
                    &[
                        Part::T("!", "err"),
                        Part::Tab,
                        Part::T(&format!("You were kicked from {channel} by {by}{r}"), "err"),
                    ],
                    true,
                );
                notify(
                    state,
                    &bh,
                    (net, &channel),
                    &format!("Kicked from {channel}"),
                    &format!("by {by}{r}"),
                    false,
                );
            } else {
                if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
                    b.users.remove(&who.to_lowercase());
                }
                if !eaten {
                    ev_line(state, net, &channel, "←", &format!("{by} kicked {who}{r}"));
                }
            }
            refresh_if_current(state, net, &channel);
        }
        AppEvent::Mode { target, by, modes } => {
            if is_channel(&target) {
                apply_channel_modes(state, net, &target, &modes);
                track_chan_modes(state, net, &target, &modes);
                if !eaten {
                    ev_line(state, net, &target, "•", &format!("{by} sets mode {modes}"));
                }
                refresh_if_current(state, net, &target);
            } else {
                if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                    if ns.nick.eq_ignore_ascii_case(&target) {
                        ns.usermodes = merge_modes(&ns.usermodes, &modes);
                    }
                }
                if !eaten {
                    sys(
                        state,
                        net,
                        STATUS,
                        &format!("Mode change [{modes}] for {target}"),
                    );
                }
            }
        }
        AppEvent::Quit { who, reason } => {
            let k = who.to_lowercase();
            let chans: Vec<String> = state
                .borrow()
                .buffers
                .values()
                .filter(|b| b.net == net && b.users.contains_key(&k))
                .map(|b| b.name.clone())
                .collect();
            let split = reason
                .as_deref()
                .filter(|_| state.borrow().config.interface.collapse_netsplits)
                .and_then(crate::ui::activity::netsplit_servers);
            for ch in &chans {
                let hide = crate::ui::activity::smart_filtered(&state.borrow(), net, ch, &who);
                if let Some(b) = state.borrow_mut().buffer_mut(net, ch) {
                    b.users.remove(&k);
                }
                if !eaten && bh.show_quits && split.is_none() {
                    let r = reason
                        .clone()
                        .filter(|r| !r.is_empty())
                        .map(|r| format!(" ({r})"))
                        .unwrap_or_default();
                    ev_line_ex(
                        state,
                        net,
                        ch,
                        "←",
                        &format!("{who} quit{r}"),
                        hide.then_some(""),
                    );
                }
            }
            if let Some(servers) = split.filter(|_| !eaten && bh.show_quits) {
                crate::ui::activity::split_quit(state, net, &who, &servers, &chans);
            }
            forget_host_if_gone(state, net, &who);
            refresh_users_soon(state);
        }
        AppEvent::NickChange { old, new } => {
            let ko = old.to_lowercase();
            if old.eq_ignore_ascii_case(&me) {
                if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
                    n.nick = new.clone();
                }
                update_nick_button(state);
            }
            let chans: Vec<String> = state
                .borrow()
                .buffers
                .values()
                .filter(|b| b.net == net && b.users.contains_key(&ko))
                .map(|b| b.name.clone())
                .collect();
            if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                if let Some(h) = ns.hosts.remove(&ko) {
                    ns.hosts.insert(new.to_lowercase(), h);
                }
            }
            for ch in &chans {
                if let Some(b) = state.borrow_mut().buffer_mut(net, ch) {
                    members::rename(members::DEFAULT_PREFIXES, &mut b.users, &old, &new);
                }
                if !eaten && (bh.show_nick_changes || old.eq_ignore_ascii_case(&me)) {
                    let hide = crate::ui::activity::smart_filtered(&state.borrow(), net, ch, &old);
                    if let Some(b) = state.borrow_mut().buffer_mut(net, ch) {
                        if let Some(t) = b.spoke.remove(&ko) {
                            b.spoke.insert(new.to_lowercase(), t);
                        }
                    }
                    ev_line_ex(
                        state,
                        net,
                        ch,
                        "•",
                        &format!("{old} is now known as {new}"),
                        hide.then_some(new.as_str()),
                    );
                }
            }
            let old_key = bkey(net, &old);
            if state
                .borrow()
                .buffers
                .get(&old_key)
                .is_some_and(|b| b.kind == BufKind::Query)
            {
                let mut st = state.borrow_mut();
                if let Some(mut b) = st.buffers.remove(&old_key) {
                    let nk = bkey(net, &new);
                    b.name = new.clone();
                    b.label.set_text(&new);
                    b.row.set_widget_name(&nk);
                    if st.current == old_key {
                        st.current = nk.clone();
                    }
                    st.buffers.insert(nk, b);
                }
            }
            refresh_users_soon(state);
        }
        AppEvent::Topic { channel, topic } => {
            ensure_buffer(state, net, &channel, BufKind::Channel);
            let plain = format::strip(&topic);
            let is_cur = {
                let mut st = state.borrow_mut();
                if let Some(b) = st.buffer_mut(net, &channel) {
                    b.topic = plain.clone();
                }
                st.current == bkey(net, &channel)
            };
            if is_cur {
                let key = state.borrow().current.clone();
                switch_to_key(state, &key);
            }
            if !eaten {
                print(
                    state,
                    net,
                    &channel,
                    &[
                        Part::T("•", "event"),
                        Part::Tab,
                        Part::T("Topic: ", "event"),
                        Part::Body(&topic, ""),
                    ],
                    false,
                );
            }
        }
        AppEvent::Names { channel, names } => {
            ensure_buffer(state, net, &channel, BufKind::Channel);
            if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
                members::add_names(members::DEFAULT_PREFIXES, &mut b.users, &names);
            }
            refresh_if_current(state, net, &channel);
        }
        AppEvent::Invite { from, channel } => {
            if !eaten {
                let msg = format!("{from} invites you to {channel} — /join {channel}");
                sys(state, net, STATUS, &msg);
                let cur = current_name(state);
                if cur != STATUS {
                    sys(state, net, &cur, &msg);
                }
                notify(
                    state,
                    &bh,
                    (net, STATUS),
                    &format!("Invite to {channel}"),
                    &format!("from {from}"),
                    true,
                );
            }
        }
        AppEvent::Away { who, message } => {
            // NetInfo (applied above) tracks who is away.
            refresh_users_soon(state);
            if !eaten
                && state
                    .borrow()
                    .buffer(net, &who)
                    .is_some_and(|b| b.kind == BufKind::Query)
            {
                let text = match message {
                    Some(m) if !m.is_empty() => format!("{who} is away: {m}"),
                    _ => format!("{who} is back"),
                };
                ev_line(state, net, &who, "•", &text);
            }
        }
        AppEvent::Numeric { code, text } => {
            if code == 352 {
                // "<chan> <user> <host> <server> <nick> <flags> :<hops> <real>"
                let f: Vec<&str> = text.split_whitespace().collect();
                if f.len() >= 5 {
                    if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                        ns.hosts
                            .insert(f[4].to_lowercase(), format!("{}@{}", f[1], f[2]));
                    }
                }
                // Flags H(ere) / G(one): NetInfo (applied above) tracks away.
                if f.len() > 5 {
                    refresh_users_soon(state);
                }
            }
            if code == 324 {
                let mut it = text.splitn(2, ' ');
                if let (Some(chan), Some(rest)) = (it.next(), it.next()) {
                    if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
                        b.mode_line = rest.trim().to_string();
                    }
                }
            }
            if crate::ui::chan_settings::on_numeric(state, net, code, &text)
                || crate::ui::chanlist::on_numeric(state, net, code, &text)
            {
                return;
            }
            if eaten || matches!(code, 333 | 366) {
                return;
            }
            if let Some(line) = whois_line(code, &text) {
                let target = current_name(state);
                print(
                    state,
                    net,
                    &target,
                    &[Part::T("whois", "event"), Part::Tab, Part::Body(&line, "")],
                    false,
                );
                return;
            }
            match code {
                305 | 306 => {
                    if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                        ns.away = code == 306;
                    }
                    crate::ui::layout::schedule(state);
                    let msg = if code == 306 {
                        "You have been marked as away"
                    } else {
                        "You are no longer marked as away"
                    };
                    sys(state, net, STATUS, msg);
                }
                221 => {
                    if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                        ns.usermodes = merge_modes("", text.trim());
                    }
                    crate::ui::layout::schedule(state);
                    let me = state.borrow().nick(net);
                    if !take_quiet(state, net, &me) {
                        sys(
                            state,
                            net,
                            STATUS,
                            &format!("Your user modes: {}", text.trim()),
                        );
                    }
                }
                324 => {
                    // "<channel> <modes> [params…]"
                    let mut it = text.split_whitespace();
                    if let (Some(chan), Some(modes)) = (it.next(), it.next()) {
                        let isup = isupport(state, net);
                        if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
                            b.modes = isup.merge_modes("", modes);
                        }
                        crate::ui::layout::schedule(state);
                        if !take_quiet(state, net, chan) {
                            let line = text.split_once(' ').map_or("", |x| x.1).trim().to_string();
                            let target = if state.borrow().buffer(net, chan).is_some() {
                                chan.to_string()
                            } else {
                                current_name(state)
                            };
                            ev_line(
                                state,
                                net,
                                &target,
                                "•",
                                &format!("Modes for {chan}: {line}"),
                            );
                        }
                    }
                }
                _ => {
                    let tag = if (400..600).contains(&code) {
                        "err"
                    } else {
                        ""
                    };
                    let code_s = format!("{code:03}");
                    print(
                        state,
                        net,
                        STATUS,
                        &[Part::T(&code_s, "ts"), Part::Tab, Part::Body(&text, tag)],
                        false,
                    );
                }
            }
        }
        AppEvent::ServerText(line) => print(state, net, STATUS, &[Part::T(&line, "sys")], false),
        AppEvent::Lag { .. } => crate::ui::layout::schedule(state),
        AppEvent::Isupport(_) | AppEvent::Caps(_) => {}
        AppEvent::UserState { nick, userhost, .. } => {
            if let Some(uh) = userhost {
                if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                    ns.hosts.insert(nick.to_lowercase(), uh);
                }
            }
            if away_changed {
                refresh_users_soon(state);
            }
        }
        AppEvent::Monitor { nick, online } => {
            if !eaten && !replaying {
                let text = format!(
                    "Notify: {nick} is {}",
                    if online { "online" } else { "offline" }
                );
                sys(state, net, STATUS, &text);
                let cur = current_name(state);
                if cur != STATUS {
                    sys(state, net, &cur, &text);
                }
                if online {
                    let network = state.borrow().net_name(net);
                    notify(
                        state,
                        &bh,
                        (net, STATUS),
                        &format!("{nick} is online"),
                        &network,
                        true,
                    );
                }
            }
        }
        AppEvent::Netsplit { servers, nicks } => {
            let keys: Vec<String> = nicks.iter().map(|n| n.to_lowercase()).collect();
            let chans: Vec<(String, Vec<String>)> = {
                let mut st = state.borrow_mut();
                st.buffers
                    .values_mut()
                    .filter(|b| b.net == net)
                    .filter_map(|b| {
                        let gone: Vec<String> = keys
                            .iter()
                            .filter_map(|k| b.users.remove(k))
                            .map(|u| strip_prefix(&u).to_string())
                            .collect();
                        (!gone.is_empty()).then(|| (b.name.clone(), gone))
                    })
                    .collect()
            };
            if !eaten && bh.show_quits {
                for (ch, gone) in &chans {
                    ev_line(
                        state,
                        net,
                        ch,
                        "⇹",
                        &format!(
                            "Netsplit {servers}: {} quit ({})",
                            gone.len(),
                            gone.join(", ")
                        ),
                    );
                }
            }
            refresh_users(state);
        }
        AppEvent::Script { buffer, text } => {
            let (n, target) = resolve_script_target(state, net, buffer);
            print(
                state,
                n,
                &target,
                &[
                    Part::T("rb", "script"),
                    Part::Tab,
                    Part::Body(&text, "script"),
                ],
                false,
            );
        }
        AppEvent::ScriptCommand { buffer, line } => {
            let (n, target) = resolve_script_target(state, net, buffer);
            crate::ui::commands::handle_input(
                state,
                engine,
                &Ctx {
                    net: n,
                    buffer: target,
                },
                &line,
            );
        }
        AppEvent::Error(e) => sys_err(state, net, STATUS, &e),
        AppEvent::Replay { .. }
        | AppEvent::CoreStatus { .. }
        | AppEvent::CoreWelcome(_)
        | AppEvent::ReplayDone => {}
    }
}

/// Format a WHOIS/WHOWAS numeric (text = params after our nick + trailing).
pub(in crate::ui) fn whois_line(code: u16, text: &str) -> Option<String> {
    const WHOIS: &[u16] = &[
        276, 301, 307, 310, 311, 312, 313, 314, 317, 318, 319, 320, 330, 335, 338, 369, 378, 379,
        671,
    ];
    if !WHOIS.contains(&code) {
        return None;
    }
    let mut w = text.splitn(2, ' ');
    let nick = w.next().unwrap_or("");
    let rest = w.next().unwrap_or("");
    let words: Vec<&str> = rest.split(' ').collect();
    let tail = |from: usize| words.get(from..).map(|s| s.join(" ")).unwrap_or_default();
    let body = match code {
        311 | 314 => format!(
            "{}@{} — {}{}",
            words.first().unwrap_or(&""),
            words.get(1).unwrap_or(&""),
            tail(3),
            if code == 314 { " (was)" } else { "" }
        ),
        312 => format!("server {} ({})", words.first().unwrap_or(&""), tail(1)),
        317 => {
            let idle: u64 = words.first().and_then(|s| s.parse().ok()).unwrap_or(0);
            let (h, m, s) = (idle / 3600, (idle % 3600) / 60, idle % 60);
            let idle_s = if h > 0 {
                format!("{h}h {m}m")
            } else if m > 0 {
                format!("{m}m {s}s")
            } else {
                format!("{s}s")
            };
            let signon = words
                .get(1)
                .and_then(|t| t.parse::<i64>().ok())
                .and_then(|t| glib::DateTime::from_unix_local(t).ok())
                .and_then(|d| d.format("%Y-%m-%d %H:%M").ok())
                .map(|d| format!(", signed on {d}"))
                .unwrap_or_default();
            format!("idle {idle_s}{signon}")
        }
        319 => format!("channels: {rest}"),
        330 => format!("logged in as {}", words.first().unwrap_or(&"")),
        301 => format!("is away: {rest}"),
        318 => "End of WHOIS".into(),
        369 => "End of WHOWAS".into(),
        671 => "is using a secure connection".into(),
        _ => rest.to_string(),
    };
    Some(format!("[{nick}] {body}"))
}

fn apply_channel_modes(state: &Shared, net: NetId, channel: &str, modes: &str) {
    let isup = isupport(state, net);
    if let Some(b) = state.borrow_mut().buffer_mut(net, channel) {
        members::apply_modes(&isup, &mut b.users, modes);
    }
}

/// The answer to a CTCP request (without the \x01 framing), or None for
/// requests zchat doesn't answer.
pub(in crate::ui) fn ctcp_reply(cmd: &str, args: &str, version: &str) -> Option<String> {
    Some(match cmd {
        "VERSION" => {
            let v = if version.trim().is_empty() {
                format!("zchat {} (Rust + GTK4 + Ruby)", env!("CARGO_PKG_VERSION"))
            } else {
                version.trim().to_string()
            };
            format!("VERSION {v}")
        }
        // Echo the token back unchanged; keep it short so it can't be abused.
        "PING" => {
            let token: String = args.chars().filter(|c| !c.is_control()).take(64).collect();
            if token.is_empty() {
                "PING".into()
            } else {
                format!("PING {token}")
            }
        }
        "TIME" => format!(
            "TIME {}",
            chrono::Local::now().format("%a %b %d %H:%M:%S %Y")
        ),
        "CLIENTINFO" => "CLIENTINFO ACTION CLIENTINFO PING TIME VERSION".into(),
        _ => return None,
    })
}

/// How a CTCP reply (NOTICE \x01…\x01) is shown. A PING reply carrying the
/// microsecond timestamp `/ctcp PING` sent shows the round-trip time.
pub(in crate::ui) fn ctcp_reply_text(from: &str, body: &str, now_us: i64) -> String {
    let (cmd, rest) = body.split_once(' ').unwrap_or((body, ""));
    let cmd = cmd.to_ascii_uppercase();
    if cmd == "PING" {
        if let Ok(sent) = rest.trim().parse::<i64>() {
            let ms = (now_us - sent) / 1000;
            if (0..3_600_000).contains(&ms) {
                return format!(
                    "CTCP PING reply from {from}: {}.{:03} s",
                    ms / 1000,
                    ms % 1000
                );
            }
        }
    }
    if rest.is_empty() {
        format!("CTCP {cmd} reply from {from}")
    } else {
        format!("CTCP {cmd} reply from {from}: {rest}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctcp_replies() {
        assert_eq!(ctcp_reply("PING", "123", "").as_deref(), Some("PING 123"));
        assert_eq!(
            ctcp_reply("VERSION", "", " custom ").as_deref(),
            Some("VERSION custom")
        );
        assert!(ctcp_reply("VERSION", "", "")
            .unwrap()
            .starts_with("VERSION zchat "));
        assert!(ctcp_reply("TIME", "", "").unwrap().starts_with("TIME "));
        assert_eq!(ctcp_reply("DCC", "SEND x", ""), None);
        assert_eq!(
            ctcp_reply("PING", &"9".repeat(500), "").unwrap().len(),
            5 + 64
        );
        assert_eq!(
            ctcp_reply_text("bob", "PING 1000000", 1_250_000),
            "CTCP PING reply from bob: 0.250 s"
        );
        assert_eq!(
            ctcp_reply_text("bob", "PING abc", 0),
            "CTCP PING reply from bob: abc"
        );
        assert_eq!(
            ctcp_reply_text("bob", "VERSION irssi 1.4", 0),
            "CTCP VERSION reply from bob: irssi 1.4"
        );
    }

    #[test]
    fn whois_formatting() {
        assert_eq!(
            whois_line(311, "bob ~b host.example * Bob Smith").unwrap(),
            "[bob] ~b@host.example — Bob Smith"
        );
        assert_eq!(
            whois_line(317, "bob 7260 x seconds idle").unwrap(),
            "[bob] idle 2h 1m"
        );
        assert_eq!(
            whois_line(318, "bob End of /WHOIS list.").unwrap(),
            "[bob] End of WHOIS"
        );
        assert!(whois_line(372, "motd").is_none());
    }
}
