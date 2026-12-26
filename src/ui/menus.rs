//! Scriptable right-click menus (HexChat-style popups).
//!
//! Each popup context — nick, channel, query, network, url, text — shows the
//! user's configurable items from `config.menus` (command templates with
//! placeholders) followed by any items Ruby scripts registered with
//! `Zchat.menu(context, "Label") { |m| … }`. "/" in a label makes submenus,
//! a label of "-" starts a new section (separator).

use std::collections::HashMap;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::commands::{handle_input, Ctx};
use super::window::{
    fold, is_chan, iter_at, set_script_context, strip_prefix, switch_to_key, url_at, BufKind,
    Engine, Shared, STATUS,
};
use crate::config::MenuItem;
use crate::event::NetId;

/// What the popup was opened on.
#[derive(Clone, Debug, Default)]
pub(super) struct MenuCtx {
    /// "nick" | "channel" | "query" | "network" | "url" | "text"
    pub kind: &'static str,
    pub net: NetId,
    /// Buffer the action runs in (commands like /kick act on it).
    pub buffer: String,
    pub nick: String,
    pub channel: String,
    pub url: String,
    pub text: String,
}

impl MenuCtx {
    fn fields(&self, network: &str) -> Vec<(&'static str, String)> {
        let mut f = vec![
            ("context", self.kind.to_string()),
            ("buffer", self.buffer.clone()),
            ("network", network.to_string()),
        ];
        for (k, v) in [
            ("nick", &self.nick),
            ("channel", &self.channel),
            ("url", &self.url),
            ("text", &self.text),
        ] {
            if !v.is_empty() {
                f.push((k, v.clone()));
            }
        }
        f
    }
}

fn items_for<'a>(menus: &'a crate::config::Menus, kind: &str) -> &'a [MenuItem] {
    match kind {
        "nick" => &menus.nick,
        "channel" => &menus.channel,
        "query" => &menus.query,
        "network" => &menus.network,
        "url" => &menus.url,
        _ => &menus.text,
    }
}

/// Expand %-placeholders in a command template.
pub(super) fn expand(template: &str, ctx: &MenuCtx, me: &str, network: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push_str(&ctx.nick),
            Some('c') => out.push_str(if ctx.channel.is_empty() {
                &ctx.buffer
            } else {
                &ctx.channel
            }),
            Some('b') => out.push_str(&ctx.buffer),
            Some('N') => out.push_str(network),
            Some('u') => out.push_str(&ctx.url),
            Some('t') => out.push_str(&ctx.text),
            Some('m') => out.push_str(me),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// `%n` must be a nick and `%c` a channel name (no spaces, commas or
/// control characters) — they come from the server and end up in commands.
fn check_placeholders(template: &str, ctx: &MenuCtx) -> Result<(), String> {
    let word_ok = |s: &str| {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == ',')
    };
    if template.contains("%n") && !word_ok(&ctx.nick) {
        return Err(format!("Not a valid nick: {:?}", ctx.nick));
    }
    let chan = if ctx.channel.is_empty() {
        &ctx.buffer
    } else {
        &ctx.channel
    };
    if template.contains("%c") && !word_ok(chan) {
        return Err(format!("Not a valid channel name: {chan:?}"));
    }
    Ok(())
}

/// Build a GMenu from (label, action-target) pairs; `None` target = separator.
fn build_model(entries: &[(String, Option<String>)]) -> gio::Menu {
    let root = gio::Menu::new();
    let mut section = gio::Menu::new();
    root.append_section(None, &section);
    let mut submenus: HashMap<String, gio::Menu> = HashMap::new();

    for (label, target) in entries {
        let Some(target) = target else {
            if section.n_items() > 0 {
                section = gio::Menu::new();
                root.append_section(None, &section);
                submenus.clear();
            }
            continue;
        };
        let parts: Vec<&str> = label
            .split('/')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        let Some((leaf, parents)) = parts.split_last() else {
            continue;
        };
        let mut parent = section.clone();
        let mut path = String::new();
        for p in parents {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(p);
            parent = match submenus.get(&path) {
                Some(m) => m.clone(),
                None => {
                    let m = gio::Menu::new();
                    parent.append_submenu(Some(p), &m);
                    submenus.insert(path.clone(), m.clone());
                    m
                }
            };
        }
        let item = gio::MenuItem::new(Some(leaf), None);
        item.set_action_and_target_value(Some("win.menu-run"), Some(&target.to_variant()));
        parent.append_item(&item);
    }
    root
}

