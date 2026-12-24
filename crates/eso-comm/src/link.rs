//! One connection to one peer agent (specification sections 1.4, 2.3, 2.4,
//! 3.3, 3.4 and 3.6).
//!
//! # Shape
//!
//! [`Link::connect`] runs the handshake on the calling thread and returns two
//! things:
//!
//! * a [`LinkReader`], which the caller runs on a thread of its own
//!   ([`LinkReader::run`] blocks in `read()` until the link ends), and
//! * a [`Link`], a cloneable handle through which any thread attaches to
//!   service instances and sends calls.
//!
//! Nothing polls. The reader thread decodes each incoming frame and, for a
//! `CALL_METHOD` to one of this side's stubs, runs the stub's sink right
//! there. The typed clients of this crate install sinks that decode the
//! arguments and push an event into a [`std::sync::mpsc::Sender`] the caller
//! supplied, so the caller's own loop wakes on its channel.
//!
//! # Ordering
//!
//! What the protocol gives, and what this module keeps:
//!
//! * Per connection, frames are handled strictly in arrival order by the one
//!   reader thread. Sinks run on that thread, one after the other, so the
//!   events of one link reach their channels in wire order, across all
//!   attachments of the link. (The vendor agent queues calls per service
//!   instance and only guarantees order within one instance; this is
//!   stronger.)
//! * A sent frame is written whole under one lock, so frames of different
//!   threads never interleave. Calls of one thread leave in call order.
//! * Calls are one-way. A "reply" is a separate call in the other direction
//!   with its own method id; nothing ties it to a request at this layer, and
//!   there is no acknowledgement or error answer to a call.
//! * Between two links (for example the broker's and a service's) there is
//!   no order.
//!
//! No lock is held while the reader blocks in `read()`. A sink may send
//! through the [`Link`] (a call, a detach, a close). It must not block for
//! long, because it holds up every later frame of the link, and it must not
//! attach on its own link or wait for a broker answer on it
//! ([`crate::broker::BrokerClient::locate`]): the answer can only be
//! delivered by the thread the sink is running on, so the wait would run
//! into its timeout.
//!
//! # What this side answers
//!
//! After the handshake the connection is symmetric, so frames arrive that
//! were not asked for. `CREATE_STUB` for an instance registered with
//! [`Link::host_service`] is answered with `STUB_CREATED` (the broker
//! attaches to the agent's `comm.broker.Agent` instance this way). Every
//! other `CREATE_STUB`, and every `CREATE_RRSTUB`, is answered with
//! `STUB_FAILED` code 8, the code the Java agent uses for every failure. A
//! call to an unknown stub is dropped; a call the sink does not accept
//! (unknown method id, malformed arguments) is dropped with a trace line. A
//! message of unknown type, or one that does not decode, is skipped with a
//! trace line: the frame boundary is intact, so the stream stays in step.

use core::fmt;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::agent::{lock, masked_reply_handle, LocalAgent};
use crate::message::{
    hex_prefix, FrameError, FrameReader, InstanceRef, Message, MessageError, ProxyError,
    DEFAULT_MAX_FRAME_LEN, FRAME_HEADER_LEN, PROTOCOL_REVISION, SERIALIZER_BIG_ENDIAN,
};
use crate::transport::Transport;
use crate::wire::{Uuid, WireError};

/// Default bound on the wait for the answer to a stub creation.
///
/// The protocol sets no time limit here; this is this crate's own bound so
/// that an attach to a peer that never answers returns.
pub const DEFAULT_ATTACH_TIMEOUT: Duration = Duration::from_secs(5);

/// Message bytes shown in a trace line.
const TRACE_HEX_BYTES: usize = 16;

/// A caller-supplied receiver of trace lines.
///
/// The library prints nothing. With a hook installed, a link passes one line
/// per frame sent or received (direction, type, sizes, fields, the first
/// message bytes in hex) and one line per thing it ignored. Lines carry no
/// time; the hook adds its own clock.
///
/// The line for a sent frame is passed while the link's write lock is held,
/// just before the bytes go to the transport. So the "tx" lines are in wire
/// order, and a sent frame is always traced before the peer's answer to it
/// (which the reader thread traces as soon as it arrives). A write that then
/// fails adds a "note tx ... failed" line. The hook must not call back into
/// the link.
#[derive(Clone)]
pub struct Trace(Arc<dyn Fn(&str) + Send + Sync>);

impl Trace {
    /// Wrap a function or closure.
    pub fn new(hook: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Trace(Arc::new(hook))
    }

    fn line(&self, text: &str) {
        (self.0)(text);
    }
}

impl fmt::Debug for Trace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Trace(..)")
    }
}

fn trace_frame(trace: Option<&Trace>, direction: &str, body: &[u8], decoded: Option<&Message>) {
    let Some(trace) = trace else {
        return;
    };
    let frame = FRAME_HEADER_LEN + body.len();
    let hex = hex_prefix(body, TRACE_HEX_BYTES);
    let text = match decoded {
        Some(message) => {
            let summary = message.summary();
            let gap = if summary.is_empty() { "" } else { " " };
            format!(
                "{direction} {} frame={frame}{gap}{summary} | {hex}",
                message.name()
            )
        }
        None => format!("{direction} UNDECODED frame={frame} | {hex}"),
    };
    trace.line(&text);
}

fn trace_note(trace: Option<&Trace>, text: &str) {
    if let Some(trace) = trace {
        trace.line(&format!("note {text}"));
    }
}

/// Why a call that arrived for a stub was not delivered. The link drops the
/// call and writes a trace line, as the vendor agent does for a call it
/// cannot dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryError {
    /// The method id is not one this stub's interface receives.
    UnknownMethod(u16),
    /// The arguments do not match the method's layout.
    Malformed(WireError),
    /// The channel the events go to has no receiver any more.
    ReceiverGone,
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeliveryError::UnknownMethod(method_id) => {
                write!(f, "method id {method_id} is not received by this interface")
            }
            DeliveryError::Malformed(error) => write!(f, "malformed arguments: {error}"),
            DeliveryError::ReceiverGone => f.write_str("the event receiver is gone"),
        }
    }
}

impl std::error::Error for DeliveryError {}

/// The receiving end of one of this side's stubs: called on the reader
/// thread with the method id and the argument bytes of each call.
pub type CallSink = Box<dyn FnMut(u16, &[u8]) -> Result<(), DeliveryError> + Send>;

type SharedSink = Arc<Mutex<CallSink>>;

