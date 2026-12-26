//! IRC operator ban lines (K/G/Z/D-lines, shuns): the ircds spell them
//! differently, so the line `/kline` sends depends on the server software,
//! taken from RPL_MYINFO (004) or a `/version` reply (351).
//!
//! | family | set | remove |
//! |---|---|---|
//! | default (Solanum, charybdis, ircd-seven, hybrid, ratbox, Bahamut) | `KLINE [minutes] mask :reason` | `UNKLINE mask` |
//! | UnrealIRCd | `KLINE mask duration :reason` | `KLINE -mask` |
//! | InspIRCd | `KLINE mask duration :reason` | `KLINE mask` |
//!
//! Z-lines and D-lines (IP bans) are `DLINE` on the default family and
//! `ZLINE` on Unreal/InspIRCd, whichever of `/zline` and `/dline` is used.
//! Anything else: `/quote`.

use std::net::IpAddr;

/// The ircd family, as far as ban syntax goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Ircd {
    /// Solanum/charybdis/ircd-seven, hybrid/ratbox, Bahamut: duration
    /// (minutes) first; `UN…` commands remove.
    #[default]
    Charybdis,
    Unreal,
    Insp,
}

/// The family of the server software `version` (e.g. "solanum-1.0",
/// "UnrealIRCd-6.1.4", "InspIRCd-4"). Unknown: the default family.
pub fn detect(version: &str) -> Ircd {
    let v = version.to_ascii_lowercase();
    if v.contains("unreal") {
        Ircd::Unreal
    } else if v.contains("inspircd") {
        Ircd::Insp
    } else {
        Ircd::Charybdis
    }
}

/// Which ban.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ban {
    K,
    G,
    Z,
    D,
    Shun,
}

impl Ban {
    /// The command name a user types: "kline", "unkline", …
    pub fn from_command(cmd: &str) -> Option<(Ban, bool)> {
        let (remove, base) = match cmd.strip_prefix("un") {
            Some(b) => (true, b),
            None => (false, cmd),
        };
        let ban = match base {
            "kline" => Ban::K,
            "gline" => Ban::G,
            "zline" => Ban::Z,
            "dline" => Ban::D,
            "shun" => Ban::Shun,
            _ => return None,
        };
        Some((ban, remove))
    }

    fn verb(self, ircd: Ircd) -> &'static str {
        match (self, ircd) {
            (Ban::K, _) => "KLINE",
            (Ban::G, _) => "GLINE",
            (Ban::Shun, _) => "SHUN",
            (Ban::Z | Ban::D, Ircd::Charybdis) => "DLINE",
            (Ban::Z | Ban::D, _) => "ZLINE",
        }
    }

    /// An IP ban: needs an address, not a host name.
    pub fn by_ip(self) -> bool {
        matches!(self, Ban::Z | Ban::D)
    }
}

/// "60", "1d", "2h30m", "1w": a ban duration (nicks never start with a digit).
pub fn is_duration(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_digit() || "smhdwySMHDWY".contains(c))
}

/// Seconds in a duration with units ("1d2h"); `None` for a plain number
/// (whose unit depends on the ircd) or nonsense.
fn duration_secs(s: &str) -> Option<u64> {
    if s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (mut total, mut n) = (0u64, String::new());
    for c in s.chars() {
        if c.is_ascii_digit() {
            n.push(c);
            continue;
        }
        let unit = match c.to_ascii_lowercase() {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            'w' => 604_800,
            'y' => 31_536_000,
            _ => return None,
        };
        total = total.saturating_add(n.parse::<u64>().ok()?.saturating_mul(unit));
        n.clear();
    }
    if !n.is_empty() {
        return None; // "1d5": trailing number without unit
    }
    Some(total)
}

/// The duration as the ircd wants it: a plain number is passed on as typed
/// (minutes on the default family, seconds on Unreal/InspIRCd); one with
/// units is turned into minutes for the default family.
fn duration_for(ircd: Ircd, d: &str) -> String {
    match (ircd, duration_secs(d)) {
        (Ircd::Charybdis, Some(secs)) => secs.div_ceil(60).max(1).to_string(),
        _ => d.to_string(),
    }
}

/// `[duration] <target> [reason]` (the duration may also follow the target,
/// Unreal-style). None if there is no target.
pub fn parse_ban_args(args: &str) -> Option<(Option<String>, String, String)> {
    let mut rest = args.trim();
    let next = |rest: &mut &str| -> Option<String> {
        let r = rest.trim_start();
        if r.is_empty() {
            return None;
        }
        let (w, tail) = r.split_once(' ').unwrap_or((r, ""));
        *rest = tail;
        Some(w.to_string())
    };
    let first = next(&mut rest)?;
    let (mut duration, target) = if is_duration(&first) {
        (Some(first), next(&mut rest)?)
    } else {
        (None, first)
    };
    if duration.is_none() {
        let r = rest.trim_start();
        let w = r.split(' ').next().unwrap_or("");
        if is_duration(w) {
            duration = next(&mut rest);
        }
    }
    let reason = rest.trim().trim_start_matches(':').to_string();
    Some((duration, target, reason))
}

