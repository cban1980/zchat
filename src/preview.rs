//! Link previews: which links have one, and fetching it.
//!
//! Anyone in a channel can post a link, so everything here is untrusted.
//! The fetcher only speaks http(s), sends no cookies, referrer or zchat
//! version, refuses addresses that aren't on the public internet (after
//! resolving the name, on the address it then connects to, and again for
//! every redirect), and caps time and size. With a proxy, everything goes
//! through it, names included; it never falls back to a direct connection.

use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

use crate::config::{Network, ProxyType};
use crate::irc::proxy;

/// The largest image fetched, in bytes.
const MAX_IMAGE: usize = 10 * 1024 * 1024;
const MAX_JSON: usize = 64 * 1024;
const MAX_HEAD: usize = 32 * 1024;
const MAX_REDIRECTS: usize = 4;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(25);

/// A link that can have a preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Image(String),
    /// A YouTube video's id.
    YouTube(String),
    /// A Spotify track, album, …: `kind` and its id.
    Spotify {
        kind: &'static str,
        id: String,
    },
}

/// What was fetched.
#[derive(Debug)]
pub struct Fetched {
    pub image: Vec<u8>,
    /// YouTube: "title — channel"; Spotify: "title (track)".
    pub title: Option<String>,
}

/// The preview `url` can have, going by the link alone.
pub fn target(url: &str) -> Option<Target> {
    let full = if url.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www.")) {
        format!("https://{url}")
    } else {
        url.to_string()
    };
    let u = Url::parse(&full).ok()?;
    if let Some(id) = youtube_id(&u) {
        return Some(Target::YouTube(id));
    }
    if let Some((kind, id)) = spotify_item(&u) {
        return Some(Target::Spotify { kind, id });
    }
    let path = u.path.split('?').next().unwrap_or("").to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|e| path.ends_with(e))
        .then_some(Target::Image(full))
}

fn youtube_id(u: &Url) -> Option<String> {
    let host = u.host.trim_end_matches('.');
    let (path, query) = u.path.split_once('?').unwrap_or((&u.path, ""));
    let mut parts = path.split('/').filter(|s| !s.is_empty());
    let id = if host == "youtu.be" {
        parts.next()?
    } else if host == "youtube.com" || host.ends_with(".youtube.com") {
        match parts.next()? {
            "watch" => query.split('&').find_map(|q| q.strip_prefix("v="))?,
            "shorts" | "live" | "embed" => parts.next()?,
            _ => return None,
        }
    } else {
        return None;
    };
    let ok = id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| id.to_string())
}

/// `open.spotify.com/track/ID`, also with a language ("/intl-sv/track/ID").
fn spotify_item(u: &Url) -> Option<(&'static str, String)> {
    if u.host.trim_end_matches('.') != "open.spotify.com" {
        return None;
    }
    let path = u.path.split('?').next().unwrap_or("");
    let mut parts = path
        .split('/')
        .filter(|s| !s.is_empty() && !s.starts_with("intl-"));
    let kind = parts.next()?;
    let kind = ["track", "album", "artist", "playlist", "episode", "show"]
        .into_iter()
        .find(|k| *k == kind)?;
    let id = parts.next()?;
    let ok = id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric());
    ok.then(|| (kind, id.to_string()))
}

/// Is `url` on Spotify's picture servers? Its reply names the cover art's
/// address, which shouldn't lead anywhere else.
fn is_spotify_picture(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.tls
            && ["spotifycdn.com", "scdn.co"]
                .iter()
                .any(|d| u.host == *d || u.host.ends_with(&format!(".{d}")))
    })
}

