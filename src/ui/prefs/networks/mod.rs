//! Preferences → Networks: the list, and one network's settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::config::{Config, IpFamily, Network, SaslMechanism, ServerAddr};

use super::*;

mod groups;
mod overrides;
mod servers;
mod tls;

use groups::*;
use overrides::*;
use servers::*;
use tls::*;

pub(in crate::ui) struct NetCtx {
    pub(in crate::ui::prefs) dialog: adw::PreferencesDialog,
    pub(in crate::ui::prefs) cfg: Cfg,
    pub(in crate::ui::prefs) list: gtk::ListBox,
    pub(in crate::ui::prefs) default_combo: adw::ComboRow,
    /// Network names in the same order as `default_combo`'s entries.
    pub(in crate::ui::prefs) default_names: RefCell<Vec<String>>,
    pub(in crate::ui::prefs) combo_guard: Cell<bool>,
}

pub(in crate::ui) fn networks_page(
    dialog: &adw::PreferencesDialog,
    cfg: &Cfg,
) -> (adw::PreferencesPage, Rc<NetCtx>) {
    let page = page("Networks", "network-server-symbolic");

    let startup = group("Startup", None);
    let default_combo = adw::ComboRow::builder()
        .title("Default network")
        .subtitle("Used for connect on startup and when no network is given")
        .build();
    startup.add(&default_combo);
    startup.add(&switch_row(
        cfg,
        "Connect on startup",
        Some("Connect to the default network when zchat starts (networks can also be set to connect on startup individually)"),
        g!(behavior.autoconnect),
    ));
    page.add(&startup);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let nets = group("Networks", Some("Select a network to edit it"));
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add network")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    // Presets: IRCnet, EFnet, DALnet (also fills in a same-named network
    // that has no servers).
    let presets = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let preset_pop = gtk::Popover::builder().child(&presets).build();
    let preset_btn = gtk::MenuButton::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("view-list-bullet-symbolic")
                .label("Presets")
                .build(),
        )
        .tooltip_text("Add a preset network")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .popover(&preset_pop)
        .build();
    preset_btn.update_property(&[gtk::accessible::Property::Label("Add a preset network")]);
    add.update_property(&[gtk::accessible::Property::Label("Add network")]);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    header.append(&preset_btn);
    header.append(&add);
    nets.set_header_suffix(Some(&header));
    nets.add(&list);
    page.add(&nets);

    let ctx = Rc::new(NetCtx {
        dialog: dialog.clone(),
        cfg: cfg.clone(),
        list,
        default_combo,
        default_names: RefCell::new(Vec::new()),
        combo_guard: Cell::new(false),
    });

    {
        let ctx_c = ctx.clone();
        ctx.default_combo.connect_selected_notify(move |row| {
            if ctx_c.combo_guard.get() {
                return;
            }
            let name = ctx_c
                .default_names
                .borrow()
                .get(row.selected() as usize)
                .cloned();
            if let Some(name) = name {
                ctx_c.cfg.borrow_mut().behavior.default_network = name;
            }
        });
    }

    {
        let ctx_c = ctx.clone();
        add.connect_clicked(move |_| {
            let idx = {
                let mut c = ctx_c.cfg.borrow_mut();
                let mut name = String::from("New network");
                let mut n = 2;
                while c.networks.iter().any(|x| x.name == name) {
                    name = format!("New network {n}");
                    n += 1;
                }
                c.networks.push(Network {
                    name,
                    servers: vec![],
                    autojoin: vec![],
                    ..Network::default()
                });
                c.networks.len() - 1
            };
            rebuild_networks(&ctx_c);
            open_network(&ctx_c, idx);
        });
    }

    for preset in crate::config::preset_networks() {
        let label = match preset.autojoin.as_slice() {
            [] => preset.name.clone(),
            chans => format!("{} — {}", preset.name, chans.join(" ")),
        };
        let b = gtk::Button::builder()
            .label(label)
            .css_classes(["flat"])
            .build();
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            l.set_xalign(0.0);
        }
        let (ctx_c, pop, name) = (ctx.clone(), preset_pop.clone(), preset.name.clone());
        b.connect_clicked(move |_| {
            pop.popdown();
            let idx = ctx_c.cfg.borrow_mut().add_preset(&name);
            rebuild_networks(&ctx_c);
            if let Some(idx) = idx {
                open_network(&ctx_c, idx);
            }
        });
        presets.append(&b);
    }

    rebuild_networks(&ctx);
    (page, ctx)
}

