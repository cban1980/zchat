//! Plain-text channel/query logging.
//!
//! Each buffer gets its own file at `<dir>/<network>/<buffer>.log`. Files are
//! opened lazily in append mode and kept open for the session. Logging is
//! best-effort: failures are reported once per file via `log::warn!` and never
//! propagate to the caller.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::config::Logging;

/// Log files kept open at once; past this they're all closed and reopened
/// on demand (a long-running core may log to thousands of queries).
const MAX_OPEN: usize = 64;

pub struct ChatLogger {
    cfg: Logging,
    /// Open log files, keyed by full path.
    files: HashMap<PathBuf, BufWriter<File>>,
    /// Paths that have already produced a warning (warn only once per file).
    warned: HashSet<PathBuf>,
    /// Paths that got their "BEGIN LOGGING" line this session.
    started: HashSet<PathBuf>,
}

impl ChatLogger {
    pub fn new(cfg: &Logging) -> ChatLogger {
        ChatLogger {
            cfg: cfg.clone(),
            files: HashMap::new(),
            warned: HashSet::new(),
            started: HashSet::new(),
        }
    }

    /// Replace settings (e.g. after Preferences change); closes cached files.
    #[cfg(feature = "gui")]
    pub fn set_config(&mut self, cfg: &Logging) {
        // Dropping the writers flushes and closes them.
        self.files.clear();
        self.warned.clear();
        self.started.clear();
        self.cfg = cfg.clone();
    }

    /// Append one already-plain-text line for `buffer` on `network`. No-op if
    /// disabled, or if buffer == "status" and !log_status_buffer.
    pub fn log(&mut self, network: &str, buffer: &str, line: &str) {
        if !self.cfg.enabled {
            return;
        }
        if buffer == "status" && !self.cfg.log_status_buffer {
            return;
        }

        let path = self.path_for(network, buffer);
        let ts = timestamp(&self.cfg.timestamp_format);

        if let Err(e) = self.write_line(&path, &ts, line) {
            if self.warned.insert(path.clone()) {
                log::warn!("chat log: cannot write {}: {e}", path.display());
            }
        }
    }

    fn path_for(&self, network: &str, buffer: &str) -> PathBuf {
        self.cfg
            .dir()
            .join(sanitize(network))
            .join(format!("{}.log", sanitize(buffer)))
    }

    fn write_line(&mut self, path: &Path, ts: &str, line: &str) -> io::Result<()> {
        if !self.files.contains_key(path) {
            if self.files.len() >= MAX_OPEN {
                self.files.clear();
            }
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
            // Private conversations: owner only (dirs 0700, files 0600).
            if let Some(parent) = path.parent() {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)?;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
            let file = OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o600)
                .open(path)?;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            let mut w = BufWriter::new(file);
            if self.started.insert(path.to_path_buf()) {
                writeln!(w, "**** BEGIN LOGGING AT {ts}")?;
                w.flush()?;
            }
            self.files.insert(path.to_path_buf(), w);
        }

        let w = self
            .files
            .get_mut(path)
            .ok_or_else(|| io::Error::other("log file not cached"))?;
        writeln!(w, "{ts} {line}")?;
        w.flush()
    }
}

/// Current local time formatted with `fmt`. Empty string if formatting fails.
fn timestamp(fmt: &str) -> String {
    crate::util::format_local(chrono::Local::now().timestamp(), fmt)
}

/// Make a network or buffer name safe to use as a single path component.
///
/// Lowercases the name, replaces path separators, NUL, control characters and
/// other filesystem-hostile characters with `_`, never leaves a `..` sequence,
/// and never returns an empty string.
fn sanitize(name: &str) -> String {
    let mut out: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();

    // Remove any ".." so a name can never climb out of its directory.
    while out.contains("..") {
        out = out.replace("..", "._");
    }

    if out.is_empty() {
        out.push('_');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn lowercases_and_keeps_plain_names() {
        assert_eq!(sanitize("#Rust"), "#rust");
        assert_eq!(sanitize("Libera.Chat"), "libera.chat");
        assert_eq!(sanitize("nick"), "nick");
    }

    #[test]
    fn replaces_path_separators() {
        assert_eq!(sanitize("#a/b"), "#a_b");
        assert_eq!(sanitize("a\\b"), "a_b");
    }

    #[test]
    fn replaces_nul_and_control_chars() {
        assert_eq!(sanitize("a\0b"), "a_b");
        assert_eq!(sanitize("a\nb\tc"), "a_b_c");
    }

    #[test]
    fn replaces_other_unsafe_chars() {
        assert_eq!(sanitize("a:b*c?d\"e<f>g|h"), "a_b_c_d_e_f_g_h");
    }

    #[test]
    fn never_allows_parent_traversal() {
        let s = sanitize("../../etc/passwd");
        assert!(!s.contains(".."));
        assert!(!s.contains('/'));
        assert!(!sanitize("...").contains(".."));
        assert!(!sanitize("a....b").contains(".."));
        assert_eq!(sanitize(".."), "._");
    }

    #[test]
    fn logs_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("zchat-logtest-{}", std::process::id()));
        let cfg = crate::config::Logging {
            enabled: true,
            directory: dir.display().to_string(),
            ..Default::default()
        };
        let mut l = super::ChatLogger::new(&cfg);
        l.log("Net", "#chan", "hello");
        let f = dir.join("net").join("#chan.log");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&f), 0o600);
        assert_eq!(mode(&dir.join("net")), 0o700);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn never_empty() {
        assert_eq!(sanitize(""), "_");
    }
}
