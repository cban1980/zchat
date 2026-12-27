//! The event bus that connects the three worlds zchat lives in:
//! the async IRC core (a Tokio thread), the GTK main loop, and the
//! embedded Ruby interpreter (which runs on the GTK main thread).
//!
//! * [`ClientCommand`] flows *into* the IRC core (from the UI or a script).
//! * [`AppEvent`] flows *out* of the IRC core (and out of scripts) toward
//!   the GTK main loop, which updates the UI and fans the event out to Ruby.
//!
//! Both directions are plain `async_channel` queues. The GUI's scripting
//! layer also keeps global copies of the senders (`scripting::bus`).

use serde::{Deserialize, Serialize};

use crate::config::{Config, Identity, Network, ServerAddr};

/// Everything needed to open a connection to an IRC network: the network's
/// settings, the server currently being tried, and the identity resolved
/// from the global defaults + this network's overrides.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectParams {
    pub network: Network,
    /// Index into `network.servers` of the server to try first.
    pub server_index: usize,
    pub nick: String,
    pub alt_nicks: Vec<String>,
    pub username: String,
    pub realname: String,
    pub quit_message: String,
}

impl ConnectParams {
    pub fn new(config: &Config, network: &Network) -> ConnectParams {
        let id = config.identity_for(network);
        ConnectParams {
            nick: id.nick,
            alt_nicks: id.alt_nicks,
            username: id.username,
            realname: id.realname,
            quit_message: id.quit_message,
            network: network.clone(),
            server_index: 0,
        }
    }

    /// The server to use now (a placeholder if the list is empty).
    pub fn server(&self) -> ServerAddr {
        let s = &self.network.servers;
        if s.is_empty() {
            ServerAddr::new(&self.network.name, 6697, true)
        } else {
            s[self.server_index % s.len()].clone()
        }
    }

    /// Move on to the next server (failover).
    pub fn rotate(&mut self) {
        if !self.network.servers.is_empty() {
            self.server_index = (self.server_index + 1) % self.network.servers.len();
        }
    }
}

/// A request sent to the IRC core.
// Connect is big but rare; boxing it would only add noise at call sites.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientCommand {
    Connect(ConnectParams),
    /// Send a raw, already-formatted IRC line (no trailing CRLF required).
    Raw(String),
    Privmsg {
        target: String,
        text: String,
    },
    Notice {
        target: String,
        text: String,
    },
    Join(String),
    Part {
        channel: String,
        reason: Option<String>,
    },
    Nick(String),
    Quit(Option<String>),
    Disconnect,
    /// Add/remove nicks on the notify list (MONITOR, or ISON polling where
    /// the server lacks MONITOR) for this session.
    Monitor {
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// Bouncer mode: replace the core's identity + network list (sent to
    /// net 0). Ignored by a local IRC core.
    CoreSync {
        identity: Identity,
        networks: Vec<Network>,
        #[serde(default)]
        behavior: Option<crate::config::Behavior>,
    },
    /// Bouncer mode: the user closed the query with `nick`, having seen
    /// everything up to core time `upto` (0: up to now), or opened it again
    /// (`None`). Only for cores of revision 4. Ignored by a local IRC core.
    QueryClosed {
        nick: String,
        upto: Option<i64>,
    },
}

impl ClientCommand {
    /// Render a command as the raw IRC protocol line it maps to, if any.
    /// `Connect`/`Disconnect` are handled structurally and return `None`.
    pub fn to_line(&self) -> Option<String> {
        match self {
            ClientCommand::Raw(l) => Some(l.trim_end_matches(['\r', '\n']).to_string()),
            ClientCommand::Privmsg { target, text } => Some(format!("PRIVMSG {target} :{text}")),
            ClientCommand::Notice { target, text } => Some(format!("NOTICE {target} :{text}")),
            ClientCommand::Join(ch) => Some(format!("JOIN {ch}")),
            ClientCommand::Part { channel, reason } => Some(match reason {
                Some(r) => format!("PART {channel} :{r}"),
                None => format!("PART {channel}"),
            }),
            ClientCommand::Nick(n) => Some(format!("NICK {n}")),
            ClientCommand::Quit(reason) => Some(match reason {
                Some(r) => format!("QUIT :{r}"),
                None => "QUIT".to_string(),
            }),
            ClientCommand::Connect(_)
            | ClientCommand::Disconnect
            | ClientCommand::Monitor { .. }
            | ClientCommand::CoreSync { .. }
            | ClientCommand::QueryClosed { .. } => None,
        }
    }
}