/// Fetch the preview for `target`, through `net`'s proxy if it has one.
pub async fn fetch(target: &Target, net: Option<&Network>) -> Result<Fetched> {
    let work = async {
        match target {
            Target::Image(url) => Ok(Fetched {
                image: get(url, net, "image/", MAX_IMAGE).await?,
                title: None,
            }),
            Target::YouTube(id) => {
                let thumb = format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg");
                let info = format!(
                    "https://www.youtube.com/oembed?format=json&url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D{id}"
                );
                let (image, info) = tokio::join!(
                    get(&thumb, net, "image/", MAX_IMAGE),
                    get(&info, net, "application/json", MAX_JSON)
                );
                Ok(Fetched {
                    image: image?,
                    // The picture alone is still a preview.
                    title: info.ok().and_then(|j| video_title(&j)),
                })
            }
            Target::Spotify { kind, id } => {
                let info = format!(
                    "https://open.spotify.com/oembed?url=https%3A%2F%2Fopen.spotify.com%2F{kind}%2F{id}"
                );
                let info = get(&info, net, "application/json", MAX_JSON).await?;
                let v: serde_json::Value =
                    serde_json::from_slice(&info).context("unexpected reply")?;
                let cover = v["thumbnail_url"]
                    .as_str()
                    .filter(|u| is_spotify_picture(u))
                    .context("no cover art")?;
                let title = clean(v["title"].as_str().unwrap_or_default());
                Ok(Fetched {
                    image: get(cover, net, "image/", MAX_IMAGE).await?,
                    title: Some(if title.is_empty() {
                        format!("Spotify {kind}")
                    } else {
                        format!("{title} ({kind})")
                    }),
                })
            }
        }
    };
    timeout(TOTAL_TIMEOUT, work)
        .await
        .map_err(|_| anyhow!("timed out"))?
}

fn video_title(json: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(json).ok()?;
    let field = |k: &str| {
        let s = clean(v.get(k)?.as_str()?);
        (!s.is_empty()).then_some(s)
    };
    let title = field("title")?;
    Some(match field("author_name") {
        Some(a) => format!("{title} — {a}"),
        None => title,
    })
}

/// Remote text for one line of the chat: no control or text-direction
/// characters, whitespace collapsed, and not too long.
fn clean(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(*c as u32, 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0xFFFC)
        })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 100 {
        s.chars().take(99).collect::<String>() + "…"
    } else {
        s
    }
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Url {
    tls: bool,
    /// Lowercase; IPv6 without brackets.
    host: String,
    port: u16,
    /// Path and query, percent-encoded.
    path: String,
}

impl Url {
    fn parse(s: &str) -> Result<Url> {
        let (scheme, rest) = s.split_once("://").context("not a web link")?;
        let tls = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => bail!("not a web link"),
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        // "https://a.example\@b.example" and user info only serve to mislead.
        if authority.contains(['@', '\\']) {
            bail!("unusual link");
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, p) = v6.split_once(']').context("bad address")?;
            h.parse::<std::net::Ipv6Addr>().context("bad address")?;
            (h, p.strip_prefix(':'))
        } else {
            match authority.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            }
        };
        let port = match port {
            Some(p) if !p.is_empty() => p.parse().context("bad port")?,
            _ if tls => 443,
            _ => 80,
        };
        let v6 = host.contains(':');
        if host.is_empty()
            || !(v6
                || host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
        {
            bail!("unsupported host name");
        }
        Ok(Url {
            tls,
            host: host.to_ascii_lowercase(),
            port,
            path: encode_path(tail),
        })
    }

    /// Where a redirect from here to `location` leads.
    fn join(&self, location: &str) -> Result<Url> {
        let l = location.trim();
        let next = if l.contains("://") && !l.starts_with(['/', '?']) {
            Url::parse(l)?
        } else if let Some(rest) = l.strip_prefix("//") {
            Url::parse(&format!(
                "{}://{rest}",
                if self.tls { "https" } else { "http" }
            ))?
        } else {
            let path = if l.starts_with('/') {
                l.to_string()
            } else {
                let base = self.path.split('?').next().unwrap_or("/");
                format!("{}/{l}", base.rsplit_once('/').map_or("", |(d, _)| d))
            };
            Url {
                path: encode_path(&path),
                ..self.clone()
            }
        };
        if self.tls && !next.tls {
            bail!("redirected to an unencrypted link");
        }
        Ok(next)
    }

    fn host_header(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == if self.tls { 443 } else { 80 } {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }
}

