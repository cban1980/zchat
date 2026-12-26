//! Preferences → Behavior → Server notices: the per-network buffer and the
//! filter rules (`[[snotice_filters]]`, see [`crate::snotice`]).

use std::rc::Rc;

use gtk::glib;

use crate::config::Config;
use crate::snotice::{Action, Category, SnoticeFilter};

use super::*;

pub(in crate::ui) fn buffer_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let g = group(
        "Server notices",
        Some(
            "Notices from servers and WALLOPS/OPERWALL/GLOBOPS, as IRC operators get them. \
             Networks can override this in their settings.",
        ),
    );
    g.add(&switch_row(
        cfg,
        "Server notices buffer",
        Some("Show them in a *snotices* buffer per network, tagged by kind ([connect], [kill]…)"),
        g!(behavior.server_notices_buffer),
    ));
    g
}

pub(in crate::ui) fn filters_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let grp = group(
        "Server notice filters",
        Some(
            "The first matching rule decides: hide the notice, put it in another buffer, \
             make it a highlight, or show it in the status buffer. A rule matches by kind \
             and/or a regular expression (case-insensitive) on the text. Notices no rule \
             matches go to the server notices buffer if it is on, else where they always went.",
        ),
    );
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    grp.add(&list);
    let ui = Rc::new(FiltersUi {
        cfg: cfg.clone(),
        list,
    });
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add a rule")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let ui = ui.clone();
        add.connect_clicked(move |_| {
            ui.cfg.borrow_mut().snotice_filters.push(SnoticeFilter {
                action: "hide".into(),
                ..Default::default()
            });
            ui.rebuild();
            if let Some(row) = ui.list.last_child().and_downcast::<adw::ExpanderRow>() {
                row.set_expanded(true);
            }
        });
    }
    grp.set_header_suffix(Some(&add));
    ui.rebuild();
    grp
}

struct FiltersUi {
    cfg: Cfg,
    list: gtk::ListBox,
}

fn rule_field<T: 'static>(
    i: usize,
    get: fn(&mut SnoticeFilter) -> &mut T,
) -> impl Fn(&mut Config) -> Option<&mut T> + 'static {
    move |c: &mut Config| c.snotice_filters.get_mut(i).map(get)
}

/// "Any", then the categories.
fn category_labels() -> Vec<&'static str> {
    std::iter::once("any")
        .chain(Category::ALL.iter().map(|c| c.name()))
        .collect()
}

fn title(r: &SnoticeFilter) -> String {
    r.describe()
}

/// An entry row that edits a string field of rule `i`; `check` may flag
/// the text as invalid (returns the reason).
fn entry(
    cfg: &Cfg,
    i: usize,
    label: &str,
    get: fn(&mut SnoticeFilter) -> &mut String,
    check: Option<fn(&str) -> Option<String>>,
    on_change: impl Fn() + 'static,
) -> adw::EntryRow {
    let f = rule_field(i, get);
    let row = adw::EntryRow::builder()
        .title(label)
        .text(read(cfg, &f).unwrap_or_default())
        .build();
    let cfg = cfg.clone();
    let validate = move |row: &adw::EntryRow| {
        if let Some(check) = check {
            match check(&row.text()) {
                Some(e) => {
                    row.add_css_class("error");
                    row.set_tooltip_text(Some(&e));
                }
                None => {
                    row.remove_css_class("error");
                    row.set_tooltip_text(None);
                }
            }
        }
    };
    validate(&row);
    row.connect_changed(move |row| {
        validate(row);
        write(&cfg, &f, row.text().to_string());
        on_change();
    });
    row
}

