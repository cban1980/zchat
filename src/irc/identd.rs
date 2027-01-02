//! A built-in ident server (RFC 1413). Many IRC servers ask the client's
//! machine "who owns the connection from your port A to my port B?" on TCP
//! port 113, and mark users without an answer (`~user`) or, on some IRCnet
//! servers, turn them away.
//!
//! It answers only for zchat's own IRC connections, and only to the server
//! at the other end of that connection: everything else gets `NO-USER`, so
//! it tells nobody anything they could not see on IRC already.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

/// Queries handled at once. Port 113 is open to the whole internet: without
/// a cap, idle connections (each held up to [`QUERY_TIMEOUT`]) would pile up
/// until zchat runs out of file descriptors and can't open IRC connections
/// or log files. Past the cap new connections are closed straight away.
const MAX_CONCURRENT: usize = 32;
/// How long one connection may take to ask and be answered.
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

/// One open IRC connection.
struct Conn {
    id: u64,
    local: SocketAddr,
    peer: SocketAddr,
    user: String,
}

static CONNS: Mutex<Vec<Conn>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Keeps a connection known to the ident server; dropping it forgets it.
pub struct Registration(u64);

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut c) = CONNS.lock() {
            c.retain(|c| c.id != self.0);
        }
    }
}

/// Answer ident queries for the connection `local` → `peer` with `user`.
pub fn register(local: SocketAddr, peer: SocketAddr, user: &str) -> Registration {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut c) = CONNS.lock() {
        c.push(Conn {
            id,
            local,
            peer,
            user: ident_name(user),
        });
    }
    Registration(id)
}

/// A user id as ident clients expect it: no spaces, colons or commas.
fn ident_name(user: &str) -> String {
    let s: String = user
        .chars()
        .filter(|c| c.is_ascii_graphic() && !matches!(c, ':' | ',' | '@'))
        .take(32)
        .collect();
    if s.is_empty() {
        "zchat".into()
    } else {
        s
    }
}

/// `::ffff:1.2.3.4` and `1.2.3.4` are the same peer.
fn same_ip(a: IpAddr, b: IpAddr) -> bool {
    let v4 = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    v4(a) == v4(b)
}

/// The reply to one query line ("6193, 23") from `from`.
fn answer(line: &str, from: IpAddr) -> String {
    let parsed = line.split_once(',').and_then(|(a, b)| {
        let a = a.trim().parse::<u16>().ok()?;
        let b = b.trim().parse::<u16>().ok()?;
        (a != 0 && b != 0).then_some((a, b))
    });
    let Some((ours, theirs)) = parsed else {
        return "0, 0 : ERROR : INVALID-PORT\r\n".into();
    };
    let user = CONNS.lock().ok().and_then(|c| {
        c.iter()
            .find(|c| {
                c.local.port() == ours && c.peer.port() == theirs && same_ip(c.peer.ip(), from)
            })
            .map(|c| c.user.clone())
    });
    match user {
        Some(u) => format!("{ours}, {theirs} : USERID : UNIX : {u}\r\n"),
        None => format!("{ours}, {theirs} : ERROR : NO-USER\r\n"),
    }
}

async fn handle(stream: TcpStream, from: IpAddr) {
    let (r, mut w) = stream.into_split();
    let mut line = String::new();
    // One short query per connection, answered or dropped within the timeout
    // (the reply too: a peer that never reads can't hold the slot).
    let mut r = BufReader::new(r.take(512));
    let _ = tokio::time::timeout(QUERY_TIMEOUT, async {
        if r.read_line(&mut line).await.is_ok() && !line.is_empty() {
            let _ = w.write_all(answer(&line, from).as_bytes()).await;
        }
    })
    .await;
}

/// What to say when port `port` can't be opened.
fn bind_hint(port: u16, e: &std::io::Error) -> String {
    let mut s = format!("identd: can't listen on port {port} ({e}).");
    if e.kind() == std::io::ErrorKind::PermissionDenied && port < 1024 {
        s.push_str(&format!(
            " Ports below 1024 need permission: run `sudo sysctl net.ipv4.ip_unprivileged_port_start={port}` \
             (put it in /etc/sysctl.d/ to keep it), or set identd.port to 1113 and redirect port {port} to it \
             in your firewall."
        ));
    } else if e.kind() == std::io::ErrorKind::AddrInUse {
        s.push_str(" Another ident server (oidentd, another zchat) has it: turn one of them off.");
    }
    s
}

