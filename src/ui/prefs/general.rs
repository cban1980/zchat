//! Preferences → General.

use crate::config::Config;

use super::*;

pub(in crate::ui) fn general_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("General", "avatar-default-symbolic");

    let id = group(
        "Identity",
        Some("Used on every network unless the network overrides it"),
    );
    id.add(&text_row(cfg, "Nickname", None, g!(identity.nick)));
    id.add(&list_row(
        cfg,
        "Alternative nicknames",
        Some("Comma-separated; tried in order if your nick is taken"),
        g!(identity.alt_nicks),
    ));
    id.add(&text_row(
        cfg,
        "Username",
        Some("The ident sent in USER"),
        g!(identity.username),
    ));
    id.add(&text_row(
        cfg,
        "Real name",
        Some("The gecos field shown in WHOIS"),
        g!(identity.realname),
    ));
    page.add(&id);

    let msgs = group("Messages", None);
    msgs.add(&text_row(
        cfg,
        "Quit message",
        None,
        g!(identity.quit_message),
    ));
    msgs.add(&text_row(
        cfg,
        "Part message",
        Some("Empty = no message"),
        g!(identity.part_message),
    ));
    msgs.add(&text_row(
        cfg,
        "Away message",
        None,
        g!(identity.away_message),
    ));
    page.add(&msgs);

    page
}
