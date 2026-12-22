//! Activity bookkeeping that modern clients have and HexChat lacked:
//!
//! * the **read marker** — a "new messages" line where you left a buffer,
//! * per-buffer **notification levels** (all / highlights only / muted),
//! * the **smart filter** — joins, parts and quits of people who haven't
//!   spoken recently are hidden (and a join is shown again if they talk),
//! * **netsplit / netjoin collapsing** into one line per channel,
//! * **highlight regexes**, notification **sounds**, and away-state of nicks.

use std::collections::{BTreeMap, HashMap, HashSet};

use gtk::glib;
use gtk::prelude::*;

use super::window::{print, BufKind, Buffer, Part, Shared, State, GLOBAL, STATUS};
use crate::config::Behavior;
use crate::event::NetId;
use zchat::interface::{Interface, NotifyLevel};

/// Lines of a netsplit or netjoin waiting to be printed as one.
#[derive(Default)]
struct Pending {
    servers: String,
    /// channel → nicks
    chans: BTreeMap<String, Vec<String>>,
}

#[derive(Default)]
pub(super) struct Activity {
    /// (net, lowercase nick) of users known to be away (away-notify / WHO).
    pub away: HashSet<(NetId, String)>,
    splits: HashMap<NetId, Pending>,
    joins: HashMap<NetId, Pending>,
    /// (net, lowercase nick) → when they left in a netsplit.
    split_nicks: HashMap<(NetId, String), i64>,
    /// Compiled `interface.highlight_regex`.
    hl_regex: Vec<glib::Regex>,
    /// A coalesced member-list rebuild is queued.
    pub users_pending: bool,
    /// When query buffers were opened by incoming messages (rate limit).
    new_queries: std::collections::VecDeque<i64>,
}

impl Activity {
    pub fn is_away(&self, net: NetId, nick: &str) -> bool {
        self.away.contains(&(net, nick.to_lowercase()))
    }
    pub fn set_away(&mut self, net: NetId, nick: &str, away: bool) {
        let k = (net, nick.to_lowercase());
        if away {
            self.away.insert(k);
        } else {
            self.away.remove(&k);
        }
    }
    pub fn forget_net(&mut self, net: NetId) {
        self.away.retain(|(n, _)| *n != net);
        self.split_nicks.retain(|(n, _), _| *n != net);
    }
}

// =========================================================================
// Notification levels
// =========================================================================

/// The notification level of buffer `name` on `net`.
pub(super) fn level(st: &State, net: NetId, name: &str) -> NotifyLevel {
    if net == GLOBAL {
        return NotifyLevel::All;
    }
    st.config.interface.buffer(&st.net_name(net), name).notify
}

/// Set (and persist) a buffer's notification level.
pub(super) fn set_level(state: &Shared, net: NetId, name: &str, lvl: NotifyLevel) {
    {
        let mut st = state.borrow_mut();
        let network = st.net_name(net);
        st.config
            .interface
            .update_buffer(&network, name, |p| p.notify = lvl);
        st.layout_dirty = true;
        if lvl == NotifyLevel::Mute {
            if let Some(b) = st.buffer_mut(net, name) {
                b.unread = 0;
                b.highlights = 0;
                b.low = 0;
                super::window::update_badge(b);
            }
        }
    }
    super::layout::schedule(state);
    super::window::update_tray(state);
}

/// Query buffers opened by strangers' messages, at most this many a minute;
/// more go to the status buffer (PM floods from many nicks).
const MAX_NEW_QUERIES_PER_MIN: usize = 5;

/// May a private message from `from` open (or use) a query buffer?
pub(super) fn may_open_query(state: &Shared, net: NetId, from: &str) -> bool {
    let mut st = state.borrow_mut();
    if st.buffer(net, from).is_some() || st.replay_ts.is_some() {
        return true;
    }
    let now = zchat::util::now();
    let q = &mut st.act.new_queries;
    while q.front().is_some_and(|t| now - t >= 60) {
        q.pop_front();
    }
    if q.len() >= MAX_NEW_QUERIES_PER_MIN {
        return false;
    }
    q.push_back(now);
    true
}

// =========================================================================
// Read marker
// =========================================================================

/// Put the "new messages" line at the end of `b`'s text (moving it if it
/// was elsewhere). Called right before the first unseen line is printed.
pub(super) fn place_marker(b: &mut Buffer) {
    let text = b.text.clone();
    remove_marker(b);
    let mut iter = text.end_iter();
    let start = text.create_mark(None, &iter, true);
    if text.char_count() > 0 {
        super::window::newline(&text, &mut iter);
    }
    text.insert_with_tags_by_name(
        &mut iter,
        "──────────  new messages  ──────────",
        &["readmarker"],
    );
    let end = text.create_mark(None, &text.end_iter(), true);
    b.marker = Some((start, end));
}