/// Why the handshake did not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandshakeError {
    /// The peer answered `DROP`: it has, or prefers, another connection to
    /// this agent. Not an error of the stream; the connection is abandoned.
    Dropped,
    /// A message other than the expected one arrived.
    Unexpected {
        /// The message the step waits for.
        expected: &'static str,
        /// What arrived, as a trace summary.
        got: String,
    },
    /// The agent that answered is not the one this link was opened for.
    WrongPeer {
        /// The configured peer.
        expected: u16,
        /// The agent id in `ANNOUNCE_FEATURE`.
        announced: u16,
    },
    /// The peer announced a serializer other than big-endian and the link
    /// is configured to refuse that.
    Serializer(u8),
    /// Answering side: the opener's protocol revision is not 5. Nothing is
    /// sent back, as in the vendor agent.
    ProtocolRevision(u8),
    /// Answering side: `SET_FEATURE` did not return this side's serializer.
    FeatureNotEchoed(u8),
    /// The instance in `BROKER_ACK` is not the broker interface.
    NotTheBroker(Uuid),
}

impl fmt::Display for HandshakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HandshakeError::Dropped => f.write_str("the peer answered DROP"),
            HandshakeError::Unexpected { expected, got } => {
                write!(f, "expected {expected}, got {got}")
            }
            HandshakeError::WrongPeer {
                expected,
                announced,
            } => write!(f, "opened for agent {expected}, agent {announced} answered"),
            HandshakeError::Serializer(feature) => write!(
                f,
                "the peer announced serializer {feature}; only big-endian (1) is implemented"
            ),
            HandshakeError::ProtocolRevision(revision) => write!(
                f,
                "the opener speaks protocol revision {revision}, not {PROTOCOL_REVISION}"
            ),
            HandshakeError::FeatureNotEchoed(value) => write!(
                f,
                "SET_FEATURE returned {value}, not {SERIALIZER_BIG_ENDIAN}"
            ),
            HandshakeError::NotTheBroker(uuid) => {
                write!(
                    f,
                    "BROKER_ACK names instance {uuid}, not the broker interface"
                )
            }
        }
    }
}

/// An error of a link operation.
#[derive(Debug)]
pub enum LinkError {
    /// The transport reported an error on a write.
    Io(io::Error),
    /// A frame could not be read (handshake) or built.
    Frame(FrameError),
    /// A handshake message did not decode.
    Message(MessageError),
    /// The handshake did not complete.
    Handshake(HandshakeError),
    /// The arguments of a call could not be serialized.
    Wire(WireError),
    /// The link has ended (peer closed, `EXIT`, error, or a local close).
    Closed,
    /// No answer to a stub creation arrived in time.
    AttachTimeout {
        /// The proxy id of the request.
        proxy_id: u16,
        /// How long the wait was.
        waited: Duration,
    },
    /// The peer answered a stub creation with `STUB_FAILED`.
    StubFailed {
        /// The proxy id of the request.
        proxy_id: u16,
        /// The reason. A Java peer always says [`ProxyError::IdPoolExhausted`].
        error: ProxyError,
    },
    /// All 256 ids of this agent's proxy or stub pool are in use.
    IdPoolExhausted(&'static str),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinkError::Io(error) => write!(f, "transport error: {error}"),
            LinkError::Frame(error) => write!(f, "{error}"),
            LinkError::Message(error) => write!(f, "{error}"),
            LinkError::Handshake(error) => write!(f, "handshake: {error}"),
            LinkError::Wire(error) => write!(f, "arguments: {error}"),
            LinkError::Closed => f.write_str("the link has ended"),
            LinkError::AttachTimeout { proxy_id, waited } => write!(
                f,
                "no answer to the stub creation of proxy {proxy_id} within {} ms",
                waited.as_millis()
            ),
            LinkError::StubFailed { proxy_id, error } => write!(
                f,
                "the peer refused the stub for proxy {proxy_id}: {error:?} (code {})",
                error.code()
            ),
            LinkError::IdPoolExhausted(pool) => write!(f, "the {pool} id pool is used up"),
        }
    }
}

impl std::error::Error for LinkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LinkError::Io(error) => Some(error),
            LinkError::Frame(error) => Some(error),
            LinkError::Message(error) => Some(error),
            LinkError::Wire(error) => Some(error),
            _ => None,
        }
    }
}

impl From<WireError> for LinkError {
    fn from(error: WireError) -> Self {
        LinkError::Wire(error)
    }
}

/// How a link is opened and run. Everything the specification leaves open
/// or marks as inferred is a field here, with the default named.
#[derive(Clone, Debug)]
pub struct LinkOptions {
    /// The agent this link is meant to reach. When set, the connector
    /// checks the id in `ANNOUNCE_FEATURE` against it, as the vendor agent
    /// does; `None` accepts whoever answers.
    pub expected_peer: Option<u16>,
    /// Wait for `BROKER_ACK` after `SET_FEATURE`. The opening side alone
    /// decides this: it waits when it opened the connection as its broker
    /// link.
    pub expect_broker_ack: bool,
    /// Refuse a peer that announces a serializer other than big-endian
    /// (default true). The vendor connector echoes whatever is announced
    /// without comparing; this crate has only the big-endian serializer, so
    /// with false every later argument would be misread.
    pub require_big_endian_peer: bool,
    /// Send `PROXY_ALIVE` after a stub was created (default true). The Java
    /// client always does, and a Java service holds calls back until it
    /// arrives. The native side's setting is "disabled" by default and what
    /// it does with the message is not known from a unit (specification
    /// section 8, item 5).
    pub send_proxy_alive: bool,
    /// Bound on the wait for the answer to a stub creation.
    pub attach_timeout: Duration,
    /// Bound on the length field of a received frame.
    pub max_frame_len: usize,
    /// Receiver of trace lines, if any.
    pub trace: Option<Trace>,
}

impl Default for LinkOptions {
    fn default() -> Self {
        LinkOptions {
            expected_peer: None,
            expect_broker_ack: false,
            require_big_endian_peer: true,
            send_proxy_alive: true,
            attach_timeout: DEFAULT_ATTACH_TIMEOUT,
            max_frame_len: DEFAULT_MAX_FRAME_LEN,
            trace: None,
        }
    }
}

impl LinkOptions {
    /// Options for a link to a service agent with the given id.
    #[must_use]
    pub fn to_peer(agent_id: u16) -> Self {
        LinkOptions {
            expected_peer: Some(agent_id),
            ..Self::default()
        }
    }

