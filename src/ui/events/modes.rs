//! Channel and user modes.

use crate::event::AppEvent;
use crate::irc::is_channel;

use super::*;

pub(super) fn mode(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, net, eaten, ..
    } = *cx;
    let AppEvent::Mode { target, by, modes } = ev else {
        return;
    };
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

/// Apply a "+iw-x"-style user mode change to a mode string (user modes
/// take no parameters; channel modes use `Isupport::merge_modes`).
pub(super) fn merge_modes(cur: &str, change: &str) -> String {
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

pub(super) fn track_chan_modes(state: &Shared, net: NetId, chan: &str, modes: &str) {
    let isup = isupport(state, net);
    if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
        b.modes = isup.merge_modes(&b.modes, modes);
    }
    crate::ui::layout::update_status(state);
}

pub(super) fn apply_channel_modes(state: &Shared, net: NetId, channel: &str, modes: &str) {
    let isup = isupport(state, net);
    if let Some(b) = state.borrow_mut().buffer_mut(net, channel) {
        members::apply_modes(&isup, &mut b.users, modes);
    }
}
