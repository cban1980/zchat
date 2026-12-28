//! Buffer commands: closing, switching, clearing, notification levels.

use crate::event::ClientCommand;
use crate::ui::window::{
    close_buffer, close_network, is_chan, open_url_with, send_to, sys, sys_err, BufKind, Shared,
    GLOBAL,
};

use super::*;

/// `/buffer <number|name>` jumps; `/buffer move <number>` reorders.
fn buffer_command(state: &Shared, ctx: &Ctx, args: &str) {
    let mut it = args.split_whitespace();
    let (first, rest) = (it.next().unwrap_or(""), it.next());
    let keys = crate::ui::layout::ordered_keys(&state.borrow());
    match (first, rest) {
        ("move", Some(n)) => {
            let Ok(n) = n.parse::<usize>() else {
                return usage(state, ctx, "/buffer move <number>");
            };
            let cur = state.borrow().current.clone();
            let mut keys = keys;
            keys.retain(|k| *k != cur);
            let at = n.saturating_sub(1).clamp(1, keys.len());
            keys.insert(at, cur);
            {
                let mut st = state.borrow_mut();
                let mut saved = Vec::new();
                for (i, k) in keys.iter().enumerate() {
                    if let Some(b) = st.buffers.get_mut(k) {
                        b.order = i as u64 + 1;
                    }
                }
                for k in &keys {
                    if let Some(b) = st.buffers.get(k) {
                        saved.push(crate::ui::layout::order_id(&st.net_name(b.net), &b.name));
                    }
                }
                // Keep saved positions of buffers that aren't open right now.
                let old = std::mem::take(&mut st.config.appearance.layout.buffer_order);
                let rest: Vec<String> = old.into_iter().filter(|k| !saved.contains(k)).collect();
                saved.extend(rest);
                st.config.appearance.layout.buffer_order = saved;
                st.layout_dirty = true;
                if st.config.appearance.layout.buflist_sort != crate::config::BufSort::Number {
                    drop(st);
                    crate::ui::window::toast(state, "Buffer order applies when sorting by number");
                }
            }
            crate::ui::layout::relayout_buflist(state);
            crate::ui::layout::update_status(state);
        }
        ("notify", lvl) => notify_level(state, ctx, lvl.unwrap_or("")),
        ("", _) => usage(
            state,
            ctx,
            "/buffer <number|name> | /buffer move <number> | /buffer notify [all|highlights|mute]",
        ),
        (target, _) => {
            let st = state.borrow();
            let found = match target.parse::<usize>() {
                Ok(n) => keys.get(n.wrapping_sub(1)).cloned(),
                Err(_) => {
                    let t = target.to_lowercase();
                    keys.iter()
                        .find(|k| {
                            st.buffers
                                .get(*k)
                                .is_some_and(|b| b.name.to_lowercase() == t)
                        })
                        .or_else(|| {
                            keys.iter().find(|k| {
                                st.buffers
                                    .get(*k)
                                    .is_some_and(|b| b.name.to_lowercase().contains(&t))
                            })
                        })
                        .cloned()
                }
            };
            drop(st);
            match found {
                Some(k) => crate::ui::window::switch_to_key(state, &k),
                None => usage(state, ctx, "/buffer <number|name>: no such buffer"),
            }
        }
    }
}

/// `/buffer notify [level]`, `/mute`, `/unmute`.
fn notify_level(state: &Shared, ctx: &Ctx, arg: &str) {
    use crate::interface::NotifyLevel;
    if ctx.net == GLOBAL {
        return sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            "Notification levels apply to network buffers.",
        );
    }
    let cur = crate::ui::activity::level(&state.borrow(), ctx.net, &ctx.buffer);
    if arg.trim().is_empty() {
        return sys(
            state,
            ctx.net,
            &ctx.buffer,
            &format!(
                "Notifications here: {} (all | highlights | mute)",
                cur.label()
            ),
        );
    }
    let Some(lvl) = NotifyLevel::parse(arg) else {
        return usage(state, ctx, "/buffer notify [all|highlights|mute]");
    };
    crate::ui::activity::set_level(state, ctx.net, &ctx.buffer, lvl);
    sys(
        state,
        ctx.net,
        &ctx.buffer,
        &format!("Notifications here: {}", lvl.label()),
    );
}

