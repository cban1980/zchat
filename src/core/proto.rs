//! Wire protocol between `zchat` and `zchat-core`: one JSON object per line,
//! in both directions. The client speaks first with [`ToCore::Hello`]; the
//! core answers with [`FromCore::Welcome`], the requested backlog and
//! [`FromCore::BacklogDone`], then streams live [`FromCore::Event`]s.

use serde::{Deserialize, Serialize};

use crate::config::{Identity, Network};
use crate::event::{AppEvent, ClientCommand, ConnectParams, NetId};

/// Bumped on incompatible changes.
pub const PROTOCOL: u32 = 1;
/// Bumped on compatible additions. The client announces its revision in
/// `Hello`; the core doesn't send it events it wouldn't understand (see
/// [`AppEvent::min_revision`]).
///
/// 1: Isupport, Caps, Lag, UserState, Monitor and Netsplit events;
///    `NetSnap::info`; `ClientCommand::Monitor`.
///
/// 2: `NetSnap::queries`; the core echoes a client's own messages back to it
///    (with the core's timestamp), and replays up to `backlog` lines of
///    each buffer instead of the newest `backlog` of the whole network.
///
/// 3: Typing, React and Realname events; `UserState::bot`; `NetInfo::users`.
///
/// 4: `Welcome::revision`; `ClientCommand::QueryClosed`: the core remembers
///    closed queries and leaves them out of `NetSnap::queries` and the replay.
pub const REVISION: u32 = 4;

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum ToCore {
    Hello {
        protocol: u32,
        client: String,
        backlog: u32,
        /// Absent (0) from clients older than revision 1.
        #[serde(default)]
        revision: u32,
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
    /// The core's protocol revision; 0 from cores older than revision 4.
    #[serde(default)]
    pub revision: u32,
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
    /// ISUPPORT, caps, lag, away and notify state (revision 1).
    #[serde(default)]
    pub info: crate::irc::NetInfo,
    /// People we have private conversations with (from the core's backlog,
    /// oldest first), so the client can open their buffers even when the
    /// replay doesn't reach back to them. Absent from older cores.
    #[serde(default)]
    pub queries: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChanSnap {
    pub name: String,
    pub topic: String,
    /// Nicks with their highest mode prefix, e.g. "@alice".
    pub users: Vec<String>,
    pub joined: bool,
}

/// Longest line the client accepts from the core (a Welcome with many
/// large channels can be big).
#[cfg(feature = "gui")]
pub const MAX_FROM_CORE: usize = 64 << 20;
/// Longest line the core accepts from a client.
pub const MAX_TO_CORE: usize = 1 << 20;

/// Read one protocol line of at most `max` bytes. `buf` keeps partial data
/// between calls, so this is cancel-safe in `select!`. `Ok(None)` at EOF;
/// an over-long line is an error (the peer is broken or hostile).
pub async fn read_line<R>(
    r: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Option<String>>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    loop {
        let room = (max + 1).saturating_sub(buf.len()).max(1) as u64;
        let n = (&mut *r).take(room).read_until(b'\n', buf).await?;
        if buf.ends_with(b"\n") {
            let line = String::from_utf8_lossy(buf).trim_end().to_string();
            buf.clear();
            return Ok(Some(line));
        }
        if buf.len() > max {
            buf.clear();
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "protocol line too long",
            ));
        }
        if n == 0 {
            return Ok(None);
        }
    }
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

    #[tokio::test]
    async fn line_length_is_capped() {
        let data = format!("{{}}\n{}\n", "x".repeat(100));
        let mut r = tokio::io::BufReader::new(data.as_bytes());
        let mut buf = Vec::new();
        assert_eq!(
            read_line(&mut r, &mut buf, 50).await.unwrap().as_deref(),
            Some("{}")
        );
        assert!(read_line(&mut r, &mut buf, 50).await.is_err());
        assert!(buf.len() <= 51);
    }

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
            revision: REVISION,
        }))
        .unwrap();
        assert!(matches!(
            h,
            ToCore::Hello {
                backlog: 5,
                revision: REVISION,
                ..
            }
        ));
        // A revision-0 client's Hello and snapshot still parse.
        let old: ToCore =
            serde_json::from_str(r#"{"t":"Hello","protocol":1,"client":"x","backlog":0}"#).unwrap();
        assert!(matches!(old, ToCore::Hello { revision: 0, .. }));
        let snap: NetSnap = serde_json::from_str(
            r#"{"id":1,"name":"n","nick":"me","connected":true,"params":null,"channels":[]}"#,
        )
        .unwrap();
        assert_eq!(snap.info, crate::irc::NetInfo::default());
    }
}
