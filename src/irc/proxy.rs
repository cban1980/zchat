//! SOCKS5 (RFC 1928/1929) and HTTP CONNECT proxy handshakes over an
//! already-connected TCP stream to the proxy.

use std::net::IpAddr;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub async fn socks5(
    s: &mut TcpStream,
    host: &str,
    port: u16,
    user: &str,
    pass: &str,
    remote_dns: bool,
) -> Result<()> {
    let auth = !user.is_empty();
    // Greeting: offer "no auth" and, with credentials, user/pass.
    if auth {
        s.write_all(&[5, 2, 0, 2]).await?;
    } else {
        s.write_all(&[5, 1, 0]).await?;
    }
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.context("SOCKS5 greeting")?;
    if r[0] != 5 {
        bail!("not a SOCKS5 proxy");
    }
    match r[1] {
        0 => {}
        2 if auth => {
            if user.len() > 255 || pass.len() > 255 {
                bail!("SOCKS5 credentials too long");
            }
            let mut msg = vec![1, user.len() as u8];
            msg.extend_from_slice(user.as_bytes());
            msg.push(pass.len() as u8);
            msg.extend_from_slice(pass.as_bytes());
            s.write_all(&msg).await?;
            s.read_exact(&mut r).await.context("SOCKS5 auth")?;
            if r[1] != 0 {
                bail!("SOCKS5 proxy rejected the username/password");
            }
        }
        0xff => bail!("SOCKS5 proxy accepted none of our auth methods"),
        m => bail!("SOCKS5 proxy chose unsupported auth method {m}"),
    }

    // CONNECT request.
    let mut req = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            req.push(1);
            req.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            req.push(4);
            req.extend_from_slice(&ip.octets());
        }
        Err(_) if remote_dns => {
            if host.len() > 255 {
                bail!("hostname too long for SOCKS5");
            }
            req.push(3);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
        Err(_) => {
            let ip = tokio::net::lookup_host((host, port))
                .await?
                .next()
                .context("resolving server for SOCKS5")?
                .ip();
            match ip {
                IpAddr::V4(v4) => {
                    req.push(1);
                    req.extend_from_slice(&v4.octets());
                }
                IpAddr::V6(v6) => {
                    req.push(4);
                    req.extend_from_slice(&v6.octets());
                }
            }
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await?;

    let mut head = [0u8; 4];
    s.read_exact(&mut head)
        .await
        .context("SOCKS5 connect reply")?;
    if head[1] != 0 {
        let why = match head[1] {
            1 => "general failure",
            2 => "connection not allowed by ruleset",
            3 => "network unreachable",
            4 => "host unreachable",
            5 => "connection refused",
            6 => "TTL expired",
            7 => "command not supported",
            8 => "address type not supported",
            _ => "unknown error",
        };
        bail!("SOCKS5 proxy: {why}");
    }
    // Skip the bound address.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            l[0] as usize
        }
        _ => bail!("SOCKS5: bad address type in reply"),
    };
    let mut rest = vec![0u8; skip + 2];
    s.read_exact(&mut rest).await?;
    Ok(())
}

pub async fn http_connect(
    s: &mut TcpStream,
    host: &str,
    port: u16,
    user: &str,
    pass: &str,
) -> Result<()> {
    if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("invalid server host for the HTTP proxy");
    }
    if user.chars().chain(pass.chars()).any(|c| c.is_control()) {
        bail!("invalid characters in the proxy credentials");
    }
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nUser-Agent: zchat\r\n");
    if !user.is_empty() {
        req.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            super::codec::base64(format!("{user}:{pass}").as_bytes())
        ));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;

    // Read the response head byte-by-byte so we don't swallow IRC data.
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await? == 0 {
            bail!("HTTP proxy closed the connection");
        }
        head.push(b[0]);
        if head.len() > 16 * 1024 {
            bail!("HTTP proxy response too large");
        }
    }
    let head = String::from_utf8_lossy(&head);
    let status = head.lines().next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("200") {
        bail!("HTTP proxy refused CONNECT: {status}");
    }
    Ok(())
}
