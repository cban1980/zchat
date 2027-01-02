//! Desktop notifications, the tray icon and its status.

use gtk::{gdk, gio, glib};

use crate::config::Behavior;
use crate::event::NetId;
use crate::format;
use crate::interface::NotifyLevel;
use crate::tray::{TrayAction, TrayHandle, TrayState};

use super::*;

/// Beep / sound / desktop notification for a highlight or private message
/// in `buffer`. Muted buffers stay silent; nothing fires for the buffer you
/// are looking at.
pub(in crate::ui) fn notify(
    state: &Shared,
    bh: &Behavior,
    buffer: (NetId, &str),
    title: &str,
    body: &str,
    private: bool,
) {
    let st = state.borrow();
    if st.replay_ts.is_some()
        || crate::ui::activity::level(&st, buffer.0, buffer.1) == NotifyLevel::Mute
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
    crate::ui::activity::play_sound(&st.config.interface);
    let wanted = if private {
        bh.notify_on_private
    } else {
        bh.notify_on_highlight
    };
    if !wanted || (focused && !st.config.interface.notify_when_focused) {
        return;
    }
    #[cfg(windows)]
    if let Some(tray) = &st.tray {
        let body = if st.config.interface.notify_show_text {
            format::strip(body)
        } else {
            String::new()
        };
        tray.notify(&format::strip(title), &body, Some(bkey(buffer.0, buffer.1)));
        return;
    }
    // Plain text: some notification daemons render body markup, and the
    // text comes from other IRC users.
    let n = gio::Notification::new(&crate::ui::esc(&format::strip(title)));
    if st.config.interface.notify_show_text {
        n.set_body(Some(&crate::ui::esc(&format::strip(body))));
    }
    n.set_icon(&gio::ThemedIcon::new("io.github.cban1980.zchat"));
    // Clicking the notification opens that buffer.
    n.set_default_action_and_target_value(
        "app.open-buffer",
        Some(&bkey(buffer.0, buffer.1).to_variant()),
    );
    st.app.send_notification(Some("zchat-message"), &n);
}

pub(in crate::ui) fn start_tray(state: &Shared, engine: &Engine) {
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
                #[cfg(windows)]
                TrayAction::OpenBuffer(k) => {
                    window.present();
                    switch_to_key(&state, &k);
                }
            }
            update_tray(&state);
        }
    });
}

pub(in crate::ui) fn update_tray(state: &Shared) {
    let Ok(mut st) = state.try_borrow_mut() else {
        return;
    };
    update_title(&st);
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
    // The status file is for bars without tray support: written either way.
    crate::tray::write_status_file(&ts);
    if let Some(tray) = &st.tray {
        tray.update(ts.clone());
    }
    st.last_tray = Some(ts);
}