    /// Options for the broker link: the peer must be the broker and the
    /// handshake ends with `BROKER_ACK`.
    #[must_use]
    pub fn to_broker(broker_agent_id: u16) -> Self {
        LinkOptions {
            expected_peer: Some(broker_agent_id),
            expect_broker_ack: true,
            ..Self::default()
        }
    }

    /// The same options with a trace hook.
    #[must_use]
    pub fn with_trace(mut self, trace: Trace) -> Self {
        self.trace = Some(trace);
        self
    }
}

/// The content of a `BROKER_ACK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrokerAck {
    /// The broker's agent id.
    pub broker_agent_id: u16,
    /// The broker's service instance.
    pub broker: InstanceRef,
    /// Interface key of the broker interface.
    pub broker_interface_key: Uuid,
    /// The agent id the broker assigned.
    pub assigned_agent_id: u16,
    /// The epoch the broker assigned.
    pub assigned_agent_epoch: u16,
}

/// What the handshake told about the peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerInfo {
    /// The peer's agent id.
    pub agent_id: u16,
    /// The peer's epoch at the handshake.
    pub agent_epoch: u16,
    /// The serializer id that was announced and echoed.
    pub serializer: u8,
    /// The broker's last handshake message, on a broker link.
    pub broker_ack: Option<BrokerAck>,
}

/// What an answering side that acts as broker puts in its `BROKER_ACK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrokerGrant {
    /// The broker's own service instance.
    pub broker: InstanceRef,
    /// Interface key of the broker interface.
    pub broker_interface_key: Uuid,
    /// Id and epoch to assign. `None` returns the opener's own `INIT`
    /// values, as a passive Java side does.
    pub assign: Option<(u16, u16)>,
}

fn write_message(
    writer: &mut dyn Write,
    message: &Message,
    trace: Option<&Trace>,
) -> Result<(), LinkError> {
    let frame = message.encode_frame().map_err(LinkError::Frame)?;
    // Traced before the write: once the bytes are out, the reader thread
    // may trace the answer at any moment, and the trace must keep cause
    // before effect.
    trace_frame(trace, "tx", &frame[FRAME_HEADER_LEN..], Some(message));
    writer
        .write_all(&frame)
        .and_then(|()| writer.flush())
        .map_err(|error| {
            trace_note(trace, &format!("tx {} failed: {error}", message.name()));
            LinkError::Io(error)
        })
}

/// Read the one message a handshake step waits for. Zero-length frames are
/// skipped as everywhere else.
fn read_handshake_message<R: Read>(
    frames: &mut FrameReader<R>,
    trace: Option<&Trace>,
) -> Result<Message, LinkError> {
    loop {
        let body = frames.read_frame().map_err(LinkError::Frame)?;
        if body.is_empty() {
            trace_note(trace, "rx zero-length frame skipped");
            continue;
        }
        match Message::decode(&body) {
            Ok(message) => {
                trace_frame(trace, "rx", &body, Some(&message));
                return Ok(message);
            }
            Err(error) => {
                trace_frame(trace, "rx", &body, None);
                return Err(LinkError::Message(error));
            }
        }
    }
}

fn unexpected(expected: &'static str, got: &Message) -> LinkError {
    if matches!(got, Message::Drop) {
        return LinkError::Handshake(HandshakeError::Dropped);
    }
    let summary = got.summary();
    let gap = if summary.is_empty() { "" } else { " " };
    LinkError::Handshake(HandshakeError::Unexpected {
        expected,
        got: format!("{}{gap}{summary}", got.name()),
    })
}

/// Run the handshake as the side that opened the transport.
///
/// ```text
/// -> INIT              revision 5, own agent id, own epoch
/// <- ANNOUNCE_FEATURE  the peer's id, serializer id and epoch (or DROP)
/// -> SET_FEATURE       the serializer id just received
/// <- BROKER_ACK        only when options.expect_broker_ack (or DROP)
/// ```
///
/// On `BROKER_ACK` the instance must be the broker interface, and `agent`
/// takes over the assigned id and epoch.
///
/// # Errors
///
/// [`LinkError::Handshake`] with the reason, or the transport, frame or
/// decoding error that stopped it.
pub fn handshake_as_connector<R: Read>(
    frames: &mut FrameReader<R>,
    writer: &mut dyn Write,
    agent: &LocalAgent,
    options: &LinkOptions,
) -> Result<PeerInfo, LinkError> {
    let trace = options.trace.as_ref();
    write_message(
        writer,
        &Message::Init {
            protocol_revision: PROTOCOL_REVISION,
            agent_id: agent.id(),
            agent_epoch: agent.epoch(),
        },
        trace,
    )?;
    let (peer_id, feature, peer_epoch) = match read_handshake_message(frames, trace)? {
        Message::AnnounceFeature {
            agent_id,
            feature,
            agent_epoch,
        } => (agent_id, feature, agent_epoch),
        other => return Err(unexpected("ANNOUNCE_FEATURE", &other)),
    };
    if let Some(expected) = options.expected_peer {
        if expected != peer_id {
            return Err(LinkError::Handshake(HandshakeError::WrongPeer {
                expected,
                announced: peer_id,
            }));
        }
    }
    if options.require_big_endian_peer && feature != SERIALIZER_BIG_ENDIAN {
        return Err(LinkError::Handshake(HandshakeError::Serializer(feature)));
    }
    write_message(writer, &Message::SetFeature { value: feature }, trace)?;
    let broker_ack = if options.expect_broker_ack {
        match read_handshake_message(frames, trace)? {
            Message::BrokerAck {
                broker_agent_id,
                broker,
                broker_interface_key,
                assigned_agent_id,
                assigned_agent_epoch,
            } => {
                if broker.uuid != crate::broker::BROKER_UUID {
                    return Err(LinkError::Handshake(HandshakeError::NotTheBroker(
                        broker.uuid,
                    )));
                }
                agent.adopt(assigned_agent_id, assigned_agent_epoch);
                Some(BrokerAck {
                    broker_agent_id,
                    broker,
                    broker_interface_key,
                    assigned_agent_id,
                    assigned_agent_epoch,
                })
            }
            other => return Err(unexpected("BROKER_ACK", &other)),
        }
    } else {
        None
    };
    Ok(PeerInfo {
        agent_id: peer_id,
        agent_epoch: peer_epoch,
        serializer: feature,
        broker_ack,
    })
}

