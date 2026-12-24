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
mod settings;
mod tags;

pub(in crate::ui) use actions::*;
pub(in crate::ui) use buffers::*;
pub use build::build;
pub(in crate::ui) use build::*;
pub(in crate::ui) use net::*;
pub(in crate::ui) use notify::*;
pub(in crate::ui) use print::*;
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
    /// Lines sent from this buffer (Up/Down), and unsent input.
    pub history: Vec<String>,
    pub draft: String,
    /// Prune unused text tags (links, nicks, colors) above this many.
    pub tag_limit: i32,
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
}

pub(super) struct Completion {
    pub prefix_start: usize,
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
}

pub(super) type Shared = Rc<RefCell<State>>;

pub(super) type Engine = Rc<RefCell<Option<ScriptEngine>>>;

/// Buffer key: "<net>:<lowercased name>".
pub(super) fn bkey(net: NetId, name: &str) -> String {
    format!("{net}:{}", name.to_lowercase())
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

pub(super) use crate::irc::members::{rank, strip_prefix};

pub(super) fn set_script_context(state: &Shared, eng: &ScriptEngine, net: NetId, buffer: &str) {
    let (network, nick) = {
        let st = state.borrow();
        (st.net_name(net), st.nick(net))
    };
    eng.set_context(net, &network, buffer, &nick);
}

/// Temporary view debugging (ZCHAT_DBG_VIEW=1): timestamped stderr line.
pub(in crate::ui) fn dbg_view(msg: &str) {
    if std::env::var_os("ZCHAT_DBG_VIEW").is_some() {
        let t = gtk::glib::DateTime::now_local()
            .ok()
            .and_then(|d| d.format("%H:%M:%S.%f").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        eprintln!("DBGVIEW {t} {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_keys_are_per_network() {
        assert_ne!(bkey(1, "#rust"), bkey(2, "#rust"));
        assert_eq!(bkey(1, "#Rust"), bkey(1, "#rust"));
    }
}
