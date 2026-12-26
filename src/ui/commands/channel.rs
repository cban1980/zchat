//! Channel commands: joining, parting, topics, invites, auto-op lists.

use crate::event::{ClientCommand, NetId};
use crate::ui::window::{is_chan, send_to, sys, sys_err, Engine, Shared};

use super::*;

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
        .position(|w| is_chan(net, w))
        .map(|i| words.remove(i).to_string());
    let channel = chan_arg.or_else(|| is_chan(net, cur).then(|| cur.to_string()));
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
            crate::ui::window::apply_config(state, engine, cfg);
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
            crate::ui::window::apply_config(state, engine, cfg);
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

pub(super) fn join(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let Some(ch) = words.next() else {
        return usage(state, ctx, "/join #channel [key]");
    };
    let ch = if is_chan(net, ch) {
        ch.to_string()
    } else {
        format!("#{ch}")
    };
    match words.next() {
        Some(k) => raw(format!("JOIN {ch} {k}")),
        None => send_to(state, net, ClientCommand::Join(ch)),
    }
}

pub(super) fn part(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let (channel, reason) = match words.clone().next() {
        Some(w) if is_chan(net, w) => {
            words.next();
            (w.to_string(), words.collect::<Vec<_>>().join(" "))
        }
        _ => (cur.clone(), args.to_string()),
    };
    if !is_chan(net, &channel) {
        return sys_err(state, net, &cur, "Not in a channel.");
    }
    let reason = if reason.is_empty() {
        identity(state, net).part_message
    } else {
        reason
    };
    send_to(
        state,
        net,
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

pub(super) fn cycle(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let ch = words.next().map(String::from).unwrap_or(cur.clone());
    if !is_chan(net, &ch) {
        return sys_err(state, net, &cur, "Not in a channel.");
    }
    raw(format!("PART {ch}"));
    raw(format!("JOIN {ch}"));
}

pub(super) fn topic(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let (chan, text) = match words.clone().next() {
        Some(w) if is_chan(net, w) => (w.to_string(), args[w.len()..].trim().to_string()),
        _ => (cur.clone(), args.to_string()),
    };
    if !is_chan(net, &chan) {
        return usage(state, ctx, "/topic [#chan] [text]");
    }
    if text.is_empty() {
        raw(format!("TOPIC {chan}"))
    } else {
        let max = crate::ui::window::net_isupport(net).topiclen;
        let text = super::moderation::fit_len(state, ctx, "The topic", &text, max);
        raw(format!("TOPIC {chan} :{text}"))
    }
}

pub(super) fn invite(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let mut words = args.split_whitespace();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let Some(nick) = words.next() else {
        return usage(state, ctx, "/invite <nick> [#channel]");
    };
    let ch = words.next().map(String::from).unwrap_or(cur.clone());
    raw(format!("INVITE {nick} {ch}"));
}

pub(super) fn names(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    let raw = |l: String| send_to(state, net, ClientCommand::Raw(l));
    let chans = args.split_whitespace().next().unwrap_or(&cur);
    if !is_chan(net, chans) {
        return usage(state, ctx, "/names [#chan]");
    }
    // The reply (353…366) is printed here, member list or not.
    for c in chans.split(',').filter(|c| !c.is_empty()) {
        crate::ui::window::expect_names(state, net, c, &cur);
    }
    raw(format!("NAMES {chans}"));
}

pub(super) fn list(r: &Run) {
    let Run {
        state, ctx, args, ..
    } = *r;
    let net = ctx.net;
    crate::ui::chanlist::open(state, net, args);
}

pub(super) fn autoop(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    autoop_command(state, engine, net, &cur, args);
}

pub(super) fn chanset(r: &Run) {
    let Run {
        state,
        engine,
        ctx,
        args,
        ..
    } = *r;
    let net = ctx.net;
    let cur = ctx.buffer.clone();
    // /chanset [#channel] [channel|members|autoop|bans]
    let mut chan = cur.clone();
    let mut page = None;
    for w in args.split_whitespace() {
        if is_chan(net, w) {
            chan = w.to_string();
        } else {
            page = Some(w);
        }
    }
    if !is_chan(net, &chan) {
        return usage(
            state,
            &Ctx {
                net,
                buffer: cur.clone(),
            },
            "/chanset [#channel] [members|autoop|bans] — run it in a channel or name one",
        );
    }
    crate::ui::chan_settings::open(state, engine, net, &chan, page);
}
