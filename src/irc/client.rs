//! The asynchronous IRC core. It runs on a dedicated Tokio runtime thread,
//! consumes [`ClientCommand`]s and produces [`AppEvent`]s.
//!
//! Per connection it handles: address-family selection, binding to a local
//! host (vhost), connect timeouts, TLS (optionally accepting invalid certs),
//! SASL PLAIN via IRCv3 CAP, alternate nicks, user modes and connect commands
//! after registration, delayed autojoin, keepalive / ping timeout, outgoing
//! flood control, rejoin-on-kick and automatic reconnects.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpSocket, TcpStream};
use tokio::time::{sleep_until, timeout, Instant};
use tokio_rustls::rustls::pki_types::ServerName;

use super::message::IrcMessage;
use super::{proxy, tls};
use crate::config::{IpFamily, ProxyType, SaslMechanism, TlsVerify};
use crate::event::{AppEvent, ClientCommand, ConnectParams, EventTx, NetCommand, NetEvent, NetId};

/// Why a session ended.
enum Ended {
    /// The user asked to quit/disconnect: don't reconnect.
    ByUser,
    /// A new Connect arrived while connected: switch to it.
    Switch(Box<ConnectParams>),
    /// The connection was lost; may reconnect.
    Lost(String),
}

/// Entry point for the Tokio thread: routes commands to one session task
/// per network, spawning sessions on `Connect` and reaping them when done.
pub async fn run(
    cmd_rx: async_channel::Receiver<NetCommand>,
    ui_tx: async_channel::Sender<NetEvent>,
) {
    let mut sessions: HashMap<NetId, async_channel::Sender<ClientCommand>> = HashMap::new();
    let (done_tx, done_rx) = async_channel::unbounded::<NetId>();
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Ok((id, cmd)) = cmd else { return };
                // Forward to a live session; if it just died, fall through.
                if let Some(tx) = sessions.get(&id) {
                    match tx.send(cmd).await {
                        Ok(()) => continue,
                        Err(async_channel::SendError(c)) => {
                            sessions.remove(&id);
                            if let ClientCommand::Connect(p) = c {
                                spawn_session(id, p, &mut sessions, &ui_tx, &done_tx);
                            }
                            continue;
                        }
                    }
                }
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
        while let Some(p) = next.take() {
            next = session(p, &rx, &etx).await;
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
) -> Option<ConnectParams> {
    let net = params.network.clone();
    let mut attempt: u32 = 0;
    loop {
        let ended = match connect_and_serve(&params, cmd_rx, ui_tx).await {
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
            Ended::Lost(reason) => {
                let _ = ui_tx.send(AppEvent::Disconnected { reason }).await;
                // Failover: next attempt uses the next server in the list.
                params.rotate();
            }
        }

        attempt += 1;
        if !net.auto_reconnect
            || (net.reconnect_max_attempts > 0 && attempt > net.reconnect_max_attempts)
        {
            return None;
        }
        let delay = net.reconnect_delay_secs.max(1);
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

async fn connect_and_serve(
    params: &ConnectParams,
    cmd_rx: &async_channel::Receiver<ClientCommand>,
    ui_tx: &EventTx,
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
        return serve(tcp, params, cmd_rx, ui_tx).await;
    }

    let seen: tls::SeenSlot = Default::default();
    let connector = tls::connector(net, seen.clone())?;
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
    if net.tls_verify == TlsVerify::Tofu
        && net
            .tls_fingerprints
            .iter()
            .all(|f| tls::normalize_fp(f).is_empty())
    {
        let _ = ui_tx
            .send(AppEvent::CertTrusted {
                network: net.name.clone(),
                fingerprint: snapshot.fingerprint.clone(),
            })
            .await;
    }
    serve(stream, params, cmd_rx, ui_tx).await
}

/// Open the TCP stream to the server, directly or through the configured proxy.
async fn open_tcp(params: &ConnectParams) -> Result<TcpStream> {
    let net = &params.network;
    let srv = params.server();
    match net.proxy {
        ProxyType::None => connect_tcp(&srv.host, srv.port, params).await,
        kind => {
            let mut s = connect_tcp(&net.proxy_host, net.proxy_port, params)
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
async fn connect_tcp(host: &str, port: u16, params: &ConnectParams) -> Result<TcpStream> {
    let net = &params.network;
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((h, port))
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
/// out immediately, after that one line per `interval`.
struct Flood {
    queue: VecDeque<String>,
    clock: Instant,
    burst: u32,
    interval: Duration,
}

impl Flood {
    fn new(burst: u32, interval_ms: u64) -> Self {
        Flood {
            queue: VecDeque::new(),
            clock: Instant::now(),
            burst: burst.max(1),
            interval: Duration::from_millis(interval_ms),
        }
    }
    /// When the next queued line may be sent.
    fn ready_at(&self) -> Instant {
        let window = self.interval * self.burst;
        if self.clock <= Instant::now() + window {
            Instant::now()
        } else {
            self.clock - window
        }
    }
    fn mark_sent(&mut self) {
        self.clock = self.clock.max(Instant::now()) + self.interval;
    }
}

struct Reg {
    nick: String,
    alt_index: usize,
    registered: bool,
    /// CAP negotiation in progress (we owe the server a `CAP END`).
    cap_open: bool,
    /// Capabilities accumulated from a multi-line `CAP LS`.
    ls: Vec<String>,
    /// Capabilities the server acknowledged.
    acked: Vec<String>,
    autojoin_at: Option<Instant>,
}

async fn serve<S>(
    stream: S,
    params: &ConnectParams,
    cmd_rx: &async_channel::Receiver<ClientCommand>,
    ui_tx: &EventTx,
) -> Result<Ended>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let net = &params.network;
    let srv = params.server();
    let codec = Codec::new(&net.encoding, &net.fallback_encoding);
    let enc = &codec;
    let (read_half, mut w) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let mut buf: Vec<u8> = Vec::with_capacity(1024);

    let mut flood = Flood::new(net.flood_burst, net.flood_interval_ms);
    let mut reg = Reg {
        nick: params.nick.clone(),
        alt_index: 0,
        registered: false,
        cap_open: true,
        ls: Vec::new(),
        acked: Vec::new(),
        autojoin_at: None,
    };

    // ---- Registration (IRCv3 CAP negotiation first; servers without CAP ignore it) ----
    write_line(&mut w, enc, "CAP LS 302").await?;
    if let Some(pass) = srv.password.as_deref().filter(|p| !p.is_empty()) {
        write_line(&mut w, enc, &format!("PASS {pass}")).await?;
    }
    write_line(&mut w, enc, &format!("NICK {}", reg.nick)).await?;
    write_line(
        &mut w,
        enc,
        &format!("USER {} 0 * :{}", params.username, params.realname),
    )
    .await?;

    let ping_timeout = Duration::from_secs(net.ping_timeout_secs.max(30));
    let mut last_rx = Instant::now();
    let mut ping_sent = false;
    let mut tick = tokio::time::interval(Duration::from_secs(5));

    loop {
        let flood_ready = flood.ready_at();
        let autojoin_at = reg.autojoin_at;
        tokio::select! {
            res = reader.read_until(b'\n', &mut buf) => {
                let n = res.context("reading from server")?;
                if n == 0 {
                    return Ok(Ended::Lost("server closed the connection".into()));
                }
                last_rx = Instant::now();
                ping_sent = false;
                let line = enc.decode(&buf);
                buf.clear();
                if let Some(msg) = IrcMessage::parse(&line) {
                    if let Some(end) = handle_protocol(&msg, params, &mut reg, &mut w, enc, &mut flood, ui_tx).await? {
                        return Ok(end);
                    }
                    dispatch_inbound(&msg, params, ui_tx).await;
                }
            }

            cmd = cmd_rx.recv() => match cmd {
                Ok(ClientCommand::Connect(p)) => {
                    write_line(&mut w, enc, &format!("QUIT :{}", params.quit_message)).await.ok();
                    return Ok(Ended::Switch(Box::new(p)));
                }
                Ok(ClientCommand::Disconnect) => {
                    write_line(&mut w, enc, &format!("QUIT :{}", params.quit_message)).await.ok();
                    return Ok(Ended::ByUser);
                }
                Ok(ClientCommand::Quit(reason)) => {
                    let r = reason.unwrap_or_else(|| params.quit_message.clone());
                    write_line(&mut w, enc, &format!("QUIT :{r}")).await.ok();
                    return Ok(Ended::ByUser);
                }
                Ok(other) => {
                    for l in split_command(&other, enc) {
                        flood.queue.push_back(l);
                    }
                }
                Err(_) => return Ok(Ended::ByUser),
            },

            _ = sleep_until(flood_ready), if !flood.queue.is_empty() => {
                if let Some(l) = flood.queue.pop_front() {
                    write_line(&mut w, enc, &l).await?;
                    flood.mark_sent();
                }
            }

            _ = sleep_until(autojoin_at.unwrap_or_else(Instant::now)), if autojoin_at.is_some() => {
                reg.autojoin_at = None;
                for ch in net.autojoin.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
                    flood.queue.push_back(format!("JOIN {ch}"));
                }
            }

            _ = tick.tick() => {
                let idle = last_rx.elapsed();
                if idle > ping_timeout {
                    return Ok(Ended::Lost(format!("ping timeout ({}s)", ping_timeout.as_secs())));
                }
                if idle > ping_timeout / 2 && !ping_sent {
                    write_line(&mut w, enc, &format!("PING :zchat-{}", srv.host)).await?;
                    ping_sent = true;
                }
            }
        }
    }
}

/// Protocol-level reactions that must happen inside the core (not the UI).
async fn handle_protocol<W>(
    msg: &IrcMessage,
    params: &ConnectParams,
    reg: &mut Reg,
    w: &mut W,
    enc: &Codec,
    flood: &mut Flood,
    ui_tx: &EventTx,
) -> Result<Option<Ended>>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let net = &params.network;
    let srv = params.server();
    match msg.command.as_str() {
        "PING" => {
            let token = msg.last_param().unwrap_or("");
            write_line(w, enc, &format!("PONG :{token}")).await?;
        }
        // ---- IRCv3 capability negotiation (+ SASL, STS) ----
        "CAP" => {
            let sub = msg.param(1).unwrap_or("").to_ascii_uppercase();
            let caps = msg.last_param().unwrap_or("");
            let want_sasl = net.sasl != SaslMechanism::None;
            match sub.as_str() {
                "LS" | "NEW" => {
                    reg.ls.extend(caps.split_whitespace().map(String::from));
                    // "CAP * LS * :…" means more lines follow.
                    if sub == "LS" && msg.param(2) == Some("*") {
                        return Ok(None);
                    }
                    let offered = std::mem::take(&mut reg.ls);
                    // STS: a plaintext server advertising a TLS port.
                    if !srv.tls && net.sts {
                        if let Some(port) = offered.iter().find_map(|c| sts_port(c)) {
                            let _ = ui_tx
                                .send(AppEvent::StsUpgrade {
                                    network: net.name.clone(),
                                    host: srv.host.clone(),
                                    port,
                                })
                                .await;
                            write_line(w, enc, "QUIT :STS upgrade").await.ok();
                            let mut p = params.clone();
                            let i = p.server_index % p.network.servers.len().max(1);
                            if let Some(s) = p.network.servers.get_mut(i) {
                                s.tls = true;
                                s.port = port;
                            }
                            return Ok(Some(Ended::Switch(Box::new(p))));
                        }
                    }
                    let name = |c: &str| c.split('=').next().unwrap_or(c).to_string();
                    let mut req: Vec<String> = offered
                        .iter()
                        .map(|c| name(c))
                        .filter(|c| {
                            net.ircv3_caps
                                .iter()
                                .any(|w| w.trim().eq_ignore_ascii_case(c))
                                && !reg.acked.contains(c)
                        })
                        .collect();
                    if want_sasl
                        && offered.iter().any(|c| name(c) == "sasl")
                        && !reg.acked.iter().any(|c| c == "sasl")
                    {
                        req.push("sasl".into());
                    } else if want_sasl && sub == "LS" {
                        let _ = ui_tx
                            .send(AppEvent::Sasl {
                                ok: false,
                                message: "server does not offer SASL".into(),
                            })
                            .await;
                    }
                    if req.is_empty() {
                        if sub == "LS" {
                            end_cap(w, enc, reg).await?;
                        }
                    } else {
                        write_line(w, enc, &format!("CAP REQ :{}", req.join(" "))).await?;
                    }
                }
                "ACK" => {
                    let got: Vec<String> = caps
                        .split_whitespace()
                        .map(|c| c.trim_start_matches(['-', '~', '=']).to_string())
                        .collect();
                    let sasl_now = got.iter().any(|c| c == "sasl") && want_sasl && !reg.registered;
                    reg.acked.extend(got);
                    if sasl_now {
                        let mech = match net.sasl {
                            SaslMechanism::External => "EXTERNAL",
                            _ => "PLAIN",
                        };
                        write_line(w, enc, &format!("AUTHENTICATE {mech}")).await?;
                    } else {
                        end_cap(w, enc, reg).await?;
                    }
                }
                "NAK" => end_cap(w, enc, reg).await?,
                "DEL" => {
                    let gone: Vec<&str> = caps.split_whitespace().collect();
                    reg.acked.retain(|c| !gone.contains(&c.as_str()));
                }
                _ => {}
            }
        }
        "AUTHENTICATE" if msg.param(0) == Some("+") => {
            match net.sasl {
                SaslMechanism::Plain => {
                    let account = if net.sasl_account.is_empty() {
                        &params.nick
                    } else {
                        &net.sasl_account
                    };
                    let pw = net.sasl_password.clone().unwrap_or_default();
                    let payload = base64(format!("{account}\0{account}\0{pw}").as_bytes());
                    // AUTHENTICATE payloads are chunked at 400 bytes.
                    for chunk in payload.as_bytes().chunks(400) {
                        write_line(
                            w,
                            enc,
                            &format!("AUTHENTICATE {}", std::str::from_utf8(chunk).unwrap_or("")),
                        )
                        .await?;
                    }
                    if payload.len() % 400 == 0 {
                        write_line(w, enc, "AUTHENTICATE +").await?;
                    }
                }
                _ => write_line(w, enc, "AUTHENTICATE +").await?,
            }
        }
        "903" => {
            let _ = ui_tx
                .send(AppEvent::Sasl {
                    ok: true,
                    message: "SASL authentication successful".into(),
                })
                .await;
            end_cap(w, enc, reg).await?;
        }
        "902" | "904" | "905" | "906" | "908" => {
            let why = msg.last_param().unwrap_or("SASL failed").to_string();
            let _ = ui_tx
                .send(AppEvent::Sasl {
                    ok: false,
                    message: why,
                })
                .await;
            end_cap(w, enc, reg).await?;
        }

        // ---- Nick in use during registration ----
        "433" | "432" if !reg.registered => {
            let tried = reg.nick.clone();
            let next = match params.alt_nicks.get(reg.alt_index) {
                Some(n) if !n.trim().is_empty() => {
                    reg.alt_index += 1;
                    n.trim().to_string()
                }
                _ => format!("{tried}_"),
            };
            reg.nick = next.clone();
            write_line(w, enc, &format!("NICK {next}")).await?;
            let _ = ui_tx.send(AppEvent::NickInUse { tried, next }).await;
        }

        // ---- Welcome: modes, connect commands, autojoin ----
        "001" => {
            reg.registered = true;
            if let Some(n) = msg.param(0) {
                reg.nick = n.to_string();
            }
            let modes = net.user_modes.trim();
            if !modes.is_empty() {
                flood.queue.push_back(format!("MODE {} {modes}", reg.nick));
            }
            for c in net
                .connect_commands
                .iter()
                .map(|c| c.trim())
                .filter(|c| !c.is_empty())
            {
                if let Some(cmd) = c.strip_prefix('/') {
                    let _ = ui_tx.send(AppEvent::RunCommand(cmd.to_string())).await;
                } else {
                    flood.queue.push_back(c.to_string());
                }
            }
            reg.autojoin_at = Some(Instant::now() + Duration::from_secs(net.autojoin_delay_secs));
        }
        "NICK" => {
            if msg
                .source_nick()
                .is_some_and(|n| n.eq_ignore_ascii_case(&reg.nick))
            {
                if let Some(new) = msg.param(0) {
                    reg.nick = new.to_string();
                }
            }
        }
        "KICK"
            if net.rejoin_on_kick
                && msg
                    .param(1)
                    .is_some_and(|n| n.eq_ignore_ascii_case(&reg.nick)) =>
        {
            if let Some(ch) = msg.param(0) {
                flood.queue.push_back(format!("JOIN {ch}"));
            }
        }
        _ => {}
    }
    Ok(None)
}

/// Parse an STS capability value (`sts=port=6697,duration=…`) into its port.
fn sts_port(cap: &str) -> Option<u16> {
    let value = cap.strip_prefix("sts=")?;
    value
        .split(',')
        .find_map(|kv| kv.strip_prefix("port="))
        .and_then(|p| p.parse().ok())
}

async fn end_cap<W>(w: &mut W, enc: &Codec, reg: &mut Reg) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    if reg.cap_open {
        reg.cap_open = false;
        write_line(w, enc, "CAP END").await?;
    }
    Ok(())
}

async fn write_line<W>(w: &mut W, enc: &Codec, line: &str) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    // Never send raw newlines (they'd start a new protocol line).
    let clean: String = line.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    w.write_all(&enc.encode(&clean)).await?;
    w.write_all(b"\r\n").await?;
    w.flush().await?;
    Ok(())
}

/// Per-connection text codec. UTF-8 by default; any WHATWG encoding label
/// works. With UTF-8, invalid lines are decoded with the fallback encoding
/// (CP1252 by default), so legacy clients' text still shows up correctly.
pub(crate) struct Codec {
    enc: &'static encoding_rs::Encoding,
    fallback: &'static encoding_rs::Encoding,
}

impl Codec {
    pub fn new(label: &str, fallback: &str) -> Codec {
        let get = |l: &str, d| encoding_rs::Encoding::for_label(l.trim().as_bytes()).unwrap_or(d);
        Codec {
            enc: get(label, encoding_rs::UTF_8),
            fallback: get(fallback, encoding_rs::WINDOWS_1252),
        }
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        if self.enc == encoding_rs::UTF_8 {
            if let Ok(s) = std::str::from_utf8(trimmed) {
                return s.to_string();
            }
            return self
                .fallback
                .decode_without_bom_handling(trimmed)
                .0
                .into_owned();
        }
        self.enc.decode_without_bom_handling(trimmed).0.into_owned()
    }

    /// Encode for the wire; characters the encoding can't represent become '?'.
    pub fn encode(&self, s: &str) -> Vec<u8> {
        if self.enc == encoding_rs::UTF_8 {
            return s.as_bytes().to_vec();
        }
        let mut encoder = self.enc.new_encoder();
        let mut out = Vec::with_capacity(s.len() * 2);
        let mut rest = s;
        loop {
            let need = encoder
                .max_buffer_length_from_utf8_without_replacement(rest.len())
                .unwrap_or(rest.len() * 4)
                + 8;
            let start = out.len();
            out.resize(start + need, 0);
            let (res, read, written) =
                encoder.encode_from_utf8_without_replacement(rest, &mut out[start..], true);
            out.truncate(start + written);
            rest = &rest[read..];
            match res {
                encoding_rs::EncoderResult::InputEmpty => break,
                encoding_rs::EncoderResult::OutputFull => continue,
                encoding_rs::EncoderResult::Unmappable(_) => out.push(b'?'),
            }
        }
        out
    }

    /// Encoded byte length of `s`.
    pub fn len(&self, s: &str) -> usize {
        if self.enc == encoding_rs::UTF_8 {
            s.len()
        } else {
            self.encode(s).len()
        }
    }
}

/// Chars that must stay attached to the previous char (emoji sequences,
/// combining marks), so a split never lands just before them.
fn joins_previous(c: char) -> bool {
    matches!(c as u32,
        0x200D            // zero-width joiner
        | 0xFE00..=0xFE0F // variation selectors (emoji presentation)
        | 0x1F3FB..=0x1F3FF // skin tones
        | 0x20E3          // combining keycap
        | 0xE0020..=0xE007F // tag sequences (subdivision flags)
        | 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF // combining marks
    )
}

/// Split `text` into pieces whose encoded size is at most `budget` bytes,
/// never inside a character, emoji ZWJ sequence, flag pair or combining
/// sequence; prefers breaking at spaces near the end.
pub(crate) fn split_text(text: &str, budget: usize, codec: &Codec) -> Vec<String> {
    let budget = budget.max(16);
    if codec.len(text) <= budget {
        return vec![text.to_string()];
    }
    // Cluster boundaries (approximation of extended grapheme clusters).
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut bounds = vec![0usize];
    let mut prev_zwj = false;
    let mut ri_run = 0; // regional indicators pair up into flags
    for (i, &(off, c)) in chars.iter().enumerate().skip(1) {
        let is_ri = (0x1F1E6..=0x1F1FF).contains(&(c as u32));
        let prev_ri = (0x1F1E6..=0x1F1FF).contains(&(chars[i - 1].1 as u32));
        ri_run = if prev_ri { ri_run + 1 } else { 0 };
        let glue = joins_previous(c) || prev_zwj || (is_ri && prev_ri && ri_run % 2 == 1);
        if !glue {
            bounds.push(off);
        }
        prev_zwj = c == '\u{200D}';
    }
    bounds.push(text.len());

    let mut out = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        // Furthest cluster boundary that fits.
        let mut best = None;
        let mut best_space = None;
        for &b in bounds.iter().filter(|&&b| b > start) {
            if codec.len(&text[start..b]) > budget {
                break;
            }
            best = Some(b);
            if text[..b].ends_with(' ') {
                best_space = Some(b);
            }
        }
        let end = match (best, best_space) {
            (Some(b), Some(sp)) if sp > start && (sp - start) * 10 >= (b - start) * 7 => sp,
            (Some(b), _) => b,
            // A single cluster bigger than the budget: send it whole.
            (None, _) => *bounds.iter().find(|&&b| b > start).unwrap_or(&text.len()),
        };
        let piece = text[start..end].trim_end_matches(' ');
        if !piece.is_empty() {
            out.push(piece.to_string());
        }
        start = end;
    }
    out
}