/// `/filter [on|off|default|toggle]`: this buffer's smart filter.
fn filter_command(state: &Shared, ctx: &Ctx, arg: &str) {
    if !is_chan(ctx.net, &ctx.buffer) {
        return sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            "The smart filter works in channels.",
        );
    }
    let network = state.borrow().net_name(ctx.net);
    let (now, global) = {
        let st = state.borrow();
        let i = &st.config.interface;
        (i.smart_filter_for(&network, &ctx.buffer), i.smart_filter)
    };
    let set = match arg.trim() {
        "" | "toggle" => Some(!now),
        "on" => Some(true),
        "off" => Some(false),
        "default" | "reset" => None,
        _ => return usage(state, ctx, "/filter [on|off|default]"),
    };
    {
        let mut st = state.borrow_mut();
        // Same as the global setting: no per-buffer entry needed.
        let value = set.filter(|v| *v != global);
        st.config
            .interface
            .update_buffer(&network, &ctx.buffer, |p| p.smart_filter = value);
        st.layout_dirty = true;
        crate::ui::activity::apply_filter_visibility(&st);
    }
    let on = state
        .borrow()
        .config
        .interface
        .smart_filter_for(&network, &ctx.buffer);
    let minutes = state.borrow().config.interface.smart_filter_minutes;
    sys(
        state,
        ctx.net,
        &ctx.buffer,
        &if on {
            format!("Smart filter on in {}: joins, parts and quits of people who haven't spoken in {minutes} min are hidden.", ctx.buffer)
        } else {
            format!(
                "Smart filter off in {}: all joins, parts and quits are shown.",
                ctx.buffer
            )
        },
    );
}

pub(super) fn lastlog(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    crate::ui::search::lastlog(state, net, &cur, args);
}

pub(super) fn find(r: &Run) {
    let Run { state, args, .. } = *r;
    crate::ui::search::find(state, args);
}

pub(super) fn urls(r: &Run) {
    let Run { state, .. } = *r;
    crate::ui::urls::open(state);
}

pub(super) fn preview(r: &Run) {
    let Run { state, ctx, .. } = *r;
    if !crate::ui::preview::toggle_newest(state) {
        sys(
            state,
            ctx.net,
            &ctx.buffer,
            "no link preview here (turn them on in Preferences → Behavior → Link Previews)",
        );
    }
}

pub(super) fn allread(r: &Run) {
    let Run { state, .. } = *r;
    crate::ui::window::mark_all_read(state);
}

pub(super) fn mute(r: &Run) {
    let Run { state, ctx, .. } = *r;
    notify_level(state, ctx, "mute");
}

pub(super) fn unmute(r: &Run) {
    let Run { state, ctx, .. } = *r;
    notify_level(state, ctx, "all");
}

pub(super) fn filter(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    filter_command(state, ctx, args);
}

pub(super) fn close(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let kind = state.borrow().buffer(net, &cur).map(|b| (b.kind, b.joined));
    match kind {
        Some((BufKind::Status, _)) => close_network(state, net),
        Some((BufKind::Channel, true)) => {
            send_to(
                state,
                net,
                ClientCommand::Part {
                    channel: cur.clone(),
                    reason: None,
                },
            );
            close_buffer(state, net, &cur);
        }
        _ => close_buffer(state, net, &cur),
    }
}

pub(super) fn buffer(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    buffer_command(state, ctx, args);
}

pub(super) fn clear(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    if let Some(b) = state.borrow_mut().buffer_mut(net, &cur) {
        b.text.set_text("");
        b.last_day.clear();
    }
}

pub(super) fn copy(r: &Run) {
    let Run { args, .. } = *r;
    if let Some(d) = gtk::gdk::Display::default() {
        d.clipboard().set_text(args);
    }
}

pub(super) fn openurl(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let (handlers, url) = match args.strip_prefix("-browser") {
        Some(rest) if rest.is_empty() || rest.starts_with(' ') => (false, rest.trim()),
        _ => (true, args),
    };
    if url.is_empty() {
        return usage(state, ctx, "/openurl [-browser] <url>");
    }
    open_url_with(state, url, handlers);
}
