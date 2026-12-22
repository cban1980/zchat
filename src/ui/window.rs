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

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::commands::Ctx;
use super::format;
use super::theme::{self, nick_color_index, valid_color};
use crate::config::{Behavior, Colors, Config, Identity, Network, TlsVerify};
use crate::event::{AppEvent, ClientCommand, ConnectParams, NetCommand, NetEvent, NetId};
use crate::irc::is_channel;
use crate::irc::tls::{normalize_fp, pretty_fp};
use crate::logging::ChatLogger;
use crate::scripting::ScriptEngine;
use crate::tray::{TrayAction, TrayHandle, TrayState};
use zchat::interface::NotifyLevel;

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
    /// The "new messages" line (start/end marks), if shown.
    pub marker: Option<(gtk::TextMark, gtk::TextMark)>,
    /// Left unseen: the next line printed gets a read marker before it.
    pub marker_pending: bool,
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
    pub info: zchat::irc::NetInfo,
}

pub(super) struct Widgets {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub title: adw::WindowTitle,
    pub buffer_list: gtk::ListBox,
    pub view: gtk::TextView,
    pub scroller: gtk::ScrolledWindow,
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
    /// Read markers, smart filter, netsplits, away nicks, highlight regexes.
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
    /// Core state to apply once the backlog replay is done.
    pub pending_welcome: Option<zchat::core::proto::Welcome>,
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
    let t = adw::Toast::new(&glib::markup_escape_text(text));
    t.set_timeout(3);
    state.borrow().w.toasts.add_toast(t);
}

/// Build the window, wire it to the event channels, boot scripting.
pub fn build(
    app: &adw::Application,
    config: Config,
    cmd_tx: async_channel::Sender<NetCommand>,
    ui_rx: async_channel::Receiver<NetEvent>,
) {
    let widgets = build_widgets(app);
    let mut log_cfg = config.logging.clone();
    log_cfg.enabled = true; // gated per network in print()
    let state: Shared = Rc::new(RefCell::new(State {
        app: app.clone(),
        w: widgets,
        buffers: HashMap::new(),
        nets: HashMap::new(),
        next_net: 1,
        current: bkey(GLOBAL, STATUS),
        logger: ChatLogger::new(&log_cfg),
        config: config.clone(),
        cmd_tx,
        history: Vec::new(),
        history_pos: None,
        completion: None,
        last_input: Instant::now(),
        menu_ctx: None,
        act: Default::default(),
        chanlist: None,
        search: None,
        chan_dialog: None,
        tray: None,
        remote: config.core.enabled,
        replay_ts: None,
        pending_welcome: None,
        local_profile: config
            .core
            .enabled
            .then(|| (config.identity.clone(), config.networks.clone())),
        layout_dirty: false,
        layout_pending: false,
        last_tray: None,
        quiet_modes: Default::default(),
        next_order: 1,
    }));

    super::layout::build_panes(&state);
    super::layout::wire_controls(&state);
    super::view_css::apply(&config);
    super::activity::compile_highlights(&state);
    wire_window_state(&state);
    {
        // Theme changes outside Preferences (live reload, /theme, scripts)
        // re-render text tags, lists and the status bar.
        let weak = Rc::downgrade(&state);
        theme::set_refresh_hook(move || {
            if let Some(s) = weak.upgrade() {
                refresh_theme(&s);
            }
        });
    }
    ensure_buffer(&state, GLOBAL, STATUS, BufKind::Status);
    switch_to(&state, GLOBAL, STATUS);
    apply_view_settings(&state);
    rebuild_networks_menu(&state);
    update_nick_button(&state);

    // ---- Scripting -------------------------------------------------------
    let engine: Engine = Rc::new(RefCell::new(None));
    if config.scripting.enabled {
        super::script_host::install(&state);
        match ScriptEngine::new(&config.scripting) {
            Ok(mut eng) => {
                let dir = config.scripts_dir();
                let _ = std::fs::create_dir_all(&dir);
                let n = if config.scripting.autoload {
                    eng.load_dir(&dir, &config.scripting.disabled)
                } else {
                    eng.rescan(&dir, &config.scripting.disabled);
                    0
                };
                sys(
                    &state,
                    GLOBAL,
                    STATUS,
                    &format!(
                        "Ruby scripting ready ({}): {} — {n} script(s) loaded from {} (/scripts to manage)",
                        eng.backend_kind(),
                        eng.ruby_version(),
                        dir.display()
                    ),
                );
                *engine.borrow_mut() = Some(eng);
            }
            Err(e) => sys_err(
                &state,
                GLOBAL,
                STATUS,
                &format!("Ruby scripting disabled: {e}"),
            ),
        }
    } else {
        sys(
            &state,
            GLOBAL,
            STATUS,
            "Ruby scripting is disabled in Preferences.",
        );
    }

    sys(
        &state,
        GLOBAL,
        STATUS,
        "Welcome to zchat. Pick a network from Connect ▾ (several can be open at once), or /server <host> [port] [-tls]. /help lists commands, Ctrl+, opens Preferences, right-click nicks/buffers/links for menus.",
    );
    super::core_setup::first_run_hint(&state);

    super::commands::wire(&state, &engine);
    super::menus::wire(&state, &engine);
    super::search::wire(&state);
    super::input::wire_window_keys(&state);
    super::input::wire_paste_guard(&state, &engine);
    wire_window_actions(&state, &engine);
    wire_link_clicks(&state);
    start_auto_away_timer(&state);
    start_tray(&state, &engine);

    // Recompute the nick column once the view has its real font.
    {
        let st = state.clone();
        let view = state.borrow().w.view.clone();
        view.connect_realize(move |_| apply_columns(&st));
    }

    // ---- Event pump: IRC core / scripts -> UI ---------------------------
    {
        let state = state.clone();
        let engine = engine.clone();
        glib::spawn_future_local(async move {
            while let Ok((net, ev)) = ui_rx.recv().await {
                handle_event(&state, &engine, net, ev);
            }
        });
    }

    if config.core.enabled {
        // The core owns the IRC connections; it tells us what's going on.
        sys(
            &state,
            GLOBAL,
            STATUS,
            &format!(
                "Bouncer mode: attaching to zchat-core on {} (Main menu → Bouncer… to change).",
                config.core.host
            ),
        );
    }
    // Autoconnect: networks flagged individually, plus the default network.
    let mut auto: Vec<String> = config
        .networks
        .iter()
        .filter(|n| n.autoconnect)
        .map(|n| n.name.clone())
        .collect();
    if config.behavior.autoconnect {
        if let Some(n) = config.default_network() {
            if !auto.iter().any(|a| a.eq_ignore_ascii_case(&n.name)) {
                auto.insert(0, n.name.clone());
            }
        }
    }
    if config.core.enabled {
        auto.clear();
    }
    for name in auto {
        connect_network(&state, &name, false);
    }

    let (win, hidden) = {
        let st = state.borrow();
        (
            st.w.window.clone(),
            st.config.interface.start_hidden && st.tray.is_some(),
        )
    };
    // Hidden: the tray (or a notification) brings it up later.
    if !hidden {
        win.present();
    }
    state.borrow().w.entry.grab_focus();
}

/// Track the window: size (restored at startup), focus (read markers) and
/// visibility (tray menu).
fn wire_window_state(state: &Shared) {
    let (window, i) = {
        let st = state.borrow();
        (st.w.window.clone(), st.config.interface.clone())
    };
    if i.remember_window_size {
        window.set_default_size(i.window_width.max(360), i.window_height.max(300));
        if i.window_maximized {
            window.maximize();
        }
    }
    let weak = Rc::downgrade(state);
    window.connect_visible_notify(move |_| {
        if let Some(s) = weak.upgrade() {
            update_tray(&s);
        }
    });
    let weak = Rc::downgrade(state);
    window.connect_is_active_notify(move |w| {
        if let Some(s) = weak.upgrade() {
            super::activity::window_focus_changed(&s, w.is_active());
        }
    });
    let save_size = {
        let weak = Rc::downgrade(state);
        move |w: &adw::ApplicationWindow| {
            let Some(s) = weak.upgrade() else { return };
            let Ok(mut st) = s.try_borrow_mut() else {
                return;
            };
            if !st.config.interface.remember_window_size {
                return;
            }
            let i = &mut st.config.interface;
            let (dw, dh) = w.default_size();
            let max = w.is_maximized();
            let changed = i.window_maximized != max
                || (!max && dw > 0 && dh > 0 && (i.window_width, i.window_height) != (dw, dh));
            if changed {
                i.window_maximized = max;
                if !max && dw > 0 && dh > 0 {
                    i.window_width = dw;
                    i.window_height = dh;
                }
                st.layout_dirty = true;
            }
        }
    };
    {
        let f = save_size.clone();
        window.connect_default_width_notify(move |w| f(w));
    }
    {
        let f = save_size.clone();
        window.connect_default_height_notify(move |w| f(w));
    }
    window.connect_maximized_notify(move |w| save_size(w));
}

// =========================================================================
// Widget construction
// =========================================================================

