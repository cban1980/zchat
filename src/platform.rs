//! Operating-system differences in one place: private files, detached
//! processes, console windows. Unix gets owner-only modes (0700/0600);
//! on Windows the per-user profile ACLs already keep these files private.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Create `p` (and parents) readable by the owner only.
pub fn create_private_dir(p: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(p)?;
    set_private_dir(p)
}

/// Make an existing directory owner-only (fixes a mode set by an older version).
pub fn set_private_dir(p: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}

/// Files opened with these options are created owner-only.
pub fn private_options(o: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o
}

/// Make an open file owner-only (it may have existed with a wider mode).
pub fn set_private_file(f: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = f;
    Ok(())
}

/// Make the file at `p` owner-only.
pub fn set_private_path(p: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}

/// Whether other users may read the file (Unix group/other bits).
pub fn readable_by_others(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o077 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Let a child outlive us and our terminal/ssh session (own process group;
/// on Windows: detached, no console window).
pub fn detach(c: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    c
}

/// A console program started from the GUI must not flash a console window
/// on Windows (ssh.exe). No-op elsewhere.
pub fn no_console(c: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Name of the logged-in user.
pub fn user_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_default()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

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
