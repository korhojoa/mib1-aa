//! A framed Android Auto transport over any byte stream.
//!
//! [`FramedConn`] wraps a [`Read`] + [`Write`] stream and speaks whole messages:
//! [`FramedConn::send_message`] fragments a payload into frames and writes them,
//! and [`FramedConn::recv_message`] reads frames and reassembles one message per
//! channel. On the bench the stream is a [`std::net::TcpStream`] to the
//! Raspberry-QNX virtual-USB bridge (`devu-vaa`, which bridges the faked
//! phone's bulk endpoints to TCP); on the unit it will be the USB bulk
//! endpoints instead, behind the same interface.
//!
//! This layer is plaintext framing only. TLS (encrypted payloads) is a separate
//! concern and is not handled here.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};

use aa_frame::{
    encode_frame, fragment, parse_frame, EncryptionType, FrameHeader, MessageType, Reassembler,
};

/// Default per-frame payload cap used when splitting a message.
pub const DEFAULT_MAX_FRAME: usize = 16 * 1024;

/// Append the literal bytes written to / read from the stream for one CONTROL
/// frame to the `AA_DUMP` file, if set. `dir` is 'W' (written) or 'R' (read).
/// These are the complete on-the-wire frames: header and (possibly TLS)
/// payload exactly as they cross USB, no reconstruction. No timestamp: lines
/// are appended in I/O order, so their position between the session layer's
/// stamped lines gives the chronology. Best-effort like the session dump:
/// failures are ignored.
fn wire_dump(dir: char, bytes: &[u8]) {
    use std::fmt::Write as _;
    use std::io::Write as _;

    let Ok(path) = std::env::var("AA_DUMP") else {
        return;
    };
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    let mut hex = String::new();
    for b in bytes.iter().take(2048) {
        let _ = write!(hex, "{b:02x}");
    }
    let _ = writeln!(file, "{dir} raw len={} {bytes}", bytes.len(), bytes = hex);
}

const READ_CHUNK: usize = 8 * 1024;

/// A whole message received from the transport.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ReceivedMessage {
    /// The channel the message arrived on.
    pub channel: u8,
    /// The message-type bit of the frames: `Control` on a service channel
    /// marks a control id (channel open), `Specific` the channel's own ids.
    pub message_type: MessageType,
    /// Whether the frames carried the TLS-encryption flag. From
    /// [`FramedConn::recv_message`] the payload is then ciphertext; from
    /// [`FramedConn::recv_decrypted`] it is already plaintext.
    pub encrypted: bool,
    /// The reassembled message payload (message id followed by the body).
    pub payload: Vec<u8>,
}

/// A message-oriented connection over a framed byte stream.
pub struct FramedConn<S> {
    stream: S,
    max_frame: usize,
    read_buf: Vec<u8>,
    reassemblers: HashMap<u8, Reassembler>,
}

impl<S: Read + Write> FramedConn<S> {
    /// Wrap a stream with the default frame cap.
    #[must_use]
    pub fn new(stream: S) -> Self {
        Self::with_max_frame(stream, DEFAULT_MAX_FRAME)
    }

    /// Wrap a stream with an explicit per-frame payload cap.
    #[must_use]
    pub fn with_max_frame(stream: S, max_frame: usize) -> Self {
        FramedConn {
            stream,
            max_frame,
            read_buf: Vec::new(),
            reassemblers: HashMap::new(),
        }
    }

    /// Borrow the underlying stream.
    pub fn get_ref(&self) -> &S {
        &self.stream
    }