/// Something that happened and that the UI (and scripts) should learn about.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AppEvent {
    /// Bouncer mode: the link to the core came up / went down.
    CoreStatus {
        connected: bool,
        message: String,
    },
    /// Bouncer mode: the core's state right after attaching.
    CoreWelcome(Box<crate::core::proto::Welcome>),
    /// Bouncer mode: a past event from the core's backlog (unix time).
    Replay {
        ts: i64,
        ev: Box<AppEvent>,
    },
    /// Bouncer mode: all backlog has been sent.
    ReplayDone,
    /// Bouncer mode (client side only, never accepted from the wire): a
    /// live event with the time the core stamped it with. The UI uses it to
    /// know how far each buffer is up to date when it re-attaches.
    Live {
        ts: i64,
        ev: Box<AppEvent>,
    },

    Connecting {
        server: String,
        port: u16,
        tls: bool,
        index: usize,
        total: usize,
    },
    Connected {
        server: String,
        addr: String,
    },
    Registered {
        server: String,
        nick: String,
    },
    Disconnected {
        reason: String,
    },
    Reconnecting {
        attempt: u32,
        delay_secs: u64,
    },
    /// Our nick was taken during registration; trying another.
    NickInUse {
        tried: String,
        next: String,
    },
    /// SASL outcome (success flag + human message).
    Sasl {
        ok: bool,
        message: String,
    },
    /// A `/`-prefixed connect command the UI should run as a zchat command.
    RunCommand(String),

    Kick {
        channel: String,
        who: String,
        by: String,
        reason: Option<String>,
    },
    Mode {
        target: String,
        by: String,
        modes: String,
    },

    Privmsg {
        from: String,
        mask: String,
        target: String,
        text: String,
    },
    Notice {
        from: String,
        mask: String,
        target: String,
        text: String,
    },
    Join {
        who: String,
        channel: String,
        /// nick!user@host of the joiner.
        #[serde(default)]
        mask: String,
    },
    Part {
        who: String,
        channel: String,
        reason: Option<String>,
    },
    Quit {
        who: String,
        reason: Option<String>,
    },
    NickChange {
        old: String,
        new: String,
    },
    Topic {
        channel: String,
        topic: String,
        /// Who changed it (a live TOPIC); `None` for the topic sent on join
        /// or asked for (332). Absent from older cores; older clients ignore
        /// it, so it needs no protocol revision.
        #[serde(default)]
        by: Option<String>,
    },
    Names {
        channel: String,
        names: Vec<String>,
    },

    /// A numeric reply (001, 353, 372, …).
    Numeric {
        code: u16,
        text: String,
    },
    /// A raw server line we didn't give a dedicated variant.
    ServerText(String),

    /// TLS handshake finished: human summary + leaf certificate fingerprint.
    TlsInfo {
        summary: String,
        fingerprint: String,
    },
    /// The certificate was rejected; the UI offers `/trustcert`.
    CertRejected {
        network: String,
        fingerprint: String,
        reason: String,
    },
    /// Trust-on-first-use pinned a certificate; the UI saves it to config.
    CertTrusted {
        network: String,
        fingerprint: String,
    },
    /// STS policy told us to use TLS on `port`; the UI persists it.
    StsUpgrade {
        network: String,
        host: String,
        port: u16,
    },
    Invite {
        from: String,
        channel: String,
    },
    Away {
        who: String,
        message: Option<String>,
    },

    // ---- Since core protocol revision 1 (see `min_revision`) ----
    /// The server's ISUPPORT (005) settings changed.
    Isupport(Box<crate::irc::isupport::Isupport>),
    /// The IRCv3 capabilities now enabled on this connection.
    Caps(Vec<String>),
    /// Round-trip time to the server, measured with PING. Also sent while a
    /// reply is overdue, with the time waited so far.
    Lag {
        ms: u32,
    },
    /// Something learned about a user (WHO on join, extended-join, ACCOUNT,
    /// CHGHOST). `None` = unchanged; `account: Some("")` = logged out.
    UserState {
        nick: String,
        userhost: Option<String>,
        away: Option<bool>,
        account: Option<String>,
        /// Marked as a bot (`bot` message tag, or the ISUPPORT `BOT` flag in
        /// WHO replies). Absent from older cores.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot: Option<bool>,
    },
    /// A nick on the notify list came online / went offline.
    Monitor {
        nick: String,
        online: bool,
    },
    /// A netsplit (IRCv3 `netsplit` batch, or quits with a "a.net b.net"
    /// reason within a second): these nicks quit at once.
    Netsplit {
        servers: String,
        nicks: Vec<String>,
    },

    // ---- Since core protocol revision 3 ----
    /// Someone is typing to `target` (IRCv3 `+typing` on TAGMSG): `state`
    /// is "active", "paused" or "done". Never stored in the backlog.
    Typing {
        from: String,
        target: String,
        state: String,
    },
    /// Someone reacted to a message (`+draft/react` on TAGMSG); `reply_to`
    /// is the msgid of the message reacted to, if given.
    React {
        from: String,
        target: String,
        reaction: String,
        reply_to: Option<String>,
    },
    /// Someone changed their realname (IRCv3 SETNAME).
    Realname {
        nick: String,
        realname: String,
    },

    /// Printed by a Ruby script via `Zchat.print`.
    Script {
        buffer: Option<String>,
        text: String,
    },
    /// A local Ruby script asked to run a zchat `/command` in a buffer.
    /// Never (de)serialized, so it can't arrive over the core protocol:
    /// only scripts running in this process produce it.
    #[serde(skip)]
    ScriptCommand {
        buffer: Option<String>,
        line: String,
    },
    /// Non-fatal error worth surfacing in the status buffer.
    Error(String),
}

