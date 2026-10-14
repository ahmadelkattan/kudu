//! The CLI's side of the named pipe (Windows). The same API as the Unix socket's client.
//!
//! The pipe is opened at the identification level only (a server can't act as the user), and
//! the server's user SID must be this user's: a pipe squatted by another user is refused.

use crate::paths::Paths;
use crate::proto::{ProbeEvent, Request, Response};
use crate::win;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::PeekNamedPipe;

/// `SECURITY_IDENTIFICATION`, for `security_qos_flags`.
const SECURITY_IDENTIFICATION: u32 = 1 << 16;
const ERROR_PIPE_BUSY: i32 = 231;

/// A pipe end whose reads can time out (by peeking before reading).
struct PipeRead {
    file: File,
    timeout: Option<Duration>,
}

impl Read for PipeRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(t) = self.timeout {
            let deadline = Instant::now() + t;
            loop {
                let mut avail = 0u32;
                let ok = unsafe {
                    PeekNamedPipe(
                        HANDLE(self.file.as_raw_handle()),
                        None,
                        0,
                        None,
                        Some(&mut avail),
                        None,
                    )
                };
                if ok.is_err() {
                    // The server hung up: the read below reports it.
                    break;
                }
                if avail > 0 {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "pipe read timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        match self.file.read(buf) {
            // A closed pipe is the end of the stream.
            Err(e) if e.raw_os_error() == Some(109) => Ok(0),
            r => r,
        }
    }
}

pub struct Client {
    reader: BufReader<PipeRead>,
    writer: File,
}

fn open(paths: &Paths) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(&paths.socket)
}

impl Client {
    /// Connects to the daemon that owns this store, or `Ok(None)` when none is running.
    pub fn connect(paths: &Paths) -> io::Result<Option<Client>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let file = loop {
            match open(paths) {
                Ok(f) => break f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                // Every instance is taken for a moment: the server makes the next one.
                Err(e)
                    if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e),
            }
        };
        let me = win::user_sid()?;
        match win::pipe_server_sid(&file) {
            Ok(sid) if win::peer_allowed(&sid, &me) => {}
            Ok(_) | Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "{} is served by another user's process; refusing to talk to it",
                        paths.socket.display()
                    ),
                ))
            }
        }
        let writer = file.try_clone()?;
        Ok(Some(Client {
            reader: BufReader::new(PipeRead {
                file,
                timeout: None,
            }),
            writer,
        }))
    }

    pub fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        self.reader.get_mut().timeout = t;
        Ok(())
    }

    fn send(&mut self, req: &Request) -> io::Result<()> {
        let mut line = serde_json::to_vec(req).map_err(io::Error::other)?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        self.writer.flush()
    }

    fn read_line<T: serde::de::DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        serde_json::from_str(&line)
            .map(Some)
            .map_err(io::Error::other)
    }

    pub fn request(&mut self, req: &Request) -> io::Result<Response> {
        self.send(req)?;
        self.read_line()?
            .ok_or_else(|| io::Error::other("the daemon closed the connection"))
    }

    /// Streams recorded events to `each` until it returns `false` or the daemon stops.
    pub fn probe(&mut self, all: bool, mut each: impl FnMut(ProbeEvent) -> bool) -> io::Result<()> {
        let ack = self.request(&Request::Probe { all })?;
        if !ack.ok {
            return Err(io::Error::other(ack.error.unwrap_or_default()));
        }
        while let Some(ev) = self.read_line::<ProbeEvent>()? {
            if !each(ev) {
                break;
            }
        }
        Ok(())
    }

    /// The pipe's owner and ACL in SDDL, as the client sees it.
    pub fn pipe_sddl(&self) -> io::Result<String> {
        win::object_sddl(&self.writer)
    }
}
