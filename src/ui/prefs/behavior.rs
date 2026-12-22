//! Preferences → Behavior.

use crate::config::Config;

use super::*;

pub(in crate::ui) fn behavior_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Behavior", "preferences-other-symbolic");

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
    page.add(&msgs);

    let ignore = group("Ignore", None);
    ignore.add(&list_row(
        cfg,
        "Ignore list",
        Some("Comma-separated nicks or nick!user@host globs; their messages are hidden"),
        g!(behavior.ignore),
    ));
    page.add(&ignore);

    let away = group("Away", None);
    away.add(&spin_row(
        cfg,
        "Auto-away after",
        Some("Idle minutes before marking you away (0 = off)"),
        (0.0, 1440.0, 1.0),
        g!(behavior.auto_away_minutes),
    ));
    page.add(&away);

    let servers = group("Servers", None);
    servers.add(&switch_row(
        cfg,
        "Save ad-hoc servers",
        Some("Add servers connected with /server <host> to the network list"),
        g!(behavior.save_adhoc_servers),
    ));
    page.add(&servers);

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
    page.add(&ctcp);

    page
}