/// Run the handshake as the side that was connected to. A client on the
/// unit never is (no agent opens a connection to it); the tests' stand-in
/// peers are.
///
/// The opener's revision must be 5, else nothing is sent. `SET_FEATURE`
/// must return the big-endian serializer id. With a `grant`, a `BROKER_ACK`
/// closes the handshake.
///
/// # Errors
///
/// [`LinkError::Handshake`] with the reason, or the transport, frame or
/// decoding error that stopped it.
pub fn handshake_as_answerer<R: Read>(
    frames: &mut FrameReader<R>,
    writer: &mut dyn Write,
    agent: &LocalAgent,
    grant: Option<&BrokerGrant>,
    trace: Option<&Trace>,
) -> Result<PeerInfo, LinkError> {
    let (peer_id, peer_epoch) = match read_handshake_message(frames, trace)? {
        Message::Init {
            protocol_revision,
            agent_id,
            agent_epoch,
        } => {
            if protocol_revision != PROTOCOL_REVISION {
                return Err(LinkError::Handshake(HandshakeError::ProtocolRevision(
                    protocol_revision,
                )));
            }
            (agent_id, agent_epoch)
        }
        other => return Err(unexpected("INIT", &other)),
    };
    write_message(
        writer,
        &Message::AnnounceFeature {
            agent_id: agent.id(),
            feature: SERIALIZER_BIG_ENDIAN,
            agent_epoch: agent.epoch(),
        },
        trace,
    )?;
    match read_handshake_message(frames, trace)? {
        Message::SetFeature { value } if value == SERIALIZER_BIG_ENDIAN => {}
        Message::SetFeature { value } => {
            return Err(LinkError::Handshake(HandshakeError::FeatureNotEchoed(
                value,
            )))
        }
        other => return Err(unexpected("SET_FEATURE", &other)),
    }
    let broker_ack = match grant {
        Some(grant) => {
            let (assigned_agent_id, assigned_agent_epoch) =
                grant.assign.unwrap_or((peer_id, peer_epoch));
            let ack = BrokerAck {
                broker_agent_id: agent.id(),
                broker: grant.broker,
                broker_interface_key: grant.broker_interface_key,
                assigned_agent_id,
                assigned_agent_epoch,
            };
            write_message(
                writer,
                &Message::BrokerAck {
                    broker_agent_id: ack.broker_agent_id,
                    broker: ack.broker,
                    broker_interface_key: ack.broker_interface_key,
                    assigned_agent_id,
                    assigned_agent_epoch,
                },
                trace,
            )?;
            Some(ack)
        }
        None => None,
    };
    Ok(PeerInfo {
        agent_id: peer_id,
        agent_epoch: peer_epoch,
        serializer: SERIALIZER_BIG_ENDIAN,
        broker_ack,
    })
}

/// How a link ended, as [`LinkReader::run`] reports it.
#[derive(Debug)]
pub enum LinkEnd {
    /// The peer sent `EXIT`.
    PeerExit,
    /// [`Link::close`] was called on this side.
    LocalClose,
    /// The peer closed the stream between two frames without `EXIT`. A
    /// native peer may or may not send `EXIT` before it closes; a Java peer
    /// that shuts a connection down itself does not.
    EndOfStream,
    /// The stream broke: it ended inside a frame, a length field was
    /// invalid, or the transport reported an error.
    Failed(FrameError),
}

impl LinkEnd {
    /// True for the ends that are part of the protocol (`EXIT` from the
    /// peer, or a close on this side).
    #[must_use]
    pub fn is_orderly(&self) -> bool {
        matches!(self, LinkEnd::PeerExit | LinkEnd::LocalClose)
    }
}

impl fmt::Display for LinkEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinkEnd::PeerExit => f.write_str("the peer sent EXIT"),
            LinkEnd::LocalClose => f.write_str("closed on this side"),
            LinkEnd::EndOfStream => f.write_str("the peer closed the stream without EXIT"),
            LinkEnd::Failed(error) => write!(f, "the stream broke: {error}"),
        }
    }
}

/// Whether [`Link::close`] says goodbye.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Farewell {
    /// Send `EXIT` first (the vendor's `disconnect`).
    Exit,
    /// Close without a message (what the Java agent does when it shuts a
    /// connection down itself).
    Silent,
}

enum AttachAnswer {
    Created {
        stub_id: u16,
        reply_proxy_id: Option<u16>,
    },
    Failed(u8),
}

/// The ids of one stub creation in flight.
#[derive(Clone, Copy)]
struct AttachIds {
    agent_id: u16,
    proxy_id: u16,
    /// For an attach with reply interface: the reply instance and the reply
    /// stub id.
    reply: Option<(InstanceRef, u16)>,
}

struct StubEntry {
    sink: SharedSink,
    /// True for a stub the peer asked for with `CREATE_STUB`; only those
    /// may be released by the peer's `DESTROY_STUB`.
    created_by_peer: bool,
}

#[derive(Default)]
struct Tables {
    ended: bool,
    /// Set by [`Link::close`] as its first step, before `EXIT` goes out: the
    /// peer may close its end as soon as it has the `EXIT`, and the reader
    /// must already know that the end it then sees was asked for here.
    closed_locally: bool,
    /// Stub creations that wait for their answer, by proxy id.
    pending: HashMap<u16, mpsc::Sender<AttachAnswer>>,
    /// Stub creations whose wait timed out, by proxy id, with the reply
    /// stub id that stays reserved. The ids are not reused before the late
    /// answer arrives or the link ends, so that a late answer cannot be
    /// taken for the answer to a newer request.
    abandoned: HashMap<u16, Option<u16>>,
    /// This side's stubs: reply stubs of attachments, and stubs the peer
    /// created for hosted instances.
    stubs: HashMap<u16, StubEntry>,
    /// Instances the peer may attach to with `CREATE_STUB`.
    hosted: HashMap<InstanceRef, SharedSink>,
    /// Ids from the agent's pools that this link holds.
    held_proxies: HashSet<u16>,
    held_stubs: HashSet<u16>,
}

struct Shared {
    agent: LocalAgent,
    writer: Mutex<Box<dyn Write + Send>>,
    wake_reader: Option<Box<dyn Fn() + Send + Sync>>,
    tables: Mutex<Tables>,
    peer: PeerInfo,
    options: LinkOptions,
    description: String,
}

impl Shared {
    fn trace(&self) -> Option<&Trace> {
        self.options.trace.as_ref()
    }

    fn note(&self, text: &str) {
        trace_note(self.trace(), text);
    }

    fn has_ended(&self) -> bool {
        lock(&self.tables).ended
    }