fn build_widgets(app: &adw::Application) -> Widgets {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("zchat")
        .default_width(1200)
        .default_height(760)
        .width_request(360)
        .height_request(300)
        .build();

    // ---- Sidebar (buffers) ----
    let networks_menu = gio::Menu::new();
    let connect_btn = adw::SplitButton::builder()
        .label("Connect")
        .tooltip_text("Connect to the default network (▾ to pick another; several can be open)")
        .action_name("win.connect-default")
        .menu_model(&networks_menu)
        .build();

    let buffer_list = gtk::ListBox::new();
    buffer_list.set_selection_mode(gtk::SelectionMode::Single);
    buffer_list.add_css_class("navigation-sidebar");
    buffer_list.add_css_class("buffer-list");
    let buffer_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&buffer_list)
        .vexpand(true)
        .build();
    let buf_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
    buf_pane.add_css_class("buflist-pane");
    buf_pane.append(&buffer_scroller);

    // ---- Content header ----
    let title = adw::WindowTitle::new("zchat", "");
    let content_header = adw::HeaderBar::new();
    content_header.set_title_widget(Some(&title));

    let buflist_button = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Buffer list (drag its edge to resize)")
        .active(true)
        .build();
    content_header.pack_start(&buflist_button);
    content_header.pack_start(&connect_btn);

    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    s1.append(Some("Preferences"), Some("win.preferences"));
    s1.append(Some("Network List…"), Some("win.network-list"));
    s1.append(Some("Bouncer…"), Some("win.core-setup"));
    s1.append(Some("Disconnect Current Network"), Some("win.disconnect"));
    menu.append_section(None, &s1);
    let sv = gio::Menu::new();
    sv.append(Some("Find in Buffer…"), Some("win.find"));
    sv.append(Some("Links in Buffer…"), Some("win.urls"));
    sv.append(Some("Channel List…"), Some("win.channel-list"));
    sv.append(Some("Next Activity"), Some("win.jump-activity"));
    sv.append(Some("Mark All as Read"), Some("win.mark-all-read"));
    menu.append_section(None, &sv);
    let s2 = gio::Menu::new();
    s2.append(Some("Scripts…"), Some("win.scripts"));
    s2.append(Some("Reload Scripts"), Some("win.reload-scripts"));
    s2.append(Some("Open Scripts Folder"), Some("win.open-scripts"));
    s2.append(Some("Open Logs Folder"), Some("win.open-logs"));
    menu.append_section(None, &s2);
    let s3 = gio::Menu::new();
    s3.append(Some("Commands & Shortcuts"), Some("win.show-help"));
    s3.append(Some("About zchat"), Some("win.about"));
    menu.append_section(None, &s3);
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(true)
        .tooltip_text("Main menu")
        .build();
    content_header.pack_end(&menu_btn);

    let members_button = gtk::ToggleButton::builder()
        .icon_name("system-users-symbolic")
        .tooltip_text("Nick list (drag its edge to resize)")
        .active(true)
        .build();
    content_header.pack_end(&members_button);

    // ---- Chat view ----
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .vexpand(true)
        .hexpand(true)
        .left_margin(18)
        .right_margin(18)
        .top_margin(12)
        .bottom_margin(12)
        .build();
    view.add_css_class("chat-view");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&view)
        .vexpand(true)
        .build();

    // ---- Input bar (floating, rounded) ----
    let nick_button = gtk::Button::builder()
        .tooltip_text("Change nickname")
        .build();
    nick_button.add_css_class("flat");
    nick_button.add_css_class("nick-button");
    let entry = gtk::Entry::builder()
        .hexpand(true)
        .placeholder_text("Message… (/help for commands)")
        .build();
    entry.add_css_class("message-entry");
    let emoji_button = gtk::MenuButton::builder()
        .icon_name("face-smile-symbolic")
        .tooltip_text("Insert emoji")
        .valign(gtk::Align::Center)
        .build();
    emoji_button.add_css_class("flat");
    emoji_button.add_css_class("circular");
    let chooser = gtk::EmojiChooser::new();
    emoji_button.set_popover(Some(&chooser));
    {
        let entry = entry.clone();
        chooser.connect_emoji_picked(move |_, emoji| {
            let mut pos = entry.position();
            entry.insert_text(emoji, &mut pos);
            entry.set_position(pos);
            entry.grab_focus();
        });
    }
    let send_btn = gtk::Button::builder()
        .icon_name("mail-send-symbolic")
        .tooltip_text("Send (Enter)")
        .valign(gtk::Align::Center)
        .build();
    send_btn.add_css_class("circular");
    send_btn.add_css_class("suggested-action");
    {
        let entry = entry.clone();
        send_btn.connect_clicked(move |_| entry.emit_activate());
    }
    let input_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    input_bar.add_css_class("input-bar");
    input_bar.append(&nick_button);
    input_bar.append(&entry);
    input_bar.append(&emoji_button);
    input_bar.append(&send_btn);

    let chat_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    chat_box.add_css_class("chat-pane");
    let status_bar = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    status_bar.add_css_class("status-bar");
    chat_box.append(&scroller);
    chat_box.append(&status_bar);
    chat_box.append(&input_bar);

    // ---- Members pane ----
    let members_title = gtk::Label::builder().label("Members").xalign(0.0).build();
    members_title.add_css_class("heading");
    members_title.add_css_class("members-title");
    let user_list = gtk::ListBox::new();
    user_list.set_selection_mode(gtk::SelectionMode::None);
    user_list.add_css_class("navigation-sidebar");
    user_list.add_css_class("user-list");
    let user_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&user_list)
        .vexpand(true)
        .build();
    let nick_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
    nick_pane.add_css_class("members-pane");
    nick_pane.append(&members_title);
    nick_pane.append(&user_scroller);

    // Panes are arranged into resizable gtk::Paned by layout::build_panes.
    let layout_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&layout_box));

    let content_tv = adw::ToolbarView::new();
    content_tv.add_top_bar(&content_header);
    content_tv.set_content(Some(&toasts));
    window.set_content(Some(&content_tv));

    Widgets {
        window,
        toasts,
        title,
        buffer_list,
        view,
        scroller,
        nick_button,
        entry,
        emoji_button,
        user_list,
        members_button,
        buflist_button,
        members_title,
        networks_menu,
        layout_box,
        buf_pane,
        nick_pane,
        chat_box,
        status_bar,
    }
}

pub(super) fn rebuild_networks_menu(state: &Shared) {
    let st = state.borrow();
    let menu = &st.w.networks_menu;
    menu.remove_all();
    let nets = gio::Menu::new();
    for net in &st.config.networks {
        let open = st
            .nets
            .values()
            .any(|n| n.connected && n.name.eq_ignore_ascii_case(&net.name));
        let first = net
            .servers
            .first()
            .map(|s| s.label())
            .unwrap_or_else(|| "no servers".into());
        let more = if net.servers.len() > 1 {
            format!(" +{}", net.servers.len() - 1)
        } else {
            String::new()
        };
        let label = format!(
            "{}{}  —  {first}{more}",
            if open { "● " } else { "" },
            net.name
        );
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("win.connect-network"), Some(&net.name.to_variant()));
        nets.append_item(&item);
    }
    menu.append_section(Some("Networks"), &nets);
    let edit = gio::Menu::new();
    edit.append(Some("Network List…"), Some("win.network-list"));
    menu.append_section(None, &edit);
}

fn update_nick_button(state: &Shared) {
    let st = state.borrow();
    let net = st.cur().map(|b| b.net).unwrap_or(GLOBAL);
    st.w.nick_button.set_label(&st.nick(net));
}

// =========================================================================
// Text tags (colors are re-applied live when Preferences change)
// =========================================================================

const STATIC_TAGS: &[&str] = &[
    "ts",
    "sys",
    "err",
    "event",
    "notice",
    "action",
    "script",
    "self",
    "highlight",
];

fn make_tags(buf: &gtk::TextBuffer, colors: &Colors) {
    let table = buf.tag_table();
    for name in STATIC_TAGS {
        table.add(&gtk::TextTag::builder().name(*name).build());
    }
    table.add(&gtk::TextTag::builder().name("b").weight(700).build());
    table.add(
        &gtk::TextTag::builder()
            .name("i")
            .style(gtk::pango::Style::Italic)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("u")
            .underline(gtk::pango::Underline::Single)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("s")
            .strikethrough(true)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("m")
            .family("monospace")
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("rev")
            .background("#d0d0d0")
            .foreground("#101010")
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("daysep")
            .justification(gtk::Justification::Center)
            .indent(0)
            .scale(0.85)
            .weight(600)
            .pixels_above_lines(10)
            .pixels_below_lines(10)
            .build(),
    );
    table.add(
        &gtk::TextTag::builder()
            .name("readmarker")
            .justification(gtk::Justification::Center)
            .indent(0)
            .scale(0.8)
            .weight(700)
            .build(),
    );
    apply_tag_colors(buf, colors);
}

fn set_fg(tag: &gtk::TextTag, color: &str) {
    if valid_color(color) {
        tag.set_foreground(Some(color.trim()));
    } else {
        tag.set_property("foreground-set", false);
    }
}

fn set_bg(tag: &gtk::TextTag, color: &str) {
    if valid_color(color) {
        tag.set_background(Some(color.trim()));
    } else {
        tag.set_property("background-set", false);
    }
}

pub(super) fn apply_tag_colors(buf: &gtk::TextBuffer, c: &Colors) {
    let table = buf.tag_table();
    let get = |n: &str| table.lookup(n);
    if let Some(t) = get("ts") {
        set_fg(&t, &c.timestamp);
        t.set_scale(0.9);
    }
    if let Some(t) = get("sys") {
        set_fg(&t, &c.system);
    }
    if let Some(t) = get("err") {
        set_fg(&t, &c.error);
        t.set_weight(600);
    }
    if let Some(t) = get("event") {
        set_fg(&t, &c.event);
    }
    if let Some(t) = get("notice") {
        set_fg(&t, &c.notice);
    }
    if let Some(t) = get("action") {
        set_fg(&t, &c.action);
        t.set_style(gtk::pango::Style::Italic);
    }
    if let Some(t) = get("script") {
        set_fg(&t, &c.script);
    }
    if let Some(t) = get("self") {
        set_fg(&t, &c.own_message);
    }
    if let Some(t) = get("daysep") {
        set_fg(&t, &c.timestamp);
    }
    if let Some(t) = get("readmarker") {
        set_fg(&t, &c.error);
    }
    if let Some(t) = get("highlight") {
        set_bg(&t, &c.highlight_background);
        set_fg(&t, &c.highlight_foreground);
    }
    if let Some(t) = get("rev") {
        // Reverse video: swap the chat colors (fixed grey if the theme
        // leaves them to libadwaita).
        let (fg, bg) = (&c.foreground, &c.background);
        set_bg(&t, if valid_color(fg) { fg } else { "#d0d0d0" });
        set_fg(&t, if valid_color(bg) { bg } else { "#101010" });
    }
    let palette = c.nicks.clone();
    let link = c.link.clone();
    table.foreach(|tag| {
        let Some(name) = tag.name() else { return };
        if let Some(idx) = name
            .strip_prefix("nick")
            .and_then(|n| n.parse::<usize>().ok())
        {
            match palette.get(idx) {
                Some(col) => set_fg(tag, col),
                None => tag.set_property("foreground-set", false),
            }
        } else if name.starts_with("url:") {
            set_fg(tag, &link);
        }
    });
}

fn lazy_tag(buf: &gtk::TextBuffer, name: &str, init: impl FnOnce(&gtk::TextTag)) -> gtk::TextTag {
    let table = buf.tag_table();
    if let Some(t) = table.lookup(name) {
        return t;
    }
    let t = gtk::TextTag::builder().name(name).build();
    init(&t);
    table.add(&t);
    t
}

