//! Frames and the protocol messages inside them (specification sections 2
//! and 3.3).
//!
//! A frame is a big-endian 32-bit length `N` followed by `N` message bytes;
//! the first message byte is the type. The same framing is used on the
//! resource-manager file and on TCP, in both directions. There is no other
//! wrapper, no aggregation and no keep-alive message.
//!
//! [`Message`] models the fourteen types of protocol revision 5.
//! [`Message::encode_frame`] is exact to the `msg-*` reference vectors, and
//! [`Message::decode`] of a vector re-encodes to the same bytes.
//!
//! Integer fields that the vendor code declares as signed 16-bit (agent ids,
//! proxy ids, stub ids, method ids) are `u16` here: the bytes are the same,
//! and the one special value, "none", reads naturally as `0xFFFF`
//! ([`NO_ID`]).

use core::fmt::{self, Write as _};
use std::io::{self, Read};

use crate::wire::{Reader, Uuid, WireError, Writer};

/// The protocol revision both the Java agent and the native library use.
pub const PROTOCOL_REVISION: u8 = 5;

/// The "feature" byte of the handshake for a big-endian serializer. Every
/// transport of the unit's configuration uses it.
pub const SERIALIZER_BIG_ENDIAN: u8 = 1;

/// The "feature" byte for a little-endian serializer. This crate does not
/// implement that serializer.
pub const SERIALIZER_LITTLE_ENDIAN: u8 = 0;

/// The proxy or stub id that means "none".
pub const NO_ID: u16 = 0xFFFF;

/// Bytes of the frame header (the length field).
pub const FRAME_HEADER_LEN: usize = 4;

/// Default bound on the length field that [`FrameReader`] accepts.
///
/// The vendor receiver rejects only a length with bit 31 set. A bound of our
/// own keeps a corrupted stream from making the reader allocate up to 2 GiB.
/// One mebibyte is far above anything the three interfaces send (the largest
/// request, a `declareContexts` with sixteen contexts, is under 400 bytes;
/// one string is at most 65535 bytes).
pub const DEFAULT_MAX_FRAME_LEN: usize = 1 << 20;

/// The message type bytes.
pub mod message_type {
    /// First message of the side that opened the transport.
    pub const INIT: u8 = 0;
    /// Answer of the other side to `INIT`.
    pub const ANNOUNCE_FEATURE: u8 = 1;
    /// Answer of the opening side to `ANNOUNCE_FEATURE`.
    pub const SET_FEATURE: u8 = 2;
    /// Attach to a service instance that has no reply interface.
    pub const CREATE_STUB: u8 = 3;
    /// Positive answer to `CREATE_STUB`.
    pub const STUB_CREATED: u8 = 4;
    /// Detach: release one stub on the service side.
    pub const DESTROY_STUB: u8 = 5;
    /// A one-way method call to a stub.
    pub const CALL_METHOD: u8 = 6;
    /// The client's proxy went alive.
    pub const PROXY_ALIVE: u8 = 7;
    /// Orderly end of the connection.
    pub const EXIT: u8 = 8;
    /// Last handshake message, sent only by the broker.
    pub const BROKER_ACK: u8 = 9;
    /// Sent in place of a handshake answer: abandon this connection.
    pub const DROP: u8 = 10;
    /// Negative answer to `CREATE_STUB` or `CREATE_RRSTUB`.
    pub const STUB_FAILED: u8 = 11;
    /// Attach to a service instance that has a reply interface.
    pub const CREATE_RRSTUB: u8 = 12;
    /// Positive answer to `CREATE_RRSTUB`.
    pub const RRSTUB_CREATED: u8 = 13;
}

/// A service instance as the stub-creation messages name it: interface UUID
/// and instance number ("handle"), 20 bytes, no interface key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceRef {
    /// The interface.
    pub uuid: Uuid,
    /// The instance number. For a reply instance it is the masked handle of
    /// [`crate::agent::masked_reply_handle`].
    pub handle: u32,
}

impl InstanceRef {
    /// Name an instance.
    #[must_use]
    pub const fn new(uuid: Uuid, handle: u32) -> Self {
        InstanceRef { uuid, handle }
    }

    fn put(&self, writer: &mut Writer) {
        writer.put_uuid(&self.uuid);
        writer.put_u32(self.handle);
    }

    fn get(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(InstanceRef {
            uuid: reader.get_uuid()?,
            handle: reader.get_u32()?,
        })
    }
}

