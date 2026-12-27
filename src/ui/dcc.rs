//! DCC in the desktop client: offers from others, `/dcc` commands, chat
//! buffers (`=nick`) and the File Transfers window. The connections run
//! in [`crate::dcc::engine`]; this keeps track of what each one is and
//! says what happens.
//!
//! Also in bouncer mode, DCC runs here: the CTCP offers go over IRC
//! through the core, the data straight between the two clients.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use adw::prelude::*;
use gtk::{gio, glib};

use super::window::{
    ensure_buffer, fold, notify, print, same_name, send_to, switch_to, sys, sys_err, BufKind, Part,
    Shared, STATUS,
};
use crate::config::DccPassive;
use crate::dcc::engine::{Cmd, Event, Id, Job};
use crate::dcc::proto::{self, human_size, ParseError, Request};
use crate::event::{ClientCommand, NetId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Dir {
    Recv,
    Send,
    Chat,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Status {
    /// Offered to us; waiting for the user.
    Offered,
    /// We asked to resume from this position; waiting for ACCEPT.
    Resuming(u64),
    /// We offered (or accepted passively); waiting for the other side.
    Waiting,
    Active,
    Done,
    Failed(String),
    Cancelled,
}

impl Status {
    fn finished(&self) -> bool {
        matches!(self, Status::Done | Status::Failed(_) | Status::Cancelled)
    }
}

pub(super) struct Transfer {
    pub id: Id,
    pub net: NetId,
    pub nick: String,
    pub dir: Dir,
    /// The file name as it goes over IRC.
    pub name: String,
    pub path: Option<PathBuf>,
    pub size: Option<u64>,
    pub done: u64,
    pub rate: f64,
    pub status: Status,
    /// Where to connect (their offer).
    pub addr: Option<IpAddr>,
    /// The port in the offer: theirs for an offer to us, ours for one we made.
    pub port: u16,
    /// Passive DCC: the side that made the offer doesn't listen.
    pub token: Option<String>,
    pub offset: u64,
}

impl Transfer {
    fn passive(&self) -> bool {
        self.port == 0 && self.token.is_some()
    }

    fn what(&self) -> String {
        match self.dir {
            Dir::Chat => format!("chat with {}", self.nick),
            Dir::Recv => format!("{} from {}", self.name, self.nick),
            Dir::Send => format!("{} to {}", self.name, self.nick),
        }
    }
}

pub(super) struct DccState {
    tx: async_channel::Sender<Cmd>,
    next: Id,
    pub list: BTreeMap<Id, Transfer>,
    window: Option<WindowHandle>,
}

/// Offers to us kept at most (older unanswered ones are forgotten).
const MAX_OFFERS: usize = 30;

impl DccState {
    pub fn new(tx: async_channel::Sender<Cmd>) -> DccState {
        DccState {
            tx,
            next: 1,
            list: BTreeMap::new(),
            window: None,
        }
    }

    fn add(&mut self, t: Transfer) -> Id {
        let offers: Vec<Id> = self
            .list
            .values()
            .filter(|t| t.status == Status::Offered)
            .map(|t| t.id)
            .collect();
        if offers.len() >= MAX_OFFERS {
            self.list.remove(&offers[0]);
        }
        let id = t.id;
        self.list.insert(id, t);
        id
    }

    fn new_id(&mut self) -> Id {
        let id = self.next;
        self.next += 1;
        id
    }
}

fn engine(state: &Shared, cmd: Cmd) {
    let tx = state.borrow().dcc.tx.clone();
    let _ = tx.send_blocking(cmd);
}

/// Start the engine and the event pump (called once, from `build`).
pub(super) fn spawn(
    cfg: &crate::config::Dcc,
) -> (async_channel::Sender<Cmd>, async_channel::Receiver<Event>) {
    let secs = cfg.timeout_secs.clamp(10, 3600);
    crate::dcc::engine::spawn(crate::dcc::engine::Timeouts {
        accept: std::time::Duration::from_secs(secs),
        ..Default::default()
    })
}

pub(super) fn pump(state: &Shared, rx: async_channel::Receiver<Event>) {
    let state = state.clone();
    glib::spawn_future_local(async move {
        while let Ok(ev) = rx.recv().await {
            handle(&state, ev);
        }
    });
}

/// Tell the user, in the status buffer and where they are (if that's on
/// the same network).
fn say(state: &Shared, net: NetId, text: &str) {
    sys(state, net, STATUS, text);
    let (cur_net, cur) = {
        let st = state.borrow();
        let c = st.cur().map(|b| (b.net, b.name.clone()));
        c.unwrap_or((0, STATUS.into()))
    };
    if cur_net == net && cur != STATUS {
        sys(state, net, &cur, text);
    }
}

fn err(state: &Shared, net: NetId, text: &str) {
    sys_err(state, net, STATUS, text);
    let (cur_net, cur) = {
        let st = state.borrow();
        let c = st.cur().map(|b| (b.net, b.name.clone()));
        c.unwrap_or((0, STATUS.into()))
    };
    if cur_net == net && cur != STATUS {
        sys_err(state, net, &cur, text);
    }
}

fn ctcp(state: &Shared, net: NetId, nick: &str, body: &str) {
    send_to(
        state,
        net,
        ClientCommand::Privmsg {
            target: nick.to_string(),
            text: format!("\x01{body}\x01"),
        },
    );
}

// =========================================================================
// Our address
// =========================================================================

/// The address to offer, and whether others on the internet can reach it.
fn own_ip(state: &Shared, net: NetId) -> Result<(IpAddr, bool), String> {
    let (cfg_ip, host, remote) = {
        let st = state.borrow();
        let me = fold(net, &st.nick(net));
        let host = st
            .nets
            .get(&net)
            .and_then(|n| n.hosts.get(&me))
            .and_then(|uh| uh.rsplit_once('@').map(|(_, h)| h.to_string()));
        (st.config.dcc.ip.trim().to_string(), host, st.remote)
    };
    if !cfg_ip.is_empty() {
        if let Ok(ip) = cfg_ip.parse::<IpAddr>() {
            return Ok((ip, !proto::is_private(ip)));
        }
        use std::net::ToSocketAddrs;
        let ip = (cfg_ip.as_str(), 0)
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.find(|a| a.is_ipv4()).or_else(|| a.next()))
            .map(|a| a.ip())
            .ok_or_else(|| format!("can't resolve the DCC address {cfg_ip} (Preferences → Behavior → File Transfers)"))?;
        return Ok((ip, !proto::is_private(ip)));
    }
    // The address the IRC server sees, unless it is cloaked. In bouncer
    // mode that is the core's machine, not this one.
    if !remote {
        if let Some(ip) = host.and_then(|h| h.parse::<IpAddr>().ok()) {
            if !proto::is_private(ip) {
                return Ok((ip, true));
            }
        }
    }
    // The address of the interface the default route goes out of (no
    // packet is sent).
    let local = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").map(|_| s))
        .and_then(|s| s.local_addr())
        .map(|a| a.ip())
        .map_err(|e| format!("can't find this machine's address: {e}"))?;
    Ok((local, !proto::is_private(local)))
}

/// Offer passively? (Then the other side listens.)
fn want_passive(state: &Shared, public: bool) -> bool {
    match state.borrow().config.dcc.passive {
        DccPassive::Always => true,
        DccPassive::Never => false,
        DccPassive::Auto => !public,
    }
}

fn ports(state: &Shared) -> (u16, u16) {
    let c = &state.borrow().config.dcc;
    (c.port_min, c.port_max)
}

/// We have to listen for someone on the internet: warn if they can't reach us.
fn warn_private(state: &Shared, net: NetId, ip: IpAddr, public: bool) {
    if !public {
        say(
            state,
            net,
            &format!(
                "DCC: offering {ip}, a private address — this only works on the same network, \
                 unless you set your public address and forward the DCC ports (Preferences → Behavior → File Transfers)."
            ),
        );
    }
}

// =========================================================================
// Offers from others
// =========================================================================

/// An incoming `DCC …` CTCP (`args`: what follows "DCC ") from `from`.
pub(super) fn incoming(state: &Shared, net: NetId, from: &str, args: &str) {
    let req = match proto::parse(args) {
        Ok(r) => r,
        Err(ParseError::Unsupported(kind)) => {
            return say(
                state,
                net,
                &format!("{from} sent a DCC {kind} request, which zchat doesn't support"),
            );
        }
        Err(ParseError::Malformed) => {
            return say(state, net, &format!("{from} sent a malformed DCC request"));
        }
    };
    match req {
        Request::Send {
            name,
            addr,
            port,
            size,
            token,
        } => {
            // The answer to a passive offer of ours: they listen now.
            if port != 0 {
                if let Some(id) = find(state, |t| {
                    t.net == net
                        && t.dir == Dir::Send
                        && t.status == Status::Waiting
                        && t.passive()
                        && t.token.is_some()
                        && t.token == token
                        && same_name(net, &t.nick, from)
                }) {
                    return connect_to(state, id, addr, port);
                }
            }
            let id = {
                let mut st = state.borrow_mut();
                let id = st.dcc.new_id();
                st.dcc.add(Transfer {
                    id,
                    net,
                    nick: from.to_string(),
                    dir: Dir::Recv,
                    name: name.clone(),
                    path: None,
                    size,
                    done: 0,
                    rate: 0.0,
                    status: Status::Offered,
                    addr: Some(addr),
                    port,
                    token,
                    offset: 0,
                })
            };
            let sz = size
                .map(|s| format!(" ({})", human_size(s)))
                .unwrap_or_default();
            let auto = {
                let st = state.borrow();
                let c = &st.config.dcc;
                c.auto_accept
                    && (c.auto_accept_nicks.is_empty()
                        || c.auto_accept_nicks.iter().any(|n| same_name(net, n, from)))
            };
            refresh(state);
            if auto {
                say(
                    state,
                    net,
                    &format!("{from} sends {name}{sz} via DCC (accepted automatically)"),
                );
                accept(state, id);
                return;
            }
            say(
                state,
                net,
                &format!(
                    "{from} offers a file via DCC: {name}{sz} — /dcc get {from} to accept, \
                     /dcc close {id} to refuse (or Main menu → File Transfers)"
                ),
            );
            offer_notify(state, net, from, &format!("{from} offers {name}{sz}"));
        }
        Request::Chat { addr, port, token } => {
            if port != 0 {
                if let Some(id) = find(state, |t| {
                    t.net == net
                        && t.dir == Dir::Chat
                        && t.status == Status::Waiting
                        && t.passive()
                        && t.token.is_some()
                        && t.token == token
                        && same_name(net, &t.nick, from)
                }) {
                    return connect_to(state, id, addr, port);
                }
            }
            let id = {
                let mut st = state.borrow_mut();
                let id = st.dcc.new_id();
                st.dcc.add(Transfer {
                    id,
                    net,
                    nick: from.to_string(),
                    dir: Dir::Chat,
                    name: String::new(),
                    path: None,
                    size: None,
                    done: 0,
                    rate: 0.0,
                    status: Status::Offered,
                    addr: Some(addr),
                    port,
                    token,
                    offset: 0,
                })
            };
            refresh(state);
            say(
                state,
                net,
                &format!(
                    "{from} wants to chat via DCC — /dcc chat {from} to accept, /dcc close {id} to refuse"
                ),
            );
            offer_notify(state, net, from, &format!("{from} wants a DCC chat"));
        }
        Request::Resume {
            name,
            port,
            pos,
            token,
        } => {
            let id = find(state, |t| {
                t.net == net
                    && t.dir == Dir::Send
                    && t.status == Status::Waiting
                    && same_name(net, &t.nick, from)
                    && if t.passive() {
                        t.token.is_some() && t.token == token
                    } else {
                        t.port == port
                    }
            });
            let Some(id) = id else {
                return say(
                    state,
                    net,
                    &format!("{from} asked to resume {name}, which we aren't offering them"),
                );
            };
            let (size, wire) = {
                let st = state.borrow();
                let t = &st.dcc.list[&id];
                (t.size.unwrap_or(0), t.name.clone())
            };
            if pos >= size {
                return say(
                    state,
                    net,
                    &format!("{from} asked to resume {wire} past its end; not resuming"),
                );
            }
            if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
                t.offset = pos;
            }
            engine(state, Cmd::SetOffset { id, offset: pos });
            ctcp(
                state,
                net,
                from,
                &proto::accept(&wire, port, pos, token.as_deref()),
            );
            say(
                state,
                net,
                &format!("{from} resumes {wire} from {}", human_size(pos)),
            );
        }
        Request::Accept {
            name: _,
            port,
            pos,
            token,
        } => {
            let id = find(state, |t| {
                t.net == net
                    && t.dir == Dir::Recv
                    && matches!(t.status, Status::Resuming(_))
                    && same_name(net, &t.nick, from)
                    && if t.passive() {
                        t.token.is_some() && t.token == token
                    } else {
                        t.port == port
                    }
            });
            let Some(id) = id else { return };
            let asked = match state.borrow().dcc.list[&id].status {
                Status::Resuming(p) => p,
                _ => 0,
            };
            if pos != asked {
                return fail(
                    state,
                    id,
                    &format!("the sender resumes at {pos}, not at {asked}"),
                );
            }
            start_recv(state, id, pos);
        }
    }
}

