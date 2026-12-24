//! The byte transports under a link (specification section 1).
//!
//! A link reads on one thread and writes from others, so a transport is two
//! halves plus an optional way to wake a blocked read. Two real transports
//! exist on the unit: a TCP socket to an agent on another node, and the
//! peer's resource-manager file `/dev/eso/<path>` for an agent on the same
//! node. Both carry the same frames.

use core::fmt;
use core::str::FromStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Where a peer agent is reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// `address:port` of a TCP listener.
    Tcp(String),
    /// Path of the peer's resource-manager file.
    File(PathBuf),
}

/// The text is not an endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointParseError(String);

impl fmt::Display for EndpointParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "'{}' is not an endpoint (use /path, file:/path, address:port or tcp:address:port)",
            self.0
        )
    }
}

impl std::error::Error for EndpointParseError {}

impl FromStr for Endpoint {
    type Err = EndpointParseError;

    /// Accepts `/path` and `file:/path` for a file, `address:port` and
    /// `tcp:address:port` for TCP.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || EndpointParseError(text.to_owned());
        if let Some(path) = text.strip_prefix("file:") {
            if path.is_empty() {
                return Err(bad());
            }
            return Ok(Endpoint::File(PathBuf::from(path)));
        }
        if text.starts_with('/') {
            return Ok(Endpoint::File(PathBuf::from(text)));
        }
        let address = text.strip_prefix("tcp:").unwrap_or(text);
        match address.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() => {
                Ok(Endpoint::Tcp(address.to_owned()))
            }
            _ => Err(bad()),
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Endpoint::Tcp(address) => write!(f, "tcp:{address}"),
            Endpoint::File(path) => write!(f, "file:{}", path.display()),
        }
    }
}

/// What a `read()` of 0 bytes on a resource-manager file means.
///
/// Unknown on a unit (specification section 8, item 2). The Java client
/// reads the same file with a blocking call and takes a 0-byte read as the
/// end of the stream; since the HMI's links to native agents stay up, the
/// native side is expected to block the read until data is there. That is
/// an inference, so the other reading stays available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZeroRead {
    /// 0 bytes is the end of the stream (the Java client's reading).
    EndOfStream,
    /// 0 bytes means "nothing pending": wait this long and read again. Only
    /// for a unit that turns out to answer that way; the link then never
    /// sees the end of the stream on its own.
    RetryAfter(Duration),
}

/// Lets one object serve as the read half and the write half at once, for
/// types whose shared reference reads and writes (`TcpStream`, `File`). No
/// descriptor is duplicated: reader and writers use the one descriptor, as
/// the Java client does.
struct Shared<T>(Arc<T>);

impl<T> Read for Shared<T>
where
    for<'a> &'a T: Read,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl<T> Write for Shared<T>
where
    for<'a> &'a T: Write,
{
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// Applies a [`ZeroRead::RetryAfter`] policy to a reader.
struct RetryOnZero<R> {
    inner: R,
    pause: Duration,
}

impl<R: Read> Read for RetryOnZero<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let count = self.inner.read(buf)?;
            if count > 0 {
                return Ok(count);
            }
            std::thread::sleep(self.pause);
        }
    }
}

/// The two halves of one connection to a peer agent.
pub struct Transport {
    pub(crate) reader: Box<dyn Read + Send>,
    pub(crate) writer: Box<dyn Write + Send>,
    pub(crate) wake_reader: Option<Box<dyn Fn() + Send + Sync>>,
    pub(crate) description: String,
}

impl fmt::Debug for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transport")
            .field("description", &self.description)
            .field("wake_reader", &self.wake_reader.is_some())
            .finish_non_exhaustive()
    }
}

