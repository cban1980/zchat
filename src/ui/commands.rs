//! The input line: history, nick completion, plain messages and `/commands`.

use std::time::Instant;

use adw::prelude::*;
use gtk::{gdk, glib};

use super::window::{
    close_network, connect_network, ensure_buffer, open_preferences, open_url, print,
    remove_buffer, send_to, set_script_context, start_connect, switch_to, switch_to_key, sys,
    sys_err, trust_cert, BufKind, Completion, Engine, Part, Shared, GLOBAL, STATUS,
};
use crate::config::Network;
use crate::event::{ClientCommand, ConnectParams, NetId};
use crate::irc::is_channel;

/// Where a command runs: which network, and which buffer of it.
#[derive(Clone, Debug)]
pub(super) struct Ctx {
    pub net: NetId,
    pub buffer: String,
}

/// Help text for built-in commands: (usage, description).
pub(super) const BUILTIN_HELP: &[(&str, &str)] = &[
    (
        "/server <name|host> [port] [-tls] [nick]",
        "connect to a configured network or any host",
    ),
    (
        "/newserver <name|host> [port] [-tls]",
        "open an additional network connection",
    ),
    (
        "/connect [network]",
        "connect to a configured network (default if omitted)",
    ),
    ("/networks", "list configured networks"),
    ("/reconnect", "reconnect to the current network"),
    (
        "/disconnect",
        "disconnect this network (and cancel auto-reconnect)",
    ),
    (
        "/trustcert [fingerprint]",
        "pin the last rejected (or given) TLS certificate",
    ),
    (
        "/certfp",
        "show your client certificate's fingerprint (for NickServ CERT ADD)",
    ),
    ("/join #chan [key]  (/j)", "join a channel"),
    ("/part [#chan] [reason]  (/leave)", "leave a channel"),
    ("/cycle [#chan]", "part and rejoin a channel"),
    ("/msg <target> <text>", "send a message"),
    ("/query <nick> [text]", "open a private buffer"),
    ("/me <action>", "send an action"),
    ("/notice <target> <text>", "send a notice"),
    (
        "/ctcp <nick> <cmd> [args]",
        "send a CTCP request (VERSION, PING, TIME…)",
    ),
    ("/nick <newnick>", "change nickname"),
    ("/away [message]  /back", "set or clear away status"),
    ("/topic [text]", "show or set the topic"),
    ("/mode [target] <modes>", "set channel or user modes"),
    ("/umode <modes>", "set your own user modes"),
    (
        "/op /deop /voice /devoice /hop /dehop <nicks…>",
        "change member status",
    ),
    ("/kick <nick> [reason]", "kick from the current channel"),
    ("/ban <nick|mask>  /unban <mask>", "ban or unban"),
    ("/kickban <nick> [reason]  (/kb)", "ban *!*@host and kick"),
    ("/invite <nick> [#chan]", "invite someone"),
    (
        "/whois <nick>  /whowas <nick>  /who <mask>",
        "look someone up",
    ),
    ("/names [#chan]", "list members"),
    ("/list [args]", "browse the server's channel list"),
    (
        "/ignore [mask]  /unignore <mask>",
        "manage the ignore list (nick or nick!user@host globs)",
    ),
    ("/quit [reason]", "quit IRC"),
    ("/raw <line>  (/quote)", "send a raw IRC line"),
    (
        "/close",
        "close the current buffer (on a network's status: close the network)",
    ),
    (
        "/say <text>",
        "send text as a message, even if it starts with /",
    ),
    (
        "/copy <text>  /openurl <url>",
        "copy to clipboard / open a link",
    ),
    ("/clear", "clear the current buffer"),
    ("/buffer <n|name>", "jump to a buffer by number or name (alias /buf)"),
    ("/buffer move <n>", "move the current buffer to position n"),
    (
        "/buffer notify [all|highlights|mute]",
        "this buffer's notification level  (/mute, /unmute)",
    ),
    (
        "/filter [on|off|default]",
        "smart filter: hide joins/parts/quits of people who haven't spoken recently, in this buffer",
    ),
    ("/find [text]  (/search)", "find in this buffer (Ctrl+F)"),
    ("/lastlog <text>", "print the lines of this buffer that contain text"),
    ("/urls", "list the links posted in this buffer"),
    ("/allread", "mark every buffer as read"),
    (
        "/alias [name [expansion]]  /unalias <name>",
        "define a command: $1…$9, $2- (rest), $*, $nick, $chan, $network; ; separates commands",
    ),
    ("/prefs", "open Preferences"),
    ("/theme [name|list|reload]", "show, switch or reload color themes"),
    ("/core", "bouncer core settings and server setup"),
    (
        "/autoop [list|add|del] [#chan]",
        "per-channel auto-op/voice list (current channel by default)",
    ),
    (
        "/chanset [#chan] [members|autoop|bans]",
        "channel settings window: modes, topic, members with hosts, auto-op list, bans",
    ),
    (
        "/detach",
        "close zchat, leaving the core connected (bouncer mode)",
    ),
    (
        "/editnet [network]",
        "edit a network's servers and overrides",
    ),
    ("/rb <ruby code>", "evaluate Ruby (in the script console's context)"),
    ("/load <file.rb>", "load (or reload) a Ruby script"),
    ("/scripts", "open the Script Manager"),
    (
        "/script [list|load|unload|reload|enable|disable|install|edit] [name]",
        "manage scripts from the input line; install adds a bundled example",
    ),
    ("/reload", "reload all scripts"),
];

