//! Preferences → Menus: the right-click menu editor.

use std::rc::Rc;

use gtk::glib;

use crate::config::{Config, MenuItem, Menus};

use super::*;

/// Which right-click menu a group edits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Nick,
    Channel,
    Query,
    Network,
    Url,
    Text,
}

impl MenuKind {
    const ALL: [MenuKind; 6] = [
        MenuKind::Nick,
        MenuKind::Channel,
        MenuKind::Query,
        MenuKind::Network,
        MenuKind::Url,
        MenuKind::Text,
    ];

    fn title(self) -> &'static str {
        match self {
            MenuKind::Nick => "Nicks",
            MenuKind::Channel => "Channels",
            MenuKind::Query => "Queries",
            MenuKind::Network => "Networks",
            MenuKind::Url => "Links",
            MenuKind::Text => "Selected text",
        }
    }

    fn description(self) -> &'static str {
        match self {
            MenuKind::Nick => "User list and nicks in the chat view",
            MenuKind::Channel => "Channel buffers in the sidebar and channel names in chat",
            MenuKind::Query => "Private message buffers in the sidebar",
            MenuKind::Network => "A network's status buffer in the sidebar",
            MenuKind::Url => "Links in the chat view",
            MenuKind::Text => "Text selected in the chat view",
        }
    }

    fn items(self, m: &mut Menus) -> &mut Vec<MenuItem> {
        match self {
            MenuKind::Nick => &mut m.nick,
            MenuKind::Channel => &mut m.channel,
            MenuKind::Query => &mut m.query,
            MenuKind::Network => &mut m.network,
            MenuKind::Url => &mut m.url,
            MenuKind::Text => &mut m.text,
        }
    }
}

pub(in crate::ui) fn menus_page(
    dialog: &adw::PreferencesDialog,
    cfg: &Cfg,
) -> adw::PreferencesPage {
    let page = page("Menus", "open-menu-symbolic");

    let help = group("Right-click menus", None);
    let text = gtk::Label::builder()
        .use_markup(true)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .label(
            "Each item runs a zchat command line. Placeholders: \
             <tt>%n</tt> nick, <tt>%c</tt> channel, <tt>%b</tt> buffer, <tt>%N</tt> network, \
             <tt>%u</tt> link, <tt>%t</tt> selected text, <tt>%m</tt> your nick, <tt>%%</tt> a literal %.\n\
             Put several commands on separate lines. A “/” in the label makes a submenu \
             (<tt>Operator/Give Op</tt>); a label of <tt>-</tt> is a separator.\n\
             Scripts can add items too: <tt>Zchat.menu(:nick, \"Label\") { |m| … }</tt>",
        )
        .build();
    help.add(&text);
    page.add(&help);

    for kind in MenuKind::ALL {
        let grp = group(kind.title(), Some(kind.description()));
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        grp.add(&list);
        let ui = Rc::new(MenuUi {
            cfg: cfg.clone(),
            dialog: dialog.clone(),
            kind,
            list,
        });

        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let mk = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build()
        };
        let add = mk("list-add-symbolic", "Add item");
        let sep = mk("view-more-horizontal-symbolic", "Add separator");
        let reset = mk("edit-undo-symbolic", "Reset to defaults");
        buttons.append(&add);
        buttons.append(&sep);
        buttons.append(&reset);
        grp.set_header_suffix(Some(&buttons));

        {
            let ui = ui.clone();
            add.connect_clicked(move |_| {
                let i = ui.with_items(|v| {
                    v.push(MenuItem {
                        label: "New item".into(),
                        command: String::new(),
                    });
                    v.len() - 1
                });
                ui.rebuild();
                ui.edit(i);
            });
        }
        {
            let ui = ui.clone();
            sep.connect_clicked(move |_| {
                ui.with_items(|v| {
                    v.push(MenuItem {
                        label: "-".into(),
                        command: String::new(),
                    })
                });
                ui.rebuild();
            });
        }
        {
            let ui = ui.clone();
            reset.connect_clicked(move |_| {
                let ui = ui.clone();
                let ui_d = ui.clone();
                confirm(
                    &ui_d.dialog,
                    &format!("Reset {} menu?", kind.title().to_lowercase()),
                    "Your items in this menu will be replaced by the defaults.",
                    "Reset",
                    move || {
                        let defaults = kind.items(&mut Menus::default()).clone();
                        ui.with_items(|v| *v = defaults);
                        ui.rebuild();
                    },
                );
            });
        }

        ui.rebuild();
        page.add(&grp);
    }
    page
}

