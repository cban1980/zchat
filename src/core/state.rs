//! What the core remembers about each network session, so a client that
//! attaches later can rebuild its channel list, topics and member lists.

use std::collections::BTreeMap;

use super::proto::{ChanSnap, NetSnap};
use crate::event::{AppEvent, ConnectParams, NetId};

#[derive(Default)]
pub struct Chan {
    pub name: String,
    pub topic: String,
    /// lowercase nick -> nick with its highest prefix
    pub users: BTreeMap<String, String>,
    pub joined: bool,
}

#[derive(Default)]
pub struct NetTrack {
    pub id: NetId,
    pub name: String,
    pub nick: String,
    pub connected: bool,
    /// Set while the user wants this network connected.
    pub params: Option<ConnectParams>,
    pub chans: BTreeMap<String, Chan>,
}

const PREFIXES: &str = "~&@%+";

pub fn rank(nick: &str) -> u8 {
    match nick.chars().next() {
        Some('~') => 0,
        Some('&') => 1,
        Some('@') => 2,
        Some('%') => 3,
        Some('+') => 4,
        _ => 5,
    }
}

pub fn strip_prefix(nick: &str) -> &str {
    nick.trim_start_matches(|c| PREFIXES.contains(c))
}

impl NetTrack {
    pub fn snapshot(&self) -> NetSnap {
        NetSnap {
            id: self.id,
            name: self.name.clone(),
            nick: self.nick.clone(),
            connected: self.connected,
            params: self.params.clone(),
            channels: self
                .chans
                .values()
                .map(|c| ChanSnap {
                    name: c.name.clone(),
                    topic: c.topic.clone(),
                    users: c.users.values().cloned().collect(),
                    joined: c.joined,
                })
                .collect(),
        }
    }

    /// Our own prefix in `channel` ("@", "+", "" …).
    pub fn my_prefix(&self, channel: &str) -> String {
        self.chans
            .get(&channel.to_lowercase())
            .and_then(|c| c.users.get(&self.nick.to_lowercase()))
            .map(|u| u.chars().take_while(|c| PREFIXES.contains(*c)).collect())
            .unwrap_or_default()
    }

    fn chan(&mut self, name: &str) -> &mut Chan {
        self.chans
            .entry(name.to_lowercase())
            .or_insert_with(|| Chan {
                name: name.to_string(),
                ..Chan::default()
            })
    }

    fn is_me(&self, nick: &str) -> bool {
        nick.eq_ignore_ascii_case(&self.nick)
    }

    /// Update the tracked state from an event of this network.
    pub fn apply(&mut self, ev: &AppEvent) {
        match ev {
            AppEvent::Connected { .. } => self.connected = true,
            AppEvent::Registered { nick, .. } => {
                self.connected = true;
                self.nick = nick.clone();
            }
            AppEvent::Disconnected { .. } => {
                self.connected = false;
                for c in self.chans.values_mut() {
                    c.joined = false;
                    c.users.clear();
                }
            }
            AppEvent::Join { who, channel, .. } => {
                let me = self.is_me(who);
                let c = self.chan(channel);
                if me {
                    c.joined = true;
                    c.users.clear();
                }
                c.users.insert(who.to_lowercase(), who.clone());
            }
            AppEvent::Part { who, channel, .. } => {
                if self.is_me(who) {
                    self.chans.remove(&channel.to_lowercase());
                } else {
                    self.chan(channel).users.remove(&who.to_lowercase());
                }
            }
            AppEvent::Kick { channel, who, .. } => {
                let me = self.is_me(who);
                let c = self.chan(channel);
                if me {
                    c.joined = false;
                    c.users.clear();
                } else {
                    c.users.remove(&who.to_lowercase());
                }
            }
            AppEvent::Quit { who, .. } => {
                let k = who.to_lowercase();
                for c in self.chans.values_mut() {
                    c.users.remove(&k);
                }
            }
            AppEvent::NickChange { old, new } => {
                if self.is_me(old) {
                    self.nick = new.clone();
                }
                let k = old.to_lowercase();
                for c in self.chans.values_mut() {
                    if let Some(prev) = c.users.remove(&k) {
                        let p: String =
                            prev.chars().take_while(|c| PREFIXES.contains(*c)).collect();
                        c.users.insert(new.to_lowercase(), format!("{p}{new}"));
                    }
                }
            }
            AppEvent::Topic { channel, topic } => self.chan(channel).topic = topic.clone(),
            AppEvent::Names { channel, names } => {
                let c = self.chan(channel);
                for n in names {
                    let bare = strip_prefix(n).to_string();
                    let best: String = n
                        .chars()
                        .take_while(|c| PREFIXES.contains(*c))
                        .take(1)
                        .collect();
                    c.users.insert(bare.to_lowercase(), format!("{best}{bare}"));
                }
            }
            AppEvent::Mode { target, modes, .. } if crate::irc::is_channel(target) => {
                apply_modes(self.chan(target), modes);
            }
            _ => {}
        }
    }
}

/// Track op/voice/etc. prefix changes from a channel MODE.
pub fn apply_modes(c: &mut Chan, modes: &str) {
    let mut words = modes.split_whitespace();
    let Some(flags) = words.next() else { return };
    let mut adding = true;
    for f in flags.chars() {
        match f {
            '+' => adding = true,
            '-' => adding = false,
            'q' | 'a' | 'o' | 'h' | 'v' => {
                let Some(nick) = words.next() else { continue };
                let sym = match f {
                    'q' => '~',
                    'a' => '&',
                    'o' => '@',
                    'h' => '%',
                    _ => '+',
                };
                let k = nick.to_lowercase();
                if let Some(cur) = c.users.get(&k).cloned() {
                    let bare = strip_prefix(&cur).to_string();
                    let updated = if adding {
                        if rank(&sym.to_string()) < rank(&cur) {
                            format!("{sym}{bare}")
                        } else {
                            cur
                        }
                    } else if cur.starts_with(sym) {
                        bare
                    } else {
                        cur
                    };
                    c.users.insert(k, updated);
                }
            }
            'b' | 'e' | 'I' | 'k' | 'f' | 'j' => {
                words.next();
            }
            'l' if adding => {
                words.next();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_channels_and_users() {
        let mut t = NetTrack {
            nick: "me".into(),
            ..NetTrack::default()
        };
        t.apply(&AppEvent::Join {
            who: "me".into(),
            channel: "#Rust".into(),
            mask: String::new(),
        });
        t.apply(&AppEvent::Names {
            channel: "#rust".into(),
            names: vec!["@me".into(), "bob".into()],
        });
        t.apply(&AppEvent::Mode {
            target: "#rust".into(),
            by: "me".into(),
            modes: "+v bob".into(),
        });
        t.apply(&AppEvent::NickChange {
            old: "bob".into(),
            new: "rob".into(),
        });
        let s = t.snapshot();
        assert_eq!(s.channels.len(), 1);
        assert_eq!(s.channels[0].name, "#Rust");
        assert!(s.channels[0].users.contains(&"+rob".to_string()));
        t.apply(&AppEvent::Part {
            who: "me".into(),
            channel: "#rust".into(),
            reason: None,
        });
        assert!(t.snapshot().channels.is_empty());
    }
}
