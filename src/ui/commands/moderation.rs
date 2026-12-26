//! Modes, member status, kicks and bans, WHOIS, the ignore list.

use crate::event::ClientCommand;
use crate::irc::is_channel;
use crate::ui::window::{send_to, sys, sys_err, Shared};

use super::*;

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

pub(super) fn mode(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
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

pub(super) fn umode(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let me = state.borrow().nick(net);
    raw(format!("MODE {me} {args}"));
}

pub(super) fn op(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    member_mode(state, ctx, '+', 'o', args);
}

pub(super) fn deop(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    member_mode(state, ctx, '-', 'o', args);
}

pub(super) fn voice(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    member_mode(state, ctx, '+', 'v', args);
}

pub(super) fn devoice(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    member_mode(state, ctx, '-', 'v', args);
}

pub(super) fn hop(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    member_mode(state, ctx, '+', 'h', args);
}

pub(super) fn dehop(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    member_mode(state, ctx, '-', 'h', args);
}

pub(super) fn kick(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let Some(nick) = words.next() else {
        return usage(state, ctx, "/kick <nick> [reason]");
    };
    let reason = words.collect::<Vec<_>>().join(" ");
    raw(format!(
        "KICK {cur} {nick} :{}",
        if reason.is_empty() { nick } else { &reason }
    ));
}

pub(super) fn ban(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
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

pub(super) fn unban(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let Some(mask) = words.next() else {
        return usage(state, ctx, "/unban <mask>");
    };
    raw(format!("MODE {cur} -b {mask}"));
}

pub(super) fn kickban(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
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

pub(super) fn whois(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let Some(nick) = words.next() else {
        return usage(state, ctx, "/whois <nick>");
    };
    // The replies are shown in this buffer.
    crate::ui::window::expect_whois(state, net, nick, &ctx.buffer);
    // "nick nick" asks the user's own server for idle time too.
    raw(format!("WHOIS {nick} {nick}"));
}

pub(super) fn whowas(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let Some(nick) = words.next() else {
        return usage(state, ctx, "/whowas <nick>");
    };
    crate::ui::window::expect_whois(state, net, nick, &ctx.buffer);
    raw(format!("WHOWAS {nick}"));
}

pub(super) fn who(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    raw(format!("WHO {}", if args.is_empty() { &cur } else { args }));
}

pub(super) fn ignore(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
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
    crate::ui::window::apply_config(state, engine, cfg);
    sys(state, net, &cur, &format!("Now ignoring {args}"));
}

pub(super) fn unignore(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut cfg = state.borrow().config.clone();
    let before = cfg.behavior.ignore.len();
    cfg.behavior
        .ignore
        .retain(|x| !args.split_whitespace().any(|m| x.eq_ignore_ascii_case(m)));
    if cfg.behavior.ignore.len() == before {
        return sys_err(state, net, &cur, &format!("{args} was not ignored"));
    }
    crate::ui::window::apply_config(state, engine, cfg);
    sys(state, net, &cur, &format!("No longer ignoring {args}"));
}
