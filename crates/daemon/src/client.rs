//! The CLI's side of the socket.

use crate::paths::Paths;
use crate::proto::{ProbeEvent, Request, Response};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    /// Connects to the daemon that owns this store, or `Ok(None)` when none is running.
    pub fn connect(paths: &Paths) -> io::Result<Option<Client>> {
        match UnixStream::connect(&paths.socket) {
            Ok(s) => {
                let writer = s.try_clone()?;
                Ok(Some(Client {
                    reader: BufReader::new(s),
                    writer,
                }))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub fn set_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.writer.set_read_timeout(t)?;
        self.writer.set_write_timeout(t)
    }

    fn send(&mut self, req: &Request) -> io::Result<()> {
        let mut line = serde_json::to_vec(req).map_err(io::Error::other)?;
        line.push(b'\n');
        self.writer.write_all(&line)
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
}
