//! Spec-level tests of the I/O-free IRC state machine (`zchat::irc::session`),
//! through its public API only. The end-to-end versions (real sockets, TLS,
//! IPv6) live in tests/integration/*.py against tools/fakeircd.

use zchat::config::{Config, Identity, Network, SaslMechanism, ServerAddr};
use zchat::event::{AppEvent, ClientCommand, ConnectParams};
use zchat::irc::codec::Codec;
use zchat::irc::message::IrcMessage;
use zchat::irc::session::{message_lines, Memory, Session};

fn net(name: &str, tls: bool) -> Network {
    Network {
        name: name.into(),
        servers: vec![ServerAddr::new(
            "irc.test",
            if tls { 6697 } else { 6667 },
            tls,
        )],
        autojoin: vec!["#test".into()],
        ..Network::default()
    }
}

fn params(n: &Network) -> ConnectParams {
    let mut cfg = Config::default();
    cfg.identity = Identity {
        nick: "zq".into(),
        alt_nicks: vec!["zq2".into()],
        username: "zqu".into(),
        realname: "Zed Q".into(),
        ..cfg.identity.clone()
    };
    cfg.networks = vec![n.clone()];
    ConnectParams::new(&cfg, n)
}

fn feed(s: &mut Session, m: &mut Memory, lines: &[&str]) {
    for l in lines {
        s.on_message(
            &IrcMessage::parse(l).unwrap_or_else(|| panic!("parse {l}")),
            m,
        );
    }
}

fn all_out(s: &mut Session) -> Vec<String> {
    let mut v: Vec<String> = std::mem::take(&mut s.out_now);
    v.append(&mut s.out_queue);
    v.append(&mut s.out_background);
    v
}

/// Register with the given CAP LS offer; returns everything sent so far.
fn register(n: Network, caps: &str) -> (Session, Memory, Vec<String>) {
    let mut m = Memory::default();
    let mut s = Session::new(params(&n), &m);
    s.start();
    feed(&mut s, &mut m, &[&format!(":srv CAP * LS :{caps}")]);
    let mut sent = all_out(&mut s);
    let req = sent.iter().find(|l| l.starts_with("CAP REQ")).cloned();
    if let Some(req) = req {
        let acked = req.trim_start_matches("CAP REQ :").to_string();
        feed(&mut s, &mut m, &[&format!(":srv CAP zq ACK :{acked}")]);
    }
    feed(
        &mut s,
        &mut m,
        &[
            ":srv 001 zq :Welcome",
            ":srv 005 zq PREFIX=(ov)@+ CHANTYPES=# MONITOR=100 CHATHISTORY=100 WHOX :are supported",
            ":srv 376 zq :End of MOTD",
        ],
    );
    s.on_ready(&mut m);
    sent.extend(all_out(&mut s));
    (s, m, sent)
}

const MODERN: &str = "batch server-time message-tags echo-message cap-notify draft/chathistory \
                      multi-prefix away-notify extended-join userhost-in-names account-notify";

#[test]
fn modern_caps_requested() {
    let (s, _, sent) = register(net("a", true), MODERN);
    let req = sent
        .iter()
        .find(|l| l.starts_with("CAP REQ"))
        .expect("CAP REQ");
    for cap in [
        "batch",
        "server-time",
        "message-tags",
        "echo-message",
        "multi-prefix",
    ] {
        assert!(req.contains(cap), "{cap} not requested: {req}");
    }
    assert!(s.registered);
    assert!(sent.iter().any(|l| l == "CAP END"));
}

#[test]
fn identity_global_with_per_network_override() {
    let mut n = net("a", true);
    n.nick = Some("zalpha".into());
    let p = params(&n);
    assert_eq!(p.nick, "zalpha");
    assert_eq!(
        p.username, "zqu",
        "unset override must fall back to [identity]"
    );
    let mut m = Memory::default();
    let mut s = Session::new(p, &m);
    s.start();
    feed(&mut s, &mut m, &[":srv CAP * LS :"]);
    let out = all_out(&mut s);
    assert!(out.iter().any(|l| l == "NICK zalpha"), "{out:?}");
    assert!(out.iter().any(|l| l == "USER zqu 0 * :Zed Q"), "{out:?}");
}

#[test]
fn sasl_plain_payload() {
    let mut n = net("a", true);
    n.sasl = SaslMechanism::Plain;
    n.sasl_account = "acct".into();
    n.sasl_password = Some("pw".into());
    let mut m = Memory::default();
    let mut s = Session::new(params(&n), &m);
    s.start();
    feed(
        &mut s,
        &mut m,
        &[
            ":srv CAP * LS :sasl=PLAIN server-time",
            ":srv CAP zq ACK :sasl server-time",
        ],
    );
    feed(&mut s, &mut m, &["AUTHENTICATE +"]);
    let out = all_out(&mut s);
    // base64("acct\0acct\0pw")
    assert!(
        out.iter().any(|l| l == "AUTHENTICATE YWNjdABhY2N0AHB3"),
        "{out:?}"
    );
}

#[test]
fn no_sasl_password_over_plaintext() {
    let mut n = net("a", false);
    n.sasl = SaslMechanism::Plain;
    n.sasl_account = "acct".into();
    n.sasl_password = Some("pw".into());
    let mut m = Memory::default();
    let mut s = Session::new(params(&n), &m);
    s.start();
    feed(&mut s, &mut m, &[":srv CAP * LS :sasl=PLAIN"]);
    feed(&mut s, &mut m, &[":srv CAP zq ACK :sasl", "AUTHENTICATE +"]);
    let out = all_out(&mut s);
    assert!(
        !out.iter().any(|l| l.contains("YWNjdABhY2N0AHB3")),
        "SASL PLAIN password sent over plaintext: {out:?}"
    );
}