fn offer_notify(state: &Shared, net: NetId, from: &str, text: &str) {
    let bh = state.borrow().behavior(net);
    let network = state.borrow().net_name(net);
    notify(
        state,
        &bh,
        (net, STATUS),
        &format!("{from} ({network})"),
        text,
        true,
    );
}

fn find(state: &Shared, f: impl Fn(&Transfer) -> bool) -> Option<Id> {
    state
        .borrow()
        .dcc
        .list
        .values()
        .rev()
        .find(|t| f(t))
        .map(|t| t.id)
}

// =========================================================================
// Accepting
// =========================================================================

/// Where a file is written while it arrives: `name.part`, renamed to
/// `name` when complete. Only `.part` files are resumed, so an offer can
/// never append to a finished file that happens to share its name.
fn part_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn taken(p: &Path, busy: &[PathBuf]) -> bool {
    std::fs::symlink_metadata(p).is_ok()
        || std::fs::symlink_metadata(part_of(p)).is_ok()
        || busy.iter().any(|b| b == p)
}

/// The final path for `name` in `dir`, and the offset to resume from (a
/// `name.part` left by an earlier try, if resuming is on). `busy`: final
/// paths of transfers still running.
fn target_path(
    dir: &Path,
    name: &str,
    size: Option<u64>,
    resume: bool,
    busy: &[PathBuf],
) -> (PathBuf, u64) {
    let p = dir.join(name);
    if resume && !busy.contains(&p) && std::fs::symlink_metadata(&p).is_err() {
        if let Ok(m) = std::fs::symlink_metadata(part_of(&p)) {
            if m.file_type().is_file() && m.len() > 0 && size.is_some_and(|s| m.len() < s) {
                return (p, m.len());
            }
        }
    }
    if !taken(&p, busy) {
        return (p, 0);
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for n in 1.. {
        let q = dir.join(format!("{stem} ({n}){ext}"));
        if !taken(&q, busy) {
            return (q, 0);
        }
    }
    unreachable!()
}

/// Move a finished `.part` file to its name (a new one if that got taken).
fn finish_file(path: &Path) -> std::io::Result<PathBuf> {
    let part = part_of(path);
    let mut dest = path.to_path_buf();
    if std::fs::symlink_metadata(&dest).is_ok() {
        let dir = path.parent().unwrap_or(Path::new("."));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        dest = target_path(dir, &name, None, false, &[]).0;
    }
    std::fs::rename(&part, &dest)?;
    Ok(dest)
}

/// Take offer `id` (a file or a chat).
pub(super) fn accept(state: &Shared, id: Id) {
    let Some((net, dir, status, name, size, nick)) = state.borrow().dcc.list.get(&id).map(|t| {
        (
            t.net,
            t.dir,
            t.status.clone(),
            t.name.clone(),
            t.size,
            t.nick.clone(),
        )
    }) else {
        return;
    };
    if status != Status::Offered {
        return;
    }
    if dir == Dir::Chat {
        let (addr, port, passive) = {
            let st = state.borrow();
            let t = &st.dcc.list[&id];
            (t.addr, t.port, t.passive())
        };
        if passive {
            return listen(state, id, Job::Chat);
        }
        if let Some(a) = addr {
            connect_to(state, id, a, port);
        }
        return;
    }
    let (folder, resume) = {
        let st = state.borrow();
        (st.config.dcc.dir(), st.config.dcc.auto_resume)
    };
    if let Err(e) = std::fs::create_dir_all(&folder) {
        return fail(
            state,
            id,
            &format!("can't create {}: {e}", folder.display()),
        );
    }
    let busy: Vec<PathBuf> = state
        .borrow()
        .dcc
        .list
        .values()
        .filter(|t| t.dir == Dir::Recv && !t.status.finished() && t.id != id)
        .filter_map(|t| t.path.clone())
        .collect();
    let (path, offset) = target_path(&folder, &name, size, resume, &busy);
    let (port, token) = {
        let mut st = state.borrow_mut();
        let t = st.dcc.list.get_mut(&id).unwrap();
        t.path = Some(path.clone());
        (t.port, t.token.clone())
    };
    if offset > 0 {
        if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
            t.status = Status::Resuming(offset);
            t.done = offset;
        }
        ctcp(
            state,
            net,
            &nick,
            &proto::resume(&name, port, offset, token.as_deref()),
        );
        say(
            state,
            net,
            &format!(
                "DCC: asking {nick} to resume {name} from {} ({})",
                human_size(offset),
                path.display()
            ),
        );
        refresh(state);
        return;
    }
    start_recv(state, id, 0);
}

