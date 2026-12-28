//! Messages, notices, CTCP, invites, away and notify-list changes.

use gtk::glib;

use crate::automation::is_ignored_acct;
use crate::event::{AppEvent, ClientCommand, NetId};

use super::*;

/// A message of our own, echoed by the core (sent from another client,
/// or replayed): print it as ours. True if `ev` was one.
pub(super) fn echo_own(state: &Shared, net: NetId, ev: &AppEvent) -> bool {
    if let AppEvent::Privmsg {
        from, target, text, ..
    }
    | AppEvent::Notice {
        from, target, text, ..
    } = ev
    {
        let me = state.borrow().nick(net);
        // A CTCP request or reply we sent to ourselves comes back from the
        // server: it is a real one, answered/shown as from anyone else.
        let ctcp = text.starts_with('\x01') && !text.starts_with("\x01ACTION ");
        if ctcp && same_name(net, target, &me) {
            return false;
        }
        if net != GLOBAL && !from.is_empty() && same_name(net, from, &me) {
            let (buf, mark) = split_target(net, target);
            // The core's echo of a line we printed when we sent it: it only
            // tells that buffer how far the core has got.
            let mut st = state.borrow_mut();
            if let Some(ts) = st.live_ts {
                let t = fold(net, target);
                let at = st
                    .pending_own
                    .iter()
                    .position(|e| e.0 == net && e.1 == t && e.2 == *text);
                if let Some(at) = at {
                    st.pending_own.remove(at);
                    if let Some(b) = st.buffer_mut(net, &buf) {
                        b.wm.note(ts);
                    }
                    return true;
                }
            }
            // Our own CTCP (sent from another client): nothing to show,
            // and no query to open for it.
            if ctcp {
                return true;
            }
            let notice = matches!(ev, AppEvent::Notice { .. });
            // A notice we sent to a nick goes to their query if one is
            // open, else where /notice shows it: the current buffer.
            let buf = if notice && !is_chan(net, &buf) && st.buffer(net, &buf).is_none() {
                st.cur()
                    .filter(|b| b.net == net)
                    .map(|b| b.name.clone())
                    .unwrap_or_else(|| STATUS.into())
            } else {
                buf
            };
            drop(st);
            match text
                .strip_prefix("\x01ACTION ")
                .map(|t| t.trim_end_matches('\x01'))
            {
                Some(act) => print(
                    state,
                    net,
                    &buf,
                    &[
                        Part::T("✱", "action"),
                        Part::Tab,
                        Part::T(&mark, "notice"),
                        Part::Nick(from),
                        Part::T(" ", ""),
                        Part::Body(act, "action"),
                    ],
                    false,
                ),
                None if notice => print(
                    state,
                    net,
                    &buf,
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
                    &buf,
                    &[
                        Part::Nick(from),
                        Part::Tab,
                        Part::T(&mark, "notice"),
                        Part::Body(text, "self"),
                    ],
                    false,
                ),
            }
            return true;
        }
    }
    false
}

pub(super) fn privmsg(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        replaying,
        ref me,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Privmsg {
        from,
        mask,
        target,
        text,
    } = ev
    else {
        return;
    };
    if let Some((_, uh)) = mask.split_once('!') {
        if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
            ns.hosts.insert(fold(net, &from), uh.to_string());
        }
    }
    if ignored(state, net, bh, &from, &mask) {
        return;
    }
    // "@#chan" (STATUSMSG): to the channel's ops only; shown in the channel.
    let (chan, mark) = split_target(net, &target);
    let private = !is_chan(net, &chan);
    crate::ui::typing::spoke(state, net, if private { &from } else { &chan }, &from);
    // A CTCP request (VERSION, PING, DCC…) is answered or reported, never
    // shown in a query, so it mustn't count towards opening one.
    let request = text.starts_with('\x01') && !text.starts_with("\x01ACTION ");
    let buf = if !private {
        chan
    } else if request
        || (bh.open_query_on_privmsg && crate::ui::activity::may_open_query(state, net, &from))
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
                    crate::ui::talk::heard(state, net, &buf, me, &from, rest);
                }
                let hl = crate::ui::activity::is_highlight(state, bh, me, &from, rest);
                print(
                    state,
                    net,
                    &buf,
                    &[
                        Part::T("✱", "action"),
                        Part::Tab,
                        Part::T(&mark, "notice"),
                        Part::Nick(&from),
                        Part::T(" ", ""),
                        Part::Body(rest, "action"),
                    ],
                    hl,
                );
                if hl || private {
                    notify(
                        state,
                        bh,
                        (net, &buf),
                        &format!("{from} in {buf}"),
                        &format!("* {from} {rest}"),
                        private,
                    );
                }
            }
            _ if replaying => {}
            upper => {
                let shown = cx.current_name();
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
                if upper == "DCC" {
                    return crate::ui::dcc::incoming(state, net, &from, rest);
                }
                if !bh.reply_to_ctcp {
                    return note(" (replies are turned off)");
                }
                let reply = crate::irc::ctcp::reply(upper, rest, &bh.ctcp_version_reply);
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
        crate::ui::talk::heard(state, net, &buf, me, &from, &text);
    }
    let hl = crate::ui::activity::is_highlight(state, bh, me, &from, &text);
    print(
        state,
        net,
        &buf,
        &[
            Part::Nick(&from),
            Part::Tab,
            Part::T(&mark, "notice"),
            Part::Body(&text, ""),
        ],
        hl,
    );
    if hl || private {
        let network = state.borrow().net_name(net);
        let title = if private {
            format!("{from} ({network})")
        } else {
            format!("{from} in {buf} ({network})")
        };
        notify(state, bh, (net, &buf), &title, &text, private);
    }
}