    fn send(&self, message: &Message) -> Result<(), LinkError> {
        if self.has_ended() {
            return Err(LinkError::Closed);
        }
        let mut writer = lock(&self.writer);
        write_message(writer.as_mut(), message, self.trace())
    }

    /// End the link's bookkeeping, once: later calls and attaches fail,
    /// waiting attaches wake, every sink is dropped (which disconnects the
    /// channels behind them), and the ids go back to the agent's pools.
    fn end(&self) {
        let (pending, stubs, hosted) = {
            let mut tables = lock(&self.tables);
            if tables.ended {
                return;
            }
            tables.ended = true;
            tables.abandoned.clear();
            for id in tables.held_proxies.drain() {
                self.agent.release_proxy_id(id);
            }
            for id in tables.held_stubs.drain() {
                self.agent.release_stub_id(id);
            }
            (
                std::mem::take(&mut tables.pending),
                std::mem::take(&mut tables.stubs),
                std::mem::take(&mut tables.hosted),
            )
        };
        // Dropped outside the lock: a sink's drop may run caller code.
        drop(pending);
        drop(stubs);
        drop(hosted);
    }

    fn release_proxy(&self, tables: &mut Tables, id: u16) {
        if tables.held_proxies.remove(&id) {
            self.agent.release_proxy_id(id);
        }
    }

    fn release_stub(&self, tables: &mut Tables, id: u16) {
        if tables.held_stubs.remove(&id) {
            self.agent.release_stub_id(id);
        }
    }

    /// Take the ids for a stub creation and enter it in the tables: the
    /// reply stub with its sink (so that nothing the service sends can
    /// arrive before the sink exists) and the waiter for the answer.
    fn register_attach(
        &self,
        reply: Option<(Uuid, CallSink)>,
    ) -> Result<(AttachIds, mpsc::Receiver<AttachAnswer>), LinkError> {
        let agent = &self.agent;
        let proxy_id = agent
            .allocate_proxy_id()
            .ok_or(LinkError::IdPoolExhausted("proxy"))?;
        let reply_stub_id = if reply.is_some() {
            let Some(stub_id) = agent.allocate_stub_id() else {
                agent.release_proxy_id(proxy_id);
                return Err(LinkError::IdPoolExhausted("stub"));
            };
            Some(stub_id)
        } else {
            None
        };
        let agent_id = agent.id();
        let (answer_tx, answers) = mpsc::channel();
        let mut tables = lock(&self.tables);
        if tables.ended {
            drop(tables);
            agent.release_proxy_id(proxy_id);
            if let Some(stub_id) = reply_stub_id {
                agent.release_stub_id(stub_id);
            }
            return Err(LinkError::Closed);
        }
        tables.held_proxies.insert(proxy_id);
        let mut reply_ids = None;
        if let (Some(stub_id), Some((reply_interface, sink))) = (reply_stub_id, reply) {
            let handle = masked_reply_handle(agent.next_reply_counter(&reply_interface), agent_id);
            reply_ids = Some((InstanceRef::new(reply_interface, handle), stub_id));
            tables.held_stubs.insert(stub_id);
            tables.stubs.insert(
                stub_id,
                StubEntry {
                    sink: Arc::new(Mutex::new(sink)),
                    created_by_peer: false,
                },
            );
        }
        tables.pending.insert(proxy_id, answer_tx);
        Ok((
            AttachIds {
                agent_id,
                proxy_id,
                reply: reply_ids,
            },
            answers,
        ))
    }

    /// Wait for the answer to a stub creation. `Ok(None)` is a timeout; the
    /// request is then marked abandoned, in the same critical section that
    /// stops waiting, so a late answer always finds one of the two states.
    fn await_attach_answer(
        &self,
        proxy_id: u16,
        reply_stub_id: Option<u16>,
        answers: &mpsc::Receiver<AttachAnswer>,
    ) -> Result<Option<AttachAnswer>, LinkError> {
        match answers.recv_timeout(self.options.attach_timeout) {
            Ok(answer) => Ok(Some(answer)),
            Err(RecvTimeoutError::Disconnected) => Err(LinkError::Closed),
            Err(RecvTimeoutError::Timeout) => {
                let removed_sink = {
                    let mut tables = lock(&self.tables);
                    if tables.pending.remove(&proxy_id).is_none() {
                        // The reader took the entry between the timeout and
                        // this lock: the answer is in the channel, or the
                        // link has ended.
                        drop(tables);
                        return answers.try_recv().map(Some).map_err(|_| LinkError::Closed);
                    }
                    tables.abandoned.insert(proxy_id, reply_stub_id);
                    reply_stub_id.and_then(|stub_id| tables.stubs.remove(&stub_id))
                };
                drop(removed_sink);
                Ok(None)
            }
        }
    }

    /// Undo the bookkeeping of a stub creation that got a negative answer
    /// or was never sent.
    fn forget_attach(&self, proxy_id: u16, reply_stub_id: Option<u16>) {
        let removed = {
            let mut tables = lock(&self.tables);
            tables.pending.remove(&proxy_id);
            self.release_proxy(&mut tables, proxy_id);
            reply_stub_id.and_then(|stub_id| {
                self.release_stub(&mut tables, stub_id);
                tables.stubs.remove(&stub_id)
            })
        };
        drop(removed);
    }
}

/// A handle on one link: attach to service instances and send calls from
/// any thread. Clones are the same link.
#[derive(Clone)]
pub struct Link {
    shared: Arc<Shared>,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Link")
            .field("transport", &self.shared.description)
            .field("peer", &self.shared.peer)
            .finish_non_exhaustive()
    }
}

/// The receiving half of a link. Run it on a thread of its own.
pub struct LinkReader {
    frames: FrameReader<Box<dyn Read + Send>>,
    shared: Arc<Shared>,
}

impl fmt::Debug for LinkReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkReader")
            .field("transport", &self.shared.description)
            .finish_non_exhaustive()
    }
}