fn start_recv(state: &Shared, id: Id, offset: u64) {
    let Some((path, size, addr, port, passive)) =
        state.borrow_mut().dcc.list.get_mut(&id).map(|t| {
            t.offset = offset;
            t.done = offset;
            (t.path.clone(), t.size, t.addr, t.port, t.passive())
        })
    else {
        return;
    };
    let Some(path) = path else { return };
    let job = Job::Recv {
        path: part_of(&path),
        offset,
        size,
    };
    if passive {
        listen(state, id, job);
    } else if let Some(a) = addr {
        connect_with(state, id, a, port, job);
    }
}

/// Connect to the peer for transfer `id` (its job follows from the kind).
fn connect_to(state: &Shared, id: Id, addr: IpAddr, port: u16) {
    let job = {
        let st = state.borrow();
        let Some(t) = st.dcc.list.get(&id) else {
            return;
        };
        match t.dir {
            Dir::Chat => Job::Chat,
            Dir::Send => Job::Send {
                path: t.path.clone().unwrap_or_default(),
                size: t.size.unwrap_or(0),
                offset: t.offset,
            },
            Dir::Recv => Job::Recv {
                path: part_of(&t.path.clone().unwrap_or_default()),
                offset: t.offset,
                size: t.size,
            },
        }
    };
    connect_with(state, id, addr, port, job);
}

