//! Small protocol helpers for the IRCv3 extras the session handles itself
//! (kept apart from `isupport.rs` on purpose): classic netsplit quit
//! reasons, the `UTF8ONLY` / `BOT` ISUPPORT tokens, and TAGMSG client tags.

use super::message::IrcMessage;

/// Is `reason` a classic netsplit quit message, "irc.a.net irc.b.net" (two
/// different hostnames and nothing else)? Returns the two servers.
pub fn netsplit_reason(reason: &str) -> Option<(&str, &str)> {
    let mut it = reason.split(' ');
    let (Some(a), Some(b), None) = (it.next(), it.next(), it.next()) else {
        return None;
    };
    let host = |h: &str| {
        let parts: Vec<&str> = h.split('.').collect();
        h.len() <= 255
            && parts.len() >= 2
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '*')
            })
            // The last label of a hostname is never all digits ("1.5" is a
            // version number, not a server).
            && !parts.last().is_some_and(|l| l.chars().all(|c| c.is_ascii_digit()))
    };
    (host(a) && host(b) && !a.eq_ignore_ascii_case(b)).then_some((a, b))
}

/// ISUPPORT tokens the session reads itself (the general parser lives in
/// `isupport.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extras {
    /// `UTF8ONLY`: the server only accepts UTF-8.
    pub utf8_only: bool,
    /// `BOT=<mode>`: the user mode (also the WHO flag) marking bots.
    pub bot_mode: Option<char>,
}

impl Extras {
    /// Apply the tokens of one 005 line.
    pub fn apply<'a>(&mut self, tokens: impl IntoIterator<Item = &'a str>) {
        for t in tokens {
            let (neg, t) = match t.strip_prefix('-') {
                Some(t) => (true, t),
                None => (false, t),
            };
            let (key, value) = t.split_once('=').unwrap_or((t, ""));
            match key.to_ascii_uppercase().as_str() {
                "UTF8ONLY" => self.utf8_only = !neg,
                "BOT" => self.bot_mode = if neg { None } else { value.chars().next() },
                _ => {}
            }
        }
    }

    /// Is the bot flag among a WHO reply's flags ("H", "G*@B" …)?
    pub fn who_is_bot(&self, flags: &str) -> Option<bool> {
        self.bot_mode.map(|b| flags.contains(b))
    }
}

/// What a TAGMSG carries that zchat shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagMsg {
    /// `+typing=active|paused|done`.
    Typing(String),
    /// `+draft/react=<emoji>`, with `+draft/reply=<msgid>` if present.
    React {
        reaction: String,
        reply_to: Option<String>,
    },
}

/// A client tag, with or without the `draft/` prefix (servers and clients
/// moved from `+draft/x` to `+x` at different times).
fn client_tag<'a>(msg: &'a IrcMessage, name: &str) -> Option<&'a str> {
    msg.tag(&format!("+{name}"))
        .or_else(|| msg.tag(&format!("+draft/{name}")))
}

/// Interpret a TAGMSG.
pub fn tagmsg(msg: &IrcMessage) -> Option<TagMsg> {
    if let Some(r) = client_tag(msg, "react") {
        let reaction: String = r.chars().filter(|c| !c.is_control()).take(32).collect();
        if !reaction.trim().is_empty() {
            return Some(TagMsg::React {
                reaction,
                reply_to: client_tag(msg, "reply")
                    .filter(|m| !m.is_empty())
                    .map(String::from),
            });
        }
    }
    let t = client_tag(msg, "typing")?.to_ascii_lowercase();
    matches!(t.as_str(), "active" | "paused" | "done").then_some(TagMsg::Typing(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netsplit_reasons() {
        assert_eq!(
            netsplit_reason("irc.a.net irc.b.net"),
            Some(("irc.a.net", "irc.b.net"))
        );
        assert!(netsplit_reason("*.net *.split").is_some());
        assert!(netsplit_reason("hub.example.org leaf-2.example.org").is_some());
        assert!(netsplit_reason("Quit: bye").is_none());
        assert!(netsplit_reason("going to sleep").is_none());
        assert!(netsplit_reason("irc.a.net irc.a.net").is_none());
        assert!(netsplit_reason("irc.a.net IRC.A.NET").is_none());
        assert!(netsplit_reason("a.b c.d e.f").is_none());
        assert!(netsplit_reason("irc.a.net  irc.b.net").is_none());
        assert!(netsplit_reason("upgrading to 1.5 2.0").is_none());
        assert!(netsplit_reason("version 1.5").is_none());
        assert!(netsplit_reason("").is_none());
        assert!(netsplit_reason("Ping timeout: 240 seconds").is_none());
    }

    #[test]
    fn isupport_extras() {
        let mut e = Extras::default();
        e.apply(["UTF8ONLY", "BOT=B", "CHANTYPES=#"]);
        assert!(e.utf8_only);
        assert_eq!(e.who_is_bot("H*B"), Some(true));
        assert_eq!(e.who_is_bot("G"), Some(false));
        e.apply(["-UTF8ONLY", "-BOT"]);
        assert_eq!(e, Extras::default());
        assert_eq!(e.who_is_bot("HB"), None);
    }

    #[test]
    fn tagmsg_typing_and_reactions() {
        let m = |l: &str| IrcMessage::parse(l).unwrap();
        assert_eq!(
            tagmsg(&m("@+typing=active :a!u@h TAGMSG #c")),
            Some(TagMsg::Typing("active".into()))
        );
        assert_eq!(
            tagmsg(&m("@+draft/typing=done :a!u@h TAGMSG #c")),
            Some(TagMsg::Typing("done".into()))
        );
        assert_eq!(tagmsg(&m("@+typing=bogus :a!u@h TAGMSG #c")), None);
        assert_eq!(
            tagmsg(&m("@+draft/react=👍;+draft/reply=abc123 :a!u@h TAGMSG #c")),
            Some(TagMsg::React {
                reaction: "👍".into(),
                reply_to: Some("abc123".into())
            })
        );
        assert_eq!(
            tagmsg(&m("@+react=🎉 :a!u@h TAGMSG #c")),
            Some(TagMsg::React {
                reaction: "🎉".into(),
                reply_to: None
            })
        );
        assert_eq!(tagmsg(&m("@msgid=x :a!u@h TAGMSG #c")), None);
    }
}
