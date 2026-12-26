//! IRC operator commands: bans (K/G/Z/D-lines, shuns) in the syntax of the
//! network's ircd (see [`crate::oper`]), SA*/CHG* commands, oper messages,
//! server control (`/die` and `/restart` need `-yes`), and `/snfilter`.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::event::ClientCommand;
use crate::oper::{self, Ban, Ircd};
use crate::ui::window::is_chan;
use crate::ui::window::{send_to, sys};

use super::*;

/// A ban waiting for the USERHOST reply that tells the nick's host.
struct Pending {
    net: NetId,
    nick: String,
    ban: Ban,
    remove: bool,
    duration: Option<String>,
    reason: String,
    buffer: String,
}

thread_local! {
    /// Server software per network (RPL_MYINFO / RPL_VERSION).
    static VERSIONS: RefCell<HashMap<NetId, String>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
}

fn ircd(net: NetId) -> Ircd {
    VERSIONS.with(|v| {
        v.borrow()
            .get(&net)
            .map(|s| oper::detect(s))
            .unwrap_or_default()
    })
}

fn raw(r: &Run, line: String) {
    send_to(r.state, r.ctx.net, ClientCommand::Raw(line));
}

/// Numeric replies oper commands care about: the server version (004,
/// 351) and USERHOST replies (302) for a ban given a nick. True if the
/// reply was ours and should not be shown.
pub(in crate::ui) fn on_numeric(state: &Shared, net: NetId, code: u16, text: &str) -> bool {
    match code {
        // "<server> <version> <umodes> <cmodes>" / "<version> <server> :…"
        4 | 351 => {
            let i = if code == 4 { 1 } else { 0 };
            if let Some(v) = text.split_whitespace().nth(i) {
                VERSIONS.with(|m| m.borrow_mut().insert(net, v.to_string()));
            }
            false
        }
        302 => {
            let found = oper::parse_userhost(text);
            if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                for (n, uh) in &found {
                    ns.hosts.insert(crate::ui::window::fold(net, n), uh.clone());
                }
            }
            let p = PENDING.with(|p| {
                let mut p = p.borrow_mut();
                let at = p.iter().position(|x| {
                    x.net == net
                        && (found.is_empty()
                            || found.iter().any(|(n, _)| n.eq_ignore_ascii_case(&x.nick)))
                })?;
                Some(p.remove(at))
            });
            let Some(p) = p else { return false };
            match found.iter().find(|(n, _)| n.eq_ignore_ascii_case(&p.nick)) {
                Some((_, uh)) => finish_ban(state, &p, uh),
                None => sys_err(
                    state,
                    net,
                    &p.buffer,
                    &format!("{}: no such nick (give a user@host mask instead)", p.nick),
                ),
            }
            true
        }
        _ => false,
    }
}

fn finish_ban(state: &Shared, p: &Pending, userhost: &str) {
    let ircd = ircd(p.net);
    match oper::mask_for_host(ircd, p.ban, userhost) {
        Ok(mask) => {
            let line = if p.remove {
                oper::unban_line(ircd, p.ban, &mask)
            } else {
                oper::ban_line(ircd, p.ban, p.duration.as_deref(), &mask, &p.reason)
            };
            sys(
                state,
                p.net,
                &p.buffer,
                &format!("{} is {userhost}: {line}", p.nick),
            );
            send_to(state, p.net, ClientCommand::Raw(line));
        }
        Err(e) => sys_err(state, p.net, &p.buffer, &format!("{}: {e}", p.nick)),
    }
}

/// /kline /gline /zline /dline /shun and their /un… forms.
pub(super) fn ban(r: &Run) {
    let Some((ban, remove)) = Ban::from_command(r.cmd) else {
        return;
    };
    let usage_line = if remove {
        format!("/{} <nick|mask>", r.cmd)
    } else if ban.by_ip() {
        format!("/{} [duration] <nick|ip[/cidr]> [reason]", r.cmd)
    } else {
        format!("/{} [duration] <nick|user@host> [reason]", r.cmd)
    };
    let Some((duration, target, reason)) = oper::parse_ban_args(r.args) else {
        return usage(r.state, r.ctx, &usage_line);
    };
    let net = r.ctx.net;
    let ircd = ircd(net);
    if oper::is_mask(&target) {
        let mask = oper::normalize_mask(ircd, ban, &target);
        let line = if remove {
            oper::unban_line(ircd, ban, &mask)
        } else {
            oper::ban_line(ircd, ban, duration.as_deref(), &mask, &reason)
        };
        return raw(r, line);
    }
    // A nick: its host if we know it, else ask the server.
    let known = r.state.borrow().nets.get(&net).and_then(|ns| {
        ns.hosts
            .get(&crate::ui::window::fold(net, &target))
            .cloned()
    });
    let p = Pending {
        net,
        nick: target.clone(),
        ban,
        remove,
        duration,
        reason,
        buffer: r.ctx.buffer.clone(),
    };
    match known {
        Some(uh) => finish_ban(r.state, &p, &uh),
        None => {
            if !r.state.borrow().connected(net) {
                return sys_err(r.state, net, &r.ctx.buffer, "Not connected.");
            }
            sys(
                r.state,
                net,
                &r.ctx.buffer,
                &format!("Looking up {target}'s host…"),
            );
            PENDING.with(|q| {
                let mut q = q.borrow_mut();
                q.retain(|x| !(x.net == net && x.nick.eq_ignore_ascii_case(&target)));
                if q.len() > 32 {
                    q.remove(0);
                }
                q.push(p);
            });
            raw(r, format!("USERHOST {target}"));
        }
    }
}

