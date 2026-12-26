//! The script-facing side of events: names and fields scripts see,
//! display modifiers, and where script output goes.

use crate::event::{AppEvent, NetId};

use super::*;

pub(in crate::ui) fn script_view(
    ev: &AppEvent,
) -> Option<(&'static str, Vec<(&'static str, String)>)> {
    let s = |x: &str| x.to_string();
    Some(match ev {
        AppEvent::Connected { server, addr } => {
            ("connected", vec![("server", s(server)), ("addr", s(addr))])
        }
        AppEvent::Registered { server, nick } => {
            ("registered", vec![("server", s(server)), ("nick", s(nick))])
        }
        AppEvent::Disconnected { reason } => ("disconnected", vec![("reason", s(reason))]),
        AppEvent::Privmsg {
            from,
            mask,
            target,
            text,
        } => (
            "privmsg",
            vec![
                ("from", s(from)),
                ("mask", s(mask)),
                ("target", s(target)),
                ("text", s(text)),
            ],
        ),
        AppEvent::Notice {
            from,
            mask,
            target,
            text,
        } => (
            "notice",
            vec![
                ("from", s(from)),
                ("mask", s(mask)),
                ("target", s(target)),
                ("text", s(text)),
            ],
        ),
        AppEvent::Join { who, channel, .. } => {
            ("join", vec![("who", s(who)), ("channel", s(channel))])
        }
        AppEvent::Part {
            who,
            channel,
            reason,
        } => (
            "part",
            vec![
                ("who", s(who)),
                ("channel", s(channel)),
                ("reason", reason.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Quit { who, reason } => (
            "quit",
            vec![
                ("who", s(who)),
                ("reason", reason.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Kick {
            channel,
            who,
            by,
            reason,
        } => (
            "kick",
            vec![
                ("channel", s(channel)),
                ("who", s(who)),
                ("by", s(by)),
                ("reason", reason.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Mode { target, by, modes } => (
            "mode",
            vec![("target", s(target)), ("by", s(by)), ("modes", s(modes))],
        ),
        AppEvent::NickChange { old, new } => ("nick", vec![("old", s(old)), ("new", s(new))]),
        AppEvent::Topic { channel, topic, by } => (
            "topic",
            vec![
                ("channel", s(channel)),
                ("topic", s(topic)),
                ("by", by.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Invite { from, channel } => {
            ("invite", vec![("from", s(from)), ("channel", s(channel))])
        }
        AppEvent::Away { who, message } => (
            "away",
            vec![
                ("who", s(who)),
                ("message", message.clone().unwrap_or_default()),
            ],
        ),
        AppEvent::Numeric { code, text } => (
            "numeric",
            vec![("code", format!("{code:03}")), ("text", s(text))],
        ),
        AppEvent::Monitor { nick, online } => (
            "notify",
            vec![("nick", s(nick)), ("online", online.to_string())],
        ),
        _ => return None,
    })
}

/// Run the scripts' `:display` modifiers over a message's text.
pub(in crate::ui) fn display_modifier(
    state: &Shared,
    net: NetId,
    ev: AppEvent,
) -> Option<AppEvent> {
    let notice = matches!(ev, AppEvent::Notice { .. });
    match ev {
        AppEvent::Privmsg {
            from,
            mask,
            target,
            text,
        }
        | AppEvent::Notice {
            from,
            mask,
            target,
            text,
        } if !text.starts_with('\x01') || text.starts_with("\x01ACTION ") => {
            let (chan, _) = split_target(net, &target);
            let buffer = if is_chan(net, &chan) {
                chan
            } else {
                from.clone()
            };
            let action = text
                .strip_prefix("\x01ACTION ")
                .map(|t| t.trim_end_matches('\x01'));
            let kind = if action.is_some() {
                "action"
            } else if notice {
                "notice"
            } else {
                "privmsg"
            };
            let info = [
                ("type", kind.to_string()),
                ("from", from.clone()),
                ("mask", mask.clone()),
                ("target", target.clone()),
                ("network", state.borrow().net_name(net)),
            ];
            let body = action.unwrap_or(&text);
            let out = crate::scripting::modify("display", net, &buffer, body, &info)?;
            let text = if action.is_some() {
                format!("\x01ACTION {out}\x01")
            } else {
                out
            };
            Some(if notice {
                AppEvent::Notice {
                    from,
                    mask,
                    target,
                    text,
                }
            } else {
                AppEvent::Privmsg {
                    from,
                    mask,
                    target,
                    text,
                }
            })
        }
        other => Some(other),
    }
}

pub(in crate::ui) fn script_buffer_for(net: NetId, ev: &AppEvent) -> Option<String> {
    match ev {
        AppEvent::Privmsg { from, target, .. } | AppEvent::Notice { from, target, .. } => {
            let (chan, _) = split_target(net, target);
            Some(if is_chan(net, &chan) {
                chan
            } else {
                from.clone()
            })
        }
        AppEvent::Join { channel, .. }
        | AppEvent::Part { channel, .. }
        | AppEvent::Kick { channel, .. }
        | AppEvent::Topic { channel, .. } => Some(channel.clone()),
        _ => None,
    }
}

fn resolve_script_target(state: &Shared, net: NetId, buffer: Option<String>) -> (NetId, String) {
    let st = state.borrow();
    if let Some(b) = buffer {
        return (net, b);
    }
    match st.cur() {
        Some(b) if b.net == net || net == GLOBAL => (b.net, b.name.clone()),
        _ => (net, STATUS.into()),
    }
}

pub(super) fn script(cx: &Cx, ev: AppEvent) {
    let Cx { state, net, .. } = *cx;
    let AppEvent::Script { buffer, text } = ev else {
        return;
    };
    let (n, target) = resolve_script_target(state, net, buffer);
    print(
        state,
        n,
        &target,
        &[
            Part::T("rb", "script"),
            Part::Tab,
            Part::Body(&text, "script"),
        ],
        false,
    );
}

pub(super) fn script_command(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, engine, net, ..
    } = *cx;
    let AppEvent::ScriptCommand { buffer, line } = ev else {
        return;
    };
    let (n, target) = resolve_script_target(state, net, buffer);
    crate::ui::commands::handle_input(
        state,
        engine,
        &Ctx {
            net: n,
            buffer: target,
        },
        &line,
    );
}

/// Connect commands run here only when IRC runs here: the core runs its
/// own, and must never run commands (e.g. /rb) in the client.
pub(super) fn run_command(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, engine, net, ..
    } = *cx;
    let AppEvent::RunCommand(line) = ev else {
        return;
    };
    if state.borrow().remote {
        log::warn!("ignored a command from the core: {line}");
        return;
    }
    crate::ui::commands::handle_input(
        state,
        engine,
        &Ctx {
            net,
            buffer: STATUS.into(),
        },
        &format!("/{line}"),
    )
}
