//! Unix file modes and processes in one place: private files and
//! directories (owner-only 0700/0600), detached processes.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Create `p` (and parents) readable by the owner only.
pub fn create_private_dir(p: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)?;
    set_private_dir(p)
}

/// Make an existing directory owner-only (fixes a mode set by an older version).
pub fn set_private_dir(p: &Path) -> io::Result<()> {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))
}

/// Files opened with these options are created owner-only.
pub fn private_options(o: &mut OpenOptions) -> &mut OpenOptions {
    o.mode(0o600)
}

/// Make an open file owner-only (it may have existed with a wider mode).
pub fn set_private_file(f: &File) -> io::Result<()> {
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
}

/// Make the file at `p` owner-only.
pub fn set_private_path(p: &Path) -> io::Result<()> {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))
}

/// Whether other users may read the file (group/other bits).
pub fn readable_by_others(meta: &std::fs::Metadata) -> bool {
    meta.permissions().mode() & 0o077 != 0
}

/// Let a child outlive us and our terminal/ssh session (own process group).
pub fn detach(c: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    c.process_group(0)
}

/// Name of the logged-in user.
pub fn user_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_dir_and_file() {
        let dir = std::env::temp_dir().join(format!("zchat-plat-{}", std::process::id()));
        create_private_dir(&dir.join("a")).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join("a")), 0o700);
        let f = private_options(OpenOptions::new().create(true).write(true))
            .open(dir.join("a/f"))
            .unwrap();
        assert_eq!(mode(&dir.join("a/f")), 0o600);
        std::fs::set_permissions(dir.join("a/f"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(readable_by_others(
            &std::fs::metadata(dir.join("a/f")).unwrap()
        ));
        set_private_file(&f).unwrap();
        assert_eq!(mode(&dir.join("a/f")), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
