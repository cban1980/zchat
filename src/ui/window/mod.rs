//! The main window: a modern libadwaita take on the XChat/HexChat layout.
//!
//! ```text
//! ┌ zchat          [Connect▾] ┬ #rust                      👥 ☰ ┐
//! │ ⌂ zchat                   │ Topic of the channel             │
//! │ ● LIBERA.CHAT             ├──────────────────────────┬───────┤
//! │   # rust            (3)   │ 12:00     alice │ hello   │ OPS   │
//! │   (B) bob                 │ 12:01       bob │ hi! 🦀  │ @alice│
//! │ ○ OFTC                    │ ── Monday, 21 December ──│ USERS │
//! │                           │ ╭ ztest  [ message… ] 😀 ➤╮│ bob  │
//! └───────────────────────────┴──────────────────────────┴───────┘
//! ```
//!
//! Each network has an id ([`NetId`]); buffers are keyed by (net, name).
//! Net 0 is the global "zchat" buffer for messages not tied to a network.
//! The input line and `/commands` live in [`super::commands`], right-click
//! menus in [`super::menus`].

use super::commands::Ctx;
use crate::config::{Behavior, Config, Identity, Network};
use crate::event::{ConnectParams, NetCommand, NetId};
use crate::logging::ChatLogger;
use crate::scripting::ScriptEngine;
use crate::tray::{TrayHandle, TrayState};
use adw::prelude::*;
use gtk::gio;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Instant;

mod actions;
mod buffers;
mod build;
mod net;
mod notify;
pub(in crate::ui) mod popup;
mod print;
mod replies;
mod settings;
mod tags;

pub(in crate::ui) use actions::*;
pub(in crate::ui) use buffers::*;
pub use build::build;
pub(in crate::ui) use build::*;
pub(in crate::ui) use net::*;
pub(in crate::ui) use notify::*;
pub(in crate::ui) use print::*;
pub(in crate::ui) use replies::*;
pub(in crate::ui) use settings::*;
pub(in crate::ui) use tags::*;

/// Name of every network's status buffer (net 0's is the global one).
pub(super) const STATUS: &str = "status";

/// Net 0: the global context.
pub(super) const GLOBAL: NetId = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum BufKind {
    Status,
    Channel,
    Query,
}

pub(super) struct Buffer {
    pub net: NetId,
    pub name: String,
    pub kind: BufKind,
    pub text: gtk::TextBuffer,
    pub end_mark: gtk::TextMark,
    pub topic: String,
    /// The topic with its formatting codes, for editing.
    pub topic_raw: String,
    /// lowercase nick -> nick with mode prefix (e.g. "@alice")
    pub users: BTreeMap<String, String>,
    pub row: gtk::ListBoxRow,
    pub label: gtk::Label,
    pub badge: gtk::Label,
    /// Icon / avatar (hidden in the WeeChat style).
    pub icon: Option<gtk::Widget>,
    /// Lines of low activity (joins, parts…) since last viewed.
    pub low: u32,
    /// Opening order (changed by /buffer move).
    pub order: u64,
    /// Channel modes, e.g. "+nt".
    pub modes: String,
    /// Full mode line from RPL_CHANNELMODEIS, e.g. "+ntkl secret 50".
    pub mode_line: String,
    /// Connection dot (network rows only).
    pub dot: Option<gtk::Box>,
    pub unread: u32,
    pub highlights: u32,
    /// Date (YYYY-MM-DD) of the last printed line, for day separators.
    pub last_day: String,
    /// False after we were kicked / disconnected but kept the buffer open.
    pub joined: bool,
    /// lowercase nick -> unix time they last spoke (smart filter).
    pub spoke: HashMap<String, i64>,
    /// Who talks with whom, for Tab completion.
    pub talk: crate::ui::talk::Talk,
    /// Lines sent from this buffer (Up/Down), and unsent input.
    pub history: Vec<String>,
    pub draft: String,
    /// Prune unused text tags (links, nicks, colors) above this many.
    pub tag_limit: i32,
    /// Bouncer mode: how far the core's history is shown here.
    pub wm: Watermark,
}