/// A path (+ query) fit for a request line: starts with '/', no fragment,
/// everything outside printable ASCII percent-encoded.
fn encode_path(tail: &str) -> String {
    let tail = tail.split('#').next().unwrap_or("");
    let mut out = String::with_capacity(tail.len() + 1);
    if !tail.starts_with('/') {
        out.push('/');
    }
    for b in tail.bytes() {
        if b.is_ascii_graphic() {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Is `ip` on the public internet? A link must not make zchat poke at this
/// machine or the local network.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(crate::dcc::proto::is_private(ip)
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
                || o[0] == 0
                || o[0] >= 240
                // 192.0.0.0/24 (protocol assignments), 198.18.0.0/15 (benchmarks)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] & 0xfe) == 18))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            let embedded = |hi: u16, lo: u16| {
                let ([a, b], [c, d]) = (hi.to_be_bytes(), lo.to_be_bytes());
                is_public(IpAddr::from([a, b, c, d]))
            };
            // NAT64 and 6to4 carry an IPv4 address.
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return embedded(s[6], s[7]);
            }
            if s[0] == 0x2002 {
                return embedded(s[1], s[2]);
            }
            // Global unicast is 2000::/3; 2001:db8::/32 is documentation,
            // 2001::/32 Teredo.
            (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && (s[1] == 0xdb8 || s[1] == 0))
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

fn tls() -> Result<TlsConnector> {
    static TLS: OnceLock<TlsConnector> = OnceLock::new();
    if let Some(c) = TLS.get() {
        return Ok(c.clone());
    }
    // A default network: system CAs, no client certificate.
    let c = crate::irc::tls::connector(&Network::default(), Default::default())?;
    Ok(TLS.get_or_init(|| c).clone())
}

async fn connect(u: &Url, net: Option<&Network>) -> Result<TcpStream> {
    let literal = u.host.parse::<IpAddr>().ok();
    if literal.is_some_and(|ip| !is_public(ip)) {
        bail!("not a public address");
    }
    let Some(net) = net.filter(|n| n.proxy != ProxyType::None) else {
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((u.host.as_str(), u.port))
            .await
            .context("host not found")?
            .collect();
        let mut last = anyhow!("not a public address");
        for a in addrs.into_iter().filter(|a| is_public(a.ip())) {
            match timeout(CONNECT_TIMEOUT, TcpStream::connect(a)).await {
                Ok(Ok(s)) => return Ok(s),
                Ok(Err(e)) => last = anyhow!("can't connect: {e}"),
                Err(_) => last = anyhow!("can't connect: timed out"),
            }
        }
        return Err(last);
    };
    // The proxy resolves the name (no DNS query from here), so names that
    // can only be local are refused by name.
    if literal.is_none()
        && (!u.host.contains('.')
            || [".localhost", ".local", ".internal", ".lan", ".home.arpa"]
                .iter()
                .any(|s| u.host.trim_end_matches('.').ends_with(s))
            // "127.1" and the like: numbers some resolvers take as addresses.
            || u.host
                .trim_end_matches('.')
                .rsplit('.')
                .next()
                .is_some_and(|l| l.starts_with(|c: char| c.is_ascii_digit())))
    {
        bail!("not a public address");
    }
    let via = async {
        let mut s = TcpStream::connect((net.proxy_host.as_str(), net.proxy_port)).await?;
        let pass = net.proxy_password.as_deref().unwrap_or_default();
        let user = &net.proxy_username;
        match net.proxy {
            ProxyType::Http => proxy::http_connect(&mut s, &u.host, u.port, user, pass).await?,
            _ => proxy::socks5(&mut s, &u.host, u.port, user, pass, true).await?,
        }
        Ok::<_, anyhow::Error>(s)
    };
    timeout(CONNECT_TIMEOUT, via)
        .await
        .map_err(|_| anyhow!("the proxy timed out"))?
        .context("the network's proxy failed")
}

async fn get(url: &str, net: Option<&Network>, kind: &str, max: usize) -> Result<Vec<u8>> {
    let mut u = Url::parse(url)?;
    for _ in 0..=MAX_REDIRECTS {
        let tcp = connect(&u, net).await?;
        let s: Box<dyn Stream> = if u.tls {
            let name = ServerName::try_from(u.host.clone()).context("bad host name")?;
            let s = timeout(CONNECT_TIMEOUT, tls()?.connect(name, tcp))
                .await
                .map_err(|_| anyhow!("TLS timed out"))?
                .context("TLS failed")?;
            Box::new(s)
        } else {
            Box::new(tcp)
        };
        match request(s, &u, kind, max).await? {
            Reply::Body(b) => return Ok(b),
            Reply::Redirect(to) => u = u.join(&to)?,
        }
    }
    bail!("too many redirects")
}

#[derive(Debug, PartialEq)]
enum Reply {
    Body(Vec<u8>),
    Redirect(String),
}

/// One GET over `s`. `kind`: what the content type must start with.
async fn request<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    u: &Url,
    kind: &str,
    max: usize,
) -> Result<Reply> {
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Mozilla/5.0 (compatible; link preview)\r\n\
         Accept: {}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        u.path,
        u.host_header(),
        if kind == "image/" {
            "image/png,image/jpeg,image/gif,image/webp"
        } else {
            kind
        },
    );
    s.write_all(req.as_bytes()).await?;
    s.flush().await?;
    let mut r = BufReader::new(s);

    let mut left = MAX_HEAD;
    let status = line(&mut r, &mut left).await?;
    let code: u16 = status
        .strip_prefix("HTTP/1.")
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|c| c.parse().ok())
        .context("not a web server")?;
    let (mut length, mut chunked) = (None, false);
    let (mut ctype, mut location, mut encoding) = (String::new(), None, String::new());
    loop {
        let l = line(&mut r, &mut left).await?;
        if l.is_empty() {
            break;
        }
        let Some((name, value)) = l.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse::<usize>().ok(),
            "transfer-encoding" => chunked = value.to_ascii_lowercase().ends_with("chunked"),
            "content-type" => ctype = value.to_ascii_lowercase(),
            "content-encoding" => encoding = value.to_ascii_lowercase(),
            "location" => location = Some(value.to_string()),
            _ => {}
        }
    }
    if matches!(code, 301 | 302 | 303 | 307 | 308) {
        return Ok(Reply::Redirect(location.context("redirect to nowhere")?));
    }
    match code {
        200 => {}
        404 | 410 => bail!("not found"),
        401 | 403 => bail!("the site refused"),
        c => bail!("the site answered {c}"),
    }
    if !ctype.starts_with(kind) {
        bail!(if kind == "image/" {
            "not an image"
        } else {
            "unexpected reply"
        });
    }
    if !matches!(encoding.as_str(), "" | "identity") {
        bail!("unsupported encoding");
    }
    let too_big = || anyhow!("larger than {} MB", MAX_IMAGE / 1024 / 1024);
    let mut body = Vec::new();
    if chunked {
        loop {
            let mut left = 1024;
            let l = line(&mut r, &mut left).await?;
            let size = usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16)
                .context("bad reply")?;
            if size == 0 {
                break;
            }
            if size > max - body.len() {
                return Err(too_big());
            }
            let at = body.len();
            (&mut r).take(size as u64).read_to_end(&mut body).await?;
            if body.len() - at != size || !line(&mut r, &mut left).await?.is_empty() {
                bail!("the reply was cut off");
            }
        }
    } else if let Some(n) = length {
        if n > max {
            return Err(too_big());
        }
        r.take(n as u64).read_to_end(&mut body).await?;
        if body.len() != n {
            bail!("the reply was cut off");
        }
    } else {
        // Until the connection closes (servers often skip TLS close_notify).
        match r.take(max as u64 + 1).read_to_end(&mut body).await {
            Err(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => return Err(e.into()),
            _ => {}
        }
        if body.len() > max {
            return Err(too_big());
        }
    }
    Ok(Reply::Body(body))
}

