//! Small helpers shared by the client and the core.

use std::fmt::Write;

/// Format a unix timestamp in local time with a strftime-style `fmt`.
/// Invalid format strings yield an empty string instead of panicking.
pub fn format_local(ts: i64, fmt: &str) -> String {
    use chrono::{Local, TimeZone};
    let Some(dt) = Local.timestamp_opt(ts, 0).single() else {
        return String::new();
    };
    let mut out = String::new();
    if write!(out, "{}", dt.format(fmt)).is_err() {
        return String::new();
    }
    out
}

/// Expand a leading `~/` to the home directory.
pub fn expand_tilde(p: &str) -> String {
    match (p.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => p.to_string(),
    }
}

/// Current unix time in seconds.
pub fn now() -> i64 {
    chrono::Local::now().timestamp()
}

#[cfg(test)]
mod tests {
    #[test]
    fn bad_format_does_not_panic() {
        assert_eq!(super::format_local(0, "%Q%"), "");
        assert_eq!(super::format_local(86_400 * 365, "%Y").len(), 4);
    }
}
