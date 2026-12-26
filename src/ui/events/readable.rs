//! Human-readable texts for numeric replies, and which channel or nick
//! each one is about (so it can be shown in that buffer).

use gtk::glib;

/// A numeric reply, ready to print.
#[derive(Debug, PartialEq)]
pub(super) struct Reply {
    /// The channel or nick it is about: shown in that buffer if it exists.
    pub about: Option<String>,
    pub text: String,
    pub err: bool,
}

/// A unix time as a local date ("2026-12-26 14:05").
pub(super) fn local_date(epoch: &str) -> Option<String> {
    let t = epoch.parse::<i64>().ok()?;
    let d = glib::DateTime::from_unix_local(t).ok()?;
    d.format("%Y-%m-%d %H:%M").ok().map(|s| s.to_string())
}

/// `text` is the numeric's params after our nick, joined by spaces.
pub(super) fn readable(code: u16, text: &str) -> Option<Reply> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let w = |i: usize| words.get(i).copied().unwrap_or("");
    // Everything from word `i` on (the server's own wording).
    let from = |i: usize| words.get(i..).map(|s| s.join(" ")).unwrap_or_default();
    let about0 = || (!w(0).is_empty()).then(|| w(0).to_string());
    let about1 = || (!w(1).is_empty()).then(|| w(1).to_string());
    let (about, text, err) = match code {
        // ---- Errors ----
        401 => (about0(), format!("{}: no such nick or channel", w(0)), true),
        402 => (None, format!("{}: no such server", w(0)), true),
        403 => (about0(), format!("{}: no such channel", w(0)), true),
        404 => (
            about0(),
            format!(
                "Cannot send to {}: {} — the channel may be moderated (+m, you need voice), \
                 or only take messages from members or registered nicks",
                w(0),
                from(1)
            ),
            true,
        ),
        405 => (
            about0(),
            format!("Cannot join {}: you have joined too many channels", w(0)),
            true,
        ),
        406 => (about0(), format!("{}: there was no such nick", w(0)), true),
        407 => (None, format!("{}: too many targets", w(0)), true),
        412 => (None, "No text to send".into(), true),
        421 => (None, format!("Unknown command: {}", w(0)), true),
        432 => (None, format!("{}: invalid nickname", w(0)), true),
        433 => (None, format!("Nickname {} is already in use", w(0)), true),
        436 => (None, format!("Nickname collision for {}", w(0)), true),
        437 => (
            about0(),
            format!("{} is temporarily unavailable", w(0)),
            true,
        ),
        441 => (about1(), format!("{} is not on {}", w(0), w(1)), true),
        442 => (about0(), format!("You're not on {}", w(0)), true),
        443 => (about1(), format!("{} is already on {}", w(0), w(1)), true),
        464 => (None, "Password incorrect".into(), true),
        467 => (
            about0(),
            format!("{}: the channel key is already set", w(0)),
            true,
        ),
        471 => (
            about0(),
            format!("Cannot join {}: the channel is full (+l)", w(0)),
            true,
        ),
        473 => (
            about0(),
            format!(
                "Cannot join {0}: it is invite only (+i) — ask an operator to /invite you, \
                 or /knock {0}",
                w(0)
            ),
            true,
        ),
        474 => (
            about0(),
            format!("Cannot join {}: you are banned (+b)", w(0)),
            true,
        ),
        475 => (
            about0(),
            format!(
                "Cannot join {0}: wrong or missing channel key (+k) — use /join {0} <key>",
                w(0)
            ),
            true,
        ),
        477 => (
            about0(),
            format!(
                "{}: you need a registered nick, identified with services ({})",
                w(0),
                from(1)
            ),
            true,
        ),
        478 => (
            about0(),
            format!("Cannot add {} to {}: the list is full", w(1), w(0)),
            true,
        ),
        481 => (
            None,
            "Permission denied: you are not an IRC operator".into(),
            true,
        ),
        482 => (
            about0(),
            format!("{}: you're not a channel operator", w(0)),
            true,
        ),
        489 => (
            about0(),
            format!("Cannot join {}: it needs a secure (TLS) connection", w(0)),
            true,
        ),
        491 => (None, "OPER failed: no O-line for your host".into(), true),
        712 => (
            about0(),
            format!("{}: too many knocks, try again later", w(0)),
            true,
        ),
        713 => (about0(), format!("{0} is open: just /join {0}", w(0)), true),
        714 => (about0(), format!("You are already on {}", w(0)), true),
        723 => (
            None,
            format!("Insufficient oper privileges (needs {})", w(0)),
            true,
        ),
        // ---- Replies ----
        329 => (
            about0(),
            format!("{} was created on {}", w(0), local_date(w(1))?),
            false,
        ),
        331 => (about0(), format!("No topic is set for {}", w(0)), false),
        333 => {
            let by = w(1).split('!').next().unwrap_or("");
            let when = local_date(w(2))
                .map(|d| format!(" on {d}"))
                .unwrap_or_default();
            (about0(), format!("Topic set by {by}{when}"), false)
        }
        381 => (None, "You are now an IRC operator".into(), false),
        391 => (None, format!("Time on {}: {}", w(0), from(1)), false),
        351 => {
            let extra = from(2);
            let extra = if extra.is_empty() {
                String::new()
            } else {
                format!(" ({extra})")
            };
            (None, format!("{} runs {}{extra}", w(1), w(0)), false)
        }
        256 => (None, format!("Administrative info for {}:", w(0)), false),
        257..=259 | 371 | 211..=218 | 240..=249 | 15 | 6 => (None, text.to_string(), false),
        374 => (None, "End of INFO".into(), false),
        219 => (None, format!("End of STATS {}", w(0)), false),
        17 | 7 => (None, "End of MAP".into(), false),
        303 => (
            None,
            if words.is_empty() {
                "None of them is online".into()
            } else {
                format!("Online: {}", words.join(", "))
            },
            false,
        ),
        302 => (
            None,
            if words.is_empty() {
                "No such nick".into()
            } else {
                words
                    .iter()
                    .map(|e| userhost_entry(e))
                    .collect::<Vec<_>>()
                    .join("; ")
            },
            false,
        ),
        364 => {
            let hops = w(2);
            let info = from(3);
            let via = if w(0) == w(1) {
                String::new()
            } else {
                format!(" via {}", w(1))
            };
            (
                None,
                format!("{}{via} (hops {hops}){}", w(0), sep(&info)),
                false,
            )
        }
        365 => (None, "End of LINKS".into(), false),
        710 => (
            about0(),
            format!("{} asks for an invite to {}", w(1), w(0)),
            false,
        ),
        711 => (
            about0(),
            format!("Your knock on {} was delivered", w(0)),
            false,
        ),
        732 => (
            None,
            format!("Monitoring: {}", from(0).replace(',', ", ")),
            false,
        ),
        733 => (None, "End of MONITOR list".into(), false),
        734 => (
            None,
            format!("The MONITOR list is full (at most {})", w(0)),
            true,
        ),
        271 => (None, format!("Silenced: {}", w(1)), false),
        272 => (None, "End of SILENCE list".into(), false),
        281 => (None, format!("Accepted: {}", from(0)), false),
        282 => (None, "End of ACCEPT list".into(), false),
        718 => (
            about0(),
            format!(
                "{0} ({1}) wants to message you, but you only accept known users (+g): \
                 /accept {0} to allow",
                w(0),
                w(1)
            ),
            false,
        ),
        _ => return None,
    };
    Some(Reply { about, text, err })
}

