//! `RPL_ISUPPORT` (005) — what the server supports — plus the mode parsing
//! that depends on it (`PREFIX`, `CHANMODES`).

use serde::{Deserialize, Serialize};

/// The subset of ISUPPORT tokens zchat uses, with RFC defaults for servers
/// that don't send them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Isupport {
    /// Network name (`NETWORK=`), empty if not announced.
    pub network: String,
    /// Membership modes and their prefix symbols, highest first:
    /// `PREFIX=(qaohv)~&@%+` → `[('q','~'), …]`.
    pub prefix: Vec<(char, char)>,
    /// `CHANMODES=A,B,C,D`: A = list modes (always a param), B = always a
    /// param, C = param only when set, D = never a param.
    pub chanmodes: [String; 4],
    /// Channel name prefixes (`CHANTYPES=`).
    pub chantypes: String,
    /// `CASEMAPPING=` (`rfc1459`, `ascii`, `rfc1459-strict`, …).
    pub casemapping: String,
    /// `MONITOR=` limit: `None` = not supported, `Some(0)` = unlimited.
    pub monitor: Option<usize>,
    /// `WHOX` is supported (`WHO <mask> %fields`).
    pub whox: bool,
    /// `CHATHISTORY=` limit: `None` = not supported, `Some(0)` = unlimited.
    pub chathistory: Option<usize>,
    /// Max nick length (`NICKLEN=`), 0 = unknown.
    pub nicklen: usize,
    /// Max targets per JOIN / MONITOR … (`TARGMAX=JOIN:…`), 0 = unknown/unlimited.
    pub max_join_targets: usize,
    /// `STATUSMSG=`: prefix symbols that may precede a channel in a message
    /// target (`PRIVMSG @#chan` reaches the channel's ops only).
    pub statusmsg: String,
    /// `MODES=`: mode changes with a parameter per MODE line (default 3;
    /// 0 = unlimited).
    pub modes: usize,
    /// `MAXLIST=beI:100,q:50`: list modes and their shared limit.
    pub maxlist: Vec<(String, usize)>,
    /// `ELIST=`: LIST search extensions (`CMNTU`).
    pub elist: String,
    /// `EXCEPTS[=e]`: the ban exception list mode, if supported.
    pub excepts: Option<char>,
    /// `INVEX[=I]`: the invite exception list mode, if supported.
    pub invex: Option<char>,
    /// `EXTBAN=[prefix],types`: the extban prefix (None = names like
    /// `m:mask` without one) and the supported types; None = no extbans.
    pub extban: Option<(Option<char>, String)>,
    /// Max lengths (`TOPICLEN=`, `KICKLEN=`, `AWAYLEN=`), 0 = unknown.
    pub topiclen: usize,
    pub kicklen: usize,
    pub awaylen: usize,
    /// `UTF8ONLY`: the server only accepts UTF-8.
    pub utf8only: bool,
    /// `BOT=B`: the user mode marking bots.
    pub bot: Option<char>,
    /// `TARGMAX=`: max targets per command (upper case), 0 = unlimited.
    /// Commands not listed have no announced limit.
    pub targmax: std::collections::BTreeMap<String, usize>,
}

impl Default for Isupport {
    fn default() -> Self {
        Isupport {
            network: String::new(),
            prefix: vec![('o', '@'), ('v', '+')],
            chanmodes: ["beI".into(), "k".into(), "l".into(), "imnpst".into()],
            chantypes: "#&".into(),
            casemapping: "rfc1459".into(),
            monitor: None,
            whox: false,
            chathistory: None,
            nicklen: 0,
            max_join_targets: 0,
            statusmsg: String::new(),
            modes: 3,
            maxlist: Vec::new(),
            elist: String::new(),
            excepts: None,
            invex: None,
            extban: None,
            topiclen: 0,
            kicklen: 0,
            awaylen: 0,
            utf8only: false,
            bot: None,
            targmax: Default::default(),
        }
    }
}

/// One mode letter of a MODE change, with its parameter if it takes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeChange {
    pub adding: bool,
    pub mode: char,
    pub arg: Option<String>,
}

