//! Control-channel (channel 0) message ids and the version handshake.
//!
//! Every message payload, on any channel, begins with a two-byte big-endian
//! message id, then the message body. On the control channel the id is one of
//! [`ControlMessageId`] (values from open-android-auto
//! `oaa/control/ControlMessageIdsEnum.proto`).
//!
//! The version exchange is the first thing after the transport comes up and is
//! not protobuf: the request body is two `u16` (major, minor) big-endian, and
//! the response is up to three `u16` (major, minor, status) big-endian (aasdk
//! `ControlServiceChannel.cpp`). Service discovery and later control messages
//! are protobuf and live in a separate crate.

use core::fmt;

/// Control-channel message ids (`oaa/control/ControlMessageIdsEnum.proto`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u16)]
pub enum ControlMessageId {
    /// Head unit -> phone: offered protocol version.
    VersionRequest = 0x0001,
    /// Phone -> head unit: accepted version and status.
    VersionResponse = 0x0002,
    /// Either direction: a TLS handshake record.
    SslHandshake = 0x0003,
    /// Head unit -> phone: TLS handshake finished, payloads now encrypted.
    AuthComplete = 0x0004,
    /// Head unit -> phone: request the phone's service list.
    ServiceDiscoveryRequest = 0x0005,
    /// Phone -> head unit: the channel/service descriptors.
    ServiceDiscoveryResponse = 0x0006,
    /// Open a channel for data exchange.
    ChannelOpenRequest = 0x0007,
    /// Response to a channel open.
    ChannelOpenResponse = 0x0008,
    /// Notification that a channel is closing.
    ChannelCloseNotification = 0x0009,
    /// Keepalive request.
    PingRequest = 0x000b,
    /// Keepalive response.
    PingResponse = 0x000c,
    /// Navigation focus change request.
    NavigationFocusRequest = 0x000d,
    /// Navigation focus change response.
    NavigationFocusResponse = 0x000e,
    /// Session teardown request, with a reason.
    ShutdownRequest = 0x000f,
    /// Session teardown response.
    ShutdownResponse = 0x0010,
    /// Audio focus change request.
    AudioFocusRequest = 0x0012,
    /// Audio focus change response.
    AudioFocusResponse = 0x0013,
}

impl ControlMessageId {
    /// The numeric id as it appears on the wire.
    #[must_use]
    pub fn as_u16(self) -> u16 {
        self as u16
    }

    /// Map a wire id to a known control message, or `None` if unrecognised.
    #[must_use]
    pub fn from_u16(id: u16) -> Option<Self> {
        let known = match id {
            0x0001 => ControlMessageId::VersionRequest,
            0x0002 => ControlMessageId::VersionResponse,
            0x0003 => ControlMessageId::SslHandshake,
            0x0004 => ControlMessageId::AuthComplete,
            0x0005 => ControlMessageId::ServiceDiscoveryRequest,
            0x0006 => ControlMessageId::ServiceDiscoveryResponse,
            0x0007 => ControlMessageId::ChannelOpenRequest,
            0x0008 => ControlMessageId::ChannelOpenResponse,
            0x0009 => ControlMessageId::ChannelCloseNotification,
            0x000b => ControlMessageId::PingRequest,
            0x000c => ControlMessageId::PingResponse,
            0x000d => ControlMessageId::NavigationFocusRequest,
            0x000e => ControlMessageId::NavigationFocusResponse,
            0x000f => ControlMessageId::ShutdownRequest,
            0x0010 => ControlMessageId::ShutdownResponse,
            0x0012 => ControlMessageId::AudioFocusRequest,
            0x0013 => ControlMessageId::AudioFocusResponse,
            _ => return None,
        };
        Some(known)
    }
}

/// Prepend a two-byte big-endian message id to a message body.
#[must_use]
pub fn with_message_id(id: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + body.len());
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(body);
    out
}

/// Split a message payload into its id and body, or `None` if shorter than the
/// two-byte id.
#[must_use]
pub fn split_message_id(payload: &[u8]) -> Option<(u16, &[u8])> {
    if payload.len() < 2 {
        return None;
    }
    let id = u16::from_be_bytes([payload[0], payload[1]]);
    Some((id, &payload[2..]))
}

/// The head unit's offered protocol version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VersionRequest {
    /// Major version.
    pub major: u16,
    /// Minor version.
    pub minor: u16,
}

impl VersionRequest {
    /// Encode a full control-channel payload: message id then major and minor.
    #[must_use]
    pub fn encode(self) -> Vec<u8> {
        let mut body = Vec::with_capacity(4);
        body.extend_from_slice(&self.major.to_be_bytes());
        body.extend_from_slice(&self.minor.to_be_bytes());
        with_message_id(ControlMessageId::VersionRequest.as_u16(), &body)
    }
}

