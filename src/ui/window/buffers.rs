//! Buffers: creating, closing, switching, badges, the member list.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use gtk::glib;

use crate::event::{ClientCommand, NetId};
use crate::irc::members;
use crate::ui::theme::{self, nick_color_index, valid_color};

use super::*;

/// Nick column: tab stops + hanging indent so wrapped lines align with the
/// message text. Recomputed when fonts or column settings change.
pub(in crate::ui) fn apply_columns(state: &Shared) {
    let st = state.borrow();
    let a = &st.config.appearance;
    let view = &st.w.view;
    if !a.align_nicks {
        view.set_tabs(&gtk::pango::TabArray::new(0, true));
        view.set_indent(0);
        return;
    }
    let measure = |s: &str| view.create_pango_layout(Some(s)).pixel_size().0;
    let char_w = (measure("0000000000") / 10).max(4);
    let ts_w = if a.show_timestamps {
        let sample = glib::DateTime::now_local()
            .ok()
            .and_then(|d| d.format(&a.timestamp_format).ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        measure(&sample) + char_w
    } else {
        0
    };
    let nick_w = char_w * a.nick_column_width.clamp(4, 40) as i32;
    let nick_end = ts_w + nick_w;
    let msg_start = nick_end + char_w * 2;
    let mut tabs = gtk::pango::TabArray::new(2, true);
    if st.config.interface.nick_align_right {
        tabs.set_tab(0, gtk::pango::TabAlign::Right, nick_end);
    } else {
        tabs.set_tab(0, gtk::pango::TabAlign::Left, ts_w);
    }
    tabs.set_tab(1, gtk::pango::TabAlign::Left, msg_start);
    view.set_tabs(&tabs);
    view.set_indent(-msg_start);
}

/// Create the buffer if needed. Never holds a borrow across GTK calls that
/// may re-enter (row selection).
pub(in crate::ui) fn ensure_buffer(state: &Shared, net: NetId, name: &str, kind: BufKind) {
    let k = bkey(net, name);
    if state.borrow().buffers.contains_key(&k) {
        return;
    }
    super::dbg_view(&format!("ensure_buffer NEW {k}"));
    let text = gtk::TextBuffer::new(None);
    make_tags(&text, &theme::colors());
    let end_mark = text.create_mark(None, &text.end_iter(), false);

    let show_avatars = state.borrow().config.appearance.show_avatars;
    let shown = if kind == BufKind::Status {
        state.borrow().net_name(net)
    } else {
        name.to_string()
    };
    let label = gtk::Label::builder()
        .label(&shown)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    label.add_css_class("buf-name");
    let badge = gtk::Label::builder()
        .visible(false)
        .valign(gtk::Align::Center)
        .build();
    badge.add_css_class("badge");

    let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let mut dot = None;
    let mut icon: Option<gtk::Widget> = None;
    match kind {
        BufKind::Status if net == GLOBAL => {
            let i = gtk::Image::from_icon_name("user-home-symbolic");
            row_box.append(&i);
            icon = Some(i.upcast());
            label.add_css_class("network-name");
        }
        BufKind::Status => {
            let d = gtk::Box::builder().valign(gtk::Align::Center).build();
            d.add_css_class("status-dot");
            row_box.append(&d);
            label.add_css_class("network-name");
            dot = Some(d);
        }
        BufKind::Channel => {
            let hash = gtk::Label::new(Some("#"));
            hash.add_css_class("channel-glyph");
            label.set_label(name.trim_start_matches('#'));
            row_box.append(&hash);
            icon = Some(hash.upcast());
        }
        BufKind::Query => {
            let i: gtk::Widget = if show_avatars {
                adw::Avatar::new(20, Some(name), true).upcast()
            } else {
                gtk::Image::from_icon_name("avatar-default-symbolic").upcast()
            };
            row_box.append(&i);
            icon = Some(i);
        }
    }
    row_box.append(&label);
    row_box.append(&badge);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&row_box));
    row.set_widget_name(&k);
    // Selection follows keyboard focus in a ListBox; rows must never steal
    // focus (and thereby switch buffers) when focus moves around.
    row.set_focusable(false);
    row.add_css_class(match kind {
        BufKind::Status => "net-row",
        BufKind::Channel => "chan-row",
        BufKind::Query => "query-row",
    });

    let order = {
        let mut st = state.borrow_mut();
        st.next_order += 1;
        // Saved manual order (/buffer move) first, then opening order.
        let id = crate::ui::layout::order_id(&st.net_name(net), name);
        match st
            .config
            .appearance
            .layout
            .buffer_order
            .iter()
            .position(|k| *k == id)
        {
            Some(i) => i as u64 + 1,
            None => 1_000_000 + st.next_order,
        }
    };

    state.borrow_mut().buffers.insert(
        k,
        Buffer {
            net,
            name: name.to_string(),
            kind,
            text,
            end_mark,
            topic: String::new(),
            users: BTreeMap::new(),
            row,
            label,
            badge,
            dot,
            icon,
            low: 0,
            order,
            modes: String::new(),
            mode_line: String::new(),
            unread: 0,
            highlights: 0,
            last_day: String::new(),
            joined: kind == BufKind::Channel,
            spoke: HashMap::new(),
            history: Vec::new(),
            draft: String::new(),
            tag_limit: 1000,
        },
    );
    crate::ui::layout::relayout_buflist(state);
}

