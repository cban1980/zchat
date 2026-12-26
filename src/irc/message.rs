//! A small, allocation-light parser for RFC 1459 / RFC 2812 style IRC
//! messages with IRCv3 message tags. Deliberately self-contained so the
//! client has no heavy protocol dependency.

/// A parsed inbound IRC line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IrcMessage {
    /// IRCv3 message tags (`@key=value;…`), values unescaped. A tag without
    /// a value has an empty string.
    pub tags: Vec<(String, String)>,
    /// The source prefix without the leading `:` (e.g. `nick!user@host`), if any.
    pub prefix: Option<String>,
    /// The command or three-digit numeric (e.g. `PRIVMSG`, `001`), uppercase.
    pub command: String,
    /// All parameters; the trailing (`:`-prefixed) one, if any, is last.
    pub params: Vec<String>,
}

impl IrcMessage {
    /// Parse one line (the terminating CRLF is optional). Returns `None` for
    /// empty or malformed lines (e.g. tags or a prefix without a command).
    pub fn parse(line: &str) -> Option<IrcMessage> {
        let mut rest = line.trim_end_matches(['\r', '\n']).trim_start_matches(' ');
        if rest.is_empty() {
            return None;
        }
        let mut msg = IrcMessage::default();

        if let Some(stripped) = rest.strip_prefix('@') {
            let (tags, after) = stripped.split_once(' ')?;
            msg.tags = tags
                .split(';')
                .filter(|t| !t.is_empty())
                .map(|t| match t.split_once('=') {
                    Some((k, v)) => (k.to_string(), unescape_tag(v)),
                    None => (t.to_string(), String::new()),
                })
                .collect();
            rest = after.trim_start_matches(' ');
        }

        if let Some(stripped) = rest.strip_prefix(':') {
            let (prefix, after) = stripped.split_once(' ')?;
            if !prefix.is_empty() {
                msg.prefix = Some(prefix.to_string());
            }
            rest = after.trim_start_matches(' ');
        }

        // Middle params are separated by (possibly repeated) spaces; a
        // param starting with ':' is the trailing one and runs to the end.
        let mut first = true;
        while !rest.is_empty() {
            if !first && rest.starts_with(':') {
                msg.params.push(rest[1..].to_string());
                break;
            }
            let (word, after) = rest.split_once(' ').unwrap_or((rest, ""));
            if first {
                msg.command = word.to_ascii_uppercase();
                first = false;
            } else {
                msg.params.push(word.to_string());
            }
            rest = after.trim_start_matches(' ');
        }
        if msg.command.is_empty() {
            return None;
        }
        Some(msg)
    }

    /// The nickname portion of the prefix (`nick` out of `nick!user@host`).
    pub fn source_nick(&self) -> Option<&str> {
        self.prefix
            .as_deref()
            .map(|p| p.split(['!', '@']).next().unwrap_or(p))
    }

    /// Parameter at `idx` (the trailing one counts like any other).
    pub fn param(&self, idx: usize) -> Option<&str> {
        self.params.get(idx).map(String::as_str)
    }

    /// The last parameter.
    pub fn last_param(&self) -> Option<&str> {
        self.params.last().map(String::as_str)
    }

    /// Parameters from `from` on, joined with spaces (numerics' text).
    pub fn params_from(&self, from: usize) -> String {
        self.params.get(from..).unwrap_or_default().join(" ")
    }

    /// Value of a message tag (`Some("")` for a tag without a value).
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The `server-time` tag as unix seconds, if present and valid.
    pub fn server_time(&self) -> Option<i64> {
        self.tag("time")
            .and_then(parse_server_time_ms)
            .map(|ms| ms.div_euclid(1000))
    }
}