impl Transport {
    /// Any pair of halves: `reader` yields what the peer sends, `writer`
    /// takes what goes to the peer. The reader must block until data is
    /// there and return 0 only at the end of the stream.
    pub fn from_halves(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> Self {
        Transport {
            reader: Box::new(reader),
            writer: Box::new(writer),
            wake_reader: None,
            description: "caller-supplied halves".to_owned(),
        }
    }

    /// One object that reads and writes through a shared reference (a
    /// `TcpStream`, a `UnixStream`, a `File`), used for both halves.
    pub fn from_shared<T>(stream: Arc<T>) -> Self
    where
        T: Send + Sync + 'static,
        for<'a> &'a T: Read + Write,
    {
        Transport {
            reader: Box::new(Shared(Arc::clone(&stream))),
            writer: Box::new(Shared(stream)),
            wake_reader: None,
            description: "caller-supplied stream".to_owned(),
        }
    }

    /// Give the transport a way to make a blocked read return, which
    /// [`crate::link::Link::close`] calls so that the reader thread ends.
    #[must_use]
    pub fn with_reader_wake(mut self, wake: impl Fn() + Send + Sync + 'static) -> Self {
        self.wake_reader = Some(Box::new(wake));
        self
    }

    /// Connect to a TCP endpoint (`address:port`), the transport to an agent
    /// on another node, for example `MIBRoot` on the RCC.
    ///
    /// What is set on the socket, and why it may differ from the Java
    /// client:
    ///
    /// * `TCP_NODELAY` is set. Frames are small and each one is an event
    ///   (a touch, a key); delaying them for coalescing has no benefit. This
    ///   changes segment boundaries only, never the byte stream.
    /// * No read timeout. The Java client sets 2000 ms and ignores every
    ///   timeout, which is the same as a blocking read.
    /// * `SO_KEEPALIVE` is NOT set, although the Java client sets it: `std`
    ///   has no call for it, and this crate takes no dependency and no
    ///   `unsafe` for an option that changes nothing in the protocol. A peer
    ///   that vanishes without closing is then noticed at the next write.
    ///
    /// `connect_timeout` bounds each connection attempt; `None` leaves the
    /// bound to the operating system, as the Java client does.
    ///
    /// # Errors
    ///
    /// Any error of name resolution or of the connection attempt.
    pub fn tcp(address: &str, connect_timeout: Option<Duration>) -> io::Result<Self> {
        let stream = match connect_timeout {
            None => TcpStream::connect(address)?,
            Some(timeout) => {
                let mut last_error = None;
                let mut connected = None;
                for candidate in address.to_socket_addrs()? {
                    match TcpStream::connect_timeout(&candidate, timeout) {
                        Ok(stream) => {
                            connected = Some(stream);
                            break;
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
                match (connected, last_error) {
                    (Some(stream), _) => stream,
                    (None, Some(error)) => return Err(error),
                    (None, None) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("'{address}' resolves to no address"),
                        ))
                    }
                }
            }
        };
        Self::over_tcp(stream, format!("tcp:{address}"))
    }

    /// Use a connected TCP stream (see [`Transport::tcp`] for the options).
    ///
    /// # Errors
    ///
    /// An error from setting `TCP_NODELAY`.
    pub fn from_tcp_stream(stream: TcpStream) -> io::Result<Self> {
        Self::over_tcp(stream, "tcp stream".to_owned())
    }

    fn over_tcp(stream: TcpStream, description: String) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        let stream = Arc::new(stream);
        let for_wake = Arc::clone(&stream);
        Ok(Transport {
            reader: Box::new(Shared(Arc::clone(&stream))),
            writer: Box::new(Shared(stream)),
            wake_reader: Some(Box::new(move || {
                // The result does not matter: an error means the socket is
                // already down, which is the state asked for.
                let _ = for_wake.shutdown(Shutdown::Both);
            })),
            description,
        })
    }

