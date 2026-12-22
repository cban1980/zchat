//! The event bus that connects the three worlds zchat lives in:
//! the async IRC core (a Tokio thread), the GTK main loop, and the
//! embedded Ruby interpreter (which runs on the GTK main thread).
//!
//! * [`ClientCommand`] flows *into* the IRC core (from the UI or a script).
//! * [`AppEvent`] flows *out* of the IRC core (and out of scripts) toward
//!   the GTK main loop, which updates the UI and fans the event out to Ruby.
//!
//! Both directions are plain `async_channel` queues. Because the Ruby
//! primitives are ordinary `fn`s with no access to captured state, the two
//! sender halves are also parked in process-global [`OnceCell`]s so the
//! scripting layer can reach them.

use once_cell::sync::OnceCell;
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
            | ClientCommand::CoreSync { .. } => None,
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
    },
    /// A nick on the notify list came online / went offline.
    Monitor {
        nick: String,
        online: bool,
    },
    /// A netsplit (IRCv3 `netsplit` batch): these nicks quit at once.
    Netsplit {
        servers: String,
        nicks: Vec<String>,
    },

    /// Printed by a Ruby script via `Zchat.print`.
    Script {
        buffer: Option<String>,
        text: String,
    },
    /// A Ruby script asked to run a zchat `/command` in a buffer.
    ScriptCommand {
        buffer: Option<String>,
        line: String,
    },
    /// Non-fatal error worth surfacing in the status buffer.
    Error(String),
}

impl AppEvent {
    /// The core protocol revision a client needs to understand this event
    /// (the core doesn't send newer events to older clients).
    pub fn min_revision(&self) -> u32 {
        match self {
            AppEvent::Replay { ev, .. } => ev.min_revision(),
            AppEvent::Isupport(_)
            | AppEvent::Caps(_)
            | AppEvent::Lag { .. }
            | AppEvent::UserState { .. }
            | AppEvent::Monitor { .. }
            | AppEvent::Netsplit { .. } => 1,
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

/// Global sender the scripting layer uses to push commands.
static CMD_TX: OnceCell<async_channel::Sender<NetCommand>> = OnceCell::new();
/// Global sender the scripting layer uses to push events.
static UI_TX: OnceCell<async_channel::Sender<NetEvent>> = OnceCell::new();

/// Record the global senders. Safe to call once at startup.
pub fn install_globals(
    cmd_tx: async_channel::Sender<NetCommand>,
    ui_tx: async_channel::Sender<NetEvent>,
) {
    let _ = CMD_TX.set(cmd_tx);
    let _ = UI_TX.set(ui_tx);
}

/// Queue a command for a network session (used by Ruby primitives).
pub fn emit_command(net: NetId, cmd: ClientCommand) {
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.send_blocking((net, cmd));
    }
}

/// Queue an app event (used by Ruby primitives).
pub fn emit_app_event(net: NetId, ev: AppEvent) {
    if let Some(tx) = UI_TX.get() {
        let _ = tx.send_blocking((net, ev));
    }
}
