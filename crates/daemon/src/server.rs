//! The local socket: a Unix socket beside the database, mode 0600 inside a 0700 directory, that
//! only the daemon's own user may talk to (checked on every connection with the peer's
//! credentials). No TCP port is ever opened.

use crate::paths::Paths;
use crate::proto::{Request, Response};
use crate::service::Msg;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// How long a request may wait for the recorder thread before the client is told so.
const REPLY_TIMEOUT: Duration = Duration::from_secs(120);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// The connecting process's user id.
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut _ as *mut libc::c_void,
                &mut len,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
}

/// The rule: only the daemon's own user. Root gets no exception either; it can read the files
/// anyway, but it has no business driving a user's recorder.
pub fn peer_allowed(peer_uid: u32, own_uid: u32) -> bool {
    peer_uid == own_uid
}

pub fn own_uid() -> u32 {
    unsafe { libc::geteuid() }
}

/// Binds the socket. Any socket file already there is stale (the caller holds the store lock),
/// so it is replaced.
pub fn bind(paths: &Paths) -> io::Result<UnixListener> {
    if !paths.socket_path_fits() {
        return Err(io::Error::other(format!(
            "the socket path is too long for macOS ({} bytes, at most {}): {}",
            paths.socket.as_os_str().len(),
            crate::paths::MAX_SOCKET_PATH,
            paths.socket.display()
        )));
    }
    match std::fs::remove_file(&paths.socket) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(&paths.socket)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&paths.socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// A running accept loop.
pub struct Server {
    stop: Arc<AtomicBool>,
    socket: std::path::PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Stops accepting and removes the socket file.
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept.
        let _ = UnixStream::connect(&self.socket);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

pub fn serve(listener: UnixListener, paths: &Paths, tx: Sender<Msg>) -> Server {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new()
        .name("solo-socket".into())
        .spawn(move || {
            let me = own_uid();
            for conn in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = conn else { continue };
                match peer_uid(&stream) {
                    Ok(uid) if peer_allowed(uid, me) => {}
                    // Another user, or no credentials: close without a word.
                    _ => continue,
                }
                let tx = tx.clone();
                let _ = std::thread::Builder::new()
                    .name("solo-client".into())
                    .spawn(move || {
                        let _ = handle(stream, tx);
                    });
            }
        })
        .expect("spawn the socket thread");
    Server {
        stop,
        socket: paths.socket.clone(),
        thread: Some(thread),
    }
}

fn write_line(stream: &mut UnixStream, value: &impl serde::Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)
}

fn handle(stream: UnixStream, tx: Sender<Msg>) -> io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut out = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                write_line(&mut out, &Response::err(format!("bad request: {e}")))?;
                continue;
            }
        };
        if let Request::Probe { all } = req {
            let (ptx, prx) = mpsc::channel();
            if tx.send(Msg::Probe { all, tx: ptx }).is_err() {
                return Ok(());
            }
            write_line(
                &mut out,
                &Response::ok(serde_json::json!({ "probe": true })),
            )?;
            // Streams until the client hangs up (the write fails) or the daemon stops.
            for ev in prx {
                write_line(&mut out, &ev)?;
            }
            return Ok(());
        }
        let (rtx, rrx) = mpsc::channel();
        if tx.send(Msg::Request(req, rtx)).is_err() {
            write_line(&mut out, &Response::err("the daemon is stopping"))?;
            return Ok(());
        }
        let resp = rrx
            .recv_timeout(REPLY_TIMEOUT)
            .unwrap_or_else(|_| Response::err("the daemon did not answer in time"));
        write_line(&mut out, &resp)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_user_may_connect() {
        assert!(peer_allowed(501, 501));
        assert!(!peer_allowed(502, 501), "another user is refused");
        assert!(!peer_allowed(0, 501), "root is refused too");
    }
}