/// Bouncer mode: what a buffer shows of the core's history, by the core's
/// timestamps: the time of the newest line and how many lines carry
/// exactly that time. A re-attach keeps the buffer; the replay then only
/// adds what is newer.
#[derive(Default, Debug)]
pub(super) struct Watermark {
    ts: i64,
    n: u32,
    /// Re-attached: replayed events at or before the old mark are on screen.
    pub reconcile: bool,
    /// What a replay must skip: events before `skip_ts`, and the first
    /// `skip_left` ones stamped exactly `skip_ts` (the mark when the buffer
    /// was kept; `ts`/`n` keep moving as new lines are shown).
    skip_ts: i64,
    skip_left: u32,
}

impl Watermark {
    /// A line stamped `ts` by the core was shown.
    pub fn note(&mut self, ts: i64) {
        if ts > self.ts {
            self.ts = ts;
            self.n = 1;
        } else if ts == self.ts {
            self.n += 1;
        }
    }

    /// Core time of the newest line shown (0: none yet).
    pub fn last(&self) -> i64 {
        self.ts
    }

    /// A re-attach keeps the buffer: the replay only adds what is newer.
    pub fn start_reconcile(&mut self) {
        self.reconcile = true;
        self.skip_ts = self.ts;
        self.skip_left = self.n;
    }

    /// Replay: is the event stamped `ts` already shown?
    pub fn replay_seen(&mut self, ts: i64) -> bool {
        if !self.reconcile {
            return false;
        }
        if ts < self.skip_ts {
            return true;
        }
        if ts == self.skip_ts && self.skip_left > 0 {
            self.skip_left -= 1;
            return true;
        }
        false
    }
}

/// A query closed in bouncer mode.
pub(super) struct ClosedQuery {
    pub net: NetId,
    /// Its name: ids can change when the core restarts.
    pub network: String,
    pub nick: String,
    /// Core time up to which everything had been seen.
    pub upto: i64,
    /// The core has been told.
    pub sent: bool,
}

/// Per-network connection state.
pub(super) struct NetState {
    pub name: String,
    pub nick: String,
    pub connected: bool,
    pub auto_away: bool,
    /// Fingerprint of the last certificate we rejected (for /trustcert).
    pub rejected_fp: Option<String>,
    pub params: Option<ConnectParams>,
    /// Our user modes on this network, e.g. "+iw".
    pub usermodes: String,
    /// lowercase nick -> "user@host", from JOIN and WHO replies.
    pub hosts: HashMap<String, String>,
    pub away: bool,
    /// ISUPPORT, caps, lag (`info.lag_ms`), away members, notify state.
    pub info: crate::irc::NetInfo,
}

pub(super) struct Widgets {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub title: adw::WindowTitle,
    pub buffer_list: gtk::ListBox,
    pub view: gtk::TextView,
    pub scroller: gtk::ScrolledWindow,
    /// The chat view sticks to its newest line (see `build::follow_bottom`).
    pub follow: Rc<std::cell::Cell<bool>>,
    /// Set while a buffer switch waits for GTK to measure the new buffer
    /// (see `build::show_buffer`).
    pub switching: Rc<std::cell::Cell<Option<f64>>>,
    pub nick_button: gtk::Button,
    pub entry: gtk::Entry,
    pub emoji_button: gtk::MenuButton,
    pub user_list: gtk::ListBox,
    pub members_button: gtk::ToggleButton,
    pub buflist_button: gtk::ToggleButton,
    pub members_title: gtk::Label,
    pub networks_menu: gio::Menu,
    /// Holds the Paned tree built by `layout::build_panes`.
    pub layout_box: gtk::Box,
    pub buf_pane: gtk::Box,
    pub nick_pane: gtk::Box,
    pub chat_box: gtk::Box,
    pub status_bar: gtk::Label,
    /// Script popups floating over the chat view.
    pub popup: popup::Popup,
    /// Matches for the `:emoji` being typed.
    pub emoji_popup: crate::ui::emoji_popup::EmojiPopup,
    /// Shown while files are dragged over the chat.
    pub drop_hint: gtk::Label,
}