/// Listen on `port` (IPv6 and IPv4) and answer queries until the process
/// ends. Returns why it couldn't start.
pub async fn serve(port: u16) -> Result<(), String> {
    let listener = match TcpListener::bind((std::net::Ipv6Addr::UNSPECIFIED, port)).await {
        Ok(l) => l,
        // No IPv6 on this machine: IPv4 only.
        Err(e) if e.kind() != std::io::ErrorKind::PermissionDenied => {
            TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port))
                .await
                .map_err(|e| bind_hint(port, &e))?
        }
        Err(e) => return Err(bind_hint(port, &e)),
    };
    log::info!("identd listening on port {port}");
    // An IPv6 socket doesn't take IPv4 connections on Windows.
    #[cfg(windows)]
    if listener.local_addr().is_ok_and(|a| a.is_ipv6()) {
        match TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).await {
            Ok(v4) => {
                tokio::spawn(serve_on(v4, MAX_CONCURRENT));
            }
            Err(e) => log::warn!("{}", bind_hint(port, &e)),
        }
    }
    serve_on(listener, MAX_CONCURRENT).await
}

/// Answer queries on `listener`, at most `max` at a time.
async fn serve_on(listener: TcpListener, max: usize) -> ! {
    let slots = Arc::new(Semaphore::new(max));
    loop {
        match listener.accept().await {
            Ok((s, from)) => {
                // Full: drop the connection (closing it) rather than queue it.
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                tokio::spawn(async move {
                    handle(s, from.ip()).await;
                    drop(permit);
                });
            }
            Err(e) => {
                log::warn!("identd: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_only_for_our_connections_and_their_server() {
        let server: SocketAddr = "192.0.2.7:6667".parse().unwrap();
        let reg = register("10.0.0.2:40000".parse().unwrap(), server, "zed user");
        let srv_ip = server.ip();
        assert_eq!(
            answer("40000 , 6667\r\n", srv_ip),
            "40000, 6667 : USERID : UNIX : zeduser\r\n"
        );
        // The same server seen over a v4-mapped IPv6 socket.
        assert!(answer("40000,6667", "::ffff:192.0.2.7".parse().unwrap()).contains("USERID"));
        // Someone else asking about our connection, or other ports.
        assert!(answer("40000, 6667", "198.51.100.1".parse().unwrap()).contains("NO-USER"));
        assert!(answer("40001, 6667", srv_ip).contains("NO-USER"));
        assert!(answer("hello", srv_ip).contains("INVALID-PORT"));
        assert!(answer("0, 6667", srv_ip).contains("INVALID-PORT"));
        drop(reg);
        assert!(answer("40000, 6667", srv_ip).contains("NO-USER"));
    }

    #[test]
    fn names_and_hints() {
        assert_eq!(ident_name(""), "zchat");
        assert_eq!(ident_name("a:b,c@d"), "abcd");
        let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(bind_hint(113, &e).contains("ip_unprivileged_port_start=113"));
    }

    #[tokio::test]
    async fn idle_connections_cannot_exhaust_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve_on(listener, 2));
        // Two connections that never ask hold both slots…
        let idle1 = TcpStream::connect(addr).await.unwrap();
        let idle2 = TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        // …so a third is closed at once instead of piling up.
        let mut extra = TcpStream::connect(addr).await.unwrap();
        let mut buf = [0u8; 16];
        let n = tokio::time::timeout(Duration::from_secs(2), extra.read(&mut buf))
            .await
            .expect("an over-limit connection must be closed, not held");
        assert!(matches!(n, Ok(0) | Err(_)));
        // Slots come back when the idle peers go away.
        drop((idle1, idle2));
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _reg = register(
            "127.0.0.1:42000".parse().unwrap(),
            "127.0.0.1:6667".parse().unwrap(),
            "zl",
        );
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"42000, 6667\r\n").await.unwrap();
        let mut reply = String::new();
        BufReader::new(s).read_line(&mut reply).await.unwrap();
        assert_eq!(reply, "42000, 6667 : USERID : UNIX : zl\r\n");
    }

    #[tokio::test]
    async fn serves_over_tcp() {
        // An unprivileged port stands in for 113.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        tokio::spawn(serve(port));
        let local: SocketAddr = "127.0.0.1:41000".parse().unwrap();
        let _reg = register(local, "127.0.0.1:6667".parse().unwrap(), "zq");
        let mut s = None;
        for _ in 0..50 {
            if let Ok(c) = TcpStream::connect(("127.0.0.1", port)).await {
                s = Some(c);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut s = s.expect("identd did not start");
        s.write_all(b"41000, 6667\r\n").await.unwrap();
        let mut reply = String::new();
        BufReader::new(s).read_line(&mut reply).await.unwrap();
        assert_eq!(reply, "41000, 6667 : USERID : UNIX : zq\r\n");
    }
}
