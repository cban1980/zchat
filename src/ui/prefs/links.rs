//! Preferences → Behavior → Links: open links to chosen sites with an app.

use std::rc::Rc;

use gtk::glib;

use crate::config::{Config, LinkHandler};

use super::*;

pub(in crate::ui) fn links_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let grp = group(
        "Links",
        Some(
            "Open links to these sites with an app instead of the browser; the first \
             match wins. Site: a host (its subdomains too), optionally with a path, \
             e.g. youtube.com or open.spotify.com/track. Command: {url} is the link, \
             {spotify_uri} a Spotify link as spotify:track:…; without either the link \
             is added at the end. Right-click a link → Open in Browser to skip this.",
        ),
    );
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    grp.add(&list);
    let ui = Rc::new(LinksUi {
        cfg: cfg.clone(),
        list,
    });

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add a site")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let ui = ui.clone();
        add.connect_clicked(move |_| {
            ui.push(LinkHandler::default());
        });
    }
    // Ready-made handlers.
    let presets_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let popover = gtk::Popover::builder().child(&presets_box).build();
    for (label, handler) in crate::links::presets() {
        let b = gtk::Button::builder()
            .label(label)
            .css_classes(["flat"])
            .build();
        let ui = ui.clone();
        let popover = popover.clone();
        b.connect_clicked(move |_| {
            popover.popdown();
            ui.push(handler.clone());
        });
        presets_box.append(&b);
    }
    let presets = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Add a ready-made site")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .popover(&popover)
        .build();
    buttons.append(&add);
    buttons.append(&presets);
    grp.set_header_suffix(Some(&buttons));

    ui.rebuild();
    grp
}

pub(in crate::ui) fn previews_group(cfg: &Cfg) -> adw::PreferencesGroup {
    use crate::config::LinkPreviews;
    let grp = group(
        "Link Previews",
        Some(
            "Show linked images, YouTube videos and Spotify music under the message; scripts can \
             add more sites. Fetching a preview shows your IP address to the site, also in bouncer mode, and \
             anyone can post a link: with Automatic, a message is enough. A \
             network's proxy is used if it has one.",
        ),
    );
    grp.add(&combo_row(
        cfg,
        "Previews",
        None,
        &[LinkPreviews::Off, LinkPreviews::Click, LinkPreviews::Auto],
        |p| match p {
            LinkPreviews::Off => "Off",
            LinkPreviews::Click => "When clicked",
            LinkPreviews::Auto => "Automatic",
        },
        g!(behavior.link_previews),
    ));
    grp
}

struct LinksUi {
    cfg: Cfg,
    list: gtk::ListBox,
}

fn handler_field<T: 'static>(
    i: usize,
    get: fn(&mut LinkHandler) -> &mut T,
) -> impl Fn(&mut Config) -> Option<&mut T> + 'static {
    move |c: &mut Config| c.behavior.link_handlers.get_mut(i).map(get)
}

impl LinksUi {
    fn push(self: &Rc<Self>, h: LinkHandler) {
        let fresh = h.pattern.is_empty();
        self.cfg.borrow_mut().behavior.link_handlers.push(h);
        self.rebuild();
        if fresh {
            // Open the new, empty row for editing.
            if let Some(row) = self.list.last_child().and_downcast::<adw::ExpanderRow>() {
                row.set_expanded(true);
            }
        }
    }

    fn rebuild(self: &Rc<Self>) {
        crate::ui::clear_rows(&self.list);
        let handlers = self.cfg.borrow().behavior.link_handlers.clone();
        if handlers.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No sites")
                    .subtitle("All links open in the browser. Add one with + or ⋯")
                    .build(),
            );
        }
        for (i, h) in handlers.iter().enumerate() {
            let row = adw::ExpanderRow::builder()
                .title(esc(&title(&h.pattern)))
                .subtitle(esc(&h.command))
                .build();

            let on = gtk::Switch::builder()
                .active(h.enabled)
                .valign(gtk::Align::Center)
                .tooltip_text("Use this handler")
                .build();
            {
                let cfg = self.cfg.clone();
                on.connect_active_notify(move |s| {
                    write(&cfg, &handler_field(i, |h| &mut h.enabled), s.is_active());
                });
            }
            let delete = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Remove")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            {
                let me = self.clone();
                delete.connect_clicked(move |_| {
                    {
                        let mut c = me.cfg.borrow_mut();
                        if i < c.behavior.link_handlers.len() {
                            c.behavior.link_handlers.remove(i);
                        }
                    }
                    // The clicked row goes away with the rebuild.
                    let me = me.clone();
                    glib::idle_add_local_once(move || me.rebuild());
                });
            }
            row.add_suffix(&on);
            row.add_suffix(&delete);

            let site = text_row(
                &self.cfg,
                "Site",
                None,
                handler_field(i, |h| &mut h.pattern),
            );
            if let Ok(e) = site.clone().downcast::<adw::EntryRow>() {
                let row = row.clone();
                e.connect_changed(move |e| row.set_title(&esc(&title(&e.text()))));
            }
            let command = text_row(
                &self.cfg,
                "Command",
                None,
                handler_field(i, |h| &mut h.command),
            );
            if let Ok(e) = command.clone().downcast::<adw::EntryRow>() {
                let row = row.clone();
                e.connect_changed(move |e| row.set_subtitle(&esc(&e.text())));
            }
            row.add_row(&site);
            row.add_row(&command);
            self.list.append(&row);
        }
    }
}

fn title(pattern: &str) -> String {
    if pattern.trim().is_empty() {
        "New site".into()
    } else {
        pattern.trim().to_string()
    }
}
