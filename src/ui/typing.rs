//! IRCv3 typing notifications (`+typing` on TAGMSG): "bob is typing…" in
//! the status bar of the buffer they type in, and our own typing sent while
//! the input has text (at most one `active` per 3 s, `done` when the input
//! is cleared without sending). Both need the `message-tags` capability and
//! can be turned off (`interface.show_typing`, `interface.send_typing`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;

use super::window::{bkey, BufKind, Shared, State};
use crate::event::{ClientCommand, NetId};

/// An "active" notification is shown this long unless renewed (the spec's
/// timeout), and we resend ours at most this often.
const SHOW_FOR: Duration = Duration::from_secs(6);
const SEND_EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(in crate::ui) struct TypingState {
    /// Buffer key → (nick, shown until).
    typing: HashMap<String, Vec<(String, Instant)>>,
    /// Our own: buffer key we last saw the input for, and when we last
    /// sent `active` to it.
    seen_key: String,
    sent_active: Option<(String, Instant)>,
    /// The input was just sent (Enter): clearing it is not "done".
    just_sent: Option<Instant>,
}

/// Someone's typing state in `buffer` changed.
pub(in crate::ui) fn incoming(state: &Shared, net: NetId, buffer: &str, nick: &str, active: bool) {
    let key = bkey(net, buffer);
    {
        let mut st = state.borrow_mut();
        let list = st.act.typing.typing.entry(key.clone()).or_default();
        list.retain(|(n, _)| !n.eq_ignore_ascii_case(nick));
        if active {
            list.push((nick.to_string(), Instant::now() + SHOW_FOR));
        }
        if list.is_empty() {
            st.act.typing.typing.remove(&key);
        }
    }
    if state.borrow().current == key {
        crate::ui::layout::update_status(state);
        if active {
            // Clear the line once it expires (renewals reschedule this).
            let weak = std::rc::Rc::downgrade(state);
            glib::timeout_add_local_once(SHOW_FOR + Duration::from_millis(100), move || {
                if let Some(state) = weak.upgrade() {
                    crate::ui::layout::update_status(&state);
                }
            });
        }
    }
}

/// `nick` said something in `buffer`: they're done typing there.
pub(in crate::ui) fn spoke(state: &Shared, net: NetId, buffer: &str, nick: &str) {
    let key = bkey(net, buffer);
    let had = state
        .borrow()
        .act
        .typing
        .typing
        .get(&key)
        .is_some_and(|l| l.iter().any(|(n, _)| n.eq_ignore_ascii_case(nick)));
    if had {
        incoming(state, net, buffer, nick, false);
    }
}

/// Forget a network's typing state (disconnected).
pub(in crate::ui) fn forget_net(st: &mut State, net: NetId) {
    let prefix = bkey(net, "");
    st.act.typing.typing.retain(|k, _| !k.starts_with(&prefix));
}

/// "bob is typing…" for the buffer on screen, or None.
pub(in crate::ui) fn status_text(st: &State) -> Option<String> {
    let now = Instant::now();
    let names: Vec<&str> = st
        .act
        .typing
        .typing
        .get(&st.current)?
        .iter()
        .filter(|(_, until)| *until > now)
        .map(|(n, _)| n.as_str())
        .collect();
    Some(match names.as_slice() {
        [] => return None,
        [a] => format!("{a} is typing…"),
        [a, b] => format!("{a} and {b} are typing…"),
        [a, ..] => format!("{a} and {} others are typing…", names.len() - 1),
    })
}

/// Watch the input line to send our own typing notifications.
pub(in crate::ui) fn wire(state: &Shared) {
    let entry = state.borrow().w.entry.clone();
    {
        let weak = std::rc::Rc::downgrade(state);
        // Connected before the command handler (which clears the entry).
        entry.connect_activate(move |_| {
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().act.typing.just_sent = Some(Instant::now());
            }
        });
    }
    let weak = std::rc::Rc::downgrade(state);
    entry.connect_changed(move |e| {
        let Some(state) = weak.upgrade() else { return };
        let text = e.text();
        on_input(&state, text.as_str());
    });
}

fn on_input(state: &Shared, text: &str) {
    let Ok(mut st) = state.try_borrow_mut() else {
        return;
    };
    let key = st.current.clone();
    // Switching buffers restores that buffer's draft: not typing.
    if st.act.typing.seen_key != key {
        st.act.typing.seen_key = key;
        return;
    }
    if !st.config.interface.send_typing {
        return;
    }
    let Some(b) = st.cur() else { return };
    // DCC chats (`=nick`) have no typing notifications.
    if !matches!(b.kind, BufKind::Channel | BufKind::Query) || b.name.starts_with('=') {
        return;
    }
    let (net, target) = (b.net, b.name.clone());
    let enabled = st
        .nets
        .get(&net)
        .is_some_and(|n| n.connected && n.info.caps.iter().any(|c| c == "message-tags"));
    if !enabled {
        return;
    }
    let now = Instant::now();
    let line =
        if text.is_empty() || text.starts_with('/') {
            // Cleared (or turned into a command) after we said we were typing.
            let sent = st
                .act
                .typing
                .sent_active
                .take()
                .filter(|(k, at)| *k == st.current && now.duration_since(*at) < SHOW_FOR);
            let just_sent = st
                .act
                .typing
                .just_sent
                .take()
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1));
            if sent.is_none() || just_sent {
                return;
            }
            format!("@+typing=done TAGMSG {target}")
        } else {
            let recent =
                st.act.typing.sent_active.as_ref().is_some_and(|(k, at)| {
                    *k == st.current && now.duration_since(*at) < SEND_EVERY
                });
            if recent {
                return;
            }
            st.act.typing.sent_active = Some((st.current.clone(), now));
            format!("@+typing=active TAGMSG {target}")
        };
    let tx = st.cmd_tx.clone();
    drop(st);
    // Straight to the network (not through scripts' "send" filter: it is
    // not a line the user wrote).
    let _ = tx.send_blocking((net, ClientCommand::Raw(line)));
}