/// Nick column: tab stops + hanging indent so wrapped lines align with the
/// message text. Recomputed when fonts or column settings change.
pub(super) fn apply_columns(state: &Shared) {
    let st = state.borrow();
    let a = &st.config.appearance;
    let view = &st.w.view;
    if !a.align_nicks {
        view.set_tabs(&gtk::pango::TabArray::new(0, true));
        view.set_indent(0);
        return;
    }
    let measure = |s: &str| view.create_pango_layout(Some(s)).pixel_size().0;
    let char_w = (measure("0000000000") / 10).max(4);
    let ts_w = if a.show_timestamps {
        let sample = glib::DateTime::now_local()
            .ok()
            .and_then(|d| d.format(&a.timestamp_format).ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        measure(&sample) + char_w
    } else {
        0
    };
    let nick_w = char_w * a.nick_column_width.clamp(4, 40) as i32;
    let nick_end = ts_w + nick_w;
    let msg_start = nick_end + char_w * 2;
    let mut tabs = gtk::pango::TabArray::new(2, true);
    if st.config.interface.nick_align_right {
        tabs.set_tab(0, gtk::pango::TabAlign::Right, nick_end);
    } else {
        tabs.set_tab(0, gtk::pango::TabAlign::Left, ts_w);
    }
    tabs.set_tab(1, gtk::pango::TabAlign::Left, msg_start);
    view.set_tabs(&tabs);
    view.set_indent(-msg_start);
}

// =========================================================================
// Buffer management
// =========================================================================

/// Create the buffer if needed. Never holds a borrow across GTK calls that
/// may re-enter (row selection).
pub(super) fn ensure_buffer(state: &Shared, net: NetId, name: &str, kind: BufKind) {
    let k = bkey(net, name);
    if state.borrow().buffers.contains_key(&k) {
        return;
    }
    let text = gtk::TextBuffer::new(None);
    make_tags(&text, &theme::colors());
    let end_mark = text.create_mark(None, &text.end_iter(), false);

    let show_avatars = state.borrow().config.appearance.show_avatars;
    let shown = if kind == BufKind::Status {
        state.borrow().net_name(net)
    } else {
        name.to_string()
    };
    let label = gtk::Label::builder()
        .label(&shown)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    label.add_css_class("buf-name");
    let badge = gtk::Label::builder()
        .visible(false)
        .valign(gtk::Align::Center)
        .build();
    badge.add_css_class("badge");

    let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let mut dot = None;
    let mut icon: Option<gtk::Widget> = None;
    match kind {
        BufKind::Status if net == GLOBAL => {
            let i = gtk::Image::from_icon_name("user-home-symbolic");
            row_box.append(&i);
            icon = Some(i.upcast());
            label.add_css_class("network-name");
        }
        BufKind::Status => {
            let d = gtk::Box::builder().valign(gtk::Align::Center).build();
            d.add_css_class("status-dot");
            row_box.append(&d);
            label.add_css_class("network-name");
            dot = Some(d);
        }
        BufKind::Channel => {
            let hash = gtk::Label::new(Some("#"));
            hash.add_css_class("channel-glyph");
            label.set_label(name.trim_start_matches('#'));
            row_box.append(&hash);
            icon = Some(hash.upcast());
        }
        BufKind::Query => {
            let i: gtk::Widget = if show_avatars {
                adw::Avatar::new(20, Some(name), true).upcast()
            } else {
                gtk::Image::from_icon_name("avatar-default-symbolic").upcast()
            };
            row_box.append(&i);
            icon = Some(i);
        }
    }
    row_box.append(&label);
    row_box.append(&badge);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&row_box));
    row.set_widget_name(&k);
    // Selection follows keyboard focus in a ListBox; rows must never steal
    // focus (and thereby switch buffers) when focus moves around.
    row.set_focusable(false);
    row.add_css_class(match kind {
        BufKind::Status => "net-row",
        BufKind::Channel => "chan-row",
        BufKind::Query => "query-row",
    });

    let order = {
        let mut st = state.borrow_mut();
        st.next_order += 1;
        // Saved manual order (/buffer move) first, then opening order.
        let id = super::layout::order_id(&st.net_name(net), name);
        match st
            .config
            .appearance
            .layout
            .buffer_order
            .iter()
            .position(|k| *k == id)
        {
            Some(i) => i as u64 + 1,
            None => 1_000_000 + st.next_order,
        }
    };

    state.borrow_mut().buffers.insert(
        k,
        Buffer {
            net,
            name: name.to_string(),
            kind,
            text,
            end_mark,
            topic: String::new(),
            users: BTreeMap::new(),
            row,
            label,
            badge,
            dot,
            icon,
            low: 0,
            order,
            modes: String::new(),
            mode_line: String::new(),
            unread: 0,
            highlights: 0,
            last_day: String::new(),
            joined: kind == BufKind::Channel,
            marker: None,
            marker_pending: false,
            spoke: HashMap::new(),
            history: Vec::new(),
            draft: String::new(),
            tag_limit: 1000,
        },
    );
    super::layout::relayout_buflist(state);
}

pub(super) fn update_badge(b: &Buffer) {
    if b.highlights > 0 {
        b.badge.set_label(&b.highlights.to_string());
        b.badge.add_css_class("hl");
        b.badge.set_visible(true);
    } else if b.unread > 0 && b.kind != BufKind::Status {
        b.badge.set_label(&if b.unread > 99 {
            "99+".to_string()
        } else {
            b.unread.to_string()
        });
        b.badge.remove_css_class("hl");
        b.badge.set_visible(true);
    } else {
        b.badge.set_visible(false);
    }
    if b.unread > 0 || b.highlights > 0 {
        b.label.add_css_class("unread");
    } else {
        b.label.remove_css_class("unread");
    }
}

fn update_dot(state: &Shared, net: NetId) {
    let st = state.borrow();
    if let Some(dot) = st.buffer(net, STATUS).and_then(|b| b.dot.clone()) {
        if st.connected(net) {
            dot.add_css_class("online");
        } else {
            dot.remove_css_class("online");
        }
    }
}

pub(super) fn remove_buffer(state: &Shared, net: NetId, name: &str) {
    let k = bkey(net, name);
    if k == bkey(GLOBAL, STATUS) {
        return;
    }
    let removed = state.borrow_mut().buffers.remove(&k);
    if let Some(b) = removed {
        let list = state.borrow().w.buffer_list.clone();
        list.remove(&b.row);
        super::layout::render_rows(state);
        let was_current = state.borrow().current == k;
        if was_current {
            let fallback = if b.kind == BufKind::Status {
                GLOBAL
            } else {
                net
            };
            switch_to(state, fallback, STATUS);
        }
    }
    update_tray(state);
}

/// Close a whole network: disconnect and drop all of its buffers.
pub(super) fn close_network(state: &Shared, net: NetId) {
    if net == GLOBAL {
        return;
    }
    send_to(state, net, ClientCommand::Disconnect);
    let names: Vec<String> = state
        .borrow()
        .buffers
        .values()
        .filter(|b| b.net == net && b.kind != BufKind::Status)
        .map(|b| b.name.clone())
        .collect();
    for n in names {
        remove_buffer(state, net, &n);
    }
    remove_buffer(state, net, STATUS);
    state.borrow_mut().nets.remove(&net);
    rebuild_networks_menu(state);
    update_tray(state);
}

pub(super) fn switch_to(state: &Shared, net: NetId, name: &str) {
    switch_to_key(state, &bkey(net, name));
}

pub(super) fn switch_to_key(state: &Shared, k: &str) {
    let (row, list, draft, entry) = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if !st.buffers.contains_key(k) {
            return;
        }
        let show_topic = st.config.appearance.show_topic_bar;
        let keep_drafts = st.config.interface.keep_drafts;
        // Leaving a buffer: what arrives there from now on is unseen; keep
        // what was typed in it.
        let old = st.current.clone();
        let input = st.w.entry.text().to_string();
        if old != k {
            if let Some(ob) = st.buffers.get_mut(&old) {
                ob.marker_pending = true;
                if keep_drafts {
                    ob.draft = input;
                }
            }
        }
        let Some(b) = st.buffers.get_mut(k) else {
            return;
        };
        b.unread = 0;
        b.highlights = 0;
        b.low = 0;
        b.marker_pending = false;
        update_badge(b);
        let draft = (old != k && keep_drafts).then(|| std::mem::take(&mut b.draft));
        let text = b.text.clone();
        let mark = b.end_mark.clone();
        let topic = b.topic.clone();
        let kind = b.kind;
        let net = b.net;
        let row = b.row.clone();
        let name = b.name.clone();
        let display = if kind == BufKind::Status {
            st.net_name(net)
        } else {
            name
        };

        st.current = k.to_string();
        st.completion = None;
        st.history_pos = None;
        st.w.view.set_buffer(Some(&text));
        st.w.view.scroll_to_mark(&mark, 0.0, true, 0.0, 1.0);
        let subtitle = match kind {
            BufKind::Channel if show_topic && !topic.is_empty() => topic.clone(),
            BufKind::Channel => st.net_name(net),
            BufKind::Status if net == GLOBAL => "home".into(),
            BufKind::Status if st.connected(net) => format!("connected as {}", st.nick(net)),
            BufKind::Status => "not connected".into(),
            BufKind::Query => format!("private conversation · {}", st.net_name(net)),
        };
        st.w.title.set_title(&display);
        st.w.title.set_subtitle(&subtitle);
        st.w.title
            .set_tooltip_text(if topic.is_empty() { None } else { Some(&topic) });
        st.w.nick_button.set_label(&st.nick(net));
        (row, st.w.buffer_list.clone(), draft, st.w.entry.clone())
    };
    if let Some(d) = draft {
        entry.set_text(&d);
        entry.set_position(-1);
    }
    super::search::buffer_switched(state);
    refresh_users(state);
    if list.selected_row().as_ref() != Some(&row) {
        list.select_row(Some(&row));
    }
    super::layout::apply_visibility(state);
    super::layout::schedule(state);
    update_tray(state);
}

/// Rebuild the member list: grouped by rank, with avatars.
pub(super) fn refresh_users(state: &Shared) {
    let st = state.borrow();
    let list = &st.w.user_list;
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let Some(b) = st.cur() else { return };
    let mut users: Vec<&String> = b.users.values().collect();
    users.sort_by_key(|u| (rank(u), strip_prefix(u).to_lowercase()));
    st.w.members_title
        .set_label(&format!("Members · {}", users.len()));
    let a = &st.config.appearance;
    let colors = theme::colors();

    let groups: [(&str, std::ops::RangeInclusive<u8>); 3] =
        [("Operators", 0..=2), ("Voiced", 3..=4), ("Users", 5..=5)];
    for (title, ranks) in groups {
        let members: Vec<&&String> = users.iter().filter(|u| ranks.contains(&rank(u))).collect();
        if members.is_empty() {
            continue;
        }
        let header = gtk::Label::builder()
            .label(format!("{} — {}", title.to_uppercase(), members.len()))
            .xalign(0.0)
            .build();
        header.add_css_class("member-section");
        let hrow = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .child(&header)
            .build();
        list.append(&hrow);
        for u in members {
            let bare = strip_prefix(u);
            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            if a.show_avatars {
                row_box.append(&adw::Avatar::new(24, Some(bare), true));
            }
            let name = gtk::Label::builder()
                .label(bare)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            if a.colored_nicks && !colors.nicks.is_empty() {
                let col = &colors.nicks[nick_color_index(bare, colors.nicks.len())];
                if valid_color(col) {
                    name.set_markup(&format!(
                        "<span foreground=\"{}\">{}</span>",
                        glib::markup_escape_text(col.trim()),
                        glib::markup_escape_text(bare)
                    ));
                }
            }
            row_box.append(&name);

            let prefix: String = u.chars().take_while(|c| "~&@%+".contains(*c)).collect();
            if !prefix.is_empty() {
                let p = gtk::Label::new(Some(&prefix));
                p.add_css_class("member-mode");
                row_box.append(&p);
            }
            let row = gtk::ListBoxRow::builder().child(&row_box).build();
            row.set_widget_name(bare);
            let away = st.act.is_away(b.net, bare)
                || st.nets.get(&b.net).is_some_and(|n| n.info.is_away(bare));
            if away {
                row.add_css_class("away");
                row.set_tooltip_text(Some(&format!("{u} (away)")));
            } else {
                row.set_tooltip_text(Some(u));
            }
            list.append(&row);
        }
    }
}

pub(super) fn apply_view_settings(state: &Shared) {
    {
        let st = state.borrow();
        let a = &st.config.appearance;
        let i = &st.config.interface;
        let compact = i.compact;
        let below = if compact {
            a.line_spacing.max(0)
        } else {
            a.line_spacing.max(0) + 2
        };
        st.w.view.set_pixels_below_lines(below);
        st.w.view.set_pixels_inside_wrap(a.line_spacing.max(0) / 2);
        let colors = theme::colors();
        let (side, top) = if compact { (8, 4) } else { (18, 12) };
        st.w.view.set_left_margin(side);
        st.w.view.set_right_margin(side);
        st.w.view.set_top_margin(top);
        st.w.view.set_bottom_margin(top);
        if compact {
            st.w.window.add_css_class("compact");
        } else {
            st.w.window.remove_css_class("compact");
        }
        for b in st.buffers.values() {
            apply_tag_colors(&b.text, &colors);
            if let Some(t) = b.text.tag_table().lookup("emoji") {
                t.set_scale(f64::from(i.emoji_size_percent.clamp(50, 400)) / 100.0);
            }
        }
        super::activity::apply_filter_visibility(&st);
    }
    apply_columns(state);
    let key = state.borrow().current.clone();
    switch_to_key(state, &key);
}

