//! Who is where: joins, parts, kicks, quits, nick changes, topics, NAMES.

use crate::event::{AppEvent, ClientCommand};
use crate::format;
use crate::irc::members;

use super::*;

pub(super) fn join(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        replaying,
        ref me,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Join { who, channel, mask } = ev else {
        return;
    };
    ensure_buffer(state, net, &channel, BufKind::Channel);
    if let Some((_, uh)) = mask.split_once('!') {
        if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
            ns.hosts.insert(fold(net, &who), uh.to_string());
        }
    }
    let mine = same_name(net, &who, me);
    if mine && !replaying {
        // Ask for channel modes (RPL_CHANNELMODEIS 324) for the status bar.
        quiet_query(state, net, &channel);
        send_to(state, net, ClientCommand::Raw(format!("MODE {channel}")));
    }
    // Auto-op list (the core does this itself in bouncer mode).
    if !mine && !replaying && !state.borrow().remote {
        let (netcfg, my_prefix, account) = {
            let st = state.borrow();
            let my = st
                .buffer(net, &channel)
                .and_then(|b| b.users.get(&fold(net, me)).cloned())
                .unwrap_or_default();
            (
                st.config.network(&st.net_name(net)).cloned(),
                member_prefix(net, &my).to_string(),
                // extended-join / account-tag arrive just before the join.
                st.nets
                    .get(&net)
                    .and_then(|n| n.info.account(&who))
                    .map(String::from),
            )
        };
        if let Some(m) = netcfg.and_then(|n| {
            crate::automation::auto_mode_for_acct(&n, &channel, &who, &mask, account.as_deref())
        }) {
            if crate::automation::can_set(&my_prefix, m) {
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
        b.users.insert(fold(net, &who), who.clone());
    }
    if mine && !replaying {
        switch_to(state, net, &channel);
    }
    let netjoin = !mine && !replaying && crate::ui::activity::netjoin(state, net, &who, &channel);
    if !eaten && !netjoin && (mine || bh.show_joins_parts) {
        let hide = crate::ui::activity::smart_filtered(&state.borrow(), net, &channel, &who);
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

pub(super) fn part(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref me,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Part {
        who,
        channel,
        reason,
    } = ev
    else {
        return;
    };
    if same_name(net, &who, me) {
        remove_buffer(state, net, &channel);
        return;
    }
    if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
        b.users.remove(&fold(net, &who));
    }
    forget_host_if_gone(state, net, &who);
    if !eaten && bh.show_joins_parts {
        let r = reason
            .filter(|r| !r.is_empty())
            .map(|r| format!(" ({r})"))
            .unwrap_or_default();
        let hide = crate::ui::activity::smart_filtered(&state.borrow(), net, &channel, &who);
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

pub(super) fn kick(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref me,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Kick {
        channel,
        who,
        by,
        reason,
    } = ev
    else {
        return;
    };
    let r = reason
        .filter(|r| !r.is_empty())
        .map(|r| format!(" ({r})"))
        .unwrap_or_default();
    if same_name(net, &who, me) {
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
            bh,
            (net, &channel),
            &format!("Kicked from {channel}"),
            &format!("by {by}{r}"),
            false,
        );
    } else {
        if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
            b.users.remove(&fold(net, &who));
        }
        if !eaten {
            ev_line(state, net, &channel, "←", &format!("{by} kicked {who}{r}"));
        }
    }
    refresh_if_current(state, net, &channel);
}

pub(super) fn quit(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Quit { who, reason } = ev else {
        return;
    };
    let k = fold(net, &who);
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

pub(super) fn nick_change(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref me,
        ref bh,
        ..
    } = *cx;
    let AppEvent::NickChange { old, new } = ev else {
        return;
    };
    let ko = fold(net, &old);
    if same_name(net, &old, me) {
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
            ns.hosts.insert(fold(net, &new), h);
        }
    }
    for ch in &chans {
        if let Some(b) = state.borrow_mut().buffer_mut(net, ch) {
            members::rename(&net_isupport(net), &mut b.users, &old, &new);
            b.talk.rename(&ko, fold(net, &new));
        }
        if !eaten && (bh.show_nick_changes || same_name(net, &old, me)) {
            let hide = crate::ui::activity::smart_filtered(&state.borrow(), net, ch, &old);
            if let Some(b) = state.borrow_mut().buffer_mut(net, ch) {
                if let Some(t) = b.spoke.remove(&ko) {
                    b.spoke.insert(fold(net, &new), t);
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
    let new_key = bkey(net, &new);
    let old_is_query = state
        .borrow()
        .buffers
        .get(&old_key)
        .is_some_and(|b| b.kind == BufKind::Query);
    if old_is_query && new_key != old_key && state.borrow().buffers.contains_key(&new_key) {
        // A query with the new nick is open already. Renaming the old one
        // onto its key would drop that buffer while its row stayed in the
        // list (and, if it was on screen, leave the view showing a text no
        // longer in the map, so new lines went to an unseen buffer). Keep
        // the open one and close the old query instead.
        if state.borrow().current == old_key {
            switch_to_key(state, &new_key);
        }
        remove_buffer(state, net, &old);
        if !eaten {
            ev_line(
                state,
                net,
                &new,
                "•",
                &format!("{old} is now known as {new}"),
            );
        }
    } else if old_is_query {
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

pub(super) fn topic(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        replaying,
        ..
    } = *cx;
    let AppEvent::Topic { channel, topic, by } = ev else {
        return;
    };
    // `/topic #other` for a channel we're not in: show it where we are,
    // without opening a buffer for it.
    if state.borrow().buffer(net, &channel).is_none() {
        if !eaten && !replaying {
            let target = cx.current_name();
            let line = match &by {
                Some(by) => format!("{by} changed the topic of {channel} to: "),
                None => format!("Topic for {channel}: "),
            };
            print(
                state,
                net,
                &target,
                &[
                    Part::T("•", "event"),
                    Part::Tab,
                    Part::T(&line, "event"),
                    Part::Body(&topic, ""),
                ],
                false,
            );
        }
        return;
    }
    let is_cur = {
        let mut st = state.borrow_mut();
        if let Some(b) = st.buffer_mut(net, &channel) {
            b.topic = format::strip(&topic);
            b.topic_raw = topic.clone();
        }
        st.current == bkey(net, &channel)
    };
    if is_cur {
        let key = state.borrow().current.clone();
        switch_to_key(state, &key);
    }
    if !eaten {
        let line = match &by {
            Some(by) => format!("{by} changed the topic to: "),
            None => "Topic: ".to_string(),
        };
        print(
            state,
            net,
            &channel,
            &[
                Part::T("•", "event"),
                Part::Tab,
                Part::T(&line, "event"),
                Part::Body(&topic, ""),
            ],
            false,
        );
    }
}

pub(super) fn names(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Names { channel, names } = ev else {
        return;
    };
    // A /names the user typed: printed on 366.
    collect_names(state, net, &channel, &names);
    // Only channels we're in have a member list (no buffer for /names #other).
    if !state
        .borrow()
        .buffer(net, &channel)
        .is_some_and(|b| b.joined)
    {
        return;
    }
    if let Some(b) = state.borrow_mut().buffer_mut(net, &channel) {
        members::add_names(&net_isupport(net), &mut b.users, &names);
    }
    refresh_if_current(state, net, &channel);
}

pub(super) fn user_state(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        away_changed,
        ..
    } = *cx;
    let AppEvent::UserState { nick, userhost, .. } = ev else {
        return;
    };
    if let Some(uh) = userhost {
        if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
            ns.hosts.insert(fold(net, &nick), uh);
        }
    }
    if away_changed {
        refresh_users_soon(state);
    }
}

pub(super) fn netsplit(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        ref bh,
        ..
    } = *cx;
    let AppEvent::Netsplit { servers, nicks } = ev else {
        return;
    };
    let keys: Vec<String> = nicks.iter().map(|n| fold(net, n)).collect();
    let collapse = state.borrow().config.interface.collapse_netsplits;
    let chans: Vec<(String, Vec<String>)> = {
        let mut st = state.borrow_mut();
        // Those coming back soon are a netjoin (one line, see `activity`).
        for n in &nicks {
            st.act.split_nick(net, n);
        }
        st.buffers
            .values_mut()
            .filter(|b| b.net == net)
            .filter_map(|b| {
                let gone: Vec<String> = keys
                    .iter()
                    .filter_map(|k| b.users.remove(k))
                    .map(|u| strip_prefix(net, &u).to_string())
                    .collect();
                (!gone.is_empty()).then(|| (b.name.clone(), gone))
            })
            .collect()
    };
    if !eaten && bh.show_quits {
        let shown =
            crate::ui::activity::netsplit_servers(&servers).unwrap_or_else(|| servers.clone());
        for (ch, gone) in &chans {
            if !collapse {
                for who in gone {
                    ev_line(state, net, ch, "←", &format!("{who} quit ({servers})"));
                }
                continue;
            }
            let n = gone.len();
            let list = if n > 12 {
                format!("{}, … (+{})", gone[..12].join(", "), n - 12)
            } else {
                gone.join(", ")
            };
            ev_line(
                state,
                net,
                ch,
                "⇹",
                &format!("Netsplit {shown} — {n} quit: {list}"),
            );
        }
    }
    for n in &nicks {
        forget_host_if_gone(state, net, n);
    }
    refresh_users(state);
}

/// SETNAME: noted quietly in the network's status buffer (the member list
/// tooltip shows the new realname).
pub(super) fn realname(cx: &Cx, ev: AppEvent) {
    let Cx {
        state,
        net,
        eaten,
        replaying,
        ..
    } = *cx;
    let AppEvent::Realname { nick, realname } = ev else {
        return;
    };
    if eaten || replaying {
        return;
    }
    let real = format::strip(&realname);
    ev_line(
        state,
        net,
        STATUS,
        "•",
        &format!("{nick} changed their realname to “{real}”"),
    );
}