impl FiltersUi {
    fn rebuild(self: &Rc<Self>) {
        crate::ui::clear_rows(&self.list);
        let rules = self.cfg.borrow().snotice_filters.clone();
        if rules.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No rules")
                    .subtitle("Every server notice is shown. Add a rule with +")
                    .build(),
            );
        }
        let n = rules.len();
        for (i, r) in rules.iter().enumerate() {
            let row = adw::ExpanderRow::builder()
                .title(esc(&format!("{}. {}", i + 1, title(r))))
                // A broken regex never matches: show where to fix it.
                .expanded(crate::ui::snotices::regex_error(&r.regex).is_some())
                .build();
            let refresh_title = {
                let (cfg, row) = (self.cfg.clone(), row.clone());
                move || {
                    if let Some(r) = cfg.borrow().snotice_filters.get(i) {
                        row.set_title(&esc(&format!("{}. {}", i + 1, title(r))));
                    }
                }
            };
            // Remove, move down / up (suffixes are shown in reverse).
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
                        if i < c.snotice_filters.len() {
                            c.snotice_filters.remove(i);
                        }
                    }
                    let me = me.clone();
                    glib::idle_add_local_once(move || me.rebuild());
                });
            }
            row.add_suffix(&delete);
            for (icon, tip, delta) in [
                ("go-down-symbolic", "Move down", 1i64),
                ("go-up-symbolic", "Move up", -1),
            ] {
                let j = i as i64 + delta;
                let b = gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .sensitive(j >= 0 && (j as usize) < n)
                    .build();
                let me = self.clone();
                b.connect_clicked(move |_| {
                    {
                        let mut c = me.cfg.borrow_mut();
                        let j = j as usize;
                        if i < c.snotice_filters.len() && j < c.snotice_filters.len() {
                            c.snotice_filters.swap(i, j);
                        }
                    }
                    let me = me.clone();
                    glib::idle_add_local_once(move || me.rebuild());
                });
                row.add_suffix(&b);
            }

            // Category.
            let labels = category_labels();
            let current = r.category().flatten().map(|c| c.name()).unwrap_or("any");
            let cat = adw::ComboRow::builder()
                .title("Kind")
                .model(&gtk::StringList::new(&labels))
                .selected(labels.iter().position(|l| *l == current).unwrap_or(0) as u32)
                .build();
            {
                let (cfg, refresh) = (self.cfg.clone(), refresh_title.clone());
                cat.connect_selected_notify(move |c| {
                    let name = category_labels()
                        .get(c.selected() as usize)
                        .copied()
                        .unwrap_or("any");
                    let v = if name == "any" { "" } else { name };
                    write(&cfg, &rule_field(i, |r| &mut r.category), v.to_string());
                    refresh();
                });
            }
            row.add_row(&cat);

            let regex = entry(
                &self.cfg,
                i,
                "Regex (matched against the text)",
                |r| &mut r.regex,
                Some(|t: &str| crate::ui::snotices::regex_error(t)),
                refresh_title.clone(),
            );
            row.add_row(&regex);

            // Action, and the target buffer it may need.
            let names: Vec<&str> = Action::ALL.iter().map(|a| a.name()).collect();
            let action = Action::parse(&r.action).unwrap_or(Action::Hide);
            let act = adw::ComboRow::builder()
                .title("Action")
                .model(&gtk::StringList::new(&names))
                .selected(Action::ALL.iter().position(|a| *a == action).unwrap_or(0) as u32)
                .build();
            let target = entry(
                &self.cfg,
                i,
                "Buffer (for “buffer”, e.g. *kills*)",
                |r| &mut r.target,
                None,
                refresh_title.clone(),
            );
            target.set_sensitive(action == Action::Buffer);
            {
                let (cfg, refresh, target) =
                    (self.cfg.clone(), refresh_title.clone(), target.clone());
                act.connect_selected_notify(move |c| {
                    let a = Action::ALL
                        .get(c.selected() as usize)
                        .copied()
                        .unwrap_or(Action::Hide);
                    write(
                        &cfg,
                        &rule_field(i, |r| &mut r.action),
                        a.name().to_string(),
                    );
                    target.set_sensitive(a == Action::Buffer);
                    refresh();
                });
            }
            row.add_row(&act);
            row.add_row(&target);
            let network = entry(
                &self.cfg,
                i,
                "Only on network (empty: all)",
                |r| &mut r.network,
                None,
                refresh_title,
            );
            row.add_row(&network);
            self.list.append(&row);
        }
    }
}