pub(super) fn wire(state: &Shared, engine: &Engine) {
    let (entry, list, nick_button) = {
        let st = state.borrow();
        (
            st.w.entry.clone(),
            st.w.buffer_list.clone(),
            st.w.nick_button.clone(),
        )
    };

    // Switching buffers from the sidebar.
    {
        let state = state.clone();
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let name = row.widget_name().to_string();
            let same = state
                .try_borrow()
                .map(|s| s.current == name)
                .unwrap_or(true);
            if !same {
                switch_to_key(&state, &name);
                if let Ok(st) = state.try_borrow() {
                    st.w.entry.grab_focus();
                }
            }
        });
    }

    // Submitting input.
    {
        let state = state.clone();
        let engine = engine.clone();
        entry.connect_activate(move |e| {
            let line = e.text().to_string();
            e.set_text("");
            if line.is_empty() {
                return;
            }
            let (ctx, was_auto_away) = {
                let mut st = state.borrow_mut();
                let ctx = st.current_ctx();
                let max = st.config.behavior.input_history_size.max(1);
                push_history(&mut st.history, &line, max);
                let cur = st.current.clone();
                if let Some(b) = st.buffers.get_mut(&cur) {
                    push_history(&mut b.history, &line, max);
                    b.draft.clear();
                }
                st.history_pos = None;
                st.completion = None;
                st.last_input = Instant::now();
                let mut back = Vec::new();
                for (id, n) in st.nets.iter_mut() {
                    if std::mem::replace(&mut n.auto_away, false) {
                        back.push(*id);
                    }
                }
                (ctx, back)
            };
            for id in was_auto_away {
                send_to(&state, id, ClientCommand::Raw("AWAY".into()));
            }
            // Several lines (Shift+Enter, a paste): only the first may be a
            // command; the rest are sent as text, so a pasted "/rb …" line
            // can't run code. Scripts' :input modifiers may rewrite or drop
            // each line first.
            for l in multiline_safe(&line) {
                let info = [("network", state.borrow().net_name(ctx.net))];
                if let Some(l) = crate::scripting::modify("input", ctx.net, &ctx.buffer, &l, &info)
                {
                    if !l.is_empty() {
                        handle_input(&state, &engine, &ctx, &l);
                    }
                }
            }
        });
    }

    // History (Up/Down), nick completion (Tab), buffer switching (Alt+1..9, Ctrl+PgUp/PgDn).
    {
        let state = state.clone();
        let entry_c = entry.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, keyval, _, mods| {
            if let Some(p) = super::input::key(&state, &entry_c, keyval, mods) {
                return p;
            }
            if mods.contains(gdk::ModifierType::ALT_MASK) {
                if let Some(n) = keyval
                    .to_unicode()
                    .and_then(|c| c.to_digit(10))
                    .filter(|n| *n > 0)
                {
                    switch_nth(&state, n as usize - 1);
                    return glib::Propagation::Stop;
                }
            }
            if mods.contains(gdk::ModifierType::CONTROL_MASK)
                && matches!(keyval, gdk::Key::Page_Up | gdk::Key::Page_Down)
            {
                super::input::relative(&state, if keyval == gdk::Key::Page_Up { -1 } else { 1 });
                return glib::Propagation::Stop;
            }
            match keyval {
                gdk::Key::Tab => {
                    complete_nick(&state, &entry_c);
                    glib::Propagation::Stop
                }
                gdk::Key::Up | gdk::Key::Down => {
                    // Up/Down: this buffer's history; Ctrl+Up/Down: all buffers.
                    let mut st = state.borrow_mut();
                    let global = mods.contains(gdk::ModifierType::CONTROL_MASK)
                        || !st.config.interface.history_per_buffer;
                    let list = if global {
                        st.history.clone()
                    } else {
                        st.cur().map(|b| b.history.clone()).unwrap_or_default()
                    };
                    if list.is_empty() {
                        return glib::Propagation::Stop;
                    }
                    let len = list.len();
                    let pos = match (keyval == gdk::Key::Up, st.history_pos) {
                        (true, None) => Some(len - 1),
                        (true, Some(p)) => Some(p.min(len).saturating_sub(1)),
                        (false, Some(p)) if p + 1 < len => Some(p + 1),
                        (false, _) => None,
                    };
                    st.history_pos = pos;
                    let text = pos.and_then(|p| list.get(p).cloned()).unwrap_or_default();
                    drop(st);
                    entry_c.set_text(&text);
                    entry_c.set_position(-1);
                    glib::Propagation::Stop
                }
                _ => {
                    if let Ok(mut st) = state.try_borrow_mut() {
                        st.completion = None;
                    }
                    glib::Propagation::Proceed
                }
            }
        });
        entry.add_controller(keys);
    }

    // Click the nick button to prefill /nick.
    {
        let entry = entry.clone();
        nick_button.connect_clicked(move |_| {
            entry.set_text("/nick ");
            entry.grab_focus();
            entry.set_position(-1);
        });
    }
}

/// Lines of a multi-line input: the first as typed, later lines that start
/// with "/" escaped as "//" (sent as text). Empty lines are dropped.
pub(super) fn multiline_safe(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, l) in text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .enumerate()
    {
        if i > 0 && l.starts_with('/') && !l.starts_with("//") {
            out.push(format!("/{l}"));
        } else {
            out.push(l.to_string());
        }
    }
    out
}

/// Commands a script may run while attached to a core (the core can send
/// script events too): nothing that loads or evaluates code.
pub(super) fn safe_from_core(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('/') else {
        return true;
    };
    if rest.starts_with('/') {
        return true;
    }
    let cmd = rest.split_whitespace().next().unwrap_or("").to_lowercase();
    !matches!(
        cmd.as_str(),
        "rb" | "ruby"
            | "load"
            | "reload"
            | "script"
            | "scripts"
            | "alias"
            | "unalias"
            | "core"
            | "bouncer"
            | "trustcert"
            | "server"
            | "newserver"
            | "prefs"
            | "preferences"
            | "settings"
    )
}

/// Append to an input history, skipping an immediate repeat.
fn push_history(h: &mut Vec<String>, line: &str, max: usize) {
    if h.last().map(String::as_str) != Some(line) {
        h.push(line.to_string());
    }
    if h.len() > max {
        h.drain(..h.len() - max);
    }
}

fn switch_nth(state: &Shared, n: usize) {
    let key = super::layout::ordered_keys(&state.borrow()).get(n).cloned();
    if let Some(k) = key {
        switch_to_key(state, &k);
    }
}

