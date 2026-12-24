//! Android Auto wire framing.
//!
//! One bidirectional byte stream (USB bulk or TCP) carries every channel. Each
//! unit on the wire is a frame: a two-byte structural header, then a size
//! field, then the frame payload. Large messages are split across several
//! frames and reassembled per channel.
//!
//! Layout, from open-android-auto `docs/channels/architecture.md` (citing
//! aasdk `FrameHeader.cpp` / `FrameSize.cpp`):
//!
//! ```text
//!   byte 0: channel id
//!   byte 1: flags  bits 0-1 FrameType, bit 2 MessageType, bit 3 EncryptionType
//!   size:   SHORT    = u16 BE frame payload length           (MIDDLE/LAST/BULK)
//!           EXTENDED = u16 BE frame length + u32 BE total     (FIRST only)
//!   then:   frame payload
//! ```
//!
//! The frame payload of a complete message begins with a two-byte, big-endian,
//! channel-scoped message id; that belongs to the channel layer, not here. This
//! crate treats payloads as opaque bytes.

use core::fmt;

/// Fragment role of a frame (`flags` bits 0-1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FrameType {
    /// A continuation fragment between the first and the last.
    Middle,
    /// The first fragment of a split message; its size field is EXTENDED.
    First,
    /// The final fragment; completes reassembly.
    Last,
    /// A complete message in a single frame.
    Bulk,
}

impl FrameType {
    const MASK: u8 = 0b11;

    #[must_use]
    fn bits(self) -> u8 {
        match self {
            FrameType::Middle => 0,
            FrameType::First => 1,
            FrameType::Last => 2,
            FrameType::Bulk => 3,
        }
    }

    #[must_use]
    fn from_flags(flags: u8) -> Self {
        match flags & Self::MASK {
            0 => FrameType::Middle,
            1 => FrameType::First,
            2 => FrameType::Last,
            _ => FrameType::Bulk,
        }
    }
}

/// Which message-id space a frame's payload uses (bit 2).
///
/// The bit does NOT mean "channel 0". On channel 0 every message is sent with
/// the bit clear. On a service channel the bit is set for the messages that
/// use the control id space there (`ChannelOpenRequest` 0x0007 and
/// `ChannelOpenResponse` 0x0008), and clear for the service's own ids
/// (0x8000 and up, and media data). aasdk builds every service channel's
/// `ChannelOpenResponse` with `MessageType::CONTROL`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageType {
    /// The channel's own message ids (and everything on channel 0).
    Specific,
    /// Control ids carried on a service channel (channel open).
    Control,
}

impl MessageType {
    const BIT: u8 = 1 << 2;

    #[must_use]
    fn bits(self) -> u8 {
        match self {
            MessageType::Specific => 0,
            MessageType::Control => Self::BIT,
        }
    }

    #[must_use]
    fn from_flags(flags: u8) -> Self {
        if flags & Self::BIT == 0 {
            MessageType::Specific
        } else {
            MessageType::Control
        }
    }
}

/// Whether the payload is wrapped in the TLS session (bit 3).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EncryptionType {
    /// Plaintext payload.
    Plain,
    /// Payload is a TLS record for the session.
    Encrypted,
}

impl EncryptionType {
    const BIT: u8 = 1 << 3;

    #[must_use]
    fn bits(self) -> u8 {
        match self {
            EncryptionType::Plain => 0,
            EncryptionType::Encrypted => Self::BIT,
        }
    }

    #[must_use]
    fn from_flags(flags: u8) -> Self {
        if flags & Self::BIT == 0 {
            EncryptionType::Plain
        } else {
            EncryptionType::Encrypted
        }
    }
}

/// The two-byte structural frame header.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FrameHeader {
    /// Channel id (byte 0).
    pub channel: u8,
    /// Fragment role.
    pub frame_type: FrameType,
    /// Control vs channel-specific.
    pub message_type: MessageType,
    /// Plain vs encrypted payload.
    pub encryption: EncryptionType,
}

impl FrameHeader {
    /// The encoded flags byte (byte 1).
    #[must_use]
    pub fn flags(self) -> u8 {
        self.frame_type.bits() | self.message_type.bits() | self.encryption.bits()
    }

    /// Decode a header from the two leading bytes of a frame.
    #[must_use]
    pub fn from_bytes(channel: u8, flags: u8) -> Self {
        FrameHeader {
            channel,
            frame_type: FrameType::from_flags(flags),
            message_type: MessageType::from_flags(flags),
            encryption: EncryptionType::from_flags(flags),
        }
    }
}

