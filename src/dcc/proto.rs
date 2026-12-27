//! The DCC CTCP messages: parsing what peers send and formatting what we
//! send. Covers SEND (also passive/"reverse" DCC with a token), CHAT,
//! RESUME and ACCEPT, the way mIRC, HexChat, irssi and WeeChat speak them.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// A parsed `DCC …` CTCP (what follows "DCC ").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// `SEND name ip port [size [token]]`. Port 0 with a token: passive
    /// (the receiver listens and answers with its own SEND + token).
    Send {
        name: String,
        addr: IpAddr,
        port: u16,
        size: Option<u64>,
        token: Option<String>,
    },
    /// `CHAT chat ip port [token]`.
    Chat {
        addr: IpAddr,
        port: u16,
        token: Option<String>,
    },
    /// `RESUME name port position [token]`: the receiver asks to continue.
    Resume {
        name: String,
        port: u16,
        pos: u64,
        token: Option<String>,
    },
    /// `ACCEPT name port position [token]`: the sender agrees to resume.
    Accept {
        name: String,
        port: u16,
        pos: u64,
        token: Option<String>,
    },
}

impl Request {
    pub fn is_passive(&self) -> bool {
        match self {
            Request::Send { port, token, .. } | Request::Chat { port, token, .. } => {
                *port == 0 && token.is_some()
            }
            _ => false,
        }
    }
}

/// Why a DCC request couldn't be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// A kind zchat doesn't handle (TSEND, SSEND, XMIT…), uppercased.
    Unsupported(String),
    Malformed,
}

/// Split the arguments, honouring a quoted first argument (file names
/// with spaces). Returns (first, the rest split on whitespace).
fn split_args(s: &str) -> Option<(String, Vec<&str>)> {
    let s = s.trim_start();
    if let Some(r) = s.strip_prefix('"') {
        let (name, rest) = r.split_once('"')?;
        Some((name.to_string(), rest.split_whitespace().collect()))
    } else {
        let mut it = s.split_whitespace();
        let first = it.next()?.to_string();
        Some((first, it.collect()))
    }
}

/// An unquoted name may contain spaces (some clients send them so): glue
/// leading fields to the name until the rest looks like the numeric tail
/// (`ok` says whether a tail starting at that field is well-formed; it
/// has `min..=max` fields).
fn split_tail(
    name: String,
    rest: Vec<&str>,
    min: usize,
    max: usize,
    ok: impl Fn(&[&str]) -> bool,
) -> (String, Vec<&str>) {
    for i in 0..rest.len() {
        let tail = &rest[i..];
        if tail.len() < min {
            break;
        }
        if tail.len() <= max && ok(tail) {
            let mut n = name;
            for w in &rest[..i] {
                n.push(' ');
                n.push_str(w);
            }
            return (n, tail.to_vec());
        }
    }
    (name, rest)
}

fn send_tail(f: &[&str]) -> bool {
    parse_addr(f[0]).is_some()
        && f[1].parse::<u16>().is_ok()
        && f.get(2).is_none_or(|s| s.parse::<u64>().is_ok())
}

fn resume_tail(f: &[&str]) -> bool {
    f[0].parse::<u16>().is_ok() && f[1].parse::<u64>().is_ok()
}

/// Parse `args` (what follows "DCC ").
pub fn parse(args: &str) -> Result<Request, ParseError> {
    let args = args.trim();
    let (kind, rest) = args.split_once(' ').unwrap_or((args, ""));
    let kind = kind.to_ascii_uppercase();
    match kind.as_str() {
        "SEND" => {
            let quoted = rest.trim_start().starts_with('"');
            let (name, fields) = split_args(rest).ok_or(ParseError::Malformed)?;
            let (name, fields) = if quoted {
                (name, fields)
            } else {
                split_tail(name, fields, 2, 4, send_tail)
            };
            if fields.len() < 2 {
                return Err(ParseError::Malformed);
            }
            let addr = parse_addr(fields[0]).ok_or(ParseError::Malformed)?;
            let port = fields[1].parse().map_err(|_| ParseError::Malformed)?;
            let size = fields.get(2).and_then(|s| s.parse().ok());
            let token = fields.get(3).map(|s| s.to_string());
            Ok(Request::Send {
                name: clean_name(&name),
                addr,
                port,
                size,
                token,
            })
        }
        "CHAT" => {
            let f: Vec<&str> = rest.split_whitespace().collect();
            // "chat ip port [token]"; the first word is a protocol label.
            if f.len() < 3 {
                return Err(ParseError::Malformed);
            }
            let addr = parse_addr(f[1]).ok_or(ParseError::Malformed)?;
            let port = f[2].parse().map_err(|_| ParseError::Malformed)?;
            Ok(Request::Chat {
                addr,
                port,
                token: f.get(3).map(|s| s.to_string()),
            })
        }
        "RESUME" | "ACCEPT" => {
            let quoted = rest.trim_start().starts_with('"');
            let (name, fields) = split_args(rest).ok_or(ParseError::Malformed)?;
            let (name, fields) = if quoted {
                (name, fields)
            } else {
                split_tail(name, fields, 2, 3, resume_tail)
            };
            if fields.len() < 2 {
                return Err(ParseError::Malformed);
            }
            let port = fields[0].parse().map_err(|_| ParseError::Malformed)?;
            let pos = fields[1].parse().map_err(|_| ParseError::Malformed)?;
            let token = fields.get(2).map(|s| s.to_string());
            let name = clean_name(&name);
            Ok(if kind == "RESUME" {
                Request::Resume {
                    name,
                    port,
                    pos,
                    token,
                }
            } else {
                Request::Accept {
                    name,
                    port,
                    pos,
                    token,
                }
            })
        }
        other => Err(ParseError::Unsupported(
            other.chars().filter(|c| !c.is_control()).take(20).collect(),
        )),
    }
}