#[test]
fn nick_fallback_alt_then_underscore() {
    let n = net("a", true);
    let mut m = Memory::default();
    let mut s = Session::new(params(&n), &m);
    s.start();
    feed(&mut s, &mut m, &[":srv 433 * zq :in use"]);
    feed(&mut s, &mut m, &[":srv 433 * zq2 :in use"]);
    let out = all_out(&mut s);
    assert!(out.iter().any(|l| l == "NICK zq2"), "{out:?}");
    assert!(
        out.iter()
            .any(|l| l.starts_with("NICK zq") && l != "NICK zq" && l != "NICK zq2"),
        "{out:?}"
    );
}

#[test]
fn autojoin_and_rejoin_after_reconnect() {
    let (_, mut m, sent) = register(net("a", true), MODERN);
    assert!(
        sent.iter()
            .any(|l| l.starts_with("JOIN") && l.contains("#test")),
        "{sent:?}"
    );
    // A channel joined by hand is remembered across reconnects.
    m.channels.push(("#manual".into(), None));
    let mut s = Session::new(params(&net("a", true)), &m);
    s.start();
    feed(
        &mut s,
        &mut m,
        &[":srv CAP * LS :", ":srv 001 zq :hi", ":srv 376 zq :end"],
    );
    s.on_ready(&mut m);
    let out = all_out(&mut s);
    assert!(
        out.iter()
            .any(|l| l.starts_with("JOIN") && l.contains("#manual")),
        "{out:?}"
    );
}

#[test]
fn chathistory_requested_on_join() {
    let (mut s, mut m, _) = register(net("a", true), MODERN);
    feed(
        &mut s,
        &mut m,
        &[
            ":zq!u@h JOIN #test",
            ":srv 353 zq = #test :zq alice",
            ":srv 366 zq #test :End",
        ],
    );
    let out = all_out(&mut s);
    assert!(
        out.iter()
            .any(|l| l.starts_with("CHATHISTORY") && l.contains("#test")),
        "{out:?}"
    );
}

#[test]
fn monitor_used_for_notify_list() {
    let mut n = net("a", true);
    n.notify = vec!["friend".into()];
    let (_, _, sent) = register(n, MODERN);
    assert!(
        sent.iter()
            .any(|l| l.starts_with("MONITOR + ") && l.contains("friend")),
        "{sent:?}"
    );
}

#[test]
fn echo_message_not_shown_twice() {
    let (mut s, mut m, _) = register(net("a", true), MODERN);
    assert!(s.has_cap("echo-message"));
    let codec = Codec::new("UTF-8", "windows-1252");
    s.on_command(
        ClientCommand::Privmsg {
            target: "#test".into(),
            text: "hello".into(),
        },
        &codec,
        &mut m,
    );
    s.events.clear();
    feed(&mut s, &mut m, &[":zq!u@h PRIVMSG #test :hello"]);
    let shown = s
        .events
        .iter()
        .filter(|e| matches!(e, AppEvent::Privmsg { text, .. } if text == "hello"))
        .count();
    assert!(shown <= 1, "echo shown {shown} times");
}

#[test]
fn server_time_and_netsplit_batch() {
    let (mut s, mut m, _) = register(net("a", true), MODERN);
    feed(
        &mut s,
        &mut m,
        &[
            ":srv BATCH +ns netsplit hub.test leaf.test",
            "@batch=ns :alice!a@h QUIT :hub.test leaf.test",
            "@batch=ns :bob!b@h QUIT :hub.test leaf.test",
            ":srv BATCH -ns",
        ],
    );
    assert!(
        s.events
            .iter()
            .any(|e| matches!(e, AppEvent::Netsplit { .. })),
        "no Netsplit event: {:?}",
        s.events
    );
}

#[test]
fn long_emoji_message_split_fits_and_stays_valid() {
    for label in ["UTF-8", "ISO-8859-1", "Shift_JIS"] {
        let codec = Codec::new(label, "windows-1252");
        let text = "ord ".repeat(80) + &"😀".repeat(60) + &" 👩‍👩‍👧".repeat(30) + " räksmörgås";
        let lines = message_lines("PRIVMSG", "#test", &text, &codec);
        assert!(lines.len() > 1);
        for (line, _) in &lines {
            assert!(
                codec.encode(line).len() + 2 <= 512,
                "{label}: line too long"
            );
            assert!(
                !line.ends_with('\u{200d}'),
                "{label}: split inside ZWJ sequence"
            );
        }
    }
}

#[test]
fn whois_numerics_reach_ui() {
    let (mut s, mut m, _) = register(net("a", true), MODERN);
    feed(
        &mut s,
        &mut m,
        &[
            ":srv 311 zq alice a host.test * :Alice",
            ":srv 319 zq alice :@#test",
            ":srv 318 zq alice :End of /WHOIS list.",
        ],
    );
    for code in [311u16, 319, 318] {
        assert!(
            s.events
                .iter()
                .any(|e| matches!(e, AppEvent::Numeric { code: c, .. } if *c == code)),
            "numeric {code} not forwarded"
        );
    }
}

#[test]
fn latin1_codec_roundtrip() {
    let c = Codec::new("ISO-8859-1", "windows-1252");
    assert_eq!(c.encode("smörgås"), b"sm\xf6rg\xe5s");
    assert_eq!(c.decode(b"gr\xfc\xdfe\r\n"), "grüße");
    let u = Codec::new("UTF-8", "windows-1252");
    assert_eq!(u.decode(b"r\xe4ksm\xf6rg\xe5s \x80\r\n"), "räksmörgås €");
}
