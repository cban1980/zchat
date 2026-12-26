//! Answers to CTCP requests, shared by the client and the core (which
//! answers while no client is attached).

/// Where zchat's source code is (CTCP SOURCE).
pub const SOURCE_URL: &str = "https://github.com/cban1980/zchat";

/// The default VERSION reply.
pub fn default_version() -> String {
    format!("zchat {} (Rust + GTK4 + Ruby)", env!("ZCHAT_VERSION"))
}

/// The answer to the CTCP request `cmd` (any case) with arguments `args`,
/// without the \x01 framing; None for requests zchat doesn't answer.
/// `version`: the user's VERSION reply (empty: [`default_version`]).
pub fn reply(cmd: &str, args: &str, version: &str) -> Option<String> {
    Some(match cmd.to_ascii_uppercase().as_str() {
        "VERSION" => {
            let v = version.trim();
            if v.is_empty() {
                format!("VERSION {}", default_version())
            } else {
                format!("VERSION {v}")
            }
        }
        // Echo the token back unchanged; keep it short so it can't be abused.
        "PING" => {
            let token: String = args.chars().filter(|c| !c.is_control()).take(64).collect();
            if token.is_empty() {
                "PING".into()
            } else {
                format!("PING {token}")
            }
        }
        "TIME" => format!(
            "TIME {}",
            chrono::Local::now().format("%a %b %d %H:%M:%S %Y")
        ),
        "SOURCE" => format!("SOURCE {SOURCE_URL}"),
        // USERINFO is not answered: it is obsolete, and a realname is in WHOIS.
        "CLIENTINFO" => "CLIENTINFO ACTION CLIENTINFO PING SOURCE TIME VERSION".into(),
        _ => return None,
    })
}

/// A human description of an incoming `DCC …` request (`args`: what
/// follows "DCC "), e.g. "offers a file via DCC: song.mp3 (3.2 MB)".
pub fn describe_dcc(args: &str) -> String {
    let (kind, rest) = args.trim().split_once(' ').unwrap_or((args.trim(), ""));
    // DCC SEND "file name" ip port size — the name may be quoted.
    let (name, after) = match rest.strip_prefix('"') {
        Some(r) => r.split_once('"').unwrap_or((r, "")),
        None => rest.split_once(' ').unwrap_or((rest, "")),
    };
    let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    let size = after
        .split_whitespace()
        .nth(2)
        .and_then(|s| s.parse::<u64>().ok());
    match kind.to_ascii_uppercase().as_str() {
        "SEND" | "TSEND" | "SSEND" => {
            let size = size
                .map(|n| format!(" ({})", human_size(n)))
                .unwrap_or_default();
            format!("offers a file via DCC: {name}{size} — zchat doesn't support DCC")
        }
        "CHAT" | "SCHAT" => "wants a DCC chat — zchat doesn't support DCC".into(),
        "RESUME" | "ACCEPT" => {
            format!("asks to resume a DCC transfer of {name} — zchat doesn't support DCC")
        }
        other => {
            let other: String = other.chars().filter(|c| !c.is_control()).take(20).collect();
            format!("sent a DCC {other} request — zchat doesn't support DCC")
        }
    }
}

fn human_size(n: u64) -> String {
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
    fn answers() {
        assert_eq!(
            reply("version", "", "").unwrap(),
            format!("VERSION {}", default_version())
        );
        assert_eq!(
            reply("VERSION", "", " my client ").unwrap(),
            "VERSION my client"
        );
        assert_eq!(reply("PING", "123", "").unwrap(), "PING 123");
        assert_eq!(reply("PING", "", "").unwrap(), "PING");
        assert_eq!(reply("PING", &"9".repeat(100), "").unwrap().len(), 5 + 64);
        assert!(reply("TIME", "", "").unwrap().starts_with("TIME "));
        assert!(reply("CLIENTINFO", "", "").unwrap().contains("VERSION"));
        assert!(reply("DCC", "SEND x", "").is_none());
        assert_eq!(
            reply("source", "", "").unwrap(),
            format!("SOURCE {SOURCE_URL}")
        );
        assert!(reply("USERINFO", "", "").is_none());
        // CLIENTINFO lists exactly what is answered (plus ACTION).
        let info = reply("CLIENTINFO", "", "").unwrap();
        for c in info.split(' ').skip(1).filter(|c| *c != "ACTION") {
            assert!(reply(c, "", "").is_some(), "{c} is listed but not answered");
        }
    }

    #[test]
    fn dcc_offers() {
        assert_eq!(
            describe_dcc("SEND song.mp3 3232235777 5000 3200000"),
            "offers a file via DCC: song.mp3 (3.2 MB) — zchat doesn't support DCC"
        );
        assert_eq!(
            describe_dcc("SEND \"my file.txt\" 3232235777 5000 12"),
            "offers a file via DCC: my file.txt (12 B) — zchat doesn't support DCC"
        );
        assert!(describe_dcc("CHAT chat 3232235777 5001").starts_with("wants a DCC chat"));
        assert!(describe_dcc("RESUME song.mp3 5000 100").contains("resume"));
        assert!(describe_dcc("SEND x\x07y 1 2 3").contains("xy"));
    }
}
