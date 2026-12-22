//! Sets `ZCHAT_VERSION` = the Cargo version plus the git commit when built
//! from a checkout ("0.1.0 (1a2b3c4)"), so `zchat --version` and
//! `zchat-core version` identify the exact build. `ZCHAT_GIT_HASH` overrides
//! the commit for builds without `.git` (e.g. Flatpak, release tarballs).

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn main() {
    println!("cargo:rerun-if-env-changed=ZCHAT_GIT_HASH");
    let hash = std::env::var("ZCHAT_GIT_HASH")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            // Rebuild when HEAD moves (a commit, checkout or branch switch).
            if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
                println!("cargo:rerun-if-changed={dir}/HEAD");
                if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
                    println!("cargo:rerun-if-changed={dir}/{r}");
                }
                println!("cargo:rerun-if-changed={dir}/packed-refs");
            }
            git(&["rev-parse", "--short=7", "HEAD"])
        });
    let version = env!("CARGO_PKG_VERSION");
    let full = match hash {
        Some(h) => format!("{version} ({h})"),
        None => version.to_string(),
    };
    println!("cargo:rustc-env=ZCHAT_VERSION={full}");
}