fn connect_with(state: &Shared, id: Id, addr: IpAddr, port: u16, job: Job) {
    let sa = SocketAddr::new(addr, port);
    if let Err(why) = proto::connectable(sa) {
        return fail(
            state,
            id,
            &format!("the offer points to {why} ({sa}); not connecting"),
        );
    }
    if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
        t.status = Status::Waiting;
    }
    engine(state, Cmd::Connect { id, addr: sa, job });
    refresh(state);
}

/// Listen for the peer (passive offer to us, or an active offer of ours).
fn listen(state: &Shared, id: Id, job: Job) {
    let net = match state.borrow().dcc.list.get(&id) {
        Some(t) => t.net,
        None => return,
    };
    let (ip, public) = match own_ip(state, net) {
        Ok(x) => x,
        Err(e) => return fail(state, id, &e),
    };
    warn_private(state, net, ip, public);
    if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
        t.status = Status::Waiting;
    }
    let ports = ports(state);
    engine(
        state,
        Cmd::Listen {
            id,
            job,
            ports,
            v6: ip.is_ipv6(),
        },
    );
    refresh(state);
}

fn fail(state: &Shared, id: Id, why: &str) {
    let Some((net, what)) = state.borrow_mut().dcc.list.get_mut(&id).map(|t| {
        t.status = Status::Failed(why.to_string());
        (t.net, t.what())
    }) else {
        return;
    };
    engine(state, Cmd::Cancel { id });
    err(state, net, &format!("DCC {what} failed: {why}"));
    refresh(state);
}

// =========================================================================
// Offering
// =========================================================================

/// Offer `path` to `nick`.
pub(super) fn send_file(state: &Shared, net: NetId, nick: &str, path: &Path) {
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => {
            return err(
                state,
                net,
                &format!("DCC: {} is not a file", path.display()),
            )
        }
        Err(e) => return err(state, net, &format!("DCC: {}: {e}", path.display())),
    };
    if !state.borrow().connected(net) {
        return err(state, net, "DCC: not connected to this network");
    }
    let (ip, public) = match own_ip(state, net) {
        Ok(x) => x,
        Err(e) => return err(state, net, &format!("DCC: {e}")),
    };
    let passive = want_passive(state, public);
    let name = proto::clean_name(
        &path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    )
    .replace(' ', "_");
    let size = meta.len();
    let id = {
        let mut st = state.borrow_mut();
        let id = st.dcc.new_id();
        st.dcc.add(Transfer {
            id,
            net,
            nick: nick.to_string(),
            dir: Dir::Send,
            name: name.clone(),
            path: Some(path.to_path_buf()),
            size: Some(size),
            done: 0,
            rate: 0.0,
            status: Status::Waiting,
            addr: None,
            port: 0,
            token: passive.then(proto::new_token),
            offset: 0,
        })
    };
    if passive {
        let token = state.borrow().dcc.list[&id].token.clone();
        ctcp(
            state,
            net,
            nick,
            &proto::send_offer(&name, ip, 0, size, token.as_deref()),
        );
        say(
            state,
            net,
            &format!(
                "DCC: offering {name} ({}) to {nick} — passive, waiting for them to accept",
                human_size(size)
            ),
        );
        refresh(state);
        return;
    }
    warn_private(state, net, ip, public);
    engine(
        state,
        Cmd::Listen {
            id,
            job: Job::Send {
                path: path.to_path_buf(),
                size,
                offset: 0,
            },
            ports: ports(state),
            v6: ip.is_ipv6(),
        },
    );
    refresh(state);
}

/// Offer a chat to `nick`, or take the chat they offered.
pub(super) fn chat(state: &Shared, net: NetId, nick: &str) {
    if let Some(id) = find(state, |t| {
        t.net == net
            && t.dir == Dir::Chat
            && t.status == Status::Offered
            && same_name(net, &t.nick, nick)
    }) {
        return accept(state, id);
    }
    if let Some(id) = find(state, |t| {
        t.net == net
            && t.dir == Dir::Chat
            && matches!(t.status, Status::Active | Status::Waiting)
            && same_name(net, &t.nick, nick)
    }) {
        let n = state.borrow().dcc.list[&id].nick.clone();
        ensure_buffer(state, net, &format!("={n}"), BufKind::Query);
        switch_to(state, net, &format!("={n}"));
        return;
    }
    if !state.borrow().connected(net) {
        return err(state, net, "DCC: not connected to this network");
    }
    let (ip, public) = match own_ip(state, net) {
        Ok(x) => x,
        Err(e) => return err(state, net, &format!("DCC: {e}")),
    };
    let passive = want_passive(state, public);
    let id = {
        let mut st = state.borrow_mut();
        let id = st.dcc.new_id();
        st.dcc.add(Transfer {
            id,
            net,
            nick: nick.to_string(),
            dir: Dir::Chat,
            name: String::new(),
            path: None,
            size: None,
            done: 0,
            rate: 0.0,
            status: Status::Waiting,
            addr: None,
            port: 0,
            token: passive.then(proto::new_token),
            offset: 0,
        })
    };
    if passive {
        let token = state.borrow().dcc.list[&id].token.clone();
        ctcp(
            state,
            net,
            nick,
            &proto::chat_offer(ip, 0, token.as_deref()),
        );
        say(
            state,
            net,
            &format!("DCC: offering {nick} a chat — passive, waiting for them to accept"),
        );
        refresh(state);
        return;
    }
    warn_private(state, net, ip, public);
    engine(
        state,
        Cmd::Listen {
            id,
            job: Job::Chat,
            ports: ports(state),
            v6: ip.is_ipv6(),
        },
    );
    refresh(state);
}

