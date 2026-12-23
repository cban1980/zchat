//! The local endpoint clients (`zchat-core attach`/`status`) use to reach
//! the daemon: a Unix socket, private to the user that runs the core.

use std::io;
use std::path::PathBuf;

use tokio::io::{AsyncRead, AsyncWrite};

/// Something the protocol can run over.
pub trait Conn: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Conn for T {}

/// `sun_path` is 108 bytes on Linux; stay clearly below with the NUL.
const MAX_SOCKET_PATH: usize = 100;

/// Where the daemon listens: `<data dir>/core.sock`, or — when that path is
/// too long for a Unix socket (deep home directories) — a private
/// directory under `$XDG_RUNTIME_DIR`
/// or `/tmp`.
pub fn endpoint() -> PathBuf {
    let p = super::server::data_dir().join("core.sock");
    if p.as_os_str().len() <= MAX_SOCKET_PATH {
        return p;
    }
    short_socket_path()
}

fn short_socket_path() -> PathBuf {
    let uid = my_uid().unwrap_or(0);
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir() && p.as_os_str().len() < 60)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join(format!("zchat-core-{uid}")).join("core.sock")
}

/// The directory of a fallback socket must be ours and private: refuse a
/// pre-created (possibly hostile) one in a shared `/tmp`.
fn prepare_socket_dir(sock: &std::path::Path) -> io::Result<()> {
    let Some(dir) = sock.parent() else {
        return Ok(());
    };
    crate::platform::create_private_dir(dir)?;
    check_private_dir(dir)
}

/// The user this process runs as.
fn my_uid() -> Option<u32> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    Some(unsafe { libc::geteuid() })
}

fn check_private_dir(dir: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = std::fs::symlink_metadata(dir)?;
    let me = my_uid();
    if !meta.is_dir()
        || meta.permissions().mode() & 0o077 != 0
        || me.is_some_and(|uid| uid != meta.uid())
    {
        return Err(io::Error::other(format!(
            "{} is not a private directory owned by you",
            dir.display()
        )));
    }
    Ok(())
}

pub type ClientStream = tokio::net::UnixStream;
pub type ServerStream = tokio::net::UnixStream;

/// Connect to our own daemon. A fallback socket in a shared directory is
/// only used if its directory is private and ours, and the process on the
/// other end must run as us: otherwise another local user could squat the
/// path and receive `CoreSync` (network passwords).
pub async fn connect() -> io::Result<ClientStream> {
    let path = endpoint();
    if path != super::server::data_dir().join("core.sock") {
        if let Some(dir) = path.parent() {
            check_private_dir(dir)?;
        }
    }
    let stream = tokio::net::UnixStream::connect(&path).await?;
    let peer = stream.peer_cred()?.uid();
    if my_uid().is_some_and(|me| me != peer) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} belongs to another user (uid {peer})", path.display()),
        ));
    }
    Ok(stream)
}

/// Whether a daemon answers (blocking; for `install`).
pub fn is_running_blocking() -> bool {
    std::os::unix::net::UnixStream::connect(endpoint()).is_ok()
}

pub struct Listener {
    inner: tokio::net::UnixListener,
    path: PathBuf,
}

impl Listener {
    /// Listen, unless another daemon already does.
    pub async fn bind() -> anyhow::Result<Listener> {
        use anyhow::{bail, Context};
        let path = endpoint();
        prepare_socket_dir(&path)?;
        if tokio::net::UnixStream::connect(&path).await.is_ok() {
            bail!("zchat-core is already running ({})", path.display());
        }
        let _ = std::fs::remove_file(&path);
        let inner = tokio::net::UnixListener::bind(&path)
            .with_context(|| format!("binding {}", path.display()))?;
        crate::platform::set_private_path(&path)?;
        Ok(Listener { inner, path })
    }

    pub async fn accept(&mut self) -> io::Result<ServerStream> {
        self.inner.accept().await.map(|(s, _)| s)
    }

    pub fn describe(&self) -> String {
        self.path.display().to_string()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