    /// Open the resource-manager file of an agent on the same node, for
    /// example `/dev/eso/broker`.
    ///
    /// The file is opened for reading and writing WITHOUT create (the Java
    /// client's `RandomAccessFile(path, "rw")` would create a regular file
    /// under `/dev/eso` when the peer is not running; here a missing peer is
    /// an error). One `open()` is one connection. Frames are then moved with
    /// plain `read()` and `write()` on that one descriptor, one `write()`
    /// call per frame.
    ///
    /// Not verified on a unit (specification section 8, item 2), and what
    /// this constructor does about each point:
    ///
    /// * Whether `read()` blocks until data is there or returns 0: see
    ///   [`ZeroRead`]; the caller chooses.
    /// * Whether `select` or `ionotify` works on the descriptor: not used.
    ///   The link reads with a blocking call on its own thread.
    /// * Whether one `write()` must hold a whole frame: the link passes each
    ///   frame to the transport in one call, but `write_all` would continue
    ///   after a short write; if the resource manager accepts only whole
    ///   frames, a short write is an error there and shows up as one.
    /// * Nothing can wake a read that is blocked in the resource manager, so
    ///   after [`crate::link::Link::close`] the reader thread ends only when
    ///   the peer closes, sends something, or the process exits.
    ///
    /// # Errors
    ///
    /// Any error of `open()`, in particular "not found" when the peer agent
    /// is not running.
    pub fn file(path: &Path, zero_read: ZeroRead) -> io::Result<Self> {
        let file: File = OpenOptions::new().read(true).write(true).open(path)?;
        let file = Arc::new(file);
        let reader: Box<dyn Read + Send> = match zero_read {
            ZeroRead::EndOfStream => Box::new(Shared(Arc::clone(&file))),
            ZeroRead::RetryAfter(pause) => Box::new(RetryOnZero {
                inner: Shared(Arc::clone(&file)),
                pause,
            }),
        };
        Ok(Transport {
            reader,
            writer: Box::new(Shared(file)),
            wake_reader: None,
            description: format!("file:{}", path.display()),
        })
    }

    /// Open an [`Endpoint`] with the given choices for each kind.
    ///
    /// # Errors
    ///
    /// As [`Transport::tcp`] and [`Transport::file`].
    pub fn open(
        endpoint: &Endpoint,
        connect_timeout: Option<Duration>,
        zero_read: ZeroRead,
    ) -> io::Result<Self> {
        match endpoint {
            Endpoint::Tcp(address) => Self::tcp(address, connect_timeout),
            Endpoint::File(path) => Self::file(path, zero_read),
        }
    }

    /// What the transport is connected to, for messages.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_text_forms() {
        assert_eq!(
            "/dev/eso/broker".parse(),
            Ok(Endpoint::File(PathBuf::from("/dev/eso/broker")))
        );
        assert_eq!(
            "file:/dev/eso/broker".parse(),
            Ok(Endpoint::File(PathBuf::from("/dev/eso/broker")))
        );
        assert_eq!(
            "10.0.0.16:21400".parse(),
            Ok(Endpoint::Tcp("10.0.0.16:21400".to_owned()))
        );
        assert_eq!(
            "tcp:10.0.0.16:21400".parse(),
            Ok(Endpoint::Tcp("10.0.0.16:21400".to_owned()))
        );
        for bad in [
            "",
            "file:",
            "host",
            "host:",
            ":80",
            "host:port",
            "host:70000",
        ] {
            assert!(bad.parse::<Endpoint>().is_err(), "{bad}");
        }
        assert_eq!(
            Endpoint::Tcp("10.0.0.16:21400".to_owned()).to_string(),
            "tcp:10.0.0.16:21400"
        );
    }

    #[test]
    fn missing_file_is_an_error_and_is_not_created() {
        let path =
            std::env::temp_dir().join(format!("eso-comm-no-such-peer-{}", std::process::id()));
        let error = Transport::file(&path, ZeroRead::EndOfStream).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!path.exists());
    }

    #[test]
    fn retry_on_zero_reads_again_until_data_arrives() {
        struct Sparse(Vec<Option<u8>>);
        impl Read for Sparse {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                match self.0.pop() {
                    Some(Some(byte)) => {
                        buf[0] = byte;
                        Ok(1)
                    }
                    Some(None) => Ok(0),
                    None => Err(io::Error::other("script used up")),
                }
            }
        }
        let mut reader = RetryOnZero {
            inner: Sparse(vec![Some(7), None, None]),
            pause: Duration::from_millis(1),
        };
        let mut buf = [0u8; 4];
        assert_eq!(reader.read(&mut buf).unwrap(), 1);
        assert_eq!(buf[0], 7);
    }
}