/// Turn a command into protocol lines, splitting long messages so each line
/// stays under the 512-byte limit (leaving room for the server's prefix).
fn split_command(cmd: &ClientCommand, codec: &Codec) -> Vec<String> {
    // ":nick!user@host " can be up to ~100 bytes when relayed.
    const RELAY_PREFIX: usize = 100;
    let pieces = |verb: &str, target: &str, text: &str, wrap: (&str, &str)| -> Vec<String> {
        let overhead = verb.len() + 1 + target.len() + 2 + wrap.0.len() + wrap.1.len();
        let budget = 510usize.saturating_sub(RELAY_PREFIX + overhead);
        split_text(text, budget, codec)
            .into_iter()
            .map(|t| format!("{verb} {target} :{}{t}{}", wrap.0, wrap.1))
            .collect()
    };
    match cmd {
        ClientCommand::Privmsg { target, text } => {
            if let Some(action) = text
                .strip_prefix("\x01ACTION ")
                .and_then(|t| t.strip_suffix('\x01'))
            {
                pieces("PRIVMSG", target, action, ("\x01ACTION ", "\x01"))
            } else if text.starts_with('\x01') {
                vec![format!("PRIVMSG {target} :{text}")]
            } else {
                pieces("PRIVMSG", target, text, ("", ""))
            }
        }
        ClientCommand::Notice { target, text } if !text.starts_with('\x01') => {
            pieces("NOTICE", target, text, ("", ""))
        }
        other => other.to_line().into_iter().collect(),
    }
}