    /// Mutably borrow the underlying stream (e.g. to change its I/O timeout).
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.stream
    }

    /// Recover the underlying stream.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.stream
    }

    /// Fragment `payload` and write every frame for one message.
    ///
    /// # Errors
    ///
    /// Returns an error if the message cannot be framed (its length overflows
    /// the frame size fields) or if writing to the stream fails.
    pub fn send_message(
        &mut self,
        channel: u8,
        message_type: MessageType,
        encryption: EncryptionType,
        payload: &[u8],
    ) -> io::Result<()> {
        self.send_frames(channel, message_type, encryption, payload, |chunk| {
            Ok(chunk.to_vec())
        })
    }

    /// Fragment the plaintext `payload`, pass each frame's chunk through
    /// `encrypt`, and write the frames with the encryption flag set.
    ///
    /// Android Auto encrypts per frame: every frame's payload is its own TLS
    /// record(s), and a `First` frame's total size is the PLAINTEXT message
    /// length. Encrypting the whole message and fragmenting the ciphertext is
    /// not the same wire format.
    ///
    /// # Errors
    ///
    /// Returns an error if the message cannot be framed, `encrypt` fails, or
    /// writing to the stream fails.
    pub fn send_encrypted<F>(
        &mut self,
        channel: u8,
        message_type: MessageType,
        payload: &[u8],
        encrypt: F,
    ) -> io::Result<()>
    where
        F: FnMut(&[u8]) -> io::Result<Vec<u8>>,
    {
        self.send_frames(
            channel,
            message_type,
            EncryptionType::Encrypted,
            payload,
            encrypt,
        )
    }

    fn send_frames<F>(
        &mut self,
        channel: u8,
        message_type: MessageType,
        encryption: EncryptionType,
        payload: &[u8],
        mut transform: F,
    ) -> io::Result<()>
    where
        F: FnMut(&[u8]) -> io::Result<Vec<u8>>,
    {
        let template = FrameHeader {
            channel,
            frame_type: aa_frame::FrameType::Bulk,
            message_type,
            encryption,
        };
        let frames = fragment(template, payload, self.max_frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        for frame in &frames {
            let wire = transform(&frame.payload)?;
            let bytes = encode_frame(frame.header, frame.total_size, &wire)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            // Dump the literal bytes handed to the USB write for
            // the CONTROL channel - the complete on-the-wire frame including
            // its header, no reconstruction. Media channels are already
            // dumped (decrypted, at the session layer); dumping their raw
            // frames would only bury the control-plane evidence in bulk.
            if channel == 0 {
                wire_dump('W', &bytes);
            }
            self.stream.write_all(&bytes)?;
        }
        self.stream.flush()
    }

    /// Read frames until one whole message is reassembled, and return it.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::UnexpectedEof`] if the stream closes before a
    /// message completes, [`io::ErrorKind::InvalidData`] if the frame sequence
    /// is malformed, or any underlying read error.
    pub fn recv_message(&mut self) -> io::Result<ReceivedMessage> {
        self.recv_decrypted(|ciphertext| Ok(ciphertext.to_vec()))
    }

    /// Like [`FramedConn::recv_message`], but every frame that carries the
    /// encryption flag has its payload passed through `decrypt` as it arrives,
    /// BEFORE per-channel reassembly, and the returned payload is plaintext.
    ///
    /// The order matters. The phone encrypts per frame, and frames of
    /// different channels interleave (a ping answer between the fragments of a
    /// large video frame). The TLS record sequence follows the wire order of
    /// the frames, so decrypting a reassembled message after a frame that
    /// arrived inside it fails the record authentication.
    ///
    /// # Errors
    ///
    /// As [`FramedConn::recv_message`], plus any error `decrypt` returns.
    pub fn recv_decrypted<F>(&mut self, mut decrypt: F) -> io::Result<ReceivedMessage>
    where
        F: FnMut(&[u8]) -> io::Result<Vec<u8>>,
    {
        loop {
            if let Some((mut frame, consumed)) = parse_frame(&self.read_buf) {
                let raw = self.read_buf[..consumed].to_vec();
                if frame.header.channel == 0 {
                    wire_dump('R', &raw);
                }
                self.read_buf.drain(..consumed);
                if frame.header.encryption == EncryptionType::Encrypted {
                    frame.payload = decrypt(&frame.payload)?;
                }
                let reassembler = self.reassemblers.entry(frame.header.channel).or_default();
                let completed = reassembler
                    .push(&frame)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                if let Some(payload) = completed {
                    return Ok(ReceivedMessage {
                        channel: frame.header.channel,
                        message_type: frame.header.message_type,
                        encrypted: frame.header.encryption == EncryptionType::Encrypted,
                        payload,
                    });
                }
                continue;
            }
            let mut chunk = [0u8; READ_CHUNK];
            let n = self.stream.read(&mut chunk)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "stream closed mid-frame",
                ));
            }
            self.read_buf.extend_from_slice(&chunk[..n]);
        }
    }
}

