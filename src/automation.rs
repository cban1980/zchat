//! Logic shared by the desktop client and `zchat-core`: highlight and ignore
//! matching, the auto-op/voice list, and plain-text log lines. In bouncer
//! mode the core applies these while no client is attached.

use crate::config::{Behavior, Network};
use crate::event::AppEvent;
use crate::format;

/// Whole-word, case-insensitive match (formatting codes ignored).
pub fn mentions(text: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    let t = format::strip(text).to_lowercase();
    let n = word.to_lowercase();
    t.match_indices(&n).any(|(i, _)| {
        let before = t[..i].chars().next_back();
        let after = t[i + n.len()..].chars().next();
        let boundary =
            |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-'));
        boundary(before) && boundary(after)
    })
}

/// Case-insensitive glob (`*`, `?`) match.
fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// The account glob of an `account:NAME` / `$a:NAME` entry.
fn account_pattern(p: &str) -> Option<&str> {
    let lower = p.get(..8).map(str::to_ascii_lowercase);
    if lower.as_deref() == Some("account:") {
        return Some(&p[8..]);
    }
    p.strip_prefix("$a:").or_else(|| p.strip_prefix("$A:"))
}

/// Does `pattern` match? A nick glob, a `nick!user@host` glob, or
/// `account:NAME` / `$a:NAME` (a glob on the services account, which only
/// matches when the account is known: `account` is None or empty otherwise).
fn mask_matches(pattern: &str, nick: &str, mask: &str, account: Option<&str>) -> bool {
    let p = pattern.trim();
    if p.is_empty() {
        return false;
    }
    if let Some(a) = account_pattern(p) {
        return match account.filter(|x| !x.is_empty()) {
            Some(acc) => !a.is_empty() && glob_match(a, acc),
            None => false,
        };
    }
    if p.contains('!') || p.contains('@') {
        glob_match(p, mask)
    } else {
        glob_match(p, nick)
    }
}

pub fn is_ignored(bh: &Behavior, nick: &str, mask: &str) -> bool {
    is_ignored_acct(bh, nick, mask, None)
}

/// [`is_ignored`], also matching `account:` entries against `account`.
pub fn is_ignored_acct(bh: &Behavior, nick: &str, mask: &str, account: Option<&str>) -> bool {
    bh.ignore
        .iter()
        .any(|p| mask_matches(p, nick, mask, account))
}

pub fn is_highlight(bh: &Behavior, me: &str, from: &str, text: &str) -> bool {
    if bh
        .highlight_ignore_nicks
        .iter()
        .any(|n| n.trim().eq_ignore_ascii_case(from))
    {
        return false;
    }
    mentions(text, me)
        || bh
            .highlight_words
            .iter()
            .map(|w| w.trim())
            .any(|w| mentions(text, w))
}

/// Mode to give someone joining `channel` per the network's auto-op list
/// ('o', 'h' or 'v'), if any entry matches.
pub fn auto_mode_for(net: &Network, channel: &str, nick: &str, mask: &str) -> Option<char> {
    auto_mode_for_acct(net, channel, nick, mask, None)
}

/// [`auto_mode_for`], also matching `account:` entries against `account`
/// (the safe kind of entry: a bare nick can be taken by anyone).
pub fn auto_mode_for_acct(
    net: &Network,
    channel: &str,
    nick: &str,
    mask: &str,
    account: Option<&str>,
) -> Option<char> {
    let mut best: Option<char> = None;
    for e in &net.auto_modes {
        if !e.channel.trim().eq_ignore_ascii_case(channel)
            || !mask_matches(&e.mask, nick, mask, account)
        {
            continue;
        }
        let m = e
            .mode
            .trim()
            .trim_start_matches('+')
            .chars()
            .next()
            .unwrap_or('o');
        let rank = |c: char| match c {
            'o' => 0,
            'h' => 1,
            _ => 2,
        };
        if matches!(m, 'o' | 'h' | 'v') && best.is_none_or(|b| rank(m) < rank(b)) {
            best = Some(m);
        }
    }
    best
}