impl fmt::Display for InstanceRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{:#x}", self.uuid, self.handle)
    }
}

/// The error code of `STUB_FAILED` and of the broker's update events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyError {
    /// 0: no error.
    NormalOperation,
    /// 1.
    DuplicateInstanceId,
    /// 2.
    InvalidInstanceId,
    /// 3.
    ConnectionLost,
    /// 4.
    InterfaceKeyMismatch,
    /// 5.
    OutOfMemory,
    /// 6.
    ServiceNotAvailable,
    /// 7.
    FactoryNotFound,
    /// 8, which the Java service side sends for every failure to create a
    /// stub, including "no such service instance".
    IdPoolExhausted,
    /// 9.
    ObjectIsDead,
    /// 10.
    ProxyIsInvalid,
    /// 11.
    InvalidAgentId,
    /// 12.
    AgentInShutdown,
    /// 13.
    InternalError,
    /// A code outside the list of the specification.
    Other(i32),
}

impl ProxyError {
    /// Map a wire code.
    #[must_use]
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => ProxyError::NormalOperation,
            1 => ProxyError::DuplicateInstanceId,
            2 => ProxyError::InvalidInstanceId,
            3 => ProxyError::ConnectionLost,
            4 => ProxyError::InterfaceKeyMismatch,
            5 => ProxyError::OutOfMemory,
            6 => ProxyError::ServiceNotAvailable,
            7 => ProxyError::FactoryNotFound,
            8 => ProxyError::IdPoolExhausted,
            9 => ProxyError::ObjectIsDead,
            10 => ProxyError::ProxyIsInvalid,
            11 => ProxyError::InvalidAgentId,
            12 => ProxyError::AgentInShutdown,
            13 => ProxyError::InternalError,
            other => ProxyError::Other(other),
        }
    }

    /// The wire code.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            ProxyError::NormalOperation => 0,
            ProxyError::DuplicateInstanceId => 1,
            ProxyError::InvalidInstanceId => 2,
            ProxyError::ConnectionLost => 3,
            ProxyError::InterfaceKeyMismatch => 4,
            ProxyError::OutOfMemory => 5,
            ProxyError::ServiceNotAvailable => 6,
            ProxyError::FactoryNotFound => 7,
            ProxyError::IdPoolExhausted => 8,
            ProxyError::ObjectIsDead => 9,
            ProxyError::ProxyIsInvalid => 10,
            ProxyError::InvalidAgentId => 11,
            ProxyError::AgentInShutdown => 12,
            ProxyError::InternalError => 13,
            ProxyError::Other(other) => other,
        }
    }
}

/// One protocol message (the content of one frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Type 0. The side that opened the transport introduces itself.
    Init {
        /// Protocol revision, 5.
        protocol_revision: u8,
        /// The sender's agent id.
        agent_id: u16,
        /// The sender's epoch, 0 until a broker assigned one.
        agent_epoch: u16,
    },
    /// Type 1. The answering side introduces itself and names its
    /// serializer.
    AnnounceFeature {
        /// The sender's agent id.
        agent_id: u16,
        /// Serializer id: 1 big-endian, 0 little-endian.
        feature: u8,
        /// The sender's epoch.
        agent_epoch: u16,
    },
    /// Type 2. The opening side echoes the serializer id.
    SetFeature {
        /// The feature byte just received.
        value: u8,
    },
    /// Type 3. Attach to an instance that has no reply interface.
    CreateStub {
        /// The client's agent id.
        agent_id: u16,
        /// The client's id for this attachment.
        proxy_id: u16,
        /// The instance to attach to.
        instance: InstanceRef,
    },
    /// Type 4. The stub exists.
    StubCreated {
        /// The proxy id of the request.
        proxy_id: u16,
        /// The service's id for this attachment; calls go to it.
        stub_id: u16,
    },
    /// Type 5. Detach.
    DestroyStub {
        /// The service's stub id.
        stub_id: u16,
    },
    /// Type 6. A one-way method call.
    CallMethod {
        /// The RECEIVER's stub id for this attachment.
        stub_id: u16,
        /// Index of the method in the interface.
        method_id: u16,
        /// The serialized arguments, to the end of the frame.
        args: Vec<u8>,
    },
    /// Type 7. The client's proxy is alive; the service may deliver calls.
    ProxyAlive {
        /// The service's stub id.
        stub_id: u16,
    },
    /// Type 8. Orderly end.
    Exit,
    /// Type 9. The broker closes the handshake and assigns id and epoch.
    BrokerAck {
        /// The broker's agent id.
        broker_agent_id: u16,
        /// The broker's own service instance.
        broker: InstanceRef,
        /// Interface key of the broker interface. The only message that
        /// carries a key.
        broker_interface_key: Uuid,
        /// The id the agent is to use.
        assigned_agent_id: u16,
        /// The epoch the agent is to use.
        assigned_agent_epoch: u16,
    },
    /// Type 10. "Abandon this connection", in place of a handshake answer.
    Drop,
    /// Type 11. The stub was not created.
    StubFailed {
        /// The proxy id of the request.
        proxy_id: u16,
        /// One byte on the wire; see [`ProxyError`].
        error_code: u8,
    },
    /// Type 12. Attach to an instance that has a reply interface.
    CreateRrStub {
        /// The client's agent id.
        agent_id: u16,
        /// The client's id for this attachment.
        proxy_id: u16,
        /// The instance to attach to (request interface, instance number).
        instance: InstanceRef,
        /// The client's reply instance (reply interface, masked handle).
        reply_instance: InstanceRef,
        /// The client's stub for replies; the service calls it.
        reply_stub_id: u16,
    },
    /// Type 13. The stub exists and the service has bound its reply proxy.
    RrStubCreated {
        /// The proxy id of the request.
        proxy_id: u16,
        /// The service's id for this attachment; calls go to it.
        stub_id: u16,
        /// The Java service repeats `proxy_id` here; what a native service
        /// puts here is unknown. Nothing may depend on it.
        reply_proxy_id: u16,
    },
    /// A type byte outside 0 to 13. The vendor receiver logs and ignores
    /// such a message, so decoding keeps it instead of failing.
    Unknown {
        /// The type byte.
        type_byte: u8,
        /// Everything after it.
        body: Vec<u8>,
    },
}

