//! Building the main window: widgets, state, startup, timers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gtk::{gio, glib};

use crate::config::Config;
use crate::event::{ClientCommand, NetCommand, NetEvent, NetId};
use crate::logging::ChatLogger;
use crate::scripting::ScriptEngine;
use crate::ui::theme::{self};

use super::*;

/// Build the window, wire it to the event channels, boot scripting.
pub fn build(
    app: &adw::Application,
    config: Config,
    cmd_tx: async_channel::Sender<NetCommand>,
    ui_rx: async_channel::Receiver<NetEvent>,
) {
    let widgets = build_widgets(app);
    let (dcc_tx, dcc_rx) = crate::ui::dcc::spawn(&config.dcc);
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
        live_ts: None,
        pending_own: Default::default(),
        replies: Default::default(),
        closed_queries: Default::default(),
        core_revision: None,
        core_ts: 0,
        replay_scripts: None,
        replay_lines: 0,
        popups: HashMap::new(),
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
        dcc: crate::ui::dcc::DccState::new(dcc_tx),
    }));
    crate::ui::dcc::pump(&state, dcc_rx);

    crate::ui::layout::build_panes(&state);
    crate::ui::layout::wire_controls(&state);
    crate::ui::topic::wire(&state);
    crate::ui::view_css::apply(&config);
    crate::ui::activity::compile_highlights(&state);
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
        crate::ui::script_host::install(&state, &engine);
        match ScriptEngine::new(&config.scripting) {
            Ok(mut eng) => {
                match config.migrate_scripts_dir() {
                    Some(Ok(to)) => sys(
                        &state,
                        GLOBAL,
                        STATUS,
                        &format!("Moved your scripts to {}", to.display()),
                    ),
                    Some(Err(e)) => sys_err(&state, GLOBAL, STATUS, &e),
                    None => {}
                }
                let dir = config.scripts_dir();
                let _ = std::fs::create_dir_all(&dir);
                let n = if config.scripting.autoload {
                    eng.load_dir(&dir, &config.scripting.disabled)
                } else {
                    eng.rescan(&dir, &config.scripting.disabled);
                    eng.hold_unloaded();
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
                crate::ui::script_watch::update(&state, &engine);
            }
            Err(e) => {
                log::warn!("Ruby scripting disabled: {e}");
                sys_err(
                    &state,
                    GLOBAL,
                    STATUS,
                    &format!("Ruby scripting disabled: {e}"),
                )
            }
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
    crate::ui::core_setup::first_run_hint(&state);

    // Before the command handler: it clears the entry on Enter.
    crate::ui::typing::wire(&state);
    crate::ui::commands::wire(&state, &engine);
    crate::ui::emoji_popup::wire(&state);
    crate::ui::file_drop::wire(&state, &engine);
    crate::ui::file_drop::wire_paste(&state, &engine);
    crate::ui::menus::wire(&state, &engine);
    crate::ui::search::wire(&state);
    crate::ui::input::wire_window_keys(&state);
    crate::ui::input::wire_paste_guard(&state, &engine);
    wire_window_actions(&state, &engine);
    wire_link_clicks(&state);
    super::popup::wire(&state);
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
                crate::ui::events::handle_event(&state, &engine, net, ev);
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

/// Track the window: size (restored at startup) and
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
        if !w.is_active() {
            return;
        }
        // From idle: the signal can come while the state is borrowed.
        let weak = weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(s) = weak.upgrade() {
                mark_current_read(&s);
            }
        });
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
    sv.append(Some("File Transfers…"), Some("win.file-transfers"));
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
        .bottom_margin(0)
        .build();
    view.add_css_class("chat-view");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&view)
        .vexpand(true)
        .build();
    let (follow, switching) = follow_bottom(&scroller);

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
    // Script popups float over the chat view.
    let chat_overlay = gtk::Overlay::new();
    chat_overlay.set_child(Some(&scroller));
    let popup = super::popup::build();
    chat_overlay.add_overlay(&popup.card);
    let emoji_popup = crate::ui::emoji_popup::build();
    chat_overlay.add_overlay(&emoji_popup.card);
    let drop_hint = crate::ui::file_drop::build();
    chat_overlay.add_overlay(&drop_hint);
    chat_box.append(&chat_overlay);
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
        follow,
        switching,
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
        popup,
        emoji_popup,
        drop_hint,
    }
}