fn complete_nick(state: &Shared, entry: &gtk::Entry) {
    let text = entry.text().to_string();
    let cursor = (entry.position().max(0) as usize).min(text.chars().count());
    let byte_cursor = text
        .char_indices()
        .nth(cursor)
        .map(|(i, _)| i)
        .unwrap_or(text.len());

    let mut st = state.borrow_mut();
    if st.completion.is_none() {
        let start = text[..byte_cursor].rfind(' ').map(|i| i + 1).unwrap_or(0);
        let prefix = text[start..byte_cursor].to_lowercase();
        if prefix.is_empty() {
            return;
        }
        let mut candidates: Vec<String> = if let Some(p) = prefix.strip_prefix('/') {
            // Complete command names.
            BUILTIN_HELP
                .iter()
                .flat_map(|(u, _)| {
                    u.split_whitespace()
                        .filter(|w| w.starts_with('/'))
                        .map(|w| w.trim_matches(['(', ')']))
                })
                .filter(|c| c[1..].starts_with(p))
                .map(String::from)
                .collect()
        } else if prefix.len() >= 3 && prefix.starts_with(':') {
            // :shortcode → emoji (the whole word is replaced by the emoji).
            super::emoji::complete(&prefix[1..])
                .into_iter()
                .map(|(_, e)| e.to_string())
                .collect()
        } else if prefix.starts_with('#') {
            let net = st.cur().map(|b| b.net).unwrap_or(GLOBAL);
            st.buffers
                .values()
                .filter(|b| b.net == net && b.kind == BufKind::Channel)
                .map(|b| b.name.clone())
                .filter(|n| n.to_lowercase().starts_with(&prefix))
                .collect()
        } else {
            let Some(b) = st.cur() else { return };
            b.users
                .values()
                .map(|u| super::window::strip_prefix(u).to_string())
                .filter(|u| u.to_lowercase().starts_with(&prefix))
                .collect()
        };
        if !prefix.starts_with(':') {
            candidates.sort_by_key(|c| c.to_lowercase());
        }
        candidates.dedup();
        // Scripts may add, drop or reorder candidates.
        let (net, buf) = st
            .cur()
            .map(|b| (b.net, b.name.clone()))
            .unwrap_or((GLOBAL, STATUS.into()));
        drop(st);
        let word = text[start..byte_cursor].to_string();
        candidates = crate::scripting::complete(net, &buf, &word, candidates);
        st = state.borrow_mut();
        if candidates.is_empty() {
            return;
        }
        st.completion = Some(Completion {
            prefix_start: start,
            candidates,
            index: 0,
        });
    } else if let Some(c) = st.completion.as_mut() {
        c.index = (c.index + 1) % c.candidates.len();
    }
    let c = st.completion.as_ref().unwrap();
    let word = &c.candidates[c.index];
    let is_nick = !word.starts_with('/')
        && !word.starts_with('#')
        && word
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || "[]\\`_^{|}-".contains(ch));
    let suffix = if c.prefix_start == 0 && is_nick {
        st.config.behavior.completion_suffix.clone()
    } else {
        " ".into()
    };
    let new_text = format!("{}{}{}", &text[..c.prefix_start], word, suffix);
    drop(st);
    entry.set_text(&new_text);
    entry.set_position(-1);
}

pub(super) fn handle_input(state: &Shared, engine: &Engine, ctx: &Ctx, line: &str) {
    // "//text" sends a literal line starting with "/".
    if let Some(rest) = line.strip_prefix('/') {
        if !rest.starts_with('/') {
            let (cmd, args) = rest.split_once(' ').unwrap_or((rest, ""));
            run_command(state, engine, ctx, &cmd.to_lowercase(), args.trim());
            return;
        }
        say(state, engine, ctx, rest);
        return;
    }
    say(state, engine, ctx, line);
}

/// Send a message to the context buffer.
fn say(state: &Shared, engine: &Engine, ctx: &Ctx, text: &str) {
    let (kind, nick, connected) = {
        let st = state.borrow();
        (
            st.buffer(ctx.net, &ctx.buffer).map(|b| b.kind),
            st.nick(ctx.net),
            st.connected(ctx.net),
        )
    };

    // Scripts may intercept outgoing input.
    if let Some(eng) = engine.borrow().as_ref() {
        set_script_context(state, eng, ctx.net, &ctx.buffer);
        if eng.dispatch(
            "input",
            &[("text", text.to_string()), ("buffer", ctx.buffer.clone())],
        ) {
            return;
        }
    }
    // A script-owned buffer takes its own input.
    if crate::scripting::buffer_input(ctx.net, &ctx.buffer, text) {
        return;
    }

    if kind == Some(BufKind::Status) || kind.is_none() {
        sys_err(
            state,
            ctx.net,
            STATUS,
            "Not a channel or query. Use /join #channel or /msg nick text.",
        );
        return;
    }
    if !connected {
        sys_err(state, ctx.net, &ctx.buffer, "Not connected.");
        return;
    }
    let replaced;
    let text = if state.borrow().behavior(ctx.net).replace_emoji_shortcodes {
        replaced = super::emoji::replace_shortcodes(text);
        replaced.as_str()
    } else {
        text
    };
    send_to(
        state,
        ctx.net,
        ClientCommand::Privmsg {
            target: ctx.buffer.clone(),
            text: text.to_string(),
        },
    );
    print(
        state,
        ctx.net,
        &ctx.buffer,
        &[Part::Nick(&nick), Part::Tab, Part::Body(text, "self")],
        false,
    );
}

fn usage(state: &Shared, ctx: &Ctx, u: &str) {
    sys_err(state, ctx.net, &ctx.buffer, &format!("usage: {u}"));
}

/// Apply a member-status mode (+o, -v, …) to several nicks, max 4 per line.
fn member_mode(state: &Shared, ctx: &Ctx, sign: char, letter: char, nicks: &str) {
    let cur = ctx.buffer.as_str();
    if !is_channel(cur) {
        sys_err(state, ctx.net, cur, "Not in a channel.");
        return;
    }
    let nicks: Vec<&str> = nicks.split_whitespace().collect();
    if nicks.is_empty() {
        usage(
            state,
            ctx,
            &format!(
                "/{} <nick> [nick…]",
                if sign == '+' { "op" } else { "deop" }
            ),
        );
        return;
    }
    for chunk in nicks.chunks(4) {
        let modes: String = std::iter::once(sign)
            .chain(std::iter::repeat_n(letter, chunk.len()))
            .collect();
        send_to(
            state,
            ctx.net,
            ClientCommand::Raw(format!("MODE {cur} {modes} {}", chunk.join(" "))),
        );
    }
}