/// One header line without its line end; `left` bytes may still be read.
async fn line<R: AsyncBufRead + Unpin>(r: &mut R, left: &mut usize) -> Result<String> {
    let mut buf = Vec::new();
    let n = r.take(*left as u64).read_until(b'\n', &mut buf).await?;
    *left -= n;
    if buf.pop() != Some(b'\n') {
        bail!("bad reply");
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Is this one of the image formats zchat shows (by its first bytes, not by
/// what the server calls it)?
pub fn is_supported_image(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG\r\n\x1a\n")
        || b.starts_with(b"\xff\xd8\xff")
        || b.starts_with(b"GIF87a")
        || b.starts_with(b"GIF89a")
        || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_with_previews() {
        let yt = |s: &str| Some(Target::YouTube(s.into()));
        for u in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://m.youtube.com/watch?t=3&v=dQw4w9WgXcQ&list=x#a",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "https://youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube.com/live/dQw4w9WgXcQ?feature=share",
            "www.youtube.com/watch?v=dQw4w9WgXcQ",
        ] {
            assert_eq!(target(u), yt("dQw4w9WgXcQ"), "{u}");
        }
        for u in [
            "https://youtube.com/@someone",
            "https://youtube.com/watch?v=short",
            "https://youtu.be/dQw4w9WgXc%2F",
            "https://notyoutube.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
            "https://evil.example\\@youtube.com/watch?v=dQw4w9WgXcQ",
            "https://example.org/page",
            "https://open.spotify.com/",
            "https://open.spotify.com/user/someone",
            "https://open.spotify.com/track/short",
            "https://open.spotify.com.evil.example/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://example.org/?f=a.png",
            "ftp://example.org/a.png",
            "file:///home/me/a.png",
        ] {
            assert_eq!(target(u), None, "{u}");
        }
        for u in [
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC?si=abc",
            "https://open.spotify.com/intl-sv/track/4uLU6hMCjMI75M1A2tKUQC",
        ] {
            let want = Target::Spotify {
                kind: "track",
                id: "4uLU6hMCjMI75M1A2tKUQC".into(),
            };
            assert_eq!(target(u), Some(want), "{u}");
        }
        assert!(is_spotify_picture(
            "https://image-cdn-fa.spotifycdn.com/image/x"
        ));
        assert!(!is_spotify_picture("https://evilspotifycdn.com/image/x"));
        assert!(!is_spotify_picture("http://i.scdn.co/image/x"));
        for u in [
            "https://example.org/a.PNG",
            "http://example.org:8080/a/b.jpeg?w=1#x",
            "https://example.org/bild%20å.webp",
        ] {
            assert_eq!(target(u), Some(Target::Image(u.into())), "{u}");
        }
    }

    #[test]
    fn urls_and_redirects() {
        let u = Url::parse("https://Example.org/a/b.png?x=ö#frag").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("example.org", 443));
        assert_eq!(u.path, "/a/b.png?x=%C3%B6");
        assert_eq!(u.host_header(), "example.org");
        assert_eq!(u.join("c.png").unwrap().path, "/a/c.png");
        assert_eq!(u.join("/c d.png").unwrap().path, "/c%20d.png");
        let other = u.join("//cdn.example/x").unwrap();
        assert_eq!((other.host.as_str(), other.tls), ("cdn.example", true));
        assert!(u.join("http://example.org/a.png").is_err());
        assert!(u.join("file:///etc/passwd").is_err());
        // Nothing in a link can add request headers.
        assert!(!encode_path("/a\r\nX: y").contains(['\r', '\n', ' ']));
        let v6 = Url::parse("http://[2606:4700::1]:81/a.png").unwrap();
        assert_eq!(v6.host_header(), "[2606:4700::1]:81");
        assert!(Url::parse("http://exa mple.org/").is_err());
    }

    #[test]
    fn only_public_addresses() {
        for ip in [
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700::1111",
            "64:ff9b::101:101",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "::7f00:1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn local_links_are_never_contacted() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        for host in [
            "127.0.0.1",
            "localhost",
            "127.1",
            "[::1]",
            "[::ffff:127.0.0.1]",
        ] {
            let r = get(&format!("http://{host}:{port}/a.png"), None, "image/", 100).await;
            assert!(r.is_err(), "{host}");
        }
        // With a proxy they aren't even asked for.
        let net = Network {
            proxy: ProxyType::Socks5,
            proxy_host: "127.0.0.1".into(),
            proxy_port: port,
            ..Default::default()
        };
        for host in ["127.0.0.1", "localhost", "127.1", "router.lan", "[::1]"] {
            let r = get(&format!("http://{host}/a.png"), Some(&net), "image/", 100).await;
            assert!(r.is_err(), "{host}");
        }
        let none = timeout(Duration::from_millis(50), l.accept()).await;
        assert!(none.is_err(), "something connected");
    }

    async fn reply(raw: &'static [u8], max: usize) -> Result<Reply> {
        let (ours, mut theirs) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            let n = theirs.read(&mut buf).await.unwrap();
            theirs.write_all(raw).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        let u = Url::parse("https://example.org/a.png").unwrap();
        let r = request(ours, &u, "image/", max).await;
        let sent = server.await.unwrap();
        assert!(sent.starts_with("GET /a.png HTTP/1.1\r\nHost: example.org\r\n"));
        assert!(!sent.to_lowercase().contains("zchat"));
        r
    }

    #[tokio::test]
    async fn http_replies() {
        let ok = |b: &[u8]| Reply::Body(b.to_vec());
        let r = reply(
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 3\r\n\r\nabcd",
            9,
        );
        assert_eq!(r.await.unwrap(), ok(b"abc"));
        let r = reply(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1;x=y\r\nc\r\n0\r\n\r\n", 9);
        assert_eq!(r.await.unwrap(), ok(b"abc"));
        let r = reply(b"HTTP/1.0 200 OK\ncontent-type: image/png\n\nabc", 9);
        assert_eq!(r.await.unwrap(), ok(b"abc"));
        let r = reply(b"HTTP/1.1 302 Found\r\nLocation: /b.png\r\n\r\n", 9);
        assert_eq!(r.await.unwrap(), Reply::Redirect("/b.png".into()));
        for bad in [
            &b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 3\r\n\r\nabc"[..],
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 99\r\n\r\nabc",
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 5\r\n\r\nabc",
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n\r\n0123456789",
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nab",
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab",
            b"HTTP/1.1 404 Not Found\r\n\r\n",
            b"220 ftp ready\r\n",
            b"",
        ] {
            assert!(reply(bad, 9).await.is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn titles_are_plain_text() {
        let j = br#"{"title":"A\u202e  b\nc <i>","author_name":"Chan"}"#;
        assert_eq!(video_title(j).as_deref(), Some("A b c <i> — Chan"));
        assert_eq!(video_title(b"nope"), None);
        assert_eq!(clean(&"x".repeat(300)).chars().count(), 100);
    }

    #[test]
    fn image_formats() {
        assert!(is_supported_image(b"\x89PNG\r\n\x1a\nxx"));
        assert!(is_supported_image(b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(!is_supported_image(b"RIFF\0\0\0\0WAVE"));
        assert!(!is_supported_image(
            b"<svg xmlns='http://www.w3.org/2000/svg'/>"
        ));
    }
}