/// A DCC address: an IPv4 address as a decimal 32-bit number (the classic
/// form), or a literal IPv4/IPv6 address.
pub fn parse_addr(s: &str) -> Option<IpAddr> {
    if let Ok(n) = s.parse::<u32>() {
        return Some(IpAddr::V4(Ipv4Addr::from(n)));
    }
    s.parse().ok()
}

/// How an address is written in a DCC offer.
pub fn format_addr(a: IpAddr) -> String {
    match a {
        IpAddr::V4(v4) => u32::from(v4).to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => u32::from(v4).to_string(),
            None => v6.to_string(),
        },
    }
}

/// Quote a file name for an offer if it has spaces.
fn quote(name: &str) -> String {
    if name.contains(' ') {
        format!("\"{name}\"")
    } else {
        name.to_string()
    }
}

/// The CTCP body (without \x01) offering `name`.
pub fn send_offer(name: &str, addr: IpAddr, port: u16, size: u64, token: Option<&str>) -> String {
    let mut s = format!(
        "DCC SEND {} {} {port} {size}",
        quote(name),
        format_addr(addr)
    );
    if let Some(t) = token {
        s.push(' ');
        s.push_str(t);
    }
    s
}

pub fn chat_offer(addr: IpAddr, port: u16, token: Option<&str>) -> String {
    let mut s = format!("DCC CHAT chat {} {port}", format_addr(addr));
    if let Some(t) = token {
        s.push(' ');
        s.push_str(t);
    }
    s
}

pub fn resume(name: &str, port: u16, pos: u64, token: Option<&str>) -> String {
    let mut s = format!("DCC RESUME {} {port} {pos}", quote(name));
    if let Some(t) = token {
        s.push(' ');
        s.push_str(t);
    }
    s
}

pub fn accept(name: &str, port: u16, pos: u64, token: Option<&str>) -> String {
    let mut s = format!("DCC ACCEPT {} {port} {pos}", quote(name));
    if let Some(t) = token {
        s.push(' ');
        s.push_str(t);
    }
    s
}

/// A safe local file name for what a peer called `name`: no directories,
/// no control characters, not hidden, not empty, at most 200 bytes.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            if matches!(c, ':' | '*' | '?' | '<' | '>' | '|' | '"') {
                '_'
            } else {
                c
            }
        })
        .collect();
    s = s.trim().trim_start_matches('.').trim().to_string();
    if s.is_empty() {
        s = "dcc-file".into();
    }
    while s.len() > 200 {
        s.pop();
    }
    s
}

/// Is `a` an address a DCC offer may make us connect to? Not unspecified,
/// loopback, multicast or broadcast (an offer pointing there is an attempt
/// to make zchat talk to a local service). Private LAN ranges are fine.
pub fn connectable(a: SocketAddr) -> Result<(), &'static str> {
    if a.port() < 1024 {
        return Err("a privileged port (below 1024)");
    }
    let ip = match a.ip() {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        ip => ip,
    };
    let bad = match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified() || v4.is_loopback() || v4.is_multicast() || v4.is_broadcast()
        }
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_loopback() || v6.is_multicast(),
    };
    if bad {
        Err("a local or invalid address")
    } else {
        Ok(())
    }
}

/// A private, loopback or link-local address: one the other side of the
/// internet can't reach.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                // 100.64.0.0/10 (carrier-grade NAT)
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// A random token for passive DCC.
pub fn new_token() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    (u32::from_be_bytes(b) % 1_000_000_000).to_string()
}