/// The largest payload one frame can carry (the size field is a `u16`).
pub const MAX_FRAME_PAYLOAD: usize = u16::MAX as usize;

/// A single parsed frame.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Frame {
    /// The structural header.
    pub header: FrameHeader,
    /// Declared total message size, present only on a `First` frame.
    pub total_size: Option<u32>,
    /// This frame's payload bytes.
    pub payload: Vec<u8>,
}

/// A framing error.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FrameError {
    /// A payload exceeds [`MAX_FRAME_PAYLOAD`] and cannot be encoded in one frame.
    PayloadTooLarge(usize),
    /// A `First` frame arrived while a message was already being assembled.
    UnexpectedFirst,
    /// A `Middle`/`Last` frame arrived with no message in progress.
    UnexpectedContinuation,
    /// A completed message length did not match the `First` frame's declared total.
    TotalSizeMismatch {
        /// Bytes actually reassembled.
        got: usize,
        /// Bytes the `First` frame declared.
        declared: usize,
    },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::PayloadTooLarge(n) => {
                write!(f, "frame payload {n} exceeds {MAX_FRAME_PAYLOAD}")
            }
            FrameError::UnexpectedFirst => {
                f.write_str("FIRST frame while a message was still being assembled")
            }
            FrameError::UnexpectedContinuation => {
                f.write_str("continuation frame with no message in progress")
            }
            FrameError::TotalSizeMismatch { got, declared } => {
                write!(f, "reassembled {got} bytes, FIRST declared {declared}")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// Encode one frame to bytes.
///
/// `total_size` is written only for a [`FrameType::First`] frame and ignored
/// otherwise; a `First` frame with `total_size` `None` still encodes, writing a
/// zero total.
///
/// # Errors
///
/// Returns [`FrameError::PayloadTooLarge`] if `payload` is longer than
/// [`MAX_FRAME_PAYLOAD`].
pub fn encode_frame(
    header: FrameHeader,
    total_size: Option<u32>,
    payload: &[u8],
) -> Result<Vec<u8>, FrameError> {
    let len =
        u16::try_from(payload.len()).map_err(|_| FrameError::PayloadTooLarge(payload.len()))?;
    let extended = header.frame_type == FrameType::First;
    let mut out = Vec::with_capacity(payload.len() + if extended { 8 } else { 4 });
    out.push(header.channel);
    out.push(header.flags());
    out.extend_from_slice(&len.to_be_bytes());
    if extended {
        out.extend_from_slice(&total_size.unwrap_or(0).to_be_bytes());
    }
    out.extend_from_slice(payload);
    Ok(out)
}

/// Try to parse one frame from the front of `buf`.
///
/// Returns `Ok(Some((frame, consumed)))` with the number of bytes the frame
/// occupied, or `Ok(None)` when `buf` does not yet hold a complete frame and
/// more bytes are needed. Parsing never fails on well-formed-but-partial input;
/// the caller reads more and retries.
#[must_use]
pub fn parse_frame(buf: &[u8]) -> Option<(Frame, usize)> {
    if buf.len() < 4 {
        return None;
    }
    let header = FrameHeader::from_bytes(buf[0], buf[1]);
    let extended = header.frame_type == FrameType::First;
    let head_len = if extended { 8 } else { 4 };
    if buf.len() < head_len {
        return None;
    }
    let frame_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let total_size = if extended {
        Some(u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]))
    } else {
        None
    };
    let end = head_len + frame_len;
    if buf.len() < end {
        return None;
    }
    let frame = Frame {
        header,
        total_size,
        payload: buf[head_len..end].to_vec(),
    };
    Some((frame, end))
}

/// Reassembles the frames of one channel into whole messages.
#[derive(Default)]
pub struct Reassembler {
    buffer: Vec<u8>,
    declared_total: Option<usize>,
    in_progress: bool,
}

