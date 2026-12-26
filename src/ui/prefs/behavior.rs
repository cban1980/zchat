//! Preferences → Behavior.

use crate::config::Config;

use super::*;

pub(in crate::ui) fn behavior_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Behavior", "preferences-other-symbolic");

    page.add(&messages_group(cfg));

    page.add(&super::snotices::buffer_group(cfg));
    page.add(&super::snotices::filters_group(cfg));

    page.add(&ignore_group(cfg));

    page.add(&super::links::links_group(cfg));

    page.add(&away_group(cfg));

    page.add(&servers_group(cfg));
    page.add(&identd_group(cfg));

    page.add(&ctcp_group(cfg));

    page
}

fn messages_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let msgs = group("Messages", None);
    msgs.add(&switch_row(
        cfg,
        "Server notices to status buffer",
        Some("Otherwise they appear in the current buffer"),
        g!(behavior.server_notices_to_status),
    ));
    msgs.add(&switch_row(
        cfg,
        "Open query on private message",
        Some("Open a buffer when someone messages you privately"),
        g!(behavior.open_query_on_privmsg),
    ));
    msgs
}

fn ignore_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let ignore = group("Ignore", None);
    ignore.add(&list_row(
        cfg,
        "Ignore list",
        Some("Comma-separated nicks or nick!user@host globs; their messages are hidden"),
        g!(behavior.ignore),
    ));
    ignore
}

fn away_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let away = group("Away", None);
    away.add(&spin_row(
        cfg,
        "Auto-away after",
        Some("Idle minutes before marking you away (0 = off)"),
        (0.0, 1440.0, 1.0),
        g!(behavior.auto_away_minutes),
    ));
    away
}

fn servers_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let servers = group("Servers", None);
    servers.add(&switch_row(
        cfg,
        "Save ad-hoc servers",
        Some("Add servers connected with /server <host> to the network list"),
        g!(behavior.save_adhoc_servers),
    ));
    servers
}

fn identd_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let g = group(
        "Ident server",
        Some("Answers IRC servers' ident queries for zchat's own connections, so you show up as “user” instead of “~user”. In bouncer mode the bouncer answers instead. Changes take effect after restarting zchat."),
    );
    let on = switch_row(
        cfg,
        "Built-in identd",
        Some("Port 113 needs permission on Linux; zchat says how if it can't open it"),
        g!(identd.enabled),
    );
    g.add(&on);
    let port = spin_row(
        cfg,
        "Port",
        Some("113, or a higher port that your firewall redirects 113 to"),
        (1.0, 65535.0, 1.0),
        g!(identd.port),
    );
    on.bind_property("active", &port, "sensitive")
        .sync_create()
        .build();
    g.add(&port);
    g
}

fn ctcp_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let ctcp = group("CTCP", None);
    ctcp.add(&switch_row(
        cfg,
        "Reply to CTCP requests",
        None,
        g!(behavior.reply_to_ctcp),
    ));
    ctcp.add(&text_row(
        cfg,
        "VERSION reply",
        Some("Empty = zchat's default version string"),
        g!(behavior.ctcp_version_reply),
    ));
    ctcp
}
