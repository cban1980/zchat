//! The asynchronous IRC core. It runs on a dedicated Tokio runtime thread,
//! consumes [`ClientCommand`]s and produces [`AppEvent`]s.
//!
//! This file is the I/O side: one task per network, address-family
//! selection, binding to a local host (vhost), connect timeouts, proxies,
//! TLS, line reading with a size cap, outgoing flood control and automatic
//! reconnects with backoff. The protocol itself lives in
//! [`super::session::Session`].

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpSocket, TcpStream};
use tokio::time::{sleep_until, timeout, Instant};
use tokio_rustls::rustls::pki_types::ServerName;

use super::codec::Codec;
use super::message::IrcMessage;
use super::session::{Ended, Memory, Session};
use super::{proxy, tls};
use crate::config::{IpFamily, Network, ProxyType, TlsVerify};
use crate::event::{AppEvent, ClientCommand, ConnectParams, EventTx, NetCommand, NetEvent, NetId};

/// Longest inbound line accepted (tags may be 8 KiB, plus the 512-byte
/// message); longer lines are dropped.
const MAX_LINE: usize = 16 * 1024;
/// Longest reconnect delay with backoff.
const MAX_RECONNECT_DELAY: u64 = 300;

/// Entry point for the Tokio thread: routes commands to one session task
/// per network, spawning sessions on `Connect` and reaping them when done.
pub async fn run(
    cmd_rx: async_channel::Receiver<NetCommand>,
    ui_tx: async_channel::Sender<NetEvent>,
    identd: crate::config::Identd,
) {
    if identd.enabled {
        let tx = ui_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = super::identd::serve(identd.port).await {
                log::warn!("{e}");
                let _ = tx.send((0, AppEvent::Error(e))).await;
            }
        });
    }
    let mut sessions: HashMap<NetId, async_channel::Sender<ClientCommand>> = HashMap::new();
    let (done_tx, done_rx) = async_channel::unbounded::<NetId>();
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Ok((id, cmd)) = cmd else { return };
                // Forward to a live session; if it just died, fall through.
                let cmd = match sessions.get(&id) {
                    Some(tx) => match tx.send(cmd).await {
                        Ok(()) => continue,
                        Err(async_channel::SendError(c)) => {
                            sessions.remove(&id);
                            c
                        }
                    },
                    None => cmd,
                };
                match cmd {
                    ClientCommand::Connect(p) => spawn_session(id, p, &mut sessions, &ui_tx, &done_tx),
                    ClientCommand::Disconnect | ClientCommand::Quit(_) => {}
                    _ => { let _ = ui_tx.send((id, AppEvent::Error("Not connected.".into()))).await; }
                }
            }
            done = done_rx.recv() => {
                if let Ok(id) = done {
                    // Only drop it if the slot still holds the closed channel.
                    if sessions.get(&id).is_some_and(|tx| tx.is_closed()) {
                        sessions.remove(&id);
                    }
                }
            }
        }
    }
}

fn spawn_session(
    id: NetId,
    params: ConnectParams,
    sessions: &mut HashMap<NetId, async_channel::Sender<ClientCommand>>,
    ui_tx: &async_channel::Sender<NetEvent>,
    done_tx: &async_channel::Sender<NetId>,
) {
    let (tx, rx) = async_channel::unbounded::<ClientCommand>();
    sessions.insert(id, tx);
    let etx = EventTx {
        id,
        inner: ui_tx.clone(),
    };
    let done_tx = done_tx.clone();
    tokio::spawn(async move {
        let mut next = Some(params);
        let mut mem = Memory::default();
        let mut name = String::new();
        while let Some(p) = next.take() {
            // Channels/history carry over a /reconnect, not to another network.
            if !p.network.name.eq_ignore_ascii_case(&name) {
                name = p.network.name.clone();
                mem = Memory::default();
            }
            next = session(p, &rx, &etx, &mut mem).await;
        }
        rx.close();
        let _ = done_tx.send(id).await;
    });
}