impl Reassembler {
    /// A reassembler with no message in progress.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one frame. Returns the completed message when this frame finishes
    /// one (a `Bulk`, or the `Last` of a sequence), else `None`.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] if the frame sequence is malformed: a `First`
    /// while already assembling, a continuation with nothing in progress, or a
    /// completed length that disagrees with the declared total.
    pub fn push(&mut self, frame: &Frame) -> Result<Option<Vec<u8>>, FrameError> {
        match frame.header.frame_type {
            FrameType::Bulk => {
                if self.in_progress {
                    return Err(FrameError::UnexpectedFirst);
                }
                Ok(Some(frame.payload.clone()))
            }
            FrameType::First => {
                if self.in_progress {
                    return Err(FrameError::UnexpectedFirst);
                }
                self.in_progress = true;
                self.declared_total = frame.total_size.map(|t| t as usize);
                self.buffer.clear();
                self.buffer.extend_from_slice(&frame.payload);
                Ok(None)
            }
            FrameType::Middle => {
                if !self.in_progress {
                    return Err(FrameError::UnexpectedContinuation);
                }
                self.buffer.extend_from_slice(&frame.payload);
                Ok(None)
            }
            FrameType::Last => {
                if !self.in_progress {
                    return Err(FrameError::UnexpectedContinuation);
                }
                self.buffer.extend_from_slice(&frame.payload);
                let message = core::mem::take(&mut self.buffer);
                self.in_progress = false;
                if let Some(declared) = self.declared_total.take() {
                    if declared != message.len() {
                        return Err(FrameError::TotalSizeMismatch {
                            got: message.len(),
                            declared,
                        });
                    }
                }
                Ok(Some(message))
            }
        }
    }
}

