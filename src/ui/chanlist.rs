//! Channel list browser for `/list`: a window that collects the server's
//! LIST reply (321/322/323) into a sortable, filterable table. Double-click
//! a channel (or select it and press Join) to join it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use super::window::{send_to, Shared, GLOBAL};
use crate::event::{ClientCommand, NetId};

#[derive(Clone, Debug)]
struct Chan {
    name: String,
    users: u32,
    topic: String,
}

/// The open channel list (one at a time).
#[derive(Clone)]
pub(super) struct Handle {
    net: NetId,
    store: gio::ListStore,
    /// Rows waiting to be added (added in batches: big networks send 50k+).
    pending: Rc<RefCell<Vec<glib::BoxedAnyObject>>>,
    flushing: Rc<Cell<bool>>,
    loading: Rc<Cell<bool>>,
    status: gtk::Label,
    spinner: adw::Spinner,
}

fn chan(o: &glib::Object) -> Option<std::cell::Ref<'_, Chan>> {
    o.downcast_ref::<glib::BoxedAnyObject>()
        .map(|b| b.borrow::<Chan>())
}

impl Handle {
    fn flush(&self) {
        let items: Vec<glib::BoxedAnyObject> = std::mem::take(&mut *self.pending.borrow_mut());
        if !items.is_empty() {
            self.store.extend_from_slice(&items);
        }
        self.update_status();
    }

    fn schedule_flush(&self) {
        if self.flushing.replace(true) {
            return;
        }
        let h = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            h.flushing.set(false);
            h.flush();
        });
    }

    fn update_status(&self) {
        let n = self.store.n_items() + self.pending.borrow().len() as u32;
        let loading = self.loading.get();
        self.spinner.set_visible(loading);
        self.status.set_label(&if loading {
            format!("Receiving… {n} channels")
        } else {
            format!("{n} channels")
        });
    }
}

/// Feed LIST replies to the open list. True if the numeric was consumed.
pub(super) fn on_numeric(state: &Shared, net: NetId, code: u16, text: &str) -> bool {
    let h = match state.try_borrow() {
        Ok(st) => st.chanlist.clone(),
        Err(_) => return false,
    };
    let Some(h) = h.filter(|h| h.net == net) else {
        return false;
    };
    match code {
        321 => {
            h.store.remove_all();
            h.pending.borrow_mut().clear();
            h.loading.set(true);
            h.update_status();
        }
        322 => {
            let mut it = text.splitn(3, ' ');
            let name = it.next().unwrap_or("").to_string();
            let users = it.next().and_then(|u| u.parse().ok()).unwrap_or(0);
            let topic = crate::format::strip(it.next().unwrap_or(""))
                .trim()
                .to_string();
            if name.is_empty() || name == "*" {
                return true;
            }
            h.pending
                .borrow_mut()
                .push(glib::BoxedAnyObject::new(Chan { name, users, topic }));
            h.schedule_flush();
        }
        323 => {
            h.loading.set(false);
            h.flush();
        }
        _ => return false,
    }
    true
}