pub(super) fn run_command(state: &Shared, engine: &Engine, ctx: &Ctx, cmd: &str, args: &str) {
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let send = |_s: &Shared, c: ClientCommand| send_to(state, net, c);

    if super::input::run_alias(state, engine, ctx, cmd, args) {
        return;
    }
    match cmd {
        "help" => {
            sys(state, net, &cur, "Built-in commands:");
            for (u, d) in BUILTIN_HELP {
                sys(state, net, &cur, &format!("  {u:<46} {d}"));
            }
            if let Some(eng) = engine.borrow().as_ref() {
                let cmds = eng.commands();
                if !cmds.is_empty() {
                    sys(state, net, &cur, "Script commands:");
                    for (name, help) in cmds {
                        sys(
                            state,
                            net,
                            &cur,
                            &format!("  /{name:<45} {}", help.unwrap_or_default()),
                        );
                    }
                }
            }
            if let Some(aliases) =
                Some(state.borrow().config.interface.aliases.clone()).filter(|a| !a.is_empty())
            {
                sys(state, net, &cur, "Aliases:");
                for (n, b) in aliases {
                    sys(state, net, &cur, &format!("  /{n:<45} {b}"));
                }
            }
            sys(state, net, &cur, "Keys: Tab completes nicks/#channels//commands, Up/Down history (Ctrl: all buffers), Alt+1…9 / Alt+←→ / Ctrl+PgUp/PgDn switch buffers, Alt+A next activity, Ctrl+F find, PgUp/PgDn scroll, Shift+Enter new line, Ctrl+B/K/I/U/R/O formatting, Ctrl+±/0 zoom.");
        }
        "server" | "newserver" => {
            let Some(host) = words.next() else {
                return usage(
                    state,
                    ctx,
                    &format!("/{cmd} <name|host> [port] [-tls] [nick]"),
                );
            };
            // /server reuses this buffer's network slot; /newserver opens another.
            let slot = if cmd == "server" && net != GLOBAL {
                Some(net)
            } else {
                None
            };
            let mut cfg = state.borrow().config.clone();
            let rest: Vec<&str> = words.collect();
            // A configured network (by name or server host) with no extra args.
            if rest.is_empty() && cfg.network(host).is_some() {
                let mut params = ConnectParams::new(&cfg, cfg.network(host).unwrap());
                if let Some(i) = params
                    .network
                    .servers
                    .iter()
                    .position(|s| s.host.eq_ignore_ascii_case(host))
                {
                    params.server_index = i;
                }
                start_connect(state, slot.or_else(|| new_slot(state)), params);
                return;
            }
            let mut addr = crate::config::ServerAddr::new(host, 6667, false);
            let mut port: Option<u16> = None;
            let mut nick: Option<String> = None;
            for w in &rest {
                if *w == "-tls" || *w == "-ssl" {
                    addr.tls = true;
                } else if *w == "-notls" {
                    addr.tls = false;
                } else if let Some(p) = w.strip_prefix('+').and_then(|p| p.parse().ok()) {
                    port = Some(p);
                    addr.tls = true;
                } else if let Ok(p) = w.parse() {
                    port = Some(p);
                } else {
                    nick = Some(w.to_string());
                }
            }
            addr.port = port.unwrap_or(if addr.tls { 6697 } else { 6667 });
            let mut netcfg = match cfg.network_by_host(host) {
                Some(n) => n.clone(),
                None => {
                    let n = Network {
                        name: host.to_string(),
                        servers: vec![addr.clone()],
                        autojoin: vec![],
                        ..Network::default()
                    };
                    if cfg.behavior.save_adhoc_servers {
                        cfg.networks.push(n.clone());
                        super::window::apply_config(state, engine, cfg.clone());
                        sys(
                            state,
                            net,
                            &cur,
                            &format!(
                                "Saved {} to your network list (Preferences → Networks to edit).",
                                addr.label()
                            ),
                        );
                    }
                    n
                }
            };
            // Use exactly the requested address first.
            netcfg
                .servers
                .retain(|s| !s.host.eq_ignore_ascii_case(host));
            netcfg.servers.insert(0, addr);
            if nick.is_some() {
                netcfg.nick = nick;
            }
            let params = ConnectParams::new(&cfg, &netcfg);
            start_connect(state, slot.or_else(|| new_slot(state)), params);
        }
        "connect" => {
            let name = match words.next() {
                Some(n) => Some(n.to_string()),
                None => state
                    .borrow()
                    .config
                    .default_network()
                    .map(|n| n.name.clone()),
            };
            match name {
                Some(n) if connect_network(state, &n, false) => {}
                Some(n) => sys_err(
                    state,
                    net,
                    &cur,
                    &format!("No network named {n}. /networks lists them."),
                ),
                None => sys_err(
                    state,
                    net,
                    &cur,
                    "No networks configured — add one in Preferences.",
                ),
            }
        }
        "networks" => {
            let (nets, open) = {
                let st = state.borrow();
                (
                    st.config.networks.clone(),
                    st.nets
                        .values()
                        .filter(|n| n.connected)
                        .map(|n| n.name.to_lowercase())
                        .collect::<Vec<_>>(),
                )
            };
            for n in nets {
                let mark = if open.contains(&n.name.to_lowercase()) {
                    "●"
                } else {
                    " "
                };
                let servers = n
                    .servers
                    .iter()
                    .map(|s| s.label())
                    .collect::<Vec<_>>()
                    .join(", ");
                sys(
                    state,
                    net,
                    &cur,
                    &format!(
                        "{mark} {}  {servers}{}",
                        n.name,
                        if n.autoconnect { "  [autoconnect]" } else { "" }
                    ),
                );
            }
        }
        "reconnect" => {
            let params = state.borrow().nets.get(&net).and_then(|n| n.params.clone());
            match params {
                Some(p) => {
                    // Prefer fresh settings if the network is configured.
                    let cfg = state.borrow().config.clone();
                    let p = cfg
                        .network(&p.network.name)
                        .map(|n| ConnectParams::new(&cfg, n))
                        .unwrap_or(p);
                    start_connect(state, Some(net), p);
                }
                None => sys_err(state, net, &cur, "No network to reconnect to here."),
            }
        }
        "trustcert" => trust_cert(state, engine, net, words.next()),
        "certfp" => {
            let name = state.borrow().net_name(net);
            let path = state
                .borrow()
                .config
                .network(&name)
                .map(|n| n.tls_client_cert.clone())
                .unwrap_or_default();
            if path.trim().is_empty() {
                return sys_err(state, net, &cur, "No client certificate configured for this network (Preferences → Networks → TLS).");
            }
            match crate::irc::tls::client_cert_fingerprint(&path) {
                Ok(fp) => sys(state, net, &cur, &format!("Client certificate SHA-256 (CertFP): {fp} — e.g. /msg NickServ CERT ADD {fp}")),
                Err(e) => sys_err(state, net, &cur, &format!("{e:#}")),
            }
        }
        "disconnect" => send(state, ClientCommand::Disconnect),
        "join" | "j" => {
            let Some(ch) = words.next() else {
                return usage(state, ctx, "/join #channel [key]");
            };
            let ch = if is_channel(ch) {
                ch.to_string()
            } else {
                format!("#{ch}")
            };
            match words.next() {
                Some(k) => raw(format!("JOIN {ch} {k}")),
                None => send(state, ClientCommand::Join(ch)),
            }
        }
        "part" | "leave" => {
            let (channel, reason) = match words.clone().next() {
                Some(w) if is_channel(w) => {
                    words.next();
                    (w.to_string(), words.collect::<Vec<_>>().join(" "))
                }
                _ => (cur.clone(), args.to_string()),
            };
            if !is_channel(&channel) {
                return sys_err(state, net, &cur, "Not in a channel.");
            }
            let reason = if reason.is_empty() {
                identity(state, net).part_message
            } else {
                reason
            };
            send(
                state,
                ClientCommand::Part {
                    channel,
                    reason: if reason.is_empty() {
                        None
                    } else {
                        Some(reason)
                    },
                },
            );
        }
        "cycle" | "rejoin" => {
            let ch = words.next().map(String::from).unwrap_or(cur.clone());
            if !is_channel(&ch) {
                return sys_err(state, net, &cur, "Not in a channel.");
            }
            raw(format!("PART {ch}"));
            raw(format!("JOIN {ch}"));
        }
        "msg" | "privmsg" => {
            let Some((target, text)) = args.split_once(' ') else {
                return usage(state, ctx, "/msg <target> <text>");
            };
            send(
                state,
                ClientCommand::Privmsg {
                    target: target.into(),
                    text: text.into(),
                },
            );
            let nick = state.borrow().nick(net);
            print(
                state,
                net,
                target,
                &[Part::Nick(&nick), Part::Tab, Part::Body(text, "self")],
                false,
            );
        }
        "query" => {
            let Some(n) = words.next() else {
                return usage(state, ctx, "/query <nick> [text]");
            };
            if net == GLOBAL {
                return sys_err(state, net, &cur, "Open a query from a network's buffer.");
            }
            ensure_buffer(state, net, n, BufKind::Query);
            switch_to(state, net, n);
            let text = words.collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                say(
                    state,
                    engine,
                    &Ctx {
                        net,
                        buffer: n.to_string(),
                    },
                    &text,
                );
            }
        }
        "me" | "action" => {
            let kind = state.borrow().buffer(net, &cur).map(|b| b.kind);
            if !matches!(kind, Some(BufKind::Channel) | Some(BufKind::Query)) {
                return sys_err(state, net, &cur, "Not a channel or query.");
            }
            send(
                state,
                ClientCommand::Privmsg {
                    target: cur.clone(),
                    text: format!("\x01ACTION {args}\x01"),
                },
            );
            let nick = state.borrow().nick(net);
            print(
                state,
                net,
                &cur,
                &[
                    Part::T("✱", "action"),
                    Part::Tab,
                    Part::Nick(&nick),
                    Part::T(" ", ""),
                    Part::Body(args, "action"),
                ],
                false,
            );
        }
        "notice" => {
            let Some((target, text)) = args.split_once(' ') else {
                return usage(state, ctx, "/notice <target> <text>");
            };
            send(
                state,
                ClientCommand::Notice {
                    target: target.into(),
                    text: text.into(),
                },
            );
            print(
                state,
                net,
                &cur,
                &[
                    Part::T(&format!("→ -{target}-"), "notice"),
                    Part::Tab,
                    Part::Body(text, ""),
                ],
                false,
            );
        }
        "ctcp" => {
            let (Some(target), Some(what)) = (words.next(), words.next()) else {
                return usage(state, ctx, "/ctcp <nick> <command> [args]");
            };
            let what = what.to_uppercase();
            let mut rest = words.collect::<Vec<_>>().join(" ");
            if what == "PING" && rest.is_empty() {
                rest = glib::real_time().to_string();
            }
            let body = if rest.is_empty() {
                what.clone()
            } else {
                format!("{what} {rest}")
            };
            send(
                state,
                ClientCommand::Privmsg {
                    target: target.into(),
                    text: format!("\x01{body}\x01"),
                },
            );
            sys(state, net, &cur, &format!("CTCP {what} sent to {target}"));
        }
        "nick" => match words.next() {
            Some(n) => {
                if state.borrow().connected(net) {
                    send(state, ClientCommand::Nick(n.into()));
                } else {
                    let mut st = state.borrow_mut();
                    match st.nets.get_mut(&net) {
                        Some(ns) => ns.nick = n.into(),
                        None => st.config.identity.nick = n.into(),
                    }
                    st.w.nick_button.set_label(n);
                }
            }
            None => usage(state, ctx, "/nick <newnick>"),
        },
        "away" => {
            let msg = if args.is_empty() {
                identity(state, net).away_message
            } else {
                args.to_string()
            };
            raw(format!(
                "AWAY :{}",
                if msg.is_empty() { "Away" } else { &msg }
            ));
        }
        "back" => {
            if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
                n.auto_away = false;
            }
            raw("AWAY".into());
        }
        "topic" => {
            let (chan, text) = match words.clone().next() {
                Some(w) if is_channel(w) => (w.to_string(), args[w.len()..].trim().to_string()),
                _ => (cur.clone(), args.to_string()),
            };
            if text.is_empty() {
                raw(format!("TOPIC {chan}"))
            } else {
                raw(format!("TOPIC {chan} :{text}"))
            }
        }
        "mode" => {
            if args.is_empty() {
                return raw(format!("MODE {cur}"));
            }
            let first = words.clone().next().unwrap_or("");
            if first.starts_with(['+', '-']) {
                raw(format!("MODE {cur} {args}"))
            } else {
                raw(format!("MODE {args}"))
            }
        }
        "umode" => {
            let me = state.borrow().nick(net);
            raw(format!("MODE {me} {args}"));
        }
        "op" => member_mode(state, ctx, '+', 'o', args),
        "deop" => member_mode(state, ctx, '-', 'o', args),
        "voice" => member_mode(state, ctx, '+', 'v', args),
        "devoice" => member_mode(state, ctx, '-', 'v', args),
        "hop" => member_mode(state, ctx, '+', 'h', args),
        "dehop" => member_mode(state, ctx, '-', 'h', args),
        "kick" | "k" => {
            let Some(nick) = words.next() else {
                return usage(state, ctx, "/kick <nick> [reason]");
            };
            let reason = words.collect::<Vec<_>>().join(" ");
            raw(format!(
                "KICK {cur} {nick} :{}",
                if reason.is_empty() { nick } else { &reason }
            ));
        }
        "ban" | "b" => {
            let Some(target) = words.next() else {
                return raw(format!("MODE {cur} +b"));
            };
            let mask = if target.contains(['!', '@', '*']) {
                target.to_string()
            } else {
                format!("{target}!*@*")
            };
            raw(format!("MODE {cur} +b {mask}"));
        }
        "unban" => {
            let Some(mask) = words.next() else {
                return usage(state, ctx, "/unban <mask>");
            };
            raw(format!("MODE {cur} -b {mask}"));
        }
        "kickban" | "kb" => {
            let Some(nick) = words.next() else {
                return usage(state, ctx, "/kickban <nick> [reason]");
            };
            let reason = words.collect::<Vec<_>>().join(" ");
            raw(format!("MODE {cur} +b {nick}!*@*"));
            raw(format!(
                "KICK {cur} {nick} :{}",
                if reason.is_empty() { "Banned" } else { &reason }
            ));
        }
        "invite" => {
            let Some(nick) = words.next() else {
                return usage(state, ctx, "/invite <nick> [#channel]");
            };
            let ch = words.next().map(String::from).unwrap_or(cur.clone());
            raw(format!("INVITE {nick} {ch}"));
        }
        "whois" | "wi" => {
            let Some(nick) = words.next() else {
                return usage(state, ctx, "/whois <nick>");
            };
            // "nick nick" asks the user's own server for idle time too.
            raw(format!("WHOIS {nick} {nick}"));
        }
        "whowas" => {
            let Some(nick) = words.next() else {
                return usage(state, ctx, "/whowas <nick>");
            };
            raw(format!("WHOWAS {nick}"));
        }
        "who" => raw(format!("WHO {}", if args.is_empty() { &cur } else { args })),
        "names" => raw(format!(
            "NAMES {}",
            if args.is_empty() { &cur } else { args }
        )),
        "list" => super::chanlist::open(state, net, args),
        "lastlog" => super::search::lastlog(state, net, &cur, args),
        "find" | "search" => super::search::find(state, args),
        "urls" | "links" => super::urls::open(state),
        "allread" => super::window::mark_all_read(state),
        "alias" => super::input::alias_command(state, engine, ctx, false, args),
        "unalias" => super::input::alias_command(state, engine, ctx, true, args),
        "mute" => notify_level(state, ctx, "mute"),
        "unmute" => notify_level(state, ctx, "all"),
        "filter" => filter_command(state, ctx, args),
        "ignore" => {
            if args.is_empty() {
                let list = state.borrow().config.behavior.ignore.clone();
                if list.is_empty() {
                    sys(state, net, &cur, "Ignore list is empty.");
                }
                for m in list {
                    sys(state, net, &cur, &format!("  ignoring {m}"));
                }
                return;
            }
            let mut cfg = state.borrow().config.clone();
            for m in args.split_whitespace() {
                if !cfg
                    .behavior
                    .ignore
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(m))
                {
                    cfg.behavior.ignore.push(m.to_string());
                }
            }
            super::window::apply_config(state, engine, cfg);
            sys(state, net, &cur, &format!("Now ignoring {args}"));
        }
        "unignore" => {
            let mut cfg = state.borrow().config.clone();
            let before = cfg.behavior.ignore.len();
            cfg.behavior
                .ignore
                .retain(|x| !args.split_whitespace().any(|m| x.eq_ignore_ascii_case(m)));
            if cfg.behavior.ignore.len() == before {
                return sys_err(state, net, &cur, &format!("{args} was not ignored"));
            }
            super::window::apply_config(state, engine, cfg);
            sys(state, net, &cur, &format!("No longer ignoring {args}"));
        }
        "quit" => {
            let reason = if args.is_empty() {
                identity(state, net).quit_message
            } else {
                args.into()
            };
            send(state, ClientCommand::Quit(Some(reason)));
        }
        "autoop" | "aop" => autoop_command(state, engine, net, &cur, args),
        "chanset" | "channelsettings" | "cs" => {
            // /chanset [#channel] [channel|members|autoop|bans]
            let mut chan = cur.clone();
            let mut page = None;
            for w in args.split_whitespace() {
                if is_channel(w) {
                    chan = w.to_string();
                } else {
                    page = Some(w);
                }
            }
            if !is_channel(&chan) {
                return usage(
                    state,
                    &Ctx {
                        net,
                        buffer: cur.clone(),
                    },
                    "/chanset [#channel] [members|autoop|bans] — run it in a channel or name one",
                );
            }
            super::chan_settings::open(state, engine, net, &chan, page);
        }
        "detach" => {
            if state.borrow().remote {
                let app = state.borrow().app.clone();
                app.quit();
            } else {
                sys_err(
                    state,
                    net,
                    &cur,
                    "/detach only applies when attached to a zchat core (bouncer mode).",
                );
            }
        }
        "core" | "bouncer" => super::core_setup::present(state, engine),
        "raw" | "quote" => raw(args.into()),
        "close" => {
            let kind = state.borrow().buffer(net, &cur).map(|b| (b.kind, b.joined));
            match kind {
                Some((BufKind::Status, _)) => close_network(state, net),
                Some((BufKind::Channel, true)) => {
                    send(
                        state,
                        ClientCommand::Part {
                            channel: cur.clone(),
                            reason: None,
                        },
                    );
                    remove_buffer(state, net, &cur);
                }
                _ => remove_buffer(state, net, &cur),
            }
        }
        "buffer" | "buf" => buffer_command(state, ctx, args),
        "clear" => {
            if let Some(b) = state.borrow_mut().buffer_mut(net, &cur) {
                super::activity::remove_marker(b);
                b.text.set_text("");
                b.last_day.clear();
            }
        }
        "say" => say(state, engine, ctx, args),
        "copy" => {
            if let Some(d) = gtk::gdk::Display::default() {
                d.clipboard().set_text(args);
            }
        }
        "openurl" | "url" => {
            if args.is_empty() {
                return usage(state, ctx, "/openurl <url>");
            }
            open_url(state, args);
        }
        "theme" => super::theme::command(state, engine, ctx.net, &ctx.buffer, args),
        "prefs" | "preferences" | "settings" => match args.split_whitespace().next() {
            Some(page) => super::window::open_preferences_page(state, engine, page),
            None => open_preferences(state, engine),
        },
        "editnet" | "netsettings" => {
            let name = if args.is_empty() {
                state.borrow().net_name(net)
            } else {
                args.to_string()
            };
            let (window, cfg) = {
                let st = state.borrow();
                (st.w.window.clone(), st.config.clone())
            };
            let (st2, eng2, opened) = (state.clone(), engine.clone(), cfg.clone());
            super::prefs::present_network(&window, &cfg, &name, move |c| {
                let c = super::window::keep_runtime_changes(c, &opened, &st2.borrow().config);
                super::window::apply_config(&st2, &eng2, c)
            });
        }
        "rb" | "ruby" => {
            let out = match engine.borrow().as_ref() {
                Some(eng) => {
                    set_script_context(state, eng, net, &cur);
                    eng.eval(args)
                }
                None => "Ruby scripting is disabled".into(),
            };
            print(
                state,
                net,
                &cur,
                &[
                    Part::T("rb»", "script"),
                    Part::Tab,
                    Part::T(args, ""),
                    Part::T("  ⇒ ", "script"),
                    Part::T(&out, "script"),
                ],
                false,
            );
        }
        "load" => {
            let path = std::path::PathBuf::from(expand_home(args));
            let res = match engine.borrow_mut().as_mut() {
                Some(e) => e.load_file(&path),
                None => Err("Ruby scripting is disabled".into()),
            };
            match res {
                Ok(()) => sys(state, net, &cur, &format!("Loaded {}", path.display())),
                Err(e) => sys_err(
                    state,
                    net,
                    &cur,
                    &format!(
                        "Could not load {}: {}",
                        path.display(),
                        e.lines().next().unwrap_or("")
                    ),
                ),
            }
        }
        "scripts" => super::scripts_ui::present(state, engine),
        "script" => super::scripts_ui::command(state, engine, ctx, args),
        "reload" => reload_scripts(state, engine),
        other => {
            // Script-defined command?
            let handled = match engine.borrow().as_ref() {
                Some(eng) => {
                    set_script_context(state, eng, net, &cur);
                    eng.run_command(other, args)
                }
                None => false,
            };
            if !handled {
                // HexChat behaviour: unknown commands are sent raw.
                let line = if args.is_empty() {
                    other.to_uppercase()
                } else {
                    format!("{} {args}", other.to_uppercase())
                };
                raw(line);
            }
        }
    }
}