impl AppEvent {
    /// Does the core keep this event in its backlog (and replay it)?
    pub fn is_stored(&self) -> bool {
        matches!(
            self,
            AppEvent::Privmsg { .. }
                | AppEvent::Notice { .. }
                | AppEvent::Join { .. }
                | AppEvent::Part { .. }
                | AppEvent::Kick { .. }
                | AppEvent::Quit { .. }
                | AppEvent::NickChange { .. }
                | AppEvent::Topic { .. }
                | AppEvent::Mode { .. }
                | AppEvent::Invite { .. }
                | AppEvent::Netsplit { .. }
                | AppEvent::React { .. }
                | AppEvent::Registered { .. }
                | AppEvent::Disconnected { .. }
                | AppEvent::Error(_)
        )
    }

    /// A CTCP request or reply (VERSION, PING, DCC…) in a PRIVMSG or NOTICE;
    /// ACTION (/me) is an ordinary message.
    pub fn is_ctcp(&self) -> bool {
        match self {
            AppEvent::Privmsg { text, .. } | AppEvent::Notice { text, .. } => {
                text.starts_with('\x01') && !text.starts_with("\x01ACTION ")
            }
            _ => false,
        }
    }

    /// The core protocol revision a client needs to understand this event
    /// (the core doesn't send newer events to older clients).
    pub fn min_revision(&self) -> u32 {
        match self {
            AppEvent::Replay { ev, .. } | AppEvent::Live { ev, .. } => ev.min_revision(),
            AppEvent::Isupport(_)
            | AppEvent::Caps(_)
            | AppEvent::Lag { .. }
            | AppEvent::UserState { .. }
            | AppEvent::Monitor { .. }
            | AppEvent::Netsplit { .. } => 1,
            AppEvent::Typing { .. } | AppEvent::React { .. } | AppEvent::Realname { .. } => 3,
            _ => 0,
        }
    }
}

/// Identifies one network connection. 0 is the global "zchat" context
/// (messages not tied to a network).
pub type NetId = u32;

/// A command addressed to one network session.
pub type NetCommand = (NetId, ClientCommand);
/// An event from one network session (or 0 = global).
pub type NetEvent = (NetId, AppEvent);

/// Sender half handed to a network session: tags every event with its id.
#[derive(Clone)]
pub struct EventTx {
    pub id: NetId,
    pub inner: async_channel::Sender<NetEvent>,
}

impl EventTx {
    pub async fn send(&self, ev: AppEvent) -> Result<(), async_channel::SendError<NetEvent>> {
        self.inner.send((self.id, ev)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_from_an_older_core_has_no_setter() {
        let ev: AppEvent =
            serde_json::from_str(r##"{"Topic":{"channel":"#c","topic":"t"}}"##).unwrap();
        assert!(matches!(ev, AppEvent::Topic { by: None, .. }));
    }

    #[test]
    fn rotate_walks_the_server_list_and_wraps() {
        let net = Network {
            servers: vec![
                ServerAddr::new("a.example", 6667, false),
                ServerAddr::new("b.example", 6697, true),
            ],
            ..Network::default()
        };
        let mut p = ConnectParams::new(&Config::default(), &net);
        assert_eq!(p.server().host, "a.example");
        p.rotate();
        assert_eq!(
            (p.server().host.as_str(), p.server().tls),
            ("b.example", true)
        );
        p.rotate();
        assert_eq!(p.server().host, "a.example");
        // An index saved against a longer list still picks a server.
        p.server_index = 5;
        assert_eq!(p.server().host, "b.example");
        // No servers: a placeholder, and rotating does not panic.
        let mut e = ConnectParams::new(&Config::default(), &Network::default());
        e.network.servers.clear();
        e.rotate();
        assert_eq!(e.server().host, e.network.name);
    }
}