/// Can someone with channel prefix `my_prefix` (e.g. "@") set `mode`?
pub fn can_set(my_prefix: &str, mode: char) -> bool {
    let p = my_prefix.chars().next().unwrap_or(' ');
    match mode {
        'v' => "~&@%".contains(p),
        _ => "~&@".contains(p),
    }
}

/// A copy of `text` with the password hidden if it is a services login or
/// registration (`IDENTIFY pw`, `REGISTER pw email`, `GHOST nick pw` … sent
/// to NickServ & co.), or None if there's nothing to hide.
pub fn mask_secrets(target: &str, text: &str) -> Option<String> {
    let t = target.to_ascii_lowercase();
    if !(t.ends_with("serv") || t == "q" || t.starts_with("q@")) {
        return None;
    }
    let mut words = text.trim_start().splitn(2, ' ');
    let cmd = words.next()?;
    let rest = words.next().filter(|r| !r.trim().is_empty())?;
    let secret = matches!(
        cmd.to_ascii_lowercase().as_str(),
        "identify"
            | "id"
            | "register"
            | "ghost"
            | "regain"
            | "recover"
            | "release"
            | "login"
            | "auth"
            | "setpass"
            | "drop"
    ) || (cmd.eq_ignore_ascii_case("set")
        && rest.to_ascii_lowercase().starts_with("password"));
    secret.then(|| format!("{cmd} ********"))
}