/// `VERB [args]`.
fn verb_opt(r: &Run, verb: &str) {
    if r.args.is_empty() {
        raw(r, verb.to_string());
    } else {
        raw(r, format!("{verb} {}", r.args));
    }
}

/// `VERB <a> <b>` with both required.
fn two(r: &Run, u: &str) -> bool {
    let w: Vec<&str> = r.args.split_whitespace().collect();
    if w.len() < 2 {
        usage(r.state, r.ctx, u);
        return false;
    }
    true
}

/// `VERB :<text>`.
fn text_verb(r: &Run, verb: &str) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, &format!("/{} <text>", r.cmd));
    }
    raw(r, format!("{verb} :{}", r.args));
}

pub(super) fn rehash(r: &Run) {
    verb_opt(r, "REHASH");
}
/// /trace, /etrace.
pub(super) fn trace(r: &Run) {
    verb_opt(r, &r.cmd.to_ascii_uppercase());
}
pub(super) fn opermotd(r: &Run) {
    verb_opt(r, "OPERMOTD");
}
/// /locops, /globops, /operwall.
pub(super) fn locops(r: &Run) {
    text_verb(r, &r.cmd.to_ascii_uppercase());
}

pub(super) fn testline(r: &Run) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, &format!("/{} <mask>", r.cmd));
    }
    let verb = if r.cmd == "testmask" {
        "TESTMASK"
    } else {
        "TESTLINE"
    };
    raw(r, format!("{verb} {}", r.args));
}

pub(super) fn squit(r: &Run) {
    let (server, reason) = r.args.split_once(' ').unwrap_or((r.args, ""));
    if server.is_empty() {
        return usage(r.state, r.ctx, "/squit <server> [reason]");
    }
    match reason.trim() {
        "" => raw(r, format!("SQUIT {server}")),
        reason => raw(r, format!("SQUIT {server} :{reason}")),
    }
}

pub(super) fn sconnect(r: &Run) {
    if r.args.is_empty() {
        return usage(r.state, r.ctx, "/sconnect <server> [port] [remote server]");
    }
    raw(r, format!("CONNECT {}", r.args));
}

pub(super) fn samode(r: &Run) {
    if two(r, "/samode <#chan|nick> <modes> [args]") {
        raw(r, format!("SAMODE {}", r.args));
    }
}

pub(super) fn sajoin(r: &Run) {
    let w: Vec<&str> = r.args.split_whitespace().collect();
    if w.len() != 2 || !is_chan(r.ctx.net, w[1]) {
        return usage(r.state, r.ctx, "/sajoin <nick> <#chan[,#chan…]>");
    }
    raw(r, format!("SAJOIN {} {}", w[0], w[1]));
}

pub(super) fn sapart(r: &Run) {
    let mut w = r.args.splitn(3, ' ');
    let (Some(nick), Some(chan)) = (w.next(), w.next()) else {
        return usage(r.state, r.ctx, "/sapart <nick> <#chan> [reason]");
    };
    if nick.is_empty() || !is_chan(r.ctx.net, chan) {
        return usage(r.state, r.ctx, "/sapart <nick> <#chan> [reason]");
    }
    match w.next().map(str::trim).filter(|s| !s.is_empty()) {
        Some(reason) => raw(r, format!("SAPART {nick} {chan} :{reason}")),
        None => raw(r, format!("SAPART {nick} {chan}")),
    }
}

pub(super) fn sanick(r: &Run) {
    let w: Vec<&str> = r.args.split_whitespace().collect();
    if w.len() != 2 {
        return usage(r.state, r.ctx, "/sanick <nick> <new nick>");
    }
    raw(r, format!("SANICK {} {}", w[0], w[1]));
}

/// /chghost /chgident (one word) and /chgname (the rest of the line).
pub(super) fn chg(r: &Run) {
    let (nick, value) = r.args.split_once(' ').unwrap_or((r.args, ""));
    let value = value.trim();
    let (verb, what) = match r.cmd {
        "chghost" => ("CHGHOST", "host"),
        "chgident" => ("CHGIDENT", "ident"),
        _ => ("CHGNAME", "real name"),
    };
    if nick.is_empty() || value.is_empty() || (verb != "CHGNAME" && value.contains(' ')) {
        return usage(r.state, r.ctx, &format!("/{} <nick> <{what}>", r.cmd));
    }
    if verb == "CHGNAME" {
        raw(r, format!("{verb} {nick} :{value}"));
    } else {
        raw(r, format!("{verb} {nick} {value}"));
    }
}

/// /die and /restart: only with `-yes`, so a slip of the keyboard doesn't
/// take a server down. What follows goes to the server (some want the
/// server name, some a password).
pub(super) fn die(r: &Run) {
    let verb = r.cmd.to_ascii_uppercase();
    let rest = r.args.trim();
    let Some(rest) = rest
        .strip_prefix("-yes")
        .filter(|s| s.is_empty() || s.starts_with(' '))
    else {
        return sys_err(
            r.state,
            r.ctx.net,
            &r.ctx.buffer,
            &format!(
                "/{} {} the server. To do it: /{} -yes [server name or password]",
                r.cmd,
                if verb == "DIE" {
                    "shuts down"
                } else {
                    "restarts"
                },
                r.cmd
            ),
        );
    };
    let rest = rest.trim();
    if rest.is_empty() {
        raw(r, verb);
    } else {
        raw(r, format!("{verb} {rest}"));
    }
}

pub(super) fn snfilter(r: &Run) {
    crate::ui::snotices::command(r.state, r.ctx.net, &r.ctx.buffer, r.args);
}