impl Isupport {
    /// Apply the tokens of one 005 line (`params` without our nick and the
    /// trailing "are supported by this server").
    pub fn apply<'a>(&mut self, tokens: impl IntoIterator<Item = &'a str>) {
        for tok in tokens {
            let (neg, tok) = match tok.strip_prefix('-') {
                Some(t) => (true, t),
                None => (false, tok),
            };
            let (key, val) = tok.split_once('=').unwrap_or((tok, ""));
            let def = Isupport::default();
            match key.to_ascii_uppercase().as_str() {
                "NETWORK" => self.network = if neg { String::new() } else { val.into() },
                "PREFIX" => {
                    self.prefix = if neg {
                        def.prefix
                    } else {
                        parse_prefix(val).unwrap_or_default()
                    }
                }
                "CHANMODES" => {
                    self.chanmodes = if neg {
                        def.chanmodes
                    } else {
                        parse_chanmodes(val)
                    }
                }
                "CHANTYPES" => self.chantypes = if neg { def.chantypes } else { val.into() },
                "CASEMAPPING" => {
                    self.casemapping = if neg || val.is_empty() {
                        def.casemapping
                    } else {
                        val.to_ascii_lowercase()
                    }
                }
                "MONITOR" => self.monitor = (!neg).then(|| val.parse().unwrap_or(0)),
                "WHOX" => self.whox = !neg,
                "CHATHISTORY" | "DRAFT/CHATHISTORY" => {
                    self.chathistory = (!neg).then(|| val.parse().unwrap_or(0))
                }
                "NICKLEN" | "MAXNICKLEN" => {
                    self.nicklen = if neg { 0 } else { val.parse().unwrap_or(0) }
                }
                "TARGMAX" | "MAXTARGETS" if neg => {
                    self.targmax.clear();
                    self.max_join_targets = 0;
                }
                "TARGMAX" => {
                    self.targmax.clear();
                    for kv in val.split(',') {
                        let Some((cmd, n)) = kv.split_once(':') else {
                            continue;
                        };
                        let n = n.parse().unwrap_or(0);
                        let cmd = cmd.to_ascii_uppercase();
                        if cmd == "JOIN" {
                            self.max_join_targets = n;
                        }
                        self.targmax.insert(cmd, n);
                    }
                }
                // Old servers: one limit for PRIVMSG/NOTICE.
                "MAXTARGETS" => {
                    let n = val.parse().unwrap_or(0);
                    for cmd in ["PRIVMSG", "NOTICE"] {
                        self.targmax.entry(cmd.into()).or_insert(n);
                    }
                }
                "STATUSMSG" => self.statusmsg = if neg { String::new() } else { val.into() },
                "MODES" => {
                    self.modes = if neg {
                        def.modes
                    } else if val.is_empty() {
                        0
                    } else {
                        val.parse().unwrap_or(def.modes)
                    }
                }
                "MAXLIST" => {
                    self.maxlist = if neg {
                        Vec::new()
                    } else {
                        val.split(',')
                            .filter_map(|kv| kv.split_once(':'))
                            .filter_map(|(m, n)| Some((m.to_string(), n.parse().ok()?)))
                            .collect()
                    }
                }
                "ELIST" => {
                    self.elist = if neg {
                        String::new()
                    } else {
                        val.to_ascii_uppercase()
                    }
                }
                "EXCEPTS" => self.excepts = (!neg).then(|| val.chars().next().unwrap_or('e')),
                "INVEX" => self.invex = (!neg).then(|| val.chars().next().unwrap_or('I')),
                "EXTBAN" => {
                    self.extban = if neg {
                        None
                    } else {
                        let (p, types) = val.split_once(',').unwrap_or(("", val));
                        Some((p.chars().next(), types.to_string()))
                    }
                }
                "TOPICLEN" => self.topiclen = if neg { 0 } else { val.parse().unwrap_or(0) },
                "KICKLEN" => self.kicklen = if neg { 0 } else { val.parse().unwrap_or(0) },
                "AWAYLEN" => self.awaylen = if neg { 0 } else { val.parse().unwrap_or(0) },
                "UTF8ONLY" => self.utf8only = !neg,
                "BOT" => self.bot = if neg { None } else { val.chars().next() },
                _ => {}
            }
        }
    }

    /// Is `target` a channel per `CHANTYPES`?
    pub fn is_channel(&self, target: &str) -> bool {
        let types = if self.chantypes.is_empty() {
            "#&"
        } else {
            &self.chantypes
        };
        target.chars().next().is_some_and(|c| types.contains(c))
    }

    /// Split a message target into its STATUSMSG symbols and the channel:
    /// `"@#chan"` → `("@", "#chan")`; anything else → `("", target)`.
    pub fn split_statusmsg<'a>(&self, target: &'a str) -> (&'a str, &'a str) {
        if self.statusmsg.is_empty() {
            return ("", target);
        }
        let n = target
            .char_indices()
            .find(|(_, c)| !self.statusmsg.contains(*c))
            .map_or(target.len(), |(i, _)| i);
        let (syms, rest) = target.split_at(n);
        if n > 0 && self.is_channel(rest) {
            (syms, rest)
        } else {
            ("", target)
        }
    }

    /// The channel a message target is for (`#chan`, `@#chan` → `#chan`),
    /// None for a private message.
    pub fn target_channel<'a>(&self, target: &'a str) -> Option<&'a str> {
        let (_, chan) = self.split_statusmsg(target);
        self.is_channel(chan).then_some(chan)
    }

    /// Mode changes with a parameter allowed per MODE line.
    pub fn modes_per_line(&self) -> usize {
        match self.modes {
            0 => 12,
            n => n.min(12),
        }
    }

    /// Max targets per `cmd` (`PRIVMSG`, `KICK` …): None = no limit known.
    pub fn max_targets(&self, cmd: &str) -> Option<usize> {
        self.targmax
            .get(&cmd.to_ascii_uppercase())
            .copied()
            .filter(|n| *n > 0)
    }

    /// Is `mode` a list mode (CHANMODES type A) that isn't a membership mode?
    pub fn is_list_mode(&self, mode: char) -> bool {
        self.chanmodes[0].contains(mode) && self.prefix_symbol(mode).is_none()
    }

    /// The MODE letter and mask that quiet `mask`: `+q mask` where `q` is a
    /// list mode (charybdis/solanum), else an extban (`+b m:mask`, `~q:`
    /// on UnrealIRCd). None if the server has no way to quiet someone.
    pub fn quiet(&self, mask: &str) -> Option<(char, String)> {
        if self.is_list_mode('q') {
            return Some(('q', mask.to_string()));
        }
        let (prefix, types) = self.extban.as_ref()?;
        let p = prefix.map(String::from).unwrap_or_default();
        if *prefix == Some('~') && types.contains('q') {
            return Some(('b', format!("~q:{mask}")));
        }
        types.contains('m').then(|| ('b', format!("{p}m:{mask}")))
    }

    /// The prefix symbol for a membership mode (`o` → `@`).
    pub fn prefix_symbol(&self, mode: char) -> Option<char> {
        self.prefix.iter().find(|(m, _)| *m == mode).map(|p| p.1)
    }

    /// All prefix symbols, highest first (`"~&@%+"`).
    pub fn prefix_symbols(&self) -> String {
        self.prefix.iter().map(|p| p.1).collect()
    }

    /// Rank of a prefix symbol: 0 = highest; `prefix.len()` = none/unknown.
    pub fn rank(&self, symbol: Option<char>) -> usize {
        symbol
            .and_then(|s| self.prefix.iter().position(|p| p.1 == s))
            .unwrap_or(self.prefix.len())
    }

    /// Split a name from NAMES into its prefix symbols and the bare nick.
    pub fn split_prefixes<'a>(&self, name: &'a str) -> (&'a str, &'a str) {
        let syms = self.prefix_symbols();
        let n = name
            .char_indices()
            .find(|(_, c)| !syms.contains(*c))
            .map_or(name.len(), |(i, _)| i);
        name.split_at(n)
    }

    /// Does channel mode `mode` take a parameter when set (`adding`) / unset?
    fn takes_param(&self, mode: char, adding: bool) -> bool {
        if self.prefix_symbol(mode).is_some() {
            return true;
        }
        let [a, b, c, _] = &self.chanmodes;
        a.contains(mode) || b.contains(mode) || (adding && c.contains(mode))
    }

    /// Is `mode` a list mode (ban/except/invex…) or membership mode, i.e. not
    /// a plain channel setting worth showing in "+ntk"?
    #[cfg(feature = "gui")]
    fn is_setting(&self, mode: char) -> bool {
        self.prefix_symbol(mode).is_none() && !self.chanmodes[0].contains(mode)
    }

    /// Parse a channel MODE change ("+ov-k alice bob key") into letters with
    /// their parameters, per `PREFIX`/`CHANMODES`.
    pub fn parse_modes(&self, modes: &str) -> Vec<ModeChange> {
        let mut words = modes.split_whitespace();
        let Some(flags) = words.next() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut adding = true;
        for c in flags.chars() {
            match c {
                '+' => adding = true,
                '-' => adding = false,
                c => {
                    let arg = if self.takes_param(c, adding) {
                        words.next().map(String::from)
                    } else {
                        None
                    };
                    out.push(ModeChange {
                        adding,
                        mode: c,
                        arg,
                    });
                }
            }
        }
        out
    }

    /// Apply a mode change to a channel's settings string ("+nt" → "+knt"),
    /// ignoring list and membership modes. Parameters are dropped.
    #[cfg(feature = "gui")]
    pub fn merge_modes(&self, cur: &str, change: &str) -> String {
        let mut set: Vec<char> = cur.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        for m in self.parse_modes(change) {
            if !self.is_setting(m.mode) || !m.mode.is_ascii_alphabetic() {
                continue;
            }
            set.retain(|x| *x != m.mode);
            if m.adding {
                set.push(m.mode);
            }
        }
        set.sort_unstable();
        if set.is_empty() {
            String::new()
        } else {
            format!("+{}", set.into_iter().collect::<String>())
        }
    }

    /// Fold a nick or channel name for case-insensitive comparison per
    /// `CASEMAPPING`.
    pub fn casefold(&self, s: &str) -> String {
        let rfc = self.casemapping.starts_with("rfc1459");
        let strict = self.casemapping == "rfc1459-strict";
        s.chars()
            .map(|c| match c {
                '[' if rfc => '{',
                ']' if rfc => '}',
                '\\' if rfc => '|',
                '~' if rfc && !strict => '^',
                c if self.casemapping == "ascii" || rfc => c.to_ascii_lowercase(),
                c => c.to_lowercase().next().unwrap_or(c),
            })
            .collect()
    }
}