/// A target that is a mask or address rather than a nick: nicks never
/// contain any of `@ . : * / ?`.
pub fn is_mask(target: &str) -> bool {
    target.contains(['@', '.', ':', '*', '/', '?', '!'])
}

/// The mask to ban for a user whose user@host is `userhost`.
pub fn mask_for_host(ircd: Ircd, ban: Ban, userhost: &str) -> Result<String, String> {
    let host = userhost.rsplit('@').next().unwrap_or(userhost);
    if ban.by_ip() {
        if host.parse::<IpAddr>().is_err() {
            return Err(format!(
                "{host} is not an IP address; give the IP (or CIDR) instead"
            ));
        }
        return Ok(ip_mask(ircd, host));
    }
    Ok(format!("*@{host}"))
}

fn ip_mask(ircd: Ircd, ip: &str) -> String {
    match ircd {
        Ircd::Unreal => format!("*@{ip}"),
        _ => ip.to_string(),
    }
}

/// A mask the user typed, adjusted to what the ban takes: IP bans want a
/// bare address on the default family and InspIRCd, `*@ip` on Unreal.
pub fn normalize_mask(ircd: Ircd, ban: Ban, mask: &str) -> String {
    if ban.by_ip() {
        let ip = mask.rsplit('@').next().unwrap_or(mask);
        return ip_mask(ircd, ip);
    }
    if !mask.contains('@') && (mask.parse::<IpAddr>().is_ok() || mask.contains('.')) {
        return format!("*@{mask}");
    }
    mask.to_string()
}

/// The line that sets a ban.
pub fn ban_line(ircd: Ircd, ban: Ban, duration: Option<&str>, mask: &str, reason: &str) -> String {
    let verb = ban.verb(ircd);
    let reason = reason.trim();
    match ircd {
        Ircd::Charybdis => {
            let mut s = verb.to_string();
            if let Some(d) = duration {
                s.push(' ');
                s.push_str(&duration_for(ircd, d));
            }
            s.push(' ');
            s.push_str(mask);
            if !reason.is_empty() {
                s.push_str(" :");
                s.push_str(reason);
            }
            s
        }
        Ircd::Unreal | Ircd::Insp => {
            // The duration is positional: 0 = permanent.
            let d = duration.map(|d| duration_for(ircd, d));
            let reason = if reason.is_empty() {
                "No reason"
            } else {
                reason
            };
            format!("{verb} {mask} {} :{reason}", d.as_deref().unwrap_or("0"))
        }
    }
}

/// The line that removes a ban.
pub fn unban_line(ircd: Ircd, ban: Ban, mask: &str) -> String {
    let verb = ban.verb(ircd);
    match ircd {
        Ircd::Charybdis => format!("UN{verb} {mask}"),
        Ircd::Unreal => format!("{verb} -{mask}"),
        Ircd::Insp => format!("{verb} {mask}"),
    }
}

