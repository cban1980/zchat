//! Preferences → Appearance.

use std::cell::RefCell;
use std::rc::Rc;

use crate::config::{Colors, Config};

use super::*;

pub(in crate::ui) fn appearance_page(
    dialog: &adw::PreferencesDialog,
    cfg: &Cfg,
) -> adw::PreferencesPage {
    let page = page("Appearance", "applications-graphics-symbolic");

    crate::ui::prefs::theme::add_groups(&page, dialog, cfg);

    // Colors
    let refreshers: Refreshers = Rc::new(RefCell::new(Vec::new()));
    let colors = group(
        "Colors",
        Some("Any CSS color; rows with a clear button can follow the theme"),
    );
    let rows: [(
        &str,
        Option<&str>,
        bool,
        fn(&mut Config) -> Option<&mut String>,
    ); 21] = [
        ("Background", None, true, |c| {
            Some(&mut c.appearance.colors.background)
        }),
        ("Foreground", None, true, |c| {
            Some(&mut c.appearance.colors.foreground)
        }),
        ("Timestamp", None, false, |c| {
            Some(&mut c.appearance.colors.timestamp)
        }),
        ("System messages", None, false, |c| {
            Some(&mut c.appearance.colors.system)
        }),
        ("Errors", None, false, |c| {
            Some(&mut c.appearance.colors.error)
        }),
        (
            "Events",
            Some("Joins, parts, quits, nick changes, topic"),
            false,
            |c| Some(&mut c.appearance.colors.event),
        ),
        ("Notices", None, false, |c| {
            Some(&mut c.appearance.colors.notice)
        }),
        ("Actions (/me)", None, false, |c| {
            Some(&mut c.appearance.colors.action)
        }),
        ("Script output", None, false, |c| {
            Some(&mut c.appearance.colors.script)
        }),
        ("Own messages", None, true, |c| {
            Some(&mut c.appearance.colors.own_message)
        }),
        ("Highlight background", None, false, |c| {
            Some(&mut c.appearance.colors.highlight_background)
        }),
        ("Highlight text", None, true, |c| {
            Some(&mut c.appearance.colors.highlight_foreground)
        }),
        ("Links", None, false, |c| {
            Some(&mut c.appearance.colors.link)
        }),
        (
            "Unread buffer",
            Some("Sidebar entry with unread messages"),
            true,
            |c| Some(&mut c.appearance.colors.unread),
        ),
        (
            "Highlighted buffer",
            Some("Sidebar entry with a highlight"),
            true,
            |c| Some(&mut c.appearance.colors.unread_highlight),
        ),
        (
            "Activity: low",
            Some("Joins, parts and other events (WeeChat style lists)"),
            false,
            |c| Some(&mut c.appearance.colors.hotlist_low),
        ),
        ("Activity: messages", None, false, |c| {
            Some(&mut c.appearance.colors.hotlist_message)
        }),
        ("Activity: private", None, false, |c| {
            Some(&mut c.appearance.colors.hotlist_private)
        }),
        ("Activity: highlight", None, false, |c| {
            Some(&mut c.appearance.colors.hotlist_highlight)
        }),
        ("Status bar background", None, true, |c| {
            Some(&mut c.appearance.colors.bar_background)
        }),
        ("Status bar text", None, true, |c| {
            Some(&mut c.appearance.colors.bar_foreground)
        }),
    ];
    for (title, hint, allow_empty, f) in rows {
        colors.add(&color_row(cfg, title, hint, allow_empty, &refreshers, f));
    }
    page.add(&colors);

    // Nick palette
    let nick_fb = palette_flowbox();
    let nicks = group(
        "Nick colors",
        Some("Each nick gets a color from this palette"),
    );
    let nick_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add color")
        .css_classes(["flat"])
        .build();
    let remove = gtk::Button::builder()
        .icon_name("list-remove-symbolic")
        .tooltip_text("Remove last color")
        .css_classes(["flat"])
        .build();
    nick_buttons.append(&remove);
    nick_buttons.append(&add);
    nicks.set_header_suffix(Some(&nick_buttons));
    {
        let cfg = cfg.clone();
        let fb = nick_fb.clone();
        add.connect_clicked(move |_| {
            {
                let mut c = cfg.borrow_mut();
                let defaults = theme_palette(Palette::Nicks);
                let nicks = palette_vec(&mut c, Palette::Nicks);
                let next = defaults
                    .get(nicks.len() % defaults.len().max(1))
                    .cloned()
                    .unwrap_or_else(|| "#888888".into());
                nicks.push(next);
            }
            rebuild_palette(&fb, &cfg, Palette::Nicks);
        });
    }
    {
        let cfg = cfg.clone();
        let fb = nick_fb.clone();
        remove.connect_clicked(move |_| {
            let changed = {
                let mut c = cfg.borrow_mut();
                // Keep at least one color so nick coloring has something to use.
                let nicks = palette_vec(&mut c, Palette::Nicks);
                nicks.len() > 1 && nicks.pop().is_some()
            };
            if changed {
                rebuild_palette(&fb, &cfg, Palette::Nicks);
            }
        });
    }
    rebuild_palette(&nick_fb, cfg, Palette::Nicks);
    nicks.add(&nick_fb);
    page.add(&nicks);

    // mIRC palette
    let mirc_fb = palette_flowbox();
    let mirc = group(
        "mIRC colors",
        Some("Colors 0–15 used for \\x03 color codes"),
    );
    rebuild_palette(&mirc_fb, cfg, Palette::Mirc);
    mirc.add(&mirc_fb);
    page.add(&mirc);

    // Reset
    let reset_group = group("", None);
    let reset_row = adw::ActionRow::builder()
        .title("Reset colors to theme")
        .subtitle("Clears your color overrides so every color, the nick palette and the mIRC palette follow the theme")
        .build();
    let reset = gtk::Button::builder()
        .label("Reset")
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .build();
    reset_row.add_suffix(&reset);
    reset_group.add(&reset_row);
    page.add(&reset_group);
    {
        let dialog = dialog.clone();
        let cfg = cfg.clone();
        reset.connect_clicked(move |_| {
            let cfg = cfg.clone();
            let refreshers = refreshers.clone();
            let nick_fb = nick_fb.clone();
            let mirc_fb = mirc_fb.clone();
            confirm(
                &dialog,
                "Reset colors?",
                "Your color overrides will be removed; everything follows the selected theme.",
                "Reset",
                move || {
                    cfg.borrow_mut().appearance.colors = Colors::default();
                    for refresh in refreshers.borrow().iter() {
                        refresh();
                    }
                    rebuild_palette(&nick_fb, &cfg, Palette::Nicks);
                    rebuild_palette(&mirc_fb, &cfg, Palette::Mirc);
                },
            );
        });
    }

    page
}