fn parse_prefix(v: &str) -> Option<Vec<(char, char)>> {
    if v.is_empty() {
        return Some(Vec::new());
    }
    let (modes, syms) = v.strip_prefix('(')?.split_once(')')?;
    if modes.chars().count() != syms.chars().count() {
        return None;
    }
    Some(modes.chars().zip(syms.chars()).collect())
}

fn parse_chanmodes(v: &str) -> [String; 4] {
    let mut out: [String; 4] = Default::default();
    for (slot, part) in out.iter_mut().zip(v.split(',')) {
        *slot = part.to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn libera() -> Isupport {
        let mut i = Isupport::default();
        i.apply(
            "CHANTYPES=# EXCEPTS INVEX CHANMODES=eIbq,k,flj,CFLMPQRSTcgimnprstuz CHANLIMIT=#:250 \
             PREFIX=(ov)@+ MAXLIST=bqeI:100 MODES=4 NETWORK=Libera.Chat STATUSMSG=@+ \
             CASEMAPPING=rfc1459 NICKLEN=16 MONITOR=100 WHOX TARGMAX=NAMES:1,LIST:1,KICK:1,WHOIS:1,PRIVMSG:4,NOTICE:4,ACCEPT:,MONITOR:,JOIN:"
                .split(' '),
        );
        i
    }

    #[test]
    fn parses_tokens() {
        let i = libera();
        assert_eq!(i.network, "Libera.Chat");
        assert_eq!(i.prefix, vec![('o', '@'), ('v', '+')]);
        assert_eq!(i.chanmodes[0], "eIbq");
        assert_eq!(i.monitor, Some(100));
        assert!(i.whox);
        assert_eq!(i.nicklen, 16);
        assert!(i.is_channel("#a") && !i.is_channel("&a"));
        let mut j = i.clone();
        j.apply([
            "-MONITOR",
            "-NETWORK",
            "PREFIX=(qaohv)~&@%+",
            "CHATHISTORY=1000",
        ]);
        assert_eq!(j.monitor, None);
        assert_eq!(j.network, "");
        assert_eq!(j.prefix_symbols(), "~&@%+");
        assert_eq!(j.chathistory, Some(1000));
        // Garbage doesn't panic.
        j.apply([
            "PREFIX=(ov",
            "PREFIX=(o)@+",
            "CHANMODES=",
            "=",
            "",
            "MONITOR=x",
        ]);
        assert_eq!(j.monitor, Some(0));
    }

    #[cfg(feature = "gui")]
    #[test]
    fn mode_params_follow_chanmodes() {
        let i = libera();
        // 'q' is a list mode (quiet) on Libera, 'f'/'j' take params only when set.
        let m = i.parse_modes("+qo-l+fk *!*@spam alice #overflow secret");
        let got: Vec<(bool, char, Option<&str>)> = m
            .iter()
            .map(|c| (c.adding, c.mode, c.arg.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                (true, 'q', Some("*!*@spam")),
                (true, 'o', Some("alice")),
                (false, 'l', None),
                (true, 'f', Some("#overflow")),
                (true, 'k', Some("secret")),
            ]
        );
        assert_eq!(i.merge_modes("+nt", "+qkl-t x key 5"), "+kln");
        assert_eq!(i.merge_modes("+knt", "-k *"), "+nt");
    }

    #[test]
    fn member_prefixes() {
        let mut i = Isupport::default();
        i.apply(["PREFIX=(qaohv)~&@%+"]);
        assert_eq!(i.split_prefixes("@+bob"), ("@+", "bob"));
        assert_eq!(i.split_prefixes("bob"), ("", "bob"));
        assert_eq!(i.rank(Some('@')), 2);
        assert_eq!(i.rank(None), 5);
    }

    #[test]
    fn more_tokens() {
        let i = libera();
        assert_eq!(i.statusmsg, "@+");
        assert_eq!(i.modes, 4);
        assert_eq!(i.maxlist, vec![("bqeI".to_string(), 100)]);
        assert_eq!(i.excepts, Some('e'));
        assert_eq!(i.invex, Some('I'));
        assert_eq!(i.max_targets("privmsg"), Some(4));
        assert_eq!(i.max_targets("KICK"), Some(1));
        assert_eq!(i.max_targets("ACCEPT"), None);
        assert_eq!(i.max_targets("WHO"), None);
        assert_eq!(i.max_join_targets, 0);
        let mut j = Isupport::default();
        assert_eq!(j.modes_per_line(), 3);
        j.apply(
            "EXTBAN=~,qmj TOPICLEN=390 KICKLEN=255 AWAYLEN=200 UTF8ONLY BOT=B MODES              ELIST=cmntu EXCEPTS=x INVEX MAXTARGETS=3"
                .split(' '),
        );
        assert_eq!(j.extban, Some((Some('~'), "qmj".to_string())));
        assert_eq!((j.topiclen, j.kicklen, j.awaylen), (390, 255, 200));
        assert!(j.utf8only);
        assert_eq!(j.bot, Some('B'));
        assert_eq!(j.modes_per_line(), 12);
        assert_eq!(j.elist, "CMNTU");
        assert_eq!((j.excepts, j.invex), (Some('x'), Some('I')));
        assert_eq!(j.max_targets("NOTICE"), Some(3));
        j.apply(["-UTF8ONLY", "-BOT", "-EXTBAN", "-MODES", "-EXCEPTS"]);
        assert!(!j.utf8only && j.bot.is_none() && j.extban.is_none());
        assert_eq!((j.modes, j.excepts), (3, None));
        // Old snapshots without the new fields still load.
        let old: Isupport = serde_json::from_str(r#"{"network":"x","nicklen":9}"#).unwrap();
        assert_eq!(old.modes, 3);
        assert_eq!(old.nicklen, 9);
    }

    #[test]
    fn statusmsg_targets() {
        let i = libera();
        assert_eq!(i.split_statusmsg("@#chan"), ("@", "#chan"));
        assert_eq!(i.split_statusmsg("@+#chan"), ("@+", "#chan"));
        assert_eq!(i.split_statusmsg("#chan"), ("", "#chan"));
        // Not a channel after the symbols: a (weird) nick, left alone.
        assert_eq!(i.split_statusmsg("+bob"), ("", "+bob"));
        assert_eq!(i.target_channel("+#chan"), Some("#chan"));
        assert_eq!(i.target_channel("bob"), None);
        // '+' is not a channel type on Libera.
        assert!(!i.is_channel("+chan"));
        // No STATUSMSG: nothing is stripped.
        let d = Isupport::default();
        assert_eq!(d.target_channel("@#chan"), None);
    }

    #[test]
    fn quiet_masks() {
        let i = libera();
        assert_eq!(i.quiet("*!*@h"), Some(('q', "*!*@h".into())));
        let mut insp = Isupport::default();
        insp.apply(["PREFIX=(qaohv)~&@%+", "EXTBAN=,ABCMNOQRSTUcjmprsz"]);
        // 'q' is the owner prefix here, so the mute extban is used.
        assert_eq!(insp.quiet("*!*@h"), Some(('b', "m:*!*@h".into())));
        let mut unreal = Isupport::default();
        unreal.apply(["EXTBAN=~,acfjmnpqrtCGOST"]);
        assert_eq!(unreal.quiet("n!*@*"), Some(('b', "~q:n!*@*".into())));
        let mut sol = Isupport::default();
        sol.apply(["EXTBAN=$,ajrxz"]);
        assert_eq!(sol.quiet("x"), None);
        assert_eq!(Isupport::default().quiet("x"), None);
    }

    #[test]
    fn casemapping() {
        let i = Isupport::default();
        assert_eq!(i.casefold("Nick[a]\\~"), "nick{a}|^");
        let mut a = Isupport::default();
        a.apply(["CASEMAPPING=ascii"]);
        assert_eq!(a.casefold("Nick[]"), "nick[]");
    }
}