fn sep(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!(": {s}")
    }
}

/// One USERHOST entry, "nick*=-user@host" → "nick is user@host (IRC operator, away)".
fn userhost_entry(e: &str) -> String {
    let Some((nick, rest)) = e.split_once('=') else {
        return e.to_string();
    };
    let (nick, oper) = match nick.strip_suffix('*') {
        Some(n) => (n, true),
        None => (nick, false),
    };
    let away = rest.starts_with('-');
    let host = rest.trim_start_matches(['+', '-']);
    let mut flags = Vec::new();
    if oper {
        flags.push("IRC operator");
    }
    if away {
        flags.push("away");
    }
    let flags = if flags.is_empty() {
        String::new()
    } else {
        format!(" ({})", flags.join(", "))
    };
    format!("{nick} is {host}{flags}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(code: u16, text: &str) -> Reply {
        readable(code, text).unwrap()
    }

    #[test]
    fn join_failures_are_about_the_channel() {
        let x = r(475, "#c Cannot join channel (+k)");
        assert_eq!(x.about.as_deref(), Some("#c"));
        assert!(x.err);
        assert!(x.text.contains("/join #c <key>"), "{}", x.text);
        assert!(r(471, "#c full").text.contains("full (+l)"));
        assert!(r(473, "#c x").text.contains("invite only"));
        assert!(r(474, "#c x").text.contains("banned"));
        assert!(r(477, "#c You need a registered nick")
            .text
            .contains("registered"));
        assert!(r(489, "#c x").text.contains("TLS"));
        let x = r(404, "#c Cannot send to channel (+m)");
        assert!(x
            .text
            .starts_with("Cannot send to #c: Cannot send to channel (+m)"));
        assert_eq!(r(482, "#c x").about.as_deref(), Some("#c"));
        // "<nick> <channel>": about the channel.
        assert_eq!(r(441, "bob #c x").about.as_deref(), Some("#c"));
        assert_eq!(r(441, "bob #c x").text, "bob is not on #c");
        assert_eq!(r(401, "bob No such nick").about.as_deref(), Some("bob"));
        assert_eq!(r(412, "No text to send").about, None);
    }

    #[test]
    fn replies() {
        assert_eq!(r(331, "#c No topic is set").text, "No topic is set for #c");
        assert!(r(333, "#c bob!b@h 1700000000")
            .text
            .starts_with("Topic set by bob on 2023-11-"));
        assert!(r(329, "#c 1700000000")
            .text
            .starts_with("#c was created on 2023-11-"));
        assert!(readable(329, "#c notanumber").is_none());
        assert_eq!(r(303, "alice bob").text, "Online: alice, bob");
        assert_eq!(r(303, "").text, "None of them is online");
        assert_eq!(
            r(302, "alice*=+a@h bob=-b@x").text,
            "alice is a@h (IRC operator); bob is b@x (away)"
        );
        assert_eq!(
            r(364, "leaf.test hub.test 1 Leaf server").text,
            "leaf.test via hub.test (hops 1): Leaf server"
        );
        assert_eq!(
            r(364, "hub.test hub.test 0 Hub").text,
            "hub.test (hops 0): Hub"
        );
        assert_eq!(
            r(351, "ircd-1.0 irc.test some comments").text,
            "irc.test runs ircd-1.0 (some comments)"
        );
        assert_eq!(
            r(391, "irc.test Saturday December 26 2026").text,
            "Time on irc.test: Saturday December 26 2026"
        );
        assert_eq!(r(381, "x").text, "You are now an IRC operator");
        assert!(r(723, "kill Insufficient oper privileges")
            .text
            .contains("kill"));
        assert_eq!(
            r(710, "#c bob!b@h has asked for an invite").text,
            "bob!b@h asks for an invite to #c"
        );
        assert!(readable(372, "motd").is_none());
    }
}