pub(in crate::ui) fn update_badge(b: &Buffer) {
    if b.highlights > 0 {
        b.badge.set_label(&b.highlights.to_string());
        b.badge.add_css_class("hl");
        b.badge.set_visible(true);
    } else if b.unread > 0 && b.kind != BufKind::Status {
        b.badge.set_label(&if b.unread > 99 {
            "99+".to_string()
        } else {
            b.unread.to_string()
        });
        b.badge.remove_css_class("hl");
        b.badge.set_visible(true);
    } else {
        b.badge.set_visible(false);
    }
    if b.unread > 0 || b.highlights > 0 {
        b.label.add_css_class("unread");
    } else {
        b.label.remove_css_class("unread");
    }
}

pub(in crate::ui) fn update_dot(state: &Shared, net: NetId) {
    let st = state.borrow();
    if let Some(dot) = st.buffer(net, STATUS).and_then(|b| b.dot.clone()) {
        if st.connected(net) {
            dot.add_css_class("online");
        } else {
            dot.remove_css_class("online");
        }
    }
}

pub(in crate::ui) fn remove_buffer(state: &Shared, net: NetId, name: &str) {
    let k = bkey(net, name);
    if k == bkey(GLOBAL, STATUS) {
        return;
    }
    super::dbg_view(&format!("remove_buffer {k}"));
    let removed = state.borrow_mut().buffers.remove(&k);
    state.borrow_mut().popups.remove(&k);
    if let Some(b) = removed {
        let list = state.borrow().w.buffer_list.clone();
        list.remove(&b.row);
        crate::ui::layout::render_rows(state);
        let was_current = state.borrow().current == k;
        if was_current {
            let fallback = if b.kind == BufKind::Status {
                GLOBAL
            } else {
                net
            };
            switch_to(state, fallback, STATUS);
        }
    }
    update_tray(state);
}

/// Close a whole network: disconnect and drop all of its buffers.
pub(in crate::ui) fn close_network(state: &Shared, net: NetId) {
    if net == GLOBAL {
        return;
    }
    send_to(state, net, ClientCommand::Disconnect);
    let names: Vec<String> = state
        .borrow()
        .buffers
        .values()
        .filter(|b| b.net == net && b.kind != BufKind::Status)
        .map(|b| b.name.clone())
        .collect();
    for n in names {
        remove_buffer(state, net, &n);
    }
    remove_buffer(state, net, STATUS);
    state.borrow_mut().nets.remove(&net);
    rebuild_networks_menu(state);
    update_tray(state);
}

pub(in crate::ui) fn switch_to(state: &Shared, net: NetId, name: &str) {
    switch_to_key(state, &bkey(net, name));
}

