//! Answers to CTCP requests, shared by the client and the core (which
//! answers while no client is attached).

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
        "CLIENTINFO" => "CLIENTINFO ACTION CLIENTINFO PING TIME VERSION".into(),
        _ => return None,
    })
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
    }
}