/// Cancel or refuse `id`; finished ones are removed from the list.
pub(super) fn close(state: &Shared, id: Id) {
    let Some((net, what, status, dir, nick)) = state
        .borrow()
        .dcc
        .list
        .get(&id)
        .map(|t| (t.net, t.what(), t.status.clone(), t.dir, t.nick.clone()))
    else {
        return;
    };
    if status.finished() {
        state.borrow_mut().dcc.list.remove(&id);
        refresh(state);
        return;
    }
    engine(state, Cmd::Cancel { id });
    if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
        t.status = Status::Cancelled;
    }
    let verb = if status == Status::Offered {
        "refused"
    } else {
        "cancelled"
    };
    say(state, net, &format!("DCC {what} {verb}"));
    if dir == Dir::Chat && status == Status::Active {
        sys(state, net, &format!("={nick}"), "DCC chat closed");
    }
    refresh(state);
}

// =========================================================================
// Engine events
// =========================================================================

fn handle(state: &Shared, ev: Event) {
    match ev {
        Event::Listening { id, port } => {
            let Some((net, nick, dir, name, size, token)) =
                state.borrow_mut().dcc.list.get_mut(&id).map(|t| {
                    // An offer of ours carries our port; for an answer to a
                    // passive offer the port in the list stays 0 (theirs).
                    if t.token.is_none() {
                        t.port = port;
                    }
                    (
                        t.net,
                        t.nick.clone(),
                        t.dir,
                        t.name.clone(),
                        t.size,
                        t.token.clone(),
                    )
                })
            else {
                return;
            };
            let ip = match own_ip(state, net) {
                Ok((ip, _)) => ip,
                Err(e) => return fail(state, id, &e),
            };
            match dir {
                // Answering their passive offer: our SEND/CHAT with the token.
                Dir::Recv => {
                    ctcp(
                        state,
                        net,
                        &nick,
                        &proto::send_offer(&name, ip, port, size.unwrap_or(0), token.as_deref()),
                    );
                }
                Dir::Chat => {
                    ctcp(
                        state,
                        net,
                        &nick,
                        &proto::chat_offer(ip, port, token.as_deref()),
                    );
                    if token.is_none() {
                        say(state, net, &format!("DCC: offering {nick} a chat"));
                    }
                }
                Dir::Send => {
                    ctcp(
                        state,
                        net,
                        &nick,
                        &proto::send_offer(&name, ip, port, size.unwrap_or(0), None),
                    );
                    say(
                        state,
                        net,
                        &format!(
                            "DCC: offering {name} ({}) to {nick}",
                            human_size(size.unwrap_or(0))
                        ),
                    );
                }
            }
        }
        Event::Connected { id, peer } => {
            let Some((net, nick, dir, what, offset)) =
                state.borrow_mut().dcc.list.get_mut(&id).map(|t| {
                    t.status = Status::Active;
                    (t.net, t.nick.clone(), t.dir, t.what(), t.offset)
                })
            else {
                return;
            };
            if dir == Dir::Chat {
                let buf = format!("={nick}");
                ensure_buffer(state, net, &buf, BufKind::Query);
                sys(
                    state,
                    net,
                    &buf,
                    &format!("DCC chat with {nick} ({peer}) — /close ends it"),
                );
                let current = state.borrow().cur().is_some_and(|b| b.net == net);
                if current {
                    switch_to(state, net, &buf);
                }
            } else {
                let from = if offset > 0 {
                    format!(", from {}", human_size(offset))
                } else {
                    String::new()
                };
                say(
                    state,
                    net,
                    &format!("DCC {what}: connected to {peer}{from}"),
                );
            }
            refresh(state);
        }
        Event::Progress { id, done, rate } => {
            if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
                t.done = done;
                t.rate = rate;
            }
            update_row(state, id);
        }
        Event::Done { id, bytes, secs } => {
            let Some((net, what, dir, path, offset)) =
                state.borrow_mut().dcc.list.get_mut(&id).map(|t| {
                    t.status = Status::Done;
                    t.done = bytes;
                    (t.net, t.what(), t.dir, t.path.clone(), t.offset)
                })
            else {
                return;
            };
            let moved = bytes.saturating_sub(offset);
            let speed = human_size((moved as f64 / secs.max(0.001)) as u64);
            let mut msg = format!(
                "DCC {what} done: {} in {secs:.0} s ({speed}/s)",
                human_size(moved)
            );
            if dir == Dir::Recv {
                if let Some(p) = path {
                    match finish_file(&p) {
                        Ok(dest) => {
                            msg.push_str(&format!(" — saved as {}", dest.display()));
                            if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
                                t.path = Some(dest);
                            }
                        }
                        Err(e) => msg.push_str(&format!(
                            " — but it couldn't be renamed from {}: {e}",
                            part_of(&p).display()
                        )),
                    }
                }
            }
            say(state, net, &msg);
            refresh(state);
        }
        Event::Failed { id, error } => {
            let finished = state
                .borrow()
                .dcc
                .list
                .get(&id)
                .is_none_or(|t| t.status.finished());
            if !finished {
                fail(state, id, &error);
            }
        }
        Event::ChatLine { id, line } => {
            let Some((net, nick)) = state
                .borrow()
                .dcc
                .list
                .get(&id)
                .map(|t| (t.net, t.nick.clone()))
            else {
                return;
            };
            chat_line(state, net, &nick, &line);
        }
        Event::Closed { id } => {
            let Some((net, nick, was)) = state.borrow_mut().dcc.list.get_mut(&id).map(|t| {
                let was = t.status.clone();
                t.status = Status::Done;
                (t.net, t.nick.clone(), was)
            }) else {
                return;
            };
            if was == Status::Active {
                sys(
                    state,
                    net,
                    &format!("={nick}"),
                    &format!("{nick} closed the DCC chat"),
                );
            }
            refresh(state);
        }
    }
}

