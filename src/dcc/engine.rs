//! DCC connections: file transfers (both ways, with resume) and chats,
//! each a Tokio task on a small runtime of its own. The UI decides what to
//! do (which offers to take, where files go, what to tell the peer over
//! IRC); this only moves bytes and reports back.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// A transfer or chat, numbered by the UI.
pub type Id = u64;

/// What runs over a connection once it is up.
#[derive(Clone, Debug)]
pub enum Job {
    /// Receive into `path`, starting at `offset` (resume: the file keeps
    /// its first `offset` bytes). `size`: what the sender announced.
    Recv {
        path: PathBuf,
        offset: u64,
        size: Option<u64>,
    },
    /// Send `path` (`size` bytes) from `offset`, or from the offset a
    /// later [`Cmd::SetOffset`] sets (a RESUME before the peer connects).
    Send {
        path: PathBuf,
        size: u64,
        offset: u64,
    },
    Chat,
}

#[derive(Clone, Debug)]
pub enum Cmd {
    /// Connect to the peer and run `job`.
    Connect {
        id: Id,
        addr: SocketAddr,
        job: Job,
    },
    /// Listen (on a port in `ports`, 0–0 = any) for the peer and run `job`.
    Listen {
        id: Id,
        job: Job,
        ports: (u16, u16),
        v6: bool,
    },
    /// The peer asked to resume a send from `offset` (before connecting).
    SetOffset {
        id: Id,
        offset: u64,
    },
    /// A line for a DCC chat.
    ChatSend {
        id: Id,
        line: String,
    },
    Cancel {
        id: Id,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Listening {
        id: Id,
        port: u16,
    },
    Connected {
        id: Id,
        peer: SocketAddr,
    },
    /// `done`: bytes of the file there are now (offset included);
    /// `rate`: bytes per second over this connection.
    Progress {
        id: Id,
        done: u64,
        rate: f64,
    },
    Done {
        id: Id,
        bytes: u64,
        secs: f64,
    },
    Failed {
        id: Id,
        error: String,
    },
    ChatLine {
        id: Id,
        line: String,
    },
    /// A chat ended (by either side).
    Closed {
        id: Id,
    },
}

/// Timeouts.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// How long a listener waits for the peer.
    pub accept: Duration,
    pub connect: Duration,
    /// No data for this long ends a transfer.
    pub idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            accept: Duration::from_secs(180),
            connect: Duration::from_secs(30),
            idle: Duration::from_secs(120),
        }
    }
}

const PROGRESS_EVERY: Duration = Duration::from_millis(250);
const CHAT_LINE_MAX: usize = 8192;

struct Task {
    abort: tokio::task::AbortHandle,
    offset: Arc<AtomicU64>,
    chat: Option<mpsc::UnboundedSender<String>>,
}

/// Start the DCC thread. Commands go in, events come out.
pub fn spawn(timeouts: Timeouts) -> (async_channel::Sender<Cmd>, async_channel::Receiver<Event>) {
    let (ctx, crx) = async_channel::unbounded::<Cmd>();
    let (etx, erx) = async_channel::unbounded::<Event>();
    std::thread::Builder::new()
        .name("zchat-dcc".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build DCC runtime");
            rt.block_on(run(crx, etx, timeouts));
        })
        .expect("failed to spawn DCC thread");
    (ctx, erx)
}