pub(super) fn remove_marker(b: &mut Buffer) {
    if let Some((s, e)) = b.marker.take() {
        let text = &b.text;
        if !s.is_deleted() && !e.is_deleted() {
            let (mut a, mut z) = (text.iter_at_mark(&s), text.iter_at_mark(&e));
            if a.offset() < z.offset() {
                text.delete(&mut a, &mut z);
            }
        }
        if !s.is_deleted() {
            text.delete_mark(&s);
        }
        if !e.is_deleted() {
            text.delete_mark(&e);
        }
    }
}

/// Scroll the view to the read marker of the current buffer, if it has one.
pub(super) fn scroll_to_marker(state: &Shared) -> bool {
    let st = state.borrow();
    let Some((s, _)) = st.cur().and_then(|b| b.marker.clone()) else {
        return false;
    };
    st.w.view.scroll_to_mark(&s, 0.0, true, 0.0, 0.3);
    true
}

/// The window lost or got focus: lines arriving while it's in the
/// background go below a read marker in the current buffer too.
pub(super) fn window_focus_changed(state: &Shared, active: bool) {
    let Ok(mut st) = state.try_borrow_mut() else {
        return;
    };
    let cur = st.current.clone();
    if let Some(b) = st.buffers.get_mut(&cur) {
        b.marker_pending = !active;
    }
}

// =========================================================================
// Smart filter
// =========================================================================

/// Remember that `nick` spoke in `buffer` (and reveal their hidden join).
pub(super) fn spoke(state: &Shared, net: NetId, buffer: &str, nick: &str) {
    let mut st = state.borrow_mut();
    let Some(b) = st.buffer_mut(net, buffer) else {
        return;
    };
    if b.kind != BufKind::Channel {
        return;
    }
    let k = nick.to_lowercase();
    b.spoke.insert(k.clone(), zchat::util::now());
    // Unmask lines hidden for this nick (their join, nick change).
    let table = b.text.tag_table();
    let (Some(tag), Some(filtered)) = (table.lookup(&format!("sf:{k}")), table.lookup("filtered"))
    else {
        return;
    };
    let text = b.text.clone();
    let mut it = text.start_iter();
    loop {
        if !it.starts_tag(Some(&tag)) && !it.forward_to_tag_toggle(Some(&tag)) {
            break;
        }
        let start = it;
        if !it.forward_to_tag_toggle(Some(&tag)) {
            it = text.end_iter();
        }
        text.remove_tag(&filtered, &start, &it);
        if it.is_end() {
            break;
        }
    }
    table.remove(&tag);
}

/// Should a join/part/quit/nick line for `nick` in `chan` be hidden?
pub(super) fn smart_filtered(st: &State, net: NetId, chan: &str, nick: &str) -> bool {
    if net == GLOBAL || !zchat::irc::is_channel(chan) {
        return false;
    }
    let i = &st.config.interface;
    if !i.smart_filter_for(&st.net_name(net), chan) {
        return false;
    }
    if st.nick(net).eq_ignore_ascii_case(nick) {
        return false;
    }
    let window = i64::from(i.smart_filter_minutes.max(1)) * 60;
    !st.buffer(net, chan)
        .and_then(|b| b.spoke.get(&nick.to_lowercase()))
        .is_some_and(|t| zchat::util::now() - t <= window)
}

/// Show or hide already-filtered lines per the buffers' current settings.
pub(super) fn apply_filter_visibility(st: &State) {
    for b in st.buffers.values() {
        if let Some(t) = b.text.tag_table().lookup("filtered") {
            t.set_invisible(
                st.config
                    .interface
                    .smart_filter_for(&st.net_name(b.net), &b.name),
            );
        }
    }
}

// =========================================================================
// Netsplits
// =========================================================================

/// "irc.a.net irc.b.net" → Some(that), the quit message of a netsplit.
pub(super) fn netsplit_servers(reason: &str) -> Option<String> {
    let mut it = reason.split(' ');
    let (Some(a), Some(b), None) = (it.next(), it.next(), it.next()) else {
        return None;
    };
    let host = |h: &str| {
        let parts: Vec<&str> = h.split('.').collect();
        parts.len() >= 2
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '*')
            })
    };
    (host(a) && host(b) && a != b).then(|| format!("{a} ↮ {b}"))
}

/// A user quit in a netsplit: collect them, print one line per channel soon.
pub(super) fn split_quit(state: &Shared, net: NetId, who: &str, servers: &str, chans: &[String]) {
    let first = {
        let mut st = state.borrow_mut();
        st.act
            .split_nicks
            .insert((net, who.to_lowercase()), zchat::util::now());
        let p = st.act.splits.entry(net).or_default();
        let first = p.chans.is_empty();
        p.servers = servers.to_string();
        for c in chans {
            p.chans.entry(c.clone()).or_default().push(who.to_string());
        }
        first
    };
    if first {
        flush_later(state, net, true);
    }
}

