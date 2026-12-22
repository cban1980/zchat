//! A network's proxy, IRCv3 and encoding settings.

use std::cell::Cell;
use std::rc::Rc;

use crate::config::{Config, ProxyType, COMMON_ENCODINGS, DEFAULT_CAPS};

use super::*;

pub(in crate::ui) fn proxy_group(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let proxy = group("Proxy", None);
    let kind = combo_row(
        cfg,
        "Proxy type",
        None,
        &ProxyType::ALL,
        ProxyType::label,
        nf!(idx, proxy),
    );
    let host = text_row(cfg, "Proxy host", None, nf!(idx, proxy_host));
    let port = spin_row(
        cfg,
        "Proxy port",
        None,
        (1.0, 65535.0, 1.0),
        nf!(idx, proxy_port),
    );
    let user = text_row(
        cfg,
        "Proxy username",
        Some("Empty = no authentication"),
        nf!(idx, proxy_username),
    );
    let pass = password_row(cfg, "Proxy password", nf!(idx, proxy_password));
    let dns = switch_row(
        cfg,
        "Remote DNS",
        Some("SOCKS5: let the proxy resolve names, needed for Tor .onion"),
        nf!(idx, proxy_remote_dns),
    );
    proxy.add(&kind);
    proxy.add(&host);
    proxy.add(&port);
    proxy.add(&user);
    proxy.add(&pass);
    proxy.add(&dns);

    let dependents: [gtk::Widget; 4] = [host, port.upcast(), user, pass.upcast()];
    let update = move |row: &adw::ComboRow| {
        let t = ProxyType::ALL
            .get(row.selected() as usize)
            .copied()
            .unwrap_or_default();
        for w in &dependents {
            w.set_sensitive(t != ProxyType::None);
        }
        dns.set_sensitive(t == ProxyType::Socks5);
    };
    update(&kind);
    kind.connect_selected_notify(update);
    proxy
}

pub(in crate::ui) fn ircv3_group(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let caps = group("IRCv3", None);
    let f = accessor(nf!(idx, ircv3_caps));
    let initial = read(cfg, &f).unwrap_or_default().join(", ");
    let cfg = cfg.clone();
    let make_reset = |editable: &gtk::Editable| -> gtk::Widget {
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text("Reset to defaults")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let editable = editable.clone();
        reset.connect_clicked(move |_| editable.set_text(&DEFAULT_CAPS.join(", ")));
        reset.upcast()
    };
    caps.add(&text_row_raw(
        "Capabilities",
        Some("Comma-separated; requested when offered. sasl is requested automatically when SASL is enabled"),
        &initial,
        move |s| write(&cfg, &f, split_list(&s)),
        Some(&make_reset),
    ));
    caps
}

pub(in crate::ui) fn encoding_group(cfg: &Cfg, idx: usize) -> adw::PreferencesGroup {
    let grp = group("Encoding", Some("UTF-8 is recommended; emoji need UTF-8"));
    let (combo, entry) = encoding_rows(cfg, "Encoding", None, accessor(nf!(idx, encoding)));
    grp.add(&combo);
    grp.add(&entry);
    let (combo, entry) = encoding_rows(
        cfg,
        "Fallback encoding",
        Some("Used for lines that aren't valid UTF-8"),
        accessor(nf!(idx, fallback_encoding)),
    );
    grp.add(&combo);
    grp.add(&entry);
    grp
}

/// An editable encoding chooser: a combo of common encodings plus an
/// "Other encoding label" entry holding the stored value. Picking from the
/// combo fills the entry; typing in the entry selects the matching combo
/// item (or "Other").
fn encoding_rows<A>(
    cfg: &Cfg,
    title: &str,
    hint: Option<&str>,
    f: A,
) -> (adw::ComboRow, adw::EntryRow)
where
    A: Fn(&mut Config) -> Option<&mut String> + 'static,
{
    let other = COMMON_ENCODINGS.len() as u32;
    let position = move |v: &str| {
        COMMON_ENCODINGS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(v.trim()))
            .map(|p| p as u32)
            .unwrap_or(other)
    };
    let mut labels: Vec<&str> = COMMON_ENCODINGS.to_vec();
    labels.push("Other…");
    let initial = read(cfg, &f).unwrap_or_default();
    let combo = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .selected(position(&initial))
        .enable_search(true)
        .build();
    if let Some(h) = hint {
        combo.set_subtitle(&esc(h));
    }
    let entry = adw::EntryRow::builder()
        .title(format!("{title}: other encoding label"))
        .text(initial)
        .build();
    let guard = Rc::new(Cell::new(false));
    {
        let entry = entry.clone();
        let guard = guard.clone();
        combo.connect_selected_notify(move |c| {
            if guard.get() {
                return;
            }
            if let Some(e) = COMMON_ENCODINGS.get(c.selected() as usize) {
                guard.set(true);
                entry.set_text(e);
                guard.set(false);
            }
        });
    }
    {
        let cfg = cfg.clone();
        let combo = combo.clone();
        let entry_guard = guard;
        entry.connect_changed(move |e| {
            let text = e.text().trim().to_string();
            let pos = position(&text);
            write(&cfg, &f, text);
            if !entry_guard.get() {
                entry_guard.set(true);
                combo.set_selected(pos);
                entry_guard.set(false);
            }
        });
    }
    (combo, entry)
}
