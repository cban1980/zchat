//! Modes, member status, kicks and bans, WHOIS, the ignore list.

use crate::event::ClientCommand;
use crate::ui::window::{fold, is_chan, net_isupport, send_to, sys, sys_err, Shared};

use super::*;

/// Apply a member-status mode (+o, -v, …) to several nicks, as many per
/// line as the server's MODES allows.
fn member_mode(state: &Shared, ctx: &Ctx, sign: char, letter: char, nicks: &str) {
    let cur = ctx.buffer.as_str();
    if !is_chan(ctx.net, cur) {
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
    for chunk in nicks.chunks(net_isupport(ctx.net).modes_per_line()) {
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
    let reason = kick_reason(state, ctx, if reason.is_empty() { nick } else { &reason });
    raw(format!("KICK {cur} {nick} :{reason}"));
}

/// Cut a kick reason to the server's KICKLEN, saying so.
fn kick_reason(state: &Shared, ctx: &Ctx, reason: &str) -> String {
    let max = net_isupport(ctx.net).kicklen;
    fit_len(state, ctx, "Kick reason", reason, max)
}

/// `text` cut to `max` bytes (0 = no limit) at a character boundary, with
/// a note in the buffer when it had to be cut.
pub(super) fn fit_len(state: &Shared, ctx: &Ctx, what: &str, text: &str, max: usize) -> String {
    if max == 0 || text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    sys(
        state,
        ctx.net,
        &ctx.buffer,
        &format!(
            "{what} is {} bytes; the server allows {max}, so it was shortened.",
            text.len()
        ),
    );
    text[..end].to_string()
}

/// Ban mask types for /ban, /kickban and /quiet (`/ban nick [type]`).
const MASK_TYPES: &str = "host (*!*@host), user (*!*user@host), domain (*!*@*.domain), nick (nick!*@*), full (nick!user@host)";

/// A ban mask for `nick` whose `user@host` is `userhost` (if known).
/// `kind`: see [`MASK_TYPES`]; None = the default, `host`. Without a known
/// host only `nick!*@*` is possible. Err: an unknown type.
fn ban_mask(nick: &str, userhost: Option<&str>, kind: Option<&str>) -> Result<String, String> {
    let kind = kind.unwrap_or("host").to_ascii_lowercase();
    if !["host", "user", "domain", "nick", "full"].contains(&kind.as_str()) {
        return Err(format!("Unknown mask type '{kind}': {MASK_TYPES}"));
    }
    let Some((ident, host)) = userhost.and_then(|uh| uh.split_once('@')) else {
        return Ok(format!("{nick}!*@*"));
    };
    // "~user" is an unverified ident: match any prefix.
    let user = format!("*{}", ident.trim_start_matches('~'));
    Ok(match kind.as_str() {
        "nick" => format!("{nick}!*@*"),
        "full" => format!("{nick}!{ident}@{host}"),
        "user" => format!("*!{user}@{host}"),
        "domain" => format!("*!*@{}", domain_glob(host)),
        _ => format!("*!*@{host}"),
    })
}

/// "a.b.example.com" → "*.b.example.com"; "1.2.3.4" → "1.2.3.*". Cloaks
/// and IPv6 addresses (with '/' or ':') and two-label hosts stay as they are.
fn domain_glob(host: &str) -> String {
    if host.contains(['/', ':']) {
        return host.to_string();
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() == 4 && labels.iter().all(|l| l.parse::<u8>().is_ok()) {
        return format!("{}.*", labels[..3].join("."));
    }
    if labels.len() <= 2 {
        return host.to_string();
    }
    format!("*.{}", labels[1..].join("."))
}

/// The mask for a /ban-style argument: a mask as given, or a nick turned
/// into one from what we know of their host.
fn mask_for(state: &Shared, ctx: &Ctx, target: &str, kind: Option<&str>) -> Option<String> {
    if target.contains(['!', '@', '*']) {
        return Some(target.to_string());
    }
    let uh = state
        .borrow()
        .nets
        .get(&ctx.net)
        .and_then(|n| n.hosts.get(&fold(ctx.net, target)).cloned());
    match ban_mask(target, uh.as_deref(), kind) {
        Ok(m) => Some(m),
        Err(e) => {
            sys_err(state, ctx.net, &ctx.buffer, &e);
            None
        }
    }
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
    if let Some(mask) = mask_for(state, ctx, target, words.next()) {
        raw(format!("MODE {cur} +b {mask}"));
    }
}

/// `/quiet <nick|mask> [type]`, `/unquiet <nick|mask>`: +q where that is a
/// list mode, else the server's mute extban; an error if it has neither.
fn quiet_mode(state: &Shared, ctx: &Ctx, args: &str, adding: bool) {
    let cur = ctx.buffer.as_str();
    if !is_chan(ctx.net, cur) {
        sys_err(state, ctx.net, cur, "Not in a channel.");
        return;
    }
    let mut words = args.split_whitespace();
    let Some(target) = words.next() else {
        let isup = net_isupport(ctx.net);
        if isup.is_list_mode('q') {
            send_to(state, ctx.net, ClientCommand::Raw(format!("MODE {cur} +q")));
        } else {
            usage(
                state,
                ctx,
                "/quiet <nick|mask> [type]  /unquiet <nick|mask>",
            );
        }
        return;
    };
    let Some(mask) = mask_for(state, ctx, target, words.next()) else {
        return;
    };
    match net_isupport(ctx.net).quiet(&mask) {
        Some((letter, m)) => {
            let sign = if adding { '+' } else { '-' };
            send_to(
                state,
                ctx.net,
                ClientCommand::Raw(format!("MODE {cur} {sign}{letter} {m}")),
            );
        }
        None => sys_err(
            state,
            ctx.net,
            cur,
            "This server has no quiet: no +q list mode and no mute extban in its ISUPPORT.",
        ),
    }
}

pub(super) fn quiet(r: &Run) {
    quiet_mode(r.state, r.ctx, r.args, true);
}

pub(super) fn unquiet(r: &Run) {
    quiet_mode(r.state, r.ctx, r.args, false);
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
        return usage(state, ctx, "/kickban <nick> [type] [reason]");
    };
    // An optional mask type before the reason.
    let mut rest: Vec<&str> = words.collect();
    let kind = rest.first().copied().filter(|w| {
        ["host", "user", "domain", "nick", "full"].contains(&w.to_ascii_lowercase().as_str())
    });
    if kind.is_some() {
        rest.remove(0);
    }
    let reason = rest.join(" ");
    let Some(mask) = mask_for(state, ctx, nick, kind) else {
        return;
    };
    raw(format!("MODE {cur} +b {mask}"));
    let reason = kick_reason(
        state,
        ctx,
        if reason.is_empty() { "Banned" } else { &reason },
    );
    raw(format!("KICK {cur} {nick} :{reason}"));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ban_masks() {
        let uh = Some("~bob@a.b.example.com");
        let m = |k| ban_mask("Bob", uh, k).unwrap();
        assert_eq!(m(None), "*!*@a.b.example.com");
        assert_eq!(m(Some("user")), "*!*bob@a.b.example.com");
        assert_eq!(m(Some("domain")), "*!*@*.b.example.com");
        assert_eq!(m(Some("NICK")), "Bob!*@*");
        assert_eq!(m(Some("full")), "Bob!~bob@a.b.example.com");
        assert!(ban_mask("Bob", uh, Some("x")).is_err());
        // Host unknown: only the nick can be banned.
        assert_eq!(ban_mask("Bob", None, None).unwrap(), "Bob!*@*");
        assert_eq!(domain_glob("10.1.2.3"), "10.1.2.*");
        assert_eq!(domain_glob("user/bob"), "user/bob");
        assert_eq!(domain_glob("example.com"), "example.com");
        assert_eq!(domain_glob("2001:db8::1"), "2001:db8::1");
    }
}