pub(crate) fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Inbound -> AppEvent
// ---------------------------------------------------------------------------

async fn dispatch_inbound(msg: &IrcMessage, params: &ConnectParams, ui_tx: &EventTx) {
    let nick = msg.source_nick().unwrap_or("").to_string();
    let p = |i: usize| msg.param(i).unwrap_or("").to_string();
    let trailing = || msg.trailing.clone().unwrap_or_default();
    let mask = || msg.prefix.clone().unwrap_or_default();

    let event = match msg.command.as_str() {
        // Handled entirely in the core.
        "PING" | "PONG" | "CAP" | "AUTHENTICATE" | "900" | "903" | "904" | "905" | "906"
        | "908" => return,
        "PRIVMSG" => Some(AppEvent::Privmsg {
            from: nick,
            mask: mask(),
            target: p(0),
            text: trailing(),
        }),
        "NOTICE" => Some(AppEvent::Notice {
            from: nick,
            mask: mask(),
            target: p(0),
            text: trailing(),
        }),
        "JOIN" => Some(AppEvent::Join {
            who: nick,
            channel: p(0),
            mask: mask(),
        }),
        "PART" => Some(AppEvent::Part {
            who: nick,
            channel: p(0),
            reason: msg
                .trailing
                .clone()
                .filter(|_| msg.params.len() > 1 || msg.trailing.is_some()),
        }),
        "QUIT" => Some(AppEvent::Quit {
            who: nick,
            reason: msg.trailing.clone(),
        }),
        "NICK" => Some(AppEvent::NickChange {
            old: nick,
            new: p(0),
        }),
        // IRCv3 state notifications we track silently or show briefly.
        "ACCOUNT" | "CHGHOST" | "SETNAME" | "BATCH" | "TAGMSG" => return,
        "AWAY" => Some(AppEvent::Away {
            who: nick,
            message: msg.trailing.clone(),
        }),
        "INVITE" => Some(AppEvent::Invite {
            from: nick,
            channel: msg.last_param().unwrap_or("").to_string(),
        }),
        "KICK" => Some(AppEvent::Kick {
            channel: p(0),
            who: p(1),
            by: nick,
            reason: msg.trailing.clone(),
        }),
        "MODE" => {
            let modes = msg
                .params
                .iter()
                .skip(1)
                .cloned()
                .chain(msg.trailing.clone())
                .collect::<Vec<_>>()
                .join(" ");
            Some(AppEvent::Mode {
                target: p(0),
                by: if nick.is_empty() {
                    msg.prefix.clone().unwrap_or_default()
                } else {
                    nick
                },
                modes,
            })
        }
        "TOPIC" => Some(AppEvent::Topic {
            channel: p(0),
            topic: trailing(),
        }),
        "332" => Some(AppEvent::Topic {
            channel: p(1),
            topic: trailing(),
        }),
        "353" => Some(AppEvent::Names {
            channel: p(2),
            // userhost-in-names sends nick!user@host; keep just the nick.
            names: trailing()
                .split_whitespace()
                .map(|n| n.split('!').next().unwrap_or(n).to_string())
                .collect(),
        }),
        "001" => Some(AppEvent::Registered {
            server: params.server().host,
            nick: p(0),
        }),
        "433" | "432" => None, // reported via NickInUse during registration; shown as numeric after
        other => match other.parse::<u16>() {
            Ok(code) => {
                let mut parts: Vec<String> = msg.params.iter().skip(1).cloned().collect();
                if let Some(t) = &msg.trailing {
                    parts.push(t.clone());
                }
                Some(AppEvent::Numeric {
                    code,
                    text: parts.join(" "),
                })
            }
            Err(_) => Some(AppEvent::ServerText(render_raw(msg))),
        },
    };
    let event = event.or_else(|| {
        // 432/433 after registration: surface as a normal numeric.
        msg.command
            .parse::<u16>()
            .ok()
            .map(|code| AppEvent::Numeric {
                code,
                text: msg
                    .params
                    .iter()
                    .skip(1)
                    .cloned()
                    .chain(msg.trailing.clone())
                    .collect::<Vec<_>>()
                    .join(" "),
            })
    });
    if let Some(ev) = event {
        let _ = ui_tx.send(ev).await;
    }
}

