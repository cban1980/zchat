//! Who you are talking to, for Tab completion.
//!
//! Each channel remembers when people spoke, when they mentioned you and
//! when you addressed them. Tab offers first whoever you are in a
//! conversation with, then whoever spoke last, then everybody else.

use std::cmp::Reverse;
use std::collections::HashMap;

use super::window::{fold, strip_prefix, BufKind, Buffer, Shared};
use crate::event::NetId;

/// A conversation is over after this long without a word between you.
const CONVERSATION: i64 = 30 * 60;

#[derive(Default, Debug)]
pub(super) struct Talk {
    /// Counts up, so that lines within the same second keep their order.
    seq: u64,
    people: HashMap<String, Person>,
}

#[derive(Default, Debug, Clone)]
struct Person {
    /// `seq` of their latest line.
    spoke: u64,
    /// `seq` and time of the latest line between you and them.
    with_me: Option<(u64, i64)>,
}

impl Talk {
    /// `who` said something, `to_me` if it mentioned you.
    fn heard(&mut self, who: String, to_me: bool, at: i64) {
        self.seq += 1;
        let p = self.people.entry(who).or_default();
        p.spoke = self.seq;
        if to_me {
            p.with_me = Some((self.seq, at));
        }
    }

    /// You addressed `who`.
    fn addressed(&mut self, who: String, at: i64) {
        self.seq += 1;
        self.people.entry(who).or_default().with_me = Some((self.seq, at));
    }

    pub fn rename(&mut self, old: &str, new: String) {
        if let Some(p) = self.people.remove(old) {
            self.people.insert(new, p);
        }
    }

    pub fn refold(&mut self, fold: impl Fn(&str) -> String) {
        self.people = std::mem::take(&mut self.people)
            .into_iter()
            .map(|(k, v)| (fold(&k), v))
            .collect();
    }

    /// Sort key of `who`: smallest first.
    fn rank(&self, who: &str, now: i64) -> (Reverse<u64>, Reverse<u64>) {
        let p = self.people.get(who).cloned().unwrap_or_default();
        let talking = p
            .with_me
            .filter(|(_, at)| now - at <= CONVERSATION)
            .map_or(0, |(seq, _)| seq);
        (Reverse(talking), Reverse(p.spoke))
    }

    fn talking_with(&self, who: &str, now: i64) -> bool {
        self.rank(who, now).0 != Reverse(0)
    }
}

/// The nicks a line starts with: "bob: hi", "bob, alice: hi", "@bob hi".
fn addressees(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let nick = word.trim_end_matches([':', ',']);
        let at = nick.strip_prefix('@');
        if nick.len() == word.len() && at.is_none() {
            break;
        }
        out.push(at.unwrap_or(nick));
        if word.ends_with(':') {
            break;
        }
    }
    out
}

/// Someone (or you, on another client) said `text` in a channel.
pub(super) fn heard(state: &Shared, net: NetId, chan: &str, me: &str, from: &str, text: &str) {
    if fold(net, me) == fold(net, from) {
        return said(state, net, chan, text);
    }
    let mut st = state.borrow_mut();
    let at = st.replay_ts.unwrap_or_else(crate::util::now);
    if let Some(b) = channel(&mut st.buffers, net, chan) {
        let to_me = crate::automation::mentions(text, me);
        b.talk.heard(fold(net, from), to_me, at);
    }
}

/// You said `text` in a channel.
pub(super) fn said(state: &Shared, net: NetId, chan: &str, text: &str) {
    let mut st = state.borrow_mut();
    let at = st.replay_ts.unwrap_or_else(crate::util::now);
    let Some(b) = channel(&mut st.buffers, net, chan) else {
        return;
    };
    // The first one named ends up as the latest.
    for nick in addressees(text).into_iter().rev() {
        let who = fold(net, nick);
        if b.users.contains_key(&who) {
            b.talk.addressed(who, at);
        }
    }
}