/// Identity for a network slot (global settings + that network's overrides).
fn identity(state: &Shared, net: NetId) -> crate::config::Identity {
    let st = state.borrow();
    let name = st.net_name(net);
    match st.config.network(&name) {
        Some(n) => st.config.identity_for(n),
        None => st.config.identity.clone(),
    }
}

/// Apply input-related settings (emoji button) to the entry.
pub(super) fn apply_entry_settings(state: &Shared) {
    let st = state.borrow();
    st.w.emoji_button
        .set_visible(st.config.behavior.show_emoji_button);
}

/// Allocate a new network slot id.
fn new_slot(state: &Shared) -> Option<NetId> {
    let mut st = state.borrow_mut();
    let id = st.next_net;
    st.next_net += 1;
    Some(id)
}

fn expand_home(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()
            .map(|h| h.join(rest).display().to_string())
            .unwrap_or_else(|| p.into()),
        None => p.into(),
    }
}

pub(super) fn reload_scripts(state: &Shared, engine: &Engine) {
    // MRI can't be re-initialised in-process: unload every script (running
    // their on_unload hooks) and load the directory again.
    let (dir, disabled) = {
        let st = state.borrow();
        (
            st.config.scripts_dir(),
            st.config.scripting.disabled.clone(),
        )
    };
    let mut guard = engine.borrow_mut();
    let Some(eng) = guard.as_mut() else {
        sys_err(state, GLOBAL, STATUS, "Ruby scripting is disabled");
        return;
    };
    eng.unload_all();
    let n = eng.load_dir(&dir, &disabled);
    drop(guard);
    sys(
        state,
        GLOBAL,
        STATUS,
        &format!("Reloaded {n} script(s) from {}", dir.display()),
    );
}