pub(super) struct Completion {
    pub prefix_start: usize,
    /// What stood after the cursor.
    pub rest: String,
    pub candidates: Vec<String>,
    pub index: usize,
}

pub(super) struct State {
    pub app: adw::Application,
    pub w: Widgets,
    pub buffers: HashMap<String, Buffer>,
    pub nets: HashMap<NetId, NetState>,
    pub next_net: NetId,
    /// Key of the buffer shown in the view.
    pub current: String,
    pub config: Config,
    pub cmd_tx: async_channel::Sender<NetCommand>,
    pub history: Vec<String>,
    pub history_pos: Option<usize>,
    pub completion: Option<Completion>,
    pub logger: ChatLogger,
    pub last_input: Instant,
    /// Context of the open right-click menu.
    pub menu_ctx: Option<super::menus::MenuCtx>,
    /// Smart filter, netsplits, away nicks, highlight regexes.
    pub act: super::activity::Activity,
    /// The open channel list (/list) and the chat search bar.
    pub chanlist: Option<super::chanlist::Handle>,
    pub search: Option<super::search::Search>,
    /// The open Channel Settings window, if any.
    pub chan_dialog: Option<super::chan_settings::Handle>,
    pub tray: Option<TrayHandle>,
    /// Bouncer mode: attached to a zchat-core instead of running IRC here.
    pub remote: bool,
    /// While replaying core backlog: the replayed event's unix time.
    pub replay_ts: Option<i64>,
    /// While handling a live event from the core: the time it carries.
    pub live_ts: Option<i64>,
    /// Bouncer mode: own messages sent to the core, waiting for its echo
    /// (network, lowercase target, text, when).
    pub pending_own: std::collections::VecDeque<(NetId, String, String, Instant)>,
    /// Buffers that `/whois` and `/names` replies go to.
    pub replies: replies::Replies,
    /// Bouncer mode: queries the user closed (by buffer key), so a re-attach
    /// doesn't bring them back with old history. A newer message still
    /// reopens them. The core remembers them too (from revision 4); here
    /// they matter until it has been told.
    pub closed_queries: std::collections::HashMap<String, ClosedQuery>,
    /// The attached core's protocol revision; `None` while detached.
    pub core_revision: Option<u32>,
    /// Core time of the newest event it sent us.
    pub core_ts: i64,
    /// During one backlog replay: whether a script handles `:backlog`
    /// (asked once per replay), and how many lines it was given.
    pub replay_scripts: Option<bool>,
    pub replay_lines: usize,
    /// Script popups by buffer key (see `popup`).
    pub popups: HashMap<String, popup::PopupData>,
    /// Core state to apply once the backlog replay is done.
    pub pending_welcome: Option<crate::core::proto::Welcome>,
    /// Bouncer mode: the local identity/networks (the core's replace them
    /// in memory; these are what gets saved to the local config).
    pub local_profile: Option<(Identity, Vec<Network>)>,
    /// Pane widths changed by dragging; saved by a timer.
    pub layout_dirty: bool,
    /// A coalesced buffer-list/status redraw is queued.
    pub layout_pending: bool,
    pub last_tray: Option<TrayState>,
    /// Mode queries zchat sent itself ("net/target"); their replies are silent.
    pub quiet_modes: std::collections::HashSet<String>,
    pub next_order: u64,
    /// DCC transfers and chats.
    pub dcc: crate::ui::dcc::DccState,
}

pub(super) type Shared = Rc<RefCell<State>>;

pub(super) type Engine = Rc<RefCell<Option<ScriptEngine>>>;

/// Buffer key: "<net>:<name folded per the network's CASEMAPPING>".
pub(super) fn bkey(net: NetId, name: &str) -> String {
    format!("{net}:{}", fold(net, name))
}

thread_local! {
    /// The last ISUPPORT seen per network. Unlike `NetState::info` it is
    /// kept across disconnects, so buffer and member keys (folded per its
    /// CASEMAPPING) stay stable while offline.
    static NET_ISUPPORT: RefCell<HashMap<NetId, Rc<crate::irc::Isupport>>> =
        RefCell::new(HashMap::new());
    static DEFAULT_ISUPPORT: Rc<crate::irc::Isupport> = Rc::default();
}

