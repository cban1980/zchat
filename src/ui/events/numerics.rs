//! Numeric replies: WHOIS, modes, away, errors and other replies (shown
//! in the buffer they are about, or where the user is), the rest as raw
//! lines in the status buffer.

use crate::event::AppEvent;

use super::modes::merge_modes;
use super::*;

pub(super) fn numeric(cx: &Cx, ev: AppEvent) {
    let Cx {
        state, net, eaten, ..
    } = *cx;
    let AppEvent::Numeric { code, text } = ev else {
        return;
    };
    if code == 352 {
        // "<chan> <user> <host> <server> <nick> <flags> :<hops> <real>"
        let f: Vec<&str> = text.split_whitespace().collect();
        if f.len() >= 5 {
            if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                ns.hosts
                    .insert(fold(net, f[4]), format!("{}@{}", f[1], f[2]));
            }
        }
        // Flags H(ere) / G(one): NetInfo (applied above) tracks away.
        if f.len() > 5 {
            refresh_users_soon(state);
        }
    }
    if code == 324 {
        let mut it = text.splitn(2, ' ');
        if let (Some(chan), Some(rest)) = (it.next(), it.next()) {
            if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
                b.mode_line = rest.trim().to_string();
            }
        }
    }
    if crate::ui::chan_settings::on_numeric(state, net, code, &text)
        || crate::ui::chanlist::on_numeric(state, net, code, &text)
        || crate::ui::commands::oper::on_numeric(state, net, code, &text)
    {
        return;
    }
    if eaten {
        return;
    }
    if code == 366 {
        // End of a /names the user typed: print what came.
        let chan = text.split_whitespace().next().unwrap_or("");
        if let Some((from, names)) = take_names(state, net, chan) {
            let target = existing_or(state, net, &from, &cx.current_name());
            let syms = isupport(state, net).prefix_symbols();
            let line = format_names(chan, &syms, &names);
            ev_line(state, net, &target, "•", &line);
        }
        return;
    }
    if code == 329 {
        // Sent with 324: silent when that was zchat's own mode query.
        let chan = text.split_whitespace().next().unwrap_or("");
        if take_quiet(state, net, &format!("{chan} 329")) {
            return;
        }
    }
    if let Some(line) = whois_line(code, &text) {
        let nick = text.split_whitespace().next().unwrap_or("");
        let target = whois_buffer(
            state,
            net,
            nick,
            matches!(code, 318 | 369),
            &cx.current_name(),
        );
        print(
            state,
            net,
            &target,
            &[Part::T("whois", "event"), Part::Tab, Part::Body(&line, "")],
            false,
        );
        return;
    }
    match code {
        305 | 306 => {
            if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                ns.away = code == 306;
            }
            crate::ui::layout::schedule(state);
            let msg = if code == 306 {
                "You have been marked as away"
            } else {
                "You are no longer marked as away"
            };
            sys(state, net, STATUS, msg);
        }
        221 => {
            if let Some(ns) = state.borrow_mut().nets.get_mut(&net) {
                ns.usermodes = merge_modes("", text.trim());
            }
            crate::ui::layout::schedule(state);
            let me = state.borrow().nick(net);
            if !take_quiet(state, net, &me) {
                sys(
                    state,
                    net,
                    STATUS,
                    &format!("Your user modes: {}", text.trim()),
                );
            }
        }
        324 => {
            // "<channel> <modes> [params…]"
            let mut it = text.split_whitespace();
            if let (Some(chan), Some(modes)) = (it.next(), it.next()) {
                let isup = isupport(state, net);
                if let Some(b) = state.borrow_mut().buffer_mut(net, chan) {
                    b.modes = isup.merge_modes("", modes);
                }
                crate::ui::layout::schedule(state);
                if take_quiet(state, net, chan) {
                    // Its creation time (329) is just as unasked for.
                    quiet_query(state, net, &format!("{chan} 329"));
                } else {
                    take_quiet(state, net, &format!("{chan} 329"));
                    let line = text.split_once(' ').map_or("", |x| x.1).trim().to_string();
                    let target = if state.borrow().buffer(net, chan).is_some() {
                        chan.to_string()
                    } else {
                        cx.current_name()
                    };
                    ev_line(
                        state,
                        net,
                        &target,
                        "•",
                        &format!("Modes for {chan}: {line}"),
                    );
                }
            }
        }
        _ if readable::readable(code, &text).is_some() => {
            let Some(r) = readable::readable(code, &text) else {
                return;
            };
            if matches!(code, 401 | 406) {
                // The end of a /whois or /whowas of someone not there.
                if let Some(nick) = &r.about {
                    let target = whois_buffer(state, net, nick, true, &cx.current_name());
                    return reply_line(state, net, &target, &r);
                }
            }
            let fallback = cx.current_name();
            let target = existing_or(state, net, r.about.as_deref().unwrap_or(""), &fallback);
            reply_line(state, net, &target, &r);
        }
        _ if (400..600).contains(&code) => {
            // Other errors: in the buffer they are about, else where the user is.
            let first = text.split_whitespace().next().unwrap_or("");
            let target = existing_or(state, net, first, &cx.current_name());
            let code_s = format!("{code:03}");
            print(
                state,
                net,
                &target,
                &[Part::T(&code_s, "err"), Part::Tab, Part::Body(&text, "err")],
                false,
            );
        }
        _ => {
            let code_s = format!("{code:03}");
            print(
                state,
                net,
                STATUS,
                &[Part::T(&code_s, "ts"), Part::Tab, Part::Body(&text, "")],
                false,
            );
        }
    }
}