/// Undo IRCv3 tag value escaping (`\:` `\s` `\\` `\r` `\n`).
fn unescape_tag(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(':') => out.push(';'),
            Some('s') => out.push(' '),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Parse a `server-time` value (`2024-01-02T03:04:05.678Z`) to unix ms.
pub fn parse_server_time_ms(v: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(v.trim())
        .ok()
        .map(|d| d.timestamp_millis())
}

/// Format unix milliseconds as a `server-time` / CHATHISTORY timestamp.
pub fn format_server_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

/// True if `target` looks like a channel name rather than a nick (default
/// channel types; see [`super::isupport::Isupport::is_channel`] for the
/// server's actual `CHANTYPES`).
pub fn is_channel(target: &str) -> bool {
    target.starts_with(['#', '&', '+', '!'])
}

/// The channel a PRIVMSG/NOTICE target is for, for code without the
/// server's ISUPPORT at hand: `#chan`, and STATUSMSG targets like `@#chan`
/// / `+#chan` → `#chan`. None for a private message. See
/// [`super::isupport::Isupport::target_channel`] for the exact version.
pub fn message_channel(target: &str) -> Option<&str> {
    let rest = target.trim_start_matches(['~', '&', '@', '%', '+', '!']);
    if rest.len() < target.len() && rest.starts_with('#') {
        return Some(rest);
    }
    is_channel(target).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_privmsg() {
        let m = IrcMessage::parse(":alice!a@host PRIVMSG #chan :hello world").unwrap();
        assert_eq!(m.source_nick(), Some("alice"));
        assert_eq!(m.command, "PRIVMSG");
        assert_eq!(m.params, vec!["#chan", "hello world"]);
        assert_eq!(m.last_param(), Some("hello world"));
    }

    #[test]
    fn parses_without_prefix_and_trailing_colon() {
        let m = IrcMessage::parse("PING :server1").unwrap();
        assert_eq!(m.command, "PING");
        assert_eq!(m.param(0), Some("server1"));
        // A bare trailing word without ':' is just a param.
        let m = IrcMessage::parse(":a!b@c PRIVMSG #x hi").unwrap();
        assert_eq!(m.param(1), Some("hi"));
        // Empty trailing.
        let m = IrcMessage::parse(":a TOPIC #x :").unwrap();
        assert_eq!(m.params, vec!["#x", ""]);
        // ':' inside a middle param and " :" inside the trailing one.
        let m = IrcMessage::parse("CMD a:b :c :d").unwrap();
        assert_eq!(m.params, vec!["a:b", "c :d"]);
        // Repeated spaces.
        let m = IrcMessage::parse(":s  001   me  :Welcome").unwrap();
        assert_eq!(m.command, "001");
        assert_eq!(m.params, vec!["me", "Welcome"]);
    }

    #[test]
    fn parses_tags() {
        let m = IrcMessage::parse(
            "@time=2024-01-02T03:04:05.678Z;msgid=x\\sy\\:z;+draft/flag :x!y@z JOIN #a",
        )
        .unwrap();
        assert_eq!(m.command, "JOIN");
        assert_eq!(m.source_nick(), Some("x"));
        assert_eq!(m.tag("msgid"), Some("x y;z"));
        assert_eq!(m.tag("+draft/flag"), Some(""));
        assert_eq!(m.server_time(), Some(1_704_164_645));
        assert_eq!(
            format_server_time(1_704_164_645_678),
            "2024-01-02T03:04:05.678Z"
        );
    }

    #[test]
    fn rejects_malformed() {
        for l in [
            "",
            "\r\n",
            "@tags-only",
            ":prefix-only",
            ":p ",
            "@a=b :p",
            "   ",
        ] {
            assert!(IrcMessage::parse(l).is_none(), "{l:?}");
        }
        assert_eq!(unescape_tag("a\\"), "a");
    }

    #[test]
    fn channel_detection() {
        assert!(is_channel("#rust"));
        assert!(!is_channel("alice"));
        assert_eq!(message_channel("@#rust"), Some("#rust"));
        assert_eq!(message_channel("+#rust"), Some("#rust"));
        assert_eq!(message_channel("&local"), Some("&local"));
        assert_eq!(message_channel("alice"), None);
    }
}