impl Link {
    /// Open a link as the connecting side: run the handshake of
    /// [`handshake_as_connector`] on `transport`, blocking the calling
    /// thread for its two (or three) steps, and return the handle and the
    /// reader.
    ///
    /// When the peer answers `DROP` the result is
    /// [`HandshakeError::Dropped`]. The master rule behind `DROP` (the agent
    /// with the higher id keeps its own connection when two exist) concerns
    /// agents that also accept connections; this client never does, so it
    /// has no second connection to weigh and simply reports the drop.
    ///
    /// # Errors
    ///
    /// See [`handshake_as_connector`].
    pub fn connect(
        transport: Transport,
        agent: &LocalAgent,
        options: LinkOptions,
    ) -> Result<(Link, LinkReader), LinkError> {
        let Transport {
            reader,
            mut writer,
            wake_reader,
            description,
        } = transport;
        let mut frames = FrameReader::with_max_len(reader, options.max_frame_len);
        let peer = handshake_as_connector(&mut frames, writer.as_mut(), agent, &options)?;
        Ok(Self::assemble(
            frames,
            writer,
            wake_reader,
            description,
            agent,
            peer,
            options,
        ))
    }

    /// Open a link as the answering side (see [`handshake_as_answerer`]).
    /// `options.expected_peer`, `expect_broker_ack` and
    /// `require_big_endian_peer` concern the connector only and are not
    /// read here.
    ///
    /// # Errors
    ///
    /// See [`handshake_as_answerer`].
    pub fn accept(
        transport: Transport,
        agent: &LocalAgent,
        grant: Option<&BrokerGrant>,
        options: LinkOptions,
    ) -> Result<(Link, LinkReader), LinkError> {
        let Transport {
            reader,
            mut writer,
            wake_reader,
            description,
        } = transport;
        let mut frames = FrameReader::with_max_len(reader, options.max_frame_len);
        let peer = handshake_as_answerer(
            &mut frames,
            writer.as_mut(),
            agent,
            grant,
            options.trace.as_ref(),
        )?;
        Ok(Self::assemble(
            frames,
            writer,
            wake_reader,
            description,
            agent,
            peer,
            options,
        ))
    }

    fn assemble(
        frames: FrameReader<Box<dyn Read + Send>>,
        writer: Box<dyn Write + Send>,
        wake_reader: Option<Box<dyn Fn() + Send + Sync>>,
        description: String,
        agent: &LocalAgent,
        peer: PeerInfo,
        options: LinkOptions,
    ) -> (Link, LinkReader) {
        let shared = Arc::new(Shared {
            agent: agent.clone(),
            writer: Mutex::new(writer),
            wake_reader,
            tables: Mutex::new(Tables::default()),
            peer,
            options,
            description,
        });
        (
            Link {
                shared: Arc::clone(&shared),
            },
            LinkReader { frames, shared },
        )
    }

    /// What the handshake told about the peer.
    #[must_use]
    pub fn peer(&self) -> &PeerInfo {
        &self.shared.peer
    }

    /// The agent this link belongs to.
    #[must_use]
    pub fn agent(&self) -> &LocalAgent {
        &self.shared.agent
    }

    /// True once the link has ended, for whatever reason.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.shared.has_ended()
    }

    /// Attach to a service instance that has no reply interface (the two
    /// broker interfaces): `CREATE_STUB`, wait for `STUB_CREATED`, then
    /// `PROXY_ALIVE`.
    ///
    /// The reader must be running: it delivers the answer.
    ///
    /// # Errors
    ///
    /// [`LinkError::StubFailed`], [`LinkError::AttachTimeout`],
    /// [`LinkError::Closed`], [`LinkError::IdPoolExhausted`] or a write
    /// error.
    pub fn attach(&self, instance: InstanceRef) -> Result<Attachment, LinkError> {
        self.attach_inner(instance, None)
    }

    /// Attach to a service instance that has a reply interface (every DSI
    /// interface): create a stub of this side for the reply instance, send
    /// `CREATE_RRSTUB`, wait for `RRSTUB_CREATED`, then `PROXY_ALIVE`.
    ///
    /// `reply_interface` is the UUID of the reply interface. The reply
    /// instance's handle is made by the rule of the vendor client: the
    /// agent's next counter for that interface (first value 1, see
    /// [`LocalAgent::set_next_reply_counter`]) combined with the agent id by
    /// [`masked_reply_handle`].
    ///
    /// `sink` receives every call the service makes to the reply stub, on
    /// the reader thread, in arrival order. The sink is installed before the
    /// request leaves, so nothing the service sends can be missed. (The
    /// vendor client holds such calls back until its proxy is alive and
    /// then delivers them in order; delivering at once keeps the same
    /// order.)
    ///
    /// The reader must be running: it delivers the answer.
    ///
    /// # Errors
    ///
    /// As [`Link::attach`].
    pub fn attach_with_reply(
        &self,
        instance: InstanceRef,
        reply_interface: Uuid,
        sink: CallSink,
    ) -> Result<Attachment, LinkError> {
        self.attach_inner(instance, Some((reply_interface, sink)))
    }

    fn attach_inner(
        &self,
        instance: InstanceRef,
        reply: Option<(Uuid, CallSink)>,
    ) -> Result<Attachment, LinkError> {
        let shared = &self.shared;
        let (ids, answers) = shared.register_attach(reply)?;
        let AttachIds {
            agent_id,
            proxy_id,
            reply,
        } = ids;
        let (reply_instance, reply_stub_id) = match reply {
            Some((reply_instance, reply_stub_id)) => (Some(reply_instance), Some(reply_stub_id)),
            None => (None, None),
        };
        let request = match reply {
            Some((reply_instance, reply_stub_id)) => Message::CreateRrStub {
                agent_id,
                proxy_id,
                instance,
                reply_instance,
                reply_stub_id,
            },
            None => Message::CreateStub {
                agent_id,
                proxy_id,
                instance,
            },
        };
        if let Err(error) = shared.send(&request) {
            shared.forget_attach(proxy_id, reply_stub_id);
            return Err(error);
        }
        match shared.await_attach_answer(proxy_id, reply_stub_id, &answers)? {
            Some(AttachAnswer::Created {
                stub_id,
                reply_proxy_id,
            }) => {
                let attachment = Attachment {
                    link: self.clone(),
                    instance,
                    reply_instance,
                    proxy_id,
                    stub_id,
                    reply_stub_id,
                    reply_proxy_id,
                };
                if shared.options.send_proxy_alive {
                    shared.send(&Message::ProxyAlive { stub_id })?;
                }
                Ok(attachment)
            }
            Some(AttachAnswer::Failed(code)) => {
                shared.forget_attach(proxy_id, reply_stub_id);
                Err(LinkError::StubFailed {
                    proxy_id,
                    error: ProxyError::from_code(i32::from(code)),
                })
            }
            None => Err(LinkError::AttachTimeout {
                proxy_id,
                waited: shared.options.attach_timeout,
            }),
        }
    }

    /// Let the peer attach to an instance of this side with `CREATE_STUB`
    /// (an instance without reply interface). `sink` receives the calls of
    /// every stub the peer creates for it. The broker client registers the
    /// agent's `comm.broker.Agent` instance this way.
    ///
    /// # Errors
    ///
    /// [`LinkError::Closed`] when the link has ended.
    pub fn host_service(&self, instance: InstanceRef, sink: CallSink) -> Result<(), LinkError> {
        let replaced = {
            let mut tables = lock(&self.shared.tables);
            if tables.ended {
                return Err(LinkError::Closed);
            }
            tables.hosted.insert(instance, Arc::new(Mutex::new(sink)))
        };
        drop(replaced);
        Ok(())
    }

    /// End the link from this side. Calls and attaches fail from now on,
    /// waiting attaches return, and every sink is dropped. The transport's
    /// reader wake (a TCP shutdown) then makes the reader thread return
    /// [`LinkEnd::LocalClose`]; on a transport without one (the
    /// resource-manager file) the reader returns at its next frame or when
    /// the peer closes.
    ///
    /// # Errors
    ///
    /// A write error of the `EXIT` message. The link is ended all the same.
    pub fn close(&self, farewell: Farewell) -> Result<(), LinkError> {
        lock(&self.shared.tables).closed_locally = true;
        let sent = match farewell {
            Farewell::Exit => match self.shared.send(&Message::Exit) {
                Err(LinkError::Closed) => Ok(()),
                other => other,
            },
            Farewell::Silent => Ok(()),
        };
        self.shared.end();
        if let Some(wake) = &self.shared.wake_reader {
            wake();
        }
        sent
    }
}