/// The command loop (public for tests, which run it on their own runtime).
pub async fn run(
    cmds: async_channel::Receiver<Cmd>,
    events: async_channel::Sender<Event>,
    t: Timeouts,
) {
    let mut tasks: HashMap<Id, Task> = HashMap::new();
    while let Ok(cmd) = cmds.recv().await {
        tasks.retain(|_, t| !t.abort.is_finished());
        match cmd {
            Cmd::Connect { id, addr, job } => {
                let offset = Arc::new(AtomicU64::new(start_offset(&job)));
                let (chat, chat_rx) = chat_pair(&job);
                let ev = events.clone();
                let off = offset.clone();
                let h = tokio::spawn(async move {
                    let r = match tokio::time::timeout(t.connect, TcpStream::connect(addr)).await {
                        Err(_) => Err("connection timed out".to_string()),
                        Ok(Err(e)) => Err(e.to_string()),
                        Ok(Ok(s)) => Ok(s),
                    };
                    match r {
                        Ok(s) => run_job(id, s, addr, job, off, chat_rx, &ev, t).await,
                        Err(error) => {
                            let _ = ev.send(Event::Failed { id, error }).await;
                        }
                    }
                });
                tasks.insert(
                    id,
                    Task {
                        abort: h.abort_handle(),
                        offset,
                        chat,
                    },
                );
            }
            Cmd::Listen { id, job, ports, v6 } => {
                let offset = Arc::new(AtomicU64::new(start_offset(&job)));
                let (chat, chat_rx) = chat_pair(&job);
                let listener = match bind(ports, v6).await {
                    Ok(l) => l,
                    Err(e) => {
                        let _ = events
                            .send(Event::Failed {
                                id,
                                error: format!("can't listen: {e}"),
                            })
                            .await;
                        continue;
                    }
                };
                let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
                let _ = events.send(Event::Listening { id, port }).await;
                let ev = events.clone();
                let off = offset.clone();
                let h = tokio::spawn(async move {
                    match tokio::time::timeout(t.accept, listener.accept()).await {
                        Err(_) => {
                            let _ = ev
                                .send(Event::Failed {
                                    id,
                                    error: "the other side didn't connect in time".into(),
                                })
                                .await;
                        }
                        Ok(Err(e)) => {
                            let _ = ev
                                .send(Event::Failed {
                                    id,
                                    error: e.to_string(),
                                })
                                .await;
                        }
                        // One connection only: the listener is dropped here.
                        Ok(Ok((s, peer))) => {
                            drop(listener);
                            run_job(id, s, peer, job, off, chat_rx, &ev, t).await
                        }
                    }
                });
                tasks.insert(
                    id,
                    Task {
                        abort: h.abort_handle(),
                        offset,
                        chat,
                    },
                );
            }
            Cmd::SetOffset { id, offset } => {
                if let Some(t) = tasks.get(&id) {
                    t.offset.store(offset, Ordering::SeqCst);
                }
            }
            Cmd::ChatSend { id, line } => {
                if let Some(tx) = tasks.get(&id).and_then(|t| t.chat.as_ref()) {
                    let _ = tx.send(line);
                }
            }
            Cmd::Cancel { id } => {
                if let Some(t) = tasks.remove(&id) {
                    t.abort.abort();
                }
            }
        }
    }
    for t in tasks.values() {
        t.abort.abort();
    }
}

fn start_offset(job: &Job) -> u64 {
    match job {
        Job::Send { offset, .. } => *offset,
        _ => 0,
    }
}

type ChatPair = (
    Option<mpsc::UnboundedSender<String>>,
    Option<mpsc::UnboundedReceiver<String>>,
);

fn chat_pair(job: &Job) -> ChatPair {
    if matches!(job, Job::Chat) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    }
}