fn chat_line(state: &Shared, net: NetId, nick: &str, line: &str) {
    let buf = format!("={nick}");
    let bh = state.borrow().behavior(net);
    if let Some(act) = line
        .strip_prefix("\x01ACTION ")
        .map(|s| s.trim_end_matches('\x01'))
    {
        print(
            state,
            net,
            &buf,
            &[
                Part::T("✱", "action"),
                Part::Tab,
                Part::Nick(nick),
                Part::T(" ", ""),
                Part::Body(act, "action"),
            ],
            false,
        );
        notify(
            state,
            &bh,
            (net, &buf),
            &format!("{nick} (DCC)"),
            &format!("* {nick} {act}"),
            true,
        );
        return;
    }
    let line = line.trim_start_matches('\x01');
    print(
        state,
        net,
        &buf,
        &[Part::Nick(nick), Part::Tab, Part::Body(line, "")],
        false,
    );
    notify(
        state,
        &bh,
        (net, &buf),
        &format!("{nick} (DCC)"),
        line,
        true,
    );
}

/// The open DCC chat of buffer `=nick` on `net`.
fn chat_of(state: &Shared, net: NetId, buffer: &str) -> Option<Id> {
    let nick = buffer.strip_prefix('=')?;
    find(state, |t| {
        t.net == net
            && t.dir == Dir::Chat
            && t.status == Status::Active
            && same_name(net, &t.nick, nick)
    })
}

/// Is `buffer` a DCC chat buffer?
pub(in crate::ui) fn is_chat_buffer(buffer: &str) -> bool {
    buffer.starts_with('=')
}

/// Input typed in a `=nick` buffer. `action`: /me.
pub(in crate::ui) fn chat_say(state: &Shared, net: NetId, buffer: &str, text: &str, action: bool) {
    let Some(id) = chat_of(state, net, buffer) else {
        return sys_err(
            state,
            net,
            buffer,
            "This DCC chat is closed. /dcc chat <nick> offers a new one.",
        );
    };
    let me = state.borrow().nick(net);
    for l in text.split('\n').filter(|l| !l.is_empty()) {
        let line = if action {
            format!("\x01ACTION {l}\x01")
        } else {
            l.to_string()
        };
        engine(state, Cmd::ChatSend { id, line });
        let parts: Vec<Part> = if action {
            vec![
                Part::T("✱", "action"),
                Part::Tab,
                Part::Nick(&me),
                Part::T(" ", ""),
                Part::Body(l, "action"),
            ]
        } else {
            vec![Part::Nick(&me), Part::Tab, Part::Body(l, "self")]
        };
        print(state, net, buffer, &parts, false);
    }
}

/// The `=nick` buffer was closed: end its chat.
pub(in crate::ui) fn chat_buffer_closed(state: &Shared, net: NetId, buffer: &str) {
    if let Some(id) = chat_of(state, net, buffer) {
        engine(state, Cmd::Cancel { id });
        if let Some(t) = state.borrow_mut().dcc.list.get_mut(&id) {
            t.status = Status::Cancelled;
        }
        refresh(state);
    }
}

// =========================================================================
// /dcc
// =========================================================================

pub(super) const HELP: &[(&str, &str)] = &[
    ("/dcc", "open the File Transfers window"),
    (
        "/dcc send <nick> [file]",
        "offer a file (without one, pick it in a dialog)",
    ),
    (
        "/dcc get [nick|id] [file]",
        "accept a file offer (the newest one if no nick)",
    ),
    ("/dcc chat <nick>", "offer a DCC chat, or accept theirs"),
    (
        "/dcc close <id|nick>",
        "refuse an offer, cancel a transfer or end a chat",
    ),
    ("/dcc list", "list transfers and chats"),
];

pub(super) fn command(state: &Shared, net: NetId, buffer: &str, args: &str) {
    let mut it = args.split_whitespace();
    let sub = it.next().unwrap_or("").to_ascii_lowercase();
    let a1 = it.next().map(str::to_string);
    let rest: String = {
        let r = args.trim_start();
        let r = r
            .split_once(char::is_whitespace)
            .map(|x| x.1)
            .unwrap_or("")
            .trim_start();
        r.split_once(char::is_whitespace)
            .map(|x| x.1.trim().to_string())
            .unwrap_or_default()
    };
    let usage = |u: &str| sys_err(state, net, buffer, &format!("usage: {u}"));
    match sub.as_str() {
        "" | "window" => show_window(state),
        "list" | "ls" => list(state, net, buffer),
        "send" => {
            let Some(nick) = a1 else {
                return usage("/dcc send <nick> [file]");
            };
            if rest.is_empty() {
                return pick_file(state, net, &nick);
            }
            let p = crate::util::expand_tilde(rest.trim_matches('"'));
            send_file(state, net, &nick, Path::new(&p));
        }
        "get" | "accept" => {
            let id = match a1.as_deref() {
                Some(s) if s.parse::<Id>().is_ok() => s.parse().ok(),
                who => find(state, |t| {
                    t.dir == Dir::Recv
                        && t.status == Status::Offered
                        && who.is_none_or(|w| t.net == net && same_name(net, &t.nick, w))
                        && (rest.is_empty() || t.name == rest)
                }),
            };
            match id {
                Some(id) => accept(state, id),
                None => sys_err(state, net, buffer, "DCC: no such file offer (/dcc list)"),
            }
        }
        "chat" => {
            let nick = a1.or_else(|| {
                (!buffer.starts_with('#') && buffer != STATUS && !is_chat_buffer(buffer))
                    .then(|| buffer.to_string())
            });
            match nick {
                Some(n) => chat(state, net, &n),
                None => usage("/dcc chat <nick>"),
            }
        }
        "close" | "cancel" | "refuse" | "reject" => {
            let target = a1.or_else(|| buffer.strip_prefix('=').map(str::to_string));
            let Some(target) = target else {
                return usage("/dcc close <id|nick>");
            };
            let ids: Vec<Id> = match target.parse::<Id>() {
                Ok(id) => vec![id],
                Err(_) => state
                    .borrow()
                    .dcc
                    .list
                    .values()
                    .filter(|t| {
                        t.net == net
                            && !t.status.finished()
                            && same_name(net, &t.nick, &target)
                            && (rest.is_empty() || t.name == rest)
                    })
                    .map(|t| t.id)
                    .collect(),
            };
            if ids.is_empty() {
                return sys_err(state, net, buffer, "DCC: nothing to close (/dcc list)");
            }
            for id in ids {
                close(state, id);
            }
        }
        _ => {
            for (u, d) in HELP {
                sys(state, net, buffer, &format!("{u} — {d}"));
            }
        }
    }
}