/// Rebuild the network list and the default-network combo from the config.
fn rebuild_networks(ctx: &Rc<NetCtx>) {
    let (nets, default): (Vec<(String, String, bool)>, String) = {
        let c = ctx.cfg.borrow();
        (
            c.networks
                .iter()
                .map(|n| {
                    let sub = match n.servers.split_first() {
                        None => "No servers".to_string(),
                        Some((first, [])) => first.label(),
                        Some((first, rest)) => format!("{} and {} more", first.label(), rest.len()),
                    };
                    (n.name.clone(), sub, n.autoconnect)
                })
                .collect(),
            c.behavior.default_network.clone(),
        )
    };

    ctx.list.remove_all();
    if nets.is_empty() {
        let row = adw::ActionRow::builder()
            .title("No networks")
            .subtitle("Use + to add one")
            .build();
        ctx.list.append(&row);
    }
    for (idx, (name, sub, autoconnect)) in nets.iter().enumerate() {
        let title = if name.is_empty() {
            "(unnamed)"
        } else {
            name.as_str()
        };
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(sub)
            .use_markup(false)
            .activatable(true)
            .build();
        if name.eq_ignore_ascii_case(&default) {
            row.add_prefix(
                &gtk::Image::builder()
                    .icon_name("starred-symbolic")
                    .tooltip_text("Default network")
                    .build(),
            );
        }
        if *autoconnect {
            row.add_suffix(
                &gtk::Image::builder()
                    .icon_name("media-playback-start-symbolic")
                    .tooltip_text("Connects on startup")
                    .css_classes(["accent"])
                    .build(),
            );
        }
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete network")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let ctx = ctx.clone();
            delete.connect_clicked(move |_| confirm_delete(&ctx, idx, false));
        }
        row.add_suffix(&delete);
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let ctx_c = ctx.clone();
        row.connect_activated(move |_| open_network(&ctx_c, idx));
        ctx.list.append(&row);
    }

    // Default-network combo. Keep an unknown configured default as an entry
    // so that opening the dialog never silently changes it.
    let mut names: Vec<String> = nets.iter().map(|(n, _, _)| n.clone()).collect();
    let mut labels: Vec<String> = names.clone();
    let mut selected = names.iter().position(|n| n.eq_ignore_ascii_case(&default));
    if selected.is_none() && !default.is_empty() {
        names.insert(0, default.clone());
        labels.insert(0, format!("{default} (not configured)"));
        selected = Some(0);
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    ctx.combo_guard.set(true);
    *ctx.default_names.borrow_mut() = names;
    ctx.default_combo
        .set_model(Some(&gtk::StringList::new(&label_refs)));
    ctx.default_combo.set_selected(selected.unwrap_or(0) as u32);
    ctx.combo_guard.set(false);
}

fn confirm_delete(ctx: &Rc<NetCtx>, idx: usize, pop: bool) {
    let name = ctx
        .cfg
        .borrow()
        .networks
        .get(idx)
        .map(|n| n.name.clone())
        .unwrap_or_default();
    let ctx_c = ctx.clone();
    confirm(
        &ctx.dialog,
        "Delete network?",
        &format!("“{name}” and all its settings will be removed."),
        "Delete",
        move || {
            {
                let mut c = ctx_c.cfg.borrow_mut();
                if idx < c.networks.len() {
                    c.networks.remove(idx);
                }
            }
            if pop {
                // The subpage's `hidden` handler rebuilds the list.
                ctx_c.dialog.pop_subpage();
            } else {
                rebuild_networks(&ctx_c);
            }
        },
    );
}

