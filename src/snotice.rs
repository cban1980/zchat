//! Server notices (the "snotices" IRC operators get, plus WALLOPS):
//! what kind each one is, and the user's filter rules for them.
//!
//! The ircds word their notices differently; [`classify`] knows the common
//! families: Solanum/charybdis/ircd-seven and hybrid/ratbox
//! (`*** Notice -- Client connecting: …`), InspIRCd (`*** CONNECT: …`),
//! UnrealIRCd (`*** Client connecting: …`) and Bahamut/DALnet
//! (`*** Notice -- …`, `*** Global -- …`, `*** Routing -- …`).
//!
//! Routing happens in the client (in bouncer mode too: the core only stores
//! and relays the notices), see `ui::snotices`.

use serde::{Deserialize, Serialize};

/// The per-network buffer server notices go to when
/// `behavior.server_notices_buffer` is on.
pub const SNOTICE_BUFFER: &str = "*snotices*";

/// What a server notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Connect,
    Exit,
    Nick,
    Kill,
    /// K/G/Z/D/X-lines, shuns, akills, RESVs: set, removed, expired, hit.
    Xline,
    Flood,
    Oper,
    /// Server links and splits.
    Link,
    Rehash,
    /// WALLOPS, OPERWALL, LOCOPS, GLOBOPS.
    Wallops,
    Other,
}

impl Category {
    pub const ALL: &'static [Category] = &[
        Category::Connect,
        Category::Exit,
        Category::Nick,
        Category::Kill,
        Category::Xline,
        Category::Flood,
        Category::Oper,
        Category::Link,
        Category::Rehash,
        Category::Wallops,
        Category::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Category::Connect => "connect",
            Category::Exit => "exit",
            Category::Nick => "nick",
            Category::Kill => "kill",
            Category::Xline => "xline",
            Category::Flood => "flood",
            Category::Oper => "oper",
            Category::Link => "link",
            Category::Rehash => "rehash",
            Category::Wallops => "wallops",
            Category::Other => "other",
        }
    }

    /// The category called `s` (case-insensitive; a few aliases).
    pub fn parse(s: &str) -> Option<Category> {
        let s = s.trim().to_ascii_lowercase();
        let alias = match s.as_str() {
            "connects" | "conn" => "connect",
            "quit" | "exits" | "disconnect" => "exit",
            "nicks" => "nick",
            "kills" => "kill",
            "kline" | "gline" | "zline" | "dline" | "lines" | "ban" | "bans" => "xline",
            "spam" => "flood",
            "opers" => "oper",
            "split" | "links" | "server" => "link",
            "globops" | "operwall" | "locops" => "wallops",
            other => other,
        };
        Category::ALL.iter().copied().find(|c| c.name() == alias)
    }

    /// mIRC color (index into the theme's 16 colors) for the tag.
    pub fn color(self) -> u8 {
        match self {
            Category::Connect => 3,
            Category::Exit => 10,
            Category::Nick => 14,
            Category::Kill => 4,
            Category::Xline => 7,
            Category::Flood => 13,
            Category::Oper => 9,
            Category::Link => 6,
            Category::Rehash => 8,
            Category::Wallops => 11,
            Category::Other => 15,
        }
    }
}