/// `/list [args]`: open the browser and ask the server for the list.
pub(super) fn open(state: &Shared, net: NetId, args: &str) {
    if net == GLOBAL || !state.borrow().connected(net) {
        super::window::sys_err(
            state,
            net,
            super::window::STATUS,
            "/list needs a connected network — run it in one of its buffers.",
        );
        return;
    }
    let existing = state.borrow().chanlist.clone();
    if let Some(h) = existing {
        if h.net == net {
            h.loading.set(true);
            h.update_status();
            send_to(
                state,
                net,
                ClientCommand::Raw(format!("LIST {args}").trim_end().to_string()),
            );
            return;
        }
    }
    let (window, network) = {
        let st = state.borrow();
        (st.w.window.clone(), st.net_name(net))
    };

    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let filter_entry = gtk::SearchEntry::builder()
        .placeholder_text("Filter by name or topic")
        .hexpand(true)
        .build();
    let min_users = gtk::SpinButton::with_range(0.0, 100_000.0, 1.0);
    min_users.set_tooltip_text(Some("Minimum users"));
    min_users.set_value(0.0);

    // Filter: text in name/topic, at least N users.
    let filter = {
        let fe = filter_entry.clone();
        let mu = min_users.clone();
        gtk::CustomFilter::new(move |o| {
            let Some(c) = chan(o) else { return false };
            let needle = fe.text().to_lowercase();
            c.users >= mu.value() as u32
                && (needle.is_empty()
                    || c.name.to_lowercase().contains(&needle)
                    || c.topic.to_lowercase().contains(&needle))
        })
    };
    {
        let f = filter.clone();
        filter_entry.connect_search_changed(move |_| f.changed(gtk::FilterChange::Different));
    }
    {
        let f = filter.clone();
        min_users.connect_value_changed(move |_| f.changed(gtk::FilterChange::Different));
    }
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter));
    filtered.set_incremental(true);

    let view = gtk::ColumnView::builder()
        .show_row_separators(true)
        .reorderable(false)
        .build();
    view.add_css_class("data-table");
    let sorted = gtk::SortListModel::new(Some(filtered), view.sorter());
    let selection = gtk::SingleSelection::new(Some(sorted));
    selection.set_autoselect(false);
    view.set_model(Some(&selection));

    let column = |title: &str, expand: bool, get: fn(&Chan) -> String, xalign: f32| {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let label = gtk::Label::builder()
                .xalign(xalign)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            if let Some(i) = item.downcast_ref::<gtk::ListItem>() {
                i.set_child(Some(&label));
            }
        });
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(label), Some(obj)) = (item.child().and_downcast::<gtk::Label>(), item.item())
            else {
                return;
            };
            let s = match chan(&obj) {
                Some(c) => get(&c),
                None => return,
            };
            label.set_tooltip_text((s.chars().count() > 40).then_some(s.as_str()));
            label.set_label(&s);
        });
        let col = gtk::ColumnViewColumn::new(Some(title), Some(factory));
        col.set_expand(expand);
        col.set_resizable(true);
        col
    };
    let name_col = column("Channel", false, |c| c.name.clone(), 0.0);
    name_col.set_fixed_width(200);
    name_col.set_sorter(Some(&gtk::CustomSorter::new(|a, b| {
        let (Some(a), Some(b)) = (chan(a), chan(b)) else {
            return gtk::Ordering::Equal;
        };
        a.name.to_lowercase().cmp(&b.name.to_lowercase()).into()
    })));
    let users_col = column("Users", false, |c| c.users.to_string(), 1.0);
    users_col.set_sorter(Some(&gtk::CustomSorter::new(|a, b| {
        let (Some(a), Some(b)) = (chan(a), chan(b)) else {
            return gtk::Ordering::Equal;
        };
        a.users.cmp(&b.users).into()
    })));
    let topic_col = column("Topic", true, |c| c.topic.clone(), 0.0);
    view.append_column(&name_col);
    view.append_column(&users_col);
    view.append_column(&topic_col);
    // Biggest channels first.
    view.sort_by_column(Some(&users_col), gtk::SortType::Descending);

    let scroller = gtk::ScrolledWindow::builder()
        .child(&view)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    status.add_css_class("dim-label");
    let spinner = adw::Spinner::new();
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Ask the server again")
        .build();
    let join = gtk::Button::builder()
        .label("Join")
        .sensitive(false)
        .build();
    join.add_css_class("suggested-action");

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&filter_entry);
    let min_label = gtk::Label::new(Some("Min. users"));
    min_label.add_css_class("dim-label");
    top.append(&min_label);
    top.append(&min_users);
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bottom.append(&spinner);
    bottom.append(&status);
    bottom.append(&refresh);
    bottom.append(&join);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_margin_top(8);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&top);
    content.append(&scroller);
    content.append(&bottom);

    let header = adw::HeaderBar::new();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&content));
    let dialog = adw::Dialog::builder()
        .title(format!("Channels on {network}"))
        .content_width(760)
        .content_height(560)
        .child(&tv)
        .build();

    let h = Handle {
        net,
        store,
        pending: Rc::default(),
        flushing: Rc::default(),
        loading: Rc::new(Cell::new(true)),
        status,
        spinner,
    };
    h.update_status();
    state.borrow_mut().chanlist = Some(h.clone());

    let do_join = {
        let state = state.clone();
        move |name: &str| {
            send_to(&state, net, ClientCommand::Join(name.to_string()));
        }
    };
    {
        let join = join.clone();
        selection.connect_selected_notify(move |s| join.set_sensitive(s.selected_item().is_some()));
    }
    {
        let do_join = do_join.clone();
        view.connect_activate(move |v, pos| {
            let obj = v.model().and_then(|m| m.item(pos));
            if let Some(c) = obj.as_ref().and_then(|o| chan(o).map(|c| c.name.clone())) {
                do_join(&c);
            }
        });
    }
    {
        let selection = selection.clone();
        join.connect_clicked(move |_| {
            let name = selection
                .selected_item()
                .and_then(|o| chan(&o).map(|c| c.name.clone()));
            if let Some(n) = name {
                do_join(&n);
            }
        });
    }
    {
        let state = state.clone();
        let args = args.to_string();
        let h = h.clone();
        refresh.connect_clicked(move |_| {
            h.loading.set(true);
            h.update_status();
            send_to(
                &state,
                net,
                ClientCommand::Raw(format!("LIST {args}").trim_end().to_string()),
            );
        });
    }
    {
        let weak = Rc::downgrade(state);
        dialog.connect_closed(move |_| {
            if let Some(s) = weak.upgrade() {
                if let Ok(mut st) = s.try_borrow_mut() {
                    st.chanlist = None;
                }
            }
        });
    }
    dialog.present(Some(&window));
    filter_entry.grab_focus();
    send_to(
        state,
        net,
        ClientCommand::Raw(format!("LIST {args}").trim_end().to_string()),
    );
}
