//! Commands that ask the server something or are for IRC operators: they
//! map to one IRC line each (replies are made readable in `events`).

use crate::event::ClientCommand;
use crate::ui::window::is_chan;
use crate::ui::window::send_to;

use super::*;

fn raw(r: &Run, line: String) {
    send_to(r.state, r.ctx.net, ClientCommand::Raw(line));
}

/// `VERB [args]`: the arguments are optional (a server name, a mask…).
fn verb_opt(r: &Run, verb: &str) {
    if r.args.is_empty() {
        raw(r, verb.to_string());
    } else {
        raw(r, format!("{verb} {}", r.args));
    }
}

pub(super) fn links(r: &Run) {
    verb_opt(r, "LINKS");
}
pub(super) fn motd(r: &Run) {
    verb_opt(r, "MOTD");
}
pub(super) fn lusers(r: &Run) {
    verb_opt(r, "LUSERS");
}
pub(super) fn time(r: &Run) {
    verb_opt(r, "TIME");
}
pub(super) fn version(r: &Run) {
    verb_opt(r, "VERSION");
}
pub(super) fn admin(r: &Run) {
    verb_opt(r, "ADMIN");
}
pub(super) fn info(r: &Run) {
    verb_opt(r, "INFO");
}
pub(super) fn map(r: &Run) {
    verb_opt(r, "MAP");
}
pub(super) fn silence(r: &Run) {
    verb_opt(r, "SILENCE");
}

pub(super) fn accept(r: &Run) {
    if r.args.is_empty() {
        // No nick: list who is accepted.
        raw(r, "ACCEPT *".into());
    } else {
        // "/accept a b" or "/accept a,-b" → "ACCEPT a,b".
        let list: Vec<&str> = r.args.split([' ', ',']).filter(|s| !s.is_empty()).collect();
        raw(r, format!("ACCEPT {}", list.join(",")));
    }
}

pub(super) fn stats(r: &Run) {
    if r.args.is_empty() {
        return usage(
            r.state,
            r.ctx,
            "/stats <letter> [server]  (e.g. u: uptime, o: operators)",
        );
    }
    raw(r, format!("STATS {}", r.args));
}

pub(super) fn oper(r: &Run) {
    let mut w = r.args.split_whitespace();
    let (Some(name), Some(pass)) = (w.next(), w.next()) else {
        return usage(r.state, r.ctx, "/oper <name> <password>");
    };
    raw(r, format!("OPER {name} {pass}"));
}

pub(super) fn kill(r: &Run) {
    let (nick, reason) = r.args.split_once(' ').unwrap_or((r.args, ""));
    if nick.is_empty() {
        return usage(r.state, r.ctx, "/kill <nick> [reason]");
    }
    let reason = reason.trim();
    let reason = if reason.is_empty() { "Killed" } else { reason };
    raw(r, format!("KILL {nick} :{reason}"));
}

pub(super) fn wallops(r: &Run) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, "/wallops <text>");
    }
    raw(r, format!("WALLOPS :{}", r.args));
}

pub(super) fn knock(r: &Run) {
    let (chan, msg) = r.args.split_once(' ').unwrap_or((r.args, ""));
    if !is_chan(r.ctx.net, chan) {
        return usage(r.state, r.ctx, "/knock <#channel> [message]");
    }
    let msg = msg.trim();
    if msg.is_empty() {
        raw(r, format!("KNOCK {chan}"));
    } else {
        raw(r, format!("KNOCK {chan} :{msg}"));
    }
}

pub(super) fn setname(r: &Run) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, "/setname <real name>");
    }
    raw(r, format!("SETNAME :{}", r.args));
}

pub(super) fn monitor(r: &Run) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, "/monitor <+|-> <nick,…> | L | S | C");
    }
    raw(r, format!("MONITOR {}", r.args));
}

pub(super) fn ison(r: &Run) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, "/ison <nick> [nick…]");
    }
    raw(r, format!("ISON {}", r.args));
}

pub(super) fn userhost(r: &Run) {
    let nicks: Vec<&str> = r.args.split_whitespace().collect();
    if nicks.is_empty() {
        return usage(r.state, r.ctx, "/userhost <nick> [nick…]  (up to 5)");
    }
    raw(
        r,
        format!("USERHOST {}", nicks[..nicks.len().min(5)].join(" ")),
    );
}