/// The server's ISUPPORT for `net` as last announced (RFC defaults if
/// it hasn't been, and for net 0).
pub(in crate::ui) fn net_isupport(net: NetId) -> Rc<crate::irc::Isupport> {
    NET_ISUPPORT
        .with(|m| m.borrow().get(&net).cloned())
        .unwrap_or_else(|| DEFAULT_ISUPPORT.with(Rc::clone))
}

/// Remember `net`'s ISUPPORT. True if the casemapping changed, i.e. the
/// network's buffers and members need re-keying (see `rekey_net`).
pub(in crate::ui) fn set_net_isupport(net: NetId, isup: &crate::irc::Isupport) -> bool {
    let before = net_isupport(net).casemapping.clone();
    NET_ISUPPORT.with(|m| {
        m.borrow_mut().insert(net, Rc::new(isup.clone()));
    });
    before != isup.casemapping
}

/// Fold a nick or channel name per `net`'s CASEMAPPING (map keys).
pub(in crate::ui) fn fold(net: NetId, name: &str) -> String {
    net_isupport(net).casefold(name)
}

/// Same nick/channel on `net` (per its CASEMAPPING)?
pub(in crate::ui) fn same_name(net: NetId, a: &str, b: &str) -> bool {
    let i = net_isupport(net);
    i.casefold(a) == i.casefold(b)
}

/// Is `name` a channel on `net` (per its CHANTYPES)?
pub(in crate::ui) fn is_chan(net: NetId, name: &str) -> bool {
    net_isupport(net).is_channel(name)
}

/// Where a PRIVMSG/NOTICE target is shown: a STATUSMSG target (`@#chan`,
/// sent to the channel's ops only) goes to its channel, marked "[@] ";
/// anything else is returned as is, with no mark.
pub(in crate::ui) fn split_target(net: NetId, target: &str) -> (String, String) {
    let (syms, chan) = net_isupport(net).split_statusmsg(target);
    if syms.is_empty() {
        (target.to_string(), String::new())
    } else {
        (chan.to_string(), format!("[{syms}] "))
    }
}

/// `net`'s membership prefix symbols, highest first ("~&@%+").
pub(in crate::ui) fn prefix_syms(net: NetId) -> String {
    net_isupport(net).prefix_symbols()
}

/// Sort rank of a member entry ("@alice") per `net`'s PREFIX: 0 = highest.
pub(in crate::ui) fn rank(net: NetId, entry: &str) -> u8 {
    crate::irc::members::rank(&prefix_syms(net), entry)
}

/// The nick of a member entry without its prefix ("@alice" → "alice").
pub(in crate::ui) fn strip_prefix(net: NetId, entry: &str) -> &str {
    crate::irc::members::strip_prefix(&prefix_syms(net), entry)
}

/// Is a member entry ("@alice") an operator or half-op per `net`'s PREFIX?
pub(in crate::ui) fn is_op_entry(net: NetId, entry: &str) -> bool {
    crate::irc::members::group(&net_isupport(net), entry) <= 1
}

/// The prefix of a member entry ("@alice" → "@").
pub(in crate::ui) fn member_prefix(net: NetId, entry: &str) -> &str {
    crate::irc::members::prefix(&prefix_syms(net), entry)
}

impl State {
    pub fn cur(&self) -> Option<&Buffer> {
        self.buffers.get(&self.current)
    }
    pub fn current_ctx(&self) -> Ctx {
        match self.cur() {
            Some(b) => Ctx {
                net: b.net,
                buffer: b.name.clone(),
            },
            None => Ctx {
                net: GLOBAL,
                buffer: STATUS.into(),
            },
        }
    }
    pub fn nick(&self, net: NetId) -> String {
        self.nets
            .get(&net)
            .map(|n| n.nick.clone())
            .unwrap_or_else(|| self.config.identity.nick.clone())
    }
    pub fn connected(&self, net: NetId) -> bool {
        self.nets.get(&net).is_some_and(|n| n.connected)
    }
    pub fn net_name(&self, net: NetId) -> String {
        self.nets
            .get(&net)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "zchat".into())
    }
    pub fn buffer(&self, net: NetId, name: &str) -> Option<&Buffer> {
        self.buffers.get(&bkey(net, name))
    }
    pub fn buffer_mut(&mut self, net: NetId, name: &str) -> Option<&mut Buffer> {
        self.buffers.get_mut(&bkey(net, name))
    }
    /// Effective behaviour for a network (its overrides over the global settings).
    pub fn behavior(&self, net: NetId) -> Behavior {
        match self.nets.get(&net) {
            Some(n) => self.config.behavior_for(&n.name),
            None => self.config.behavior.clone(),
        }
    }
}