async fn bind(ports: (u16, u16), v6: bool) -> std::io::Result<TcpListener> {
    let ip = if v6 {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    } else {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    };
    let (lo, hi) = ports;
    if lo == 0 || hi < lo {
        return TcpListener::bind((ip, 0)).await;
    }
    let mut last = None;
    for p in lo..=hi {
        match TcpListener::bind((ip, p)).await {
            Ok(l) => return Ok(l),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free port in the DCC port range")))
}

#[allow(clippy::too_many_arguments)]
async fn run_job(
    id: Id,
    s: TcpStream,
    peer: SocketAddr,
    job: Job,
    offset: Arc<AtomicU64>,
    chat_rx: Option<mpsc::UnboundedReceiver<String>>,
    ev: &async_channel::Sender<Event>,
    t: Timeouts,
) {
    let _ = s.set_nodelay(true);
    let _ = ev.send(Event::Connected { id, peer }).await;
    let r = match job {
        Job::Recv { path, offset, size } => recv(id, s, path, offset, size, ev, t).await,
        Job::Send { path, size, .. } => {
            let from = offset.load(Ordering::SeqCst).min(size);
            send(id, s, path, from, size, ev, t).await
        }
        Job::Chat => {
            chat(id, s, chat_rx.expect("chat channel"), ev).await;
            return;
        }
    };
    let _ = ev
        .send(match r {
            Ok((bytes, secs)) => Event::Done { id, bytes, secs },
            Err(error) => Event::Failed { id, error },
        })
        .await;
}

/// Receive a file. Acknowledges every chunk with the 32-bit big-endian
/// count of bytes so far (the classic DCC ack; wraps past 4 GiB).
async fn recv(
    id: Id,
    mut s: TcpStream,
    path: PathBuf,
    offset: u64,
    size: Option<u64>,
    ev: &async_channel::Sender<Event>,
    t: Timeouts,
) -> Result<(u64, f64), String> {
    let mut f = if offset > 0 {
        let f = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .await
            .map_err(|e| format!("can't open {}: {e}", path.display()))?;
        f.set_len(offset).await.map_err(|e| e.to_string())?;
        let mut f = f;
        f.seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(|e| e.to_string())?;
        f
    } else {
        tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .map_err(|e| format!("can't create {}: {e}", path.display()))?
    };
    let start = Instant::now();
    let mut last = Instant::now();
    let mut total = offset;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if size.is_some_and(|sz| total >= sz) {
            break;
        }
        let want = match size {
            Some(sz) => buf.len().min((sz - total).min(usize::MAX as u64) as usize),
            None => buf.len(),
        };
        let n = match tokio::time::timeout(t.idle, s.read(&mut buf[..want])).await {
            Err(_) => return Err("the transfer stalled".into()),
            Ok(Err(e)) => return Err(e.to_string()),
            Ok(Ok(n)) => n,
        };
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])
            .await
            .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        total += n as u64;
        // Some senders wait for acks; a sender that doesn't may have
        // closed already, so a failed ack isn't an error.
        let _ = s.write_all(&(total as u32).to_be_bytes()).await;
        if last.elapsed() >= PROGRESS_EVERY {
            last = Instant::now();
            let rate = (total - offset) as f64 / start.elapsed().as_secs_f64().max(0.001);
            let _ = ev
                .send(Event::Progress {
                    id,
                    done: total,
                    rate,
                })
                .await;
        }
    }
    f.flush().await.map_err(|e| e.to_string())?;
    drop(f);
    if let Some(sz) = size {
        if total < sz {
            return Err(format!(
                "the connection closed after {} of {} (/dcc get again resumes)",
                super::proto::human_size(total),
                super::proto::human_size(sz)
            ));
        }
    }
    let _ = s.shutdown().await;
    Ok((total, start.elapsed().as_secs_f64()))
}