/// `/buffer <number|name>` jumps; `/buffer move <number>` reorders.
fn buffer_command(state: &Shared, ctx: &Ctx, args: &str) {
    let mut it = args.split_whitespace();
    let (first, rest) = (it.next().unwrap_or(""), it.next());
    let keys = super::layout::ordered_keys(&state.borrow());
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
                        saved.push(super::layout::order_id(&st.net_name(b.net), &b.name));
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
                    super::window::toast(state, "Buffer order applies when sorting by number");
                }
            }
            super::layout::relayout_buflist(state);
            super::layout::update_status(state);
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
                Some(k) => super::window::switch_to_key(state, &k),
                None => usage(state, ctx, "/buffer <number|name>: no such buffer"),
            }
        }
    }
}

/// `/buffer notify [level]`, `/mute`, `/unmute`.
fn notify_level(state: &Shared, ctx: &Ctx, arg: &str) {
    use zchat::interface::NotifyLevel;
    if ctx.net == GLOBAL {
        return sys_err(
            state,
            ctx.net,
            &ctx.buffer,
            "Notification levels apply to network buffers.",
        );
    }
    let cur = super::activity::level(&state.borrow(), ctx.net, &ctx.buffer);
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
    super::activity::set_level(state, ctx.net, &ctx.buffer, lvl);
    sys(
        state,
        ctx.net,
        &ctx.buffer,
        &format!("Notifications here: {}", lvl.label()),
    );
}