fn render_raw(msg: &IrcMessage) -> String {
    let mut s = String::new();
    if let Some(p) = &msg.prefix {
        s.push(':');
        s.push_str(p);
        s.push(' ');
    }
    s.push_str(&msg.command);
    for p in &msg.params {
        s.push(' ');
        s.push_str(p);
    }
    if let Some(t) = &msg.trailing {
        s.push_str(" :");
        s.push_str(t);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(
            base64(b"jilles\0jilles\0sesame"),
            "amlsbGVzAGppbGxlcwBzZXNhbWU="
        );
    }

    #[test]
    fn codec_utf8_with_fallback() {
        let c = Codec::new("UTF-8", "windows-1252");
        assert_eq!(c.decode(b"hej \xf0\x9f\x98\x80\r\n"), "hej 😀");
        assert_eq!(c.decode(b"r\xe4ksm\xf6rg\xe5s \x80\r\n"), "räksmörgås €");
    }

    #[test]
    fn codec_legacy_encodings() {
        let c = Codec::new("KOI8-R", "");
        let bytes = c.encode("привет");
        assert_eq!(c.decode(&bytes), "привет");
        let l1 = Codec::new("ISO-8859-1", "");
        assert_eq!(l1.encode("å😀"), vec![0xe5, b'?']);
        let sj = Codec::new("Shift_JIS", "");
        assert_eq!(sj.decode(&sj.encode("こんにちは")), "こんにちは");
    }

    #[test]
    fn split_never_breaks_emoji_sequences() {
        let c = Codec::new("UTF-8", "");
        let family = "👨\u{200D}👩\u{200D}👧"; // 18 bytes
        let flag = "🇸🇪"; // 8 bytes
        let text = format!("{family}{flag}{family}{flag}👍🏽 hello wörld");
        for budget in 16..40 {
            let parts = split_text(&text, budget, &c);
            assert_eq!(
                parts.concat().replace(' ', ""),
                text.replace(' ', ""),
                "budget {budget}"
            );
            for p in &parts {
                assert!(
                    !p.starts_with('\u{200D}') && !p.starts_with('\u{1F3FD}'),
                    "bad split {p:?}"
                );
                assert_eq!(
                    p.chars()
                        .filter(|c| (0x1F1E6..=0x1F1FF).contains(&(*c as u32)))
                        .count()
                        % 2,
                    0,
                    "split flag {p:?}"
                );
            }
        }
    }

    #[test]
    fn long_messages_are_split_under_the_limit() {
        let c = Codec::new("UTF-8", "");
        let text = "ä".repeat(600);
        let lines = split_command(
            &ClientCommand::Privmsg {
                target: "#chan".into(),
                text: text.clone(),
            },
            &c,
        );
        assert!(lines.len() > 1);
        for l in &lines {
            assert!(l.len() + 100 + 2 <= 512, "{}", l.len());
        }
        let action = split_command(
            &ClientCommand::Privmsg {
                target: "#c".into(),
                text: format!("\x01ACTION {text}\x01"),
            },
            &c,
        );
        assert!(action
            .iter()
            .all(|l| l.contains("\x01ACTION ") && l.ends_with('\x01')));
    }
}