/// Send a file from `from`, then wait (a while) for the receiver's last
/// ack or for it to close, so nothing is cut off.
async fn send(
    id: Id,
    s: TcpStream,
    path: PathBuf,
    from: u64,
    size: u64,
    ev: &async_channel::Sender<Event>,
    t: Timeouts,
) -> Result<(u64, f64), String> {
    let mut f = tokio::fs::File::open(&path)
        .await
        .map_err(|e| format!("can't open {}: {e}", path.display()))?;
    if from > 0 {
        f.seek(std::io::SeekFrom::Start(from))
            .await
            .map_err(|e| e.to_string())?;
    }
    let (mut rd, mut wr) = s.into_split();
    // Read acks in the background: the newest one, or None once closed.
    let acked = Arc::new(AtomicU64::new(u64::MAX));
    let closed = Arc::new(tokio::sync::Notify::new());
    let reader = {
        let acked = acked.clone();
        let closed = closed.clone();
        tokio::spawn(async move {
            let mut b = [0u8; 4];
            let mut have = 0;
            loop {
                match rd.read(&mut b[have..]).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        have += n;
                        if have == 4 {
                            acked.store(u32::from_be_bytes(b) as u64, Ordering::SeqCst);
                            have = 0;
                            closed.notify_waiters();
                        }
                    }
                }
            }
            acked.store(u64::MAX - 1, Ordering::SeqCst);
            closed.notify_waiters();
        })
    };
    let start = Instant::now();
    let mut last = Instant::now();
    let mut total = from;
    let mut buf = vec![0u8; 64 * 1024];
    while total < size {
        let want = buf
            .len()
            .min((size - total).min(usize::MAX as u64) as usize);
        let n = f
            .read(&mut buf[..want])
            .await
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        if n == 0 {
            reader.abort();
            return Err(format!("{} got shorter while sending", path.display()));
        }
        match tokio::time::timeout(t.idle, wr.write_all(&buf[..n])).await {
            Err(_) => {
                reader.abort();
                return Err("the transfer stalled".into());
            }
            Ok(Err(e)) => {
                reader.abort();
                return Err(e.to_string());
            }
            Ok(Ok(())) => {}
        }
        total += n as u64;
        if last.elapsed() >= PROGRESS_EVERY {
            last = Instant::now();
            let rate = (total - from) as f64 / start.elapsed().as_secs_f64().max(0.001);
            let _ = ev
                .send(Event::Progress {
                    id,
                    done: total,
                    rate,
                })
                .await;
        }
    }
    let _ = wr.flush().await;
    // Wait for the final ack (low 32 bits of the size) or the close.
    let want = size as u32 as u64;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let a = acked.load(Ordering::SeqCst);
        if a == want || a == u64::MAX - 1 {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let _ = tokio::time::timeout(left.min(Duration::from_millis(500)), closed.notified()).await;
    }
    reader.abort();
    let _ = wr.shutdown().await;
    Ok((total, start.elapsed().as_secs_f64()))
}

