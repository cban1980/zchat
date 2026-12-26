//! Per-network facts derived from the event stream — server settings, lag,
//! who is away, who on the notify list is online. Shared by the desktop
//! client and the bouncer core (which sends it in its attach snapshot).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::isupport::Isupport;
use crate::event::AppEvent;

/// Away entries kept before the set is reset (bounds memory on huge networks).
const AWAY_CAP: usize = 20_000;
/// The same for what we know about users (accounts, realnames, bots).
const USERS_CAP: usize = 20_000;

/// What we learned about one user (beyond what the member list shows).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserFacts {
    /// Services account they're logged in to (extended-join, account-notify,
    /// account-tag, WHOX). Empty: not logged in, or unknown.
    pub account: String,
    /// Realname (extended-join, SETNAME).
    pub realname: String,
    /// Marked as a bot.
    pub bot: bool,
}

impl UserFacts {
    fn is_empty(&self) -> bool {
        *self == UserFacts::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetInfo {
    pub isupport: Isupport,
    /// Enabled IRCv3 capabilities.
    pub caps: Vec<String>,
    /// Last measured lag (None until the first PING reply).
    pub lag_ms: Option<u32>,
    /// Case-folded nicks known to be away (away-notify, WHO flags).
    pub away: HashSet<String>,
    /// Notify-list nicks that are online (as the server spells them).
    pub online: BTreeSet<String>,
    /// Accounts, realnames and bot flags by case-folded nick (revision 3).
    pub users: HashMap<String, UserFacts>,
}

impl NetInfo {
    pub fn is_away(&self, nick: &str) -> bool {
        !self.away.is_empty() && self.away.contains(&self.isupport.casefold(nick))
    }

    #[cfg(any(feature = "gui", test))]
    pub fn is_online(&self, nick: &str) -> bool {
        let k = self.isupport.casefold(nick);
        self.online.iter().any(|n| self.isupport.casefold(n) == k)
    }

    /// What we know about `nick`, if anything.
    pub fn user(&self, nick: &str) -> Option<&UserFacts> {
        if self.users.is_empty() {
            return None;
        }
        self.users.get(&self.isupport.casefold(nick))
    }

    /// The account `nick` is logged in to, if known.
    pub fn account(&self, nick: &str) -> Option<&str> {
        self.user(nick)
            .map(|u| u.account.as_str())
            .filter(|a| !a.is_empty())
    }

    /// Forget `nick` (they quit, or share no channel with us any more).
    pub fn forget_user(&mut self, nick: &str) {
        let k = self.isupport.casefold(nick);
        self.users.remove(&k);
    }

    /// Change what we know about `nick`; entries that end up empty are dropped.
    fn update_user(&mut self, nick: &str, f: impl FnOnce(&mut UserFacts)) {
        let k = self.isupport.casefold(nick);
        if self.users.len() >= USERS_CAP && !self.users.contains_key(&k) {
            self.users.clear();
        }
        let u = self.users.entry(k.clone()).or_default();
        f(u);
        if u.is_empty() {
            self.users.remove(&k);
        }
    }

    /// A short description for a member list tooltip: "logged in as X",
    /// "bot", the realname.
    pub fn describe(&self, nick: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(u) = self.user(nick) {
            if !u.account.is_empty() {
                out.push(format!("logged in as {}", u.account));
            }
            if u.bot {
                out.push("🤖 bot".into());
            }
            if !u.realname.is_empty() {
                out.push(crate::format::strip(&u.realname));
            }
        }
        out
    }

    fn set_away(&mut self, nick: &str, away: bool) {
        let k = self.isupport.casefold(nick);
        if away {
            if self.away.len() >= AWAY_CAP {
                self.away.clear();
            }
            self.away.insert(k);
        } else {
            self.away.remove(&k);
        }
    }

    fn set_online(&mut self, nick: &str, online: bool) {
        let k = self.isupport.casefold(nick);
        let folded = |n: &String| self.isupport.casefold(n) == k;
        let existing = self.online.iter().find(|n| folded(n)).cloned();
        if let Some(e) = existing {
            self.online.remove(&e);
        }
        if online {
            self.online.insert(nick.to_string());
        }
    }

    /// Update from an event of this network. Returns true if something a
    /// member list shows (away state) changed.
    pub fn apply(&mut self, ev: &AppEvent) -> bool {
        match ev {
            AppEvent::Isupport(i) => self.isupport = (**i).clone(),
            AppEvent::Caps(c) => self.caps = c.clone(),
            AppEvent::Lag { ms } => self.lag_ms = Some(*ms),
            AppEvent::Away { who, message } => {
                let before = self.is_away(who);
                self.set_away(who, message.as_deref().is_some_and(|m| !m.is_empty()));
                return before != self.is_away(who);
            }
            AppEvent::UserState {
                nick,
                away,
                account,
                bot,
                ..
            } => {
                let mut changed = false;
                if account.is_some() || bot.is_some() {
                    let before = self.user(nick).cloned();
                    self.update_user(nick, |u| {
                        if let Some(a) = account {
                            u.account = a.clone();
                        }
                        if let Some(b) = bot {
                            u.bot = *b;
                        }
                    });
                    changed |= before.as_ref() != self.user(nick);
                }
                if let Some(a) = away {
                    let before = self.is_away(nick);
                    self.set_away(nick, *a);
                    changed |= before != *a;
                }
                return changed;
            }
            AppEvent::Realname { nick, realname } => {
                self.update_user(nick, |u| u.realname = realname.clone());
            }
            AppEvent::Monitor { nick, online } => self.set_online(nick, *online),
            // A WHO reply the user asked for (zchat's own come as UserState):
            // "<chan> <user> <host> <server> <nick> <flags> :<hops> <real>".
            AppEvent::Numeric { code: 352, text } => {
                let f: Vec<&str> = text.split_whitespace().collect();
                if let (Some(nick), Some(flags)) = (f.get(4), f.get(5)) {
                    let before = self.is_away(nick);
                    self.set_away(nick, flags.starts_with('G'));
                    return before != self.is_away(nick);
                }
            }
            AppEvent::NickChange { old, new } => {
                if self.is_away(old) {
                    self.set_away(old, false);
                    self.set_away(new, true);
                }
                let (ko, kn) = (self.isupport.casefold(old), self.isupport.casefold(new));
                if ko != kn {
                    match self.users.remove(&ko) {
                        Some(u) => {
                            self.users.insert(kn, u);
                        }
                        None => {
                            self.users.remove(&kn);
                        }
                    }
                }
            }
            AppEvent::Quit { who, .. } => {
                self.forget_user(who);
                return self.away.remove(&self.isupport.casefold(who));
            }
            AppEvent::Netsplit { nicks, .. } => {
                let mut changed = false;
                for n in nicks {
                    self.forget_user(n);
                    changed |= self.away.remove(&self.isupport.casefold(n));
                }
                return changed;
            }
            AppEvent::Disconnected { .. } => {
                // Everything here is re-learned on the next connection.
                *self = NetInfo::default();
                return true;
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_away_and_online() {
        let mut i = NetInfo::default();
        assert!(i.apply(&AppEvent::Away {
            who: "Bob[x]".into(),
            message: Some("lunch".into()),
        }));
        assert!(i.is_away("bob{x}"));
        i.apply(&AppEvent::NickChange {
            old: "bob[x]".into(),
            new: "rob".into(),
        });
        assert!(i.is_away("ROB") && !i.is_away("bob[x]"));
        assert!(i.apply(&AppEvent::UserState {
            nick: "rob".into(),
            userhost: None,
            away: Some(false),
            account: None,
            bot: None,
        }));
        assert!(!i.is_away("rob"));
        assert!(i.apply(&AppEvent::Numeric {
            code: 352,
            text: "#c u host srv Rob G :0 Rob".into(),
        }));
        assert!(i.is_away("rob"));
        assert!(i.apply(&AppEvent::Numeric {
            code: 352,
            text: "#c u host srv rob H :0 Rob".into(),
        }));
        assert!(!i.is_away("rob"));
        i.apply(&AppEvent::Monitor {
            nick: "Alice".into(),
            online: true,
        });
        assert!(i.is_online("alice"));
        i.apply(&AppEvent::Monitor {
            nick: "alice".into(),
            online: false,
        });
        assert!(i.online.is_empty());
        i.apply(&AppEvent::Lag { ms: 42 });
        i.apply(&AppEvent::Disconnected {
            reason: String::new(),
        });
        assert_eq!(i, NetInfo::default());
    }

    #[test]
    fn tracks_accounts_realnames_and_bots() {
        let mut i = NetInfo::default();
        let state = |nick: &str, account: Option<&str>, bot: Option<bool>| AppEvent::UserState {
            nick: nick.into(),
            userhost: None,
            away: None,
            account: account.map(String::from),
            bot,
        };
        assert!(i.apply(&state("Alice", Some("alice_acc"), None)));
        assert!(
            !i.apply(&state("alice", Some("alice_acc"), None)),
            "unchanged"
        );
        assert_eq!(i.account("ALICE"), Some("alice_acc"));
        i.apply(&state("bot1", None, Some(true)));
        i.apply(&AppEvent::Realname {
            nick: "bot1".into(),
            realname: "I am a bot".into(),
        });
        assert_eq!(i.describe("Bot1"), vec!["🤖 bot", "I am a bot"]);
        // Nick changes carry the facts; a stale entry for the new nick goes.
        i.apply(&state("carol", Some("stale"), None));
        i.apply(&AppEvent::NickChange {
            old: "alice".into(),
            new: "carol".into(),
        });
        assert_eq!(i.account("carol"), Some("alice_acc"));
        assert_eq!(i.account("alice"), None);
        // Logging out, quitting and splitting forget it.
        i.apply(&state("carol", Some(""), None));
        assert_eq!(i.account("carol"), None);
        assert!(i.user("carol").is_none(), "empty entries are dropped");
        i.apply(&state("dave", Some("d"), None));
        i.apply(&AppEvent::Quit {
            who: "dave".into(),
            reason: None,
        });
        assert!(i.user("dave").is_none());
        i.apply(&AppEvent::Netsplit {
            servers: "a.net b.net".into(),
            nicks: vec!["bot1".into()],
        });
        assert!(i.users.is_empty());
        // An older core's snapshot (no `users`) still parses.
        let old: NetInfo = serde_json::from_str(r#"{"caps":["sasl"]}"#).unwrap();
        assert!(old.users.is_empty());
    }
}