/// Push a subpage that edits every field of network `idx`.
pub(in crate::ui) fn open_network(ctx: &Rc<NetCtx>, idx: usize) {
    let cfg = &ctx.cfg;
    let title = cfg
        .borrow()
        .networks
        .get(idx)
        .map(|n| n.name.clone())
        .unwrap_or_default();
    let prefs = adw::PreferencesPage::new();

    // Network
    let general = group("Network", None);
    general.add(&text_row(cfg, "Name", None, nf!(idx, name)));
    general.add(&switch_row(
        cfg,
        "Connect on startup",
        Some("Connect to this network when zchat starts"),
        nf!(idx, autoconnect),
    ));
    prefs.add(&general);

    // Servers (failover list) and the TLS settings that depend on them.
    let servers_group = group(
        "Servers",
        Some("Tried in order; the next one is used when a connection fails"),
    );
    let servers_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    servers_group.add(&servers_list);
    let add_server = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add server")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    servers_group.set_header_suffix(Some(&add_server));
    prefs.add(&servers_group);

    let update_tls = tls_groups(ctx, idx, &prefs);
    let servers = Rc::new(ServersUi {
        cfg: cfg.clone(),
        dialog: ctx.dialog.clone(),
        idx,
        list: servers_list,
        on_change: update_tls,
    });
    servers.rebuild();
    {
        let servers = servers.clone();
        add_server.connect_clicked(move |_| {
            let si = servers.with_servers(|v| {
                v.push(ServerAddr::default());
                v.len() - 1
            });
            servers.rebuild();
            servers.edit(si);
        });
    }

    // Authentication
    let auth = group(
        "Authentication",
        Some("SASL authenticates you before registration"),
    );
    auth.add(&combo_row(
        cfg,
        "SASL mechanism",
        None,
        &SaslMechanism::ALL,
        SaslMechanism::label,
        nf!(idx, sasl),
    ));
    auth.add(&switch_row(
        cfg,
        "Use SCRAM-SHA-256",
        Some("With PLAIN: prove the password without sending it, and check the server knows it (PLAIN is used if the server lacks SCRAM)"),
        nf!(idx, sasl_scram),
    ));
    auth.add(&text_row(cfg, "SASL account", None, nf!(idx, sasl_account)));
    auth.add(&password_row(cfg, "SASL password", nf!(idx, sasl_password)));
    auth.add(&switch_row(
        cfg,
        "Require SASL",
        Some("Disconnect instead of continuing unauthenticated when SASL fails or isn't offered"),
        nf!(idx, sasl_required),
    ));
    prefs.add(&auth);

    // NickServ (for networks without SASL, such as DALnet)
    let ns = group(
        "NickServ",
        Some("Identify after connecting and whenever NickServ asks. Through the bouncer this keeps working while zchat is closed."),
    );
    ns.add(&password_row(
        cfg,
        "NickServ password",
        nf!(idx, nickserv_password),
    ));
    ns.add(&text_row(
        cfg,
        "Service",
        Some("Who gets IDENTIFY: NickServ, or a full address like NickServ@services.dal.net (used on DALnet automatically)"),
        nf!(idx, nickserv_service),
    ));
    ns.add(&text_row(
        cfg,
        "Registered nick",
        Some("Empty: the nick you connect with"),
        nf!(idx, nickserv_nick),
    ));
    ns.add(&switch_row(
        cfg,
        "Take the nick back",
        Some("GHOST (or RELEASE) whoever has your registered nick, then switch to it"),
        nf!(idx, nickserv_reclaim),
    ));
    prefs.add(&ns);

    // Connection
    let conn = group("Connection", None);
    conn.add(&text_row(
        cfg,
        "Bind host",
        Some("Local IPv4/IPv6 address or hostname to connect from (vhost); empty = any"),
        nf!(idx, bind_host),
    ));
    conn.add(&combo_row(
        cfg,
        "IP family",
        None,
        &IpFamily::ALL,
        IpFamily::label,
        nf!(idx, ip_family),
    ));
    conn.add(&spin_row(
        cfg,
        "Connect timeout",
        Some("Seconds"),
        (1.0, 600.0, 1.0),
        nf!(idx, connect_timeout_secs),
    ));
    conn.add(&spin_row(
        cfg,
        "Ping timeout",
        Some("Disconnect after this many silent seconds (pings at half)"),
        (10.0, 3600.0, 10.0),
        nf!(idx, ping_timeout_secs),
    ));
    prefs.add(&conn);

    prefs.add(&proxy_group(cfg, idx));
    prefs.add(&ircv3_group(cfg, idx));

    prefs.add(&encoding_group(cfg, idx));

    // Overrides
    prefs.add(&identity_overrides(cfg, idx));
    let modes = group("User modes", None);
    modes.add(&text_row(
        cfg,
        "User modes",
        Some("Set on yourself after connecting, e.g. +iw"),
        nf!(idx, user_modes),
    ));
    prefs.add(&modes);
    prefs.add(&behavior_overrides(cfg, idx));
    prefs.add(&logging_override(cfg, idx));

    // Channels
    let chans = group("Channels", None);
    chans.add(&list_row(
        cfg,
        "Autojoin",
        Some("Comma-separated; “#chan key” for keyed channels"),
        nf!(idx, autojoin),
    ));
    chans.add(&spin_row(
        cfg,
        "Autojoin delay",
        Some("Seconds to wait after connect commands (lets NickServ/cloaks settle)"),
        (0.0, 300.0, 1.0),
        nf!(idx, autojoin_delay_secs),
    ));
    chans.add(&switch_row(
        cfg,
        "Rejoin on kick",
        None,
        nf!(idx, rejoin_on_kick),
    ));
    prefs.add(&chans);

    // Connect commands
    let cmds = group(
        "Connect commands",
        Some(
            "One per line, run after registering and before autojoin. \
             Raw IRC lines (e.g. PRIVMSG NickServ :IDENTIFY pass) or /commands",
        ),
    );
    cmds.add(&commands_editor(cfg, idx));
    prefs.add(&cmds);

    // Reconnect
    let recon = group("Reconnect", None);
    recon.add(&switch_row(
        cfg,
        "Reconnect automatically",
        None,
        nf!(idx, auto_reconnect),
    ));
    recon.add(&spin_row(
        cfg,
        "Reconnect delay",
        Some("Seconds"),
        (1.0, 3600.0, 1.0),
        nf!(idx, reconnect_delay_secs),
    ));
    recon.add(&spin_row(
        cfg,
        "Max attempts",
        Some("0 = retry forever"),
        (0.0, 1000.0, 1.0),
        nf!(idx, reconnect_max_attempts),
    ));
    prefs.add(&recon);

    // Flood control
    let flood = group(
        "Flood control",
        Some("Limits outgoing lines so the server doesn't kick you"),
    );
    flood.add(&spin_row(
        cfg,
        "Burst",
        Some("Lines sent without delay"),
        (1.0, 100.0, 1.0),
        nf!(idx, flood_burst),
    ));
    flood.add(&spin_row(
        cfg,
        "Interval",
        Some("Milliseconds between lines after the burst"),
        (0.0, 10000.0, 100.0),
        nf!(idx, flood_interval_ms),
    ));
    prefs.add(&flood);

    // Danger zone
    let danger = group("", None);
    let delete = gtk::Button::builder()
        .label("Delete network")
        .halign(gtk::Align::Center)
        .css_classes(["destructive-action", "pill"])
        .build();
    {
        let ctx = ctx.clone();
        delete.connect_clicked(move |_| confirm_delete(&ctx, idx, true));
    }
    danger.add(&delete);
    prefs.add(&danger);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&prefs));
    let sub = adw::NavigationPage::new(&toolbar, if title.is_empty() { "Network" } else { &title });
    {
        let ctx = ctx.clone();
        sub.connect_hidden(move |_| rebuild_networks(&ctx));
    }
    ctx.dialog.push_subpage(&sub);
}