/// A DCC chat: lines both ways, newline-terminated.
async fn chat(
    id: Id,
    s: TcpStream,
    mut out: mpsc::UnboundedReceiver<String>,
    ev: &async_channel::Sender<Event>,
) {
    let (mut rd, mut wr) = s.into_split();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        tokio::select! {
            r = rd.read(&mut chunk) => {
                let n = match r { Ok(0) | Err(_) => break, Ok(n) => n };
                buf.extend_from_slice(&chunk[..n]);
                while let Some(i) = buf.iter().position(|&b| b == b'\n') {
                    let raw: Vec<u8> = buf.drain(..=i).collect();
                    let line = String::from_utf8_lossy(&raw)
                        .trim_end_matches(['\r', '\n'])
                        .to_string();
                    let _ = ev.send(Event::ChatLine { id, line }).await;
                }
                if buf.len() > CHAT_LINE_MAX {
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    buf.clear();
                    let _ = ev.send(Event::ChatLine { id, line }).await;
                }
            }
            line = out.recv() => {
                let Some(line) = line else { break };
                let mut l = line.replace(['\r', '\n'], " ");
                l.push('\n');
                if wr.write_all(l.as_bytes()).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = ev.send(Event::Closed { id }).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zchat-dcc-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        let _ = std::fs::remove_file(&p);
        p
    }

    async fn next(rx: &async_channel::Receiver<Event>) -> Event {
        loop {
            let e = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .expect("event")
                .unwrap();
            if !matches!(e, Event::Progress { .. }) {
                return e;
            }
        }
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 251) as u8).collect()
    }

    /// Send a file over loopback, the receiver resuming from `resume`.
    async fn transfer(resume: usize) {
        let body = data(300_000);
        let src = tmp(&format!("src-{resume}"));
        std::fs::write(&src, &body).unwrap();
        let dst = tmp(&format!("dst-{resume}"));
        if resume > 0 {
            std::fs::write(&dst, &body[..resume]).unwrap();
        }
        let (ctx, crx) = async_channel::unbounded();
        let (etx, erx) = async_channel::unbounded();
        tokio::spawn(run(crx, etx, Timeouts::default()));
        ctx.send(Cmd::Listen {
            id: 1,
            job: Job::Send {
                path: src.clone(),
                size: body.len() as u64,
                offset: 0,
            },
            ports: (0, 0),
            v6: false,
        })
        .await
        .unwrap();
        let Event::Listening { port, .. } = next(&erx).await else {
            panic!()
        };
        ctx.send(Cmd::SetOffset {
            id: 1,
            offset: resume as u64,
        })
        .await
        .unwrap();
        ctx.send(Cmd::Connect {
            id: 2,
            addr: SocketAddr::from(([127, 0, 0, 1], port)),
            job: Job::Recv {
                path: dst.clone(),
                offset: resume as u64,
                size: Some(body.len() as u64),
            },
        })
        .await
        .unwrap();
        let mut done = 0;
        while done < 2 {
            match next(&erx).await {
                Event::Connected { .. } => {}
                Event::Done { bytes, .. } => {
                    assert_eq!(bytes, body.len() as u64);
                    done += 1;
                }
                e => panic!("{e:?}"),
            }
        }
        assert_eq!(std::fs::read(&dst).unwrap(), body);
    }

    #[tokio::test]
    async fn sends_and_receives() {
        transfer(0).await;
    }

    #[tokio::test]
    async fn resumes() {
        transfer(123_457).await;
    }

    #[tokio::test]
    async fn refuses_to_overwrite() {
        let dst = tmp("exists");
        std::fs::write(&dst, b"keep").unwrap();
        let (ctx, crx) = async_channel::unbounded();
        let (etx, erx) = async_channel::unbounded();
        tokio::spawn(run(crx, etx, Timeouts::default()));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.write_all(b"evil").await;
        });
        ctx.send(Cmd::Connect {
            id: 1,
            addr,
            job: Job::Recv {
                path: dst.clone(),
                offset: 0,
                size: Some(4),
            },
        })
        .await
        .unwrap();
        loop {
            match next(&erx).await {
                Event::Connected { .. } => {}
                Event::Failed { .. } => break,
                e => panic!("{e:?}"),
            }
        }
        assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn short_transfer_fails() {
        let dst = tmp("short");
        let (ctx, crx) = async_channel::unbounded();
        let (etx, erx) = async_channel::unbounded();
        tokio::spawn(run(crx, etx, Timeouts::default()));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.write_all(b"half").await;
            // Take the acknowledgements: closing with unread data resets
            // the connection.
            let _ = s.shutdown().await;
            let _ = s.read_to_end(&mut Vec::new()).await;
        });
        ctx.send(Cmd::Connect {
            id: 1,
            addr,
            job: Job::Recv {
                path: dst.clone(),
                offset: 0,
                size: Some(8),
            },
        })
        .await
        .unwrap();
        loop {
            match next(&erx).await {
                Event::Connected { .. } => {}
                Event::Failed { error, .. } => {
                    assert!(error.contains("resumes"), "{error}");
                    break;
                }
                e => panic!("{e:?}"),
            }
        }
        assert_eq!(std::fs::read(&dst).unwrap(), b"half");
    }

    #[tokio::test]
    async fn chats() {
        let (ctx, crx) = async_channel::unbounded();
        let (etx, erx) = async_channel::unbounded();
        tokio::spawn(run(crx, etx, Timeouts::default()));
        ctx.send(Cmd::Listen {
            id: 1,
            job: Job::Chat,
            ports: (0, 0),
            v6: false,
        })
        .await
        .unwrap();
        let Event::Listening { port, .. } = next(&erx).await else {
            panic!()
        };
        let mut peer = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        assert!(matches!(next(&erx).await, Event::Connected { .. }));
        peer.write_all(b"hello\r\nwor").await.unwrap();
        assert_eq!(
            next(&erx).await,
            Event::ChatLine {
                id: 1,
                line: "hello".into()
            }
        );
        peer.write_all(b"ld\n").await.unwrap();
        assert_eq!(
            next(&erx).await,
            Event::ChatLine {
                id: 1,
                line: "world".into()
            }
        );
        ctx.send(Cmd::ChatSend {
            id: 1,
            line: "hi\nthere".into(),
        })
        .await
        .unwrap();
        let mut b = [0u8; 9];
        peer.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"hi there\n");
        drop(peer);
        assert_eq!(next(&erx).await, Event::Closed { id: 1 });
    }
}