/// Re-render everything that bakes theme colors in (text tags, nick
/// colors in the member list, buffer list, status bar).
pub(super) fn refresh_theme(state: &Shared) {
    if state.try_borrow_mut().is_err() {
        return;
    }
    apply_view_settings(state);
    super::layout::relayout_buflist(state);
    super::layout::update_status(state);
}

pub(super) fn rank(nick: &str) -> u8 {
    match nick.chars().next() {
        Some('~') => 0,
        Some('&') => 1,
        Some('@') => 2,
        Some('%') => 3,
        Some('+') => 4,
        _ => 5,
    }
}

pub(super) fn strip_prefix(nick: &str) -> &str {
    nick.trim_start_matches(['~', '&', '@', '%', '+'])
}

// =========================================================================
// Printing
// =========================================================================

pub(super) enum Part<'a> {
    /// Literal text with a static tag ("" = untagged). Not formatted.
    T(&'a str, &'a str),
    /// A nick: colored (if enabled), prefixed/truncated per settings.
    Nick(&'a str),
    /// Message body: mIRC formatting + clickable links, plus an extra tag.
    Body(&'a str, &'a str),
    /// End of the nick column (a tab when nicks are aligned, else a space).
    Tab,
}

/// Append a line to buffer `buffer` of `net` (created as query/channel if missing).
/// Lines are laid out as `time ⇥ nick-column ⇥ message`; parts before
/// [`Part::Tab`] go in the right-aligned nick column.
pub(super) fn print(state: &Shared, net: NetId, buffer: &str, parts: &[Part], highlight: bool) {
    print_ex(state, net, buffer, parts, highlight, None);
}

/// Insert a line break at `iter`. If the line it ends is hidden by the smart
/// filter, the break is hidden with it, so the line takes no space at all.
pub(super) fn newline(text: &gtk::TextBuffer, iter: &mut gtk::TextIter) {
    let offset = iter.offset();
    text.insert(iter, "\n");
    if offset == 0 {
        return;
    }
    let prev = text.iter_at_offset(offset - 1);
    let tags: Vec<gtk::TextTag> = prev
        .tags()
        .into_iter()
        .filter(|t| {
            t.name()
                .is_some_and(|n| n == "filtered" || n.starts_with("sf:"))
        })
        .collect();
    if !tags.is_empty() {
        let start = text.iter_at_offset(offset);
        for t in &tags {
            text.apply_tag(t, &start, iter);
        }
    }
}