/// One attachment to a service instance: this side's proxy, the service's
/// stub, and (for an interface with replies) this side's reply stub.
///
/// Dropping an attachment sends nothing; the ids stay taken until
/// [`Attachment::detach`] or the end of the link. For the HMI's services
/// dropping the connection is enough (the HMI never detaches either).
#[derive(Debug)]
pub struct Attachment {
    link: Link,
    instance: InstanceRef,
    reply_instance: Option<InstanceRef>,
    proxy_id: u16,
    stub_id: u16,
    reply_stub_id: Option<u16>,
    reply_proxy_id: Option<u16>,
}

impl Attachment {
    /// Send one call to the service: `CALL_METHOD` with the service's stub
    /// id, the method id and the serialized arguments. One-way; a result,
    /// if the method has one, arrives as a call to the reply stub.
    ///
    /// # Errors
    ///
    /// [`LinkError::Closed`] after the link ended, or a write error.
    pub fn call(&self, method_id: u16, args: &[u8]) -> Result<(), LinkError> {
        self.link.shared.send(&Message::CallMethod {
            stub_id: self.stub_id,
            method_id,
            args: args.to_vec(),
        })
    }

    /// Detach, in the vendor client's order: remove the reply stub, give
    /// the ids back, then send `DESTROY_STUB` with the SERVICE's stub id.
    ///
    /// # Errors
    ///
    /// [`LinkError::Closed`] after the link ended (nothing is left to
    /// release then), or a write error.
    pub fn detach(self) -> Result<(), LinkError> {
        let shared = &self.link.shared;
        let removed = {
            let mut tables = lock(&shared.tables);
            if tables.ended {
                return Err(LinkError::Closed);
            }
            shared.release_proxy(&mut tables, self.proxy_id);
            self.reply_stub_id.and_then(|stub_id| {
                shared.release_stub(&mut tables, stub_id);
                tables.stubs.remove(&stub_id)
            })
        };
        drop(removed);
        shared.send(&Message::DestroyStub {
            stub_id: self.stub_id,
        })
    }

    /// The link the attachment lives on.
    #[must_use]
    pub fn link(&self) -> &Link {
        &self.link
    }

    /// The instance attached to.
    #[must_use]
    pub fn instance(&self) -> InstanceRef {
        self.instance
    }

    /// This side's reply instance as named in `CREATE_RRSTUB`, if any.
    #[must_use]
    pub fn reply_instance(&self) -> Option<InstanceRef> {
        self.reply_instance
    }

    /// This side's id for the attachment.
    #[must_use]
    pub fn proxy_id(&self) -> u16 {
        self.proxy_id
    }

    /// The service's stub id, the target of every call.
    #[must_use]
    pub fn service_stub_id(&self) -> u16 {
        self.stub_id
    }

    /// This side's reply stub id, the target of the service's calls.
    #[must_use]
    pub fn reply_stub_id(&self) -> Option<u16> {
        self.reply_stub_id
    }

    /// The `replyProxyID` of `RRSTUB_CREATED`, for diagnosis only: a Java
    /// service repeats the proxy id there, and what a native service sends
    /// is unknown.
    #[must_use]
    pub fn reply_proxy_id(&self) -> Option<u16> {
        self.reply_proxy_id
    }
}

impl LinkReader {
    /// Receive until the link ends. Blocks in `read()` between frames and
    /// holds no lock while it does.
    ///
    /// On return the link is ended for every handle: calls fail with
    /// [`LinkError::Closed`], waiting attaches return, sinks are dropped
    /// (so the channels behind them disconnect) and the ids are back in the
    /// agent's pools.
    #[must_use = "the result says why the link ended"]
    pub fn run(mut self) -> LinkEnd {
        let end = loop {
            let body = match self.frames.read_frame() {
                Ok(body) => body,
                Err(FrameError::EndOfStream) => break LinkEnd::EndOfStream,
                Err(error) => break LinkEnd::Failed(error),
            };
            if self.shared.has_ended() {
                break LinkEnd::LocalClose;
            }
            if body.is_empty() {
                self.shared.note("rx zero-length frame skipped");
                continue;
            }
            match Message::decode(&body) {
                Ok(message) => {
                    trace_frame(self.shared.trace(), "rx", &body, Some(&message));
                    if !self.dispatch(message) {
                        break LinkEnd::PeerExit;
                    }
                }
                Err(error) => {
                    trace_frame(self.shared.trace(), "rx", &body, None);
                    self.shared.note(&format!("rx message skipped: {error}"));
                }
            }
        };
        let closed_locally = lock(&self.shared.tables).closed_locally;
        self.shared.end();
        match end {
            // The peer's EXIT stands, whatever this side did meanwhile.
            LinkEnd::PeerExit => LinkEnd::PeerExit,
            // After a close on this side, the end of the stream or a read
            // error is the consequence of that close, not a finding.
            _ if closed_locally => LinkEnd::LocalClose,
            other => other,
        }
    }