/// (buffer, text) for a chat log line, or None for events not logged.
pub fn log_line(ev: &AppEvent, me: &str) -> Option<(String, String)> {
    let chan_or = |target: &str, from: &str| {
        if let Some(chan) = crate::irc::message::message_channel(target) {
            chan.to_string()
        } else if from.eq_ignore_ascii_case(me) {
            target.to_string()
        } else {
            from.to_string()
        }
    };
    Some(match ev {
        AppEvent::Privmsg {
            from, target, text, ..
        } => {
            let buf = chan_or(target, from);
            let masked = mask_secrets(target, text);
            let text = masked.as_ref().unwrap_or(text);
            match text
                .strip_prefix("\x01ACTION ")
                .map(|t| t.trim_end_matches('\x01'))
            {
                Some(a) => (buf, format!("* {from} {}", format::strip(a))),
                None if text.starts_with('\x01') => return None,
                None => (buf, format!("<{from}> {}", format::strip(text))),
            }
        }
        AppEvent::Notice {
            from, target, text, ..
        } if !from.is_empty() && !text.starts_with('\x01') => (
            chan_or(target, from),
            format!("-{from}- {}", format::strip(text)),
        ),
        AppEvent::Join { who, channel, .. } => {
            (channel.clone(), format!("--> {who} joined {channel}"))
        }
        AppEvent::Part {
            who,
            channel,
            reason,
        } => (
            channel.clone(),
            format!("<-- {who} left {}", reason.clone().unwrap_or_default()),
        ),
        AppEvent::Kick {
            channel,
            who,
            by,
            reason,
        } => (
            channel.clone(),
            format!(
                "<-- {by} kicked {who} ({})",
                reason.clone().unwrap_or_default()
            ),
        ),
        AppEvent::Topic { channel, topic, .. } => (
            channel.clone(),
            format!("--- topic: {}", format::strip(topic)),
        ),
        AppEvent::Mode { target, by, modes } if crate::irc::is_channel(target) => {
            (target.clone(), format!("--- {by} sets mode {modes}"))
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_detection() {
        assert!(mentions("hey zed: hi", "zed"));
        assert!(!mentions("zedd is here", "zed"));
        assert!(mentions("ZED!", "zed"));
        assert!(mentions("\x02zed\x02 look", "zed"));
        assert!(mentions("🦀 zed 🦀", "zed"));
    }

    #[test]
    fn globbing() {
        assert!(glob_match("*!*@*.example.com", "bot!x@host.example.com"));
        assert!(glob_match("bot?", "Bot1"));
        assert!(!glob_match("bot?", "bot12"));
        assert!(glob_match("*", ""));
    }
    #[test]
    fn ignore_by_account() {
        let bh = Behavior {
            ignore: vec!["account:spammer".into(), "troll!*@*".into()],
            ..Behavior::default()
        };
        assert!(is_ignored_acct(
            &bh,
            "anyone",
            "anyone!u@h",
            Some("Spammer")
        ));
        assert!(!is_ignored_acct(&bh, "spammer", "spammer!u@h", None));
        assert!(is_ignored(&bh, "troll", "troll!x@y"));
        assert!(!is_ignored_acct(&bh, "bob", "bob!u@h", Some("bob")));
    }

    use crate::config::AutoMode;

    #[test]
    fn auto_op_list() {
        let e = |channel: &str, mask: &str, mode: &str| AutoMode {
            channel: channel.into(),
            mask: mask.into(),
            mode: mode.into(),
        };
        let n = Network {
            auto_modes: vec![
                e("#ops", "*!*@trusted.example", "v"),
                e("#ops", "alice", "o"),
                e("#Other", "bob", "v"),
            ],
            ..Network::default()
        };
        // Highest mode wins within a channel.
        assert_eq!(
            auto_mode_for(&n, "#OPS", "alice", "alice!a@trusted.example"),
            Some('o')
        );
        // Lists are per channel: #ops entries don't apply elsewhere.
        assert_eq!(
            auto_mode_for(&n, "#other", "alice", "alice!a@trusted.example"),
            None
        );
        assert_eq!(auto_mode_for(&n, "#other", "bob", "bob!b@else"), Some('v'));
        assert_eq!(auto_mode_for(&n, "#ops", "bob", "bob!b@else"), None);
        // Account entries match the services account only.
        let n = Network {
            auto_modes: vec![e("#acc", "account:Alice*", "o"), e("#acc", "$a:bob", "v")],
            ..Network::default()
        };
        let m = |nick: &str, acc: Option<&str>| {
            auto_mode_for_acct(&n, "#acc", nick, &format!("{nick}!u@h"), acc)
        };
        assert_eq!(m("anyone", Some("alice_main")), Some('o'));
        assert_eq!(m("alice", None), None, "a nick is not an account");
        assert_eq!(m("alice", Some("")), None);
        assert_eq!(m("x", Some("BOB")), Some('v'));
        assert_eq!(auto_mode_for(&n, "#acc", "bob", "bob!u@h"), None);
        assert!(can_set("@", 'o') && can_set("%", 'v') && !can_set("%", 'o') && !can_set("", 'v'));
    }

    #[test]
    fn passwords_to_services_are_masked() {
        assert_eq!(
            mask_secrets("NickServ", "IDENTIFY acc hunter2").as_deref(),
            Some("IDENTIFY ********")
        );
        assert_eq!(
            mask_secrets("nickserv", "set password x").as_deref(),
            Some("set ********")
        );
        assert_eq!(mask_secrets("NickServ", "INFO bob"), None);
        assert_eq!(mask_secrets("#chan", "identify x"), None);
        let ev = AppEvent::Privmsg {
            from: "me".into(),
            mask: String::new(),
            target: "NickServ".into(),
            text: "identify hunter2".into(),
        };
        assert_eq!(log_line(&ev, "me").unwrap().1, "<me> identify ********");
    }

    #[test]
    fn log_lines() {
        let ev = AppEvent::Privmsg {
            from: "bob".into(),
            mask: String::new(),
            target: "me".into(),
            text: "\x02hi\x02".into(),
        };
        assert_eq!(log_line(&ev, "me"), Some(("bob".into(), "<bob> hi".into())));
    }
}
