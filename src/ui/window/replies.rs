//! Replies to commands the user typed: where they should be shown.
//!
//! `/whois` and `/names` replies come back as numerics with no link to the
//! buffer the command was typed in; these remember it until the reply ends.

use std::collections::HashMap;

use crate::event::NetId;

use super::*;

#[derive(Default)]
pub(in crate::ui) struct Replies {
    /// "net/lowercase channel" → buffer `/names` was typed in, names so far.
    names: HashMap<String, (String, Vec<String>)>,
    /// "net/lowercase nick" → buffer `/whois` or `/whowas` was typed in.
    whois: HashMap<String, String>,
}

/// Requests nobody answers (a server that drops them) can't pile up.
const MAX_PENDING: usize = 64;

fn key(net: NetId, name: &str) -> String {
    format!("{net}/{}", super::fold(net, name))
}

/// `buffer` if it exists on `net`, else `fallback`.
pub(in crate::ui) fn existing_or(
    state: &Shared,
    net: NetId,
    buffer: &str,
    fallback: &str,
) -> String {
    if !buffer.is_empty() && state.borrow().buffer(net, buffer).is_some() {
        buffer.to_string()
    } else {
        fallback.to_string()
    }
}

/// The user asked for `/names channel` in `from`.
pub(in crate::ui) fn expect_names(state: &Shared, net: NetId, channel: &str, from: &str) {
    let mut st = state.borrow_mut();
    let names = &mut st.replies.names;
    if names.len() >= MAX_PENDING {
        names.clear();
    }
    names.insert(key(net, channel), (from.to_string(), Vec::new()));
}

/// A 353 for `channel`: collect it if the user asked. True if they did.
pub(in crate::ui) fn collect_names(
    state: &Shared,
    net: NetId,
    channel: &str,
    names: &[String],
) -> bool {
    match state.borrow_mut().replies.names.get_mut(&key(net, channel)) {
        Some((_, all)) => {
            all.extend(names.iter().cloned());
            true
        }
        None => false,
    }
}

/// 366: the names the user asked for, and the buffer they asked in.
pub(in crate::ui) fn take_names(
    state: &Shared,
    net: NetId,
    channel: &str,
) -> Option<(String, Vec<String>)> {
    state.borrow_mut().replies.names.remove(&key(net, channel))
}

/// The user asked for `/whois nick` (or `/whowas`) in `from`.
pub(in crate::ui) fn expect_whois(state: &Shared, net: NetId, nick: &str, from: &str) {
    let mut st = state.borrow_mut();
    let whois = &mut st.replies.whois;
    if whois.len() >= MAX_PENDING {
        whois.clear();
    }
    whois.insert(key(net, nick), from.to_string());
}

/// Where a WHOIS reply about `nick` goes: the buffer `/whois` was typed in
/// (forgotten once `done`), else `nick`'s query, else `fallback`.
pub(in crate::ui) fn whois_buffer(
    state: &Shared,
    net: NetId,
    nick: &str,
    done: bool,
    fallback: &str,
) -> String {
    let k = key(net, nick);
    let asked = {
        let mut st = state.borrow_mut();
        if done {
            st.replies.whois.remove(&k)
        } else {
            st.replies.whois.get(&k).cloned()
        }
    };
    match asked {
        Some(b) => existing_or(state, net, &b, fallback),
        None => existing_or(state, net, nick, fallback),
    }
}

/// "Names #chan (3): @op +voice user", highest rank first.
pub(in crate::ui) fn format_names(channel: &str, syms: &str, names: &[String]) -> String {
    if names.is_empty() {
        return format!("Names {channel}: nobody visible (no such channel, or it is secret)");
    }
    let mut list: Vec<&String> = names.iter().collect();
    let rank = |n: &str| {
        n.chars()
            .next()
            .and_then(|c| syms.find(c))
            .unwrap_or(syms.len())
    };
    list.sort_by_key(|n| {
        (
            rank(n),
            n.trim_start_matches(|c| syms.contains(c)).to_lowercase(),
        )
    });
    list.dedup();
    let body: Vec<&str> = list.iter().map(|s| s.as_str()).collect();
    format!("Names {channel} ({}): {}", list.len(), body.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sorted_by_rank() {
        let names: Vec<String> = ["bob", "+carol", "@alice", "%dave", "Adam", "@ChanServ"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            format_names("#c", "~&@%+", &names),
            "Names #c (6): @alice @ChanServ %dave +carol Adam bob"
        );
        assert!(format_names("#c", "@+", &[]).starts_with("Names #c: nobody"));
    }
}
