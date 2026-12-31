//! Input-line extras: paste protection, Shift+Enter for multi-line input,
//! mIRC formatting keys, chat scrolling, jumping to activity, zoom, the
//! emoji picker shortcut, and `/alias` expansion.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use super::commands::{handle_input, Ctx};
use super::window::{switch_to_key, BufKind, Engine, Shared, State};

thread_local! {
    /// Nesting of alias expansion (aliases may call aliases, but not forever).
    static ALIAS_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Extra keys for the input line. Returns `Some` if the key was handled.
pub(super) fn key(
    state: &Shared,
    entry: &gtk::Entry,
    keyval: gdk::Key,
    mods: gdk::ModifierType,
) -> Option<glib::Propagation> {
    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
    let alt = mods.contains(gdk::ModifierType::ALT_MASK);
    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
    let stop = Some(glib::Propagation::Stop);

    if super::emoji_popup::key(state, entry, keyval, mods) {
        return stop;
    }
    // Shift+Enter: a line break (each line is sent as its own message).
    if shift && !ctrl && matches!(keyval, gdk::Key::Return | gdk::Key::KP_Enter) {
        insert_raw(entry, "\n");
        return stop;
    }
    if let Some(c) = format_code(keyval, mods) {
        insert_raw(entry, c);
        return stop;
    }
    // Scroll the chat from the input line.
    if matches!(keyval, gdk::Key::Page_Up | gdk::Key::Page_Down) && !ctrl {
        scroll_page(state, keyval == gdk::Key::Page_Up);
        return stop;
    }
    if ctrl && matches!(keyval, gdk::Key::Home | gdk::Key::End) {
        scroll_edge(state, keyval == gdk::Key::Home);
        return stop;
    }
    if alt && !ctrl {
        match keyval {
            // Alt+A: next buffer with activity (highlights first).
            gdk::Key::a | gdk::Key::A => {
                jump_to_activity(state);
                return stop;
            }
            gdk::Key::Left | gdk::Key::Right => {
                relative(state, if keyval == gdk::Key::Left { -1 } else { 1 });
                return stop;
            }
            _ => {}
        }
    }
    None
}

/// mIRC formatting: Ctrl+B bold, Ctrl+K color, Ctrl+I italic,
/// Ctrl+U underline, Ctrl+R reverse, Ctrl+O reset.
pub(super) fn format_code(keyval: gdk::Key, mods: gdk::ModifierType) -> Option<&'static str> {
    use gdk::ModifierType as M;
    if mods & (M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK) != M::CONTROL_MASK {
        return None;
    }
    match keyval {
        gdk::Key::b => Some("\x02"),
        gdk::Key::k => Some("\x03"),
        gdk::Key::i => Some("\x1d"),
        gdk::Key::u => Some("\x1f"),
        gdk::Key::r => Some("\x16"),
        gdk::Key::o => Some("\x0f"),
        _ => None,
    }
}

/// Insert `text` at the cursor without triggering paste protection.
pub(super) fn insert_raw(entry: &gtk::Entry, text: &str) {
    BYPASS.with(|b| b.set(true));
    let mut pos = entry.position();
    entry.insert_text(text, &mut pos);
    entry.set_position(pos);
    BYPASS.with(|b| b.set(false));
}

thread_local! {
    static BYPASS: Cell<bool> = const { Cell::new(false) };
}

fn scroll_page(state: &Shared, up: bool) {
    let adj = state.borrow().w.scroller.vadjustment();
    if up {
        state.borrow().w.follow.set(false);
    }
    let step = adj.page_size() * 0.9;
    let v = if up {
        adj.value() - step
    } else {
        adj.value() + step
    };
    let end = adj.upper() - adj.page_size();
    if !up && v >= end - 4.0 {
        // Paging down to the end resumes following the newest line.
        state.borrow().w.follow.set(true);
    }
    adj.set_value(v.clamp(adj.lower(), end));
}

fn scroll_edge(state: &Shared, top: bool) {
    let adj = state.borrow().w.scroller.vadjustment();
    // Home stops following; End resumes it.
    state.borrow().w.follow.set(!top);
    adj.set_value(if top {
        adj.lower()
    } else {
        adj.upper() - adj.page_size()
    });
}

pub(super) fn relative(state: &Shared, delta: i32) {
    let names = super::layout::ordered_keys(&state.borrow());
    if names.is_empty() {
        return;
    }
    let cur = state.borrow().current.clone();
    let idx = names.iter().position(|n| *n == cur).unwrap_or(0) as i32;
    let next = (idx + delta).rem_euclid(names.len() as i32) as usize;
    switch_to_key(state, &names[next]);
}