/// Why a message body could not be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageError {
    /// The body has no type byte. (A zero-length frame is skipped by the
    /// receiver before decoding.)
    Empty,
    /// The body of a known type is short or has bytes left over.
    Body {
        /// The type byte.
        type_byte: u8,
        /// What the field reader reported. Offsets count from the byte
        /// after the type byte.
        error: WireError,
    },
}

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MessageError::Empty => f.write_str("message without type byte"),
            MessageError::Body { type_byte, error } => {
                write!(f, "message type {type_byte}: {error}")
            }
        }
    }
}

impl std::error::Error for MessageError {}

impl Message {
    /// The type byte.
    #[must_use]
    pub fn type_byte(&self) -> u8 {
        match self {
            Message::Init { .. } => message_type::INIT,
            Message::AnnounceFeature { .. } => message_type::ANNOUNCE_FEATURE,
            Message::SetFeature { .. } => message_type::SET_FEATURE,
            Message::CreateStub { .. } => message_type::CREATE_STUB,
            Message::StubCreated { .. } => message_type::STUB_CREATED,
            Message::DestroyStub { .. } => message_type::DESTROY_STUB,
            Message::CallMethod { .. } => message_type::CALL_METHOD,
            Message::ProxyAlive { .. } => message_type::PROXY_ALIVE,
            Message::Exit => message_type::EXIT,
            Message::BrokerAck { .. } => message_type::BROKER_ACK,
            Message::Drop => message_type::DROP,
            Message::StubFailed { .. } => message_type::STUB_FAILED,
            Message::CreateRrStub { .. } => message_type::CREATE_RRSTUB,
            Message::RrStubCreated { .. } => message_type::RRSTUB_CREATED,
            Message::Unknown { type_byte, .. } => *type_byte,
        }
    }