/// `word` occurs in `s` (both lowercase) not glued to a letter or digit in
/// front: "k-line" in "a k-line for", "kline" in "klined", but not "dline"
/// in "deadline" or "eline" in "timeline".
fn has_word(s: &str, word: &str) -> bool {
    s.match_indices(word).any(|(i, _)| {
        s[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

const LINE_WORDS: &[&str] = &[
    "k-line", "kline", "k:line", "g-line", "gline", "g:line", "z-line", "zline", "z:line",
    "gzline", "gz-line", "d-line", "dline", "x-line", "xline", "e-line", "eline", "q-line",
    "qline", "r-line", "shun", "akill", "autokill", "resv",
];

/// The kind of server notice `text` is (formatting codes are ignored).
pub fn classify(text: &str) -> Category {
    let plain = crate::format::strip(text);
    let mut s = plain.trim();
    s = s.strip_prefix("***").map(str::trim_start).unwrap_or(s);

    // The notice's own label, if it has one: "Notice -- " (charybdis,
    // hybrid, Bahamut), "CONNECT: " (InspIRCd), "[connect.X] " (Unreal 6).
    let mut head = String::new();
    if let Some((h, rest)) = s.split_once(" -- ") {
        if !h.contains(' ') && h.len() <= 20 {
            head = h.to_ascii_lowercase();
            s = rest;
        }
    } else if let Some((h, rest)) = s.split_once(": ") {
        if h.len() >= 3 && h.len() <= 16 && h.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
            head = h.to_ascii_lowercase();
            s = rest;
        }
    } else if let Some(rest) = s.strip_prefix('[') {
        if let Some((h, rest)) = rest.split_once("] ") {
            if !h.contains(' ') {
                head = h.to_ascii_lowercase();
                s = rest;
            }
        }
    }
    let head = head.trim_start_matches("remote");
    let head_cat = match head.split(['.', '_']).next().unwrap_or("") {
        "global" | "globops" | "wallops" | "locops" | "operwall" | "chatops" => {
            Some(Category::Wallops)
        }
        "connect" => Some(if head.contains("disconnect") {
            Category::Exit
        } else {
            Category::Connect
        }),
        "quit" | "exit" | "disconnect" => Some(Category::Exit),
        "nick" => Some(Category::Nick),
        "kill" => Some(Category::Kill),
        "xline" | "tkl" | "kline" | "gline" | "zline" | "shun" => Some(Category::Xline),
        "oper" => Some(Category::Oper),
        "link" | "routing" => Some(Category::Link),
        "flood" | "spamfilter" => Some(Category::Flood),
        "rehash" => Some(Category::Rehash),
        _ => None,
    };

    let b = s.to_lowercase();
    let body_cat = if b.contains("client connecting") {
        Category::Connect
    } else if b.contains("client exiting") || b.contains("client disconnecting") {
        Category::Exit
    } else if b.starts_with("nick change")
        || b.contains("changed their nickname")
        || b.contains("changed his nickname")
        || b.contains("has changed nick")
    {
        Category::Nick
    } else if b.contains("kill message")
        || b.contains("local kill")
        || b.contains("remote kill")
        || b.contains("global kill")
        || b.starts_with("kill ")
        || b.contains(" has killed ")
    {
        Category::Kill
    } else if (b.contains("is now a") && (b.contains("operator") || b.contains("admin")))
        || b.contains("is now operator")
        || b.contains("failed oper")
        || b.contains("oper attempt")
    {
        Category::Oper
    } else if LINE_WORDS.iter().any(|w| has_word(&b, w)) {
        Category::Xline
    } else if b.contains("netsplit")
        || b.contains("netjoin")
        || b.contains("link with")
        || b.contains("server link")
        || b.contains("lost link")
        || b.contains("split from")
        || b.contains("being introduced")
        || b.contains("joined the network")
        || b.contains("is now synced")
        || b.contains("end of burst")
        || b.contains("squit")
        || (b.starts_with("server ") && b.contains("split"))
        || (b.starts_with("link ") && b.contains("->"))
    {
        Category::Link
    } else if b.contains("rehash") {
        Category::Rehash
    } else if b.contains("flood")
        || b.contains("spambot")
        || b.contains("spamfilter")
        || b.contains("excess")
        || b.contains("drone")
        || b.contains("target change")
    {
        Category::Flood
    } else {
        Category::Other
    };
    // A label says more than words in the text, except a generic one
    // ("Notice", "ANNOUNCEMENT").
    head_cat.unwrap_or(body_cat)
}

/// What a filter rule does with the notices it matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Don't show it.
    Hide,
    /// Put it in another buffer (`target`).
    Buffer,
    /// Show it where it would go, as a highlight (hotlist, notification).
    Highlight,
    /// Show it in the network's status buffer.
    Status,
}

impl Action {
    pub const ALL: &'static [Action] = &[
        Action::Hide,
        Action::Buffer,
        Action::Highlight,
        Action::Status,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Hide => "hide",
            Action::Buffer => "buffer",
            Action::Highlight => "highlight",
            Action::Status => "status",
        }
    }

    pub fn parse(s: &str) -> Option<Action> {
        let s = s.trim().to_ascii_lowercase();
        Action::ALL.iter().copied().find(|a| a.name() == s)
    }
}

