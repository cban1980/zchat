//! Live test against a throwaway sshd. Skipped unless ZCHAT_TEST_SSHD is
//! set to "host:port:keyfile:ssh_config:scratch_home" (see CONTRIBUTING.md).

#![cfg(feature = "gui")]

use zchat::config::{CoreAuth, CoreLink};
use zchat::sshauth::{self, Session};

fn link() -> Option<(CoreLink, String)> {
    let v = std::env::var("ZCHAT_TEST_SSHD").ok()?;
    let p: Vec<&str> = v.split(':').collect();
    Some((
        CoreLink {
            host: p[0].into(),
            port: p[1].parse().ok()?,
            identity_file: p[2].into(),
            ssh_args: format!("-F {}", p[3]),
            ..CoreLink::default()
        },
        p[4].to_string(),
    ))
}

#[test]
fn session_probe_and_key_install() {
    let Some((link, home)) = link() else {
        eprintln!("ZCHAT_TEST_SSHD not set; skipping");
        return;
    };
    // The server offers only keys.
    let probe = sshauth::probe(&link, false).expect("probe");
    assert!(
        probe.methods.contains(&"publickey".to_string()),
        "{:?}",
        probe.methods
    );
    assert!(!probe.password_allowed());
    assert!(sshauth::try_login(&link).ok);
    // A wrong key is refused with advice.
    let bad = CoreLink {
        identity_file: "/nonexistent".into(),
        ..link.clone()
    };
    let o = sshauth::try_login(&bad);
    assert!(!o.ok);
    assert!(
        o.reason(bad.port).contains("Permission denied"),
        "{}",
        o.reason(bad.port)
    );
    // Password login against a key-only server: refused, not hanging.
    let pw = CoreLink {
        auth: CoreAuth::Password,
        ..link.clone()
    };
    assert!(Session::open(&pw, false).is_err());

    let s = Session::open(&link, false).expect("session");
    assert!(s.alive());
    assert_eq!(s.run("echo hi", None).out, ["hi"]);
    // A fresh scratch home for authorized_keys.
    assert!(s.run(&format!("rm -rf {home}/.ssh"), None).ok);
    // Installing a key is idempotent and keeps permissions tight.
    let script = format!(
        "HOME={home} sh -c {}",
        zchat::config::shell_quote(sshauth::INSTALL_KEY_SCRIPT)
    );
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeKeyForTest zchat-test\n";
    assert_eq!(s.run(&script, Some(key.as_bytes())).out, ["key installed"]);
    assert_eq!(
        s.run(&script, Some(key.as_bytes())).out,
        ["key already installed"]
    );
    let o = s.run(&format!("stat -c %a {home}/.ssh {home}/.ssh/authorized_keys; grep -c zchat-test {home}/.ssh/authorized_keys"), None);
    assert_eq!(o.out, ["700", "600", "1"]);
    assert!(!s.run(&script, Some(b"not a key\n")).ok);
    s.close();
    assert!(!s.alive());
}