pub(in crate::ui) fn switch_to_key(state: &Shared, k: &str) {
    let (row, list, draft, entry) = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if !st.buffers.contains_key(k) {
            return;
        }
        let show_topic = st.config.appearance.show_topic_bar;
        let keep_drafts = st.config.interface.keep_drafts;
        // Leaving a buffer: what arrives there from now on is unseen; keep
        // what was typed in it.
        let old = st.current.clone();
        let input = st.w.entry.text().to_string();
        if old != k {
            if let Some(ob) = st.buffers.get_mut(&old) {
                if keep_drafts {
                    ob.draft = input;
                }
            }
        }
        let Some(b) = st.buffers.get_mut(k) else {
            return;
        };
        b.unread = 0;
        b.highlights = 0;
        b.low = 0;
        update_badge(b);
        let draft = (old != k && keep_drafts).then(|| std::mem::take(&mut b.draft));
        let text = b.text.clone();
        let mark = b.end_mark.clone();
        let topic = b.topic.clone();
        let kind = b.kind;
        let net = b.net;
        let row = b.row.clone();
        let name = b.name.clone();
        let display = if kind == BufKind::Status {
            st.net_name(net)
        } else {
            name
        };

        st.current = k.to_string();
        st.completion = None;
        st.history_pos = None;
        st.w.view.set_buffer(Some(&text));
        // Open at the newest line, and stay there while GTK measures the
        // backlog (set after set_buffer, which resets the scroll position).
        st.w.follow.set(true);
        st.w.view.scroll_to_mark(&mark, 0.0, true, 0.0, 1.0);
        let subtitle = match kind {
            BufKind::Channel if show_topic && !topic.is_empty() => topic.clone(),
            BufKind::Channel => st.net_name(net),
            BufKind::Status if net == GLOBAL => "home".into(),
            BufKind::Status if st.connected(net) => format!("connected as {}", st.nick(net)),
            BufKind::Status => "not connected".into(),
            BufKind::Query => format!("private conversation · {}", st.net_name(net)),
        };
        st.w.title.set_title(&display);
        st.w.title.set_subtitle(&subtitle);
        st.w.title
            .set_tooltip_text(if topic.is_empty() { None } else { Some(&topic) });
        st.w.nick_button.set_label(&st.nick(net));
        (row, st.w.buffer_list.clone(), draft, st.w.entry.clone())
    };
    if let Some(d) = draft {
        entry.set_text(&d);
        entry.set_position(-1);
    }
    if std::env::var_os("ZCHAT_DBG_VIEW").is_some() {
        let (view, adj, kk) = {
            let st = state.borrow();
            (
                st.w.view.clone(),
                st.w.scroller.vadjustment(),
                k.to_string(),
            )
        };
        let lc = view.buffer().line_count();
        super::dbg_view(&format!("switch {kk} lines={lc}"));
        for ms in [50u64, 300, 1200, 5000] {
            let (view, adj, kk) = (view.clone(), adj.clone(), kk.clone());
            let weak = Rc::downgrade(state);
            glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
                // Which buffer is current now, does the view show its text,
                // and is the view following the end?
                let (cur, synced, follow) = weak
                    .upgrade()
                    .and_then(|s| {
                        s.try_borrow().ok().map(|st| {
                            let synced = st.cur().is_some_and(|b| b.text == view.buffer());
                            (st.current.clone(), synced, st.w.follow.get())
                        })
                    })
                    .unwrap_or_default();
                let r = view.visible_rect();
                let top = view.line_at_y(r.y()).0.line();
                let bot = view.line_at_y(r.y() + r.height() - 1).0.line();
                let buf = view.buffer();
                let lc = buf.line_count();
                // Geometry: unmeasured lines have height 0, so a first line
                // at the same y as the last one means most aren't measured.
                let (y0, _) = view.line_yrange(&buf.start_iter());
                let (ylast, hlast) = view.line_yrange(&buf.end_iter());
                super::dbg_view(&format!(
                    "after{ms} {kk} lines={lc} top={top} bot={bot} val={:.0} upper={:.0} page={:.0} rect_y={} rect_h={} y0={y0} ylast={ylast} hlast={hlast} mapped={} cur={cur} synced={synced} follow={follow}",
                    adj.value(), adj.upper(), adj.page_size(), r.y(), r.height(), view.is_mapped()
                ));
            });
        }
    }
    crate::ui::search::buffer_switched(state);
    super::popup::buffer_switched(state);
    refresh_users(state);
    if list.selected_row().as_ref() != Some(&row) {
        list.select_row(Some(&row));
    }
    crate::ui::layout::apply_visibility(state);
    crate::ui::layout::schedule(state);
    update_tray(state);
}

