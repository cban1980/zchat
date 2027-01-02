//! Sets `ZCHAT_VERSION` = the Cargo version plus the git commit when built
//! from a checkout ("0.1.0 (1a2b3c4)"), so `zchat --version` and
//! `zchat-core version` identify the exact build. `ZCHAT_GIT_HASH` overrides
//! the commit; without either, `packaging/git-hash` gives it in source
//! archives made by `git archive` or GitHub (export-subst, .gitattributes).
//!
//! For Windows it also links the icon and version into zchat.exe.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The commit `git archive` wrote into packaging/git-hash (in a checkout the
/// file still holds its `$Format:…$` placeholder).
fn archived_hash() -> Option<String> {
    println!("cargo:rerun-if-changed=packaging/git-hash");
    let s = std::fs::read_to_string("packaging/git-hash").ok()?;
    let h = s.trim();
    (h.len() >= 7 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| h[..7].to_string())
}

/// Compile packaging/windows/zchat.rc with MinGW's `windres` into zchat.exe.
fn windows_resources() {
    println!("cargo:rerun-if-changed=packaging/windows/zchat.rc");
    println!("cargo:rerun-if-changed=packaging/windows/zchat.ico");
    let out = std::env::var("OUT_DIR").expect("set by cargo") + "/zchat.res.o";
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.split('-').next().unwrap_or(version);
    let ok = Command::new("windres")
        .arg(format!(
            "-DZCHAT_VERSION_COMMAS={}",
            numbers.replace('.', ",")
        ))
        .args([
            "-I",
            "packaging/windows",
            "packaging/windows/zchat.rc",
            "-O",
            "coff",
            "-o",
        ])
        .arg(&out)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        println!("cargo:rustc-link-arg-bin=zchat={out}");
    } else {
        println!("cargo:warning=windres failed: zchat.exe gets no icon");
    }
}

fn main() {
    let set = |v: &str| std::env::var_os(v).is_some();
    if set("CARGO_CFG_WINDOWS") && set("CARGO_FEATURE_GUI") {
        windows_resources();
    }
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
        })
        .or_else(archived_hash);
    let version = env!("CARGO_PKG_VERSION");
    let full = match hash {
        Some(h) => format!("{version} ({h})"),
        None => version.to_string(),
    };
    println!("cargo:rustc-env=ZCHAT_VERSION={full}");
}