/// The phone's response to a [`VersionRequest`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VersionResponse {
    /// Major version the phone will use.
    pub major: u16,
    /// Minor version the phone will use.
    pub minor: u16,
    /// Negotiation status. `0` means the versions matched; other values signal
    /// a mismatch or protocol error (`oaa` `ProtocolStatus`, where the wire
    /// value is read as a signed code).
    pub status: i16,
}

impl VersionResponse {
    /// Parse a version response body (the bytes after the message id). Absent
    /// trailing fields read as zero, matching aasdk's lenient parse, except the
    /// status, which defaults to mismatch (`1`) when not sent.
    #[must_use]
    pub fn parse(body: &[u8]) -> Self {
        let read = |i: usize| -> Option<u16> {
            let off = i * 2;
            body.get(off..off + 2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
        };
        VersionResponse {
            major: read(0).unwrap_or(0),
            minor: read(1).unwrap_or(0),
            #[allow(clippy::cast_possible_wrap)]
            status: read(2).map_or(1, |s| s as i16),
        }
    }

    /// Whether the phone accepted the offered version.
    #[must_use]
    pub fn matched(self) -> bool {
        self.status == 0
    }
}

/// A parsed, recognised control message: its id and body.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ControlMessage<'a> {
    /// The recognised message id.
    pub id: ControlMessageId,
    /// The body after the two-byte id.
    pub body: &'a [u8],
}

/// Error from reading a control-channel payload.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ControlError {
    /// Payload too short to hold a message id.
    Truncated,
    /// The message id is not a known control message.
    UnknownId(u16),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlError::Truncated => f.write_str("control payload shorter than its message id"),
            ControlError::UnknownId(id) => write!(f, "unknown control message id {id:#06x}"),
        }
    }
}

impl std::error::Error for ControlError {}

/// Read a control-channel payload into a recognised message id and its body.
///
/// # Errors
///
/// Returns [`ControlError::Truncated`] if the payload has no room for an id, or
/// [`ControlError::UnknownId`] if the id is not in [`ControlMessageId`].
pub fn parse_control(payload: &[u8]) -> Result<ControlMessage<'_>, ControlError> {
    let (id, body) = split_message_id(payload).ok_or(ControlError::Truncated)?;
    let id = ControlMessageId::from_u16(id).ok_or(ControlError::UnknownId(id))?;
    Ok(ControlMessage { id, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_ids_round_trip() {
        for id in [
            ControlMessageId::VersionRequest,
            ControlMessageId::VersionResponse,
            ControlMessageId::SslHandshake,
            ControlMessageId::ServiceDiscoveryResponse,
            ControlMessageId::PingRequest,
            ControlMessageId::ShutdownRequest,
        ] {
            assert_eq!(ControlMessageId::from_u16(id.as_u16()), Some(id));
        }
        assert_eq!(ControlMessageId::from_u16(0x7777), None);
    }

    #[test]
    fn version_request_encodes_id_then_fields() {
        let bytes = VersionRequest { major: 1, minor: 7 }.encode();
        // id 0x0001, major 0x0001, minor 0x0007, all big-endian.
        assert_eq!(bytes, vec![0x00, 0x01, 0x00, 0x01, 0x00, 0x07]);
    }

    #[test]
    fn version_response_parses_three_fields() {
        let body = [0x00, 0x01, 0x00, 0x07, 0x00, 0x00];
        let resp = VersionResponse::parse(&body);
        assert_eq!(
            resp,
            VersionResponse {
                major: 1,
                minor: 7,
                status: 0
            }
        );
        assert!(resp.matched());
    }

    #[test]
    fn version_response_without_status_is_mismatch() {
        let resp = VersionResponse::parse(&[0x00, 0x01, 0x00, 0x07]);
        assert_eq!(resp.status, 1);
        assert!(!resp.matched());
    }

    #[test]
    fn parse_control_round_trips_a_request() {
        let bytes = VersionRequest { major: 1, minor: 7 }.encode();
        let msg = parse_control(&bytes).unwrap();
        assert_eq!(msg.id, ControlMessageId::VersionRequest);
        assert_eq!(VersionResponse::parse(msg.body).major, 1);
    }

    #[test]
    fn parse_control_rejects_truncated_and_unknown() {
        assert_eq!(parse_control(&[0x00]), Err(ControlError::Truncated));
        assert_eq!(
            parse_control(&[0x77, 0x77]),
            Err(ControlError::UnknownId(0x7777))
        );
    }
}