/// Rebuild the member list: grouped by rank, with avatars.
pub(in crate::ui) fn refresh_users(state: &Shared) {
    let st = state.borrow();
    let list = &st.w.user_list;
    crate::ui::clear_rows(list);
    let Some(b) = st.cur() else { return };
    let mut users: Vec<&String> = b.users.values().collect();
    users.sort_by_key(|u| (rank(u), strip_prefix(u).to_lowercase()));
    st.w.members_title
        .set_label(&format!("Members · {}", users.len()));
    let a = &st.config.appearance;
    let colors = theme::colors();

    // Ranks: ~ & @ = 0..=2, % = 3, + = 4, none = 5.
    let groups: [(&str, std::ops::RangeInclusive<u8>); 4] = [
        ("Operators", 0..=2),
        ("Half-ops", 3..=3),
        ("Voiced", 4..=4),
        ("Users", 5..=5),
    ];
    for (title, ranks) in groups {
        let members: Vec<&&String> = users.iter().filter(|u| ranks.contains(&rank(u))).collect();
        if members.is_empty() {
            continue;
        }
        let header = gtk::Label::builder()
            .label(format!("{} — {}", title.to_uppercase(), members.len()))
            .xalign(0.0)
            .build();
        header.add_css_class("member-section");
        let hrow = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .child(&header)
            .build();
        list.append(&hrow);
        for u in members {
            let bare = strip_prefix(u);
            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            if a.show_avatars {
                row_box.append(&adw::Avatar::new(24, Some(bare), true));
            }
            let name = gtk::Label::builder()
                .label(bare)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            if a.colored_nicks && !colors.nicks.is_empty() {
                let col = &colors.nicks[nick_color_index(bare, colors.nicks.len())];
                if valid_color(col) {
                    name.set_markup(&format!(
                        "<span foreground=\"{}\">{}</span>",
                        crate::ui::esc(col.trim()),
                        crate::ui::esc(bare)
                    ));
                }
            }
            row_box.append(&name);

            let prefix = members::prefix(u);
            if !prefix.is_empty() {
                let p = gtk::Label::new(Some(prefix));
                p.add_css_class("member-mode");
                row_box.append(&p);
            }
            let row = gtk::ListBoxRow::builder().child(&row_box).build();
            row.set_widget_name(bare);
            let away = st.nets.get(&b.net).is_some_and(|n| n.info.is_away(bare));
            if away {
                row.add_css_class("away");
                row.set_tooltip_text(Some(&format!("{u} (away)")));
            } else {
                row.set_tooltip_text(Some(u));
            }
            list.append(&row);
        }
    }
}