pub(super) fn notice(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Notice {
        from,
        mask,
        target,
        text,
    } = ev
    else {
        return;
    };
    if eaten || ignored(state, net, bh, &from, &mask) {
        return;
    }
    if let Some(ctcp) = text
        .strip_prefix('\x01')
        .map(|t| t.trim_end_matches('\x01'))
    {
        let msg = ctcp_reply_text(&from, ctcp, glib::real_time());
        let shown = cx.current_name();
        sys(state, net, &shown, &msg);
        if shown != STATUS {
            sys(state, net, STATUS, &msg);
        }
        return;
    }
    let server_notice = from.is_empty() || from.contains('.');
    if crate::ui::snotices::is_snotice(&from, &target) {
        let fallback = if bh.server_notices_to_status {
            STATUS.to_string()
        } else {
            cx.current_name()
        };
        return crate::ui::snotices::show(state, net, bh, &from, &text, false, &fallback);
    }
    let (chan, mark) = split_target(net, &target);
    let buf = if is_chan(net, &chan) {
        chan
    } else if server_notice && bh.server_notices_to_status {
        STATUS.to_string()
    } else if !server_notice && state.borrow().buffer(net, &from).is_some() {
        // Their query if one is open; a notice never opens one.
        from.clone()
    } else {
        cx.current_name()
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
        &[
            Part::T(&who, "notice"),
            Part::Tab,
            Part::T(&mark, "notice"),
            Part::Body(&text, ""),
        ],
        false,
    );
}

pub(super) fn invite(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Invite { from, channel } = ev else {
        return;
    };
    if !eaten {
        let msg = format!("{from} invites you to {channel} — /join {channel}");
        sys(state, net, STATUS, &msg);
        let cur = cx.current_name();
        if cur != STATUS {
            sys(state, net, &cur, &msg);
        }
        notify(
            state,
            bh,
            (net, STATUS),
            &format!("Invite to {channel}"),
            &format!("from {from}"),
            true,
        );
    }
}

pub(super) fn away(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, net, eaten, ..
    } = *cx;
    let AppEvent::Away { who, message } = ev else {
        return;
    };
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

pub(super) fn monitor(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        replaying,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Monitor { nick, online } = ev else {
        return;
    };
    if !eaten && !replaying {
        let text = format!(
            "Notify: {nick} is {}",
            if online { "online" } else { "offline" }
        );
        sys(state, net, STATUS, &text);
        let cur = cx.current_name();
        if cur != STATUS {
            sys(state, net, &cur, &text);
        }
        if online {
            let network = state.borrow().net_name(net);
            notify(
                state,
                bh,
                (net, STATUS),
                &format!("{nick} is online"),
                &network,
                true,
            );
        }
    }
}

/// How a CTCP reply (NOTICE \x01…\x01) is shown. A PING reply carrying the
/// microsecond timestamp `/ctcp PING` sent shows the round-trip time.
/// Ignored, by mask or by `account:` entry (the account from NetInfo).
fn ignored(state: &Shared, net: NetId, bh: &Behavior, from: &str, mask: &str) -> bool {
    let account = state
        .borrow()
        .nets
        .get(&net)
        .and_then(|n| n.info.account(from))
        .map(String::from);
    is_ignored_acct(bh, from, mask, account.as_deref())
}

/// The buffer a TAGMSG to `target` from `from` belongs to: the channel, or
/// the query with them if one is open (no query is opened for this).
fn tagmsg_buffer(state: &Shared, net: NetId, target: &str, from: &str) -> Option<String> {
    if is_chan(net, target) {
        return state
            .borrow()
            .buffer(net, target)
            .map(|_| target.to_string());
    }
    state
        .borrow()
        .buffer(net, from)
        .filter(|b| b.kind == BufKind::Query)
        .map(|_| from.to_string())
}

pub(super) fn typing(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        replaying,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Typing {
        from,
        target,
        state: what,
    } = ev
    else {
        return;
    };
    if eaten || replaying || !state.borrow().config.interface.show_typing {
        return;
    }
    let mask = format!(
        "{from}!{}",
        state
            .borrow()
            .nets
            .get(&net)
            .and_then(|n| n.hosts.get(&fold(net, &from)).cloned())
            .unwrap_or_default()
    );
    if ignored(state, net, bh, &from, &mask) {
        return;
    }
    if let Some(buf) = tagmsg_buffer(state, net, &target, &from) {
        crate::ui::typing::incoming(state, net, &buf, &from, what == "active");
    }
}

pub(super) fn react(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref bh,
        ..
    } = *cx;
    let AppEvent::React {
        from,
        target,
        reaction,
        ..
    } = ev
    else {
        return;
    };
    let mask = format!(
        "{from}!{}",
        state
            .borrow()
            .nets
            .get(&net)
            .and_then(|n| n.hosts.get(&fold(net, &from)).cloned())
            .unwrap_or_default()
    );
    if eaten || ignored(state, net, bh, &from, &mask) {
        return;
    }
    let buf = tagmsg_buffer(state, net, &target, &from).unwrap_or_else(|| STATUS.into());
    print(
        state,
        net,
        &buf,
        &[
            Part::T("☺", "event"),
            Part::Tab,
            Part::Nick(&from),
            Part::T(" reacted ", "event"),
            // Not a Body: a reaction is no place for links (and previews).
            Part::T(&crate::format::strip(&reaction), ""),
        ],
        false,
    );
}

fn ctcp_reply_text(from: &str, body: &str, now_us: i64) -> String {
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
}