/// Show a short in-window notification.
/// The text is plain (it often contains channel names, masks, nicks).
pub(super) fn toast(state: &Shared, text: &str) {
    let t = adw::Toast::new(&super::esc(text));
    t.set_timeout(3);
    state.borrow().w.toasts.add_toast(t);
}

pub(super) fn set_script_context(state: &Shared, eng: &ScriptEngine, net: NetId, buffer: &str) {
    let (network, nick) = {
        let st = state.borrow();
        (st.net_name(net), st.nick(net))
    };
    eng.set_context(net, &network, buffer, &nick);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watermark_skips_only_what_is_shown() {
        let mut w = Watermark::default();
        // Shown: 3 lines at t=10, then 2 at t=11 (the last one a live one).
        for ts in [10, 10, 10, 11, 11] {
            w.note(ts);
        }
        w.start_reconcile();
        // Replay of the same history plus two new lines (one in the same
        // second as the last shown line, one later), nothing older kept.
        let replay = [9, 10, 10, 10, 11, 11, 11, 12];
        let shown: Vec<bool> = replay.iter().map(|t| !w.replay_seen(*t)).collect();
        assert_eq!(
            shown,
            [false, false, false, false, false, false, true, true]
        );
        // The new lines moved the mark; a buffer that wasn't kept skips nothing.
        let mut fresh = Watermark::default();
        assert!(!fresh.replay_seen(1));
    }

    #[test]
    fn buffer_keys_are_per_network() {
        assert_ne!(bkey(1, "#rust"), bkey(2, "#rust"));
        assert_eq!(bkey(1, "#Rust"), bkey(1, "#rust"));
    }

    #[test]
    fn buffer_keys_follow_casemapping() {
        // rfc1459 until the server says otherwise.
        let net = 901;
        assert_eq!(bkey(net, "[Nick]"), bkey(net, "{nick}"));
        assert!(same_name(net, "a~b", "A^B"));
        let mut i = crate::irc::Isupport::default();
        i.apply(["CASEMAPPING=ascii", "CHANTYPES=#+", "PREFIX=(Yov)!@+"]);
        assert!(set_net_isupport(net, &i));
        assert!(!set_net_isupport(net, &i));
        assert_ne!(bkey(net, "[Nick]"), bkey(net, "{nick}"));
        assert_eq!(bkey(net, "[Nick]"), bkey(net, "[NICK]"));
        assert!(is_chan(net, "+chan") && !is_chan(net, "&chan"));
        assert!(!is_chan(902, "+chan") && is_chan(902, "&chan"));
        assert_eq!(rank(net, "!x"), 0);
        assert_eq!(strip_prefix(net, "!@x"), "x");
        assert_eq!(member_prefix(net, "~x"), "");
    }

    #[test]
    fn statusmsg_targets_go_to_the_channel() {
        let net = 903;
        let mut i = crate::irc::Isupport::default();
        i.apply(["STATUSMSG=@+", "CHANTYPES=#"]);
        set_net_isupport(net, &i);
        assert_eq!(split_target(net, "@#chan"), ("#chan".into(), "[@] ".into()));
        assert_eq!(split_target(net, "+#chan"), ("#chan".into(), "[+] ".into()));
        assert_eq!(split_target(net, "#chan"), ("#chan".into(), String::new()));
        assert_eq!(split_target(net, "bob"), ("bob".into(), String::new()));
        assert!(!is_chan(net, "+chan"));
        // Before ISUPPORT: nothing is a STATUSMSG target.
        assert_eq!(split_target(904, "@#chan").1, "");
    }
}
