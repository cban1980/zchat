//! A small, allocation-light parser for RFC 1459 / RFC 2812 style IRC
//! messages (IRCv3 tags are tolerated and skipped). This is deliberately
//! self-contained so the client has no heavy protocol dependency.

/// A parsed inbound IRC line.
#[derive(Clone, Debug, Default)]
pub struct IrcMessage {
    /// The source prefix without the leading `:` (e.g. `nick!user@host`), if any.
    pub prefix: Option<String>,
    /// The command or three-digit numeric (e.g. `PRIVMSG`, `001`).
    pub command: String,
    /// Middle parameters (everything before the trailing parameter).
    pub params: Vec<String>,
    /// The trailing parameter (the part after ` :`), if any.
    pub trailing: Option<String>,
}

impl IrcMessage {
    /// Parse one line (without the terminating CRLF).
    pub fn parse(line: &str) -> Option<IrcMessage> {
        let mut rest = line.trim_end_matches(['\r', '\n']);
        if rest.is_empty() {
            return None;
        }

        // IRCv3 message tags: "@tag=value;... " — skip for now.
        if let Some(stripped) = rest.strip_prefix('@') {
            match stripped.split_once(' ') {
                Some((_tags, after)) => rest = after.trim_start(),
                None => return None,
            }
        }

        let mut msg = IrcMessage::default();

        // Optional prefix.
        if let Some(stripped) = rest.strip_prefix(':') {
            match stripped.split_once(' ') {
                Some((prefix, after)) => {
                    msg.prefix = Some(prefix.to_string());
                    rest = after.trim_start();
                }
                None => return None,
            }
        }

        // Trailing parameter.
        let (head, trailing) = match rest.split_once(" :") {
            Some((h, t)) => (h, Some(t.to_string())),
            None => (rest, None),
        };
        msg.trailing = trailing;

        let mut parts = head.split_whitespace();
        msg.command = parts.next()?.to_ascii_uppercase();
        msg.params = parts.map(|s| s.to_string()).collect();
        Some(msg)
    }

    /// The nickname portion of the prefix (`nick` out of `nick!user@host`).
    pub fn source_nick(&self) -> Option<&str> {
        self.prefix
            .as_deref()
            .map(|p| p.split(['!', '@']).next().unwrap_or(p))
    }

    /// Convenience: parameter at `idx`, or the trailing param if `idx` is the
    /// one just past the middle params.
    pub fn param(&self, idx: usize) -> Option<&str> {
        if idx < self.params.len() {
            Some(&self.params[idx])
        } else if idx == self.params.len() {
            self.trailing.as_deref()
        } else {
            None
        }
    }

    /// The last parameter, whether it was trailing or middle.
    pub fn last_param(&self) -> Option<&str> {
        self.trailing
            .as_deref()
            .or_else(|| self.params.last().map(|s| s.as_str()))
    }
}

/// True if `target` looks like a channel name rather than a nick.
pub fn is_channel(target: &str) -> bool {
    target.starts_with(['#', '&', '+', '!'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_privmsg() {
        let m = IrcMessage::parse(":alice!a@host PRIVMSG #chan :hello world").unwrap();
        assert_eq!(m.source_nick(), Some("alice"));
        assert_eq!(m.command, "PRIVMSG");
        assert_eq!(m.params, vec!["#chan".to_string()]);
        assert_eq!(m.trailing.as_deref(), Some("hello world"));
    }

    #[test]
    fn parses_numeric_without_prefix() {
        let m = IrcMessage::parse("PING :server1").unwrap();
        assert_eq!(m.command, "PING");
        assert_eq!(m.trailing.as_deref(), Some("server1"));
    }

    #[test]
    fn skips_ircv3_tags() {
        let m = IrcMessage::parse("@time=now :x!y@z JOIN #a").unwrap();
        assert_eq!(m.command, "JOIN");
        assert_eq!(m.source_nick(), Some("x"));
    }

    #[test]
    fn channel_detection() {
        assert!(is_channel("#rust"));
        assert!(!is_channel("alice"));
    }
}
