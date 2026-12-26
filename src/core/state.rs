//! What the core remembers about each network session, so a client that
//! attaches later can rebuild its channel list, topics and member lists.

use std::collections::BTreeMap;

use super::proto::{ChanSnap, NetSnap};
use crate::event::{AppEvent, ConnectParams, NetId};
use crate::irc::{members, NetInfo};

/// Tracked channels per network before ones we're not in are dropped.
const MAX_CHANS: usize = 1000;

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
    /// Server settings, lag, away and notify state.
    pub info: NetInfo,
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
            info: self.info.clone(),
            queries: Vec::new(),
        }
    }

    /// The prefix symbols of a member entry ("@alice" → "@").
    fn prefix_of<'a>(&self, entry: &'a str) -> &'a str {
        self.info.isupport.split_prefixes(entry).0
    }

    /// Our own prefix in `channel` ("@", "+", "" …).
    pub fn my_prefix(&self, channel: &str) -> String {
        self.chans
            .get(&channel.to_lowercase())
            .and_then(|c| c.users.get(&self.nick.to_lowercase()))
            .map(|u| self.prefix_of(u).to_string())
            .unwrap_or_default()
    }

    fn chan(&mut self, name: &str) -> &mut Chan {
        // Bound growth from events about channels we're not in.
        if self.chans.len() >= MAX_CHANS && !self.chans.contains_key(&name.to_lowercase()) {
            self.chans.retain(|_, c| c.joined);
        }
        self.chans
            .entry(name.to_lowercase())
            .or_insert_with(|| Chan {
                name: name.to_string(),
                ..Chan::default()
            })
    }

    pub fn is_me(&self, nick: &str) -> bool {
        nick.eq_ignore_ascii_case(&self.nick)
    }

    fn remove_everywhere(&mut self, nick: &str) {
        let k = nick.to_lowercase();
        for c in self.chans.values_mut() {
            c.users.remove(&k);
        }
    }

    /// Update the tracked state from an event of this network.
    pub fn apply(&mut self, ev: &AppEvent) {
        self.info.apply(ev);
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
            AppEvent::Quit { who, .. } => self.remove_everywhere(who),
            AppEvent::Netsplit { nicks, .. } => {
                for n in nicks {
                    self.remove_everywhere(n);
                }
            }
            AppEvent::NickChange { old, new } => {
                if self.is_me(old) {
                    self.nick = new.clone();
                }
                let syms = self.info.isupport.prefix_symbols();
                for c in self.chans.values_mut() {
                    members::rename(&syms, &mut c.users, old, new);
                }
            }
            // Replies about channels we're not in (/topic #other, /names
            // #other) must not add them to the channel list.
            AppEvent::Topic { channel, topic, .. } => {
                if let Some(c) = self.chans.get_mut(&channel.to_lowercase()) {
                    c.topic = topic.clone();
                }
            }
            AppEvent::Names { channel, names } => {
                let syms = self.info.isupport.prefix_symbols();
                if let Some(c) = self.chans.get_mut(&channel.to_lowercase()) {
                    members::add_names(&syms, &mut c.users, names);
                }
            }
            AppEvent::Mode { target, modes, .. } if self.info.isupport.is_channel(target) => {
                let isup = self.info.isupport.clone();
                members::apply_modes(&isup, &mut self.chan(target).users, modes);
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
        t.apply(&AppEvent::Isupport(Box::new({
            let mut i = crate::irc::Isupport::default();
            i.apply(["PREFIX=(qov)~@+", "CHANMODES=beI,k,l,imnst"]);
            i
        })));
        t.apply(&AppEvent::Join {
            who: "me".into(),
            channel: "#Rust".into(),
            mask: String::new(),
        });
        t.apply(&AppEvent::Names {
            channel: "#rust".into(),
            names: vec!["~@me".into(), "bob".into(), "eve".into()],
        });
        t.apply(&AppEvent::Mode {
            target: "#rust".into(),
            by: "me".into(),
            modes: "+bv *!*@x bob".into(),
        });
        t.apply(&AppEvent::NickChange {
            old: "bob".into(),
            new: "rob".into(),
        });
        t.apply(&AppEvent::Netsplit {
            servers: "a b".into(),
            nicks: vec!["eve".into()],
        });
        // Replies about a channel we're not in don't add it.
        t.apply(&AppEvent::Topic {
            channel: "#other".into(),
            topic: "x".into(),
            by: None,
        });
        t.apply(&AppEvent::Names {
            channel: "#other".into(),
            names: vec!["zed".into()],
        });
        assert_eq!(t.my_prefix("#RUST"), "~");
        let s = t.snapshot();
        assert_eq!(s.channels.len(), 1);
        assert_eq!(s.channels[0].name, "#Rust");
        assert_eq!(s.channels[0].users, vec!["~me", "+rob"]);
        t.apply(&AppEvent::Part {
            who: "me".into(),
            channel: "#rust".into(),
            reason: None,
        });
        assert!(t.snapshot().channels.is_empty());
    }
}