    /// The name the specification uses for the type.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Message::Init { .. } => "INIT",
            Message::AnnounceFeature { .. } => "ANNOUNCE_FEATURE",
            Message::SetFeature { .. } => "SET_FEATURE",
            Message::CreateStub { .. } => "CREATE_STUB",
            Message::StubCreated { .. } => "STUB_CREATED",
            Message::DestroyStub { .. } => "DESTROY_STUB",
            Message::CallMethod { .. } => "CALL_METHOD",
            Message::ProxyAlive { .. } => "PROXY_ALIVE",
            Message::Exit => "EXIT",
            Message::BrokerAck { .. } => "BROKER_ACK",
            Message::Drop => "DROP",
            Message::StubFailed { .. } => "STUB_FAILED",
            Message::CreateRrStub { .. } => "CREATE_RRSTUB",
            Message::RrStubCreated { .. } => "RRSTUB_CREATED",
            Message::Unknown { .. } => "UNKNOWN",
        }
    }

    /// The message bytes: the type byte, then the fields.
    #[must_use]
    pub fn encode_body(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.put_u8(self.type_byte());
        match self {
            Message::Init {
                protocol_revision,
                agent_id,
                agent_epoch,
            } => {
                writer.put_u8(*protocol_revision);
                writer.put_u16(*agent_id);
                writer.put_u16(*agent_epoch);
            }
            Message::AnnounceFeature {
                agent_id,
                feature,
                agent_epoch,
            } => {
                writer.put_u16(*agent_id);
                writer.put_u8(*feature);
                writer.put_u16(*agent_epoch);
            }
            Message::SetFeature { value } => writer.put_u8(*value),
            Message::CreateStub {
                agent_id,
                proxy_id,
                instance,
            } => {
                writer.put_u16(*agent_id);
                writer.put_u16(*proxy_id);
                instance.put(&mut writer);
            }
            Message::StubCreated { proxy_id, stub_id } => {
                writer.put_u16(*proxy_id);
                writer.put_u16(*stub_id);
            }
            Message::DestroyStub { stub_id } | Message::ProxyAlive { stub_id } => {
                writer.put_u16(*stub_id);
            }
            Message::CallMethod {
                stub_id,
                method_id,
                args,
            } => {
                writer.put_u16(*stub_id);
                writer.put_u16(*method_id);
                writer.put_raw(args);
            }
            Message::Exit | Message::Drop => {}
            Message::BrokerAck {
                broker_agent_id,
                broker,
                broker_interface_key,
                assigned_agent_id,
                assigned_agent_epoch,
            } => {
                writer.put_u16(*broker_agent_id);
                broker.put(&mut writer);
                writer.put_uuid(broker_interface_key);
                writer.put_u16(*assigned_agent_id);
                writer.put_u16(*assigned_agent_epoch);
            }
            Message::StubFailed {
                proxy_id,
                error_code,
            } => {
                writer.put_u16(*proxy_id);
                writer.put_u8(*error_code);
            }
            Message::CreateRrStub {
                agent_id,
                proxy_id,
                instance,
                reply_instance,
                reply_stub_id,
            } => {
                writer.put_u16(*agent_id);
                writer.put_u16(*proxy_id);
                instance.put(&mut writer);
                reply_instance.put(&mut writer);
                writer.put_u16(*reply_stub_id);
            }
            Message::RrStubCreated {
                proxy_id,
                stub_id,
                reply_proxy_id,
            } => {
                writer.put_u16(*proxy_id);
                writer.put_u16(*stub_id);
                writer.put_u16(*reply_proxy_id);
            }
            Message::Unknown { body, .. } => writer.put_raw(body),
        }
        writer.into_bytes()
    }

    /// One whole frame: the 4-byte length, then the message bytes.
    ///
    /// # Errors
    ///
    /// [`FrameError::Oversize`] when the message is longer than a length
    /// field with bit 31 clear can say (only an absurd argument blob can do
    /// that).
    pub fn encode_frame(&self) -> Result<Vec<u8>, FrameError> {
        let body = self.encode_body();
        let length = i32::try_from(body.len())
            .ok()
            .and_then(|length| u32::try_from(length).ok())
            .ok_or(FrameError::Oversize {
                length: body.len(),
                max: i32::MAX as usize,
            })?;
        let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + body.len());
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&body);
        Ok(frame)
    }

    /// Decode the message bytes of one frame (without the length field).
    ///
    /// A type byte outside 0 to 13 gives [`Message::Unknown`], because the
    /// vendor receiver ignores such a message and the frame boundary is
    /// still intact.
    ///
    /// # Errors
    ///
    /// [`MessageError::Empty`] for an empty body. [`MessageError::Body`]
    /// when a known type is short, or has bytes after its last field: the
    /// layouts of revision 5 are fixed, so extra bytes mean the peer speaks
    /// something else, and the link reports that instead of guessing.
    pub fn decode(body: &[u8]) -> Result<Message, MessageError> {
        let Some((&type_byte, fields)) = body.split_first() else {
            return Err(MessageError::Empty);
        };
        let mut reader = Reader::new(fields);
        Self::decode_fields(type_byte, &mut reader)
            .and_then(|message| {
                reader.finish()?;
                Ok(message)
            })
            .map_err(|error| MessageError::Body { type_byte, error })
    }

    fn decode_fields(type_byte: u8, reader: &mut Reader<'_>) -> Result<Message, WireError> {
        Ok(match type_byte {
            message_type::INIT => Message::Init {
                protocol_revision: reader.get_u8()?,
                agent_id: reader.get_u16()?,
                agent_epoch: reader.get_u16()?,
            },
            message_type::ANNOUNCE_FEATURE => Message::AnnounceFeature {
                agent_id: reader.get_u16()?,
                feature: reader.get_u8()?,
                agent_epoch: reader.get_u16()?,
            },
            message_type::SET_FEATURE => Message::SetFeature {
                value: reader.get_u8()?,
            },
            message_type::CREATE_STUB => Message::CreateStub {
                agent_id: reader.get_u16()?,
                proxy_id: reader.get_u16()?,
                instance: InstanceRef::get(reader)?,
            },
            message_type::STUB_CREATED => Message::StubCreated {
                proxy_id: reader.get_u16()?,
                stub_id: reader.get_u16()?,
            },
            message_type::DESTROY_STUB => Message::DestroyStub {
                stub_id: reader.get_u16()?,
            },
            message_type::CALL_METHOD => Message::CallMethod {
                stub_id: reader.get_u16()?,
                method_id: reader.get_u16()?,
                args: reader.take_rest().to_vec(),
            },
            message_type::PROXY_ALIVE => Message::ProxyAlive {
                stub_id: reader.get_u16()?,
            },
            message_type::EXIT => Message::Exit,
            message_type::BROKER_ACK => Message::BrokerAck {
                broker_agent_id: reader.get_u16()?,
                broker: InstanceRef::get(reader)?,
                broker_interface_key: reader.get_uuid()?,
                assigned_agent_id: reader.get_u16()?,
                assigned_agent_epoch: reader.get_u16()?,
            },
            message_type::DROP => Message::Drop,
            message_type::STUB_FAILED => Message::StubFailed {
                proxy_id: reader.get_u16()?,
                error_code: reader.get_u8()?,
            },
            message_type::CREATE_RRSTUB => Message::CreateRrStub {
                agent_id: reader.get_u16()?,
                proxy_id: reader.get_u16()?,
                instance: InstanceRef::get(reader)?,
                reply_instance: InstanceRef::get(reader)?,
                reply_stub_id: reader.get_u16()?,
            },
            message_type::RRSTUB_CREATED => Message::RrStubCreated {
                proxy_id: reader.get_u16()?,
                stub_id: reader.get_u16()?,
                reply_proxy_id: reader.get_u16()?,
            },
            type_byte => Message::Unknown {
                type_byte,
                body: reader.take_rest().to_vec(),
            },
        })
    }

    /// The fields of the message in one line, for a trace.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Message::Init {
                protocol_revision,
                agent_id,
                agent_epoch,
            } => format!("rev={protocol_revision} agent={agent_id} epoch={agent_epoch}"),
            Message::AnnounceFeature {
                agent_id,
                feature,
                agent_epoch,
            } => format!("agent={agent_id} feature={feature} epoch={agent_epoch}"),
            Message::SetFeature { value } => format!("value={value}"),
            Message::CreateStub {
                agent_id,
                proxy_id,
                instance,
            } => format!("agent={agent_id} proxy={proxy_id} instance={instance}"),
            Message::StubCreated { proxy_id, stub_id } => {
                format!("proxy={proxy_id} stub={stub_id}")
            }
            Message::DestroyStub { stub_id } | Message::ProxyAlive { stub_id } => {
                format!("stub={stub_id}")
            }
            Message::CallMethod {
                stub_id,
                method_id,
                args,
            } => format!("stub={stub_id} method={method_id} args={}", args.len()),
            Message::Exit | Message::Drop => String::new(),
            Message::BrokerAck {
                broker_agent_id,
                broker,
                assigned_agent_id,
                assigned_agent_epoch,
                ..
            } => format!(
                "broker={broker_agent_id} instance={broker} assigned_agent={assigned_agent_id} assigned_epoch={assigned_agent_epoch}"
            ),
            Message::StubFailed {
                proxy_id,
                error_code,
            } => format!("proxy={proxy_id} error={error_code}"),
            Message::CreateRrStub {
                agent_id,
                proxy_id,
                instance,
                reply_instance,
                reply_stub_id,
            } => format!(
                "agent={agent_id} proxy={proxy_id} instance={instance} reply_instance={reply_instance} reply_stub={reply_stub_id}"
            ),
            Message::RrStubCreated {
                proxy_id,
                stub_id,
                reply_proxy_id,
            } => format!("proxy={proxy_id} stub={stub_id} reply_proxy={reply_proxy_id}"),
            Message::Unknown { type_byte, body } => {
                format!("type={type_byte} body={}", body.len())
            }
        }
    }
}