pub(in crate::ui) fn rebuild_networks_menu(state: &Shared) {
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

pub(in crate::ui) fn update_nick_button(state: &Shared) {
    let st = state.borrow();
    let net = st.cur().map(|b| b.net).unwrap_or(GLOBAL);
    st.w.nick_button.set_label(&st.nick(net));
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

/// Keep the chat view on its newest line while it is there. GTK measures a
/// buffer's lines in the background after it is shown, so the end keeps
/// moving for a while after `scroll_to_mark`; whenever the content grows
/// while the view follows, it moves to the new end.
///
/// Only the user stops it: scrolling up with the wheel/touchpad, grabbing
/// the scrollbar, or PageUp/Home, or search (which clear it
/// before moving the view). GTK moves the view by itself while measuring (to
/// keep the visible line in place): while following, that is undone at once.
/// Reaching the bottom resumes following.
///
/// The second value is the switch guard (see [`show_buffer`]): while it holds
/// the adjustment's old `upper`, the handlers leave the view alone.
#[allow(clippy::type_complexity)]
fn follow_bottom(
    scroller: &gtk::ScrolledWindow,
) -> (Rc<std::cell::Cell<bool>>, Rc<std::cell::Cell<Option<f64>>>) {
    let follow = Rc::new(std::cell::Cell::new(true));
    let switching: Rc<std::cell::Cell<Option<f64>>> = Rc::new(std::cell::Cell::new(None));
    let adj = scroller.vadjustment();
    let at_bottom = |a: &gtk::Adjustment| a.value() + a.page_size() >= a.upper() - 4.0;
    // Just after a buffer switch the adjustment still describes the old
    // buffer until GTK has measured the new one (its `upper` changes then):
    // moving to that "end" would break the view (see `show_buffer`).
    let stale = {
        let sw = switching.clone();
        move |a: &gtk::Adjustment| match sw.get() {
            Some(old_upper) if old_upper == a.upper() => true,
            Some(_) => {
                sw.set(None);
                false
            }
            None => false,
        }
    };
    {
        let f = follow.clone();
        let stale = stale.clone();
        adj.connect_value_changed(move |a| {
            if at_bottom(a) {
                f.set(true);
            } else if f.get() && !stale(a) {
                // GTK moved it (the user's own scrolling cleared `follow`
                // before the view moved): back to the end.
                a.set_value(a.upper() - a.page_size());
            }
        });
    }
    {
        let f = follow.clone();
        adj.connect_changed(move |a| {
            if f.get() && !at_bottom(a) && !stale(a) {
                a.set_value(a.upper() - a.page_size());
            }
        });
    }
    {
        // Wheel / touchpad: scrolling up stops following, scrolling down at
        // the end resumes it (the view doesn't move then, so value_changed
        // can't tell). A buffer too short to scroll keeps following.
        let f = follow.clone();
        let a = adj.clone();
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        wheel.connect_scroll(move |_, _, dy| {
            if dy < 0.0 && a.upper() > a.page_size() + 4.0 {
                f.set(false);
            } else if dy > 0.0 && at_bottom(&a) {
                f.set(true);
            }
            glib::Propagation::Proceed
        });
        scroller.add_controller(wheel);
    }
    {
        // Grabbing the scrollbar: the user takes over until back at the end.
        let f = follow.clone();
        let a = adj.clone();
        let grab = gtk::GestureClick::new();
        grab.set_propagation_phase(gtk::PropagationPhase::Capture);
        grab.connect_pressed({
            let f = f.clone();
            move |_, _, _, _| f.set(false)
        });
        grab.connect_released(move |_, _, _, _| {
            if at_bottom(&a) {
                f.set(true);
            }
        });
        scroller.vscrollbar().add_controller(grab);
    }
    (follow, switching)
}

/// Show `text` in the shared chat view, at its newest line.
///
/// GtkTextView remembers its scroll position as "first line on screen +
/// offset" and measures a newly set buffer's lines lazily (unmeasured lines
/// count as 0 px). If the vertical adjustment moves after `set_buffer` but
/// before the new buffer's lines are measured, that first line becomes the
/// buffer's *last* line. Measuring the lines above it then makes GTK shift
/// its drawing offset down by their height and ask the adjustment to follow;
/// in a buffer shorter than the page the adjustment is clamped at 0, doesn't
/// change, never tells the view, and the view keeps drawing from the shifted
/// offset: only the newest line, at the top, empty below, nothing to scroll.
///
/// Such a move is easy to get: when the switch runs inside a frame (input
/// delivered in the frame clock's event phase) and the view needs an
/// allocation (every measured new line queues one), GTK's own allocation sets
/// the adjustment from the old buffer's values before measuring; so do our
/// follow handlers, a running scroll animation or a kinetic scroll. Hence:
/// leave the old buffer at its top first (stops its animation; nothing left
/// for GTK to move), stop kinetic scrolling, keep the follow handlers out
/// until GTK has measured the new buffer, and afterwards make the view
/// re-read the adjustment if its drawn offset still disagrees.
pub(super) fn show_buffer(w: &super::Widgets, text: &gtk::TextBuffer, mark: &gtk::TextMark) {
    let adj = w.scroller.vadjustment();
    if w.view.buffer() == *text {
        w.follow.set(true);
        w.view.scroll_to_mark(mark, 0.0, true, 0.0, 1.0);
        return;
    }
    w.follow.set(false);
    adj.set_value(0.0);
    if w.scroller.is_kinetic_scrolling() {
        w.scroller.set_kinetic_scrolling(false);
        w.scroller.set_kinetic_scrolling(true);
    }
    w.switching.set(Some(adj.upper()));
    w.view.set_buffer(Some(text));
    // Open at the newest line, and stay there while GTK measures the
    // backlog.
    w.follow.set(true);
    w.view.scroll_to_mark(mark, 0.0, true, 0.0, 1.0);
    // Runs once GTK's (higher-priority) measuring is done.
    let (view, switching) = (w.view.clone(), w.switching.clone());
    glib::idle_add_local_full(glib::Priority::DEFAULT_IDLE, move || {
        switching.set(None);
        resync_view(&view, &adj);
        glib::ControlFlow::Break
    });
}

/// The view draws from its own offset, which GTK only updates from the
/// adjustment's value-changed signal; if the two disagree (see
/// [`show_buffer`]), have the view re-read the adjustment.
fn resync_view(view: &gtk::TextView, adj: &gtk::Adjustment) {
    let drawn = f64::from(view.visible_rect().y() + view.top_margin());
    if (drawn - adj.value()).abs() > 1.5 {
        adj.emit_by_name::<()>("value-changed", &[]);
    }
}