/// RPL_USERHOST (302) after our nick: "alice*=+a@h bob=-b@x" → (nick, user@host).
pub fn parse_userhost(text: &str) -> Vec<(String, String)> {
    text.trim()
        .trim_start_matches(':')
        .split_whitespace()
        .filter_map(|e| {
            let (nick, uh) = e.split_once('=')?;
            let nick = nick.trim_end_matches('*');
            let uh = uh.trim_start_matches(['+', '-']);
            (!nick.is_empty() && uh.contains('@')).then(|| (nick.to_string(), uh.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_families() {
        assert_eq!(detect("solanum-1.0-dev"), Ircd::Charybdis);
        assert_eq!(detect("ircd-hybrid-8.2.43"), Ircd::Charybdis);
        assert_eq!(detect("bahamut-2.2.2"), Ircd::Charybdis);
        assert_eq!(detect("UnrealIRCd-6.1.4"), Ircd::Unreal);
        assert_eq!(detect("InspIRCd-4"), Ircd::Insp);
        assert_eq!(detect(""), Ircd::Charybdis);
    }

    #[test]
    fn durations() {
        assert!(is_duration("60"));
        assert!(is_duration("1d2h"));
        assert!(!is_duration("alice"));
        assert!(!is_duration("*@h"));
        assert_eq!(duration_secs("1d2h"), Some(93_600));
        assert_eq!(duration_secs("60"), None);
        assert_eq!(duration_secs("1d5"), None);
        assert_eq!(duration_for(Ircd::Charybdis, "1d"), "1440");
        assert_eq!(duration_for(Ircd::Charybdis, "30s"), "1");
        assert_eq!(duration_for(Ircd::Charybdis, "60"), "60");
        assert_eq!(duration_for(Ircd::Unreal, "1d"), "1d");
    }

    #[test]
    fn ban_args() {
        let p = |s| parse_ban_args(s).unwrap();
        assert_eq!(
            p("60 *@bad.example spam bot"),
            (Some("60".into()), "*@bad.example".into(), "spam bot".into())
        );
        assert_eq!(
            p("*@bad.example 1d :spam"),
            (Some("1d".into()), "*@bad.example".into(), "spam".into())
        );
        assert_eq!(p("alice"), (None, "alice".into(), String::new()));
        assert!(parse_ban_args("").is_none());
        assert!(parse_ban_args("60").is_none());
    }

    #[test]
    fn ban_lines() {
        use Ircd::*;
        assert_eq!(
            ban_line(Charybdis, Ban::K, Some("60"), "*@h", "spam"),
            "KLINE 60 *@h :spam"
        );
        assert_eq!(ban_line(Charybdis, Ban::K, None, "*@h", ""), "KLINE *@h");
        assert_eq!(
            ban_line(Charybdis, Ban::K, Some("1d"), "*@h", "x"),
            "KLINE 1440 *@h :x"
        );
        assert_eq!(
            ban_line(Unreal, Ban::K, Some("1d"), "*@h", "spam"),
            "KLINE *@h 1d :spam"
        );
        assert_eq!(
            ban_line(Insp, Ban::G, None, "*@h", ""),
            "GLINE *@h 0 :No reason"
        );
        assert_eq!(
            ban_line(Charybdis, Ban::Z, Some("60"), "192.0.2.1", "scan"),
            "DLINE 60 192.0.2.1 :scan"
        );
        assert_eq!(
            ban_line(Unreal, Ban::D, None, "*@192.0.2.1", "scan"),
            "ZLINE *@192.0.2.1 0 :scan"
        );
        assert_eq!(unban_line(Charybdis, Ban::K, "*@h"), "UNKLINE *@h");
        assert_eq!(
            unban_line(Charybdis, Ban::Z, "192.0.2.1"),
            "UNDLINE 192.0.2.1"
        );
        assert_eq!(unban_line(Unreal, Ban::G, "*@h"), "GLINE -*@h");
        assert_eq!(unban_line(Insp, Ban::Shun, "*@h"), "SHUN *@h");
    }

    #[test]
    fn masks_from_hosts() {
        use Ircd::*;
        assert_eq!(
            mask_for_host(Charybdis, Ban::K, "~a@host.example").unwrap(),
            "*@host.example"
        );
        assert_eq!(
            mask_for_host(Charybdis, Ban::D, "a@192.0.2.1").unwrap(),
            "192.0.2.1"
        );
        assert_eq!(
            mask_for_host(Unreal, Ban::Z, "a@2001:db8::1").unwrap(),
            "*@2001:db8::1"
        );
        assert!(mask_for_host(Charybdis, Ban::Z, "a@host.example").is_err());
        assert_eq!(
            normalize_mask(Charybdis, Ban::K, "bad.example"),
            "*@bad.example"
        );
        assert_eq!(normalize_mask(Charybdis, Ban::K, "~u@h"), "~u@h");
        assert_eq!(normalize_mask(Insp, Ban::Z, "*@192.0.2.1"), "192.0.2.1");
        assert_eq!(
            normalize_mask(Unreal, Ban::Z, "192.0.2.0/24"),
            "*@192.0.2.0/24"
        );
        assert!(is_mask("*@h") && is_mask("1.2.3.4") && !is_mask("alice"));
    }

    #[test]
    fn commands() {
        assert_eq!(Ban::from_command("kline"), Some((Ban::K, false)));
        assert_eq!(Ban::from_command("undline"), Some((Ban::D, true)));
        assert_eq!(Ban::from_command("unshun"), Some((Ban::Shun, true)));
        assert_eq!(Ban::from_command("unban"), None);
    }

    #[test]
    fn userhost_replies() {
        assert_eq!(
            parse_userhost("alice*=+a@h bob=-b@192.0.2.1"),
            vec![
                ("alice".to_string(), "a@h".to_string()),
                ("bob".to_string(), "b@192.0.2.1".to_string())
            ]
        );
        assert!(parse_userhost(":").is_empty());
    }
}