fn status_text(t: &Transfer) -> String {
    let of = |done: u64| match t.size {
        Some(s) if s > 0 => format!(
            "{} of {} ({}%)",
            human_size(done),
            human_size(s),
            (done as f64 * 100.0 / s as f64).floor() as u64
        ),
        _ => human_size(done),
    };
    match &t.status {
        Status::Offered => match t.dir {
            Dir::Chat => "offered to you".into(),
            _ => format!(
                "offered to you{}",
                t.size
                    .map(|s| format!(", {}", human_size(s)))
                    .unwrap_or_default()
            ),
        },
        Status::Resuming(p) => format!("asked to resume from {}", human_size(*p)),
        Status::Waiting => "waiting for the other side".into(),
        Status::Active if t.dir == Dir::Chat => "open".into(),
        Status::Active => {
            let mut s = of(t.done);
            if t.rate > 0.0 {
                s.push_str(&format!(" · {}/s", human_size(t.rate as u64)));
                if let Some(size) = t.size {
                    let left = size.saturating_sub(t.done) as f64 / t.rate;
                    s.push_str(&format!(" · {} left", eta(left)));
                }
            }
            s
        }
        Status::Done if t.dir == Dir::Chat => "closed".into(),
        Status::Done => format!("done, {}", human_size(t.done)),
        Status::Failed(e) => format!("failed: {e}"),
        Status::Cancelled => "cancelled".into(),
    }
}

fn eta(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn arrow(d: Dir) -> &'static str {
    match d {
        Dir::Recv => "⬇",
        Dir::Send => "⬆",
        Dir::Chat => "💬",
    }
}

fn list(state: &Shared, net: NetId, buffer: &str) {
    let lines: Vec<String> = {
        let st = state.borrow();
        st.dcc
            .list
            .values()
            .map(|t| {
                format!(
                    "[{}] {} {} ({}): {}",
                    t.id,
                    arrow(t.dir),
                    t.what(),
                    st.net_name(t.net),
                    status_text(t)
                )
            })
            .collect()
    };
    if lines.is_empty() {
        return sys(state, net, buffer, "DCC: no transfers or chats");
    }
    for l in lines {
        sys(state, net, buffer, &l);
    }
}

fn pick_file(state: &Shared, net: NetId, nick: &str) {
    let window = state.borrow().w.window.clone();
    let dialog = gtk::FileDialog::builder()
        .title(format!("Send a File to {nick}"))
        .accept_label("Send")
        .modal(true)
        .build();
    let state = state.clone();
    let nick = nick.to_string();
    dialog.open(Some(&window), None::<&gio::Cancellable>, move |r| {
        if let Some(path) = r.ok().and_then(|f| f.path()) {
            send_file(&state, net, &nick, &path);
        }
    });
}

// =========================================================================
// The File Transfers window
// =========================================================================

struct RowWidgets {
    bar: gtk::ProgressBar,
    status: gtk::Label,
}

struct WindowHandle {
    window: adw::Window,
    list: gtk::ListBox,
    rows: std::collections::HashMap<Id, RowWidgets>,
}

pub(in crate::ui) fn show_window(state: &Shared) {
    if let Some(w) = state.borrow().dcc.window.as_ref() {
        w.window.present();
        return;
    }
    let parent = state.borrow().w.window.clone();
    let window = adw::Window::builder()
        .title("File Transfers")
        .default_width(560)
        .default_height(420)
        .transient_for(&parent)
        .build();
    let header = adw::HeaderBar::new();
    let clear = gtk::Button::with_label("Clear Finished");
    let folder = gtk::Button::from_icon_name("folder-download-symbolic");
    folder.set_tooltip_text(Some("Open the Downloads Folder"));
    header.pack_start(&clear);
    header.pack_end(&folder);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::new(Some(
        "No transfers. Right-click a nick → Send File…, or /dcc send <nick>.",
    ));
    placeholder.add_css_class("dim-label");
    placeholder.set_margin_top(24);
    placeholder.set_margin_bottom(24);
    placeholder.set_wrap(true);
    list.set_placeholder(Some(&placeholder));
    let clamp = gtk::Box::new(gtk::Orientation::Vertical, 0);
    clamp.set_margin_top(12);
    clamp.set_margin_bottom(12);
    clamp.set_margin_start(12);
    clamp.set_margin_end(12);
    clamp.append(&list);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&scroller));
    window.set_content(Some(&tv));
    {
        let state = state.clone();
        clear.connect_clicked(move |_| {
            state
                .borrow_mut()
                .dcc
                .list
                .retain(|_, t| !t.status.finished());
            refresh(&state);
        });
    }
    {
        let state = state.clone();
        folder.connect_clicked(move |_| {
            let dir = state.borrow().config.dcc.dir();
            open_dir(&state, &dir);
        });
    }
    {
        let state = state.clone();
        window.connect_close_request(move |_| {
            state.borrow_mut().dcc.window = None;
            glib::Propagation::Proceed
        });
    }
    state.borrow_mut().dcc.window = Some(WindowHandle {
        window: window.clone(),
        list,
        rows: Default::default(),
    });
    refresh(state);
    window.present();
}

fn open_dir(state: &Shared, dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let window = state.borrow().w.window.clone();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(dir)));
    launcher.launch(Some(&window), None::<&gio::Cancellable>, |_| {});
}