    /// Handle one message; false ends the loop (`EXIT`).
    fn dispatch(&mut self, message: Message) -> bool {
        match message {
            Message::CallMethod {
                stub_id,
                method_id,
                args,
            } => self.deliver_call(stub_id, method_id, &args),
            Message::StubCreated { proxy_id, stub_id } => {
                self.answer_attach(
                    proxy_id,
                    AttachAnswer::Created {
                        stub_id,
                        reply_proxy_id: None,
                    },
                );
            }
            Message::RrStubCreated {
                proxy_id,
                stub_id,
                reply_proxy_id,
            } => {
                self.answer_attach(
                    proxy_id,
                    AttachAnswer::Created {
                        stub_id,
                        reply_proxy_id: Some(reply_proxy_id),
                    },
                );
            }
            Message::StubFailed {
                proxy_id,
                error_code,
            } => self.answer_attach(proxy_id, AttachAnswer::Failed(error_code)),
            Message::CreateStub {
                proxy_id, instance, ..
            } => self.create_stub_for_peer(proxy_id, instance),
            Message::CreateRrStub { proxy_id, .. } => {
                self.shared.note(
                    "CREATE_RRSTUB refused: this side hosts no instance with a reply interface",
                );
                self.reply(&Message::StubFailed {
                    proxy_id,
                    error_code: STUB_FAILURE_CODE,
                });
            }
            Message::DestroyStub { stub_id } => self.destroy_stub_for_peer(stub_id),
            Message::ProxyAlive { stub_id } => {
                if !lock(&self.shared.tables).stubs.contains_key(&stub_id) {
                    self.shared
                        .note(&format!("PROXY_ALIVE for unknown stub {stub_id} ignored"));
                }
            }
            Message::Exit => return false,
            Message::Unknown { type_byte, .. } => {
                self.shared
                    .note(&format!("rx message of unknown type {type_byte} ignored"));
            }
            other @ (Message::Init { .. }
            | Message::AnnounceFeature { .. }
            | Message::SetFeature { .. }
            | Message::BrokerAck { .. }
            | Message::Drop) => {
                self.shared
                    .note(&format!("rx {} after the handshake ignored", other.name()));
            }
        }
        true
    }

    fn deliver_call(&self, stub_id: u16, method_id: u16, args: &[u8]) {
        let sink = lock(&self.shared.tables)
            .stubs
            .get(&stub_id)
            .map(|entry| Arc::clone(&entry.sink));
        let Some(sink) = sink else {
            self.shared
                .note(&format!("CALL_METHOD to unknown stub {stub_id} dropped"));
            return;
        };
        let outcome = {
            let mut sink = lock(&sink);
            (sink.as_mut())(method_id, args)
        };
        if let Err(error) = outcome {
            self.shared.note(&format!(
                "CALL_METHOD stub={stub_id} method={method_id} dropped: {error}"
            ));
        }
    }

    fn answer_attach(&self, proxy_id: u16, answer: AttachAnswer) {
        let waiter = lock(&self.shared.tables).pending.remove(&proxy_id);
        if let Some(waiter) = waiter {
            // A send error means the waiter gave up at this very moment; it
            // then finds the entry gone and reports the link state.
            let _ = waiter.send(answer);
            return;
        }
        let abandoned = {
            let mut tables = lock(&self.shared.tables);
            let abandoned = tables.abandoned.remove(&proxy_id);
            if let Some(reply_stub_id) = abandoned {
                self.shared.release_proxy(&mut tables, proxy_id);
                if let Some(stub_id) = reply_stub_id {
                    self.shared.release_stub(&mut tables, stub_id);
                }
            }
            abandoned
        };
        match (abandoned, answer) {
            (Some(_), AttachAnswer::Created { stub_id, .. }) => {
                self.shared.note(&format!(
                    "late answer for proxy {proxy_id}: stub {stub_id} released again"
                ));
                self.reply(&Message::DestroyStub { stub_id });
            }
            (Some(_), AttachAnswer::Failed(_)) => {}
            (None, _) => self.shared.note(&format!(
                "answer for proxy {proxy_id}, which waits for none, ignored"
            )),
        }
    }

    fn create_stub_for_peer(&self, proxy_id: u16, instance: InstanceRef) {
        let created = {
            let mut tables = lock(&self.shared.tables);
            match tables.hosted.get(&instance).map(Arc::clone) {
                None => Err("no such instance on this side"),
                Some(sink) => match self.shared.agent.allocate_stub_id() {
                    None => Err("the stub id pool is used up"),
                    Some(stub_id) => {
                        tables.held_stubs.insert(stub_id);
                        tables.stubs.insert(
                            stub_id,
                            StubEntry {
                                sink,
                                created_by_peer: true,
                            },
                        );
                        Ok(stub_id)
                    }
                },
            }
        };
        match created {
            Ok(stub_id) => self.reply(&Message::StubCreated { proxy_id, stub_id }),
            Err(reason) => {
                self.shared
                    .note(&format!("CREATE_STUB for {instance} refused: {reason}"));
                self.reply(&Message::StubFailed {
                    proxy_id,
                    error_code: STUB_FAILURE_CODE,
                });
            }
        }
    }

    fn destroy_stub_for_peer(&self, stub_id: u16) {
        let removed = {
            let mut tables = lock(&self.shared.tables);
            let by_peer = tables
                .stubs
                .get(&stub_id)
                .is_some_and(|entry| entry.created_by_peer);
            if by_peer {
                self.shared.release_stub(&mut tables, stub_id);
                tables.stubs.remove(&stub_id)
            } else {
                None
            }
        };
        if removed.is_none() {
            self.shared.note(&format!(
                "DESTROY_STUB for stub {stub_id}, which the peer did not create, ignored"
            ));
        }
    }

    /// Send an answer from the reader thread. A write error is traced and
    /// otherwise left alone: a broken transport shows up at the next read.
    fn reply(&self, message: &Message) {
        if let Err(error) = self.shared.send(message) {
            self.shared
                .note(&format!("{} not sent: {error}", message.name()));
        }
    }
}

impl Drop for LinkReader {
    /// A reader that goes away without having run to the end (never
    /// started, or a sink panicked) still ends the link for its handles.
    fn drop(&mut self) {
        self.shared.end();
    }
}

/// The code this side puts in `STUB_FAILED`: 8, as the Java agent does for
/// every failure to create a stub.
const STUB_FAILURE_CODE: u8 = 8;
