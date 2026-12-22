//! A network's server list (ordered, editable).

use std::rc::Rc;

use gtk::glib;

use crate::config::{Config, ServerAddr};

use super::*;

/// The ordered server (failover) list of one network.
pub(in crate::ui) struct ServersUi {
    pub(in crate::ui::prefs) cfg: Cfg,
    pub(in crate::ui::prefs) dialog: adw::PreferencesDialog,
    pub(in crate::ui::prefs) idx: usize,
    pub(in crate::ui::prefs) list: gtk::ListBox,
    /// Called after every change (refreshes TLS group sensitivity).
    pub(in crate::ui::prefs) on_change: Rc<dyn Fn()>,
}

/// Accessor for field `$f` of server `$si` of network `$idx`.
macro_rules! sf {
    ($idx:ident, $si:ident, $f:ident) => {
        move |c: &mut Config| {
            c.networks
                .get_mut($idx)
                .and_then(|n| n.servers.get_mut($si))
                .map(|s| &mut s.$f)
        }
    };
}

impl ServersUi {
    pub(in crate::ui) fn with_servers<R>(&self, f: impl FnOnce(&mut Vec<ServerAddr>) -> R) -> R {
        let mut c = self.cfg.borrow_mut();
        match c.networks.get_mut(self.idx) {
            Some(n) => f(&mut n.servers),
            None => f(&mut Vec::new()),
        }
    }

    pub(in crate::ui) fn rebuild(self: &Rc<Self>) {
        let servers = self.with_servers(|v| v.clone());
        self.list.remove_all();
        if servers.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No servers")
                    .subtitle("Use + to add one")
                    .build(),
            );
        }
        let last = servers.len().saturating_sub(1);
        for (si, server) in servers.iter().enumerate() {
            let title = if server.host.is_empty() {
                format!("(no host):{}", server.port)
            } else {
                server.label()
            };
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(if si == 0 {
                    "Primary".to_string()
                } else {
                    format!("Fallback {si}")
                })
                .use_markup(false)
                .activatable(true)
                .build();
            if server.tls {
                row.add_prefix(&gtk::Image::from_icon_name("channel-secure-symbolic"));
            } else {
                row.add_prefix(&gtk::Image::from_icon_name("channel-insecure-symbolic"));
            }
            let button = |icon: &str, tip: &str| {
                gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build()
            };
            let up = button("go-up-symbolic", "Move up");
            up.set_sensitive(si > 0);
            let down = button("go-down-symbolic", "Move down");
            down.set_sensitive(si < last);
            let edit = button("document-edit-symbolic", "Edit server");
            let delete = button("user-trash-symbolic", "Remove server");
            {
                let me = self.clone();
                up.connect_clicked(move |_| me.swap(si, si.wrapping_sub(1)));
            }
            {
                let me = self.clone();
                down.connect_clicked(move |_| me.swap(si, si + 1));
            }
            {
                let me = self.clone();
                edit.connect_clicked(move |_| me.edit(si));
            }
            {
                let me = self.clone();
                delete.connect_clicked(move |_| {
                    me.with_servers(|v| {
                        if si < v.len() {
                            v.remove(si);
                        }
                    });
                    me.schedule_rebuild();
                });
            }
            {
                let me = self.clone();
                row.connect_activated(move |_| me.edit(si));
            }
            row.add_suffix(&up);
            row.add_suffix(&down);
            row.add_suffix(&edit);
            row.add_suffix(&delete);
            self.list.append(&row);
        }
        (self.on_change)();
    }

    /// Rebuild after the current signal returns (the clicked row is destroyed).
    fn schedule_rebuild(self: &Rc<Self>) {
        let me = self.clone();
        glib::idle_add_local_once(move || me.rebuild());
    }

    fn swap(self: &Rc<Self>, a: usize, b: usize) {
        let moved = self.with_servers(|v| {
            let ok = a < v.len() && b < v.len();
            if ok {
                v.swap(a, b);
            }
            ok
        });
        if moved {
            self.schedule_rebuild();
        }
    }

    /// Push a subpage that edits server `si`.
    pub(in crate::ui) fn edit(self: &Rc<Self>, si: usize) {
        let idx = self.idx;
        let cfg = &self.cfg;
        let prefs = adw::PreferencesPage::new();
        let grp = group("Server", None);
        grp.add(&text_row(
            cfg,
            "Host",
            Some("Hostname, IPv4 or IPv6 address"),
            sf!(idx, si, host),
        ));
        let port = spin_row(cfg, "Port", None, (1.0, 65535.0, 1.0), sf!(idx, si, port));
        let tls = switch_row(
            cfg,
            "Use TLS",
            Some("Encrypt the connection (usually port 6697)"),
            sf!(idx, si, tls),
        );
        {
            // Switch between the conventional plaintext and TLS ports.
            let port = port.clone();
            tls.connect_active_notify(move |t| {
                let p = port.value() as u16;
                if t.is_active() && p == 6667 {
                    port.set_value(6697.0);
                } else if !t.is_active() && p == 6697 {
                    port.set_value(6667.0);
                }
            });
        }
        grp.add(&port);
        grp.add(&tls);
        grp.add(&password_row(
            cfg,
            "Server password (PASS)",
            sf!(idx, si, password),
        ));
        prefs.add(&grp);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&prefs));
        let sub = adw::NavigationPage::new(&toolbar, "Server");
        let me = self.clone();
        sub.connect_hidden(move |_| me.rebuild());
        self.dialog.push_subpage(&sub);
    }
}