/// The buffer to jump to with Alt+A: highlights, then private messages,
/// then messages, then other activity — in list order after the current one.
fn next_active(st: &State) -> Option<String> {
    let keys = super::layout::ordered_keys(st);
    let cur = keys.iter().position(|k| *k == st.current).unwrap_or(0);
    let rotated = keys.iter().cycle().skip(cur + 1).take(keys.len());
    let rank = |k: &String| -> Option<u8> {
        let b = st.buffers.get(k)?;
        if *k == st.current {
            return None;
        }
        if b.highlights > 0 {
            Some(0)
        } else if b.unread > 0 && b.kind == BufKind::Query {
            Some(1)
        } else if b.unread > 0 {
            Some(2)
        } else if b.low > 0 {
            Some(3)
        } else {
            None
        }
    };
    rotated
        .filter_map(|k| rank(k).map(|r| (r, k)))
        .min_by_key(|(r, _)| *r)
        .map(|(_, k)| k.clone())
}

pub(super) fn jump_to_activity(state: &Shared) {
    let target = next_active(&state.borrow());
    match target {
        Some(k) => switch_to_key(state, &k),
        None => super::window::toast(state, "No activity"),
    }
}

/// Window-wide shortcuts: zoom, emoji picker.
pub(super) fn wire_window_keys(state: &Shared) {
    let (window, emoji) = {
        let st = state.borrow();
        (st.w.window.clone(), st.w.emoji_button.clone())
    };
    let keys = gtk::ShortcutController::new();
    keys.set_scope(gtk::ShortcutScope::Global);
    let add = |trigger: &str, f: Box<dyn Fn()>| {
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(trigger),
            Some(gtk::CallbackAction::new(move |_, _| {
                f();
                glib::Propagation::Stop
            })),
        ));
    };
    for (trigger, delta) in [
        ("<Control>plus", 10),
        ("<Control>equal", 10),
        ("<Control>KP_Add", 10),
        ("<Control>minus", -10),
        ("<Control>KP_Subtract", -10),
        ("<Control>0", 0),
    ] {
        let s = state.clone();
        add(trigger, Box::new(move || zoom(&s, delta)));
    }
    add(
        "<Control>period",
        Box::new(move || {
            if emoji.is_visible() {
                emoji.popup();
            }
        }),
    );
    window.add_controller(keys);
}

/// Change the chat zoom by `delta` percent (0 = reset); saved with the layout.
pub(super) fn zoom(state: &Shared, delta: i32) {
    let pct = {
        let mut st = state.borrow_mut();
        let z = &mut st.config.interface.zoom_percent;
        *z = if delta == 0 {
            100
        } else {
            (*z as i32 + delta).clamp(50, 300) as u32
        };
        let pct = *z;
        st.layout_dirty = true;
        pct
    };
    super::view_css::apply(&state.borrow().config);
    super::window::apply_columns(state);
    super::window::toast(state, &format!("Zoom {pct}%"));
}

/// Paste protection: a paste of many lines asks first (send as is, join
/// into one line, edit, or cancel).
pub(super) fn wire_paste_guard(state: &Shared, engine: &Engine) {
    let entry = state.borrow().w.entry.clone();
    let Some(editable) = entry.delegate() else {
        return;
    };
    let weak = Rc::downgrade(state);
    let engine = engine.clone();
    editable.connect_insert_text(move |ed, text, _pos| {
        if BYPASS.with(|b| b.get()) || !text.contains('\n') {
            return;
        }
        let Some(state) = weak.upgrade() else { return };
        let threshold = state.borrow().config.interface.paste_confirm_lines;
        let lines: Vec<String> = text
            .lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();
        let n = lines.iter().filter(|l| !l.trim().is_empty()).count();
        // A multi-line paste that starts with a /command always asks.
        let command = lines
            .iter()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.starts_with('/'));
        if !command && (threshold == 0 || (n as u32) < threshold.max(2)) {
            return;
        }
        ed.stop_signal_emission_by_name("insert-text");
        let text = text.to_string();
        let engine = engine.clone();
        glib::idle_add_local_once(move || confirm_paste(&state, &engine, text, n));
    });
}