/// One `[[snotice_filters]]` rule. Empty fields match anything; a rule
/// whose category or action isn't known never matches.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct SnoticeFilter {
    /// Only on this network (by name, case-insensitive). Empty: everywhere.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub network: String,
    /// A [`Category`] name. Empty or "any": every category.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// A regular expression (case-insensitive) matched against the text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub regex: String,
    /// "hide", "buffer", "highlight" or "status".
    pub action: String,
    /// For "buffer": the buffer's name ("*kills*"; stars are added).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
}

impl SnoticeFilter {
    /// The category this rule is limited to: `Some(None)` = any,
    /// `None` = a name that isn't a category.
    pub fn category(&self) -> Option<Option<Category>> {
        let c = self.category.trim();
        if c.is_empty() || c.eq_ignore_ascii_case("any") || c == "*" {
            Some(None)
        } else {
            Category::parse(c).map(Some)
        }
    }

    /// Whether this rule matches. `regex(pattern, text)` matches a
    /// pattern (the caller compiles and caches them; an invalid pattern
    /// should not match).
    pub fn matches(
        &self,
        network: &str,
        cat: Category,
        text: &str,
        regex: &mut impl FnMut(&str, &str) -> bool,
    ) -> bool {
        let net = self.network.trim();
        if !net.is_empty() && !net.eq_ignore_ascii_case(network) {
            return false;
        }
        match self.category() {
            None => return false,
            Some(Some(c)) if c != cat => return false,
            _ => {}
        }
        let re = self.regex.trim();
        re.is_empty() || regex(re, text)
    }

    /// One line describing the rule (for `/snfilter list`).
    pub fn describe(&self) -> String {
        let mut s = self.action.trim().to_string();
        if Action::parse(&self.action) == Some(Action::Buffer) {
            s.push_str(&format!(" → {}", buffer_name(&self.target)));
        }
        if !self.network.trim().is_empty() {
            s.push_str(&format!(" network={}", self.network.trim()));
        }
        if !self.category.trim().is_empty() {
            s.push_str(&format!(" category={}", self.category.trim()));
        }
        if !self.regex.trim().is_empty() {
            s.push_str(&format!(" regex={}", self.regex.trim()));
        }
        if self.category.trim().is_empty() && self.regex.trim().is_empty() {
            s.push_str(" (every notice)");
        }
        s
    }
}

/// The first rule that matches, with its action. Rules with an unknown
/// action are skipped.
pub fn first_match<'a>(
    rules: &'a [SnoticeFilter],
    network: &str,
    cat: Category,
    text: &str,
    mut regex: impl FnMut(&str, &str) -> bool,
) -> Option<(usize, &'a SnoticeFilter, Action)> {
    rules.iter().enumerate().find_map(|(i, r)| {
        let action = Action::parse(&r.action)?;
        r.matches(network, cat, text, &mut regex)
            .then_some((i, r, action))
    })
}

/// The buffer a "buffer" rule's target names: always `*name*`, so it can't
/// be taken for a nick (and messaged). Empty: the server-notices buffer.
pub fn buffer_name(target: &str) -> String {
    let t = target.trim().trim_matches('*');
    if t.is_empty() {
        SNOTICE_BUFFER.to_string()
    } else {
        format!("*{t}*")
    }
}

/// A buffer server notices are shown in (`*name*`): not something that
/// can be messaged.
pub fn is_notice_buffer(name: &str) -> bool {
    name.len() >= 3 && name.starts_with('*') && name.ends_with('*')
}