/// One menu's editable item list.
struct MenuUi {
    pub(in crate::ui::prefs) cfg: Cfg,
    pub(in crate::ui::prefs) dialog: adw::PreferencesDialog,
    pub(in crate::ui::prefs) kind: MenuKind,
    pub(in crate::ui::prefs) list: gtk::ListBox,
}

impl MenuUi {
    fn with_items<R>(&self, f: impl FnOnce(&mut Vec<MenuItem>) -> R) -> R {
        f(self.kind.items(&mut self.cfg.borrow_mut().menus))
    }

    fn rebuild(self: &Rc<Self>) {
        let items = self.with_items(|v| v.clone());
        self.list.remove_all();
        if items.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No items")
                    .subtitle("This menu is hidden while it's empty")
                    .build(),
            );
        }
        let last = items.len().saturating_sub(1);
        for (i, item) in items.iter().enumerate() {
            let separator = item.label.trim() == "-";
            let row = adw::ActionRow::builder().use_markup(false).build();
            if separator {
                row.set_title("Separator");
                row.add_css_class("dim-label");
            } else {
                row.set_title(
                    &item
                        .label
                        .split('/')
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join(" › "),
                );
                let cmd = item.command.trim().replace('\n', "  ⏎  ");
                row.set_subtitle(if cmd.is_empty() { "(no command)" } else { &cmd });
                row.set_activatable(true);
                let me = self.clone();
                row.connect_activated(move |_| me.edit(i));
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
            up.set_sensitive(i > 0);
            let down = button("go-down-symbolic", "Move down");
            down.set_sensitive(i < last);
            let delete = button("user-trash-symbolic", "Delete item");
            {
                let me = self.clone();
                up.connect_clicked(move |_| me.swap(i, i.wrapping_sub(1)));
            }
            {
                let me = self.clone();
                down.connect_clicked(move |_| me.swap(i, i + 1));
            }
            {
                let me = self.clone();
                delete.connect_clicked(move |_| {
                    me.with_items(|v| {
                        if i < v.len() {
                            v.remove(i);
                        }
                    });
                    me.schedule_rebuild();
                });
            }
            row.add_suffix(&up);
            row.add_suffix(&down);
            if !separator {
                let edit = button("document-edit-symbolic", "Edit item");
                let me = self.clone();
                edit.connect_clicked(move |_| me.edit(i));
                row.add_suffix(&edit);
            }
            row.add_suffix(&delete);
            self.list.append(&row);
        }
    }

    /// Rebuild after the current signal returns (the clicked row is destroyed).
    fn schedule_rebuild(self: &Rc<Self>) {
        let me = self.clone();
        glib::idle_add_local_once(move || me.rebuild());
    }

    fn swap(self: &Rc<Self>, a: usize, b: usize) {
        let moved = self.with_items(|v| {
            if a < v.len() && b < v.len() {
                v.swap(a, b);
                true
            } else {
                false
            }
        });
        if moved {
            self.schedule_rebuild();
        }
    }

    /// Push a subpage that edits item `i`'s label and command.
    fn edit(self: &Rc<Self>, i: usize) {
        let kind = self.kind;
        let cfg = &self.cfg;
        let prefs = adw::PreferencesPage::new();

        let item = group("Item", None);
        item.add(&text_row(
            cfg,
            "Label",
            Some("“/” makes submenus, e.g. Operator/Give Op; “-” is a separator"),
            move |c: &mut Config| kind.items(&mut c.menus).get_mut(i).map(|m| &mut m.label),
        ));
        prefs.add(&item);

        let cmd = group(
            "Commands",
            Some(
                "One zchat command per line. Placeholders: %n nick, %c channel, %b buffer, \
                  %N network, %u link, %t selected text, %m your nick, %% literal %",
            ),
        );
        let f = accessor(move |c: &mut Config| {
            kind.items(&mut c.menus).get_mut(i).map(|m| &mut m.command)
        });
        let initial = read(cfg, &f).unwrap_or_default();
        let cfg_c = cfg.clone();
        cmd.add(&multiline_editor(&initial, move |text| {
            write(&cfg_c, &f, text.trim_end().to_string());
        }));
        prefs.add(&cmd);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&prefs));
        let sub = adw::NavigationPage::new(&toolbar, &format!("{} menu item", kind.title()));
        let me = self.clone();
        sub.connect_hidden(move |_| me.rebuild());
        self.dialog.push_subpage(&sub);
    }
}