fn confirm_paste(state: &Shared, engine: &Engine, text: String, n: usize) {
    let (window, entry) = {
        let st = state.borrow();
        (st.w.window.clone(), st.w.entry.clone())
    };
    let preview: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(6)
        .collect();
    let mut body = preview
        .iter()
        .map(|l| {
            if l.chars().count() > 80 {
                format!("{}…", l.chars().take(80).collect::<String>())
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if n > preview.len() {
        body.push_str(&format!("\n… and {} more", n - preview.len()));
    }
    let alert = adw::AlertDialog::new(Some(&format!("Paste {n} lines?")), Some(&body));
    alert.add_responses(&[
        ("cancel", "Cancel"),
        ("edit", "Edit First"),
        ("join", "Join into One Line"),
        ("send", &format!("Send {n} Lines")),
    ]);
    alert.set_response_appearance("send", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("send"));
    alert.set_close_response("cancel");
    let state = state.clone();
    let engine = engine.clone();
    alert.connect_response(None, move |_, r| {
        match r {
            "send" => {
                // Whatever was typed before goes first, then the pasted lines.
                let before = entry.text().to_string();
                entry.set_text("");
                let ctx = state.borrow().current_ctx();
                // Only what was typed before may be a command; pasted
                // lines are always sent as text.
                let pasted_first = before.trim().is_empty();
                let all = if pasted_first {
                    text.clone()
                } else {
                    format!("{before}\n{text}")
                };
                for (i, l) in super::commands::multiline_safe(&all)
                    .into_iter()
                    .enumerate()
                {
                    let l = if i == 0 && pasted_first && l.starts_with('/') && !l.starts_with("//")
                    {
                        format!("/{l}")
                    } else {
                        l
                    };
                    handle_input(&state, &engine, &ctx, &l);
                }
            }
            "join" => {
                let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
                insert_raw(&entry, &joined);
            }
            "edit" => insert_raw(&entry, text.trim_end_matches('\n')),
            _ => {}
        }
        entry.grab_focus();
    });
    alert.present(Some(&window));
}

/// Run `/name args` if `name` is an alias. Returns true if it was one.
pub(super) fn run_alias(
    state: &Shared,
    engine: &Engine,
    ctx: &Ctx,
    name: &str,
    args: &str,
) -> bool {
    let body = state.borrow().config.interface.aliases.get(name).cloned();
    let Some(body) = body else { return false };
    if ALIAS_DEPTH.with(|d| d.get()) >= 8 {
        super::window::sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            &format!("/{name}: aliases nested too deeply"),
        );
        return true;
    }
    let (nick, network) = {
        let st = state.borrow();
        (st.nick(ctx.net), st.net_name(ctx.net))
    };
    let lines = crate::interface::expand_alias(
        &body,
        args,
        &[
            ("nick", &nick),
            ("chan", &ctx.buffer),
            ("buffer", &ctx.buffer),
            ("network", &network),
        ],
    );
    ALIAS_DEPTH.with(|d| d.set(d.get() + 1));
    for l in lines {
        handle_input(state, engine, ctx, &l);
    }
    ALIAS_DEPTH.with(|d| d.set(d.get() - 1));
    true
}

/// `/alias [name [expansion]]`, `/unalias <name>`.
pub(super) fn alias_command(state: &Shared, engine: &Engine, ctx: &Ctx, remove: bool, args: &str) {
    use super::window::{sys, sys_err};
    let (name, body) = match args.trim().split_once(char::is_whitespace) {
        Some((n, b)) => (n, b.trim()),
        None => (args.trim(), ""),
    };
    let name = name.trim_start_matches('/').to_lowercase();
    let mut cfg = state.borrow().config.clone();
    if remove {
        if cfg.interface.aliases.remove(&name).is_none() {
            return sys_err(state, ctx.net, &ctx.buffer, &format!("No alias /{name}"));
        }
        super::window::apply_config(state, engine, cfg);
        return sys(
            state,
            ctx.net,
            &ctx.buffer,
            &format!("Removed alias /{name}"),
        );
    }
    if name.is_empty() {
        if cfg.interface.aliases.is_empty() {
            sys(state, ctx.net, &ctx.buffer, "No aliases. /alias <name> <expansion> — $1…$9, $2- (rest), $*, $nick, $chan, $network; ; separates commands");
        }
        for (n, b) in &cfg.interface.aliases {
            sys(state, ctx.net, &ctx.buffer, &format!("  /{n} → {b}"));
        }
        return;
    }
    if body.is_empty() {
        return match cfg.interface.aliases.get(&name) {
            Some(b) => sys(state, ctx.net, &ctx.buffer, &format!("/{name} → {b}")),
            None => sys_err(state, ctx.net, &ctx.buffer, &format!("No alias /{name}")),
        };
    }
    if matches!(name.as_str(), "alias" | "unalias") {
        return sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            "That name is taken by a built-in command",
        );
    }
    cfg.interface.aliases.insert(name.clone(), body.to_string());
    super::window::apply_config(state, engine, cfg);
    sys(state, ctx.net, &ctx.buffer, &format!("/{name} → {body}"));
}