/// A join that is someone coming back from a netsplit is collected into a
/// netjoin line. Returns true if the join was taken care of.
pub(super) fn netjoin(state: &Shared, net: NetId, who: &str, chan: &str) -> bool {
    let first = {
        let mut st = state.borrow_mut();
        if !st.config.interface.collapse_netsplits {
            return false;
        }
        let k = (net, who.to_lowercase());
        let recent = st
            .act
            .split_nicks
            .get(&k)
            .is_some_and(|t| zchat::util::now() - t < 30 * 60);
        if !recent {
            return false;
        }
        let p = st.act.joins.entry(net).or_default();
        let first = p.chans.is_empty();
        p.chans
            .entry(chan.to_string())
            .or_default()
            .push(who.to_string());
        first
    };
    if first {
        flush_later(state, net, false);
    }
    true
}

fn flush_later(state: &Shared, net: NetId, split: bool) {
    let weak = std::rc::Rc::downgrade(state);
    glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
        let Some(state) = weak.upgrade() else { return };
        let p = {
            let mut st = state.borrow_mut();
            if split {
                st.act.splits.remove(&net)
            } else {
                st.act.joins.remove(&net)
            }
        };
        let Some(p) = p else { return };
        for (chan, mut nicks) in p.chans {
            if state.borrow().buffer(net, &chan).is_none() {
                continue;
            }
            nicks.dedup();
            let n = nicks.len();
            let shown = if n > 12 {
                format!("{}, … (+{})", nicks[..12].join(", "), n - 12)
            } else {
                nicks.join(", ")
            };
            let line = if split {
                format!("Netsplit {} — {n} quit: {shown}", p.servers)
            } else {
                format!("Netjoin — {n} back: {shown}")
            };
            print(
                &state,
                net,
                &chan,
                &[
                    Part::T(if split { "⇹" } else { "⇄" }, "event"),
                    Part::Tab,
                    Part::T(&line, "event"),
                ],
                false,
            );
        }
        if !split {
            // Those who came back are no longer "split".
            state
                .borrow_mut()
                .act
                .split_nicks
                .retain(|_, t| zchat::util::now() - *t < 30 * 60);
        }
    });
}

// =========================================================================
// Highlights, sounds
// =========================================================================

/// Recompile `interface.highlight_regex` (invalid patterns are reported).
pub(super) fn compile_highlights(state: &Shared) {
    let pats = state.borrow().config.interface.highlight_regex.clone();
    let mut out = Vec::new();
    for p in pats.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        match glib::Regex::new(
            p,
            glib::RegexCompileFlags::CASELESS | glib::RegexCompileFlags::OPTIMIZE,
            glib::RegexMatchFlags::empty(),
        ) {
            Ok(Some(r)) => out.push(r),
            Ok(None) => {}
            Err(e) => super::window::sys_err(
                state,
                GLOBAL,
                STATUS,
                &format!(
                    "Highlight pattern {p:?} is not a valid regex: {}",
                    e.message()
                ),
            ),
        }
    }
    state.borrow_mut().act.hl_regex = out;
}

/// Highlight check: nick, highlight words and the highlight regexes.
pub(super) fn is_highlight(
    state: &Shared,
    bh: &Behavior,
    me: &str,
    from: &str,
    text: &str,
) -> bool {
    if zchat::automation::is_highlight(bh, me, from, text) {
        return true;
    }
    if bh
        .highlight_ignore_nicks
        .iter()
        .any(|n| n.trim().eq_ignore_ascii_case(from))
    {
        return false;
    }
    let st = state.borrow();
    if st.act.hl_regex.is_empty() {
        return false;
    }
    let plain = glib::GString::from(zchat::format::strip(text));
    st.act.hl_regex.iter().any(|r| {
        r.match_(plain.as_gstr(), glib::RegexMatchFlags::empty())
            .is_some()
    })
}

/// Play the notification sound (if enabled): `sound_file` via
/// `pw-play`/`paplay`, else the desktop's message sound via `canberra-gtk-play`.
pub(super) fn play_sound(i: &Interface) {
    if !i.sound {
        return;
    }
    let file = i.sound_file.trim();
    let candidates: Vec<(&str, Vec<String>)> = if file.is_empty() {
        vec![(
            "canberra-gtk-play",
            vec![
                "-i".into(),
                "message-new-instant".into(),
                "-d".into(),
                "zchat".into(),
            ],
        )]
    } else {
        let f = zchat::config::expand_tilde(file);
        vec![
            ("pw-play", vec![f.clone()]),
            ("paplay", vec![f.clone()]),
            ("canberra-gtk-play", vec!["-f".into(), f]),
        ]
    };
    for (prog, args) in candidates {
        if glib::find_program_in_path(prog).is_none() {
            continue;
        }
        match std::process::Command::new(prog)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                // Reap it in the background so it doesn't linger as a zombie.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return;
            }
            Err(e) => log::debug!("sound: {prog}: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netsplit_detection() {
        assert!(netsplit_servers("irc.a.net irc.b.net").is_some());
        assert!(netsplit_servers("*.net *.split").is_some());
        assert!(netsplit_servers("Quit: bye").is_none());
        assert!(netsplit_servers("going to sleep").is_none());
        assert!(netsplit_servers("irc.a.net irc.a.net").is_none());
        assert!(netsplit_servers("a.b c.d e.f").is_none());
    }
}