/// Pop up the menu for `ctx` at (x, y) inside `widget`.
pub(super) fn show(
    state: &Shared,
    engine: &Engine,
    widget: &impl IsA<gtk::Widget>,
    x: f64,
    y: f64,
    ctx: MenuCtx,
) {
    let mut entries: Vec<(String, Option<String>)> = {
        let st = state.borrow();
        items_for(&st.config.menus, ctx.kind)
            .iter()
            .enumerate()
            .map(|(i, it)| {
                if it.label.trim() == "-" {
                    (String::new(), None)
                } else {
                    (it.label.clone(), Some(format!("c:{i}")))
                }
            })
            .collect()
    };
    // Built-in buffer settings: notification level, smart filter.
    let own_buffer = match ctx.kind {
        "channel" => ctx.channel.eq_ignore_ascii_case(&ctx.buffer),
        "query" => true,
        _ => false,
    };
    if own_buffer && ctx.net != super::window::GLOBAL {
        use crate::interface::NotifyLevel;
        let (cur, filter) = {
            let st = state.borrow();
            let network = st.net_name(ctx.net);
            (
                super::activity::level(&st, ctx.net, &ctx.buffer),
                st.config.interface.smart_filter_for(&network, &ctx.buffer),
            )
        };
        entries.push((String::new(), None));
        for l in NotifyLevel::ALL {
            let mark = if l == cur { "✓ " } else { "    " };
            entries.push((
                format!("Notifications/{mark}{}", l.label()),
                Some(format!("b:/buffer notify {}", l.name())),
            ));
        }
        if ctx.kind == "channel" {
            let label = if filter {
                "Show All Joins and Parts"
            } else {
                "Hide Joins of Quiet Users"
            };
            let cmd = if filter { "/filter off" } else { "/filter on" };
            entries.push((label.into(), Some(format!("b:{cmd}"))));
        }
    }
    if let Some(eng) = engine.borrow().as_ref() {
        let script = eng.menu_items(ctx.kind);
        if !script.is_empty() {
            entries.push((String::new(), None));
            entries.extend(
                script
                    .into_iter()
                    .map(|(id, label)| (label, Some(format!("s:{id}")))),
            );
        }
    }
    log::debug!("menu {}: {:?}", ctx.kind, entries);
    if entries.iter().all(|(_, t)| t.is_none()) {
        return;
    }

    state.borrow_mut().menu_ctx = Some(ctx);
    let model = build_model(&entries);
    let popover = gtk::PopoverMenu::from_model(Some(&model));
    popover.set_parent(widget);
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.connect_closed(|p| {
        // Unparent after the activated action (if any) has run.
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    // Pop up once the click has fully finished: opening inside the gesture
    // either gets dismissed again or activates an item on release.
    glib::idle_add_local_once(move || popover.popup());
}

/// Run a chosen menu item.
fn activate(state: &Shared, engine: &Engine, target: &str) {
    let Some(ctx) = state.borrow().menu_ctx.clone() else {
        return;
    };
    let (me, network) = {
        let st = state.borrow();
        (st.nick(ctx.net), st.net_name(ctx.net))
    };
    let run_ctx = Ctx {
        net: ctx.net,
        buffer: ctx.buffer.clone(),
    };
    if let Some(i) = target
        .strip_prefix("c:")
        .and_then(|i| i.parse::<usize>().ok())
    {
        let template = {
            let st = state.borrow();
            items_for(&st.config.menus, ctx.kind)
                .get(i)
                .map(|it| it.command.clone())
        };
        let Some(template) = template else { return };
        if let Err(e) = check_placeholders(&template, &ctx) {
            super::window::sys_err(state, ctx.net, &ctx.buffer, &e);
            return;
        }
        // Split the template, not the expanded text: a multi-line selection
        // must not turn into several commands or messages.
        let flat = MenuCtx {
            text: ctx.text.split_whitespace().collect::<Vec<_>>().join(" "),
            ..ctx.clone()
        };
        for line in template.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if let Some(rest) = line.strip_prefix("/copy ") {
                // /copy gets the selection as it is, line breaks included.
                if let Some(d) = gdk::Display::default() {
                    d.clipboard().set_text(&expand(rest, &ctx, &me, &network));
                }
                continue;
            }
            handle_input(state, engine, &run_ctx, &expand(line, &flat, &me, &network));
        }
    } else if let Some(line) = target.strip_prefix("b:") {
        handle_input(state, engine, &run_ctx, line);
    } else if let Some(id) = target
        .strip_prefix("s:")
        .and_then(|i| i.parse::<i64>().ok())
    {
        if let Some(eng) = engine.borrow().as_ref() {
            set_script_context(state, eng, ctx.net, &ctx.buffer);
            eng.run_menu(id, &ctx.fields(&network));
        }
    }
}

/// The whitespace-delimited word at `iter`, trimmed of punctuation.
fn word_at(iter: &gtk::TextIter) -> String {
    let mut start = *iter;
    while !start.starts_line() {
        let mut prev = start;
        prev.backward_char();
        if prev.char().is_whitespace() {
            break;
        }
        start = prev;
    }
    let mut end = *iter;
    while !end.ends_line() && !end.char().is_whitespace() {
        end.forward_char();
    }
    start
        .slice(&end)
        .trim_matches(|c: char| {
            matches!(
                c,
                '<' | '>' | ',' | ':' | ';' | '.' | '!' | '?' | '(' | ')' | '"' | '\''
            )
        })
        .to_string()
}

/// Right-click gesture. Menus open on *release*: opening on press puts the
/// popover under the pointer and the release then activates its first item.
fn secondary_click() -> gtk::GestureClick {
    let g = gtk::GestureClick::new();
    g.set_button(gdk::BUTTON_SECONDARY);
    g.set_propagation_phase(gtk::PropagationPhase::Capture);
    // Claim on press so widgets' own context menus (TextView) stay out.
    g.connect_pressed(|g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
    });
    g
}