fn reply_line(state: &Shared, net: NetId, target: &str, r: &readable::Reply) {
    if r.err {
        sys_err(state, net, target, &r.text);
    } else {
        ev_line(state, net, target, "•", &r.text);
    }
}

/// Format a WHOIS/WHOWAS numeric (text = params after our nick + trailing).
fn whois_line(code: u16, text: &str) -> Option<String> {
    const WHOIS: &[u16] = &[
        276, 301, 307, 310, 311, 312, 313, 314, 317, 318, 319, 320, 330, 335, 338, 369, 378, 379,
        671,
    ];
    if !WHOIS.contains(&code) {
        return None;
    }
    let mut w = text.splitn(2, ' ');
    let nick = w.next().unwrap_or("");
    let rest = w.next().unwrap_or("");
    let words: Vec<&str> = rest.split(' ').collect();
    let tail = |from: usize| words.get(from..).map(|s| s.join(" ")).unwrap_or_default();
    let body = match code {
        311 | 314 => format!(
            "{}@{} — {}{}",
            words.first().unwrap_or(&""),
            words.get(1).unwrap_or(&""),
            tail(3),
            if code == 314 { " (was)" } else { "" }
        ),
        312 => format!("server {} ({})", words.first().unwrap_or(&""), tail(1)),
        317 => {
            let idle: u64 = words.first().and_then(|s| s.parse().ok()).unwrap_or(0);
            let (h, m, s) = (idle / 3600, (idle % 3600) / 60, idle % 60);
            let idle_s = if h > 0 {
                format!("{h}h {m}m")
            } else if m > 0 {
                format!("{m}m {s}s")
            } else {
                format!("{s}s")
            };
            let signon = words
                .get(1)
                .and_then(|t| t.parse::<i64>().ok())
                .and_then(|t| glib::DateTime::from_unix_local(t).ok())
                .and_then(|d| d.format("%Y-%m-%d %H:%M").ok())
                .map(|d| format!(", signed on {d}"))
                .unwrap_or_default();
            format!("idle {idle_s}{signon}")
        }
        // "<ip> :actually using host" (EFnet) or "<user@host> <ip> :Actual
        // user@host, Actual IP" (Undernet): put the text before the values.
        // Others send one sentence, which stays as it is.
        338 => {
            let n = words
                .iter()
                .take_while(|w| w.contains(['.', ':', '@']))
                .count();
            if n == 0 || n == words.len() {
                rest.to_string()
            } else {
                format!("{} {}", tail(n), words[..n].join(" "))
            }
        }
        319 => format!("channels: {rest}"),
        330 => format!("logged in as {}", words.first().unwrap_or(&"")),
        301 => format!("is away: {rest}"),
        318 => "End of WHOIS".into(),
        369 => "End of WHOWAS".into(),
        671 => "is using a secure connection".into(),
        _ => rest.to_string(),
    };
    Some(format!("[{nick}] {body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whois_formatting() {
        assert_eq!(
            whois_line(311, "bob ~b host.example * Bob Smith").unwrap(),
            "[bob] ~b@host.example — Bob Smith"
        );
        assert_eq!(
            whois_line(317, "bob 7260 x seconds idle").unwrap(),
            "[bob] idle 2h 1m"
        );
        assert_eq!(
            whois_line(318, "bob End of /WHOIS list.").unwrap(),
            "[bob] End of WHOIS"
        );
        assert_eq!(
            whois_line(338, "bob 2001:db8::1 actually using host").unwrap(),
            "[bob] actually using host 2001:db8::1"
        );
        assert_eq!(
            whois_line(
                338,
                "bob ~b@host.example 192.0.2.1 Actual user@host, Actual IP"
            )
            .unwrap(),
            "[bob] Actual user@host, Actual IP ~b@host.example 192.0.2.1"
        );
        assert_eq!(
            whois_line(338, "bob is actually ~b@host.example [192.0.2.1]").unwrap(),
            "[bob] is actually ~b@host.example [192.0.2.1]"
        );
        assert_eq!(whois_line(338, "bob 192.0.2.1").unwrap(), "[bob] 192.0.2.1");
        assert!(whois_line(372, "motd").is_none());
    }
}
