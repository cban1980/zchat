//! Sending messages, notices, actions, CTCP; nick and away.

use gtk::glib;

use crate::event::ClientCommand;
use crate::ui::window::{
    ensure_buffer, net_isupport, print, send_to, split_target, switch_to, sys, sys_err, BufKind,
    Part, GLOBAL,
};

use super::*;

pub(super) fn msg(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let Some((target, text)) = args.split_once(' ') else {
        return usage(state, ctx, "/msg <target> <text>");
    };
    let targets: Vec<&str> = target.split(',').filter(|t| !t.is_empty()).collect();
    // Several targets: as many per line as the server takes (TARGMAX).
    let per_line = net_isupport(net)
        .max_targets("PRIVMSG")
        .unwrap_or(targets.len().max(1));
    for chunk in targets.chunks(per_line.max(1)) {
        send_to(
            state,
            net,
            ClientCommand::Privmsg {
                target: chunk.join(","),
                text: text.into(),
            },
        );
    }
    let nick = state.borrow().nick(net);
    for t in targets {
        // "@#chan" (STATUSMSG) is shown in #chan, marked.
        let (buf, mark) = split_target(net, t);
        print(
            state,
            net,
            &buf,
            &[
                Part::Nick(&nick),
                Part::Tab,
                Part::T(&mark, "notice"),
                Part::Body(text, "self"),
            ],
            false,
        );
    }
}

pub(super) fn query(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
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

pub(super) fn me(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let kind = state.borrow().buffer(net, &cur).map(|b| b.kind);
    if !matches!(kind, Some(BufKind::Channel) | Some(BufKind::Query)) {
        return sys_err(state, net, &cur, "Not a channel or query.");
    }
    if crate::ui::dcc::is_chat_buffer(&cur) {
        return crate::ui::dcc::chat_say(state, net, &cur, args, true);
    }
    send_to(
        state,
        net,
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

pub(super) fn notice(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let Some((target, text)) = args.split_once(' ') else {
        return usage(state, ctx, "/notice <target> <text>");
    };
    send_to(
        state,
        net,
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

pub(super) fn ctcp(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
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
    send_to(
        state,
        net,
        ClientCommand::Privmsg {
            target: target.into(),
            text: format!("\x01{body}\x01"),
        },
    );
    sys(state, net, &cur, &format!("CTCP {what} sent to {target}"));
}

pub(super) fn nick(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let mut words = args.split_whitespace();
    match words.next() {
        Some(n) => {
            if state.borrow().connected(net) {
                send_to(state, net, ClientCommand::Nick(n.into()));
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
    };
}

pub(super) fn away(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let msg = if args.is_empty() {
        identity(state, net).away_message
    } else {
        args.to_string()
    };
    let msg = if msg.is_empty() { "Away".into() } else { msg };
    let max = net_isupport(net).awaylen;
    let msg = super::moderation::fit_len(state, ctx, "The away message", &msg, max);
    raw(format!("AWAY :{msg}"));
}

pub(super) fn back(r: &Run) {
    let Run { state, ctx, .. } = *r;
    let net = ctx.net;
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    if let Some(n) = state.borrow_mut().nets.get_mut(&net) {
        n.auto_away = false;
    }
    raw("AWAY".into());
}

pub(super) fn say_text(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    say(state, engine, ctx, args);
}