/// Run one network session including reconnects. Returns new params if the
/// user asked to connect somewhere else meanwhile.
async fn session(
    mut params: ConnectParams,
    cmd_rx: &async_channel::Receiver<ClientCommand>,
    ui_tx: &EventTx,
    mem: &mut Memory,
) -> Option<ConnectParams> {
    let net = params.network.clone();
    // Nothing to connect to (a network saved without servers): say so once
    // instead of retrying a placeholder address forever.
    if net.servers.is_empty() {
        let _ = ui_tx
            .send(AppEvent::Disconnected {
                reason: format!(
                    "{} has no server address — add one in Preferences → Networks",
                    net.name
                ),
            })
            .await;
        return None;
    }
    let mut attempt: u32 = 0;
    loop {
        mem.registered = false;
        let ended = match connect_and_serve(&mut params, cmd_rx, ui_tx, mem).await {
            Ok(e) => e,
            Err(e) => Ended::Lost(format!("{e:#}")),
        };
        match ended {
            Ended::ByUser => {
                let _ = ui_tx
                    .send(AppEvent::Disconnected {
                        reason: "disconnected".into(),
                    })
                    .await;
                return None;
            }
            Ended::Switch(p) => {
                let _ = ui_tx
                    .send(AppEvent::Disconnected {
                        reason: "switching server".into(),
                    })
                    .await;
                return Some(*p);
            }
            Ended::Fatal(reason) => {
                let _ = ui_tx.send(AppEvent::Disconnected { reason }).await;
                return None;
            }
            Ended::Lost(reason) => {
                let _ = ui_tx.send(AppEvent::Disconnected { reason }).await;
                // Failover: next attempt uses the next server in the list.
                params.rotate();
            }
        }

        // A connection that made it to registration resets the count.
        if mem.registered {
            attempt = 0;
        }
        attempt += 1;
        if !net.auto_reconnect
            || (net.reconnect_max_attempts > 0 && attempt > net.reconnect_max_attempts)
        {
            return None;
        }
        let delay = reconnect_delay(net.reconnect_delay_secs, attempt);
        let _ = ui_tx
            .send(AppEvent::Reconnecting {
                attempt,
                delay_secs: delay,
            })
            .await;

        // Wait out the delay, but stay responsive to the user.
        let deadline = Instant::now() + Duration::from_secs(delay);
        loop {
            tokio::select! {
                _ = sleep_until(deadline) => break,
                cmd = cmd_rx.recv() => match cmd {
                    Ok(ClientCommand::Connect(p)) => return Some(p),
                    Ok(ClientCommand::Disconnect) | Ok(ClientCommand::Quit(_)) => {
                        let _ = ui_tx.send(AppEvent::Disconnected { reason: "reconnect cancelled".into() }).await;
                        return None;
                    }
                    Ok(_) => {}
                    Err(_) => return None,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Connecting
// ---------------------------------------------------------------------------

/// Exponential backoff from the configured delay: base, 2×, 4× … up to
/// 5 minutes (or the base, if that's longer).
fn reconnect_delay(base: u64, attempt: u32) -> u64 {
    let base = base.max(1);
    base.saturating_mul(1 << attempt.saturating_sub(1).min(5))
        .min(MAX_RECONNECT_DELAY.max(base))
}

async fn connect_and_serve(
    params: &mut ConnectParams,
    cmd_rx: &async_channel::Receiver<ClientCommand>,
    ui_tx: &EventTx,
    mem: &mut Memory,
) -> Result<Ended> {
    let net = &params.network;
    let srv = params.server();
    let _ = ui_tx
        .send(AppEvent::Connecting {
            server: srv.host.clone(),
            port: srv.port,
            tls: srv.tls,
            index: params.server_index,
            total: net.servers.len().max(1),
        })
        .await;

    let tcp = open_tcp(params).await?;
    // Through a proxy the server asks the proxy's machine, not this one.
    let _ident = match (net.proxy, tcp.local_addr(), tcp.peer_addr()) {
        (ProxyType::None, Ok(local), Ok(peer)) => {
            Some(super::identd::register(local, peer, &params.username))
        }
        _ => None,
    };
    let peer = tcp.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    let via = match net.proxy {
        ProxyType::None => String::new(),
        p => format!(" via {} proxy", p.label()),
    };
    tcp.set_nodelay(true).ok();
    let _ = ui_tx
        .send(AppEvent::Connected {
            server: srv.host.clone(),
            addr: format!("{peer}{via}"),
        })
        .await;

    if !srv.tls {
        return serve(tcp, params, cmd_rx, ui_tx, mem).await;
    }

    let seen: tls::SeenSlot = Default::default();
    // Building the connector reads the system CA store and key files.
    let connector = {
        let (net, seen) = (net.clone(), seen.clone());
        tokio::task::spawn_blocking(move || tls::connector(&net, seen)).await??
    };
    let domain = ServerName::try_from(srv.host.clone())
        .map_err(|_| anyhow!("invalid TLS server name: {}", srv.host))?;
    let secs = net.connect_timeout_secs.max(1);
    let result = timeout(Duration::from_secs(secs), connector.connect(domain, tcp))
        .await
        .map_err(|_| anyhow!("TLS handshake timed out"))?;
    let snapshot = seen.lock().map(|s| s.clone()).unwrap_or_default();
    let stream = match result {
        Ok(s) => s,
        Err(e) => {
            if !snapshot.fingerprint.is_empty() {
                let _ = ui_tx
                    .send(AppEvent::CertRejected {
                        network: net.name.clone(),
                        fingerprint: snapshot.fingerprint.clone(),
                        reason: snapshot.verdict.clone(),
                    })
                    .await;
            }
            return Err(anyhow!("TLS handshake failed: {e}"));
        }
    };

    {
        let (_, conn) = stream.get_ref();
        let version = conn
            .protocol_version()
            .map(|v| format!("{v:?}"))
            .unwrap_or_default()
            .replace('_', ".");
        let suite = conn
            .negotiated_cipher_suite()
            .map(|c| format!("{:?}", c.suite()))
            .unwrap_or_default();
        let _ = ui_tx
            .send(AppEvent::TlsInfo {
                summary: format!("{version} {suite} — {}", snapshot.verdict),
                fingerprint: snapshot.fingerprint.clone(),
            })
            .await;
    }
    if remember_tofu_pin(params, &snapshot.fingerprint) {
        let _ = ui_tx
            .send(AppEvent::CertTrusted {
                network: params.network.name.clone(),
                fingerprint: snapshot.fingerprint.clone(),
            })
            .await;
    }
    serve(stream, params, cmd_rx, ui_tx, mem).await
}

/// TOFU: after the first successful handshake of a network without pins,
/// pin the certificate in the session's own params, so reconnects of this
/// session must present the same certificate (otherwise every reconnect
/// would be a "first use" again). True if it was newly pinned.
fn remember_tofu_pin(params: &mut ConnectParams, fingerprint: &str) -> bool {
    let net = &mut params.network;
    let fp = tls::normalize_fp(fingerprint);
    if net.tls_verify != TlsVerify::Tofu
        || fp.is_empty()
        || net
            .tls_fingerprints
            .iter()
            .any(|f| !tls::normalize_fp(f).is_empty())
    {
        return false;
    }
    net.tls_fingerprints.push(fp);
    true
}

/// Open the TCP stream to the server, directly or through the configured proxy.
async fn open_tcp(params: &ConnectParams) -> Result<TcpStream> {
    let net = &params.network;
    let srv = params.server();
    match net.proxy {
        ProxyType::None => connect_tcp(&srv.host, srv.port, net, |_| true, usize::MAX).await,
        kind => {
            let mut s = connect_tcp(&net.proxy_host, net.proxy_port, net, |_| true, usize::MAX)
                .await
                .context("connecting to proxy")?;
            let pass = net.proxy_password.clone().unwrap_or_default();
            let secs = net.connect_timeout_secs.max(1);
            let hs = async {
                match kind {
                    ProxyType::Socks5 => {
                        proxy::socks5(
                            &mut s,
                            &srv.host,
                            srv.port,
                            &net.proxy_username,
                            &pass,
                            net.proxy_remote_dns,
                        )
                        .await
                    }
                    _ => {
                        proxy::http_connect(&mut s, &srv.host, srv.port, &net.proxy_username, &pass)
                            .await
                    }
                }
            };
            timeout(Duration::from_secs(secs), hs)
                .await
                .map_err(|_| anyhow!("proxy handshake timed out"))??;
            Ok(s)
        }
    }
}

/// Resolve `host`, filter by address family, optionally bind to the local
/// (v)host, and connect with a timeout — trying each address in turn.
/// Connect to `host`, at one of its first `max` addresses that `allowed`
/// accepts, with `net`'s address family and bind host.
pub(crate) async fn connect_tcp(
    host: &str,
    port: u16,
    net: &Network,
    allowed: fn(IpAddr) -> bool,
    max: usize,
) -> Result<TcpStream> {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    let mut addrs: Vec<SocketAddr> = tokio::net::lookup_host((h, port))
        .await
        .with_context(|| format!("resolving {h}"))?
        .filter(|a| match net.ip_family {
            IpFamily::Any => true,
            IpFamily::V4 => a.is_ipv4(),
            IpFamily::V6 => a.is_ipv6(),
        })
        .collect();
    if addrs.is_empty() {
        bail!("{h}: no address found ({})", net.ip_family.label());
    }
    addrs.retain(|a| allowed(a.ip()));
    addrs.truncate(max);
    if addrs.is_empty() {
        bail!("not a public address");
    }

    let bind_addrs: Vec<SocketAddr> = {
        let b = net
            .bind_host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']');
        if b.is_empty() {
            vec![]
        } else {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((b, 0))
                .await
                .with_context(|| format!("resolving bind host {b}"))?
                .collect();
            found
        }
    };

    let secs = net.connect_timeout_secs.max(1);
    let mut last_err = anyhow!("could not connect to {h}:{port}");
    for addr in addrs {
        let socket = if addr.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        if !bind_addrs.is_empty() {
            let Some(local) = bind_addrs.iter().find(|b| b.is_ipv4() == addr.is_ipv4()) else {
                last_err = anyhow!(
                    "bind host {} has no {} address to reach {addr}",
                    net.bind_host,
                    if addr.is_ipv4() { "IPv4" } else { "IPv6" }
                );
                continue;
            };
            if let Err(e) = socket.bind(*local) {
                last_err = anyhow!("binding to {}: {e}", local.ip());
                continue;
            }
        }
        match timeout(Duration::from_secs(secs), socket.connect(addr)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) => last_err = anyhow!("connecting to {addr}: {e}"),
            Err(_) => last_err = anyhow!("connecting to {addr}: timed out after {secs}s"),
        }
    }
    Err(last_err)
}

// ---------------------------------------------------------------------------
// Serving a connection
// ---------------------------------------------------------------------------

/// Outgoing flood control (irssi-style virtual clock): up to `burst` lines go
/// out immediately, after that one line per `interval`. User commands go
/// before automatic background traffic (WHO, CHATHISTORY, …).
struct Flood {
    queue: VecDeque<String>,
    background: VecDeque<String>,
    clock: Instant,
    burst: u32,
    interval: Duration,
}

impl Flood {
    fn new(burst: u32, interval_ms: u64) -> Self {
        Flood {
            queue: VecDeque::new(),
            background: VecDeque::new(),
            clock: Instant::now(),
            burst: burst.max(1),
            interval: Duration::from_millis(interval_ms),
        }
    }
    fn is_empty(&self) -> bool {
        self.queue.is_empty() && self.background.is_empty()
    }
    /// When the next queued line may be sent.
    fn ready_at(&self) -> Instant {
        let now = Instant::now();
        let window = self.interval * self.burst;
        if self.clock <= now + window {
            now
        } else {
            self.clock - window
        }
    }
    fn pop(&mut self) -> Option<String> {
        let l = self
            .queue
            .pop_front()
            .or_else(|| self.background.pop_front())?;
        self.clock = self.clock.max(Instant::now()) + self.interval;
        Some(l)
    }
}

async fn serve<S>(
    stream: S,
    params: &ConnectParams,
    cmd_rx: &async_channel::Receiver<ClientCommand>,
    ui_tx: &EventTx,
    mem: &mut Memory,
) -> Result<Ended>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let net = &params.network;
    let mut codec = Codec::new(&net.encoding, &net.fallback_encoding);
    let mut forced_utf8 = false;
    let (read_half, mut w) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut discarding = false;

    let mut flood = Flood::new(net.flood_burst, net.flood_interval_ms);
    let mut s = Session::new(params.clone(), mem);
    s.start();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if let Some(end) = flush(&mut s, &mut w, &codec, &mut flood, ui_tx).await? {
            return Ok(end);
        }
        let flood_ready = flood.ready_at();
        let ready_at = s.ready_at.map(Instant::from_std);
        tokio::select! {
            res = read_line(&mut reader, &mut buf) => {
                let n = res.context("reading from server")?;
                if buf.ends_with(b"\n") {
                    if !std::mem::take(&mut discarding) {
                        if let Some(msg) = IrcMessage::parse(&codec.decode(&buf)) {
                            s.on_message(&msg, mem);
                            // UTF8ONLY: the server takes nothing but UTF-8.
                            if s.extras.utf8_only && !forced_utf8 {
                                forced_utf8 = true;
                                if !codec.is_utf8() {
                                    log::info!("{}: UTF8ONLY, sending UTF-8", net.name);
                                    // Lines that aren't UTF-8 after all: the configured one.
                                    codec = Codec::new("UTF-8", &net.encoding);
                                }
                            }
                        }
                    }
                    buf.clear();
                } else if buf.len() > MAX_LINE {
                    log::warn!("{}: dropping an oversized line from the server", net.name);
                    discarding = true;
                    buf.clear();
                } else if n == 0 {
                    let why = s.error.take().map(|e| format!("server closed the connection: {e}"));
                    return Ok(Ended::Lost(why.unwrap_or_else(|| "server closed the connection".into())));
                }
            }

            cmd = cmd_rx.recv() => match cmd {
                Ok(c) => s.on_command(c, &codec, mem),
                Err(_) => s.on_command(ClientCommand::Disconnect, &codec, mem),
            },

            _ = sleep_until(flood_ready), if !flood.is_empty() => {
                if let Some(l) = flood.pop() {
                    write_line(&mut w, &codec, &l).await?;
                }
            }

            _ = sleep_until(ready_at.unwrap_or_else(Instant::now)), if ready_at.is_some() => {
                s.on_ready(mem);
            }

            _ = sleep_until(s.split_due.map(Instant::from_std).unwrap_or_else(Instant::now)), if s.split_due.is_some() => {
                s.flush_splits();
            }

            _ = tick.tick() => s.on_tick(std::time::Instant::now()),
        }
    }
}

/// Read up to one line into `buf` without letting it grow past MAX_LINE.
/// Cancel-safe: partial data stays in `buf` for the next call.
async fn read_line<R: AsyncBufRead + Unpin>(
    r: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<usize> {
    let room = (MAX_LINE + 1).saturating_sub(buf.len()).max(1) as u64;
    (&mut *r).take(room).read_until(b'\n', buf).await
}

/// Write what the session produced and pass its events on. Returns the
/// session's end, if it decided to end.
async fn flush<W>(
    s: &mut Session,
    w: &mut W,
    codec: &Codec,
    flood: &mut Flood,
    ui_tx: &EventTx,
) -> Result<Option<Ended>>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    for l in std::mem::take(&mut s.out_now) {
        write_line(w, codec, &l).await?;
    }
    flood.queue.extend(s.out_queue.drain(..));
    flood.background.extend(s.out_background.drain(..));
    // Automatic traffic (WHO, CTCP replies …) can't pile up without bound.
    let excess = flood
        .background
        .len()
        .saturating_sub(super::session::BACKGROUND_CAP);
    flood.background.drain(..excess);
    for ev in std::mem::take(&mut s.events) {
        let _ = ui_tx.send(ev).await;
    }
    Ok(s.end.take())
}

async fn write_line<W>(w: &mut W, enc: &Codec, line: &str) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    // Never send raw newlines (they'd start a new protocol line).
    let clean: String = line
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
        .collect();
    w.write_all(&enc.encode(&clean)).await?;
    w.write_all(b"\r\n").await?;
    w.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tofu_pin_is_kept_for_reconnects() {
        use crate::config::{Config, Network};
        let net = Network {
            tls_verify: TlsVerify::Tofu,
            ..Network::default()
        };
        let mut p = ConnectParams::new(&Config::default(), &net);
        assert!(remember_tofu_pin(&mut p, "AA:BB"));
        assert_eq!(p.network.tls_fingerprints, vec!["aabb"]);
        // The next handshake is checked against the pin, never re-pinned.
        assert!(!remember_tofu_pin(&mut p, "cc:dd"));
        assert_eq!(p.network.tls_fingerprints.len(), 1);
    }

    /// A network saved without servers is refused once, not retried.
    #[tokio::test]
    async fn network_without_servers_is_not_retried() {
        use crate::config::{Config, Network};
        let net = Network {
            name: "DALnet".into(),
            servers: Vec::new(),
            auto_reconnect: true,
            reconnect_delay_secs: 0,
            ..Network::default()
        };
        let (cmd_tx, cmd_rx) = async_channel::unbounded::<NetCommand>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<NetEvent>();
        let identd = crate::config::Identd {
            enabled: false,
            ..Default::default()
        };
        let task = tokio::spawn(run(cmd_rx, ui_tx, identd));
        let p = ConnectParams::new(&Config::default(), &net);
        cmd_tx.send((7, ClientCommand::Connect(p))).await.unwrap();
        let (id, ev) = tokio::time::timeout(Duration::from_secs(5), ui_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(id, 7);
        assert!(
            matches!(&ev, AppEvent::Disconnected { reason } if reason.contains("no server address")),
            "{ev:?}"
        );
        // Nothing else: no connection attempt, no reconnect.
        let more = tokio::time::timeout(Duration::from_millis(1500), ui_rx.recv()).await;
        assert!(more.is_err(), "unexpected {more:?}");
        drop(cmd_tx);
        let _ = task.await;
    }

    #[test]
    fn backoff_grows_and_caps() {
        let d: Vec<u64> = (1..=8).map(|a| reconnect_delay(10, a)).collect();
        assert_eq!(d, vec![10, 20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(reconnect_delay(0, 1), 1);
        assert_eq!(reconnect_delay(600, 3), 600);
    }

    /// Drive the real I/O loop against a scripted fake server: CAP,
    /// registration, autojoin, then a dropped connection and the rejoin.
    #[tokio::test]
    async fn registers_autojoins_and_rejoins_after_reconnect() {
        use crate::config::{Config, Network, ServerAddr};
        use tokio::io::AsyncBufReadExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let net = Network {
            name: "test".into(),
            servers: vec![ServerAddr::new("127.0.0.1", port, false)],
            autojoin: vec!["#a".into()],
            reconnect_delay_secs: 1,
            flood_interval_ms: 0,
            ..Network::default()
        };
        let mut params = ConnectParams::new(&Config::default(), &net);
        params.nick = "me".into();
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let identd = crate::config::Identd {
            enabled: false,
            ..Default::default()
        };
        tokio::spawn(run(cmd_rx, ev_tx, identd));
        cmd_tx
            .send((1, ClientCommand::Connect(params)))
            .await
            .unwrap();

        let deadline = Duration::from_secs(10);
        for round in 0..2 {
            let (sock, _) = timeout(deadline, listener.accept()).await.unwrap().unwrap();
            let (r, mut w) = sock.into_split();
            let mut lines = BufReader::new(r).lines();
            macro_rules! next {
                () => {
                    timeout(deadline, lines.next_line())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap()
                };
            }
            assert_eq!(next!(), "CAP LS 302");
            // Plaintext: registration waits for the CAP reply (STS first).
            w.write_all(b":srv CAP * LS :server-time foo\r\n")
                .await
                .unwrap();
            assert_eq!(next!(), "NICK me");
            assert!(next!().starts_with("USER "));
            assert_eq!(next!(), "CAP REQ :server-time");
            w.write_all(b":srv CAP me ACK :server-time\r\n")
                .await
                .unwrap();
            assert_eq!(next!(), "CAP END");
            w.write_all(b":srv 001 me :hi\r\n:srv 376 me :end\r\n")
                .await
                .unwrap();
            let join = loop {
                let l = next!();
                if l.starts_with("JOIN") {
                    break l;
                }
            };
            if round == 0 {
                assert_eq!(join, "JOIN #a");
                w.write_all(b":me!u@h JOIN #b\r\n").await.unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
            } else {
                // #b was joined by hand before the drop: rejoined too.
                assert_eq!(join, "JOIN #a,#b");
            }
        }
        let mut seen = Vec::new();
        while let Ok((1, ev)) = ev_rx.try_recv() {
            seen.push(ev);
        }
        assert!(seen
            .iter()
            .any(|e| matches!(e, AppEvent::Registered { .. })));
        assert!(seen
            .iter()
            .any(|e| matches!(e, AppEvent::Reconnecting { attempt: 1, .. })));
        cmd_tx.send((1, ClientCommand::Disconnect)).await.unwrap();
    }

    #[tokio::test]
    async fn oversized_lines_are_capped() {
        let data = format!("{}\nPING :x\r\n", "a".repeat(MAX_LINE * 2));
        let mut r = BufReader::new(data.as_bytes());
        let mut buf = Vec::new();
        let mut reads = 0;
        loop {
            read_line(&mut r, &mut buf).await.unwrap();
            assert!(buf.len() <= MAX_LINE + 1);
            reads += 1;
            if buf.ends_with(b"\n") {
                buf.clear();
                if reads > 2 {
                    break;
                }
            } else if buf.len() > MAX_LINE {
                buf.clear();
            }
        }
    }
}