/// `/filter [on|off|default|toggle]`: this buffer's smart filter.
fn filter_command(state: &Shared, ctx: &Ctx, arg: &str) {
    if !is_channel(&ctx.buffer) {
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
        super::activity::apply_filter_visibility(&st);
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

/// `/autoop` — per-channel auto-op/voice lists. The channel defaults to the
/// current channel buffer; elsewhere it must be given.
///   /autoop [list] [#chan]                 (in a non-channel buffer: every channel)
///   /autoop add <nick|mask> [o|h|v] [#chan]
///   /autoop del <number|mask> [#chan]
fn autoop_command(state: &Shared, engine: &Engine, net: NetId, cur: &str, args: &str) {
    let ctx = Ctx {
        net,
        buffer: cur.to_string(),
    };
    let name = state.borrow().net_name(net);
    let mut cfg = state.borrow().config.clone();
    let Some(n) = cfg.network_mut(&name) else {
        return sys_err(
            state,
            net,
            cur,
            "/autoop works in a configured network's buffers.",
        );
    };
    let mut words: Vec<&str> = args.split_whitespace().collect();
    let sub = if words.is_empty() {
        "list".to_string()
    } else {
        words.remove(0).to_lowercase()
    };
    // A channel argument anywhere overrides the current buffer.
    let chan_arg = words
        .iter()
        .position(|w| is_channel(w))
        .map(|i| words.remove(i).to_string());
    let channel = chan_arg.or_else(|| is_channel(cur).then(|| cur.to_string()));
    let same = |e: &crate::config::AutoMode, c: &str| e.channel.trim().eq_ignore_ascii_case(c);
    match sub.as_str() {
        "list" | "ls" => {
            let chans: Vec<String> = match &channel {
                Some(c) => vec![c.clone()],
                None => {
                    let mut v: Vec<String> =
                        n.auto_modes.iter().map(|e| e.channel.clone()).collect();
                    v.sort_by_key(|c| c.to_lowercase());
                    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                    v
                }
            };
            if chans.is_empty() {
                sys(state, net, cur, &format!("No auto-op lists on {name} — in a channel: /autoop add <nick|mask> [o|h|v]"));
            }
            for c in chans {
                let entries: Vec<_> = n.auto_modes.iter().filter(|e| same(e, &c)).collect();
                if entries.is_empty() {
                    sys(
                        state,
                        net,
                        cur,
                        &format!("Auto-op list for {c} is empty — /autoop add <nick|mask> [o|h|v]"),
                    );
                    continue;
                }
                sys(state, net, cur, &format!("Auto-op list for {c}:"));
                for (i, e) in entries.iter().enumerate() {
                    sys(
                        state,
                        net,
                        cur,
                        &format!("  {}. +{} {}", i + 1, e.mode, e.mask),
                    );
                }
            }
        }
        "add" => {
            let Some(c) = channel else {
                return usage(
                    state,
                    &ctx,
                    "/autoop add <nick|mask> [o|h|v] #channel (or run it in the channel)",
                );
            };
            let mut mask = None;
            let mut mode = "o".to_string();
            for w in words {
                let m = w.trim_start_matches('+');
                if mask.is_some() && matches!(m, "o" | "h" | "v") {
                    mode = m.to_string();
                } else if mask.is_none() {
                    mask = Some(w.to_string());
                }
            }
            let Some(mask) = mask else {
                return usage(state, &ctx, "/autoop add <nick|mask> [o|h|v] [#chan]");
            };
            // Replace an existing entry for the same mask in this channel.
            n.auto_modes
                .retain(|e| !(same(e, &c) && e.mask.eq_ignore_ascii_case(&mask)));
            n.auto_modes.push(crate::config::AutoMode {
                channel: c.clone(),
                mask: mask.clone(),
                mode: mode.clone(),
            });
            super::window::apply_config(state, engine, cfg);
            sys(
                state,
                net,
                cur,
                &format!("Added +{mode} {mask} to the auto-op list for {c}."),
            );
        }
        "del" | "remove" | "rm" => {
            let Some(c) = channel else {
                return usage(
                    state,
                    &ctx,
                    "/autoop del <number|mask> #channel (or run it in the channel)",
                );
            };
            let Some(what) = words.first().copied() else {
                return usage(state, &ctx, "/autoop del <number|mask> [#chan]");
            };
            let idx: Vec<usize> = n
                .auto_modes
                .iter()
                .enumerate()
                .filter(|(_, e)| same(e, &c))
                .map(|(i, _)| i)
                .collect();
            let target = match what.parse::<usize>() {
                Ok(i) if i >= 1 && i <= idx.len() => Some(idx[i - 1]),
                _ => idx
                    .iter()
                    .copied()
                    .find(|&i| n.auto_modes[i].mask.eq_ignore_ascii_case(what)),
            };
            let Some(t) = target else {
                return sys_err(
                    state,
                    net,
                    cur,
                    &format!("No such entry in {c} — /autoop list"),
                );
            };
            let e = n.auto_modes.remove(t);
            super::window::apply_config(state, engine, cfg);
            sys(
                state,
                net,
                cur,
                &format!(
                    "Removed +{} {} from the auto-op list for {c}.",
                    e.mode, e.mask
                ),
            );
        }
        _ => usage(
            state,
            &ctx,
            "/autoop [list | add <mask> [o|h|v] | del <n|mask>] [#chan]",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_commands_become_text() {
        assert_eq!(
            multiline_safe("/me hi\n/rb system('x')\n\nok"),
            vec!["/me hi", "//rb system('x')", "ok"]
        );
        assert_eq!(multiline_safe("a\n//b"), vec!["a", "//b"]);
    }

    #[test]
    fn core_cannot_run_code() {
        assert!(!safe_from_core("/rb puts 1"));
        assert!(!safe_from_core("/LOAD x.rb"));
        assert!(safe_from_core("/msg bob hi"));
        assert!(safe_from_core("//rb literal"));
        assert!(safe_from_core("plain text"));
    }
}