/// `/snfilter add <action> [category=X] [regex=…] [target=…] [network=…]`:
/// the arguments after "add". A value runs up to the next `key=`, so a
/// regex may contain spaces; surrounding quotes are dropped.
pub fn parse_rule(args: &str) -> Result<SnoticeFilter, String> {
    const KEYS: &[&str] = &["category", "regex", "target", "network"];
    let mut words = args.split_whitespace();
    let action = words.next().unwrap_or("");
    if Action::parse(action).is_none() {
        return Err(format!(
            "unknown action {action:?} (hide, buffer, highlight or status)"
        ));
    }
    let mut rule = SnoticeFilter {
        action: action.to_ascii_lowercase(),
        ..Default::default()
    };
    let mut fields: Vec<(&str, String)> = Vec::new();
    for w in words {
        let key = w
            .split_once('=')
            .map(|(k, _)| k)
            .filter(|k| KEYS.contains(&k.to_ascii_lowercase().as_str()));
        match (key, fields.last_mut()) {
            (Some(k), _) => fields.push((
                KEYS.iter()
                    .copied()
                    .find(|x| x.eq_ignore_ascii_case(k))
                    .unwrap_or(""),
                w[k.len() + 1..].to_string(),
            )),
            (None, Some((_, v))) => {
                v.push(' ');
                v.push_str(w);
            }
            (None, None) => return Err(format!("expected key=value, got {w:?}")),
        }
    }
    for (k, v) in fields {
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(v)
            .to_string();
        match k {
            "category" => rule.category = v,
            "regex" => rule.regex = v,
            "target" => rule.target = v,
            _ => rule.network = v,
        }
    }
    if rule.category().is_none() {
        let all: Vec<&str> = Category::ALL.iter().map(|c| c.name()).collect();
        return Err(format!(
            "unknown category {:?} (one of: {})",
            rule.category,
            all.join(", ")
        ));
    }
    if Action::parse(&rule.action) == Some(Action::Buffer) && rule.target.trim().is_empty() {
        return Err("a buffer rule needs target=<buffer>".into());
    }
    Ok(rule)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Category::*;

    fn check(samples: &[(&str, Category)]) {
        for (text, want) in samples {
            assert_eq!(classify(text), *want, "{text}");
        }
    }

    #[test]
    fn solanum_charybdis() {
        check(&[
            ("*** Notice -- Client connecting: alice (~a@host.example) [192.0.2.1] {users} <*> [Alice]", Connect),
            ("*** Notice -- Client exiting: alice (~a@host.example) [Quit: bye] [192.0.2.1]", Exit),
            ("*** Notice -- Nick change: From alice to alice_ [~a@host.example]", Nick),
            ("*** Notice -- Received KILL message for bob!~b@h.example. From oper Path: staff.example!oper (spam)", Kill),
            ("*** Notice -- oper{irc.example} added temporary 1440 min. K-Line for [*@bad.example] [spam]", Xline),
            ("*** Notice -- oper has removed the temporary K-Line for: [*@bad.example]", Xline),
            ("*** Notice -- Temporary K-line for [*@bad.example] expired", Xline),
            ("*** Notice -- Rejecting K-Lined user bob[~b@bad.example] [192.0.2.9]", Xline),
            ("*** Notice -- oper{irc.example} added temporary 60 min. D-Line for [192.0.2.0/24] [scan]", Xline),
            ("*** Notice -- oper (~o@staff.example) is now an operator", Oper),
            ("*** Notice -- Failed OPER attempt - host mismatch by bob (~b@h)", Oper),
            ("*** Notice -- Netsplit hub.example <-> leaf.example (1S 120C) (Remote host closed the connection)", Link),
            ("*** Notice -- Server leaf.example being introduced by hub.example", Link),
            ("*** Notice -- Link with leaf.example[@255.255.255.255] established: (TS) link", Link),
            ("*** Notice -- oper is rehashing server config file", Rehash),
            ("*** Notice -- Possible Flooder bob[~b@h] on irc.example target: #chan", Flood),
            ("*** Notice -- User bob (~b@h) trying to join #x is a possible spambot", Flood),
            ("*** Notice -- Excess flood from bob", Flood),
            ("*** Notice -- Bad user@host: bob@h", Other),
        ]);
    }

    #[test]
    fn hybrid_ratbox() {
        check(&[
            ("*** Notice -- Client connecting: bob (b@h.example) [192.0.2.3] {opers} [Bob]", Connect),
            ("*** Notice -- Client exiting: bob (b@h.example) [Ping timeout: 240 seconds] [192.0.2.3]", Exit),
            ("*** Notice -- oper!o@h{oper} added G-Line for [*@bad.example] [spam]", Xline),
            ("*** Notice -- Server leaf.example split from hub.example", Link),
            ("*** Notice -- End of burst from leaf.example (0 seconds)", Link),
        ]);
    }

    #[test]
    fn inspircd() {
        check(&[
            ("*** CONNECT: Client connecting on port 6697 (class main): alice!a@h.example (192.0.2.1) [Alice]", Connect),
            ("*** REMOTECONNECT: Client connecting at leaf.example: bob!b@h (192.0.2.2) [Bob]", Connect),
            ("*** QUIT: Client exiting: alice!a@h.example (192.0.2.1) [Quit: bye]", Exit),
            ("*** NICK: User alice changed their nickname to alice_", Nick),
            ("*** KILL: Local kill by oper: bob!b@h (spam)", Kill),
            ("*** XLINE: oper added timed K-line for *@bad.example, expires in 1d (on Sun Dec 27 2026): spam", Xline),
            ("*** XLINE: Removing expired G-line *@bad.example (set by oper 1 day ago): spam", Xline),
            ("*** OPER: oper (o@h) is now a server operator of type NetAdmin (using oper 'oper')", Oper),
            ("*** LINK: Server leaf.example split: Ping timeout", Link),
            ("*** ANNOUNCEMENT: oper is rehashing config file inspircd.conf", Rehash),
            ("*** GLOBOPS: From oper: maintenance at 10", Wallops),
        ]);
    }

    #[test]
    fn unrealircd() {
        check(&[
            ("*** Client connecting: alice (a@h.example) [192.0.2.1] {clients} [secure TLS_AES_256_GCM_SHA384]", Connect),
            ("*** Client exiting: alice (a@h.example) [192.0.2.1] (Quit: bye)", Exit),
            ("*** alice (a@h.example) has changed their nickname to alice_", Nick),
            ("*** Received KILL message for bob (b@h) from oper: spam", Kill),
            ("*** G-Line added: '*@bad.example' on Sat Dec 26 2026 by oper (expires at Sun Dec 27 2026): spam", Xline),
            ("*** Expiring Global Z:Line (*@192.0.2.9) made by oper (Reason: scan) set 3600 seconds ago", Xline),
            ("*** Shun added: '*@bad.example' by oper: be quiet", Xline),
            ("*** oper (o@h) [netadmin] is now an operator", Oper),
            ("*** (link) Link irc1.example -> irc2.example is now synced", Link),
            ("*** Global -- from oper: hi all", Wallops),
            ("*** [connect.LOCAL_CLIENT_CONNECT] Client connecting: alice (a@h) [192.0.2.1]", Connect),
            ("*** [connect.LOCAL_CLIENT_DISCONNECT] Client exiting: alice (a@h)", Exit),
            ("*** [tkl.TKL_ADD] G-Line added: '*@x' by oper", Xline),
            ("*** Flood blocked (c) on #chan by bob", Flood),
        ]);
    }

    #[test]
    fn bahamut_dalnet() {
        check(&[
            (
                "*** Notice -- Client connecting: alice (a@h.example) [192.0.2.1] {clients}",
                Connect,
            ),
            (
                "*** Notice -- Client exiting: alice (a@h.example) [Read error]",
                Exit,
            ),
            ("*** Notice -- alice (a@h) is now operator (O)", Oper),
            (
                "*** Global -- from services.dal.net: akill for *@bad.example added",
                Wallops,
            ),
            (
                "*** Routing -- from hub.dal.net: Server leaf.dal.net split from hub.dal.net",
                Link,
            ),
            (
                "*** Notice -- Possible flooder alice [a@h] on leaf.dal.net targeting #chan",
                Flood,
            ),
            (
                "*** Notice -- akill for *@bad.example added by services",
                Xline,
            ),
        ]);
    }

    #[test]
    fn words_glued_to_letters_are_not_lines() {
        // "deadline" has "dline", "timeline" "eline": not X-lines.
        assert_eq!(classify("*** Notice -- the deadline is near"), Other);
        assert_eq!(classify("*** Notice -- check the timeline"), Other);
        // mIRC colors don't get in the way.
        assert_eq!(
            classify("\x0304*** Notice -- Client connecting: x\x03"),
            Connect
        );
    }

    fn rule(action: &str, category: &str, regex: &str) -> SnoticeFilter {
        SnoticeFilter {
            action: action.into(),
            category: category.into(),
            regex: regex.into(),
            ..Default::default()
        }
    }

    #[test]
    fn first_match_wins() {
        // A stand-in for the regex engine: substring match.
        let re = |p: &str, t: &str| t.to_lowercase().contains(&p.to_lowercase());
        let rules = vec![
            rule("highlight", "connect", "evil"),
            rule("hide", "connect", ""),
            rule("bogus", "", ""),
            rule("buffer", "kill", ""),
            rule("status", "", "rehash"),
        ];
        let m = |cat, text| first_match(&rules, "dalnet", cat, text, re).map(|(i, _, a)| (i, a));
        assert_eq!(
            m(Connect, "Client connecting: evil"),
            Some((0, Action::Highlight))
        );
        assert_eq!(
            m(Connect, "Client connecting: nice"),
            Some((1, Action::Hide))
        );
        // The rule with an unknown action is skipped.
        assert_eq!(m(Kill, "KILL message"), Some((3, Action::Buffer)));
        assert_eq!(m(Rehash, "oper is rehashing"), Some((4, Action::Status)));
        assert_eq!(m(Exit, "Client exiting"), None);
    }

    #[test]
    fn network_and_category_limits() {
        let re = |_: &str, _: &str| true;
        let mut r = rule("hide", "", "");
        r.network = "DALnet".into();
        assert!(r.matches("dalnet", Other, "x", &mut { re }));
        assert!(!r.matches("libera", Other, "x", &mut { re }));
        let r = rule("hide", "nonsense", "");
        assert!(!r.matches("dalnet", Other, "x", &mut { re }));
        let r = rule("hide", "any", "");
        assert!(r.matches("dalnet", Kill, "x", &mut { re }));
        // An invalid regex (the matcher says no) never matches.
        let r = rule("hide", "", "([");
        assert!(!r.matches("dalnet", Kill, "x", &mut |_: &str, _: &str| false));
    }

    #[test]
    fn parse_rules() {
        let r = parse_rule("hide category=connect").unwrap();
        assert_eq!(
            (r.action.as_str(), r.category.as_str()),
            ("hide", "connect")
        );
        let r = parse_rule("buffer category=kill target=kills").unwrap();
        assert_eq!(buffer_name(&r.target), "*kills*");
        let r = parse_rule("highlight regex=spam bot from .* network=DALnet").unwrap();
        assert_eq!(r.regex, "spam bot from .*");
        assert_eq!(r.network, "DALnet");
        let r = parse_rule("status regex=\"a b\"").unwrap();
        assert_eq!(r.regex, "a b");
        assert!(parse_rule("frob").is_err());
        assert!(parse_rule("hide category=nope").is_err());
        assert!(parse_rule("buffer category=kill").is_err());
        assert!(parse_rule("hide junk").is_err());
        assert_eq!(
            parse_rule("buffer category=kill target=*k*")
                .unwrap()
                .describe(),
            "buffer → *k* category=kill"
        );
    }

    #[test]
    fn buffer_names() {
        assert_eq!(buffer_name(""), SNOTICE_BUFFER);
        assert_eq!(buffer_name("*kills*"), "*kills*");
        assert_eq!(buffer_name("kills"), "*kills*");
        assert!(is_notice_buffer("*kills*"));
        assert!(!is_notice_buffer("alice"));
        assert!(!is_notice_buffer("*"));
    }

    #[test]
    fn config_round_trip() {
        let text = r#"
[[snotice_filters]]
category = "connect"
action = "hide"

[[snotice_filters]]
network = "dalnet"
regex = "spam"
action = "buffer"
target = "*spam*"
"#;
        let c: crate::config::Config = toml::from_str(text).unwrap();
        assert_eq!(c.snotice_filters.len(), 2);
        assert_eq!(c.snotice_filters[1].target, "*spam*");
        let back: crate::config::Config =
            toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(back.snotice_filters, c.snotice_filters);
        // Old configs have none; per-network override of the buffer toggle.
        let c: crate::config::Config =
            toml::from_str("[behavior]\nserver_notices_buffer = true\n").unwrap();
        assert!(c.snotice_filters.is_empty());
        assert!(c.behavior.server_notices_buffer);
    }
}