fn fraction(t: &Transfer) -> f64 {
    match t.size {
        Some(s) if s > 0 => (t.done as f64 / s as f64).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Rebuild the window's rows (if it is open).
fn refresh(state: &Shared) {
    let Ok(st) = state.try_borrow() else { return };
    let Some(w) = st.dcc.window.as_ref() else {
        return;
    };
    let list = w.list.clone();
    let items: Vec<(Id, String, String, Dir, Status, f64)> = st
        .dcc
        .list
        .values()
        .rev()
        .map(|t| {
            (
                t.id,
                format!("{} {} · {}", arrow(t.dir), t.what(), st.net_name(t.net)),
                status_text(t),
                t.dir,
                t.status.clone(),
                fraction(t),
            )
        })
        .collect();
    drop(st);
    super::clear_rows(&list);
    let mut rows = std::collections::HashMap::new();
    for (id, title, status, dir, st, frac) in items {
        let row = gtk::ListBoxRow::new();
        row.set_activatable(false);
        let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        hbox.set_margin_top(8);
        hbox.set_margin_bottom(8);
        hbox.set_margin_start(12);
        hbox.set_margin_end(8);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
        vbox.set_hexpand(true);
        let t = gtk::Label::new(Some(&title));
        t.set_xalign(0.0);
        t.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let s = gtk::Label::new(Some(&status));
        s.set_xalign(0.0);
        s.add_css_class("dim-label");
        s.add_css_class("caption");
        s.set_ellipsize(gtk::pango::EllipsizeMode::End);
        if matches!(st, Status::Failed(_)) {
            s.set_tooltip_text(Some(&status));
        }
        let bar = gtk::ProgressBar::new();
        bar.set_fraction(frac);
        bar.set_visible(
            dir != Dir::Chat && matches!(st, Status::Active | Status::Done | Status::Resuming(_)),
        );
        vbox.append(&t);
        vbox.append(&bar);
        vbox.append(&s);
        hbox.append(&vbox);
        let button = |label: &str, f: Box<dyn Fn()>, suggested: bool| {
            let b = gtk::Button::with_label(label);
            b.set_valign(gtk::Align::Center);
            if suggested {
                b.add_css_class("suggested-action");
            }
            b.connect_clicked(move |_| f());
            hbox.append(&b);
        };
        if st == Status::Offered {
            let state2 = state.clone();
            button("Accept", Box::new(move || accept(&state2, id)), true);
        }
        if st == Status::Done && dir == Dir::Recv {
            let state2 = state.clone();
            button(
                "Show",
                Box::new(move || {
                    let path = state2
                        .borrow()
                        .dcc
                        .list
                        .get(&id)
                        .and_then(|t| t.path.clone());
                    if let Some(p) = path.and_then(|p| p.parent().map(Path::to_path_buf)) {
                        open_dir(&state2, &p);
                    }
                }),
                false,
            );
        }
        if dir == Dir::Chat && st == Status::Active {
            let state2 = state.clone();
            button(
                "Open",
                Box::new(move || {
                    let t = state2
                        .borrow()
                        .dcc
                        .list
                        .get(&id)
                        .map(|t| (t.net, t.nick.clone()));
                    if let Some((net, nick)) = t {
                        switch_to(&state2, net, &format!("={nick}"));
                    }
                }),
                false,
            );
        }
        let (label, tip) = if st.finished() {
            ("window-close-symbolic", "Remove from the list")
        } else if st == Status::Offered {
            ("window-close-symbolic", "Refuse")
        } else {
            ("window-close-symbolic", "Cancel")
        };
        let x = gtk::Button::from_icon_name(label);
        x.set_tooltip_text(Some(tip));
        x.add_css_class("flat");
        x.set_valign(gtk::Align::Center);
        {
            let state2 = state.clone();
            x.connect_clicked(move |_| {
                let state3 = state2.clone();
                // Not while the list is being rebuilt by this click.
                glib::idle_add_local_once(move || close(&state3, id));
            });
        }
        hbox.append(&x);
        row.set_child(Some(&hbox));
        list.append(&row);
        rows.insert(id, RowWidgets { bar, status: s });
    }
    if let Ok(mut st) = state.try_borrow_mut() {
        if let Some(w) = st.dcc.window.as_mut() {
            w.rows = rows;
        }
    }
}

/// Progress of one transfer: update its row in place.
fn update_row(state: &Shared, id: Id) {
    let Ok(st) = state.try_borrow() else { return };
    let (Some(w), Some(t)) = (st.dcc.window.as_ref(), st.dcc.list.get(&id)) else {
        return;
    };
    if let Some(r) = w.rows.get(&id) {
        r.bar.set_visible(true);
        r.bar.set_fraction(fraction(t));
        r.status.set_text(&status_text(t));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_paths() {
        let d = std::env::temp_dir().join(format!("zchat-dcc-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let tp = |n: &str, size, resume, busy: &[PathBuf]| target_path(&d, n, size, resume, busy);
        assert_eq!(tp("a.txt", Some(10), true, &[]), (d.join("a.txt"), 0));
        // A finished file of that name is never resumed or overwritten.
        std::fs::write(d.join("a.txt"), b"1234").unwrap();
        assert_eq!(tp("a.txt", Some(10), true, &[]), (d.join("a (1).txt"), 0));
        // A partial one (.part) is resumed…
        std::fs::write(d.join("b.txt.part"), b"1234").unwrap();
        assert_eq!(tp("b.txt", Some(10), true, &[]), (d.join("b.txt"), 4));
        // …unless resuming is off, it isn't shorter, the size is unknown or
        // it is being received right now.
        assert_eq!(tp("b.txt", Some(10), false, &[]), (d.join("b (1).txt"), 0));
        assert_eq!(tp("b.txt", Some(4), true, &[]), (d.join("b (1).txt"), 0));
        assert_eq!(tp("b.txt", None, true, &[]), (d.join("b (1).txt"), 0));
        assert_eq!(
            tp("b.txt", Some(10), true, &[d.join("b.txt")]),
            (d.join("b (1).txt"), 0)
        );
        std::fs::write(d.join("b (1).txt"), b"").unwrap();
        assert_eq!(tp("b.txt", Some(4), true, &[]), (d.join("b (2).txt"), 0));
        assert_eq!(tp("noext", Some(0), true, &[]), (d.join("noext"), 0));
        std::fs::write(d.join("noext"), b"x").unwrap();
        assert_eq!(tp("noext", Some(0), true, &[]), (d.join("noext (1)"), 0));
        // Finishing renames the .part (to a new name if that got taken).
        std::fs::write(d.join("c.bin.part"), b"data").unwrap();
        assert_eq!(finish_file(&d.join("c.bin")).unwrap(), d.join("c.bin"));
        assert_eq!(std::fs::read(d.join("c.bin")).unwrap(), b"data");
        std::fs::write(d.join("c.bin.part"), b"more").unwrap();
        assert_eq!(finish_file(&d.join("c.bin")).unwrap(), d.join("c (1).bin"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn etas() {
        assert_eq!(eta(5.2), "5s");
        assert_eq!(eta(65.0), "1m 05s");
        assert_eq!(eta(3700.0), "1h 01m");
    }
}
