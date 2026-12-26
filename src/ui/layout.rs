//! Window layout, WeeChat style: a numbered buffer list (channels grouped
//! under their network, or flat) whose rows are rendered from a format
//! string, a nick list, a status bar — arranged in mouse-resizable panes
//! that can sit on either side.

use std::collections::HashMap;

use gtk::glib;
use gtk::prelude::*;

use super::window::{bkey, fold, member_prefix, BufKind, Buffer, Shared, State, GLOBAL, STATUS};
use crate::config::{BufGrouping, BufSort, Side, UiStyle};

/// Replace `${var}` placeholders. Unknown vars become "".
pub fn expand(fmt: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut rest = fmt;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find('}') {
            Some(j) => {
                let name = &rest[i + 2..i + 2 + j];
                if let Some(v) = vars.get(name) {
                    out.push_str(v);
                }
                rest = &rest[i + 3 + j..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

use super::esc;

fn span(color: &str, text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else if super::theme::valid_color(color) {
        format!(
            "<span foreground=\"{}\">{}</span>",
            esc(color.trim()),
            esc(text)
        )
    } else {
        esc(text)
    }
}

// =========================================================================
// Panes
// =========================================================================

/// (Re)arrange buffer list, chat and nick list into nested `gtk::Paned`s
/// according to the layout settings. Widths persist when dragged.
pub(super) fn build_panes(state: &Shared) {
    let (layout_box, buf_pane, nick_pane, chat, lay) = {
        let st = state.borrow();
        (
            st.w.layout_box.clone(),
            st.w.buf_pane.clone(),
            st.w.nick_pane.clone(),
            st.w.chat_box.clone(),
            st.config.appearance.layout.clone(),
        )
    };
    // Detach everything from the old tree.
    for w in [
        buf_pane.upcast_ref::<gtk::Widget>(),
        nick_pane.upcast_ref(),
        chat.upcast_ref(),
    ] {
        if let Some(p) = w.parent().and_downcast::<gtk::Paned>() {
            if p.start_child().as_ref() == Some(w) {
                p.set_start_child(None::<&gtk::Widget>);
            } else {
                p.set_end_child(None::<&gtk::Widget>);
            }
        }
    }
    while let Some(c) = layout_box.first_child() {
        layout_box.remove(&c);
    }

    // Innermost first: nick list next to the chat, buffer list outside it.
    let side_panes = [
        (
            nick_pane.upcast::<gtk::Widget>(),
            lay.nicklist_position,
            "nicklist",
        ),
        (
            buf_pane.upcast::<gtk::Widget>(),
            lay.buflist_position,
            "buflist",
        ),
    ];
    let mut cur: gtk::Widget = chat.upcast();
    for (pane, side, which) in side_panes {
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_wide_handle(false);
        paned.add_css_class("zpane");
        let width = if which == "buflist" {
            lay.buflist_width
        } else {
            lay.nicklist_width
        }
        .clamp(80, 800);
        match side {
            Side::Left => {
                paned.set_start_child(Some(&pane));
                paned.set_end_child(Some(&cur));
                paned.set_resize_start_child(false);
                paned.set_shrink_start_child(false);
                paned.set_resize_end_child(true);
                paned.set_shrink_end_child(false);
                paned.set_position(width);
            }
            Side::Right => {
                paned.set_start_child(Some(&cur));
                paned.set_end_child(Some(&pane));
                paned.set_resize_start_child(true);
                paned.set_shrink_start_child(false);
                paned.set_resize_end_child(false);
                paned.set_shrink_end_child(false);
                // Position counts from the left. Once allocated, place the
                // divider `width` from the right edge; from then on GTK keeps
                // the end child's width as the window resizes.
                let weak = paned.downgrade();
                let state_w = state.clone();
                pane.connect_map(move |_| {
                    let Some(p) = weak.upgrade() else { return };
                    fn place(p: gtk::Paned, w: i32, tries: u32) {
                        let total = p.width();
                        if total > w + 100 {
                            p.set_position(total - w);
                        } else if tries < 40 {
                            glib::timeout_add_local_once(
                                std::time::Duration::from_millis(25),
                                move || place(p, w, tries + 1),
                            );
                        }
                    }
                    // Use the current (possibly dragged) width.
                    let w = state_w
                        .try_borrow()
                        .map(|st| {
                            let l = &st.config.appearance.layout;
                            if which == "buflist" {
                                l.buflist_width
                            } else {
                                l.nicklist_width
                            }
                        })
                        .unwrap_or(width)
                        .clamp(80, 800);
                    place(p, w, 0);
                });
            }
        }
        // Remember the width the user drags to.
        let state_c = state.clone();
        paned.connect_position_notify(move |p| {
            if !p.is_mapped() || p.width() <= 0 {
                return;
            }
            let w = match side {
                Side::Left => p.position(),
                Side::Right => p
                    .end_child()
                    .map(|c| c.width())
                    .filter(|w| *w > 0)
                    .unwrap_or(p.width() - p.position()),
            };
            if !(60..=1200).contains(&w) {
                return;
            }
            if let Ok(mut st) = state_c.try_borrow_mut() {
                let l = &mut st.config.appearance.layout;
                if which == "buflist" {
                    l.buflist_width = w;
                } else {
                    l.nicklist_width = w;
                }
                st.layout_dirty = true;
            }
        });
        cur = paned.upcast();
    }
    cur.set_hexpand(true);
    cur.set_vexpand(true);
    layout_box.append(&cur);
    apply_visibility(state);
}

/// Show/hide panes and bars per settings (and the current buffer type).
pub(super) fn apply_visibility(state: &Shared) {
    let st = state.borrow();
    let lay = &st.config.appearance.layout;
    let is_chan = st.cur().map(|b| b.kind) == Some(BufKind::Channel);
    st.w.buf_pane.set_visible(lay.show_buflist);
    st.w.nick_pane
        .set_visible(st.config.appearance.show_user_list && is_chan);
    st.w.status_bar.set_visible(lay.show_status_bar);
    st.w.buflist_button.set_active(lay.show_buflist);
    st.w.members_button
        .set_active(st.config.appearance.show_user_list);
    st.w.members_button.set_sensitive(is_chan);
    let weechat = lay.style == UiStyle::Weechat;
    if weechat {
        st.w.window.add_css_class("style-weechat");
    } else {
        st.w.window.remove_css_class("style-weechat");
    }
}

/// Header toggles, and a timer that saves dragged pane widths.
pub(super) fn wire_controls(state: &Shared) {
    let (bl, ml) = {
        let st = state.borrow();
        (st.w.buflist_button.clone(), st.w.members_button.clone())
    };
    let s = state.clone();
    bl.connect_toggled(move |b| {
        let changed = {
            let Ok(mut st) = s.try_borrow_mut() else {
                return;
            };
            let l = &mut st.config.appearance.layout;
            let changed = l.show_buflist != b.is_active();
            l.show_buflist = b.is_active();
            st.layout_dirty |= changed;
            changed
        };
        if changed {
            apply_visibility(&s);
        }
    });
    let s = state.clone();
    ml.connect_toggled(move |b| {
        let changed = {
            let Ok(mut st) = s.try_borrow_mut() else {
                return;
            };
            let changed = st.config.appearance.show_user_list != b.is_active();
            st.config.appearance.show_user_list = b.is_active();
            st.layout_dirty |= changed;
            changed
        };
        if changed {
            apply_visibility(&s);
        }
    });
    // Save layout changes (pane drags, toggles) at most every 2 s, and keep
    // the status bar clock current.
    let weak = std::rc::Rc::downgrade(state);
    glib::timeout_add_seconds_local(2, move || {
        let Some(s) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let save = {
            let Ok(mut st) = s.try_borrow_mut() else {
                return glib::ControlFlow::Continue;
            };
            std::mem::take(&mut st.layout_dirty)
        };
        if save {
            super::window::save_config_quiet(&s);
        }
        update_status(&s);
        glib::ControlFlow::Continue
    });
}

// =========================================================================
// Buffer list
// =========================================================================

/// Stable name for a buffer across sessions (network names persist, ids don't).
pub(super) fn order_id(network: &str, buffer: &str) -> String {
    format!("{}/{}", network.to_lowercase(), buffer.to_lowercase())
}

fn sort_name(b: &Buffer) -> String {
    b.name
        .trim_start_matches(['#', '&', '!', '+'])
        .to_lowercase()
}

fn activity_key(
    b: &Buffer,
) -> (
    std::cmp::Reverse<u32>,
    std::cmp::Reverse<u32>,
    std::cmp::Reverse<u32>,
) {
    let private = if b.kind == BufKind::Query {
        b.unread
    } else {
        0
    };
    (
        std::cmp::Reverse(b.highlights),
        std::cmp::Reverse(private),
        std::cmp::Reverse(b.unread),
    )
}

/// Buffer keys in display order.
pub(super) fn ordered_keys(st: &State) -> Vec<String> {
    let lay = &st.config.appearance.layout;
    let mut statuses: Vec<&Buffer> = st
        .buffers
        .values()
        .filter(|b| b.kind == BufKind::Status && b.net != GLOBAL)
        .collect();
    statuses.sort_by_key(|b| (b.order, b.net));
    let mut children: Vec<&Buffer> = st
        .buffers
        .values()
        .filter(|b| b.kind != BufKind::Status)
        .collect();
    let net_rank: HashMap<u32, usize> = statuses
        .iter()
        .enumerate()
        .map(|(i, b)| (b.net, i))
        .collect();
    match lay.buflist_sort {
        BufSort::Number => children.sort_by_key(|b| (b.order, sort_name(b))),
        BufSort::Name => children.sort_by_key(|b| (sort_name(b), b.order)),
        BufSort::Activity => children.sort_by_key(|b| (activity_key(b), b.order)),
    }
    let mut out = vec![bkey(GLOBAL, STATUS)];
    match lay.buflist_grouping {
        BufGrouping::Tree => {
            for s in &statuses {
                out.push(bkey(s.net, &s.name));
                // Stable sort keeps the chosen order inside each network.
                out.extend(
                    children
                        .iter()
                        .filter(|c| c.net == s.net)
                        .map(|c| bkey(c.net, &c.name)),
                );
            }
            // Children of networks without a status buffer (shouldn't happen).
            out.extend(
                children
                    .iter()
                    .filter(|c| !net_rank.contains_key(&c.net))
                    .map(|c| bkey(c.net, &c.name)),
            );
        }
        BufGrouping::Flat => {
            out.extend(statuses.iter().map(|s| bkey(s.net, &s.name)));
            out.extend(children.iter().map(|c| bkey(c.net, &c.name)));
        }
    }
    out.retain(|k| st.buffers.contains_key(k));
    out
}

/// Put rows in display order (only touching the list if it changed) and
/// re-render them.
pub(super) fn relayout_buflist(state: &Shared) {
    let (list, rows, current) = {
        let st = state.borrow();
        let keys = ordered_keys(&st);
        let rows: Vec<gtk::ListBoxRow> = keys
            .iter()
            .filter_map(|k| st.buffers.get(k).map(|b| b.row.clone()))
            .collect();
        (
            st.w.buffer_list.clone(),
            rows,
            st.buffers.get(&st.current).map(|b| b.row.clone()),
        )
    };
    // Rows only (a context menu's popover can be a child of the list too).
    let mut existing = Vec::new();
    let mut c = list.first_child();
    while let Some(w) = c {
        c = w.next_sibling();
        if w.is::<gtk::ListBoxRow>() {
            existing.push(w);
        }
    }
    let same = existing.len() == rows.len()
        && existing
            .iter()
            .zip(&rows)
            .all(|(a, b)| a == b.upcast_ref::<gtk::Widget>());
    if !same {
        for w in &existing {
            list.remove(w);
        }
        for r in &rows {
            list.append(r);
        }
        if let Some(r) = current {
            list.select_row(Some(&r));
        }
    }
    render_rows(state);
}

/// Hotlist text for a buffer: "(highlights,private/messages,low)" nonzero parts, colored.
fn hotlist_markup(_st: &State, b: &Buffer) -> String {
    let c = super::theme::colors();
    let mut parts = Vec::new();
    if b.highlights > 0 {
        parts.push(span(&c.hotlist_highlight, &b.highlights.to_string()));
    }
    if b.unread > 0 {
        let col = if b.kind == BufKind::Query {
            &c.hotlist_private
        } else {
            &c.hotlist_message
        };
        parts.push(span(col, &b.unread.to_string()));
    }
    if b.low > 0 && b.kind != BufKind::Status {
        parts.push(span(&c.hotlist_low, &b.low.to_string()));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(
            "{}{}{}",
            span(&c.hotlist_low, "("),
            parts.join(","),
            span(&c.hotlist_low, ")")
        )
    }
}

/// Color of a buffer name by its activity level.
fn level_color(_st: &State, b: &Buffer) -> Option<String> {
    let c = super::theme::colors();
    if b.highlights > 0 {
        Some(c.hotlist_highlight.clone())
    } else if b.unread > 0 && b.kind == BufKind::Query {
        Some(c.hotlist_private.clone())
    } else if b.unread > 0 {
        Some(c.hotlist_message.clone())
    } else if b.low > 0 {
        Some(c.hotlist_low.clone())
    } else {
        None
    }
}

/// Render every buffer row (numbers depend on order, so all at once).
pub(super) fn render_rows(state: &Shared) {
    let Ok(st) = state.try_borrow() else { return };
    let lay = &st.config.appearance.layout;
    let weechat = lay.style == UiStyle::Weechat;
    let keys = ordered_keys(&st);
    let width = keys.len().to_string().len();
    for (i, k) in keys.iter().enumerate() {
        let Some(b) = st.buffers.get(k) else { continue };
        if let Some(icon) = &b.icon {
            icon.set_visible(!weechat);
        }
        if let Some(dot) = &b.dot {
            dot.set_visible(!weechat);
        }
        if !weechat {
            let name = match b.kind {
                BufKind::Status => st.net_name(b.net),
                BufKind::Channel => b.name.trim_start_matches('#').to_string(),
                BufKind::Query => b.name.clone(),
            };
            b.label.set_text(&name);
            super::window::update_badge(b);
            continue;
        }
        b.badge.set_visible(false);
        b.label.remove_css_class("unread");
        let name = match b.kind {
            BufKind::Status => st.net_name(b.net),
            _ => b.name.clone(),
        };
        let my_prefix = st
            .nets
            .get(&b.net)
            .and_then(|n| b.users.get(&fold(b.net, &n.nick)))
            .map(|u| member_prefix(b.net, u).to_string())
            .unwrap_or_default();
        let colors = super::theme::colors();
        let name_markup = match (b.kind, level_color(&st, b)) {
            (_, Some(col)) => format!("<b>{}</b>", span(&col, &name)),
            (BufKind::Status, None) if b.net != GLOBAL && !st.connected(b.net) => {
                span(&colors.hotlist_low, &name)
            }
            (BufKind::Channel, None) if !b.joined => span(&colors.hotlist_low, &name),
            _ => esc(&name),
        };
        let indent = if b.kind != BufKind::Status && lay.buflist_grouping == BufGrouping::Tree {
            lay.buflist_indent.clone()
        } else {
            String::new()
        };
        let mut vars: HashMap<&str, String> = HashMap::new();
        vars.insert(
            "number",
            span(&colors.bar_dim, &format!("{:>width$}.", i + 1)),
        );
        vars.insert("indent", esc(&indent));
        vars.insert("name", name_markup);
        vars.insert("short_name", esc(name.trim_start_matches('#')));
        vars.insert("network", esc(&st.net_name(b.net)));
        vars.insert(
            "nick_prefix",
            span(
                if colors.success.is_empty() {
                    &colors.event
                } else {
                    &colors.success
                },
                &my_prefix,
            ),
        );
        vars.insert("hotlist", hotlist_markup(&st, b));
        vars.insert(
            "type",
            match b.kind {
                BufKind::Status => "server",
                BufKind::Channel => "channel",
                BufKind::Query => "private",
            }
            .into(),
        );
        // The format itself is literal text: escape it, then expand.
        let fmt = esc(&lay.buflist_format).replace("$ {", "${");
        let markup = expand(&fmt, &vars);
        b.label.set_markup(markup.trim_end());
    }
}

/// Coalesce buffer-list/status-bar redraws: many lines arriving in one main
/// loop iteration cause one redraw. With activity sorting, rows may move.
pub(super) fn schedule(state: &Shared) {
    {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if st.layout_pending {
            return;
        }
        st.layout_pending = true;
    }
    let weak = std::rc::Rc::downgrade(state);
    glib::idle_add_local_once(move || {
        let Some(s) = weak.upgrade() else { return };
        let by_activity = {
            let Ok(mut st) = s.try_borrow_mut() else {
                return;
            };
            st.layout_pending = false;
            st.config.appearance.layout.buflist_sort == BufSort::Activity
        };
        if by_activity {
            relayout_buflist(&s);
        } else {
            render_rows(&s);
        }
        update_status(&s);
    });
}

// =========================================================================
// Status bar
// =========================================================================

pub(super) fn update_status(state: &Shared) {
    let Ok(st) = state.try_borrow() else { return };
    if !st.config.appearance.layout.show_status_bar {
        return;
    }
    let c = super::theme::colors();
    let keys = ordered_keys(&st);
    let Some(b) = st.cur() else { return };
    let number = keys
        .iter()
        .position(|k| *k == st.current)
        .map(|i| i + 1)
        .unwrap_or(0);
    let ns = st.nets.get(&b.net);
    let dim = |t: &str| span(&c.bar_dim, t);
    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert(
        "time",
        esc(&crate::util::format_local(crate::util::now(), "%H:%M")),
    );
    vars.insert("number", esc(&number.to_string()));
    vars.insert(
        "buffer",
        format!(
            "<b>{}</b>",
            esc(&if b.kind == BufKind::Status {
                st.net_name(b.net)
            } else {
                b.name.clone()
            })
        ),
    );
    vars.insert("network", esc(&st.net_name(b.net)));
    vars.insert("nick", esc(&st.nick(b.net)));
    vars.insert(
        "usermodes",
        ns.filter(|n| !n.usermodes.is_empty())
            .map(|n| dim(&format!("({})", n.usermodes)))
            .unwrap_or_default(),
    );
    vars.insert(
        "modes",
        if b.modes.is_empty() {
            String::new()
        } else {
            dim(&format!("({})", b.modes))
        },
    );
    vars.insert(
        "users",
        if b.kind == BufKind::Channel {
            dim(&format!("{{{}}}", b.users.len()))
        } else {
            String::new()
        },
    );
    vars.insert(
        "away",
        if ns.is_some_and(|n| n.away) {
            span(&c.hotlist_low, " (away)")
        } else {
            String::new()
        },
    );
    vars.insert(
        "lag",
        ns.and_then(|n| n.info.lag_ms)
            .filter(|ms| *ms >= 500)
            .map(|ms| dim(&format!(" lag {:.1}s", ms as f64 / 1000.0)))
            .unwrap_or_default(),
    );
    // [Act: 3,5,7] — buffers with activity, colored by level, by number.
    let act: Vec<String> = keys
        .iter()
        .enumerate()
        .filter_map(|(i, k)| {
            let b = st.buffers.get(k)?;
            if *k == st.current {
                return None;
            }
            level_color(&st, b)
                .filter(|_| b.highlights + b.unread > 0 || b.low > 0)
                .map(|col| span(&col, &(i + 1).to_string()))
        })
        .collect();
    vars.insert(
        "hotlist",
        if act.is_empty() {
            String::new()
        } else {
            format!("{}{}{}", dim("[Act: "), act.join(&dim(",")), dim("]"))
        },
    );
    // ${script:name} items from Zchat.status_item.
    let script_items = crate::scripting::status_items();
    for (k, v) in &script_items {
        vars.insert(k.as_str(), esc(v));
    }
    // "bob is typing…": where the format puts ${typing}, else at the end.
    let typing = crate::ui::typing::status_text(&st)
        .filter(|_| st.config.interface.show_typing)
        .map(|t| span(&c.bar_dim, &format!("  ✎ {t}")))
        .unwrap_or_default();
    let mut fmt = esc(&st.config.appearance.layout.status_format);
    if !fmt.contains("${typing}") {
        fmt.push_str("${typing}");
    }
    vars.insert("typing", typing);
    st.w.status_bar.set_markup(&expand(&fmt, &vars));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_vars() {
        let mut v = HashMap::new();
        v.insert("a", "1".to_string());
        assert_eq!(expand("x${a}y${b}z${", &v), "x1yz${");
    }
}