/// [`print`], optionally hiding the line with the smart filter: `hide` is
/// `Some(nick)` for a join/part/quit/nick line of someone who hasn't spoken
/// recently (`Some("")`: hidden for good, e.g. a part). Hidden lines count
/// as no activity; a hidden join is revealed if the nick speaks.
pub(super) fn print_ex(
    state: &Shared,
    net: NetId,
    buffer: &str,
    parts: &[Part],
    highlight: bool,
    hide: Option<&str>,
) {
    let k = bkey(net, buffer);
    if !state.borrow().buffers.contains_key(&k) {
        let kind = if buffer == STATUS {
            BufKind::Status
        } else if is_channel(buffer) {
            BufKind::Channel
        } else {
            BufKind::Query
        };
        ensure_buffer(state, net, buffer, kind);
    }
    // Joins/parts/mode lines etc. are "low" activity in the hotlist.
    let low_only = matches!(parts.first(), Some(Part::T(_, "event" | "sys")));
    let mut plain = String::new();
    {
        let mut st = state.borrow_mut();
        let level = super::activity::level(&st, net, buffer);
        let window_active = st.w.window.is_active() && st.w.window.is_visible();
        let replay_ts = st.replay_ts;
        let is_current = st.current == k;
        let colors = theme::colors();
        let adj = st.w.scroller.vadjustment();
        let view = st.w.view.clone();
        let State {
            buffers, config, ..
        } = &mut *st;
        let a = &config.appearance;
        let iface = &config.interface;
        let Some(b) = buffers.get_mut(&k) else {
            return;
        };
        let at_bottom = adj.value() + adj.page_size() >= adj.upper() - 4.0;
        let aligned = a.align_nicks;
        let unseen = !(is_current && window_active) && replay_ts.is_none();

        let text = b.text.clone();
        let now = match replay_ts {
            Some(ts) => glib::DateTime::from_unix_local(ts).ok(),
            None => glib::DateTime::now_local().ok(),
        };

        // Day separator.
        if a.show_day_separators {
            let day = now
                .as_ref()
                .and_then(|d| d.format("%Y-%m-%d").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            if !b.last_day.is_empty() && b.last_day != day {
                let label = now
                    .as_ref()
                    .and_then(|d| d.format("%A, %e %B %Y").ok())
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let mut iter = text.end_iter();
                newline(&text, &mut iter);
                text.insert_with_tags_by_name(
                    &mut iter,
                    &format!("──────  {}  ──────", label.trim()),
                    &["daysep"],
                );
            }
            b.last_day = day;
        }

        // Read marker: before the first line you haven't seen.
        if iface.show_read_marker
            && b.marker_pending
            && unseen
            && hide.is_none()
            && b.kind != BufKind::Status
        {
            super::activity::place_marker(b);
            b.marker_pending = false;
        }

        let mut iter = text.end_iter();
        if text.char_count() > 0 {
            newline(&text, &mut iter);
        }
        let line_start = text.create_mark(None, &iter, true);

        if a.show_timestamps {
            let ts = now
                .as_ref()
                .and_then(|d| d.format(&a.timestamp_format).ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            if !ts.is_empty() {
                text.insert_with_tags_by_name(&mut iter, &ts, &["ts"]);
                plain.push_str(&ts);
                plain.push(' ');
            }
        }
        if aligned {
            text.insert(&mut iter, "\t");
        } else if a.show_timestamps {
            text.insert(&mut iter, " ");
        }
        // Lines without an explicit nick column get an empty one.
        if aligned && !parts.iter().any(|p| matches!(p, Part::Tab)) {
            text.insert(&mut iter, "\t");
        }

        for part in parts {
            match part {
                Part::Tab => {
                    text.insert(&mut iter, if aligned { "\t" } else { " " });
                    plain.push(' ');
                }
                Part::T(s, tag) => {
                    plain.push_str(s);
                    if tag.is_empty() {
                        text.insert(&mut iter, s);
                    } else {
                        text.insert_with_tags_by_name(&mut iter, s, &[tag]);
                    }
                }
                Part::Nick(n) => {
                    let mut shown = if a.show_nick_prefix_in_messages {
                        b.users
                            .get(&n.to_lowercase())
                            .cloned()
                            .unwrap_or_else(|| n.to_string())
                    } else {
                        n.to_string()
                    };
                    let max = if aligned {
                        a.nick_column_width.max(4) as usize
                    } else {
                        a.nick_max_width as usize
                    };
                    if max > 0 && shown.chars().count() > max {
                        shown = shown.chars().take(max - 1).collect::<String>() + "…";
                    }
                    if !aligned {
                        shown = format!("<{shown}>");
                    }
                    plain.push_str(&shown);
                    let nick_ref = lazy_tag(&text, &format!("who:{}", n.to_lowercase()), |_| {});
                    if a.colored_nicks && !colors.nicks.is_empty() {
                        let idx = nick_color_index(n, colors.nicks.len());
                        let col = colors.nicks[idx].clone();
                        let tag = lazy_tag(&text, &format!("nick{idx}"), |t| {
                            set_fg(t, &col);
                            t.set_weight(700);
                        });
                        text.insert_with_tags(&mut iter, &shown, &[&tag, &nick_ref]);
                    } else {
                        let bold = text.tag_table().lookup("b").expect("b tag");
                        text.insert_with_tags(&mut iter, &shown, &[&bold, &nick_ref]);
                    }
                }
                Part::Body(s, extra) => {
                    insert_formatted(&text, &mut iter, s, extra, a, iface.emoji_size_percent);
                    plain.push_str(&format::strip(s));
                }
            }
        }

        let start = text.iter_at_mark(&line_start);
        let end = text.end_iter();
        if highlight {
            text.apply_tag_by_name("highlight", &start, &end);
        }
        if let Some(nick) = hide {
            let filtered = lazy_tag(&text, "filtered", |t| t.set_invisible(true));
            text.apply_tag(&filtered, &start, &end);
            if !nick.is_empty() {
                let unmask = lazy_tag(&text, &format!("sf:{}", nick.to_lowercase()), |_| {});
                text.apply_tag(&unmask, &start, &end);
            }
        }
        text.delete_mark(&line_start);

        let max = a.max_scrollback_lines.max(100);
        if text.line_count() > max {
            let mut start = text.start_iter();
            if let Some(mut cut) = text.iter_at_line(text.line_count() - max) {
                text.delete(&mut start, &mut cut);
            }
            // Links, nicks and colors each have a tag; drop those whose
            // lines have scrolled away so the table doesn't grow forever.
            if text.tag_table().size() > b.tag_limit {
                let left = prune_tags(&text);
                b.tag_limit = (left * 2).max(1000);
            }
        }

        text.move_mark(&b.end_mark, &text.end_iter());
        if is_current && at_bottom {
            view.scroll_to_mark(&b.end_mark, 0.0, true, 0.0, 1.0);
        }
        if unseen && hide.is_none() && level != NotifyLevel::Mute {
            let counts_as_low = low_only || level == NotifyLevel::Highlights;
            if highlight {
                b.highlights += 1;
            }
            if b.kind != BufKind::Status && !is_current {
                if counts_as_low && !highlight {
                    b.low += 1;
                } else {
                    b.unread += 1;
                }
            }
            if !is_current || highlight {
                update_badge(b);
            }
        }
    }
    {
        let mut st = state.borrow_mut();
        let network = st.net_name(net);
        let name = st
            .buffers
            .get(&k)
            .map(|b| b.name.clone())
            .unwrap_or_default();
        if st.replay_ts.is_none() && (net == GLOBAL || st.config.logging_enabled_for(&network)) {
            st.logger.log(&network, &name, &plain);
        }
    }
    super::layout::schedule(state);
    update_tray(state);
}

/// Remove per-link/nick/color tags that no longer cover any text.
/// Returns the number of tags left.
fn prune_tags(text: &gtk::TextBuffer) -> i32 {
    let table = text.tag_table();
    let mut dead = Vec::new();
    table.foreach(|t| {
        let dynamic = t.name().is_some_and(|n| {
            ["url:", "who:", "fg:", "bg:", "sf:"]
                .iter()
                .any(|p| n.starts_with(p))
        });
        if dynamic {
            let mut it = text.start_iter();
            if !it.starts_tag(Some(t)) && !it.forward_to_tag_toggle(Some(t)) {
                dead.push(t.clone());
            }
        }
    });
    for t in &dead {
        table.remove(t);
    }
    table.size()
}

/// Pictographic characters that get the "emoji" (larger) tag.
fn is_emoji(c: char) -> bool {
    matches!(c as u32,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2300..=0x23FF | 0x1FC00..=0x1FFFF)
}

/// Joiners, variation selectors, keycaps and tag characters continue an emoji.
fn is_emoji_glue(c: char) -> bool {
    matches!(
        c as u32,
        0x200D | 0xFE0E | 0xFE0F | 0x20E3 | 0xE0020..=0xE007F
    )
}

/// Split `s` into (text, is_emoji) runs.
fn emoji_runs(s: &str) -> Vec<(&str, bool)> {
    let mut out: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    let mut cur: Option<bool> = None;
    for (i, c) in s.char_indices() {
        let e = if is_emoji_glue(c) {
            cur.unwrap_or(false)
        } else {
            is_emoji(c)
        };
        match cur {
            Some(prev) if prev != e => {
                out.push((&s[start..i], prev));
                start = i;
            }
            _ => {}
        }
        cur = Some(e);
    }
    if let Some(e) = cur {
        out.push((&s[start..], e));
    }
    out
}

fn insert_formatted(
    text: &gtk::TextBuffer,
    iter: &mut gtk::TextIter,
    s: &str,
    extra: &str,
    a: &crate::config::Appearance,
    emoji_percent: u32,
) {
    let table = text.tag_table();
    let colors = theme::colors();
    for span in format::parse(s) {
        let mut tags: Vec<gtk::TextTag> = Vec::new();
        if !extra.is_empty() {
            if let Some(t) = table.lookup(extra) {
                tags.push(t);
            }
        }
        if a.render_mirc_formatting {
            let st = &span.style;
            for (on, name) in [
                (st.bold, "b"),
                (st.italic, "i"),
                (st.underline, "u"),
                (st.strike, "s"),
                (st.monospace, "m"),
                (st.reverse, "rev"),
            ] {
                if on {
                    if let Some(t) = table.lookup(name) {
                        tags.push(t);
                    }
                }
            }
            if let Some(css) = st.fg.and_then(|c| format::color_css(c, &colors.mirc)) {
                tags.push(lazy_tag(text, &format!("fg:{css}"), |t| {
                    t.set_foreground(Some(&css))
                }));
            }
            if let Some(css) = st.bg.and_then(|c| format::color_css(c, &colors.mirc)) {
                tags.push(lazy_tag(text, &format!("bg:{css}"), |t| {
                    t.set_background(Some(&css))
                }));
            }
        }
        if let Some(url) = &span.url {
            let link = colors.link.clone();
            tags.push(lazy_tag(text, &format!("url:{url}"), |t| {
                set_fg(t, &link);
                t.set_underline(gtk::pango::Underline::Single);
            }));
        }
        let refs: Vec<&gtk::TextTag> = tags.iter().collect();
        if emoji_percent == 100 || span.url.is_some() {
            text.insert_with_tags(iter, &span.text, &refs);
            continue;
        }
        for (run, emoji) in emoji_runs(&span.text) {
            if emoji {
                let e = lazy_tag(text, "emoji", |t| {
                    t.set_scale(f64::from(emoji_percent) / 100.0)
                });
                let mut with = refs.clone();
                with.push(&e);
                text.insert_with_tags(iter, run, &with);
            } else {
                text.insert_with_tags(iter, run, &refs);
            }
        }
    }
}
pub(super) fn sys(state: &Shared, net: NetId, buffer: &str, text: &str) {
    print(
        state,
        net,
        buffer,
        &[Part::T("•", "sys"), Part::Tab, Part::T(text, "sys")],
        false,
    );
}

pub(super) fn sys_err(state: &Shared, net: NetId, buffer: &str, text: &str) {
    print(
        state,
        net,
        buffer,
        &[Part::T("!", "err"), Part::Tab, Part::T(text, "err")],
        false,
    );
}

use zchat::automation::is_ignored;

/// Beep / sound / desktop notification for a highlight or private message
/// in `buffer`. Muted buffers stay silent; nothing fires for the buffer you
/// are looking at.
fn notify(
    state: &Shared,
    bh: &Behavior,
    buffer: (NetId, &str),
    title: &str,
    body: &str,
    private: bool,
) {
    let st = state.borrow();
    if st.replay_ts.is_some()
        || super::activity::level(&st, buffer.0, buffer.1) == NotifyLevel::Mute
    {
        return;
    }
    let focused = st.w.window.is_active() && st.w.window.is_visible();
    let looking = focused && st.current == bkey(buffer.0, buffer.1);
    if looking {
        return;
    }
    if bh.beep_on_highlight {
        if let Some(d) = gdk::Display::default() {
            d.beep();
        }
    }
    super::activity::play_sound(&st.config.interface);
    let wanted = if private {
        bh.notify_on_private
    } else {
        bh.notify_on_highlight
    };
    if !wanted || (focused && !st.config.interface.notify_when_focused) {
        return;
    }
    // Plain text: some notification daemons render body markup, and the
    // text comes from other IRC users.
    let n = gio::Notification::new(&glib::markup_escape_text(&format::strip(title)));
    if st.config.interface.notify_show_text {
        n.set_body(Some(&glib::markup_escape_text(&format::strip(body))));
    }
    n.set_icon(&gio::ThemedIcon::new("io.github.cban1980.zchat"));
    // Clicking the notification opens that buffer.
    n.set_default_action_and_target_value(
        "app.open-buffer",
        Some(&bkey(buffer.0, buffer.1).to_variant()),
    );
    st.app.send_notification(Some("zchat-message"), &n);
}

// =========================================================================
// Tray
// =========================================================================

fn start_tray(state: &Shared, engine: &Engine) {
    if !state.borrow().config.behavior.tray_icon {
        return;
    }
    let (tx, rx) = async_channel::unbounded::<TrayAction>();
    let Some(handle) = TrayHandle::spawn(tx) else {
        return;
    };
    state.borrow_mut().tray = Some(handle);
    update_tray(state);

    let window = state.borrow().w.window.clone();
    {
        let state = state.clone();
        window.connect_close_request(move |w| {
            let hide = {
                let st = state.borrow();
                st.tray.is_some() && st.config.behavior.close_to_tray
            };
            if hide {
                w.set_visible(false);
                update_tray(&state);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    let state = state.clone();
    let engine = engine.clone();
    glib::spawn_future_local(async move {
        while let Ok(action) = rx.recv().await {
            let (window, app) = {
                let st = state.borrow();
                (st.w.window.clone(), st.app.clone())
            };
            match action {
                TrayAction::Toggle => {
                    if window.is_visible() && window.is_active() {
                        window.set_visible(false);
                    } else {
                        window.present();
                    }
                }
                TrayAction::Show => window.present(),
                TrayAction::Hide => window.set_visible(false),
                TrayAction::Quit => app.quit(),
                TrayAction::Preferences => {
                    window.present();
                    open_preferences(&state, &engine);
                }
                TrayAction::Connect(name) => {
                    window.present();
                    connect_network(&state, &name, false);
                }
                TrayAction::MarkAllRead => mark_all_read(&state),
            }
            update_tray(&state);
        }
    });
}

/// Clear every buffer's activity (unread, highlights, low) and read marker.
pub(super) fn mark_all_read(state: &Shared) {
    {
        let mut st = state.borrow_mut();
        for b in st.buffers.values_mut() {
            b.unread = 0;
            b.highlights = 0;
            b.low = 0;
            super::activity::remove_marker(b);
            update_badge(b);
        }
    }
    super::layout::schedule(state);
    update_tray(state);
}

/// "(2) #rust — Libera — zchat": the window title counts highlights.
fn update_title(st: &State) {
    let base = match st.cur() {
        Some(b) if b.kind == BufKind::Status => format!("zchat — {}", st.net_name(b.net)),
        Some(b) => format!("{} — {} — zchat", b.name, st.net_name(b.net)),
        None => "zchat".into(),
    };
    let hl: u32 = st
        .buffers
        .values()
        .filter(|b| b.kind == BufKind::Query || b.highlights > 0)
        .map(|b| {
            if b.kind == BufKind::Query {
                b.unread.max(b.highlights)
            } else {
                b.highlights
            }
        })
        .sum();
    let title = if hl > 0 && st.config.interface.title_unread_count {
        format!("({hl}) {base}")
    } else {
        base
    };
    if st.w.window.title().as_deref() != Some(title.as_str()) {
        st.w.window.set_title(Some(&title));
    }
}

pub(super) fn update_tray(state: &Shared) {
    let Ok(mut st) = state.try_borrow_mut() else {
        return;
    };
    update_title(&st);
    let Some(tray) = &st.tray else { return };
    let unread = st
        .buffers
        .values()
        .filter(|b| b.kind != BufKind::Status)
        .map(|b| b.unread)
        .sum();
    let highlights = st.buffers.values().map(|b| b.highlights).sum();
    let mut networks: Vec<(String, bool)> = st
        .config
        .networks
        .iter()
        .map(|n| (n.name.clone(), false))
        .collect();
    for n in st.nets.values() {
        match networks
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(&n.name))
        {
            Some(e) => e.1 |= n.connected,
            None => networks.push((n.name.clone(), n.connected)),
        }
    }
    let ts = TrayState {
        unread,
        highlights,
        networks,
        window_visible: st.w.window.is_visible(),
    };
    // Called for every chat line: only touch the tray/status file on change.
    if st.last_tray.as_ref() == Some(&ts) {
        return;
    }
    crate::tray::write_status_file(&ts);
    tray.update(ts.clone());
    st.last_tray = Some(ts);
}

// =========================================================================
// Inbound events
// =========================================================================

fn script_view(ev: &AppEvent) -> Option<(&'static str, Vec<(&'static str, String)>)> {
    let s = |x: &str| x.to_string();
    Some(match ev {
        AppEvent::Connected { server, addr } => {
            ("connected", vec![("server", s(server)), ("addr", s(addr))])
        }
        AppEvent::Registered { server, nick } => {
            ("registered", vec![("server", s(server)), ("nick", s(nick))])
        }
        AppEvent::Disconnected { reason } => ("disconnected", vec![("reason", s(reason))]),
        AppEvent::Privmsg {
            from,
            mask,
            target,
            text,
        } => (
            "privmsg",
            vec![
                ("from", s(from)),
                ("mask", s(mask)),
                ("target", s(target)),
                ("text", s(text)),
            ],
        ),
        AppEvent::Notice {
            from,
            mask,
            target,
            text,
        } => (
            "notice",
            vec![
                ("from", s(from)),
                ("mask", s(mask)),
                ("target", s(target)),
                ("text", s(text)),
            ],
        ),
        AppEvent::Join { who, channel, .. } => {
            ("join", vec![("who", s(who)), ("channel", s(channel))])
        }
        AppEvent::Part {
            who,
            channel,
            reason,
        } => (
            "part",
            vec![
                ("who", s(who)),
                ("channel", s(channel)),
                ("reason", reason.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Quit { who, reason } => (
            "quit",
            vec![
                ("who", s(who)),
                ("reason", reason.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Kick {
            channel,
            who,
            by,
            reason,
        } => (
            "kick",
            vec![
                ("channel", s(channel)),
                ("who", s(who)),
                ("by", s(by)),
                ("reason", reason.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Mode { target, by, modes } => (
            "mode",
            vec![("target", s(target)), ("by", s(by)), ("modes", s(modes))],
        ),
        AppEvent::NickChange { old, new } => ("nick", vec![("old", s(old)), ("new", s(new))]),
        AppEvent::Topic { channel, topic } => {
            ("topic", vec![("channel", s(channel)), ("topic", s(topic))])
        }
        AppEvent::Invite { from, channel } => {
            ("invite", vec![("from", s(from)), ("channel", s(channel))])
        }
        AppEvent::Away { who, message } => (
            "away",
            vec![
                ("who", s(who)),
                ("message", message.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Numeric { code, text } => (
            "numeric",
            vec![("code", format!("{code:03}")), ("text", s(text))],
        ),
        AppEvent::Monitor { nick, online } => (
            "notify",
            vec![("nick", s(nick)), ("online", online.to_string())],
        ),
        _ => return None,
    })
}

/// Run the scripts' `:display` modifiers over a message's text.
fn display_modifier(state: &Shared, net: NetId, ev: AppEvent) -> Option<AppEvent> {
    let notice = matches!(ev, AppEvent::Notice { .. });
    match ev {
        AppEvent::Privmsg {
            from,
            mask,
            target,
            text,
        }
        | AppEvent::Notice {
            from,
            mask,
            target,
            text,
        } if !text.starts_with('\x01') || text.starts_with("\x01ACTION ") => {
            let buffer = if is_channel(&target) {
                target.clone()
            } else {
                from.clone()
            };
            let action = text
                .strip_prefix("\x01ACTION ")
                .map(|t| t.trim_end_matches('\x01'));
            let kind = if action.is_some() {
                "action"
            } else if notice {
                "notice"
            } else {
                "privmsg"
            };
            let info = [
                ("type", kind.to_string()),
                ("from", from.clone()),
                ("mask", mask.clone()),
                ("target", target.clone()),
                ("network", state.borrow().net_name(net)),
            ];
            let body = action.unwrap_or(&text);
            let out = crate::scripting::modify("display", net, &buffer, body, &info)?;
            let text = if action.is_some() {
                format!("\x01ACTION {out}\x01")
            } else {
                out
            };
            Some(if notice {
                AppEvent::Notice {
                    from,
                    mask,
                    target,
                    text,
                }
            } else {
                AppEvent::Privmsg {
                    from,
                    mask,
                    target,
                    text,
                }
            })
        }
        other => Some(other),
    }
}

fn script_buffer_for(ev: &AppEvent) -> Option<String> {
    match ev {
        AppEvent::Privmsg { from, target, .. } | AppEvent::Notice { from, target, .. } => {
            Some(if is_channel(target) {
                target.clone()
            } else {
                from.clone()
            })
        }
        AppEvent::Join { channel, .. }
        | AppEvent::Part { channel, .. }
        | AppEvent::Kick { channel, .. }
        | AppEvent::Topic { channel, .. } => Some(channel.clone()),
        _ => None,
    }
}

pub(super) fn set_script_context(state: &Shared, eng: &ScriptEngine, net: NetId, buffer: &str) {
    let (network, nick) = {
        let st = state.borrow();
        (st.net_name(net), st.nick(net))
    };
    eng.set_context(net, &network, buffer, &nick);
}

/// The server's ISUPPORT settings for `net` (defaults if unknown).
fn isupport(state: &Shared, net: NetId) -> zchat::irc::Isupport {
    state
        .borrow()
        .nets
        .get(&net)
        .map(|n| n.info.isupport.clone())
        .unwrap_or_default()
}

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

/// Remember that zchat itself asked for `target`'s modes, so the reply
/// only updates the status bar instead of being printed.
pub(super) fn quiet_query(state: &Shared, net: NetId, target: &str) {
    state
        .borrow_mut()
        .quiet_modes
        .insert(format!("{net}/{}", target.to_lowercase()));
}

fn take_quiet(state: &Shared, net: NetId, target: &str) -> bool {
    state
        .borrow_mut()
        .quiet_modes
        .remove(&format!("{net}/{}", target.to_lowercase()))
}

fn track_chan_modes(state: &Shared, net: NetId, chan: &str, modes: &str) {
    let isup = isupport(state, net);
    if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
        b.modes = isup.merge_modes(&b.modes, modes);
    }
    super::layout::update_status(state);
}

fn ev_line(state: &Shared, net: NetId, buffer: &str, glyph: &str, text: &str) {
    ev_line_ex(state, net, buffer, glyph, text, None);
}

fn ev_line_ex(
    state: &Shared,
    net: NetId,
    buffer: &str,
    glyph: &str,
    text: &str,
    hide: Option<&str>,
) {
    print_ex(
        state,
        net,
        buffer,
        &[Part::T(glyph, "event"), Part::Tab, Part::T(text, "event")],
        false,
        hide,
    );
}

pub(super) fn handle_event(state: &Shared, engine: &Engine, net: NetId, ev: AppEvent) {
    // Bouncer-mode control events.
    let ev = match ev {
        AppEvent::Replay { ts, ev } => {
            state.borrow_mut().replay_ts = Some(ts);
            handle_event(state, engine, net, *ev);
            state.borrow_mut().replay_ts = None;
            return;
        }
        AppEvent::CoreStatus { connected, message } => {
            super::core_setup::on_status(state, connected, &message);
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
            super::core_setup::on_welcome(state, &w);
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
        AppEvent::RunCommand(line) => super::commands::handle_input(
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
            } else if bh.open_query_on_privmsg && super::activity::may_open_query(state, net, &from)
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
                            super::activity::spoke(state, net, &buf, &from);
                        }
                        let hl = super::activity::is_highlight(state, &bh, &me, &from, rest);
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
                super::activity::spoke(state, net, &buf, &from);
            }
            let hl = super::activity::is_highlight(state, &bh, &me, &from, &text);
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
                        my.chars()
                            .take_while(|c| "~&@%+".contains(*c))
                            .collect::<String>(),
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
                !mine && !replaying && super::activity::netjoin(state, net, &who, &channel);
            if !eaten && !netjoin && (mine || bh.show_joins_parts) {
                let hide = super::activity::smart_filtered(&state.borrow(), net, &channel, &who);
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
                let hide = super::activity::smart_filtered(&state.borrow(), net, &channel, &who);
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
                .and_then(super::activity::netsplit_servers);
            for ch in &chans {
                let hide = super::activity::smart_filtered(&state.borrow(), net, ch, &who);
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
                super::activity::split_quit(state, net, &who, &servers, &chans);
            }
            state.borrow_mut().act.set_away(net, &who, false);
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
                    if let Some(prev) = b.users.remove(&ko) {
                        let prefix: String =
                            prev.chars().take_while(|c| "~&@%+".contains(*c)).collect();
                        b.users.insert(new.to_lowercase(), format!("{prefix}{new}"));
                    }
                }
                if !eaten && (bh.show_nick_changes || old.eq_ignore_ascii_case(&me)) {
                    let hide = super::activity::smart_filtered(&state.borrow(), net, ch, &old);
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
            {
                let mut st = state.borrow_mut();
                if st.act.is_away(net, &old) {
                    st.act.set_away(net, &old, false);
                    st.act.set_away(net, &new, true);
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
                for n in names {
                    let bare = strip_prefix(&n).to_string();
                    let best: String = n
                        .chars()
                        .take_while(|c| "~&@%+".contains(*c))
                        .take(1)
                        .collect();
                    b.users.insert(bare.to_lowercase(), format!("{best}{bare}"));
                }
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
            let away = message.as_deref().is_some_and(|m| !m.is_empty());
            state.borrow_mut().act.set_away(net, &who, away);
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
                // Flags: H(ere) / G(one).
                if let Some(flags) = f.get(5) {
                    state
                        .borrow_mut()
                        .act
                        .set_away(net, f[4], flags.starts_with('G'));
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
            if super::chan_settings::on_numeric(state, net, code, &text)
                || super::chanlist::on_numeric(state, net, code, &text)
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
                    super::layout::schedule(state);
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
                    super::layout::schedule(state);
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
                        super::layout::schedule(state);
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
        AppEvent::Lag { .. } => super::layout::schedule(state),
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
        AppEvent::ScriptCommand { line, .. }
            if state.borrow().remote && !super::commands::safe_from_core(&line) =>
        {
            // Local scripts and the core share this channel; code-running
            // commands are refused in bouncer mode.
            sys_err(state, GLOBAL, STATUS, &format!("Refused to run {line:?} in bouncer mode (scripts can't run code-loading commands there)."));
        }
        AppEvent::ScriptCommand { buffer, line } => {
            let (n, target) = resolve_script_target(state, net, buffer);
            super::commands::handle_input(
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

/// Attached (or re-attached) to the core: rebuild networks from its state.
fn core_welcome(state: &Shared, w: zchat::core::proto::Welcome) {
    // Drop whatever we showed for the core's networks before.
    let old: Vec<NetId> = state.borrow().nets.keys().copied().collect();
    for net in old {
        let names: Vec<String> = state
            .borrow()
            .buffers
            .values()
            .filter(|b| b.net == net)
            .map(|b| b.name.clone())
            .collect();
        for n in names.iter().filter(|n| *n != STATUS) {
            remove_buffer(state, net, n);
        }
        remove_buffer(state, net, STATUS);
        state.borrow_mut().nets.remove(&net);
    }
    {
        let mut st = state.borrow_mut();
        st.config.identity = w.identity.clone();
        st.config.networks = w.networks.clone();
        st.next_net = w.nets.iter().map(|n| n.id + 1).max().unwrap_or(1).max(1);
        for n in &w.nets {
            st.nets.insert(
                n.id,
                NetState {
                    name: n.name.clone(),
                    nick: n.nick.clone(),
                    connected: false,
                    auto_away: false,
                    rejected_fp: None,
                    params: n.params.clone(),
                    usermodes: String::new(),
                    hosts: HashMap::new(),
                    away: false,
                    info: Default::default(),
                },
            );
        }
    }
    for n in &w.nets {
        ensure_buffer(state, n.id, STATUS, BufKind::Status);
        if let Some(b) = state.borrow().buffer(n.id, STATUS) {
            b.label.set_text(&n.name);
        }
        for c in &n.channels {
            ensure_buffer(state, n.id, &c.name, BufKind::Channel);
        }
    }
    state.borrow_mut().pending_welcome = Some(w);
    rebuild_networks_menu(state);
}

/// Backlog replayed: apply the core's current channel state on top.
fn core_replay_done(state: &Shared) {
    let Some(w) = state.borrow_mut().pending_welcome.take() else {
        return;
    };
    for n in &w.nets {
        {
            let mut st = state.borrow_mut();
            if let Some(ns) = st.nets.get_mut(&n.id) {
                ns.connected = n.connected;
                ns.nick = n.nick.clone();
                ns.info = n.info.clone();
            }
            for c in &n.channels {
                if let Some(b) = st.buffer_mut(n.id, &c.name) {
                    b.topic = format::strip(&c.topic);
                    b.joined = c.joined;
                    b.users = c
                        .users
                        .iter()
                        .map(|u| (strip_prefix(u).to_lowercase(), u.clone()))
                        .collect();
                }
            }
        }
        update_dot(state, n.id);
        if n.connected {
            // Modes aren't part of the core's snapshot: ask the server (via
            // the core) so the status bar can show them.
            quiet_query(state, n.id, &n.nick);
            send_to(state, n.id, ClientCommand::Raw(format!("MODE {}", n.nick)));
            for c in n.channels.iter().filter(|c| c.joined) {
                quiet_query(state, n.id, &c.name);
                send_to(state, n.id, ClientCommand::Raw(format!("MODE {}", c.name)));
            }
        }
    }
    let up = w.nets.iter().filter(|n| n.connected).count();
    sys(
        state,
        GLOBAL,
        STATUS,
        &format!(
            "Core state restored: {} network(s), {up} connected.",
            w.nets.len()
        ),
    );
    if !w.missed.is_empty() {
        sys(
            state,
            GLOBAL,
            STATUS,
            &format!(
                "While you were away ({} mention(s) / private message(s)):",
                w.missed.len()
            ),
        );
        for m in &w.missed {
            let when = glib::DateTime::from_unix_local(m.ts)
                .ok()
                .and_then(|d| d.format("%a %H:%M").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let line = format!(
                "{when}  [{} {}] <{}> {}",
                m.network, m.buffer, m.from, m.text
            );
            print(
                state,
                GLOBAL,
                STATUS,
                &[Part::T("★", "action"), Part::Tab, Part::Body(&line, "")],
                false,
            );
            if let Some(b) = state.borrow_mut().buffer_mut(m.net, &m.buffer) {
                b.highlights += 1;
                update_badge(b);
            }
        }
    }
    // Show something useful: the first joined channel.
    let first = w.nets.iter().find_map(|n| {
        n.channels
            .iter()
            .find(|c| c.joined)
            .map(|c| (n.id, c.name.clone()))
    });
    let cur_net = state.borrow().cur().map(|b| b.net);
    match first {
        Some((net, ch)) if cur_net == Some(GLOBAL) || cur_net.is_none() => {
            switch_to(state, net, &ch)
        }
        _ => {
            let key = state.borrow().current.clone();
            switch_to_key(state, &key);
        }
    }
    update_nick_button(state);
    rebuild_networks_menu(state);
    update_tray(state);
}

/// Format a WHOIS/WHOWAS numeric (text = params after our nick + trailing).
fn whois_line(code: u16, text: &str) -> Option<String> {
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

fn resolve_script_target(state: &Shared, net: NetId, buffer: Option<String>) -> (NetId, String) {
    let st = state.borrow();
    if let Some(b) = buffer {
        return (net, b);
    }
    match st.cur() {
        Some(b) if b.net == net || net == GLOBAL => (b.net, b.name.clone()),
        _ => (net, STATUS.into()),
    }
}

fn apply_channel_modes(state: &Shared, net: NetId, channel: &str, modes: &str) {
    let isup = isupport(state, net);
    let mut st = state.borrow_mut();
    let Some(b) = st.buffer_mut(net, channel) else {
        return;
    };
    for m in isup.parse_modes(modes) {
        let (Some(sym), Some(nick)) = (isup.prefix_symbol(m.mode), m.arg) else {
            continue;
        };
        let k = nick.to_lowercase();
        let Some(cur) = b.users.get(&k).cloned() else {
            continue;
        };
        // Members keep their highest prefix only.
        let (prefixes, bare) = isup.split_prefixes(&cur);
        let have = prefixes.chars().next();
        let updated = if m.adding {
            if isup.rank(Some(sym)) < isup.rank(have) {
                format!("{sym}{bare}")
            } else {
                cur.clone()
            }
        } else if have == Some(sym) {
            bare.to_string()
        } else {
            cur.clone()
        };
        b.users.insert(k, updated);
    }
}

fn refresh_if_current(state: &Shared, net: NetId, channel: &str) {
    if state.borrow().current == bkey(net, channel) {
        refresh_users_soon(state);
    }
}

/// Forget `nick`'s user@host once they share no channel (or query) with us.
fn forget_host_if_gone(state: &Shared, net: NetId, nick: &str) {
    let k = nick.to_lowercase();
    let mut st = state.borrow_mut();
    let seen = st.buffers.values().any(|b| {
        b.net == net
            && (b.users.contains_key(&k)
                || (b.kind == BufKind::Query && b.name.eq_ignore_ascii_case(nick)))
    });
    if let Some(ns) = st.nets.get_mut(&net) {
        if !seen {
            ns.hosts.remove(&k);
        }
        // Hard cap (WHO on huge channels, nick churn).
        if ns.hosts.len() > 50_000 {
            ns.hosts.clear();
        }
    }
}

/// Coalesce member-list rebuilds: a netsplit or a big NAMES reply causes
/// one rebuild instead of one per line.
pub(super) fn refresh_users_soon(state: &Shared) {
    {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if std::mem::replace(&mut st.act.users_pending, true) {
            return;
        }
    }
    let weak = Rc::downgrade(state);
    glib::idle_add_local_once(move || {
        let Some(s) = weak.upgrade() else { return };
        if let Ok(mut st) = s.try_borrow_mut() {
            st.act.users_pending = false;
        }
        refresh_users(&s);
    });
}

pub(super) fn send_to(state: &Shared, net: NetId, cmd: ClientCommand) {
    if net == GLOBAL {
        sys_err(
            state,
            GLOBAL,
            STATUS,
            "Not connected to a network here — switch to a network's buffer or /server.",
        );
        return;
    }
    // Scripts may rewrite or drop the IRC lines zchat sends.
    let cmd = match cmd {
        ClientCommand::Raw(_) | ClientCommand::Privmsg { .. } | ClientCommand::Notice { .. } => {
            let line = cmd.to_line().unwrap_or_default();
            let target = match &cmd {
                ClientCommand::Privmsg { target, .. } | ClientCommand::Notice { target, .. } => {
                    target.clone()
                }
                _ => STATUS.to_string(),
            };
            match crate::scripting::modify("send", net, &target, &line, &[]) {
                None => return,
                Some(new) if new == line => cmd,
                Some(new) => ClientCommand::Raw(new),
            }
        }
        other => other,
    };
    let tx = state.borrow().cmd_tx.clone();
    let _ = tx.send_blocking((net, cmd));
}

// =========================================================================
// Connecting / preferences / window actions
// =========================================================================

/// Connect `params`. `net`: reuse that network slot (reconnect/switch server);
/// `None`: reuse a slot with the same network name, or open a new one.
pub(super) fn start_connect(state: &Shared, net: Option<NetId>, params: ConnectParams) -> NetId {
    let id = {
        let mut st = state.borrow_mut();
        let id = net
            .filter(|n| *n != GLOBAL)
            .or_else(|| {
                st.nets
                    .iter()
                    .find(|(_, n)| n.name.eq_ignore_ascii_case(&params.network.name))
                    .map(|(id, _)| *id)
            })
            .unwrap_or_else(|| {
                let id = st.next_net;
                st.next_net += 1;
                id
            });
        let ns = st.nets.entry(id).or_insert_with(|| NetState {
            name: params.network.name.clone(),
            nick: params.nick.clone(),
            connected: false,
            auto_away: false,
            rejected_fp: None,
            params: None,
            usermodes: String::new(),
            hosts: HashMap::new(),
            away: false,
            info: Default::default(),
        });
        ns.name = params.network.name.clone();
        ns.nick = params.nick.clone();
        ns.params = Some(params.clone());
        id
    };
    ensure_buffer(state, id, STATUS, BufKind::Status);
    if let Some(b) = state.borrow().buffer(id, STATUS) {
        b.label.set_text(&params.network.name);
    }
    switch_to(state, id, STATUS);
    let tx = state.borrow().cmd_tx.clone();
    let _ = tx.send_blocking((id, ClientCommand::Connect(params)));
    update_tray(state);
    id
}

/// Connect a configured network by name. `new_slot` forces a separate
/// connection even if one with the same name exists.
pub(super) fn connect_network(state: &Shared, name: &str, new_slot: bool) -> bool {
    let cfg = state.borrow().config.clone();
    let Some(netcfg) = cfg.network(name) else {
        return false;
    };
    if netcfg.servers.is_empty() {
        sys_err(
            state,
            GLOBAL,
            STATUS,
            &format!(
                "{} has no servers — add one in the Network List.",
                netcfg.name
            ),
        );
        return false;
    }
    let params = ConnectParams::new(&cfg, netcfg);
    let slot = if new_slot {
        let mut st = state.borrow_mut();
        let id = st.next_net;
        st.next_net += 1;
        Some(id)
    } else {
        None
    };
    start_connect(state, slot, params);
    true
}

pub(super) fn open_preferences(state: &Shared, engine: &Engine) {
    open_preferences_page(state, engine, "general");
}

pub(super) fn open_preferences_page(state: &Shared, engine: &Engine, page: &str) {
    let (window, cfg) = {
        let st = state.borrow();
        (st.w.window.clone(), st.config.clone())
    };
    let state = state.clone();
    let engine = engine.clone();
    let opened = cfg.clone();
    super::prefs::present_page(&window, &cfg, page, move |new| {
        let new = keep_runtime_changes(new, &opened, &state.borrow().config);
        apply_config(&state, &engine, new)
    });
}

/// Settings the main window changes while Preferences is open (pane widths
/// and toggles, zoom, window size, buffer order and per-buffer settings,
/// aliases): keep the window's value unless the dialog itself changed it.
pub(super) fn keep_runtime_changes(mut new: Config, opened: &Config, live: &Config) -> Config {
    macro_rules! keep {
        ($($f:tt)+) => {
            if new.$($f)+ == opened.$($f)+ {
                new.$($f)+ = live.$($f)+.clone();
            }
        };
    }
    keep!(appearance.layout.buflist_width);
    keep!(appearance.layout.nicklist_width);
    keep!(appearance.layout.show_buflist);
    keep!(appearance.layout.buffer_order);
    keep!(appearance.show_user_list);
    keep!(interface.zoom_percent);
    keep!(interface.window_width);
    keep!(interface.window_height);
    keep!(interface.window_maximized);
    keep!(interface.aliases);
    keep!(interface.buffers);
    keep!(behavior.ignore);
    new
}

/// Persist + live-apply a new configuration.
/// Save the current config without any side effects (used for layout
/// tweaks like pane widths). Keeps the local profile in bouncer mode.
pub(super) fn save_config_quiet(state: &Shared) {
    let st = state.borrow();
    let mut c = st.config.clone();
    if let Some((id, nets)) = st.local_profile.clone() {
        c.identity = id;
        c.networks = nets;
    }
    if let Err(e) = c.save() {
        log::warn!("could not save layout: {e}");
    }
}

pub(super) fn apply_config(state: &Shared, engine: &Engine, new: Config) {
    let old = state.borrow().config.clone();
    // Bouncer mode: identity + networks live in the core. Push edits there
    // and keep the local file's own copy.
    let mut to_save = new.clone();
    if let Some((id, nets)) = state.borrow().local_profile.clone() {
        if old.identity != new.identity
            || old.networks != new.networks
            || old.behavior != new.behavior
        {
            let tx = state.borrow().cmd_tx.clone();
            let _ = tx.send_blocking((
                GLOBAL,
                ClientCommand::CoreSync {
                    identity: new.identity.clone(),
                    networks: new.networks.clone(),
                    behavior: Some(new.behavior.clone()),
                },
            ));
        }
        to_save.identity = id;
        to_save.networks = nets;
    }
    if old.core != new.core {
        toast(state, "Bouncer settings saved — restart zchat to apply");
    }
    if let Err(e) = to_save.save() {
        sys_err(
            state,
            GLOBAL,
            STATUS,
            &format!("Could not save config: {e}"),
        );
    }
    {
        let mut st = state.borrow_mut();
        let mut log_cfg = new.logging.clone();
        log_cfg.enabled = true;
        st.logger.set_config(&log_cfg);
        st.config = new.clone();
    }
    theme::apply(&new.appearance);
    super::view_css::apply(&new);
    if old.interface.highlight_regex != new.interface.highlight_regex {
        super::activity::compile_highlights(state);
    }
    let (ol, nl) = (&old.appearance.layout, &new.appearance.layout);
    if ol.buflist_position != nl.buflist_position
        || ol.nicklist_position != nl.nicklist_position
        || ol.buflist_width != nl.buflist_width
        || ol.nicklist_width != nl.nicklist_width
    {
        super::layout::build_panes(state);
    }
    super::layout::relayout_buflist(state);
    super::layout::apply_visibility(state);
    super::layout::update_status(state);
    apply_view_settings(state);
    rebuild_networks_menu(state);
    update_nick_button(state);
    super::commands::apply_entry_settings(state);

    if old.scripting.enabled != new.scripting.enabled
        || old.scripting.backend != new.scripting.backend
        || old.scripting.ruby != new.scripting.ruby
        || old.behavior.tray_icon != new.behavior.tray_icon
    {
        toast(state, "Some changes take effect after restarting zchat");
    } else if old.scripting.directory != new.scripting.directory && engine.borrow().is_some() {
        super::commands::reload_scripts(state, engine);
    }
    update_tray(state);
}

/// Pin the last rejected (or given) fingerprint for `net`'s network.
pub(super) fn trust_cert(state: &Shared, engine: &Engine, net: NetId, fp: Option<&str>) {
    let (name, rejected) = {
        let st = state.borrow();
        let Some(n) = st.nets.get(&net) else {
            drop(st);
            return sys_err(
                state,
                net,
                STATUS,
                "/trustcert must be used in a network's buffer.",
            );
        };
        (n.name.clone(), n.rejected_fp.clone())
    };
    let Some(fp) = fp.map(normalize_fp).filter(|f| f.len() == 64).or(rejected) else {
        return sys_err(
            state,
            net,
            STATUS,
            "usage: /trustcert [sha256-fingerprint] — no rejected certificate to trust yet",
        );
    };
    let mut cfg = state.borrow().config.clone();
    let Some(n) = cfg.network_mut(&name) else {
        return sys_err(state, net, STATUS, &format!("{name} is not a configured network — add it in the Network List to pin certificates."));
    };
    let old: Vec<String> = n
        .tls_fingerprints
        .iter()
        .map(|f| pretty_fp(&normalize_fp(f)))
        .collect();
    if n.tls_fingerprints.iter().any(|f| normalize_fp(f) == fp) {
        return sys(
            state,
            net,
            STATUS,
            &format!("{} is already pinned for {name}.", pretty_fp(&fp)),
        );
    }
    n.tls_fingerprints.push(pretty_fp(&fp));
    if n.tls_verify == TlsVerify::Insecure {
        n.tls_verify = TlsVerify::System;
    }
    apply_config(state, engine, cfg);
    sys_err(
        state,
        net,
        STATUS,
        "Warning: a pinned certificate is accepted even if it fails normal verification (wrong host name, unknown CA). \
         Only keep this pin if you checked the fingerprint with the network operators — otherwise someone may be intercepting \
         the connection. Remove it under Network List → TLS.",
    );
    if old.is_empty() {
        sys(state, net, STATUS, "Previously pinned: none");
    } else {
        for o in &old {
            sys(state, net, STATUS, &format!("Previously pinned: {o}"));
        }
    }
    sys(
        state,
        net,
        STATUS,
        &format!(
            "Newly pinned:      {} for {name}. /reconnect to use it.",
            pretty_fp(&fp)
        ),
    );
}

fn wire_window_actions(state: &Shared, engine: &Engine) {
    let (window, app) = {
        let st = state.borrow();
        (st.w.window.clone(), st.app.clone())
    };
    let add = |name: &str, f: Box<dyn Fn()>| {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| f());
        window.add_action(&action);
    };
    {
        let state = state.clone();
        add(
            "connect-default",
            Box::new(move || {
                let name = state
                    .borrow()
                    .config
                    .default_network()
                    .map(|n| n.name.clone());
                match name {
                    Some(n) => {
                        connect_network(&state, &n, false);
                    }
                    None => sys_err(
                        &state,
                        GLOBAL,
                        STATUS,
                        "No networks configured — add one in the Network List.",
                    ),
                }
            }),
        );
    }
    {
        let state = state.clone();
        let action = gio::SimpleAction::new("connect-network", Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, param| {
            if let Some(name) = param.and_then(|p| p.get::<String>()) {
                connect_network(&state, &name, false);
            }
        });
        window.add_action(&action);
    }
    {
        let state = state.clone();
        add(
            "disconnect",
            Box::new(move || {
                let net = state.borrow().current_ctx().net;
                send_to(&state, net, ClientCommand::Disconnect);
            }),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "preferences",
            Box::new(move || open_preferences(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "network-list",
            Box::new(move || open_preferences_page(&state, &engine, "networks")),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "core-setup",
            Box::new(move || super::core_setup::present(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        add("mark-all-read", Box::new(move || mark_all_read(&state)));
    }
    {
        let state = state.clone();
        add(
            "jump-activity",
            Box::new(move || super::input::jump_to_activity(&state)),
        );
    }
    {
        let state = state.clone();
        add("find", Box::new(move || super::search::find(&state, "")));
    }
    {
        let state = state.clone();
        add("urls", Box::new(move || super::urls::open(&state)));
    }
    {
        let state = state.clone();
        add(
            "channel-list",
            Box::new(move || {
                let net = state.borrow().current_ctx().net;
                super::chanlist::open(&state, net, "");
            }),
        );
    }
    {
        // Clicking a desktop notification opens its buffer.
        let state = state.clone();
        let action = gio::SimpleAction::new("open-buffer", Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, param| {
            let window = state.borrow().w.window.clone();
            window.present();
            if let Some(k) = param.and_then(|p| p.get::<String>()) {
                switch_to_key(&state, &k);
            }
        });
        app.add_action(&action);
    }
    app.set_accels_for_action("win.preferences", &["<Control>comma"]);
    app.set_accels_for_action("win.network-list", &["<Control><Shift>s"]);
    app.set_accels_for_action("win.mark-all-read", &["<Control><Shift>a"]);
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "show-help",
            Box::new(move || {
                let ctx = state.borrow().current_ctx();
                super::commands::handle_input(&state, &engine, &ctx, "/help");
            }),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "scripts",
            Box::new(move || super::scripts_ui::present(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        add(
            "reload-scripts",
            Box::new(move || super::commands::reload_scripts(&state, &engine)),
        );
    }
    {
        let state = state.clone();
        add(
            "open-scripts",
            Box::new(move || {
                let dir = state.borrow().config.scripts_dir();
                open_folder(&state, &dir);
            }),
        );
    }
    {
        let state = state.clone();
        add(
            "open-logs",
            Box::new(move || {
                let dir = state.borrow().config.logging.dir();
                open_folder(&state, &dir);
            }),
        );
    }
    {
        let window = window.clone();
        add(
            "about",
            Box::new(move || {
                let about = adw::AboutDialog::builder()
                    .application_name("zchat")
                    .application_icon("io.github.cban1980.zchat")
                    .version(env!("CARGO_PKG_VERSION"))
                    .comments("An XChat-style IRC client in Rust, scriptable with Ruby.")
                    .license_type(gtk::License::Gpl20)
                    .website("https://github.com/cban1980/zchat")
                    .build();
                about.present(Some(&window));
            }),
        );
    }
}

fn open_folder(state: &Shared, dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let window = state.borrow().w.window.clone();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(dir)));
    launcher.launch(Some(&window), None::<&gio::Cancellable>, |_| {});
}

pub(super) fn open_url(state: &Shared, url: &str) {
    let full = if url.starts_with("www.") {
        format!("https://{url}")
    } else {
        url.to_string()
    };
    let window = state.borrow().w.window.clone();
    gtk::UriLauncher::new(&full).launch(Some(&window), None::<&gio::Cancellable>, |_| {});
}

pub(super) fn url_at(view: &gtk::TextView, x: f64, y: f64) -> Option<String> {
    let iter = iter_at(view, x, y)?;
    iter.tags().iter().find_map(|t| {
        t.name()
            .and_then(|n| n.strip_prefix("url:").map(String::from))
    })
}

pub(super) fn iter_at(view: &gtk::TextView, x: f64, y: f64) -> Option<gtk::TextIter> {
    let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
    view.iter_at_location(bx, by)
}

fn wire_link_clicks(state: &Shared) {
    let view = state.borrow().w.view.clone();
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    {
        let view = view.clone();
        let state = state.clone();
        click.connect_released(move |_, _, x, y| {
            if view.buffer().has_selection() {
                return;
            }
            if let Some(url) = url_at(&view, x, y) {
                open_url(&state, &url);
            }
        });
    }
    view.add_controller(click);

    let motion = gtk::EventControllerMotion::new();
    {
        let view = view.clone();
        motion.connect_motion(move |_, x, y| {
            let cursor = if url_at(&view, x, y).is_some() {
                "pointer"
            } else {
                "text"
            };
            view.set_cursor_from_name(Some(cursor));
        });
    }
    view.add_controller(motion);
}

/// Mark ourselves away on connected networks after their idle threshold.
fn start_auto_away_timer(state: &Shared) {
    let state = state.clone();
    glib::timeout_add_seconds_local(30, move || {
        let targets: Vec<(NetId, String)> = {
            let mut st = state.borrow_mut();
            let idle = st.last_input.elapsed().as_secs();
            let cfg = st.config.clone();
            st.nets
                .iter_mut()
                .filter(|(_, n)| n.connected && !n.auto_away)
                .filter_map(|(id, n)| {
                    let mins = cfg.behavior_for(&n.name).auto_away_minutes;
                    if mins > 0 && idle >= u64::from(mins) * 60 {
                        n.auto_away = true;
                        let msg = cfg
                            .network(&n.name)
                            .map(|c| cfg.identity_for(c).away_message)
                            .unwrap_or_else(|| cfg.identity.away_message.clone());
                        Some((
                            *id,
                            if msg.trim().is_empty() {
                                "Away".to_string()
                            } else {
                                msg
                            },
                        ))
                    } else {
                        None
                    }
                })
                .collect()
        };
        for (id, m) in targets {
            send_to(&state, id, ClientCommand::Raw(format!("AWAY :{m} (auto)")));
        }
        glib::ControlFlow::Continue
    });
}

/// The answer to a CTCP request (without the \x01 framing), or None for
/// requests zchat doesn't answer.
fn ctcp_reply(cmd: &str, args: &str, version: &str) -> Option<String> {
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
    #[test]
    fn ctcp_replies() {
        use super::{ctcp_reply, ctcp_reply_text};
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

    use super::*;
    use zchat::automation::{glob_match, mentions};

    #[test]
    fn mention_detection() {
        assert!(mentions("hey zed: hi", "zed"));
        assert!(!mentions("zedd is here", "zed"));
        assert!(mentions("ZED!", "zed"));
        assert!(mentions("\x02zed\x02 look", "zed"));
        assert!(mentions("🦀 zed 🦀", "zed"));
    }

    #[test]
    fn globbing() {
        assert!(glob_match("*!*@*.example.com", "bot!x@host.example.com"));
        assert!(glob_match("bot?", "Bot1"));
        assert!(!glob_match("bot?", "bot12"));
        assert!(glob_match("*", ""));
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

    #[test]
    fn buffer_keys_are_per_network() {
        assert_ne!(bkey(1, "#rust"), bkey(2, "#rust"));
        assert_eq!(bkey(1, "#Rust"), bkey(1, "#rust"));
    }
}