pub(super) fn wire(state: &Shared, engine: &Engine) {
    let (window, view, user_list, buffer_list) = {
        let st = state.borrow();
        (
            st.w.window.clone(),
            st.w.view.clone(),
            st.w.user_list.clone(),
            st.w.buffer_list.clone(),
        )
    };

    // The action every menu item fires.
    {
        let state = state.clone();
        let engine = engine.clone();
        let action = gio::SimpleAction::new("menu-run", Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, p| {
            if let Some(t) = p.and_then(|p| p.get::<String>()) {
                activate(&state, &engine, &t);
            }
        });
        window.add_action(&action);
    }

    // User list: right-click = nick menu, double-click = open query.
    {
        let state = state.clone();
        let engine = engine.clone();
        let list = user_list.clone();
        let g = secondary_click();
        g.connect_released(move |g, _, x, y| {
            let Some(row) = list.row_at_y(y as i32) else {
                return;
            };
            // Member rows carry the bare nick as their widget name
            // (section headers have none).
            let nick = row.widget_name().to_string();
            if nick.is_empty() || nick.starts_with("Gtk") {
                return;
            }
            g.set_state(gtk::EventSequenceState::Claimed);
            let c = state.borrow().current_ctx();
            let ctx = MenuCtx {
                kind: "nick",
                net: c.net,
                channel: c.buffer.clone(),
                buffer: c.buffer,
                nick,
                ..Default::default()
            };
            show(&state, &engine, &list, x, y, ctx);
        });
        user_list.add_controller(g);
    }
    {
        let state = state.clone();
        let engine = engine.clone();
        let list = user_list.clone();
        let g = gtk::GestureClick::new();
        g.set_button(gdk::BUTTON_PRIMARY);
        g.connect_pressed(move |_, n, _, y| {
            if n != 2 {
                return;
            }
            let Some(row) = list.row_at_y(y as i32) else {
                return;
            };
            let nick = row.widget_name().to_string();
            if nick.is_empty() || nick.starts_with("Gtk") {
                return;
            }
            let c = state.borrow().current_ctx();
            handle_input(&state, &engine, &c, &format!("/query {nick}"));
        });
        user_list.add_controller(g);
    }

    // Buffer list: channel / query / network menus.
    {
        let state = state.clone();
        let engine = engine.clone();
        let list = buffer_list.clone();
        let g = secondary_click();
        g.connect_released(move |g, _, x, y| {
            let Some(row) = list.row_at_y(y as i32) else {
                return;
            };
            g.set_state(gtk::EventSequenceState::Claimed);
            let key = row.widget_name().to_string();
            let info = state
                .borrow()
                .buffers
                .get(&key)
                .map(|b| (b.net, b.name.clone(), b.kind));
            let Some((net, name, kind)) = info else {
                return;
            };
            // Select it too, so commands like /close act where expected.
            switch_to_key(&state, &key);
            let ctx = match kind {
                BufKind::Channel => MenuCtx {
                    kind: "channel",
                    net,
                    channel: name.clone(),
                    buffer: name,
                    ..Default::default()
                },
                BufKind::Query => MenuCtx {
                    kind: "query",
                    net,
                    nick: name.clone(),
                    buffer: name,
                    ..Default::default()
                },
                BufKind::Status => MenuCtx {
                    kind: "network",
                    net,
                    buffer: STATUS.into(),
                    ..Default::default()
                },
            };
            show(&state, &engine, &list, x, y, ctx);
        });
        buffer_list.add_controller(g);
    }

    // Chat view: selection > link > nick > channel name.
    {
        let state = state.clone();
        let engine = engine.clone();
        let v = view.clone();
        let g = secondary_click();
        g.connect_released(move |g, _, x, y| {
            let c = state.borrow().current_ctx();
            let base = MenuCtx {
                net: c.net,
                buffer: c.buffer.clone(),
                ..Default::default()
            };
            let buf = v.buffer();
            let ctx = if let Some((s, e)) = buf.selection_bounds() {
                Some(MenuCtx {
                    kind: "text",
                    text: buf.text(&s, &e, false).to_string(),
                    ..base
                })
            } else if let Some(url) = url_at(&v, x, y) {
                Some(MenuCtx {
                    kind: "url",
                    url,
                    ..base
                })
            } else if let Some(iter) = iter_at(&v, x, y) {
                let tagged = iter.tags().iter().find_map(|t| {
                    t.name()
                        .and_then(|n| n.strip_prefix("who:").map(String::from))
                });
                let word = word_at(&iter);
                if let Some(nick) = tagged {
                    // Use the user-list spelling if we know it.
                    let shown = state
                        .borrow()
                        .buffer(c.net, &c.buffer)
                        .and_then(|b| {
                            b.users
                                .get(&nick)
                                .map(|u| strip_prefix(c.net, u).to_string())
                        })
                        .unwrap_or(if word.is_empty() {
                            nick
                        } else {
                            strip_prefix(c.net, &word).to_string()
                        });
                    Some(MenuCtx {
                        kind: "nick",
                        nick: shown,
                        channel: c.buffer.clone(),
                        ..base
                    })
                } else if is_chan(c.net, &word) {
                    Some(MenuCtx {
                        kind: "channel",
                        channel: word,
                        ..base
                    })
                } else {
                    let known = state
                        .borrow()
                        .buffer(c.net, &c.buffer)
                        .and_then(|b| b.users.get(&fold(c.net, &word)).cloned());
                    known.map(|u| MenuCtx {
                        kind: "nick",
                        nick: strip_prefix(c.net, &u).to_string(),
                        channel: c.buffer.clone(),
                        ..base
                    })
                }
            } else {
                None
            };
            // Anywhere else: the menu of the buffer itself.
            let ctx = ctx.or_else(|| {
                let kind = state.borrow().buffer(c.net, &c.buffer).map(|b| b.kind)?;
                Some(match kind {
                    BufKind::Channel => MenuCtx {
                        kind: "channel",
                        net: c.net,
                        channel: c.buffer.clone(),
                        buffer: c.buffer.clone(),
                        ..Default::default()
                    },
                    BufKind::Query => MenuCtx {
                        kind: "query",
                        net: c.net,
                        nick: c.buffer.clone(),
                        buffer: c.buffer.clone(),
                        ..Default::default()
                    },
                    BufKind::Status if c.net != super::window::GLOBAL => MenuCtx {
                        kind: "network",
                        net: c.net,
                        buffer: STATUS.into(),
                        ..Default::default()
                    },
                    BufKind::Status => return None,
                })
            });
            if let Some(ctx) = ctx {
                g.set_state(gtk::EventSequenceState::Claimed);
                show(&state, &engine, &v, x, y, ctx);
            }
        });
        view.add_controller(g);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_expansion() {
        let ctx = MenuCtx {
            kind: "nick",
            net: 1,
            buffer: "#rust".into(),
            nick: "bob".into(),
            ..Default::default()
        };
        assert_eq!(
            expand(
                "/kick %n bye from %m on %N (%c) 100%%",
                &ctx,
                "me",
                "Libera"
            ),
            "/kick bob bye from me on Libera (#rust) 100%"
        );
        assert_eq!(expand("%x %", &ctx, "", ""), "%x %");
    }

    #[test]
    fn placeholder_validation() {
        let mut ctx = MenuCtx {
            kind: "nick",
            buffer: "#rust".into(),
            nick: "bob".into(),
            ..Default::default()
        };
        assert!(check_placeholders("/kick %n", &ctx).is_ok());
        ctx.nick = "* o".into();
        assert!(check_placeholders("/autoop add %n o %c", &ctx).is_err());
        assert!(check_placeholders("/topic %c", &ctx).is_ok());
        ctx.channel = "#a b".into();
        assert!(check_placeholders("/topic %c", &ctx).is_err());
    }
}