fn channel<'a>(
    buffers: &'a mut HashMap<String, Buffer>,
    net: NetId,
    name: &str,
) -> Option<&'a mut Buffer> {
    buffers
        .get_mut(&super::window::bkey(net, name))
        .filter(|b| b.kind == BufKind::Channel)
}

/// Nicks in `b` that `typed` can become, best guess first. With nothing
/// typed: only the people you are talking with.
pub(super) fn candidates(b: &Buffer, me: &str, typed: &str) -> Vec<String> {
    if b.kind == BufKind::Query {
        let fits = !typed.is_empty() && b.name.to_lowercase().starts_with(&typed.to_lowercase());
        return if fits { vec![b.name.clone()] } else { vec![] };
    }
    let nicks: Vec<&str> = b.users.values().map(|u| strip_prefix(b.net, u)).collect();
    choose(&nicks, &b.talk, me, typed, crate::util::now(), |n| {
        fold(b.net, n)
    })
}

fn choose(
    nicks: &[&str],
    talk: &Talk,
    me: &str,
    typed: &str,
    now: i64,
    fold: impl Fn(&str) -> String,
) -> Vec<String> {
    let typed = typed.to_lowercase();
    let mine = fold(me);
    let mut found: Vec<_> = nicks
        .iter()
        .filter_map(|nick| {
            let who = fold(nick);
            let lower = nick.to_lowercase();
            let fit = if typed.is_empty() {
                (who != mine && talk.talking_with(&who, now)).then_some(0)
            } else if lower.starts_with(&typed) {
                Some(0)
            } else {
                // "bob" also finds "_bob" and "[bob]", after the others.
                let bare = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
                bare.starts_with(&typed).then_some(1)
            }?;
            Some(((who == mine, fit, talk.rank(&who, now), lower), nick))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, n)| n.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NICKS: [&str; 6] = ["alan", "albert", "Alice", "_alex", "bob", "alme"];

    fn tab(t: &Talk, typed: &str, now: i64) -> Vec<String> {
        choose(&NICKS, t, "alme", typed, now, str::to_lowercase)
    }

    #[test]
    fn alphabetical_until_somebody_speaks_and_yourself_last() {
        let t = Talk::default();
        assert_eq!(
            tab(&t, "al", 0),
            ["alan", "albert", "Alice", "_alex", "alme"]
        );
        assert!(tab(&t, "", 0).is_empty());
        assert_eq!(tab(&t, "_", 0), ["_alex"]);
    }

    #[test]
    fn who_you_talk_with_comes_before_who_spoke_last() {
        let mut t = Talk::default();
        t.heard("albert".into(), true, 100);
        t.heard("alan".into(), false, 100);
        t.heard("alice".into(), false, 100);
        assert_eq!(tab(&t, "a", 110)[..3], ["albert", "Alice", "alan"]);
        t.addressed("alan".into(), 120);
        assert_eq!(tab(&t, "a", 130)[..3], ["alan", "albert", "Alice"]);
        assert_eq!(tab(&t, "", 130), ["alan", "albert"]);
        // Half an hour later it is over.
        let later = 121 + CONVERSATION;
        assert_eq!(tab(&t, "a", later)[..3], ["Alice", "alan", "albert"]);
        assert!(tab(&t, "", later).is_empty());
    }

    #[test]
    fn a_new_nick_is_still_the_same_person() {
        let mut t = Talk::default();
        t.heard("al".into(), true, 1);
        t.rename("al", "bob".into());
        assert_eq!(tab(&t, "", 2), ["bob"]);
    }

    #[test]
    fn who_a_line_is_for() {
        assert_eq!(addressees("bob: hi alice: x"), ["bob"]);
        assert_eq!(addressees("bob, alice: hi"), ["bob", "alice"]);
        assert_eq!(addressees("@bob hi"), ["bob"]);
        assert!(addressees("hi bob: x").is_empty());
        assert!(addressees("").is_empty());
    }
}