/// Split a message payload into frames no larger than `max_frame` bytes each.
///
/// A message that fits in one frame becomes a single `Bulk` frame. A larger one
/// becomes `First` (carrying the total size), zero or more `Middle`, and a
/// `Last`. The returned frames all carry `channel`, `message_type` and
/// `encryption` from `header_template`; its `frame_type` is ignored.
///
/// # Errors
///
/// Returns [`FrameError::PayloadTooLarge`] if the total message length does not
/// fit in the `u32` total-size field, or if `max_frame` is zero.
pub fn fragment(
    header_template: FrameHeader,
    payload: &[u8],
    max_frame: usize,
) -> Result<Vec<Frame>, FrameError> {
    if max_frame == 0 {
        return Err(FrameError::PayloadTooLarge(payload.len()));
    }
    let total =
        u32::try_from(payload.len()).map_err(|_| FrameError::PayloadTooLarge(payload.len()))?;
    let chunk = max_frame.min(MAX_FRAME_PAYLOAD);

    if payload.len() <= chunk {
        return Ok(vec![Frame {
            header: FrameHeader {
                frame_type: FrameType::Bulk,
                ..header_template
            },
            total_size: None,
            payload: payload.to_vec(),
        }]);
    }

    let mut frames = Vec::new();
    let mut offset = 0;
    while offset < payload.len() {
        let end = (offset + chunk).min(payload.len());
        let frame_type = if offset == 0 {
            FrameType::First
        } else if end == payload.len() {
            FrameType::Last
        } else {
            FrameType::Middle
        };
        frames.push(Frame {
            header: FrameHeader {
                frame_type,
                ..header_template
            },
            total_size: if frame_type == FrameType::First {
                Some(total)
            } else {
                None
            },
            payload: payload[offset..end].to_vec(),
        });
        offset = end;
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_match_documented_values() {
        // From architecture.md "Common flag values".
        let control_bulk = FrameHeader {
            channel: 0,
            frame_type: FrameType::Bulk,
            message_type: MessageType::Control,
            encryption: EncryptionType::Plain,
        };
        assert_eq!(control_bulk.flags(), 0x07);

        let specific_bulk_plain = FrameHeader {
            channel: 3,
            frame_type: FrameType::Bulk,
            message_type: MessageType::Specific,
            encryption: EncryptionType::Plain,
        };
        assert_eq!(specific_bulk_plain.flags(), 0x03);

        let enc_specific_first = FrameHeader {
            channel: 3,
            frame_type: FrameType::First,
            message_type: MessageType::Specific,
            encryption: EncryptionType::Encrypted,
        };
        assert_eq!(enc_specific_first.flags(), 0x09);

        let enc_control_bulk = FrameHeader {
            channel: 0,
            frame_type: FrameType::Bulk,
            message_type: MessageType::Control,
            encryption: EncryptionType::Encrypted,
        };
        assert_eq!(enc_control_bulk.flags(), 0x0f);
    }

    #[test]
    fn header_round_trips_through_flags() {
        for flags in 0u8..=0x0f {
            let h = FrameHeader::from_bytes(7, flags);
            assert_eq!(h.channel, 7);
            assert_eq!(h.flags(), flags);
        }
    }

    #[test]
    fn bulk_frame_encodes_to_four_byte_header() {
        let h = FrameHeader {
            channel: 0,
            frame_type: FrameType::Bulk,
            message_type: MessageType::Control,
            encryption: EncryptionType::Plain,
        };
        let bytes = encode_frame(h, None, &[0xaa, 0xbb, 0xcc]).unwrap();
        assert_eq!(bytes, vec![0x00, 0x07, 0x00, 0x03, 0xaa, 0xbb, 0xcc]);
    }

    #[test]
    fn first_frame_encodes_extended_size() {
        let h = FrameHeader {
            channel: 3,
            frame_type: FrameType::First,
            message_type: MessageType::Specific,
            encryption: EncryptionType::Encrypted,
        };
        let bytes = encode_frame(h, Some(0x0001_0002), &[0x11, 0x22]).unwrap();
        assert_eq!(
            bytes,
            vec![0x03, 0x09, 0x00, 0x02, 0x00, 0x01, 0x00, 0x02, 0x11, 0x22]
        );
    }

    #[test]
    fn parse_is_inverse_of_encode() {
        let h = FrameHeader {
            channel: 3,
            frame_type: FrameType::First,
            message_type: MessageType::Specific,
            encryption: EncryptionType::Encrypted,
        };
        let bytes = encode_frame(h, Some(9), &[1, 2, 3]).unwrap();
        let (frame, consumed) = parse_frame(&bytes).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(frame.header, h);
        assert_eq!(frame.total_size, Some(9));
        assert_eq!(frame.payload, vec![1, 2, 3]);
    }

    #[test]
    fn parse_reports_need_more_bytes() {
        assert!(parse_frame(&[0x00, 0x07, 0x00]).is_none());
        // Header says 4 payload bytes but only 2 present.
        assert!(parse_frame(&[0x00, 0x03, 0x00, 0x04, 0xaa, 0xbb]).is_none());
    }

    #[test]
    fn parse_leaves_trailing_bytes() {
        let mut buf = encode_frame(
            FrameHeader {
                channel: 1,
                frame_type: FrameType::Bulk,
                message_type: MessageType::Specific,
                encryption: EncryptionType::Plain,
            },
            None,
            &[9, 9],
        )
        .unwrap();
        buf.extend_from_slice(&[0xde, 0xad]);
        let (_, consumed) = parse_frame(&buf).unwrap();
        assert_eq!(&buf[consumed..], &[0xde, 0xad]);
    }

    #[test]
    fn reassembler_passes_bulk_through() {
        let mut r = Reassembler::new();
        let frame = Frame {
            header: FrameHeader::from_bytes(0, 0x07),
            total_size: None,
            payload: vec![1, 2, 3],
        };
        assert_eq!(r.push(&frame).unwrap(), Some(vec![1, 2, 3]));
    }

    #[test]
    fn reassembler_joins_fragments() {
        let template = FrameHeader {
            channel: 3,
            frame_type: FrameType::Bulk,
            message_type: MessageType::Specific,
            encryption: EncryptionType::Encrypted,
        };
        let message: Vec<u8> = (0u8..=200).collect();
        let frames = fragment(template, &message, 64).unwrap();
        assert!(frames.len() > 1);
        assert_eq!(frames[0].header.frame_type, FrameType::First);
        assert_eq!(
            frames[0].total_size,
            Some(u32::try_from(message.len()).unwrap())
        );
        assert_eq!(frames.last().unwrap().header.frame_type, FrameType::Last);

        let mut r = Reassembler::new();
        let mut done = None;
        for f in &frames {
            if let Some(m) = r.push(f).unwrap() {
                done = Some(m);
            }
        }
        assert_eq!(done, Some(message));
    }

    #[test]
    fn reassembler_rejects_orphan_continuation() {
        let mut r = Reassembler::new();
        let frame = Frame {
            header: FrameHeader::from_bytes(0, 0x02),
            total_size: None,
            payload: vec![1],
        };
        assert_eq!(r.push(&frame), Err(FrameError::UnexpectedContinuation));
    }

    #[test]
    fn fragment_single_frame_is_bulk() {
        let frames = fragment(FrameHeader::from_bytes(0, 0x07), &[1, 2, 3], 64).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].header.frame_type, FrameType::Bulk);
    }
}
