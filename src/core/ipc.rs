//! The local endpoint clients (`zchat-core attach`/`status`) use to reach
//! the daemon: a Unix socket on Unix, a named pipe on Windows. Both are
//! private to the user that runs the core.

use std::io;
use std::path::PathBuf;

use tokio::io::{AsyncRead, AsyncWrite};

/// Something the protocol can run over.
pub trait Conn: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Conn for T {}

// ---------------------------------------------------------------- Unix ----

/// `sun_path` is 104 bytes on macOS and the BSDs (108 on Linux); stay
/// clearly below with the trailing NUL.
#[cfg(unix)]
const MAX_SOCKET_PATH: usize = 100;

/// Where the daemon listens: `<data dir>/core.sock`, or — when that path is
/// too long for a Unix socket (deep home directories, macOS
/// "Application Support") — a private directory under `$XDG_RUNTIME_DIR`
/// or `/tmp`.
#[cfg(unix)]
pub fn endpoint() -> PathBuf {
    let p = super::server::data_dir().join("core.sock");
    if p.as_os_str().len() <= MAX_SOCKET_PATH {
        return p;
    }
    short_socket_path()
}

#[cfg(unix)]
fn short_socket_path() -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let uid = dirs::home_dir()
        .and_then(|h| std::fs::metadata(h).ok())
        .map(|m| m.uid())
        .unwrap_or(0);
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir() && p.as_os_str().len() < 60)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join(format!("zchat-core-{uid}")).join("core.sock")
}

/// The directory of a fallback socket must be ours and private: refuse a
/// pre-created (possibly hostile) one in a shared `/tmp`.
#[cfg(unix)]
fn prepare_socket_dir(sock: &std::path::Path) -> io::Result<()> {
    let Some(dir) = sock.parent() else {
        return Ok(());
    };
    crate::platform::create_private_dir(dir)?;
    check_private_dir(dir)
}

/// The user this process runs as (owner of the home directory, as used for
/// the fallback directory name).
#[cfg(unix)]
fn my_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    dirs::home_dir()
        .and_then(|h| std::fs::metadata(h).ok())
        .map(|m| m.uid())
}

#[cfg(unix)]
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

#[cfg(unix)]
pub type ClientStream = tokio::net::UnixStream;
#[cfg(unix)]
pub type ServerStream = tokio::net::UnixStream;

/// Connect to our own daemon. A fallback socket in a shared directory is
/// only used if its directory is private and ours, and the process on the
/// other end must run as us: otherwise another local user could squat the
/// path and receive `CoreSync` (network passwords).
#[cfg(unix)]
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
#[cfg(unix)]
pub fn is_running_blocking() -> bool {
    std::os::unix::net::UnixStream::connect(endpoint()).is_ok()
}

#[cfg(unix)]
pub struct Listener {
    inner: tokio::net::UnixListener,
    path: PathBuf,
}

#[cfg(unix)]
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

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// ------------------------------------------------------------- Windows ----

/// `\\.\pipe\zchat-core-<user>`.
#[cfg(windows)]
pub fn endpoint() -> PathBuf {
    let user: String = crate::platform::user_name()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    PathBuf::from(format!(r"\\.\pipe\zchat-core-{user}"))
}

#[cfg(windows)]
pub type ClientStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(windows)]
pub type ServerStream = tokio::net::windows::named_pipe::NamedPipeServer;

#[cfg(windows)]
pub async fn connect() -> io::Result<ClientStream> {
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_PIPE_BUSY: i32 = 231;
    let name = endpoint();
    for _ in 0..50 {
        match ClientOptions::new().open(&name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            r => return r,
        }
    }
    ClientOptions::new().open(&name)
}

#[cfg(windows)]
pub fn is_running_blocking() -> bool {
    // Opening a pipe instance does not need a runtime; probe the name.
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(endpoint())
        .is_ok()
}

#[cfg(windows)]
pub struct Listener {
    next: ServerStream,
}

#[cfg(windows)]
impl Listener {
    pub async fn bind() -> anyhow::Result<Listener> {
        use anyhow::Context;
        let next = create_pipe(true).with_context(|| {
            format!(
                "creating {} (is zchat-core already running?)",
                endpoint().display()
            )
        })?;
        Ok(Listener { next })
    }

    pub async fn accept(&mut self) -> io::Result<ServerStream> {
        self.next.connect().await?;
        // Make the next instance before handing this one out, so a client
        // never finds the name missing.
        let fresh = create_pipe(false)?;
        Ok(std::mem::replace(&mut self.next, fresh))
    }

    pub fn describe(&self) -> String {
        endpoint().display().to_string()
    }
}

/// A pipe instance only the owner (and SYSTEM) may open, local clients only.
/// The default pipe DACL would also give Everyone read access.
#[cfg(windows)]
fn create_pipe(first: bool) -> io::Result<ServerStream> {
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    // Owner rights + LocalSystem, protected (no inherited ACEs).
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)(A;;GA;;;SY)\0".encode_utf16().collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated UTF-16 string and out pointer.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    // SAFETY: `sa` and the descriptor it points to outlive the call.
    let r = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(endpoint(), &mut sa as *mut _ as *mut _)
    };
    // SAFETY: allocated by ConvertString…W with LocalAlloc.
    unsafe { LocalFree(sd as _) };
    r
}
