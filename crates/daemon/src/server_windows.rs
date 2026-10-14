//! The local server on Windows: a named pipe (`Paths::socket` holds its name), with an ACL for
//! this user and SYSTEM only, local clients only, and the client's user SID checked on every
//! connection. It speaks the same JSON lines as the Unix socket (`proto.rs`). No TCP port is
//! ever opened.

use crate::paths::Paths;
use crate::proto::{Request, Response};
use crate::service::Msg;
use crate::win;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

/// How long a request may wait for the recorder thread before the client is told so.
const REPLY_TIMEOUT: Duration = Duration::from_secs(120);
const BUFFER: u32 = 64 * 1024;

pub use crate::win::peer_allowed;

/// The first instance of the pipe, created by [`bind`]. Creating it with
/// `FILE_FLAG_FIRST_PIPE_INSTANCE` fails if anyone (another daemon, or a process squatting the
/// name) already serves it.
pub struct Listener {
    name: Vec<u16>,
    first: Option<OwnedHandle>,
    security: win::PipeSecurity,
}

fn create_instance(
    name: &[u16],
    security: &win::PipeSecurity,
    first: bool,
) -> io::Result<OwnedHandle> {
    let mut open_mode = FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_DUPLEX.0);
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            Some(&security.attrs),
        )
    };
    if h == INVALID_HANDLE_VALUE || h.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}

/// Creates the pipe. The caller holds the store lock, so a pipe already there belongs to
/// someone else: that is an error, never a takeover.
pub fn bind(paths: &Paths) -> io::Result<Listener> {
    let name = win::wide(&paths.socket);
    let security = win::PipeSecurity::new()?;
    let first = create_instance(&name, &security, true).map_err(|e| {
        io::Error::other(format!(
            "cannot create the pipe {} (another process serves it?): {e}",
            paths.socket.display()
        ))
    })?;
    Ok(Listener {
        name,
        first: Some(first),
        security,
    })
}

/// A running accept loop.
pub struct Server {
    stop: Arc<AtomicBool>,
    pipe: std::path::PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Stops accepting.
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking connect.
        let _ = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.pipe);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn serve(listener: Listener, paths: &Paths, tx: Sender<Msg>) -> Server {
    serve_with(listener, paths, tx, None)
}

/// Serves the pipe; `on_shutdown` stops the daemon when a client asks it to.
pub fn serve_with(
    mut listener: Listener,
    paths: &Paths,
    tx: Sender<Msg>,
    on_shutdown: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Server {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new()
        .name("socket".into())
        .spawn(move || {
            let me = win::user_sid().unwrap_or_default();
            loop {
                let pipe = match listener.first.take() {
                    Some(p) => p,
                    None => match create_instance(&listener.name, &listener.security, false) {
                        Ok(p) => p,
                        Err(e) => {
                            eprintln!("{} daemon: pipe: {e}", kudu_brand::BIN);
                            std::thread::sleep(Duration::from_millis(500));
                            if stop2.load(Ordering::SeqCst) {
                                return;
                            }
                            continue;
                        }
                    },
                };
                let raw = HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&pipe));
                let connected = unsafe { ConnectNamedPipe(raw, None) };
                if let Err(e) = connected {
                    if e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                        continue;
                    }
                }
                if stop2.load(Ordering::SeqCst) {
                    return;
                }
                match win::pipe_client_sid(&pipe) {
                    Ok(sid) if peer_allowed(&sid, &me) => {}
                    // Another user, or one whose token can't be read: close without a word.
                    _ => {
                        unsafe {
                            let _ = DisconnectNamedPipe(raw);
                        }
                        continue;
                    }
                }
                let tx = tx.clone();
                let on_shutdown = on_shutdown.clone();
                let _ = std::thread::Builder::new()
                    .name("client".into())
                    .spawn(move || {
                        let _ = handle(File::from(pipe), tx, on_shutdown);
                    });
            }
        })
        .expect("spawn the pipe thread");
    Server {
        stop,
        pipe: paths.socket.clone(),
        thread: Some(thread),
    }
}

fn write_line(out: &mut File, value: &impl serde::Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value).map_err(io::Error::other)?;
    line.push(b'\n');
    out.write_all(&line)?;
    out.flush()
}

fn handle(
    pipe: File,
    tx: Sender<Msg>,
    on_shutdown: Option<Arc<dyn Fn() + Send + Sync>>,
) -> io::Result<()> {
    let mut out = pipe.try_clone()?;
    let reader = BufReader::new(pipe);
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
        if let Request::Shutdown = req {
            match &on_shutdown {
                Some(stop) => {
                    write_line(
                        &mut out,
                        &Response::ok(serde_json::json!({ "stopping": true })),
                    )?;
                    stop();
                }
                None => write_line(
                    &mut out,
                    &Response::err("this daemon can't be stopped this way"),
                )?,
            }
            return Ok(());
        }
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
