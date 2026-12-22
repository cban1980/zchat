//! Per-network facts derived from the event stream — server settings, lag,
//! who is away, who on the notify list is online. Shared by the desktop
//! client and the bouncer core (which sends it in its attach snapshot).

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use super::isupport::Isupport;
use crate::event::AppEvent;

/// Away entries kept before the set is reset (bounds memory on huge networks).
const AWAY_CAP: usize = 20_000;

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
}

impl NetInfo {
    pub fn has_cap(&self, cap: &str) -> bool {
        self.caps.iter().any(|c| c.eq_ignore_ascii_case(cap))
    }

    pub fn is_away(&self, nick: &str) -> bool {
        !self.away.is_empty() && self.away.contains(&self.isupport.casefold(nick))
    }

    pub fn is_online(&self, nick: &str) -> bool {
        let k = self.isupport.casefold(nick);
        self.online.iter().any(|n| self.isupport.casefold(n) == k)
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
                away: Some(a),
                ..
            } => {
                let before = self.is_away(nick);
                self.set_away(nick, *a);
                return before != *a;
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
            }
            AppEvent::Quit { who, .. } => {
                return self.away.remove(&self.isupport.casefold(who));
            }
            AppEvent::Netsplit { nicks, .. } => {
                let mut changed = false;
                for n in nicks {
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
}