/// Why a frame could not be read or built.
#[derive(Debug)]
pub enum FrameError {
    /// The stream ended between two frames. This is how a peer that closes
    /// without `EXIT` looks.
    EndOfStream,
    /// The stream ended inside a frame.
    Truncated {
        /// Bytes the header or the message needed.
        expected: usize,
        /// Bytes that arrived before the end.
        got: usize,
    },
    /// The length field has bit 31 set. The vendor receiver treats that as a
    /// transport error.
    NegativeLength(u32),
    /// The length field is above the configured bound.
    Oversize {
        /// The length in the header (or of the message to send).
        length: usize,
        /// The bound.
        max: usize,
    },
    /// The transport reported an error.
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::EndOfStream => f.write_str("end of stream between frames"),
            FrameError::Truncated { expected, got } => write!(
                f,
                "end of stream inside a frame: {got} of {expected} bytes arrived"
            ),
            FrameError::NegativeLength(raw) => {
                write!(f, "frame length {raw:#010x} has bit 31 set")
            }
            FrameError::Oversize { length, max } => {
                write!(f, "frame length {length} is above the bound {max}")
            }
            FrameError::Io(error) => write!(f, "transport error: {error}"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FrameError::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// Reads whole frames from a byte stream.
///
/// A frame is reassembled from any number of partial reads, and one read of
/// the transport may hold several frames; no byte of a later frame is taken
/// early, so the reader can be handed over between the handshake and the
/// receive loop.
pub struct FrameReader<R> {
    inner: R,
    max_len: usize,
}

impl<R: Read> FrameReader<R> {
    /// Wrap a stream with the default length bound.
    pub fn new(inner: R) -> Self {
        Self::with_max_len(inner, DEFAULT_MAX_FRAME_LEN)
    }

    /// Wrap a stream with an explicit bound on the length field.
    pub fn with_max_len(inner: R, max_len: usize) -> Self {
        FrameReader { inner, max_len }
    }

    /// The stream.
    pub fn into_inner(self) -> R {
        self.inner
    }

    /// Block until one frame is complete and return its message bytes
    /// (without the length field). The result is empty for a zero-length
    /// frame, which the caller skips as the vendor receiver does.
    ///
    /// # Errors
    ///
    /// See [`FrameError`]. After any error but [`FrameError::EndOfStream`]
    /// the stream is out of step and must not be read again.
    pub fn read_frame(&mut self) -> Result<Vec<u8>, FrameError> {
        let mut header = [0u8; FRAME_HEADER_LEN];
        let got = self.fill(&mut header)?;
        if got == 0 {
            return Err(FrameError::EndOfStream);
        }
        if got < FRAME_HEADER_LEN {
            return Err(FrameError::Truncated {
                expected: FRAME_HEADER_LEN,
                got,
            });
        }
        let raw = u32::from_be_bytes(header);
        if raw & 0x8000_0000 != 0 {
            return Err(FrameError::NegativeLength(raw));
        }
        let length = raw as usize;
        if length > self.max_len {
            return Err(FrameError::Oversize {
                length,
                max: self.max_len,
            });
        }
        let mut body = vec![0u8; length];
        let got = self.fill(&mut body)?;
        if got < length {
            return Err(FrameError::Truncated {
                expected: length,
                got,
            });
        }
        Ok(body)
    }

    /// Read until `buf` is full or the stream ends; returns the bytes read.
    fn fill(&mut self, buf: &mut [u8]) -> Result<usize, FrameError> {
        let mut got = 0;
        while got < buf.len() {
            match self.inner.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(count) => got += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(FrameError::Io(error)),
            }
        }
        Ok(got)
    }
}

/// The first bytes of a message as spaced hex, for a trace line.
#[must_use]
pub fn hex_prefix(bytes: &[u8], limit: usize) -> String {
    let mut text = String::with_capacity(limit * 3 + 3);
    for (index, byte) in bytes.iter().take(limit).enumerate() {
        if index > 0 {
            text.push(' ');
        }
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    if bytes.len() > limit {
        text.push_str(" ..");
    }
    text
}
