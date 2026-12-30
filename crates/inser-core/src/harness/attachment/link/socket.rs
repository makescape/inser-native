//! La ligne sous TLS : un socket privé, ou un port de cette seule machine. Un délai posé ici borne tout
//! l'échange, même face à un pair qui envoie octet par octet.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

enum Stream {
    Unix(UnixStream),
    Tcp(TcpStream),
}

pub(super) struct Socket {
    stream: Stream,
    /// Passé cet instant, plus rien n'est lu ni écrit.
    until: Option<Instant>,
}

impl From<UnixStream> for Socket {
    fn from(stream: UnixStream) -> Self {
        Self { stream: Stream::Unix(stream), until: None }
    }
}

impl From<TcpStream> for Socket {
    fn from(stream: TcpStream) -> Self {
        Self { stream: Stream::Tcp(stream), until: None }
    }
}

impl Socket {
    /// Borne tout ce qui suit à `until`. Sans borne, ce sont les délais par lecture qui valent.
    pub(super) fn by(&mut self, until: Option<Instant>) {
        self.until = until;
    }

    pub(super) fn try_clone(&self) -> io::Result<Self> {
        let stream = match &self.stream {
            Stream::Unix(s) => Stream::Unix(s.try_clone()?),
            Stream::Tcp(s) => Stream::Tcp(s.try_clone()?),
        };
        Ok(Self { stream, until: None })
    }

    pub(super) fn shutdown(&self) {
        let _ = match &self.stream {
            Stream::Unix(s) => s.shutdown(Shutdown::Both),
            Stream::Tcp(s) => s.shutdown(Shutdown::Both),
        };
    }

    pub(super) fn set_nonblocking(&self, on: bool) -> io::Result<()> {
        match &self.stream {
            Stream::Unix(s) => s.set_nonblocking(on),
            Stream::Tcp(s) => s.set_nonblocking(on),
        }
    }

    pub(super) fn set_read_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
        match &self.stream {
            Stream::Unix(s) => s.set_read_timeout(limit),
            Stream::Tcp(s) => s.set_read_timeout(limit),
        }
    }

    pub(super) fn set_write_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
        match &self.stream {
            Stream::Unix(s) => s.set_write_timeout(limit),
            Stream::Tcp(s) => s.set_write_timeout(limit),
        }
    }

    /// Le temps qui reste, ou l'échec si la borne est passée.
    fn left(&self) -> io::Result<Option<Duration>> {
        let Some(until) = self.until else { return Ok(None) };
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(Some(left)) }
    }
}

impl Read for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(left) = self.left()? {
            self.set_read_timeout(Some(left))?;
        }
        match &mut self.stream {
            Stream::Unix(s) => s.read(buffer),
            Stream::Tcp(s) => s.read(buffer),
        }
    }
}

impl Write for Socket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if let Some(left) = self.left()? {
            self.set_write_timeout(Some(left))?;
        }
        match &mut self.stream {
            Stream::Unix(s) => s.write(buffer),
            Stream::Tcp(s) => s.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.stream {
            Stream::Unix(s) => s.flush(),
            Stream::Tcp(s) => s.flush(),
        }
    }
}
