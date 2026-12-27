//! The `zchat-core` daemon: runs the IRC sessions, tracks their state,
//! keeps (and persists) backlog, and serves clients on a Unix socket.
//! Clients reach the socket through `zchat-core attach`, usually run over
//! SSH by the desktop client.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use super::proto::{line, FromCore, Missed, ToCore, Welcome, PROTOCOL, REVISION};
use super::state::NetTrack;
use crate::automation;
use crate::config::Config;
use crate::event::{AppEvent, ClientCommand, ConnectParams, NetCommand, NetEvent, NetId};
use crate::logging::ChatLogger;
use crate::platform;
use crate::util::now;

/// Events kept per network (in memory and on disk).
const BACKLOG_CAP: usize = 5000;
/// A buffer's newest events are never evicted from the backlog to make room
/// for another buffer's while it holds at most this many: a busy channel
/// can't push a quiet private conversation out of the core's memory.
const BACKLOG_FLOOR: usize = 300;
/// Lines a client may fall behind by before the core drops it (it can
/// re-attach and gets the backlog again).
const CLIENT_QUEUE_CAP: usize = 50_000;

/// Cargo version plus the git commit when known (see build.rs); the client
/// reports the same string for `zchat --version`.
pub fn version() -> &'static str {
    env!("ZCHAT_VERSION")
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("zchat-core")
}

fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("zchat-core")
        .join("config.toml")
}

fn session_path() -> PathBuf {
    data_dir().join("session.json")
}

/// A network as saved in session.json: how to connect, plus the channels
/// the user was in (so channels joined by hand come back after a restart).
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedNet {
    params: ConnectParams,
    #[serde(default)]
    channels: Vec<String>,
}