/// Human file size, e.g. "3.2 MB".
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1000.0 && u + 1 < UNITS.len() {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_send() {
        let r = parse("SEND song.mp3 3232235777 5000 3200000").unwrap();
        assert_eq!(
            r,
            Request::Send {
                name: "song.mp3".into(),
                addr: "192.168.1.1".parse().unwrap(),
                port: 5000,
                size: Some(3_200_000),
                token: None,
            }
        );
        assert!(!r.is_passive());
        let r = parse("send \"my song.mp3\" 3232235777 0 12 77").unwrap();
        assert!(r.is_passive());
        match r {
            Request::Send { name, token, .. } => {
                assert_eq!(name, "my song.mp3");
                assert_eq!(token.as_deref(), Some("77"));
            }
            _ => panic!(),
        }
        // Unquoted name with spaces (mIRC replaces them, some don't).
        match parse("SEND my song.mp3 3232235777 5000 12").unwrap() {
            Request::Send { name, port, .. } => {
                assert_eq!(name, "my song.mp3");
                assert_eq!(port, 5000);
            }
            _ => panic!(),
        }
        // IPv6 literal.
        match parse("SEND f 2001:db8::1 5000 1").unwrap() {
            Request::Send { addr, .. } => {
                assert_eq!(addr, "2001:db8::1".parse::<IpAddr>().unwrap())
            }
            _ => panic!(),
        }
        assert_eq!(parse("SEND f"), Err(ParseError::Malformed));
        assert_eq!(parse("SEND f x 5"), Err(ParseError::Malformed));
        assert_eq!(
            parse("TSEND f 1 2 3"),
            Err(ParseError::Unsupported("TSEND".into()))
        );
    }

    #[test]
    fn parses_chat_resume_accept() {
        assert_eq!(
            parse("CHAT chat 2130706433 4000").unwrap(),
            Request::Chat {
                addr: "127.0.0.1".parse().unwrap(),
                port: 4000,
                token: None
            }
        );
        assert_eq!(
            parse("RESUME file.ext 5000 1024").unwrap(),
            Request::Resume {
                name: "file.ext".into(),
                port: 5000,
                pos: 1024,
                token: None
            }
        );
        assert_eq!(
            parse("ACCEPT \"a b\" 0 9 42").unwrap(),
            Request::Accept {
                name: "a b".into(),
                port: 0,
                pos: 9,
                token: Some("42".into())
            }
        );
    }

    #[test]
    fn round_trips() {
        let ip: IpAddr = "10.0.0.2".parse().unwrap();
        let o = send_offer("a b.txt", ip, 5001, 10, Some("7"));
        assert_eq!(o, "DCC SEND \"a b.txt\" 167772162 5001 10 7");
        assert_eq!(
            parse(o.strip_prefix("DCC ").unwrap()).unwrap(),
            Request::Send {
                name: "a b.txt".into(),
                addr: ip,
                port: 5001,
                size: Some(10),
                token: Some("7".into())
            }
        );
        assert_eq!(chat_offer(ip, 6000, None), "DCC CHAT chat 167772162 6000");
        assert_eq!(resume("x", 1, 2, None), "DCC RESUME x 1 2");
        assert_eq!(accept("x y", 0, 2, Some("t")), "DCC ACCEPT \"x y\" 0 2 t");
    }

    #[test]
    fn cleans_names() {
        assert_eq!(clean_name("../../.bashrc"), "bashrc");
        assert_eq!(clean_name("C:\\evil\\x.exe"), "x.exe");
        assert_eq!(clean_name("..."), "dcc-file");
        assert_eq!(clean_name("a\x07b\nc"), "abc");
        assert_eq!(clean_name("what?.txt"), "what_.txt");
        assert!(clean_name(&"x".repeat(500)).len() <= 200);
    }

    #[test]
    fn refuses_local_targets() {
        assert!(connectable("127.0.0.1:5000".parse().unwrap()).is_err());
        assert!(connectable("0.0.0.0:5000".parse().unwrap()).is_err());
        assert!(connectable("[::1]:5000".parse().unwrap()).is_err());
        assert!(connectable("[::ffff:127.0.0.1]:5000".parse().unwrap()).is_err());
        assert!(connectable("1.2.3.4:22".parse().unwrap()).is_err());
        assert!(connectable("192.168.1.5:5000".parse().unwrap()).is_ok());
        assert!(connectable("1.2.3.4:5000".parse().unwrap()).is_ok());
        assert!(is_private("192.168.1.5".parse().unwrap()));
        assert!(is_private("100.70.1.1".parse().unwrap()));
        assert!(!is_private("1.2.3.4".parse().unwrap()));
    }
}