pub(in crate::ui) fn apply_view_settings(state: &Shared) {
    {
        let st = state.borrow();
        let a = &st.config.appearance;
        let i = &st.config.interface;
        let compact = i.compact;
        let below = if compact {
            a.line_spacing.max(0)
        } else {
            a.line_spacing.max(0) + 2
        };
        st.w.view.set_pixels_below_lines(below);
        st.w.view.set_pixels_inside_wrap(a.line_spacing.max(0) / 2);
        let colors = theme::colors();
        let (side, top) = if compact { (8, 4) } else { (18, 12) };
        st.w.view.set_left_margin(side);
        st.w.view.set_right_margin(side);
        st.w.view.set_top_margin(top);
        // No margin below the newest line: the status bar and the message
        // bar follow it, and the lines' own spacing already separates it.
        st.w.view.set_bottom_margin(0);
        if compact {
            st.w.window.add_css_class("compact");
        } else {
            st.w.window.remove_css_class("compact");
        }
        for b in st.buffers.values() {
            apply_tag_colors(&b.text, &colors);
            if let Some(t) = b.text.tag_table().lookup("emoji") {
                t.set_scale(f64::from(i.emoji_size_percent.clamp(50, 400)) / 100.0);
            }
        }
        crate::ui::activity::apply_filter_visibility(&st);
    }
    apply_columns(state);
    let key = state.borrow().current.clone();
    switch_to_key(state, &key);
}

/// Re-render everything that bakes theme colors in (text tags, nick
/// colors in the member list, buffer list, status bar).
pub(in crate::ui) fn refresh_theme(state: &Shared) {
    if state.try_borrow_mut().is_err() {
        return;
    }
    apply_view_settings(state);
    crate::ui::layout::relayout_buflist(state);
    crate::ui::layout::update_status(state);
}

/// Clear every buffer's activity (unread, highlights, low).
pub(in crate::ui) fn mark_all_read(state: &Shared) {
    {
        let mut st = state.borrow_mut();
        for b in st.buffers.values_mut() {
            b.unread = 0;
            b.highlights = 0;
            b.low = 0;
            update_badge(b);
        }
    }
    crate::ui::layout::schedule(state);
    update_tray(state);
}

/// "(2) #rust — Libera — zchat": the window title counts highlights.
pub(in crate::ui) fn update_title(st: &State) {
    let base = match st.cur() {
        Some(b) if b.kind == BufKind::Status => format!("zchat — {}", st.net_name(b.net)),
        Some(b) => format!("{} — {} — zchat", b.name, st.net_name(b.net)),
        None => "zchat".into(),
    };
    let hl: u32 = st
        .buffers
        .values()
        .filter(|b| b.kind == BufKind::Query || b.highlights > 0)
        .map(|b| {
            if b.kind == BufKind::Query {
                b.unread.max(b.highlights)
            } else {
                b.highlights
            }
        })
        .sum();
    let title = if hl > 0 && st.config.interface.title_unread_count {
        format!("({hl}) {base}")
    } else {
        base
    };
    if st.w.window.title().as_deref() != Some(title.as_str()) {
        st.w.window.set_title(Some(&title));
    }
}

pub(in crate::ui) fn refresh_if_current(state: &Shared, net: NetId, channel: &str) {
    if state.borrow().current == bkey(net, channel) {
        refresh_users_soon(state);
    }
}

/// Forget `nick`'s user@host once they share no channel (or query) with us.
pub(in crate::ui) fn forget_host_if_gone(state: &Shared, net: NetId, nick: &str) {
    let k = nick.to_lowercase();
    let mut st = state.borrow_mut();
    let seen = st.buffers.values().any(|b| {
        b.net == net
            && (b.users.contains_key(&k)
                || (b.kind == BufKind::Query && b.name.eq_ignore_ascii_case(nick)))
    });
    if let Some(ns) = st.nets.get_mut(&net) {
        if !seen {
            ns.hosts.remove(&k);
        }
        // Hard cap (WHO on huge channels, nick churn).
        if ns.hosts.len() > 50_000 {
            ns.hosts.clear();
        }
    }
}

/// Coalesce member-list rebuilds: a netsplit or a big NAMES reply causes
/// one rebuild instead of one per line.
pub(in crate::ui) fn refresh_users_soon(state: &Shared) {
    {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if std::mem::replace(&mut st.act.users_pending, true) {
            return;
        }
    }
    let weak = Rc::downgrade(state);
    glib::idle_add_local_once(move || {
        let Some(s) = weak.upgrade() else { return };
        if let Ok(mut st) = s.try_borrow_mut() {
            st.act.users_pending = false;
        }
        refresh_users(&s);
    });
}