/// Reads session.json; older cores saved a bare list of ConnectParams.
fn load_session(body: &str) -> Vec<SavedNet> {
    serde_json::from_str::<Vec<SavedNet>>(body)
        .or_else(|_| {
            serde_json::from_str::<Vec<ConnectParams>>(body).map(|v| {
                v.into_iter()
                    .map(|params| SavedNet {
                        params,
                        channels: Vec::new(),
                    })
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// Adds or removes `chan` (case-insensitively); true if the list changed.
fn track_channel(list: &mut Vec<String>, chan: &str, joined: bool) -> bool {
    let pos = list.iter().position(|c| c.eq_ignore_ascii_case(chan));
    match (joined, pos) {
        (true, None) if list.len() < 1000 => {
            list.push(chan.to_string());
            true
        }
        (false, Some(i)) => {
            list.remove(i);
            true
        }
        _ => false,
    }
}

fn backlog_path(network: &str) -> PathBuf {
    let safe: String = network
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.trim_matches('.').is_empty() {
        "_".to_string()
    } else {
        safe
    };
    data_dir().join("backlog").join(format!("{safe}.jsonl"))
}

/// Where a backlog's closed queries are kept: next to it.
fn closed_path(backlog: &Path) -> PathBuf {
    backlog.with_extension("closed.json")
}

/// Save the core's config readable by the owner only (it holds SASL and
/// server passwords), without the scripts folder `save_to` creates.
fn save_config(cfg: &Config) -> Result<()> {
    let path = config_path();
    cfg.save_to(&path)?;
    private_config(&path);
    Ok(())
}

fn private_config(path: &Path) {
    let _ = platform::set_private_path(path);
    if let Some(dir) = path.parent() {
        let _ = platform::set_private_dir(dir);
        // Only removed while empty.
        let _ = std::fs::remove_dir(dir.join("scripts"));
    }
}

/// Write a file readable by the owner only (created 0600, mode fixed if
/// it already existed).
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let mut f = platform::private_options(
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true),
    )
    .open(path)?;
    platform::set_private_file(&f)?;
    f.write_all(body)
}

fn ensure_private_dir(p: &Path) -> Result<()> {
    platform::create_private_dir(p)?;
    Ok(())
}

// =========================================================================
// Backlog storage
// =========================================================================

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    ts: i64,
    ev: AppEvent,
}

/// The buffer an event is shown in: a lowercase channel or query peer; ""
/// for the status buffer and events that concern the whole network.
fn buffer_key(ev: &AppEvent) -> String {
    use crate::irc::message::{is_channel, message_channel};
    let key = match ev {
        AppEvent::Privmsg { target, .. } | AppEvent::Notice { target, .. }
            if message_channel(target).is_some() =>
        {
            message_channel(target).unwrap_or(target)
        }
        AppEvent::Privmsg { .. } | AppEvent::Notice { .. } => {
            return query_peer(ev).unwrap_or_default().to_lowercase()
        }
        AppEvent::Join { channel, .. }
        | AppEvent::Part { channel, .. }
        | AppEvent::Kick { channel, .. }
        | AppEvent::Topic { channel, .. }
        | AppEvent::Invite { channel, .. } => channel,
        AppEvent::Mode { target, .. } if is_channel(target) => target,
        _ => return String::new(),
    };
    key.to_lowercase()
}

/// The other side of a private message: our own lines (recorded with an
/// empty mask) go to their target, everyone else's come from them.
fn query_peer(ev: &AppEvent) -> Option<&str> {
    use crate::irc::message::message_channel;
    match ev {
        AppEvent::Privmsg {
            from, mask, target, ..
        } if message_channel(target).is_none() => Some(if mask.is_empty() { target } else { from }),
        _ => None,
    }
}

struct Backlog {
    items: VecDeque<(i64, AppEvent)>,
    /// Events held per buffer (see [`buffer_key`]).
    counts: HashMap<String, usize>,
    path: PathBuf,
    /// Queries the user closed: buffer key -> time of the last event they
    /// had seen. Anything newer opens the query again.
    closed: HashMap<String, i64>,
    /// Lines in the file; compacted when it grows past 2× the cap.
    file_lines: usize,
    /// The file, opened for appending on first use.
    file: Option<std::fs::File>,
}

impl Backlog {
    fn load(network: &str) -> Backlog {
        let path = backlog_path(network);
        let mut items = VecDeque::new();
        let mut file_lines = 0;
        if let Ok(f) = std::fs::File::open(&path) {
            for l in std::io::BufReader::new(f).lines().map_while(|l| l.ok()) {
                file_lines += 1;
                if let Ok(s) = serde_json::from_str::<Stored>(&l) {
                    items.push_back((s.ts, s.ev));
                }
            }
        }
        let mut b = Backlog {
            items: VecDeque::new(),
            counts: HashMap::new(),
            closed: std::fs::read_to_string(closed_path(&path))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            path,
            file_lines,
            file: None,
        };
        // Older cores stored CTCPs too: leave them out.
        for (ts, ev) in items.into_iter().filter(|(_, ev)| storable(ev)) {
            b.add(ts, ev);
        }
        b
    }

    /// Keep an event in memory, evicting the oldest one that can go.
    fn add(&mut self, ts: i64, ev: AppEvent) {
        *self.counts.entry(buffer_key(&ev)).or_default() += 1;
        self.items.push_back((ts, ev));
        while self.items.len() > BACKLOG_CAP {
            // The oldest event of a buffer holding more than its share;
            // when every buffer is within it, simply the oldest.
            let at = self
                .items
                .iter()
                .position(|(_, e)| {
                    self.counts.get(&buffer_key(e)).copied().unwrap_or(0) > BACKLOG_FLOOR
                })
                .unwrap_or(0);
            if let Some((_, gone)) = self.items.remove(at) {
                let k = buffer_key(&gone);
                if let Some(c) = self.counts.get_mut(&k) {
                    *c -= 1;
                    if *c == 0 {
                        self.counts.remove(&k);
                    }
                }
            }
        }
    }

    /// Is this an old line of a query the user closed?
    fn is_closed(&self, ts: i64, ev: &AppEvent) -> bool {
        !self.closed.is_empty() && self.closed.get(&buffer_key(ev)).is_some_and(|c| ts <= *c)
    }

    /// The user closed the query with `nick` (seen up to `upto`), or opened
    /// it again (`None`).
    fn set_closed(&mut self, nick: &str, upto: Option<i64>) {
        let key = nick.to_lowercase();
        let changed = match upto {
            Some(ts) if self.counts.contains_key(&key) => {
                let c = self.closed.entry(key).or_insert(i64::MIN);
                let newer = ts > *c;
                *c = ts.max(*c);
                newer
            }
            Some(_) => false, // nothing stored that could bring it back
            None => self.closed.remove(&key).is_some(),
        };
        if changed {
            self.save_closed();
        }
    }

    /// A message arrived just now: a query closed "up to" this very second
    /// (or later, if the clock was set back) must still open for it.
    fn reopen_for(&mut self, ts: i64, ev: &AppEvent) {
        if self.is_closed(ts, ev) {
            self.closed.insert(buffer_key(ev), ts - 1);
            self.save_closed();
        }
    }

    fn save_closed(&mut self) {
        // Once a query's lines are gone there is nothing to hide.
        let counts = &self.counts;
        self.closed.retain(|k, _| counts.contains_key(k));
        let path = closed_path(&self.path);
        let tmp = path.with_extension("json.tmp");
        let body = serde_json::to_string(&self.closed).unwrap_or_default();
        if let Err(e) =
            write_private(&tmp, body.as_bytes()).and_then(|()| std::fs::rename(&tmp, &path))
        {
            log::warn!("saving closed queries {}: {e}", path.display());
        }
    }

    /// People we have an open private conversation with, most recent last.
    fn queries(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (ts, ev) in self.items.iter().rev() {
            if self.is_closed(*ts, ev) {
                continue;
            }
            if let (AppEvent::Privmsg { .. }, Some(p)) = (ev, query_peer(ev)) {
                if !out.iter().any(|q| q.eq_ignore_ascii_case(p)) {
                    out.push(p.to_string());
                }
            }
        }
        out.reverse();
        out
    }

    /// What to replay to a client asking for `lines` per buffer: each
    /// buffer's newest events, in time order, without closed queries.
    fn replay(&self, lines: usize, revision: u32) -> Vec<&(i64, AppEvent)> {
        let mut per: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<&(i64, AppEvent)> = self
            .items
            .iter()
            .rev()
            .filter(|(ts, ev)| ev.min_revision() <= revision && !self.is_closed(*ts, ev))
            .filter(|(_, ev)| {
                let n = per.entry(buffer_key(ev)).or_default();
                *n += 1;
                *n <= lines
            })
            .collect();
        out.reverse();
        out
    }

    /// Already stored? (History fetched again after a core restart.)
    fn contains(&self, ts: i64, ev: &AppEvent) -> bool {
        let Ok(want) = serde_json::to_string(ev) else {
            return false;
        };
        self.items
            .iter()
            .rev()
            .take(1000)
            .filter(|(t, _)| *t == ts)
            .any(|(_, e)| serde_json::to_string(e).is_ok_and(|s| s == want))
    }

    fn push(&mut self, ts: i64, ev: AppEvent) {
        let rec = serde_json::to_string(&Stored { ts, ev: ev.clone() }).unwrap_or_default();
        self.add(ts, ev);
        if self.file_lines >= BACKLOG_CAP * 2 {
            self.rewrite();
            return;
        }
        if self.file.is_none() {
            if let Some(dir) = self.path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            self.file =
                platform::private_options(std::fs::OpenOptions::new().create(true).append(true))
                    .open(&self.path)
                    .ok();
        }
        match self.file.as_mut().map(|f| writeln!(f, "{rec}")) {
            Some(Ok(())) => self.file_lines += 1,
            Some(Err(e)) => {
                log::warn!("backlog {}: {e}", self.path.display());
                self.file = None;
            }
            None => {}
        }
    }

    fn rewrite(&mut self) {
        let tmp = self.path.with_extension("jsonl.tmp");
        let body: String = self
            .items
            .iter()
            .filter_map(|(ts, ev)| {
                serde_json::to_string(&Stored {
                    ts: *ts,
                    ev: ev.clone(),
                })
                .ok()
            })
            .map(|l| l + "\n")
            .collect();
        if write_private(&tmp, body.as_bytes()).is_ok() && std::fs::rename(&tmp, &self.path).is_ok()
        {
            self.file_lines = self.items.len();
            self.file = None; // reopen the new file
        }
    }
}

/// Events worth replaying to a client that attaches later. CTCPs aren't: a
/// VERSION request or PING reply means nothing hours later, and a stored
/// request would make its sender look like someone we have a query with.
fn storable(ev: &AppEvent) -> bool {
    ev.is_stored() && !ev.is_ctcp()
}

// =========================================================================
// The core actor
// =========================================================================

#[allow(clippy::large_enum_variant)]
enum Msg {
    Attach {
        id: u64,
        tx: ClientTx,
        backlog: u32,
        client: String,
        revision: u32,
    },
    Detach {
        id: u64,
    },
    Client {
        id: u64,
        msg: ToCore,
    },
    Irc(NetEvent),
    Shutdown,
}

/// The sending side of a client's connection, with how far it's behind.
#[derive(Clone)]
struct ClientTx {
    tx: mpsc::UnboundedSender<String>,
    queued: Arc<AtomicUsize>,
}

impl ClientTx {
    /// Queue a line; false if the client is gone or hopelessly behind.
    fn send(&self, l: String) -> bool {
        if self.queued.fetch_add(1, Ordering::Relaxed) >= CLIENT_QUEUE_CAP {
            return false;
        }
        self.tx.send(l).is_ok()
    }
}

struct Client {
    tx: ClientTx,
    /// Protocol revision the client understands.
    revision: u32,
}

struct Core {
    config: Config,
    irc: async_channel::Sender<NetCommand>,
    nets: HashMap<NetId, NetTrack>,
    backlogs: HashMap<NetId, Backlog>,
    clients: HashMap<u64, Client>,
    next_net: NetId,
    /// Lowercased names of networks a client removed while they were
    /// connected: kept running, but left out of the saved session.
    forgotten: HashSet<String>,
    /// Networks we marked away because no client is attached.
    auto_away: HashSet<NetId>,
    /// Mentions / private messages while detached (shown on attach).
    missed: Vec<Missed>,
    logger: ChatLogger,
    /// Networks with an ISON (keep-nick probe) in flight.
    ison_pending: HashSet<NetId>,
    /// Status probes (connected but not counted as attached clients).
    observers: HashSet<u64>,
    /// Networks where keep-nick watches the wanted nick with MONITOR.
    nick_monitored: HashSet<NetId>,
    /// Channels the user is in, per network, saved for a restart.
    rejoin: HashMap<NetId, Vec<String>>,
}

const MISSED_CAP: usize = 200;

impl Core {
    fn send_irc(&self, net: NetId, cmd: ClientCommand) {
        // Unbounded: never blocks the actor.
        let _ = self.irc.try_send((net, cmd));
    }

    fn broadcast(&mut self, except: Option<u64>, msg: &FromCore) {
        let need = match msg {
            FromCore::Event { ev, .. } | FromCore::Backlog { ev, .. } => ev.min_revision(),
            _ => 0,
        };
        let l = line(msg);
        // Clients older than revision 1 don't know Netsplit: they get the
        // quits it stands for.
        let as_quits: Vec<String> = match msg {
            FromCore::Event {
                net,
                ts,
                ev: AppEvent::Netsplit { servers, nicks },
            } => nicks
                .iter()
                .map(|n| {
                    line(&FromCore::Event {
                        net: *net,
                        ts: *ts,
                        ev: AppEvent::Quit {
                            who: n.clone(),
                            reason: Some(servers.clone()),
                        },
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        self.clients.retain(|id, c| {
            if Some(*id) == except {
                return true;
            }
            if c.revision < need {
                if c.revision == 0 && !as_quits.is_empty() {
                    return as_quits.iter().all(|q| c.tx.send(q.clone()));
                }
                return true;
            }
            let ok = c.tx.send(l.clone());
            if !ok {
                log::warn!("client {id} is not keeping up; dropping it");
            }
            ok
        });
    }

    fn save_session(&self) {
        // In id order, so networks keep their ids across a restart (clients
        // tell by them which buffers they can keep).
        let mut nets: Vec<&NetTrack> = self.nets.values().collect();
        nets.sort_by_key(|n| n.id);
        let active: Vec<SavedNet> = nets
            .into_iter()
            .filter_map(|n| {
                n.params
                    .as_ref()
                    .filter(|p| {
                        !self
                            .forgotten
                            .contains(&p.network.name.to_ascii_lowercase())
                    })
                    .map(|p| SavedNet {
                        params: p.clone(),
                        channels: self.rejoin.get(&n.id).cloned().unwrap_or_default(),
                    })
            })
            .collect();
        if let Ok(body) = serde_json::to_string_pretty(&active) {
            let p = session_path();
            let tmp = p.with_extension("json.tmp");
            if write_private(&tmp, body.as_bytes()).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }

    fn connect(&mut self, id: NetId, params: ConnectParams) {
        self.next_net = self.next_net.max(id + 1);
        self.forgotten
            .remove(&params.network.name.to_ascii_lowercase());
        let name = params.network.name.clone();
        let renamed = self
            .nets
            .get(&id)
            .is_some_and(|t| !t.name.eq_ignore_ascii_case(&name));
        let t = self.nets.entry(id).or_insert_with(|| NetTrack {
            id,
            ..NetTrack::default()
        });
        t.name = name.clone();
        if t.nick.is_empty() || renamed {
            t.nick = params.nick.clone();
        }
        t.params = Some(params.clone());
        if renamed || !self.backlogs.contains_key(&id) {
            self.backlogs.insert(id, Backlog::load(&name));
        }
        self.send_irc(id, ClientCommand::Connect(params));
        self.save_session();
    }

    fn record(&mut self, net: NetId, ts: i64, ev: &AppEvent) {
        if storable(ev) {
            if let Some(b) = self.backlogs.get_mut(&net) {
                b.reopen_for(ts, ev);
                b.push(ts, ev.clone());
            }
        }
    }

    /// Store history the server sent (CHATHISTORY / playback) under its own
    /// time, unless we have it already. Returns false for duplicates.
    fn record_history(&mut self, net: NetId, ts: i64, ev: &AppEvent) -> bool {
        if !storable(ev) {
            return true;
        }
        let Some(b) = self.backlogs.get_mut(&net) else {
            return true;
        };
        if b.contains(ts, ev) {
            return false;
        }
        b.push(ts, ev.clone());
        true
    }

    fn welcome(&self) -> Welcome {
        let mut nets: Vec<_> = self
            .nets
            .values()
            .map(|n| {
                let mut s = n.snapshot();
                s.queries = self
                    .backlogs
                    .get(&n.id)
                    .map(|b| b.queries())
                    .unwrap_or_default();
                s
            })
            .collect();
        nets.sort_by_key(|n| n.id);
        Welcome {
            protocol: PROTOCOL,
            core_version: version().to_string(),
            revision: REVISION,
            identity: self.config.identity.clone(),
            networks: self.config.networks.clone(),
            nets,
            missed: self.missed.clone(),
        }
    }

    fn away_message(&self, net: NetId) -> String {
        let name = self
            .nets
            .get(&net)
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let msg = match self.config.network(&name) {
            Some(n) => self.config.identity_for(n).away_message,
            None => self.config.identity.away_message.clone(),
        };
        if msg.trim().is_empty() {
            "Detached".into()
        } else {
            msg
        }
    }

    /// No client attached any more: mark connected networks away.
    fn set_detached_away(&mut self) {
        if !self.config.behavior.away_on_detach {
            return;
        }
        let ids: Vec<NetId> = self
            .nets
            .iter()
            .filter(|(id, t)| t.connected && !self.auto_away.contains(id))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let m = self.away_message(id);
            self.send_irc(id, ClientCommand::Raw(format!("AWAY :{m}")));
            self.auto_away.insert(id);
        }
    }

    fn clear_detached_away(&mut self) {
        for id in std::mem::take(&mut self.auto_away) {
            if self.nets.get(&id).is_some_and(|t| t.connected) {
                self.send_irc(id, ClientCommand::Raw("AWAY".into()));
            }
        }
    }

    /// The nick we want on `net` and the one we have, if they differ.
    fn nick_wanted(&self, net: NetId) -> Option<String> {
        let t = self.nets.get(&net).filter(|t| t.connected)?;
        let want = t.params.as_ref()?.nick.clone();
        (!want.is_empty() && !want.eq_ignore_ascii_case(&t.nick)).then_some(want)
    }

    /// Keep-nick via MONITOR where the server has it: watch the wanted nick
    /// and take it the moment it goes offline (ISON polling is the fallback).
    fn keep_nick_event(&mut self, net: NetId, ev: &AppEvent) {
        match ev {
            AppEvent::Disconnected { .. } => {
                self.nick_monitored.remove(&net);
                return;
            }
            AppEvent::Monitor {
                nick,
                online: false,
            } => {
                if self.nick_monitored.contains(&net)
                    && self
                        .nick_wanted(net)
                        .is_some_and(|w| w.eq_ignore_ascii_case(nick))
                {
                    self.send_irc(net, ClientCommand::Nick(nick.clone()));
                }
                return;
            }
            AppEvent::Registered { .. } | AppEvent::Isupport(_) | AppEvent::NickChange { .. } => {}
            _ => return,
        }
        if !self.config.behavior.keep_nick || self.nick_monitored.contains(&net) {
            return;
        }
        let has_monitor = self
            .nets
            .get(&net)
            .is_some_and(|t| t.info.isupport.monitor.is_some());
        if let (true, Some(want)) = (has_monitor, self.nick_wanted(net)) {
            self.nick_monitored.insert(net);
            self.send_irc(
                net,
                ClientCommand::Monitor {
                    add: vec![want],
                    remove: Vec::new(),
                },
            );
        }
    }

    /// Periodic: try to regain the configured nick (ISON first, so no
    /// "nick in use" noise). Networks watched with MONITOR are skipped.
    fn keep_nick_tick(&mut self) {
        if !self.config.behavior.keep_nick {
            return;
        }
        let want: Vec<(NetId, String)> = self
            .nets
            .iter()
            .filter(|(id, t)| t.connected && !self.nick_monitored.contains(id))
            .filter_map(|(id, t)| {
                t.params
                    .as_ref()
                    .map(|p| (*id, p.nick.clone(), t.nick.clone()))
            })
            .filter(|(_, want, have)| !want.is_empty() && !want.eq_ignore_ascii_case(have))
            .map(|(id, want, _)| (id, want))
            .collect();
        for (id, nick) in want {
            self.ison_pending.insert(id);
            self.send_irc(id, ClientCommand::Raw(format!("ISON {nick}")));
        }
    }

    fn on_attach(&mut self, id: u64, tx: ClientTx, backlog: u32, client: String, revision: u32) {
        let backlog = if client == "status" { 0 } else { backlog };
        log::info!("client {id} attached ({client}, revision {revision})");
        tx.send(line(&FromCore::Welcome(self.welcome())));
        let mut ids: Vec<NetId> = self.nets.keys().copied().collect();
        ids.sort();
        for net in ids {
            if let Some(b) = self.backlogs.get(&net) {
                for (ts, ev) in b.replay(backlog as usize, revision) {
                    tx.send(line(&FromCore::Backlog {
                        net,
                        ts: *ts,
                        ev: ev.clone(),
                    }));
                }
            }
        }
        tx.send(line(&FromCore::BacklogDone));
        // The backlog burst doesn't count against the client's lag budget.
        tx.queued.store(0, Ordering::Relaxed);
        if client == "status" {
            // A status probe, not a user: don't touch away state or missed.
            self.observers.insert(id);
            return;
        }
        self.clients.insert(id, Client { tx, revision });
        self.missed.clear();
        self.clear_detached_away();
    }

    fn on_client(&mut self, from: u64, msg: ToCore) {
        let ToCore::Cmd { net, cmd } = msg else {
            return;
        };
        match cmd {
            ClientCommand::CoreSync {
                identity,
                networks,
                behavior,
            } => {
                self.config.identity = identity;
                // A network the client removed stays connected for now, but
                // must not come back from the session after a core restart.
                // (Networks connected ad hoc were never in the list.)
                let removed: Vec<String> = self
                    .config
                    .networks
                    .iter()
                    .filter(|old| {
                        !networks
                            .iter()
                            .any(|n| n.name.eq_ignore_ascii_case(&old.name))
                    })
                    .map(|n| n.name.clone())
                    .collect();
                self.config.networks = networks;
                let config = &self.config;
                self.forgotten.retain(|f| {
                    !config
                        .networks
                        .iter()
                        .any(|n| n.name.eq_ignore_ascii_case(f))
                });
                if !removed.is_empty() {
                    self.forgotten
                        .extend(removed.iter().map(|n| n.to_ascii_lowercase()));
                    self.save_session();
                }
                if let Some(b) = behavior {
                    self.config.behavior = b;
                }
                if let Err(e) = save_config(&self.config) {
                    log::error!("saving config: {e}");
                }
            }
            ClientCommand::QueryClosed { nick, upto } => {
                if let Some(b) = self.backlogs.get_mut(&net) {
                    b.set_closed(&nick, upto.map(|ts| if ts > 0 { ts } else { now() }));
                }
            }
            ClientCommand::Connect(params) => self.connect(net, params),
            ClientCommand::Disconnect | ClientCommand::Quit(_) => {
                if let Some(t) = self.nets.get_mut(&net) {
                    t.params = None;
                }
                self.save_session();
                self.send_irc(net, cmd);
            }
            ClientCommand::Privmsg {
                ref target,
                ref text,
            }
            | ClientCommand::Notice {
                ref target,
                ref text,
            } => {
                // Other clients (and the backlog) should see what we said.
                let ctcp_reply = text.starts_with('\x01') && !text.starts_with("\x01ACTION ");
                if !ctcp_reply {
                    // Never store or relay "IDENTIFY <password>".
                    let shown =
                        automation::mask_secrets(target, text).unwrap_or_else(|| text.clone());
                    let me = self
                        .nets
                        .get(&net)
                        .map(|t| t.nick.clone())
                        .unwrap_or_default();
                    let ev = if matches!(cmd, ClientCommand::Notice { .. }) {
                        AppEvent::Notice {
                            from: me,
                            mask: String::new(),
                            target: target.clone(),
                            text: shown,
                        }
                    } else {
                        AppEvent::Privmsg {
                            from: me,
                            mask: String::new(),
                            target: target.clone(),
                            text: shown,
                        }
                    };
                    let ts = now();
                    self.record(net, ts, &ev);
                    let msg = FromCore::Event { net, ts, ev };
                    self.broadcast(Some(from), &msg);
                    // The sender learns the core's timestamp of its line (it
                    // keeps track of what each buffer shows, see
                    // `Buffer::note_core_ts`); older clients would print it twice.
                    if let Some(c) = self.clients.get(&from).filter(|c| c.revision >= 2) {
                        c.tx.send(line(&msg));
                    }
                }
                self.send_irc(net, cmd);
            }
            other => self.send_irc(net, other),
        }
    }

    fn on_irc(&mut self, net: NetId, ev: AppEvent) {
        // Connect commands like "/msg NickServ identify …" run in the core,
        // since no client may be attached.
        if let AppEvent::RunCommand(l) = &ev {
            if let Some(cmd) = parse_command(l) {
                self.send_irc(net, cmd);
            }
            return;
        }
        match &ev {
            AppEvent::CertTrusted { fingerprint, .. } => self.persist_pin(net, fingerprint),
            AppEvent::StsUpgrade { host, port, .. } => self.persist_sts(net, host, *port),
            _ => {}
        }
        // History from the server (CHATHISTORY, bouncer playback): store it
        // under its own time and pass it on, but don't react to it.
        if let AppEvent::Replay { ts, ev: inner } = &ev {
            if self.record_history(net, *ts, inner) {
                let ts = *ts;
                self.broadcast(None, &FromCore::Event { net, ts, ev });
            }
            return;
        }
        // Answer to our keep-nick ISON probe: take the nick if it's free.
        if let AppEvent::Numeric { code: 303, text } = &ev {
            if self.ison_pending.remove(&net) {
                let want = self
                    .nets
                    .get(&net)
                    .and_then(|t| t.params.as_ref())
                    .map(|p| p.nick.clone())
                    .unwrap_or_default();
                let online = text
                    .split_whitespace()
                    .any(|n| n.trim_start_matches(':').eq_ignore_ascii_case(&want));
                if !online && !want.is_empty() {
                    self.send_irc(net, ClientCommand::Nick(want));
                }
                return;
            }
        }
        if self.clients.is_empty() {
            self.auto_ctcp(net, &ev);
        }
        // Remember the channels we're in, for a restart.
        let chan_change = self.nets.get(&net).and_then(|t| match &ev {
            AppEvent::Join { who, channel, .. } if t.is_me(who) => Some((channel.clone(), true)),
            AppEvent::Part { who, channel, .. } | AppEvent::Kick { who, channel, .. }
                if t.is_me(who) =>
            {
                Some((channel.clone(), false))
            }
            _ => None,
        });
        if let Some(t) = self.nets.get_mut(&net) {
            t.apply(&ev);
        }
        self.keep_nick_event(net, &ev);
        if let Some((chan, joined)) = chan_change {
            if track_channel(self.rejoin.entry(net).or_default(), &chan, joined) {
                self.save_session();
            }
        }
        self.automate(net, &ev);
        let ts = now();
        self.record(net, ts, &ev);
        self.log(net, &ev);
        if self.clients.is_empty() {
            self.track_missed(net, ts, &ev);
        }
        if !matches!(ev, AppEvent::Script { .. } | AppEvent::ScriptCommand { .. }) {
            self.broadcast(None, &FromCore::Event { net, ts, ev });
        }
    }

    /// TOFU pinned a certificate: remember it in the core's config and the
    /// live session (the core runs without a client to do this for it).
    fn persist_pin(&mut self, net: NetId, fingerprint: &str) {
        let Some(t) = self.nets.get_mut(&net) else {
            return;
        };
        let fp = crate::irc::tls::pretty_fp(fingerprint);
        let unpinned = |pins: &[String]| {
            pins.iter()
                .all(|f| crate::irc::tls::normalize_fp(f).is_empty())
        };
        if let Some(p) = t.params.as_mut() {
            if unpinned(&p.network.tls_fingerprints) {
                p.network.tls_fingerprints = vec![fp.clone()];
            }
        }
        let name = t.name.clone();
        if let Some(n) = self.config.network_mut(&name) {
            if unpinned(&n.tls_fingerprints) {
                n.tls_fingerprints = vec![fp];
                if let Err(e) = save_config(&self.config) {
                    log::error!("saving config: {e}");
                }
            }
        }
        self.save_session();
    }

    /// A TLS connection confirmed an STS policy: use TLS for this server
    /// from now on.
    fn persist_sts(&mut self, net: NetId, host: &str, port: u16) {
        let Some(t) = self.nets.get_mut(&net) else {
            return;
        };
        let upgrade = |servers: &mut Vec<crate::config::ServerAddr>| {
            for s in servers
                .iter_mut()
                .filter(|s| s.host.eq_ignore_ascii_case(host))
            {
                s.tls = true;
                s.port = port;
            }
        };
        if let Some(p) = t.params.as_mut() {
            upgrade(&mut p.network.servers);
        }
        let name = t.name.clone();
        if let Some(n) = self.config.network_mut(&name) {
            upgrade(&mut n.servers);
            if let Err(e) = save_config(&self.config) {
                log::error!("saving config: {e}");
            }
        }
        self.save_session();
    }

    /// Server-side automation: auto-op list, away after (re)connect while detached.
    fn automate(&mut self, net: NetId, ev: &AppEvent) {
        let Some(t) = self.nets.get(&net) else { return };
        match ev {
            AppEvent::Join { who, channel, mask } if !who.eq_ignore_ascii_case(&t.nick) => {
                let Some(netcfg) = self.config.network(&t.name) else {
                    return;
                };
                let account = t.info.account(who);
                if let Some(m) = automation::auto_mode_for_acct(netcfg, channel, who, mask, account)
                {
                    if automation::can_set(&t.my_prefix(channel), m) {
                        self.send_irc(
                            net,
                            ClientCommand::Raw(format!("MODE {channel} +{m} {who}")),
                        );
                    }
                }
            }
            AppEvent::Registered { .. } if self.clients.is_empty() => {
                self.auto_away.remove(&net);
                self.set_detached_away();
            }
            AppEvent::Disconnected { .. } => {
                self.auto_away.remove(&net);
            }
            _ => {}
        }
    }

    fn log(&mut self, net: NetId, ev: &AppEvent) {
        let Some(t) = self.nets.get(&net) else { return };
        if !self.config.logging_enabled_for(&t.name) {
            return;
        }
        if let Some((buffer, text)) = automation::log_line(ev, &t.nick) {
            let name = t.name.clone();
            self.logger.log(&name, &buffer, &text);
        }
    }

    fn track_missed(&mut self, net: NetId, ts: i64, ev: &AppEvent) {
        let Some(t) = self.nets.get(&net) else { return };
        let AppEvent::Privmsg {
            from,
            mask,
            target,
            text,
        } = ev
        else {
            return;
        };
        if text.starts_with('\x01') && !text.starts_with("\x01ACTION") {
            return;
        }
        let bh = self.config.behavior_for(&t.name);
        if from.eq_ignore_ascii_case(&t.nick)
            || automation::is_ignored_acct(&bh, from, mask, t.info.account(from))
        {
            return;
        }
        let chan = t.info.isupport.target_channel(target);
        let private = chan.is_none();
        if private || automation::is_highlight(&bh, &t.nick, from, text) {
            let text = text
                .trim_start_matches("\x01ACTION ")
                .trim_end_matches('\x01')
                .to_string();
            self.missed.push(Missed {
                net,
                network: t.name.clone(),
                buffer: chan.unwrap_or(from).to_string(),
                from: from.clone(),
                text,
                ts,
            });
            if self.missed.len() > MISSED_CAP {
                self.missed.remove(0);
            }
        }
    }

    /// Answer basic CTCP queries while no client is attached.
    fn auto_ctcp(&self, net: NetId, ev: &AppEvent) {
        let AppEvent::Privmsg {
            from, text, target, ..
        } = ev
        else {
            return;
        };
        // Channel-wide CTCPs are not answered (amplification).
        let isup = self.nets.get(&net).map(|t| &t.info.isupport);
        if crate::irc::is_channel(target)
            || isup.is_some_and(|i| i.target_channel(target).is_some())
        {
            return;
        }
        let Some(body) = text
            .strip_prefix('\x01')
            .map(|t| t.trim_end_matches('\x01'))
        else {
            return;
        };
        let (cmd, rest) = body.split_once(' ').unwrap_or((body, ""));
        let Some(reply) =
            crate::irc::ctcp::reply(cmd, rest, &self.config.behavior.ctcp_version_reply)
        else {
            return;
        };
        if self.config.behavior.reply_to_ctcp {
            self.send_irc(
                net,
                ClientCommand::Notice {
                    target: from.clone(),
                    text: format!("\x01{reply}\x01"),
                },
            );
        }
    }
}

/// Minimal `/command` parser for connect commands run by the core.
fn parse_command(line: &str) -> Option<ClientCommand> {
    let line = line.trim().trim_start_matches('/');
    let (cmd, args) = line.split_once(' ').unwrap_or((line, ""));
    let args = args.trim();
    let two = || {
        args.split_once(' ')
            .map(|(a, b)| (a.to_string(), b.to_string()))
    };
    Some(match cmd.to_ascii_lowercase().as_str() {
        "" => return None,
        "msg" | "privmsg" | "query" => {
            let (target, text) = two()?;
            ClientCommand::Privmsg { target, text }
        }
        "notice" => {
            let (target, text) = two()?;
            ClientCommand::Notice { target, text }
        }
        "join" | "j" => ClientCommand::Join(args.to_string()),
        "nick" => ClientCommand::Nick(args.to_string()),
        "raw" | "quote" => ClientCommand::Raw(args.to_string()),
        "away" => ClientCommand::Raw(if args.is_empty() {
            "AWAY".into()
        } else {
            format!("AWAY :{args}")
        }),
        "ns" => ClientCommand::Privmsg {
            target: "NickServ".into(),
            text: args.to_string(),
        },
        "cs" => ClientCommand::Privmsg {
            target: "ChanServ".into(),
            text: args.to_string(),
        },
        other => ClientCommand::Raw(
            format!("{} {args}", other.to_ascii_uppercase())
                .trim()
                .to_string(),
        ),
    })
}

// =========================================================================
// serve / attach / status / install
// =========================================================================

/// Run the daemon until SIGTERM/SIGINT.
pub async fn serve() -> Result<()> {
    ensure_private_dir(&data_dir())?;
    let mut listener = super::ipc::Listener::bind().await?;

    let mut config = Config::load_from(&config_path());
    private_config(&config_path());
    // The core never runs scripts or a GUI; keep only what it uses honest.
    config.core.enabled = false;

    let (irc_tx, irc_rx) = async_channel::unbounded::<NetCommand>();
    let (ev_tx, ev_rx) = async_channel::unbounded::<NetEvent>();
    tokio::spawn(crate::irc::client::run(
        irc_rx,
        ev_tx,
        config.identd.clone(),
    ));

    let (actor_tx, mut actor_rx) = mpsc::unbounded_channel::<Msg>();
    {
        let actor_tx = actor_tx.clone();
        tokio::spawn(async move {
            while let Ok(e) = ev_rx.recv().await {
                if actor_tx.send(Msg::Irc(e)).is_err() {
                    break;
                }
            }
        });
    }
    {
        let actor_tx = actor_tx.clone();
        tokio::spawn(async move {
            if shutdown_signal().await {
                let _ = actor_tx.send(Msg::Shutdown);
            }
        });
    }

    let mut log_cfg = config.logging.clone();
    log_cfg.enabled = true; // gated per network in Core::log
    let mut core = Core {
        logger: ChatLogger::new(&log_cfg),
        config,
        irc: irc_tx,
        nets: HashMap::new(),
        backlogs: HashMap::new(),
        clients: HashMap::new(),
        next_net: 1,
        forgotten: HashSet::new(),
        auto_away: HashSet::new(),
        missed: Vec::new(),
        ison_pending: HashSet::new(),
        observers: HashSet::new(),
        rejoin: HashMap::new(),
        nick_monitored: HashSet::new(),
    };

    // Restore the networks that were connected when the core last stopped,
    // plus networks marked "connect on startup".
    let mut restore: Vec<SavedNet> = std::fs::read_to_string(session_path())
        .map(|s| load_session(&s))
        .unwrap_or_default();
    for n in core.config.networks.iter().filter(|n| n.autoconnect) {
        if !restore
            .iter()
            .any(|s| s.params.network.name.eq_ignore_ascii_case(&n.name))
        {
            restore.push(SavedNet {
                params: ConnectParams::new(&core.config, n),
                channels: Vec::new(),
            });
        }
    }
    for SavedNet {
        params: mut p,
        channels,
    } in restore
    {
        // Pick up edits made to the network since it was saved.
        if let Some(n) = core.config.network(&p.network.name) {
            let idx = p.server_index;
            p = ConnectParams::new(&core.config, n);
            p.server_index = idx.min(n.servers.len().saturating_sub(1));
        }
        // Channels joined by hand come back too (autojoin ones already do).
        for c in &channels {
            if !p.network.autojoin.iter().any(|a| {
                a.split_whitespace()
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(c))
            }) {
                p.network.autojoin.push(c.clone());
            }
        }
        let id = core.next_net;
        log::info!("restoring {} as net {id}", p.network.name);
        core.rejoin.insert(id, channels);
        core.connect(id, p);
    }
    log::info!(
        "zchat-core {} listening on {}",
        version(),
        listener.describe()
    );

    let mut next_client: u64 = 1;
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(90));
    loop {
        tokio::select! {
            _ = tick.tick() => core.keep_nick_tick(),
            accepted = listener.accept() => {
                let stream = match accepted {
                    Ok(s) => s,
                    Err(e) => {
                        log::warn!("accept: {e}");
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let id = next_client;
                next_client += 1;
                tokio::spawn(client_task(id, stream, actor_tx.clone()));
            }
            msg = actor_rx.recv() => match msg {
                Some(Msg::Attach { id, tx, backlog, client, revision }) => core.on_attach(id, tx, backlog, client, revision),
                Some(Msg::Detach { id }) => {
                    if core.observers.remove(&id) {
                        continue;
                    }
                    core.clients.remove(&id);
                    log::info!("client {id} detached");
                    if core.clients.is_empty() {
                        core.set_detached_away();
                    }
                }
                Some(Msg::Client { id, msg }) => core.on_client(id, msg),
                Some(Msg::Irc((net, ev))) => core.on_irc(net, ev),
                Some(Msg::Shutdown) | None => break,
            }
        }
    }

    log::info!("shutting down");
    for (id, t) in &core.nets {
        if t.connected {
            core.send_irc(
                *id,
                ClientCommand::Quit(Some(core.config.identity.quit_message.clone())),
            );
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    drop(listener); // removes the socket file
    Ok(())
}

/// SIGTERM/SIGINT. `false` if no handler could be installed.
async fn shutdown_signal() -> bool {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        return false;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    true
}

async fn client_task<S: super::ipc::Conn>(id: u64, stream: S, actor: mpsc::UnboundedSender<Msg>) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<String>();
    let tx = ClientTx {
        tx: raw_tx,
        queued: Arc::new(AtomicUsize::new(0)),
    };
    let queued = tx.queued.clone();
    let writer = tokio::spawn(async move {
        while let Some(l) = rx.recv().await {
            // Decrement, never below 0 (the count is reset after the backlog).
            let mut cur = queued.load(Ordering::Relaxed);
            while cur > 0 {
                match queued.compare_exchange_weak(
                    cur,
                    cur - 1,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(now) => cur = now,
                }
            }
            if write.write_all(l.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut attached = false;
    while let Ok(Some(l)) =
        super::proto::read_line(&mut reader, &mut buf, super::proto::MAX_TO_CORE).await
    {
        let msg: ToCore = match serde_json::from_str(&l) {
            Ok(m) => m,
            Err(e) => {
                let _ = tx.send(line(&FromCore::Error {
                    message: format!("bad message: {e}"),
                }));
                continue;
            }
        };
        match msg {
            ToCore::Hello {
                protocol,
                client,
                backlog,
                revision,
            } if !attached => {
                if protocol != PROTOCOL {
                    let _ = tx.send(line(&FromCore::Error {
                        message: format!("protocol mismatch: client {protocol}, core {PROTOCOL} — update zchat-core (Set up core again)"),
                    }));
                    break;
                }
                attached = true;
                let _ = actor.send(Msg::Attach {
                    id,
                    tx: tx.clone(),
                    backlog,
                    client,
                    revision,
                });
            }
            _ if !attached => {
                let _ = tx.send(line(&FromCore::Error {
                    message: "say Hello first".into(),
                }));
            }
            msg => {
                let _ = actor.send(Msg::Client { id, msg });
            }
        }
    }
    let _ = actor.send(Msg::Detach { id });
    drop(tx);
    let _ = writer.await;
}

/// Bridge stdin/stdout to the daemon's socket (what clients run over SSH).
/// Starts the core (service manager, else detached) if it isn't running yet.
pub async fn attach() -> Result<()> {
    let stream = match super::ipc::connect().await {
        Ok(s) => s,
        Err(_) => {
            let _ = tokio::task::spawn_blocking(super::service::start).await;
            let mut found = None;
            for _ in 0..30 {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                if let Ok(s) = super::ipc::connect().await {
                    found = Some(s);
                    break;
                }
            }
            match found {
                Some(s) => s,
                None => {
                    let msg = FromCore::Error {
                        message: "zchat-core is not running on the server — use “Set up core on server…” in zchat, or run `zchat-core install` there".into(),
                    };
                    print!("{}", line(&msg));
                    std::process::exit(2);
                }
            }
        }
    };
    let (mut r, mut w) = tokio::io::split(stream);
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    // Client -> core until the client hangs up, then half-close so the
    // core finishes sending and closes its side.
    let up = async move {
        let _ = tokio::io::copy(&mut stdin, &mut w).await;
        let _ = w.shutdown().await;
        std::future::pending::<()>().await;
    };
    let down = async move {
        let _ = tokio::io::copy(&mut r, &mut stdout).await;
        let _ = stdout.flush().await;
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
    Ok(())
}

/// Print a one-line summary of the running core.
pub async fn status() -> Result<()> {
    let stream = super::ipc::connect()
        .await
        .map_err(|_| anyhow!("not running"))?;
    let (r, mut w) = tokio::io::split(stream);
    w.write_all(
        line(&ToCore::Hello {
            protocol: PROTOCOL,
            client: "status".into(),
            backlog: 0,
            revision: REVISION,
        })
        .as_bytes(),
    )
    .await?;
    let mut lines = BufReader::new(r).lines();
    while let Some(l) = lines.next_line().await? {
        match serde_json::from_str::<FromCore>(&l)? {
            FromCore::Welcome(w) => {
                let up = w.nets.iter().filter(|n| n.connected).count();
                println!(
                    "zchat-core {} running — {} network(s) connected, {} configured",
                    w.core_version,
                    up,
                    w.networks.len()
                );
                for n in &w.nets {
                    println!(
                        "  {} {} as {} ({} channels)",
                        if n.connected { "●" } else { "○" },
                        n.name,
                        n.nick,
                        n.channels.len()
                    );
                }
                return Ok(());
            }
            FromCore::Error { message } => bail!(message),
            _ => {}
        }
    }
    bail!("no answer from core")
}

/// Replace the core's identity + network list with the ones in the zchat
/// config read from stdin (used by the client's setup).
pub fn import_config() -> Result<()> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
    let incoming: Config = toml::from_str(&text).context("parsing config from stdin")?;
    let path = config_path();
    let mut cfg = Config::load_from(&path);
    cfg.identity = incoming.identity;
    cfg.networks = incoming.networks;
    cfg.behavior = incoming.behavior;
    save_config(&cfg)?;
    println!(
        "imported {} network(s) into {}",
        cfg.networks.len(),
        path.display()
    );
    Ok(())
}

/// Install + (re)start the per-user service (see [`super::service`]).
pub fn install() -> Result<()> {
    super::service::install()
}

#[cfg(test)]
mod tests {
    #[test]
    fn session_keeps_joined_channels_and_reads_old_format() {
        let mut list = vec!["#a".to_string()];
        assert!(track_channel(&mut list, "#B", true));
        assert!(!track_channel(&mut list, "#b", true));
        assert!(track_channel(&mut list, "#A", false));
        assert_eq!(list, vec!["#B".to_string()]);
        let p = serde_json::to_value(vec![SavedNet {
            params: ConnectParams::new(&Config::default(), &Config::default().networks[0]),
            channels: list,
        }])
        .unwrap();
        let back = load_session(&p.to_string());
        assert_eq!(back[0].channels, vec!["#B".to_string()]);
        let old = serde_json::to_string(&vec![back[0].params.clone()]).unwrap();
        let back = load_session(&old);
        assert_eq!(back.len(), 1);
        assert!(back[0].channels.is_empty());
    }

    use super::*;

    #[test]
    fn parses_connect_commands() {
        assert!(
            matches!(parse_command("/msg NickServ identify pw"), Some(ClientCommand::Privmsg { target, text }) if target == "NickServ" && text == "identify pw")
        );
        assert!(
            matches!(parse_command("join #a,#b"), Some(ClientCommand::Join(c)) if c == "#a,#b")
        );
        assert!(
            matches!(parse_command("/mode me +x"), Some(ClientCommand::Raw(l)) if l == "MODE me +x")
        );
        assert!(parse_command("/msg nobody").is_none());
    }

    #[test]
    fn config_and_state_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("zchat-permtest-{}", std::process::id()));
        let cfg_path = dir.join("cfg").join("config.toml");
        Config::default().save_to(&cfg_path).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&cfg_path), 0o600);
        assert_eq!(mode(cfg_path.parent().unwrap()), 0o700);
        let f = dir.join("x.json");
        std::fs::write(&f, "old").unwrap();
        write_private(&f, b"new").unwrap();
        assert_eq!(mode(&f), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pm(from: &str, to: &str, text: &str, own: bool) -> AppEvent {
        AppEvent::Privmsg {
            from: from.into(),
            mask: if own {
                String::new()
            } else {
                format!("{from}!u@h")
            },
            target: to.into(),
            text: text.into(),
        }
    }

    fn mem_backlog() -> Backlog {
        Backlog {
            items: VecDeque::new(),
            counts: HashMap::new(),
            closed: HashMap::new(),
            path: PathBuf::new(),
            file_lines: 0,
            file: None,
        }
    }

    #[test]
    fn buffers_are_keyed_by_channel_or_peer() {
        assert_eq!(buffer_key(&pm("Bob", "#Rust", "x", false)), "#rust");
        assert_eq!(buffer_key(&pm("Alice", "me", "x", false)), "alice");
        assert_eq!(buffer_key(&pm("me", "Alice", "x", true)), "alice");
        // A STATUSMSG line belongs to its channel, not the sender's query.
        assert_eq!(buffer_key(&pm("Bob", "@#Rust", "x", false)), "#rust");
        assert_eq!(query_peer(&pm("Bob", "@#Rust", "x", false)), None);
        assert_eq!(
            buffer_key(&AppEvent::Quit {
                who: "a".into(),
                reason: None
            }),
            ""
        );
    }

    #[test]
    fn a_busy_channel_cannot_push_out_a_query() {
        let mut b = mem_backlog();
        b.add(1, pm("alice", "me", "old pm", false));
        b.add(2, pm("me", "alice", "my line", true));
        for i in 0..(BACKLOG_CAP + 500) {
            b.add(
                10 + i as i64,
                pm("chatter", "#busy", &format!("c{i}"), false),
            );
        }
        assert_eq!(b.items.len(), BACKLOG_CAP);
        assert_eq!(b.queries(), ["alice"]);
        let replay = b.replay(1000, 1);
        let texts: Vec<_> = replay
            .iter()
            .filter_map(|(_, e)| match e {
                AppEvent::Privmsg { text, target, .. } if !target.starts_with('#') => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["old pm", "my line"]);
        // Per buffer: the channel is cut to what was asked, in time order.
        let chan: Vec<_> = replay.iter().filter(|(t, _)| *t >= 10).collect();
        assert_eq!(chan.len(), 1000);
        assert!(replay.windows(2).all(|w| w[0].0 <= w[1].0));
        assert_eq!(b.replay(10, 1).len(), 12);
    }

    #[test]
    fn ctcps_are_not_kept_and_make_no_query() {
        assert!(!storable(&pm("bob", "me", "\x01VERSION\x01", false)));
        assert!(!storable(&pm(
            "bob",
            "me",
            "\x01DCC SEND a 1 2 3\x01",
            false
        )));
        let reply = AppEvent::Notice {
            from: "bob".into(),
            mask: "bob!b@h".into(),
            target: "me".into(),
            text: "\x01VERSION irssi\x01".into(),
        };
        assert!(!storable(&reply));
        assert!(storable(&pm("bob", "me", "\x01ACTION waves\x01", false)));
        assert!(storable(&pm("bob", "me", "hi", false)));
    }

    #[test]
    fn closed_queries_stay_closed_until_something_new() {
        let dir = std::env::temp_dir().join(format!("zchat-closedtest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut b = mem_backlog();
        b.path = dir.join("net.jsonl");
        b.add(10, pm("Alice", "me", "old", false));
        b.add(11, pm("me", "alice", "mine", true));
        b.add(12, pm("bob", "me", "hi", false));
        b.add(12, pm("alice", "#chan", "in a channel", false));
        b.set_closed("ALICE", Some(12));
        b.set_closed("nobody", Some(12));
        assert_eq!(b.queries(), ["bob"]);
        assert_eq!(b.replay(100, 4).len(), 2, "bob's and the channel's line");
        // On disk, for the next start of the core.
        let saved: HashMap<String, i64> =
            serde_json::from_str(&std::fs::read_to_string(closed_path(&b.path)).unwrap()).unwrap();
        assert_eq!(saved, HashMap::from([("alice".to_string(), 12)]));
        // A new message in the very second it was closed opens it again,
        // without the old lines.
        let new = pm("alice", "me", "new", false);
        b.reopen_for(12, &new);
        b.add(12, new);
        assert_eq!(b.queries(), ["bob", "alice"]);
        assert_eq!(b.replay(100, 4).len(), 3);
        // Opened again by the user: everything is back.
        b.set_closed("alice", None);
        assert_eq!(b.replay(100, 4).len(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_query_over_its_share_gives_way() {
        let mut b = mem_backlog();
        for i in 0..(BACKLOG_CAP + 100) {
            b.add(i as i64, pm("alice", "me", &format!("p{i}"), false));
        }
        assert_eq!(b.items.len(), BACKLOG_CAP);
        assert!(matches!(&b.items[0].1, AppEvent::Privmsg { text, .. } if text == "p100"));
    }

    #[test]
    fn backlog_names_are_safe() {
        let p = backlog_path("../../etc/Libera.Chat");
        assert_eq!(p.parent().unwrap(), data_dir().join("backlog"));
    }
}
