//! The UI side of the scripting bridge: answers Ruby's state queries and
//! performs the actions scripts ask for (see `crate::scripting::Host`).

use std::rc::{Rc, Weak};

use gtk::{gdk, gio, glib, prelude::*};

use super::window::{
    close_buffer, ensure_buffer, open_query, open_url, strip_prefix, switch_to, BufKind, Shared,
    State, GLOBAL, STATUS,
};
use crate::automation::{is_highlight, is_ignored};
use crate::event::NetId;
use crate::scripting::{BufferInfo, Focus, Host, HostAction, NetInfo, UserInfo};

pub(super) struct UiHost {
    state: Weak<std::cell::RefCell<State>>,
    engine: Weak<std::cell::RefCell<Option<crate::scripting::ScriptEngine>>>,
}

/// Install the host for `state` (call before loading scripts).
pub(super) fn install(state: &Shared, engine: &super::window::Engine) {
    crate::scripting::set_host(Box::new(UiHost {
        state: Rc::downgrade(state),
        engine: Rc::downgrade(engine),
    }));
}

impl UiHost {
    /// Read the state, or give `default` if it's gone or mutably borrowed.
    fn read<T>(&self, default: T, f: impl FnOnce(&State) -> T) -> T {
        let Some(s) = self.state.upgrade() else {
            return default;
        };
        let Ok(st) = s.try_borrow() else {
            return default;
        };
        f(&st)
    }
}

fn kind_name(k: BufKind) -> &'static str {
    match k {
        BufKind::Status => "status",
        BufKind::Channel => "channel",
        BufKind::Query => "query",
    }
}

impl Host for UiHost {
    fn focus(&self) -> Option<Focus> {
        self.read(None, |st| {
            let b = st.cur()?;
            Some(Focus {
                net: b.net,
                network: st.net_name(b.net),
                buffer: b.name.clone(),
                nick: st.nick(b.net),
            })
        })
    }

    fn buffers(&self) -> Vec<BufferInfo> {
        self.read(Vec::new(), |st| {
            let mut v: Vec<(u64, BufferInfo)> = st
                .buffers
                .iter()
                .map(|(k, b)| {
                    (
                        b.order,
                        BufferInfo {
                            net: b.net,
                            network: st.net_name(b.net),
                            name: b.name.clone(),
                            kind: kind_name(b.kind),
                            topic: b.topic.clone(),
                            modes: b.modes.clone(),
                            unread: b.unread,
                            highlights: b.highlights,
                            current: *k == st.current,
                            joined: b.joined,
                            users: b.users.len(),
                        },
                    )
                })
                .collect();
            v.sort_by_key(|(o, b)| (b.net, *o));
            v.into_iter().map(|(_, b)| b).collect()
        })
    }

    fn users(&self, net: NetId, channel: &str) -> Vec<UserInfo> {
        self.read(Vec::new(), |st| {
            let Some(b) = st.buffer(net, channel) else {
                return Vec::new();
            };
            let hosts = st.nets.get(&net).map(|n| &n.hosts);
            b.users
                .iter()
                .map(|(lc, u)| {
                    let nick = strip_prefix(net, u);
                    UserInfo {
                        nick: nick.to_string(),
                        prefix: u[..u.len() - nick.len()].to_string(),
                        host: hosts.and_then(|h| h.get(lc)).cloned().unwrap_or_default(),
                    }
                })
                .collect()
        })
    }

    fn networks(&self) -> Vec<NetInfo> {
        self.read(Vec::new(), |st| {
            let mut v: Vec<NetInfo> = st
                .nets
                .iter()
                .map(|(id, n)| NetInfo {
                    id: *id,
                    name: n.name.clone(),
                    nick: n.nick.clone(),
                    connected: n.connected,
                    away: n.away,
                    usermodes: n.usermodes.clone(),
                })
                .collect();
            v.sort_by_key(|n| n.id);
            v
        })
    }

    fn is_highlight(&self, net: NetId, from: &str, text: &str) -> bool {
        self.read(false, |st| {
            is_highlight(&st.behavior(net), &st.nick(net), from, text)
        })
    }

    fn is_ignored(&self, net: NetId, nick: &str, mask: &str) -> bool {
        self.read(false, |st| is_ignored(&st.behavior(net), nick, mask))
    }

    fn act(&self, action: HostAction) {
        let weak = self.state.clone();
        let engine = self.engine.clone();
        // Never run UI code inside a Ruby call: whoever called Ruby may hold
        // a borrow of the state.
        glib::idle_add_local_once(move || {
            let Some(state) = weak.upgrade() else { return };
            if let HostAction::ScriptSettings(name) = &action {
                if let Some(engine) = engine.upgrade() {
                    super::scripts_ui::present_at(&state, &engine, Some(name));
                }
                return;
            }
            run(&state, action);
        });
    }
}

fn buffer_name(name: &str) -> &str {
    if name.is_empty() {
        STATUS
    } else {
        name
    }
}

fn run(state: &Shared, action: HostAction) {
    match action {
        HostAction::SwitchTo { net, name } => {
            let exists = state.borrow().buffer(net, buffer_name(&name)).is_some();
            if exists {
                switch_to(state, net, buffer_name(&name));
            }
        }
        HostAction::OpenQuery { net, nick } => {
            if net != GLOBAL && !nick.is_empty() {
                open_query(state, net, &nick);
                switch_to(state, net, &nick);
            }
        }
        HostAction::CreateBuffer { name } => {
            if state.borrow().buffer(GLOBAL, &name).is_none() {
                ensure_buffer(state, GLOBAL, &name, BufKind::Query);
            }
        }
        HostAction::CloseBuffer { net, name } => close_buffer(state, net, &name),
        HostAction::ClearBuffer { net, name } => {
            if let Some(b) = state.borrow().buffer(net, buffer_name(&name)) {
                b.text.set_text("");
            }
        }
        HostAction::Notify { title, body } => {
            let st = state.borrow();
            #[cfg(windows)]
            if let Some(tray) = &st.tray {
                tray.notify(&title, &crate::format::strip(&body), None);
                return;
            }
            let n = gio::Notification::new(&title);
            n.set_body(Some(&crate::format::strip(&body)));
            n.set_icon(&gio::ThemedIcon::new("io.github.cban1980.zchat"));
            st.app.send_notification(None, &n);
        }
        HostAction::Clipboard(text) => {
            if let Some(d) = gdk::Display::default() {
                d.clipboard().set_text(&text);
            }
        }
        HostAction::OpenUrl(url) => open_url(state, &url),
        HostAction::RefreshStatus => super::layout::update_status(state),
        HostAction::PreviewSites(sites) => {
            for wrong in crate::preview::sites::set(&sites) {
                crate::scripting::log("error", "zchat", &wrong);
            }
        }
        HostAction::ScriptSettings(_) => {} // needs the engine: see act()
        HostAction::Popup {
            net,
            buffer,
            id,
            title,
            text,
        } => super::window::popup::show(state, net, buffer_name(&buffer), &id, &title, &text),
        HostAction::PopupClose(id) => super::window::popup::close_id(state, &id),
    }
}