impl FramedConn<TcpStream> {
    /// Connect to a TCP endpoint (the vusb bridge on the bench) and frame over it.
    ///
    /// # Errors
    ///
    /// Returns any connection error from [`TcpStream::connect`].
    pub fn connect<A: ToSocketAddrs>(addr: A) -> io::Result<Self> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        Ok(Self::new(stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A stream whose reads come from a fixed inbox and whose writes collect in
    /// an outbox: enough to drive encode -> wire -> decode in one process.
    struct MemStream {
        inbox: Cursor<Vec<u8>>,
        outbox: Vec<u8>,
    }

    impl MemStream {
        fn reading(bytes: Vec<u8>) -> Self {
            MemStream {
                inbox: Cursor::new(bytes),
                outbox: Vec::new(),
            }
        }

        fn writing() -> Self {
            MemStream::reading(Vec::new())
        }
    }

    impl Read for MemStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.inbox.read(buf)
        }
    }

    impl Write for MemStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.outbox.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn send_then_receive(payload: &[u8], max_frame: usize) -> ReceivedMessage {
        let mut sender = FramedConn::with_max_frame(MemStream::writing(), max_frame);
        sender
            .send_message(0, MessageType::Control, EncryptionType::Plain, payload)
            .unwrap();
        let wire = sender.into_inner().outbox;

        let mut receiver = FramedConn::with_max_frame(MemStream::reading(wire), max_frame);
        receiver.recv_message().unwrap()
    }

    #[test]
    fn single_frame_message_round_trips() {
        let payload = b"\x00\x01\x00\x01\x00\x07"; // a VERSION_REQUEST payload
        let got = send_then_receive(payload, DEFAULT_MAX_FRAME);
        assert_eq!(got.channel, 0);
        assert_eq!(got.payload, payload);
    }

    #[test]
    fn fragmented_message_reassembles() {
        let payload: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let got = send_then_receive(&payload, 512);
        assert_eq!(got.channel, 0);
        assert_eq!(got.payload, payload);
    }

    #[test]
    fn two_messages_in_one_buffer_are_split() {
        let mut sender = FramedConn::with_max_frame(MemStream::writing(), DEFAULT_MAX_FRAME);
        sender
            .send_message(0, MessageType::Control, EncryptionType::Plain, b"first")
            .unwrap();
        sender
            .send_message(3, MessageType::Specific, EncryptionType::Plain, b"second")
            .unwrap();
        let wire = sender.into_inner().outbox;

        let mut receiver = FramedConn::new(MemStream::reading(wire));
        let a = receiver.recv_message().unwrap();
        let b = receiver.recv_message().unwrap();
        assert_eq!(
            a,
            ReceivedMessage {
                channel: 0,
                message_type: MessageType::Control,
                encrypted: false,
                payload: b"first".to_vec()
            }
        );
        assert_eq!(
            b,
            ReceivedMessage {
                channel: 3,
                message_type: MessageType::Specific,
                encrypted: false,
                payload: b"second".to_vec()
            }
        );
    }

    #[test]
    fn eof_before_a_message_is_unexpected_eof() {
        let mut receiver = FramedConn::new(MemStream::reading(Vec::new()));
        let err = receiver.recv_message().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }
}
