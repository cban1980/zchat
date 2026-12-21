//! Wire protocol between `zchat` and `zchat-core`: one JSON object per line,
//! in both directions. The client speaks first with [`ToCore::Hello`]; the
//! core answers with [`FromCore::Welcome`], the requested backlog and
//! [`FromCore::BacklogDone`], then streams live [`FromCore::Event`]s.

use serde::{Deserialize, Serialize};

use crate::config::{Identity, Network};
use crate::event::{AppEvent, ClientCommand, ConnectParams, NetId};

/// Bumped on incompatible changes.
pub const PROTOCOL: u32 = 1;

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum ToCore {
    Hello {
        protocol: u32,
        client: String,
        backlog: u32,
    },
    Cmd {
        net: NetId,
        cmd: ClientCommand,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum FromCore {
    Welcome(Welcome),
    /// A past event (unix time `ts`).
    Backlog {
        net: NetId,
        ts: i64,
        ev: AppEvent,
    },
    BacklogDone,
    /// A live event.
    Event {
        net: NetId,
        ts: i64,
        ev: AppEvent,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Welcome {
    pub protocol: u32,
    pub core_version: String,
    /// The core's identity and network list (the client edits these).
    pub identity: Identity,
    pub networks: Vec<Network>,
    pub nets: Vec<NetSnap>,
    /// Mentions and private messages received while no client was attached.
    #[serde(default)]
    pub missed: Vec<Missed>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Missed {
    pub net: NetId,
    pub network: String,
    pub buffer: String,
    pub from: String,
    pub text: String,
    pub ts: i64,
}

/// One network session as the core sees it right now.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetSnap {
    pub id: NetId,
    pub name: String,
    pub nick: String,
    pub connected: bool,
    pub params: Option<ConnectParams>,
    pub channels: Vec<ChanSnap>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChanSnap {
    pub name: String,
    pub topic: String,
    /// Nicks with their highest mode prefix, e.g. "@alice".
    pub users: Vec<String>,
    pub joined: bool,
}

/// Serialize a message as one protocol line (with trailing newline).
pub fn line<T: Serialize>(msg: &T) -> String {
    let mut s = serde_json::to_string(msg)
        .unwrap_or_else(|e| format!("{{\"t\":\"Error\",\"message\":\"encode: {e}\"}}"));
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let m = FromCore::Event {
            net: 3,
            ts: 1,
            ev: AppEvent::Privmsg {
                from: "a".into(),
                mask: "a!b@c".into(),
                target: "#x".into(),
                text: "hi 🦀\nx".into(),
            },
        };
        let l = line(&m);
        assert_eq!(l.matches('\n').count(), 1, "one line per message");
        let back: FromCore = serde_json::from_str(l.trim_end()).unwrap();
        assert!(matches!(back, FromCore::Event { net: 3, .. }));
        let h: ToCore = serde_json::from_str(&line(&ToCore::Hello {
            protocol: PROTOCOL,
            client: "t".into(),
            backlog: 5,
        }))
        .unwrap();
        assert!(matches!(h, ToCore::Hello { backlog: 5, .. }));
    }
}
