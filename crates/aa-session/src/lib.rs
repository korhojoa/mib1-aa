//! The Android Auto head-unit session handshake.
//!
//! Once the transport is up, the head unit drives a fixed opening sequence on
//! the control channel (channel 0):
//!
//! 1. version: send `VersionRequest`, receive `VersionResponse`, check it matched;
//! 2. SSL: ferry TLS handshake records in `SSL_HANDSHAKE` messages until the
//!    [`TlsSession`] reports complete;
//! 3. auth: send `AUTH_COMPLETE`;
//! 4. service discovery: send an encrypted `ServiceDiscoveryRequest`, receive and
//!    decrypt the `ServiceDiscoveryResponse`.
//!
//! After step 2, control payloads are TLS-wrapped (the `Encrypted` frame flag).
//! The two-byte message id is inside the encrypted payload. This module owns the
//! sequencing; the framing, control codec, TLS and protobuf live in their crates.
//!
//! Message type (frame flag bit 2). Everything on channel 0 is sent with
//! `SPECIFIC` (verified on a real phone: with `CONTROL` it ignored the version
//! request). On a service channel the bit selects the id space: the phone's
//! `ChannelOpenRequest` (0x0007) arrives with `CONTROL`, and the head unit's
//! `ChannelOpenResponse` (0x0008) MUST be sent with `CONTROL` too, as aasdk
//! does on every service channel. Sent with `SPECIFIC`, the phone reads 0x0008
//! as an unknown service message, never sees its channel open answered, and
//! never sends `AVChannelSetupRequest` (0x8000). The service's own ids
//! (0x8000 and up, media data) use `SPECIFIC`.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

use aa_control::{
    parse_control, with_message_id, ControlMessageId, VersionRequest, VersionResponse,
};
use aa_frame::{EncryptionType, MessageType};
// Share only the hosted-focus policy; keep the existing EV wire dependency.
#[path = "../../../deps/gal-extender/public/crates/aa-wire-patch/src/video_focus.rs"]
mod hosted_video_focus;

use aa_proto::data::{
    AbsoluteInputEvent, AbsoluteInputEvents, ButtonEvent, ButtonEvents, DrivingStatus, NightMode,
    RelativeInputEvent, RelativeInputEvents, TouchEvent, TouchLocation,
};
use aa_proto::messages::{
    AudioFocusRequest, AudioFocusResponse, AuthCompleteIndication, AvChannelSetupRequest,
    AvChannelSetupResponse, AvChannelStartIndication, AvInputOpenRequest, AvInputOpenResponse,
    AvMediaAckIndication, ChannelOpenResponse, InputBindingResponse, InputEventIndication,
    NavigationFocusRequest, NavigationFocusResponse, PingRequest, PingResponse,
    SensorEventIndication, SensorRequest, SensorStartResponseMessage, ServiceDiscoveryRequest,
    ServiceDiscoveryResponse, ShutdownRequest, VideoFocusIndication, VideoFocusRequest,
    VoiceSessionRequest,
};
use aa_tls::TlsSession;
use aa_transport::FramedConn;
use prost::Message;

pub mod ev;
pub mod input;
pub mod microphone;
pub use microphone::{MicrophonePacket, MicrophoneSource};
pub mod navigation;
pub use input::{
    input_queue, Gesture, InputEvent, InputQueue, InputSender, Pointer, ScriptedInput, TouchAction,
    TouchTracker,
};

/// The AA protocol version this head unit speaks. The head unit chooses the
/// version and must then conform to that version's protocol; the phone adapts.
/// 1.7 completed projection with the real bench phone (`AA_PROTOCOL_NOTES.md`).
pub const HU_VERSION: (u16, u16) = (1, 7);

const CONTROL_CHANNEL: u8 = 0;

/// An error during the session handshake.
#[derive(Debug)]
pub enum SessionError {
    /// Transport I/O failed.
    Io(io::Error),
    /// A TLS operation failed.
    Tls(aa_tls::TlsError),
    /// A control payload could not be read.
    Control(aa_control::ControlError),
    /// A protobuf body could not be decoded.
    Decode(prost::DecodeError),
    /// A message arrived that the current step did not expect.
    Unexpected(&'static str),
    /// The phone rejected the offered protocol version.
    VersionRejected(i16),
    /// The phone stopped answering entirely (no message, no ping response)
    /// for the quiet timeout: it has abandoned the session (a rejected
    /// advertisement ends this way). Distinct from a transport error so the
    /// cause of an end is legible in the log.
    PhoneQuiet(u64),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Io(e) => write!(f, "session io: {e}"),
            SessionError::Tls(e) => write!(f, "session tls: {e}"),
            SessionError::Control(e) => write!(f, "session control: {e}"),
            SessionError::Decode(e) => write!(f, "session decode: {e}"),
            SessionError::Unexpected(what) => write!(f, "unexpected message: {what}"),
            SessionError::PhoneQuiet(secs) => {
                write!(f, "phone quiet for {secs} s, session abandoned")
            }
            SessionError::VersionRejected(status) => {
                write!(f, "phone rejected version, status {status}")
            }
        }
    }
}

impl std::error::Error for SessionError {}

impl From<io::Error> for SessionError {
    fn from(e: io::Error) -> Self {
        SessionError::Io(e)
    }
}
impl From<aa_tls::TlsError> for SessionError {
    fn from(e: aa_tls::TlsError) -> Self {
        SessionError::Tls(e)
    }
}
impl From<aa_control::ControlError> for SessionError {
    fn from(e: aa_control::ControlError) -> Self {
        SessionError::Control(e)
    }
}
impl From<prost::DecodeError> for SessionError {
    fn from(e: prost::DecodeError) -> Self {
        SessionError::Decode(e)
    }
}

fn trace(args: fmt::Arguments) {
    diagnostic("session", args);
}

/// Write diagnostic lines with the session/USB clock, to stderr and QNX slog.
///
/// Each embedded newline starts another stamped record. A closed stderr is
/// harmless; native launchers redirect it to /dev/null and use shared slog.
pub fn diagnostic(tag: &str, args: fmt::Arguments<'_>) {
    use std::io::Write as _;
    let text = args.to_string();
    let mut stderr = std::io::stderr().lock();
    for record in diagnostic_lines(&stamp(), tag, &text) {
        let _ = writeln!(stderr, "{record}");
        native_log_line(&record);
    }
}

/// Mirror an already stamped transport diagnostic to the native system log.
pub fn native_log_line(record: &str) {
    #[cfg(target_os = "nto")]
    let _ = qnx_slog::log::text(qnx_slog::sys::SLOG_INFO, record);
    #[cfg(not(target_os = "nto"))]
    let _ = record;
}

fn diagnostic_lines<'a>(
    stamp: &'a str,
    tag: &'a str,
    text: &'a str,
) -> impl Iterator<Item = String> + 'a {
    text.split('\n')
        .map(move |line| format!("{stamp} [{tag}] {line}"))
}

#[cfg(test)]
mod diagnostic_tests {
    #[test]
    fn every_multiline_record_uses_the_same_session_clock() {
        let actual: Vec<_> = super::diagnostic_lines("[0012.345]", "usb", "one\ntwo\n").collect();
        assert_eq!(
            actual,
            [
                "[0012.345] [usb] one",
                "[0012.345] [usb] two",
                "[0012.345] [usb] "
            ]
        );
    }
}

/// The clock the binary installed with [`set_clock`], if any.
static CLOCK: OnceLock<fn() -> u64> = OnceLock::new();
/// The fallback origin when no clock was installed.
static T0: OnceLock<Instant> = OnceLock::new();

/// Install the millisecond clock every session log line is stamped with. The
/// binary passes the USB transport's clock, so session lines and the
/// transport's own lines (URB completions, timeouts) share one origin and can
/// be lined up. Without it the origin is the first stamped line. A second call
/// is ignored.
pub fn set_clock(now_ms: fn() -> u64) {
    let _ = CLOCK.set(now_ms);
}

/// Milliseconds on the installed clock, or since the first stamped line.
fn now_ms() -> u64 {
    match CLOCK.get() {
        Some(clock) => clock(),
        None => {
            u64::try_from(T0.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
        }
    }
}

/// The `[ssss.mmm]` prefix for the current instant (the transport's format),
/// on the clock the session's own log lines use. Sinks stamp their log lines
/// with it so everything in one run lines up.
#[must_use]
pub fn stamp() -> String {
    let ms = now_ms();
    format!("[{:04}.{:03}]", ms / 1000, ms % 1000)
}

/// Append one decrypted message to the wire dump at `AA_DUMP` (a file path), if
/// that variable is set. `dir` is "TX" or "RX". Best-effort: any error is
/// ignored, since dumping must never disturb the session. The payload is the
/// message id (two bytes, big-endian) followed by the body.
fn dump(dir: &str, channel: u8, payload: &[u8]) {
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
    let id = if payload.len() >= 2 {
        u16::from_be_bytes([payload[0], payload[1]])
    } else {
        0
    };
    let mut hex = String::new();
    for b in payload.iter().take(2048) {
        let _ = write!(hex, "{b:02x}");
    }
    let _ = writeln!(
        file,
        "{} {dir} ch={channel} id={id:#06x} len={} {hex}",
        stamp(),
        payload.len()
    );
}

/// Send one control-channel message. Control-channel messages carry the
/// channel-specific (`SPECIFIC`) message-type bit, matching what a real phone
/// answers; the two-byte message id is the first bytes of `payload`.
///
/// # Errors
///
/// Returns any transport write error.
pub fn send_control<S: Read + Write>(
    conn: &mut FramedConn<S>,
    encryption: EncryptionType,
    payload: &[u8],
) -> io::Result<()> {
    // Dump at the wire, not at the caller's summary: the version request
    // and auth-complete used to leave with no record of their bytes at all
    // (a version 6 test silently sent 1.7, with no wire record to show it).
    dump("TX", CONTROL_CHANNEL, payload);
    conn.send_message(CONTROL_CHANNEL, MessageType::Specific, encryption, payload)
}

/// Receive one whole control-channel message payload.
///
/// # Errors
///
/// Returns any transport read or reassembly error.
pub fn recv_control<S: Read + Write>(conn: &mut FramedConn<S>) -> io::Result<Vec<u8>> {
    Ok(conn.recv_message()?.payload)
}

fn tls_io(e: aa_tls::TlsError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// Receive one whole message, decrypting each encrypted frame in wire order
/// before reassembly. The returned payload is plaintext.
fn recv_plain<S: Read + Write>(
    conn: &mut FramedConn<S>,
    tls: &mut TlsSession,
) -> io::Result<aa_transport::ReceivedMessage> {
    conn.recv_decrypted(|ciphertext| tls.decrypt(ciphertext).map_err(tls_io))
}

/// Send one plaintext message encrypted, one TLS record set per frame.
fn send_cipher<S: Read + Write>(
    conn: &mut FramedConn<S>,
    tls: &mut TlsSession,
    channel: u8,
    message_type: MessageType,
    payload: &[u8],
) -> io::Result<()> {
    conn.send_encrypted(channel, message_type, payload, |plain| {
        tls.encrypt(plain).map_err(tls_io)
    })
}

/// A head-unit session over a framed transport.
pub struct HeadUnitSession<S: Read + Write> {
    conn: FramedConn<S>,
    tls: TlsSession,
    // Answers to the keepalive ping so far (for the thinned log line).
    ping_responses: u64,
    microphone: microphone::Microphone,
    ev: Option<ev::EvConfig>,
    // Audio config counts we advertised per AV channel (service discovery).
    // The setup response must accept EVERY index the phone may pick; claiming
    // only index 0 when a multi-config menu was advertised tells the phone
    // its stereo fallback is not decodable (in the bench test, the session wedges
    // exactly like a phone-side rejection).
    advertised_configs: Vec<(u8, u32)>,
    // Every AV (audio/video sink) channel id we advertised, including extra
    // media sinks beyond the fixed DHU layout.
    av_channels: Vec<u8>,
    // Every advertised video endpoint has its own focus exchange.
    video_channels: Vec<u8>,
    input_channels: Vec<u8>,
    touchpad_channels: Vec<u8>,
    display_inputs: Vec<(u32, u8)>,
    display_videos: Vec<(u32, u8)>,
    display_visibility: Vec<(u32, bool)>,
    bound_inputs: Vec<u8>,
    // See `set_quiet_timeout`.
    quiet_timeout: Option<Duration>,
}

impl<S: Read + Write> HeadUnitSession<S> {
    /// Set the visibility policy of an independent hosted display. This does
    /// not affect MAIN or displays without an explicit policy.
    pub fn configure_display_visibility(&mut self, display_id: u32, projected: bool) {
        self.display_visibility.retain(|(id, _)| *id != display_id);
        self.display_visibility.push((display_id, projected));
    }
    fn initial_display_focus(&self, channel: u8) -> i32 {
        if channel != VIDEO_CHANNEL {
            return hosted_video_focus::grant(1, self.display_visible(channel) != Some(false))
                .and_then(|mode| i32::try_from(mode).ok())
                .unwrap_or(FOCUS_NATIVE);
        }
        if self.display_visible(channel) == Some(false) {
            FOCUS_NATIVE
        } else {
            FOCUS_PROJECTED
        }
    }
    fn display_visible(&self, channel: u8) -> Option<bool> {
        let display = self.display_videos.iter().find(|(_, ch)| *ch == channel)?.0;
        self.display_visibility
            .iter()
            .find(|(id, _)| *id == display)
            .map(|(_, visible)| *visible)
    }
    /// Wrap a framed transport with a fresh head-unit TLS session.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::Tls`] if the TLS client cannot be built.
    pub fn new(conn: FramedConn<S>) -> Result<Self, SessionError> {
        Ok(HeadUnitSession {
            conn,
            tls: TlsSession::new_client()?,
            ping_responses: 0,
            microphone: microphone::Microphone::default(),
            ev: None,
            advertised_configs: Vec::new(),
            av_channels: Vec::new(),
            video_channels: Vec::new(),
            input_channels: Vec::new(),
            touchpad_channels: Vec::new(),
            display_inputs: Vec::new(),
            display_videos: Vec::new(),
            display_visibility: Vec::new(),
            bound_inputs: Vec::new(),
            quiet_timeout: Some(PHONE_QUIET_TIMEOUT),
        })
    }


    /// Enable unsolicited EV batches from fresh queued vehicle measurements.
    pub fn configure_ev(&mut self, config: ev::EvConfig) {
        self.ev = Some(config);
    }

    /// Set how long the phone may stay silent (no message at all, including
    /// no answer to our 1 Hz ping) during projection before the loop ends the
    /// session with [`SessionError::PhoneQuiet`]. `None` disables the check.
    /// Default [`PHONE_QUIET_TIMEOUT`]. The fake phones in tests hold the
    /// link quiet on purpose, so they opt out or pick a longer bound.
    pub fn set_quiet_timeout(&mut self, timeout: Option<Duration>) {
        self.quiet_timeout = timeout;
    }

    /// Map a send error raised while the phone has been quiet beyond the
    /// timeout onto [`SessionError::PhoneQuiet`]: a bulk OUT that cannot
    /// complete against a silent phone is abandonment seen from the write
    /// side (a dead phone stops draining endpoints), and the expired write
    /// deadline is an artefact, not the cause. Any other error passes through.
    fn attributed(&self, last_rx: Instant, error: SessionError) -> SessionError {
        match &error {
            SessionError::Io(_)
                if self
                    .quiet_timeout
                    .is_some_and(|limit| last_rx.elapsed() > limit) =>
            {
                SessionError::PhoneQuiet(last_rx.elapsed().as_secs())
            }
            _ => error,
        }
    }

    /// Bind an owned microphone source before starting projection.
    pub fn configure_microphone(&mut self, source: Box<dyn MicrophoneSource>) {
        self.microphone.configure(source);
    }

    fn send_ssl_handshake(&mut self, records: &[u8]) -> Result<(), SessionError> {
        let payload = with_message_id(ControlMessageId::SslHandshake.as_u16(), records);
        send_control(&mut self.conn, EncryptionType::Plain, &payload)?;
        Ok(())
    }

    fn recv_expect(&mut self, want: ControlMessageId) -> Result<Vec<u8>, SessionError> {
        loop {
            let payload = recv_control(&mut self.conn)?;
            dump("RX", CONTROL_CHANNEL, &payload);
            let message = parse_control(&payload)?;
            if message.id == want {
                return Ok(message.body.to_vec());
            }
            // The phone can re-send its VersionResponse while its Android Auto
            // app is still starting (seen right after a USB re-enumeration).
            // A duplicate is harmless: skip it and keep waiting for `want`.
            if message.id == ControlMessageId::VersionResponse
                && want != ControlMessageId::VersionResponse
            {
                trace(format_args!("skipping duplicate VersionResponse"));
                continue;
            }
            return Err(SessionError::Unexpected(name_of(message.id)));
        }
    }

    fn version_exchange(&mut self) -> Result<(), SessionError> {
        // `AA_PROTO_VERSION=major.minor` overrides HU_VERSION (bench probe:
        // does the phone behave differently at a newer protocol generation?).
        // Accepts "6" as 6.0: a bare major is a complete version request.
        let version = std::env::var("AA_PROTO_VERSION").ok().and_then(|value| {
            let (major, minor) = match value.split_once('.') {
                Some((major, minor)) => (major, minor),
                None => (value.as_str(), "0"),
            };
            Some((major.parse().ok()?, minor.parse().ok()?))
        });
        let version = if let Some(version) = version {
            version
        } else {
            if std::env::var_os("AA_PROTO_VERSION").is_some() {
                eprintln!(
                    "AA_PROTO_VERSION is not a version; offering {}.{}",
                    HU_VERSION.0, HU_VERSION.1
                );
            }
            HU_VERSION
        };
        let request = VersionRequest {
            major: version.0,
            minor: version.1,
        };
        let wire = request.encode();
        send_control(&mut self.conn, EncryptionType::Plain, &wire)?;
        let body = self.recv_expect(ControlMessageId::VersionResponse)?;
        let response = VersionResponse::parse(&body);
        // Quote the wire bytes themselves: the request that left and the
        // response body that arrived. A summary of parsed fields can only
        // repeat what we believe we sent ("offered 6" while the
        // bytes said 1.7); the hex cannot.
        let hex_of = |bytes: &[u8]| -> String {
            let mut s = String::new();
            for b in bytes {
                let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{b:02x}"));
            }
            s
        };
        trace(format_args!(
            "version TX {} RX {} -> phone {}.{} status {}",
            hex_of(&wire),
            hex_of(&body),
            response.major,
            response.minor,
            response.status
        ));
        if response.matched() {
            Ok(())
        } else {
            Err(SessionError::VersionRejected(response.status))
        }
    }

    fn ssl_handshake(&mut self) -> Result<(), SessionError> {
        let mut outgoing = self.tls.pump_handshake(&[])?;
        let mut round = 0u32;
        loop {
            if !outgoing.is_empty() {
                trace(format_args!(
                    "ssl round {round}: send {} record byte(s)",
                    outgoing.len()
                ));
                self.send_ssl_handshake(&outgoing)?;
            }
            if self.tls.is_handshake_complete() {
                trace(format_args!(
                    "ssl complete after {round} round(s); {}",
                    self.tls.negotiated()
                ));
                return Ok(());
            }
            let records = self.recv_expect(ControlMessageId::SslHandshake)?;
            trace(format_args!(
                "ssl round {round}: recv {} record byte(s)",
                records.len()
            ));
            outgoing = self.tls.pump_handshake(&records)?;
            round += 1;
        }
    }

    fn send_auth_complete(&mut self) -> Result<(), SessionError> {
        // AuthCompleteIndication carries a required status; an empty body fails
        // the phone's parser and it never advances to service discovery. 0 is
        // the OK status.
        let indication = AuthCompleteIndication { status: 0 };
        let payload = with_message_id(
            ControlMessageId::AuthComplete.as_u16(),
            &indication.encode_to_vec(),
        );
        send_control(&mut self.conn, EncryptionType::Plain, &payload)?;
        Ok(())
    }

    fn service_discovery(
        &mut self,
        descriptor: &ServiceDiscoveryResponse,
    ) -> Result<ServiceDiscoveryRequest, SessionError> {
        // The phone sends the request (it carries the phone's icons and app
        // properties); the head unit answers with its own descriptor.
        let plaintext = recv_plain(&mut self.conn, &mut self.tls)?.payload;
        dump("RX", CONTROL_CHANNEL, &plaintext);
        let message = parse_control(&plaintext)?;
        if message.id != ControlMessageId::ServiceDiscoveryRequest {
            return Err(SessionError::Unexpected(name_of(message.id)));
        }
        let request = ServiceDiscoveryRequest::decode(message.body)?;
        trace(format_args!(
            "service discovery request received from phone"
        ));
        self.advertised_configs = descriptor
            .channels
            .iter()
            .filter_map(|cd| {
                // A channel id outside 0..=255 is malformed; drop the sink
                // rather than alias it onto a valid channel (the tested sinks
                // live on otherwise-unused ids 5/9/10).
                let id = u8::try_from(cd.channel_id?).ok()?;
                let n = u32::try_from(cd.av_channel.as_ref()?.audio_configs.len()).ok()?;
                Some((id, n))
            })
            .collect();
        self.av_channels = descriptor
            .channels
            .iter()
            .filter(|cd| cd.av_channel.is_some())
            .filter_map(|cd| cd.channel_id.and_then(|id| u8::try_from(id).ok()))
            .collect();

        self.remember_displays(descriptor);

        let payload = with_message_id(
            ControlMessageId::ServiceDiscoveryResponse.as_u16(),
            &descriptor.encode_to_vec(),
        );
        dump("TX", CONTROL_CHANNEL, &payload);
        send_cipher(
            &mut self.conn,
            &mut self.tls,
            CONTROL_CHANNEL,
            MessageType::Specific,
            &payload,
        )?;
        Ok(request)
    }

    /// Run the full opening handshake, answering the phone's service-discovery
    /// request with `descriptor` (this head unit's name, car model and
    /// channels), and return the phone's request (its name, brand and icons).
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] if any step fails or a message is unexpected.
    pub fn run_handshake(
        &mut self,
        descriptor: &ServiceDiscoveryResponse,
    ) -> Result<ServiceDiscoveryRequest, SessionError> {
        self.version_exchange()?;
        trace(format_args!("version exchange ok"));
        self.ssl_handshake()?;
        self.send_auth_complete()?;
        trace(format_args!(
            "auth complete sent; awaiting service discovery request"
        ));
        self.service_discovery(descriptor)
    }

    /// Send one message in a channel's own id space (`SPECIFIC`): prepend the
    /// two-byte message id, encrypt it in the TLS session, and frame it.
    fn send_channel(&mut self, channel: u8, msg_id: u16, body: &[u8]) -> Result<(), SessionError> {
        self.send_typed(channel, MessageType::Specific, msg_id, body)
    }

    /// Send one encrypted message with an explicit message-type bit.
    fn send_typed(
        &mut self,
        channel: u8,
        message_type: MessageType,
        msg_id: u16,
        body: &[u8],
    ) -> Result<(), SessionError> {
        let payload = with_message_id(msg_id, body);
        dump(tx_label(message_type), channel, &payload);
        send_cipher(
            &mut self.conn,
            &mut self.tls,
            channel,
            message_type,
            &payload,
        )?;
        Ok(())
    }

    /// Run the projection loop after the opening handshake: accept the phone's
    /// channel-open and AV-setup requests for the advertised video channel,
    /// grant video focus, and receive and acknowledge the H.264 media stream.
    /// Every message is traced so the exact phone-driven sequence is visible.
    ///
    /// This does not return in normal operation; it loops until the transport
    /// closes or errors.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] on a transport, TLS, or decode error.
    ///
    /// The loop blocks in the transport read. Three things end that wait: data
    /// from the phone, an event pushed into `input` (its sender calls the
    /// queue's wake function), and the ping timer this function runs (once a
    /// second, through the same wake function). A read that ends without data
    /// is how a wake shows up; the loop then sends what is due and reads
    /// again. Nothing is polled on a transport whose wake function works
    /// (see [`input_queue`]).
    pub fn project(
        &mut self,
        max_run: Option<Duration>,
        sink: &mut dyn MediaSink,
        input: &InputQueue,
    ) -> Result<(), SessionError> {
        trace(format_args!(
            "projection: video ch {VIDEO_CHANNEL}, input ch {INPUT_CHANNEL}, sensor ch {SENSOR_CHANNEL}"
        ));
        let _active = input.activate();
        let shared = input.shared();
        // The ping timer: every interval it marks a ping as due and ends the
        // read wait. It stops when `stop` is dropped at the end of the loop.
        let (stop, stopped) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                while stopped.recv_timeout(PING_INTERVAL) == Err(mpsc::RecvTimeoutError::Timeout) {
                    shared.request_ping();
                }
            });
            let result = self.project_loop(max_run, sink, input);
            self.microphone.close();
            sink.audio_focus(4);
            sink.stop(MEDIA_AUDIO_CHANNEL);
            sink.stop(SPEECH_AUDIO_CHANNEL);
            sink.navigation(&navigation::Guidance::default());
            drop(stop);
            result
        })
    }

    /// The body of [`HeadUnitSession::project`], run beside its ping timer.
    // One receive/dispatch loop on purpose: splitting it to satisfy the
    // 100-line cap would scatter the last_rx / deadline state it threads.
    #[allow(clippy::too_many_lines)]
    fn project_loop(
        &mut self,
        max_run: Option<Duration>,
        sink: &mut dyn MediaSink,
        input: &InputQueue,
    ) -> Result<(), SessionError> {
        let deadline = max_run.map(|d| Instant::now() + d);
        let shared = input.shared();
        // Last time ANYTHING arrived from the phone. The 1 Hz ping (and the
        // wake it triggers) means a live phone answers at least once a
        // second; if this goes stale beyond `quiet_timeout` the phone has
        // abandoned the session, and waiting longer only delays the end.
        let mut last_rx = Instant::now();
        let mut state = ProjectionState {
            streams: BTreeMap::new(),
            sink,
            projected: false,
            restart_pending: false,
            sensor_open: false,
            ev_revision: 0,
            ev_sent: None,
            ev_batches: 0,
            guidance: navigation::Guidance::default(),
            guidance_sent: None,
        };
        loop {
            if let Some(deadline) = deadline {
                if Instant::now() >= deadline {
                    for (channel, stream) in &state.streams {
                        trace(format_args!(
                            "projection run bound reached: ch {channel}: {} unit(s), {} bytes",
                            stream.units, stream.bytes
                        ));
                    }
                    return Ok(());
                }
            }
            // Checked BEFORE sending: a phone that has abandoned the session
            // also stops draining bulk OUT, so a ping sent first would park
            // the loop in a blocking write and its write deadline, not this
            // check, would end the run.
            if let Some(limit) = self.quiet_timeout {
                let quiet = last_rx.elapsed();
                if quiet > limit {
                    return Err(SessionError::PhoneQuiet(quiet.as_secs()));
                }
            }
            // Every OUT below goes through `attributed`: against a phone
            // that has gone quiet, a blocked bulk write IS the abandonment
            // (it stopped draining its endpoints), and whichever deadline
            // expired first is an artefact. The bench measurement that
            // proved this: pings kept leaving for 2 s after the
            // phone's last byte, then a 6.4 s input-key write blocked 2 s
            // and every later site failed the same way.
            if shared.take_ping_due() {
                self.send_ping().map_err(|e| self.attributed(last_rx, e))?;
            }
            self.publish_vehicle_and_guidance(&mut state, input)
                .map_err(|e| self.attributed(last_rx, e))?;
            // Bound each batch so capture cannot starve phone messages.
            for _ in 0..8 {
                let Some(body) = self.microphone.next_body() else {
                    break;
                };
                self.send_channel(MIC_CHANNEL, av_id::MEDIA_WITH_TIMESTAMP, &body)
                    .map_err(|e| self.attributed(last_rx, e))?;
            }
            while let Some((queued, event)) = input.next() {
                match event {
                    InputEvent::DisplayFocus {
                        display_id,
                        projected,
                    } => {
                        let channels: Vec<_> = self
                            .display_videos
                            .iter()
                            .filter(|(id, _)| *id == display_id)
                            .map(|(_, ch)| *ch)
                            .collect();
                        if channels.len() == 1 && channels[0] != VIDEO_CHANNEL {
                            self.configure_display_visibility(display_id, projected);
                            self.grant_video_focus(
                                channels[0],
                                if projected {
                                    FOCUS_PROJECTED
                                } else {
                                    FOCUS_NATIVE
                                },
                                true,
                            )
                            .map_err(|e| self.attributed(last_rx, e))?;
                        }
                    }
                    InputEvent::ForDisplay { display_id, event } => {
                        let channel = self
                            .display_inputs
                            .iter()
                            .filter(|(id, _)| *id == display_id)
                            .map(|(_, channel)| *channel)
                            .collect::<Vec<_>>();
                        let visible = self
                            .display_visibility
                            .iter()
                            .find(|(id, _)| *id == display_id)
                            .is_none_or(|(_, visible)| *visible);
                        if visible && channel.len() == 1 && self.bound_inputs.contains(&channel[0])
                        {
                            self.send_input_on(channel[0], &event, queued)
                                .map_err(|e| self.attributed(last_rx, e))?;
                        }
                    }
                    // The head unit shows the projection again, or takes its
                    // screen back. Only a change is sent: a second press of
                    // the same key must not make the phone restart its video.
                    InputEvent::ShowProjection if !state.projected => {
                        trace(format_args!(
                            "ch {VIDEO_CHANNEL}: head unit shows the projection again -> PROJECTED (unasked)"
                        ));
                        self.grant_video_focus(VIDEO_CHANNEL, FOCUS_PROJECTED, true)
                            .map_err(|e| self.attributed(last_rx, e))?;
                        state.set_projected(true);
                    }
                    InputEvent::HideProjection if state.projected => {
                        trace(format_args!(
                            "ch {VIDEO_CHANNEL}: head unit takes its screen back -> NATIVE (unasked)"
                        ));
                        self.grant_video_focus(VIDEO_CHANNEL, FOCUS_NATIVE, true)
                            .map_err(|e| self.attributed(last_rx, e))?;
                        state.set_projected(false);
                    }
                    InputEvent::ShowProjection | InputEvent::HideProjection => {}
                    // Input is for the phone's screen: while the head unit's
                    // own screen is shown the phone gets none of it.
                    _ if state.projected => self
                        .send_input(&event, queued)
                        .map_err(|e| self.attributed(last_rx, e))?,
                    _ => {}
                }
            }
            let msg = match recv_plain(&mut self.conn, &mut self.tls) {
                Ok(msg) => msg,
                // The read ended without data: a wake (input or the ping
                // timer) or the transport's own read timeout. Not an error;
                // go round and send what is due.
                Err(e) if is_timeout(&e) => continue,
                Err(e) => return Err(e.into()),
            };
            let plain = msg.payload;
            last_rx = Instant::now();
            let control = msg.message_type == MessageType::Control;
            dump(if control { "RXc" } else { "RX" }, msg.channel, &plain);
            if plain.len() < 2 {
                continue;
            }
            let id = u16::from_be_bytes([plain[0], plain[1]]);
            if msg.channel == NAVIGATION_CHANNEL && !control && !self.av_channel(msg.channel) {
                if state.guidance.update(id, &plain[2..])? {
                    state.sink.navigation(&state.guidance);
                    state.guidance_sent = Some(Instant::now());
                }
                continue;
            }
            if control && msg.channel != CONTROL_CHANNEL {
                self.dispatch_service_control(msg.channel, id, plain.len() - 2)?;
                if msg.channel == SENSOR_CHANNEL
                    && id == ControlMessageId::ChannelOpenRequest.as_u16()
                {
                    state.sensor_open = true;
                }
            } else {
                self.dispatch_channel(msg.channel, id, &plain[2..], &mut state)?;
            }
        }
    }

    /// Send a `PingRequest` (control channel, encrypted) carrying a monotonic
    /// timestamp. A real head unit pings the phone at ~1 Hz; without it the
    /// phone may treat the session as not fully established.
    fn send_ping(&mut self) -> Result<(), SessionError> {
        let ts = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        )
        .unwrap_or(0);
        let req = PingRequest {
            timestamp: ts,
            bugreport_request: None,
            payload: None,
        };
        self.send_channel(
            CONTROL_CHANNEL,
            ControlMessageId::PingRequest.as_u16(),
            &req.encode_to_vec(),
        )
    }

    fn publish_vehicle_and_guidance(
        &mut self,
        state: &mut ProjectionState<'_>,
        input: &InputQueue,
    ) -> Result<(), SessionError> {
        let now = Instant::now();
        if state.guidance.active
            && state
                .guidance_sent
                .is_none_or(|at| now.duration_since(at) >= ev::SEND_EVERY)
        {
            state.sink.navigation(&state.guidance);
            state.guidance_sent = Some(now);
        }
        let (revision, vehicle) = input.vehicle();
        if state.sensor_open
            && (revision != state.ev_revision
                || state
                    .ev_sent
                    .is_none_or(|at| now.duration_since(at) >= ev::SEND_EVERY))
        {
            state.ev_revision = revision;
            state.ev_sent = Some(now);
            if let Some(body) = self
                .ev
                .as_ref()
                .filter(|config| config.allows_send(state.ev_batches))
                .and_then(|config| config.batch(&vehicle, now))
            {
                self.send_channel(SENSOR_CHANNEL, sensor_id::EVENT_INDICATION, &body)?;
                state.ev_batches = state.ev_batches.saturating_add(1);
                trace(format_args!(
                    "ch {SENSOR_CHANNEL}: EV batch {} bytes",
                    body.len()
                ));
            }
        }
        Ok(())
    }

    /// Handle a control-id message that arrived on a service channel (frame
    /// message-type bit set). The only one a phone sends is
    /// `ChannelOpenRequest`; the answer goes back on the same channel with the
    /// same `CONTROL` bit. Video focus is NOT granted here: the phone drives
    /// `AVChannelSetupRequest` next, and focus follows the setup response.
    fn dispatch_service_control(
        &mut self,
        channel: u8,
        id: u16,
        body_len: usize,
    ) -> Result<(), SessionError> {
        if id == ControlMessageId::ChannelOpenRequest.as_u16() {
            trace(format_args!("ch {channel}: ChannelOpenRequest -> OK"));
            let resp = ChannelOpenResponse { status: 0 };
            self.send_typed(
                channel,
                MessageType::Control,
                ControlMessageId::ChannelOpenResponse.as_u16(),
                &resp.encode_to_vec(),
            )
        } else {
            trace(format_args!(
                "ch {channel}: unhandled control id {id:#06x} ({body_len} b)"
            ));
            Ok(())
        }
    }

    /// Handle one decrypted control-channel (channel 0) message during
    /// projection.
    fn dispatch_control(
        &mut self,
        id: u16,
        body: &[u8],
        sink: &mut dyn MediaSink,
    ) -> Result<(), SessionError> {
        match id {
            // PingResponse from the phone (the answer to our keepalive, once
            // a second). The first is logged, then one line a minute: a
            // receiver that stays up must not write a line a second for ever.
            0x000c => {
                self.ping_responses += 1;
                if self.ping_responses == 1 || self.ping_responses.is_multiple_of(60) {
                    trace(format_args!(
                        "ch 0: PingResponse ({} so far)",
                        self.ping_responses
                    ));
                }
            }
            // NavigationFocusRequest: a navigation app on the phone starts
            // (2, projected) or ends (1, native) guidance and asks who
            // guides. This head unit has no way to stop the unit's own
            // navigation, so the phone gets what it asks for and the request
            // is logged.
            0x000d => {
                let asked = NavigationFocusRequest::decode(body)
                    .ok()
                    .and_then(|r| r.r#type)
                    .unwrap_or(2);
                trace(format_args!(
                    "ch 0: NavigationFocusRequest type={asked} -> granted as asked"
                ));
                let resp = NavigationFocusResponse {
                    r#type: Some(asked),
                };
                self.send_channel(
                    CONTROL_CHANNEL,
                    ControlMessageId::NavigationFocusResponse.as_u16(),
                    &resp.encode_to_vec(),
                )?;
            }
            // PingRequest from the phone: echo its timestamp back.
            0x000b => {
                let ts = PingRequest::decode(body).map_or(0, |r| r.timestamp);
                trace(format_args!("ch 0: PingRequest -> PingResponse"));
                let resp = PingResponse {
                    timestamp: ts,
                    payload: None,
                };
                self.send_channel(
                    CONTROL_CHANNEL,
                    ControlMessageId::PingResponse.as_u16(),
                    &resp.encode_to_vec(),
                )?;
            }
            0x0012 => {
                let ftype = AudioFocusRequest::decode(body)
                    .ok()
                    .and_then(|r| r.audio_focus_type)
                    .unwrap_or(1);
                // Request types: 1 GAIN, 2 GAIN_TRANSIENT (assistant, speech),
                // 3 GAIN_TRANSIENT_MAY_DUCK (navigation prompt), 4 RELEASE.
                // Answer states: 1 GAIN, 2 GAIN_TRANSIENT, 3 LOSS. Both
                // transient requests get GAIN_TRANSIENT, as open-android-auto
                // documents (docs/channels/audio.md); a release gets LOSS.
                let accepted = sink.audio_focus(ftype);
                let state = match (ftype, accepted) {
                    (1, true) => 1,
                    (2 | 3, true) => 2,
                    _ => 3,
                };
                trace(format_args!(
                    "ch 0: AudioFocusRequest type={ftype} -> state={state}"
                ));
                // 0x0013 is AudioFocusNotification{focus_state, unsolicited};
                // our codec names field 2 `granted`, but on the wire it is
                // `unsolicited`. This is the answer to a request, so it is
                // left unset (false).
                let resp = AudioFocusResponse {
                    audio_focus_state: state,
                    granted: None,
                };
                self.send_channel(CONTROL_CHANNEL, 0x0013, &resp.encode_to_vec())?;
            }
            // VoiceSessionRequest: the phone's assistant starts (1) or stops
            // (2) listening. Information only; the microphone is opened by a
            // request of its own on the microphone channel.
            0x0011 => {
                let kind = VoiceSessionRequest::decode(body)
                    .ok()
                    .and_then(|r| r.session_type)
                    .unwrap_or(0);
                trace(format_args!("ch 0: VoiceSessionRequest type={kind}"));
            }
            other => {
                trace(format_args!(
                    "ch 0: unhandled id {other:#06x} ({} b)",
                    body.len()
                ));
            }
        }
        Ok(())
    }

    /// Track independently advertised video endpoints for setup and focus.
    fn remember_displays(&mut self, descriptor: &ServiceDiscoveryResponse) {
        self.display_videos = descriptor
            .channels
            .iter()
            .filter_map(|cd| {
                let av = cd.av_channel.as_ref()?;
                if av.video_configs.is_empty() {
                    return None;
                }
                Some((av.channel_id?, u8::try_from(cd.channel_id?).ok()?))
            })
            .collect();
        self.bound_inputs.clear();
        self.display_inputs = descriptor
            .channels
            .iter()
            .filter_map(|cd| {
                let config = cd.input_channel.as_ref()?;
                Some((config.display_id?, u8::try_from(cd.channel_id?).ok()?))
            })
            .collect();
        self.input_channels = descriptor
            .channels
            .iter()
            .filter(|cd| cd.input_channel.is_some())
            .filter_map(|cd| cd.channel_id.and_then(|id| u8::try_from(id).ok()))
            .collect();
        // A pad-only endpoint uses InputEventIndication field7. A touchscreen
        // keeps field3, including when it also advertises a separate touchpad.
        self.touchpad_channels = descriptor
            .channels
            .iter()
            .filter(|cd| {
                cd.input_channel.as_ref().is_some_and(|config| {
                    config.touch_screen_configs.is_empty() && !config.touchpad_configs.is_empty()
                })
            })
            .filter_map(|cd| cd.channel_id.and_then(|id| u8::try_from(id).ok()))
            .collect();
        self.video_channels = descriptor
            .channels
            .iter()
            .filter(|cd| {
                cd.av_channel
                    .as_ref()
                    .is_some_and(|av| !av.video_configs.is_empty())
            })
            .filter_map(|cd| cd.channel_id.and_then(|id| u8::try_from(id).ok()))
            .collect();
    }

    /// Dispatch message IDs within their service channel.
    fn dispatch_channel(
        &mut self,
        channel: u8,
        id: u16,
        body: &[u8],
        state: &mut ProjectionState<'_>,
    ) -> Result<(), SessionError> {
        if channel == CONTROL_CHANNEL {
            return self.dispatch_control(id, body, state.sink);
        }
        match (channel, id) {
            // A missing or failed source must not be acknowledged as open.
            (MIC_CHANNEL, av_id::INPUT_OPEN_REQUEST) => {
                let open = AvInputOpenRequest::decode(body)?.open.unwrap_or(false);
                let accepted = self.microphone.request(open);
                trace(format_args!(
                    "ch {channel}: AVInputOpenRequest open={open} accepted={accepted}"
                ));
                let resp = AvInputOpenResponse {
                    // APK ial.mo20071h(vyj): field1 is status, field2 is
                    // session config (audio.md in the protocol reference).
                    session: Some(i32::from(!accepted)),
                    value: Some(0),
                };
                self.send_channel(channel, av_id::INPUT_OPEN_RESPONSE, &resp.encode_to_vec())?;
            }
            (ch, av_id::SETUP_REQUEST) if self.av_channel(ch) => {
                // The phone's chosen codec is on the wire (field 1, required);
                // log it so a compressed-sink bench run can show what the
                // phone picked (1 PCM, 2 AAC-LC, 4 AAC-ADTS; AA MediaCodecType).
                let codec = AvChannelSetupRequest::decode(body)
                    .ok()
                    .map(|r| r.media_codec_type);
                trace(format_args!(
                    "ch {channel}: AVChannelSetupRequest codec={codec:?} -> setup OK"
                ));
                state.sink.setup(channel, codec.unwrap_or(0));
                // Accept every config index we advertised for this channel:
                // with a multi-entry AudioConfig menu, answering configs=[0]
                // tells the phone its fallback pick is not decodable and the
                // session wedges. Single-config channels still
                // answer [0], byte-identical to the gold SDR.
                let count = self
                    .advertised_configs
                    .iter()
                    .find(|(id, _)| *id == ch)
                    .map_or(1, |(_, n)| (*n).max(1));
                let resp = AvChannelSetupResponse {
                    media_status: 2, // AVChannelSetupStatus OK
                    max_unacked: Some(10),
                    configs: (0..count).collect(),
                };
                self.send_channel(channel, av_id::SETUP_RESPONSE, &resp.encode_to_vec())?;
                if channel == VIDEO_CHANNEL || self.video_channels.contains(&channel) {
                    self.grant_video_focus(channel, self.initial_display_focus(channel), true)?;
                    if channel == VIDEO_CHANNEL {
                        state.set_projected(true);
                    }
                }
            }
            // The phone asks for the screen (PROJECTED) or gives it back
            // (NATIVE: the user chose "Exit" in Android Auto). Either is
            // granted as asked, and the sink is told so the head unit can
            // show or hide the projection.
            (ch, av_id::VIDEO_FOCUS_REQUEST)
                if ch == VIDEO_CHANNEL || self.video_channels.contains(&ch) =>
            {
                self.handle_video_focus(channel, body, state)?;
            }
            (ch, av_id::START_INDICATION) if self.av_channel(ch) => {
                if let Ok(start) = AvChannelStartIndication::decode(body) {
                    state.streams.entry(channel).or_default().session_id = start.session;
                    trace(format_args!(
                        "ch {channel}: AVChannelStartIndication session={} config={}",
                        start.session, start.config
                    ));
                    state.sink.start(channel, start.session, start.config);
                }
            }
            (ch, av_id::STOP_INDICATION) if self.av_channel(ch) => {
                trace(format_args!("ch {channel}: AVChannelStopIndication"));
                state.sink.stop(channel);
                if channel == VIDEO_CHANNEL && state.restart_pending {
                    state.restart_pending = false;
                    // Unless the user left meanwhile: then the stream stays
                    // stopped until the projection is shown again.
                    if state.projected {
                        trace(format_args!(
                            "ch {channel}: stream stopped for the restart -> PROJECTED (unasked)"
                        ));
                        self.grant_video_focus(VIDEO_CHANNEL, FOCUS_PROJECTED, true)?;
                    }
                }
            }
            // Media with a timestamp: eight bytes, big-endian, of the phone's
            // presentation time in microseconds, then the data.
            (ch, av_id::MEDIA_WITH_TIMESTAMP) if self.av_channel(ch) && body.len() >= 8 => {
                let (stamp, data) = body.split_at(8);
                let stamp = u64::from_be_bytes(stamp.try_into().unwrap_or([0; 8]));
                self.handle_media(channel, Some(stamp), data, state)?;
            }
            // Media without a timestamp: the video codec configuration
            // (SPS and PPS) that precedes the first picture.
            (ch, av_id::MEDIA_INDICATION) if self.av_channel(ch) => {
                self.handle_media(channel, None, body, state)?;
            }
            (SENSOR_CHANNEL, sensor_id::REQUEST) => self.handle_sensor_start(channel, body)?,
            (ch, input_id::BINDING_REQUEST)
                if ch == INPUT_CHANNEL || self.input_channels.contains(&ch) =>
            {
                trace(format_args!("ch {channel}: InputBindingRequest -> OK"));
                let resp = InputBindingResponse { status: 0 };
                self.send_channel(channel, input_id::BINDING_RESPONSE, &resp.encode_to_vec())?;
                if !self.bound_inputs.contains(&channel) {
                    self.bound_inputs.push(channel);
                }
            }
            (_, other) => {
                trace(format_args!(
                    "ch {channel}: unhandled id {other:#06x} ({} b)",
                    body.len()
                ));
            }
        }
        Ok(())
    }

    /// Grant focus independently; only MAIN controls input admission.
    fn handle_video_focus(
        &mut self,
        channel: u8,
        body: &[u8],
        state: &mut ProjectionState<'_>,
    ) -> Result<(), SessionError> {
        let mode = VideoFocusRequest::decode(body)
            .ok()
            .and_then(|r| r.focus_mode)
            .unwrap_or(FOCUS_PROJECTED);
        let native = mode == FOCUS_NATIVE || mode == FOCUS_NATIVE_TRANSIENT;
        trace(format_args!(
            "ch {channel}: VideoFocusRequest mode={mode} -> {}",
            if native { "NATIVE" } else { "PROJECTED" }
        ));
        let visible = self.display_visible(channel) != Some(false);
        let granted = if channel != VIDEO_CHANNEL {
            u32::try_from(mode)
                .ok()
                .and_then(|mode| hosted_video_focus::grant(mode, visible))
                .and_then(|mode| i32::try_from(mode).ok())
                .unwrap_or(if visible {
                    FOCUS_PROJECTED
                } else {
                    FOCUS_NATIVE
                })
        } else if !visible {
            FOCUS_NATIVE
        } else if native {
            mode
        } else {
            FOCUS_PROJECTED
        };
        self.grant_video_focus(channel, granted, false)?;
        if channel == VIDEO_CHANNEL {
            state.set_projected(!native);
        }
        Ok(())
    }

    /// Deliver and acknowledge media using its own channel session.
    fn handle_media(
        &mut self,
        channel: u8,
        timestamp_us: Option<u64>,
        data: &[u8],
        state: &mut ProjectionState<'_>,
    ) -> Result<(), SessionError> {
        state.sink.media(channel, timestamp_us, data);
        let stream = state.streams.entry(channel).or_default();
        stream.units += 1;
        stream.bytes += data.len() as u64;
        if stream.units == 1 {
            trace(format_args!(
                "ch {channel}: first media unit ({} b)",
                data.len()
            ));
        } else if stream.units == 300 || stream.units.is_multiple_of(3600) {
            trace(format_args!(
                "ch {channel}: {} media unit(s), {} bytes",
                stream.units, stream.bytes
            ));
        }
        let ack = AvMediaAckIndication {
            session_id: stream.session_id,
            ack_count: Some(1),
            receive_timestamps: vec![],
        };
        self.send_channel(channel, av_id::MEDIA_ACK, &ack.encode_to_vec())?;
        // The sink changed decoder in mid-stream and needs the stream from a
        // key frame: the phone starts a stream again after it was told NATIVE
        // and then PROJECTED (the sequence of the user leaving and returning).
        // NATIVE goes out now; PROJECTED follows when the phone has stopped
        // the stream (`AVChannelStopIndication`). The sink's `video_focus` is
        // not called: the picture stays where it is.
        if channel == VIDEO_CHANNEL
            && state.projected
            && !state.restart_pending
            && state.sink.take_stream_restart_request()
        {
            trace(format_args!(
                "ch {channel}: the sink asks for the stream again -> NATIVE (unasked), PROJECTED after the stop"
            ));
            self.grant_video_focus(VIDEO_CHANNEL, FOCUS_NATIVE, true)?;
            state.restart_pending = true;
        }
        Ok(())
    }

    /// Answer a sensor start request: respond OK and immediately report driving
    /// status UNRESTRICTED (so the phone may project video) and daytime.
    fn handle_sensor_start(&mut self, channel: u8, body: &[u8]) -> Result<(), SessionError> {
        let request = SensorRequest::decode(body)?;
        let supported = matches!(request.sensor_type, 1 | 10 | 13)
            || (request.sensor_type == 23 && self.ev.is_some());
        trace(format_args!(
            "ch {channel}: SensorRequest type={} interval={} ms supported={supported}",
            request.sensor_type, request.refresh_interval
        ));
        let resp = SensorStartResponseMessage {
            status: if supported && request.refresh_interval >= 0 {
                0
            } else {
                -9
            },
        };
        self.send_channel(channel, sensor_id::START_RESPONSE, &resp.encode_to_vec())?;
        if resp.status != 0 || !matches!(request.sensor_type, 10 | 13) {
            return Ok(());
        }
        let event = SensorEventIndication {
            driving_status: if request.sensor_type == 13 {
                vec![DrivingStatus { status: 0 }]
            } else {
                vec![]
            },
            night_mode: if request.sensor_type == 10 {
                vec![NightMode {
                    is_night: Some(false),
                }]
            } else {
                vec![]
            },
            ..Default::default()
        };
        self.send_channel(channel, sensor_id::EVENT_INDICATION, &event.encode_to_vec())
    }

    /// Send one input event to the phone as an `InputEventIndication` on the
    /// input channel. The timestamp is this process's monotonic clock in
    /// microseconds. `queued` is when the event entered the input queue; the
    /// log line shows how long it waited there.
    fn send_input(&mut self, event: &InputEvent, queued: Instant) -> Result<(), SessionError> {
        self.send_input_on(INPUT_CHANNEL, event, queued)
    }

    fn send_input_on(
        &mut self,
        channel: u8,
        event: &InputEvent,
        queued: Instant,
    ) -> Result<(), SessionError> {
        let mut indication = InputEventIndication {
            timestamp: Some(now_ms().saturating_mul(1000)),
            ..Default::default()
        };
        match event {
            InputEvent::Touch {
                action,
                action_index,
                pointers,
            } => {
                let touch = TouchEvent {
                    touch_location: pointers
                        .iter()
                        .map(|p| TouchLocation {
                            x: p.x,
                            y: p.y,
                            pointer_id: p.id,
                        })
                        .collect(),
                    action_index: Some(*action_index),
                    touch_action: Some(*action as i32),
                };
                if self.touchpad_channels.contains(&channel) {
                    indication.touchpad_event = Some(touch);
                } else {
                    indication.touch_event = Some(touch);
                }
            }
            InputEvent::Key { keycode, pressed }
                if *keycode == 65541 && self.touchpad_channels.contains(&channel) =>
            {
                indication.absolute_input_event = Some(AbsoluteInputEvents {
                    absolute_input_events: vec![AbsoluteInputEvent {
                        axis: *keycode,
                        value: i32::from(*pressed),
                    }],
                });
            }
            InputEvent::Key { keycode, pressed } => {
                indication.button_event = Some(ButtonEvents {
                    button_events: vec![ButtonEvent {
                        keycode: *keycode,
                        is_pressed: *pressed,
                        meta_state: 0,
                        long_press: Some(false),
                    }],
                });
            }
            InputEvent::Rotary { delta } => {
                indication.relative_input_event = Some(RelativeInputEvents {
                    relative_input_events: vec![RelativeInputEvent {
                        scan_code: input::key::ROTARY_CONTROLLER,
                        delta: *delta,
                    }],
                });
            }
            // Handled by the loop before it gets here: it is not an input
            // channel message.
            InputEvent::ShowProjection
            | InputEvent::HideProjection
            | InputEvent::ForDisplay { .. }
            | InputEvent::DisplayFocus { .. } => return Ok(()),
        }
        // Moves come at the panel's report rate; one line each would bury the
        // log. Everything else is logged.
        if !matches!(
            event,
            InputEvent::Touch {
                action: TouchAction::Move,
                ..
            }
        ) {
            trace(format_args!(
                "ch {channel}: -> {event:?} (queued {} us ago)",
                queued.elapsed().as_micros()
            ));
        }
        self.send_channel(
            channel,
            input_id::EVENT_INDICATION,
            &indication.encode_to_vec(),
        )
    }

    /// Send a `VideoFocusIndication` with focus mode `mode` on `channel`.
    fn grant_video_focus(
        &mut self,
        channel: u8,
        mode: i32,
        unrequested: bool,
    ) -> Result<(), SessionError> {
        let focus = VideoFocusIndication {
            focus_mode: Some(mode),
            unrequested: Some(unrequested),
        };
        self.send_channel(
            channel,
            av_id::VIDEO_FOCUS_INDICATION,
            &focus.encode_to_vec(),
        )
    }

    /// Send a BYEBYE (`ShutdownRequest`) on the control channel so the phone
    /// tears the session down cleanly and leaves USB accessory mode. This lets
    /// the next run start from a fresh normal-mode phone without a power cycle
    /// (which on the bench also drops the shared root-port NIC).
    ///
    /// The message is `ShutdownRequest { reason = USER_SELECTION (1) }`, sent
    /// encrypted as control message id 0x000f, matching aa-proxy-rs's teardown.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] on a transport or TLS error.
    pub fn byebye(&mut self) -> Result<(), SessionError> {
        trace(format_args!(
            "sending BYEBYE (ShutdownRequest, USER_SELECTION)"
        ));
        let req = ShutdownRequest { reason: 1 }; // USER_SELECTION
        self.send_channel(
            CONTROL_CHANNEL,
            ControlMessageId::ShutdownRequest.as_u16(),
            &req.encode_to_vec(),
        )
    }

    /// Mutably borrow the connection (e.g. to lower the transport I/O timeout
    /// before projection so the recv loop can send ~1 Hz keepalive pings).
    pub fn conn_mut(&mut self) -> &mut FramedConn<S> {
        &mut self.conn
    }

    /// Recover the underlying transport (for continued channel traffic).
    #[must_use]
    pub fn into_transport(self) -> FramedConn<S> {
        self.conn
    }
}

/// Wire-dump direction label for a sent message: `TXc` marks the `CONTROL`
/// message-type bit.
fn tx_label(message_type: MessageType) -> &'static str {
    match message_type {
        MessageType::Specific => "TX",
        MessageType::Control => "TXc",
    }
}

/// Whether a transport read error is a (non-fatal) timeout: the phone was quiet
/// for the read window. Covers both the USB stream's `TimedOut` and a TCP
/// socket's `WouldBlock`/`TimedOut` from a read deadline.
fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

/// Where the projection loop delivers the phone's media streams. The session
/// owns the protocol (setup, start, acknowledgement); a sink owns what happens
/// to the data (decode and show, play, or write to a file).
pub trait MediaSink {
    /// Native audio focus admission. False makes the protocol answer LOSS.
    /// The default preserves sinks that have no native routing requirement.
    fn audio_focus(&mut self, _request: i32) -> bool {
        true
    }

    /// Native cluster guidance, independent of the main-screen video focus.
    fn navigation(&mut self, _guidance: &navigation::Guidance) {}
    /// The phone completed `AVChannelSetup` on `channel` with `codec`
    /// (`AVChannelSetupRequest.media_codec_type`: 1 PCM, 2 AAC-LC,
    /// 4 AAC-ADTS; video channels report their video codec). Sinks that can
    /// only render PCM use this to stop feeding raw DAC output on a
    /// compressed stream instead of playing it as noise.
    fn setup(&mut self, _channel: u8, _codec: i32) {}
    /// The phone started a stream on `channel` (`AVChannelStartIndication`).
    /// `config` indexes the configurations this head unit advertised for the
    /// channel in its service-discovery response.
    fn start(&mut self, _channel: u8, _session: i32, _config: u32) {}

    /// One media unit on `channel`. On the video channel this is H.264 in
    /// Annex B form (start codes included): first the codec configuration
    /// with `timestamp_us` `None`, then one access unit per call. On an audio
    /// channel it is interleaved 16-bit little-endian PCM.
    fn media(&mut self, channel: u8, timestamp_us: Option<u64>, data: &[u8]);

    /// The phone stopped the stream on `channel`.
    fn stop(&mut self, _channel: u8) {}

    /// The phone took the screen (`true`) or gave it back to the head unit
    /// (`false`: the user left Android Auto with its "Exit" entry). The
    /// session has already granted it.
    fn video_focus(&mut self, _projected: bool) {}

    /// True, once, when the sink needs the video stream from its start again
    /// (it changed decoder in mid-stream and has no key frame). The session
    /// asks after every video unit and then has the phone restart the stream.
    fn take_stream_restart_request(&mut self) -> bool {
        false
    }
}

/// `VideoFocusMode`: the phone's picture is shown.
const FOCUS_PROJECTED: i32 = 1;
/// `VideoFocusMode`: the head unit's own screen is shown.
const FOCUS_NATIVE: i32 = 2;
/// `VideoFocusMode`: the head unit's own screen is shown for a moment.
const FOCUS_NATIVE_TRANSIENT: i32 = 3;

/// A sink that drops everything (handshake-only runs and tests).
pub struct NullSink;

impl MediaSink for NullSink {
    fn media(&mut self, _channel: u8, _timestamp_us: Option<u64>, _data: &[u8]) {}
}

/// A sink that hands every call to each of several sinks in turn: the video
/// output and the audio output are separate sinks, and each ignores the
/// channels that are not its own.
pub struct TeeSink(pub Vec<Box<dyn MediaSink>>);

impl MediaSink for TeeSink {
    fn audio_focus(&mut self, request: i32) -> bool {
        let mut accepted = true;
        for sink in &mut self.0 {
            accepted &= sink.audio_focus(request);
        }
        if !accepted && request != 4 {
            for sink in &mut self.0 {
                sink.audio_focus(4);
            }
        }
        accepted
    }
    fn navigation(&mut self, guidance: &navigation::Guidance) {
        for sink in &mut self.0 {
            sink.navigation(guidance);
        }
    }
    fn setup(&mut self, channel: u8, codec: i32) {
        for sink in &mut self.0 {
            sink.setup(channel, codec);
        }
    }
    fn start(&mut self, channel: u8, session: i32, config: u32) {
        for sink in &mut self.0 {
            sink.start(channel, session, config);
        }
    }

    fn media(&mut self, channel: u8, timestamp_us: Option<u64>, data: &[u8]) {
        for sink in &mut self.0 {
            sink.media(channel, timestamp_us, data);
        }
    }

    fn stop(&mut self, channel: u8) {
        for sink in &mut self.0 {
            sink.stop(channel);
        }
    }

    fn video_focus(&mut self, projected: bool) {
        for sink in &mut self.0 {
            sink.video_focus(projected);
        }
    }

    fn take_stream_restart_request(&mut self) -> bool {
        // Every sink is asked, so that none keeps a request for later.
        let mut any = false;
        for sink in &mut self.0 {
            any |= sink.take_stream_restart_request();
        }
        any
    }
}

/// How often the head unit pings the phone (the captured desktop head unit's
/// interval, and the one the service-discovery response announces).
pub const PING_INTERVAL: Duration = Duration::from_secs(1);

/// How long the phone may go without sending ANYTHING (no message, and no
/// answer to our 1 Hz ping) before the projection loop ends the session as
/// abandoned. A live phone answers the ping every second; on this bench the
/// longest observed inter-message gap is 0.9 s.
/// A phone that rejects the service response sends nothing after `AVChannelSetup`.
pub const PHONE_QUIET_TIMEOUT: Duration = Duration::from_secs(3);

/// The read timeout for a transport that has NO wake function (the TCP
/// diagnostic transport): with nothing to end its read wait, input and pings
/// go out only when a read returns, so the read is kept this short. This is
/// polling, 50 wakeups a second, and is why the unit's USB transport does not
/// use it: `aa_usb::UsbAoaStream::waker` ends the bulk IN wait instead.
pub const POLL_TICK: Duration = Duration::from_millis(20);

/// Per-stream state of the projection loop.
#[derive(Default)]
struct StreamState {
    units: u64,
    bytes: u64,
    session_id: i32,
}

/// Running state of the projection loop.
struct ProjectionState<'a> {
    guidance: navigation::Guidance,
    guidance_sent: Option<Instant>,
    streams: BTreeMap<u8, StreamState>,
    sink: &'a mut dyn MediaSink,
    // Phone-facing focus, including setup's unsolicited grant. This state
    // does not prove exclusive physical input ownership on the native HMI.
    projected: bool,
    // True between the NATIVE that asks the phone to stop the video stream
    // for a restart and the stop that the PROJECTED follows.
    restart_pending: bool,
    sensor_open: bool,
    ev_revision: u64,
    ev_sent: Option<Instant>,
    ev_batches: u8,
}

impl ProjectionState<'_> {
    fn set_projected(&mut self, projected: bool) {
        if self.projected != projected {
            self.projected = projected;
            self.sink.video_focus(projected);
        }
    }
}

impl Drop for ProjectionState<'_> {
    fn drop(&mut self) {
        self.set_projected(false);
        self.sink.stop(VIDEO_CHANNEL);
    }
}

/// Channel ids this head unit assigns to its advertised services. These match
/// the captured DHU service map exactly (see `AA_PROTOCOL_NOTES.md`): the phone
/// only sets up media sinks once it sees this layout with a MAIN video sink.
/// Sensor channel id (driving status, night mode).
pub const SENSOR_CHANNEL: u8 = 1;
/// Native turn-by-turn guidance service.
pub const NAVIGATION_CHANNEL: u8 = 8;
/// Video sink (projected main display) channel id.
pub const VIDEO_CHANNEL: u8 = 2;
/// Input (touchscreen + keys) channel id.
pub const INPUT_CHANNEL: u8 = 3;
/// Guidance/speech audio sink channel id (16 kHz mono).
pub const SPEECH_AUDIO_CHANNEL: u8 = 4;
/// Media audio sink channel id (48 kHz stereo).
pub const MEDIA_AUDIO_CHANNEL: u8 = 5;
/// Vendor-extension service channel id (the desktop head unit's sixth
/// service; nothing is exchanged on it).
pub const VENDOR_EXTENSION_CHANNEL: u8 = 6;
/// Microphone (media source) channel id, 16 kHz mono from the head unit.
pub const MIC_CHANNEL: u8 = 7;

/// Whether `channel` is an AV (video or audio) channel: these all speak the
/// same AV message ids (setup, start, media, ack).
fn is_av_channel(channel: u8) -> bool {
    matches!(
        channel,
        VIDEO_CHANNEL | MEDIA_AUDIO_CHANNEL | SPEECH_AUDIO_CHANNEL
    )
}

impl<S: Read + Write> HeadUnitSession<S> {
    /// Whether `channel` speaks AV messages: the fixed DHU layout plus any
    /// extra sink services advertised in this session's descriptor (the
    /// multichannel bench adds media sinks on otherwise-unused channel ids).
    /// Before discovery falls back to the fixed layout.
    fn av_channel(&self, channel: u8) -> bool {
        if self.av_channels.is_empty() {
            is_av_channel(channel)
        } else {
            self.av_channels.contains(&channel)
        }
    }
}

/// AV-channel message ids (open-android-auto `AVChannelMessageIds`). They ride
/// the channel-specific message-type bit on a data channel, not the control
/// channel.
mod av_id {
    pub const MEDIA_WITH_TIMESTAMP: u16 = 0x0000;
    pub const MEDIA_INDICATION: u16 = 0x0001;
    pub const SETUP_REQUEST: u16 = 0x8000;
    pub const START_INDICATION: u16 = 0x8001;
    pub const STOP_INDICATION: u16 = 0x8002;
    pub const SETUP_RESPONSE: u16 = 0x8003;
    pub const MEDIA_ACK: u16 = 0x8004;
    pub const INPUT_OPEN_REQUEST: u16 = 0x8005;
    pub const INPUT_OPEN_RESPONSE: u16 = 0x8006;
    pub const VIDEO_FOCUS_REQUEST: u16 = 0x8007;
    pub const VIDEO_FOCUS_INDICATION: u16 = 0x8008;
}

/// Sensor-channel message ids (open-android-auto `SensorChannelMessageIds`).
mod sensor_id {
    pub const REQUEST: u16 = 0x8001;
    pub const START_RESPONSE: u16 = 0x8002;
    pub const EVENT_INDICATION: u16 = 0x8003;
}

/// Input-channel message ids (open-android-auto `InputChannelMessageIds`).
mod input_id {
    pub const EVENT_INDICATION: u16 = 0x8001;
    pub const BINDING_REQUEST: u16 = 0x8002;
    pub const BINDING_RESPONSE: u16 = 0x8003;
}

fn name_of(id: ControlMessageId) -> &'static str {
    match id {
        ControlMessageId::VersionRequest => "VersionRequest",
        ControlMessageId::VersionResponse => "VersionResponse",
        ControlMessageId::SslHandshake => "SslHandshake",
        ControlMessageId::AuthComplete => "AuthComplete",
        ControlMessageId::ServiceDiscoveryRequest => "ServiceDiscoveryRequest",
        ControlMessageId::ServiceDiscoveryResponse => "ServiceDiscoveryResponse",
        ControlMessageId::ChannelOpenRequest => "ChannelOpenRequest",
        ControlMessageId::ChannelOpenResponse => "ChannelOpenResponse",
        ControlMessageId::ChannelCloseNotification => "ChannelCloseNotification",
        ControlMessageId::PingRequest => "PingRequest",
        ControlMessageId::PingResponse => "PingResponse",
        ControlMessageId::NavigationFocusRequest => "NavigationFocusRequest",
        ControlMessageId::NavigationFocusResponse => "NavigationFocusResponse",
        ControlMessageId::ShutdownRequest => "ShutdownRequest",
        ControlMessageId::ShutdownResponse => "ShutdownResponse",
        ControlMessageId::AudioFocusRequest => "AudioFocusRequest",
        ControlMessageId::AudioFocusResponse => "AudioFocusResponse",
    }
}

/// Act as the phone side of the opening handshake against a connected head
/// unit: answer the version request, run the TLS server side of the handshake,
/// accept `AUTH_COMPLETE`, send the service-discovery `request` and return the
/// head unit's service-discovery response. This is the scripted peer used by
/// the self-test and the in-process bench; a real phone replaces it.
///
/// # Errors
///
/// Returns a [`SessionError`] on I/O, TLS, or an unexpected message.
pub fn serve_phone_handshake<S: Read + Write>(
    conn: &mut FramedConn<S>,
    request: &ServiceDiscoveryRequest,
) -> Result<ServiceDiscoveryResponse, SessionError> {
    serve_phone_handshake_tls(conn, request).map(|(response, _tls)| response)
}

/// [`serve_phone_handshake`], also handing back the phone-side TLS session so
/// a scripted peer can keep talking on the encrypted channels.
fn serve_phone_handshake_tls<S: Read + Write>(
    conn: &mut FramedConn<S>,
    request: &ServiceDiscoveryRequest,
) -> Result<(ServiceDiscoveryResponse, TlsSession), SessionError> {
    let mut tls = TlsSession::new_server()?;

    // 1. version
    let payload = recv_control(conn)?;
    let message = parse_control(&payload)?;
    if message.id != ControlMessageId::VersionRequest {
        return Err(SessionError::Unexpected(name_of(message.id)));
    }
    let body = message.body;
    let major = u16::from_be_bytes([*body.first().unwrap_or(&0), *body.get(1).unwrap_or(&0)]);
    let minor = u16::from_be_bytes([*body.get(2).unwrap_or(&0), *body.get(3).unwrap_or(&0)]);
    let mut version = Vec::new();
    version.extend_from_slice(&major.to_be_bytes());
    version.extend_from_slice(&minor.to_be_bytes());
    version.extend_from_slice(&0i16.to_be_bytes());
    send_control(
        conn,
        EncryptionType::Plain,
        &with_message_id(ControlMessageId::VersionResponse.as_u16(), &version),
    )?;

    // 2. SSL (phone is the server)
    loop {
        let payload = recv_control(conn)?;
        let message = parse_control(&payload)?;
        if message.id != ControlMessageId::SslHandshake {
            return Err(SessionError::Unexpected(name_of(message.id)));
        }
        let outgoing = tls.pump_handshake(message.body)?;
        if !outgoing.is_empty() {
            send_control(
                conn,
                EncryptionType::Plain,
                &with_message_id(ControlMessageId::SslHandshake.as_u16(), &outgoing),
            )?;
        }
        if tls.is_handshake_complete() {
            break;
        }
    }

    // 3. auth complete
    let payload = recv_control(conn)?;
    let message = parse_control(&payload)?;
    if message.id != ControlMessageId::AuthComplete {
        return Err(SessionError::Unexpected(name_of(message.id)));
    }

    // 4. service discovery: the phone asks, the head unit answers.
    let out = with_message_id(
        ControlMessageId::ServiceDiscoveryRequest.as_u16(),
        &request.encode_to_vec(),
    );
    send_cipher(conn, &mut tls, CONTROL_CHANNEL, MessageType::Specific, &out)?;

    let plaintext = recv_plain(conn, &mut tls)?.payload;
    let message = parse_control(&plaintext)?;
    if message.id != ControlMessageId::ServiceDiscoveryResponse {
        return Err(SessionError::Unexpected(name_of(message.id)));
    }
    Ok((ServiceDiscoveryResponse::decode(message.body)?, tls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn ping_focus_peer(
        conn: &mut FramedConn<std::net::TcpStream>,
        tls: &mut TlsSession,
        timestamp: i64,
    ) {
        send_cipher(
            conn,
            tls,
            CONTROL_CHANNEL,
            MessageType::Specific,
            &with_message_id(
                0x000b,
                &PingRequest {
                    timestamp,
                    ..Default::default()
                }
                .encode_to_vec(),
            ),
        )
        .unwrap();
    }

    fn request_peer_focus(
        conn: &mut FramedConn<std::net::TcpStream>,
        tls: &mut TlsSession,
        mode: i32,
    ) {
        send_cipher(
            conn,
            tls,
            VIDEO_CHANNEL,
            MessageType::Specific,
            &with_message_id(
                av_id::VIDEO_FOCUS_REQUEST,
                &VideoFocusRequest {
                    focus_mode: Some(mode),
                    ..Default::default()
                }
                .encode_to_vec(),
            ),
        )
        .unwrap();
    }

    fn video_test_descriptor() -> ServiceDiscoveryResponse {
        ServiceDiscoveryResponse {
            channels: [VIDEO_CHANNEL, 8, 9]
                .into_iter()
                .map(|channel| aa_proto::data::ChannelDescriptor {
                    channel_id: Some(i32::from(channel)),
                    av_channel: Some(aa_proto::data::AvChannel {
                        video_configs: vec![aa_proto::data::VideoConfig::default()],
                        channel_id: if channel == 9 { Some(2) } else { None },
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .chain(std::iter::once(aa_proto::data::ChannelDescriptor {
                    channel_id: Some(11),
                    input_channel: Some(aa_proto::data::InputChannelConfig {
                        display_id: Some(2),
                        ..Default::default()
                    }),
                    ..Default::default()
                }))
                .collect(),
            ..Default::default()
        }
    }

    fn touchpad_report_peer(listener: &TcpListener, screen: bool, pad: bool) {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut conn = FramedConn::new(stream);
        let (descriptor, mut tls) =
            serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
        let config = descriptor
            .channels
            .iter()
            .find(|c| c.channel_id == Some(11))
            .unwrap()
            .input_channel
            .as_ref()
            .unwrap();
        assert_eq!(!config.touch_screen_configs.is_empty(), screen);
        assert_eq!(!config.touchpad_configs.is_empty(), pad);
        for channel in [INPUT_CHANNEL, 11] {
            let message = recv_plain(&mut conn, &mut tls).unwrap();
            assert_eq!(message.channel, channel);
            assert_eq!(
                &message.payload[..2],
                &input_id::EVENT_INDICATION.to_be_bytes()
            );
            let report = InputEventIndication::decode(&message.payload[2..]).unwrap();
            let is_pad = channel == 11 && pad && !screen;
            assert_eq!(report.touchpad_event.is_some(), is_pad);
            assert_eq!(report.touch_event.is_some(), !is_pad);
            let touch = report.touchpad_event.or(report.touch_event).unwrap();
            assert_eq!(touch.touch_action, Some(TouchAction::Down as i32));
            assert_eq!(touch.action_index, Some(0));
            assert_eq!(
                touch.touch_location,
                vec![TouchLocation {
                    x: 175,
                    y: 34,
                    pointer_id: 0
                }]
            );
        }
        for channel in [INPUT_CHANNEL, 11] {
            for pressed in [true, false] {
                let message = recv_plain(&mut conn, &mut tls).unwrap();
                assert_eq!(message.channel, channel);
                let report = InputEventIndication::decode(&message.payload[2..]).unwrap();
                if channel == 11 && pad && !screen {
                    assert!(report.button_event.is_none());
                    assert_eq!(
                        report.absolute_input_event.unwrap().absolute_input_events,
                        vec![AbsoluteInputEvent {
                            axis: 65541,
                            value: i32::from(pressed)
                        }]
                    );
                } else {
                    assert!(report.absolute_input_event.is_none());
                    let button = &report.button_event.unwrap().button_events[0];
                    assert_eq!((button.keycode, button.is_pressed), (65541, pressed));
                }
            }
        }
    }

    #[test]
    fn declared_touchpad_uses_field7_without_changing_main_touch() {
        for (screen, pad) in [(true, false), (false, true), (true, true)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let phone = thread::spawn(move || touchpad_report_peer(&listener, screen, pad));
            let mut descriptor = video_test_descriptor();
            let config = descriptor
                .channels
                .iter_mut()
                .find(|c| c.channel_id == Some(11))
                .unwrap()
                .input_channel
                .as_mut()
                .unwrap();
            if screen {
                config
                    .touch_screen_configs
                    .push(aa_proto::data::TouchScreenConfig {
                        width: 800,
                        height: 480,
                        ..Default::default()
                    });
            }
            if pad {
                config
                    .touchpad_configs
                    .push(aa_proto::data::TouchPadConfig {
                        width: 800,
                        height: 480,
                        ui_navigation: Some(true),
                        ui_absolute: Some(true),
                        tap_as_select: Some(true),
                        ..Default::default()
                    });
            }
            let mut session = HeadUnitSession::new(FramedConn::connect(address).unwrap()).unwrap();
            session.run_handshake(&descriptor).unwrap();
            let event = InputEvent::Touch {
                action: TouchAction::Down,
                action_index: 0,
                pointers: vec![input::Pointer {
                    id: 0,
                    x: 175,
                    y: 34,
                }],
            };
            for channel in [INPUT_CHANNEL, 11] {
                session
                    .send_input_on(channel, &event, Instant::now())
                    .unwrap();
            }
            for channel in [INPUT_CHANNEL, 11] {
                for pressed in [true, false] {
                    session
                        .send_input_on(
                            channel,
                            &InputEvent::Key {
                                keycode: 65541,
                                pressed,
                            },
                            Instant::now(),
                        )
                        .unwrap();
                }
            }
            phone.join().unwrap();
        }
    }

    #[test]
    fn auxiliary_visibility_changes_only_its_video_focus() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, input) = input_queue(|| {});
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut conn = FramedConn::new(stream);
            let (_, mut tls) =
                serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
            send_cipher(
                &mut conn,
                &mut tls,
                9,
                MessageType::Specific,
                &with_message_id(av_id::SETUP_REQUEST, &[]),
            )
            .unwrap();
            let setup = recv_plain(&mut conn, &mut tls).unwrap();
            assert_eq!(&setup.payload[..2], &av_id::SETUP_RESPONSE.to_be_bytes());
            let focus = recv_plain(&mut conn, &mut tls).unwrap();
            assert_eq!(focus.channel, 9);
            assert_eq!(
                VideoFocusIndication::decode(&focus.payload[2..])
                    .unwrap()
                    .focus_mode,
                Some(FOCUS_NATIVE)
            );
            for projected in [true, false] {
                sender.send(InputEvent::DisplayFocus {
                    display_id: 2,
                    projected,
                });
                ping_focus_peer(&mut conn, &mut tls, 50);
                let replies = [
                    recv_plain(&mut conn, &mut tls).unwrap(),
                    recv_plain(&mut conn, &mut tls).unwrap(),
                ];
                let focus = replies
                    .iter()
                    .find(|message| message.channel == 9)
                    .expect("AUXILIARY focus");
                assert!(
                    replies
                        .iter()
                        .all(|message| [0, 9].contains(&message.channel)),
                    "MAIN and CLUSTER must remain unchanged"
                );
                assert_eq!(
                    VideoFocusIndication::decode(&focus.payload[2..])
                        .unwrap()
                        .focus_mode,
                    Some(if projected {
                        FOCUS_PROJECTED
                    } else {
                        FOCUS_NATIVE
                    })
                );
            }
        });
        let mut conn = FramedConn::connect(address).unwrap();
        conn.get_mut()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut session = HeadUnitSession::new(conn).unwrap();
        session.configure_display_visibility(2, false);
        session.run_handshake(&video_test_descriptor()).unwrap();
        session
            .conn_mut()
            .get_mut()
            .set_read_timeout(Some(POLL_TICK))
            .unwrap();
        let _ = session.project(Some(Duration::from_secs(3)), &mut NullSink, &input);
        phone.join().unwrap();
    }

    fn auxiliary_focus_roundtrip(
        conn: &mut FramedConn<std::net::TcpStream>,
        tls: &mut TlsSession,
        channel: u8,
    ) {
        for (id, body, expected) in [
            (av_id::SETUP_REQUEST, Vec::new(), av_id::SETUP_RESPONSE),
            (
                av_id::VIDEO_FOCUS_REQUEST,
                VideoFocusRequest {
                    focus_mode: Some(FOCUS_NATIVE),
                    ..Default::default()
                }
                .encode_to_vec(),
                av_id::VIDEO_FOCUS_INDICATION,
            ),
            (
                av_id::VIDEO_FOCUS_REQUEST,
                VideoFocusRequest {
                    focus_mode: Some(FOCUS_NATIVE_TRANSIENT),
                    ..Default::default()
                }
                .encode_to_vec(),
                av_id::VIDEO_FOCUS_INDICATION,
            ),
        ] {
            send_cipher(
                conn,
                tls,
                channel,
                MessageType::Specific,
                &with_message_id(id, &body),
            )
            .unwrap();
            let reply = recv_plain(conn, tls).unwrap();
            assert_eq!(reply.channel, channel);
            assert_eq!(&reply.payload[..2], &expected.to_be_bytes());
            if id == av_id::VIDEO_FOCUS_REQUEST {
                let requested = VideoFocusRequest::decode(body.as_slice()).unwrap();
                let granted = VideoFocusIndication::decode(&reply.payload[2..]).unwrap();
                assert_eq!(granted.focus_mode, requested.focus_mode);
                assert_eq!(granted.unrequested, Some(false));
            }
            if id == av_id::SETUP_REQUEST {
                let focus = recv_plain(conn, tls).unwrap();
                assert_eq!(focus.channel, channel);
                assert_eq!(
                    VideoFocusIndication::decode(&focus.payload[2..])
                        .unwrap()
                        .focus_mode,
                    Some(FOCUS_PROJECTED)
                );
            }
        }
    }

    fn auxiliary_input_binding(conn: &mut FramedConn<std::net::TcpStream>, tls: &mut TlsSession) {
        send_cipher(
            conn,
            tls,
            11,
            MessageType::Specific,
            &with_message_id(input_id::BINDING_REQUEST, &[]),
        )
        .unwrap();
        let binding = recv_plain(conn, tls).unwrap();
        assert_eq!(binding.channel, 11);
        assert_eq!(
            &binding.payload[..2],
            &input_id::BINDING_RESPONSE.to_be_bytes()
        );
        assert_eq!(
            InputBindingResponse::decode(&binding.payload[2..])
                .unwrap()
                .status,
            0
        );
    }

    fn auxiliary_touch_while_main_native(
        sender: &InputSender,
        conn: &mut FramedConn<std::net::TcpStream>,
        tls: &mut TlsSession,
    ) {
        // The HOME tile remains interactive while MAIN is native. It
        // must use display2's bound channel11, never MAIN's channel3.
        for display_id in [999, 2] {
            ScriptedInput::parse("0:tap:137,44")
                .unwrap()
                .on_display(display_id)
                .play(sender.clone());
        }
        ping_focus_peer(conn, tls, 43);
        let mut actions = Vec::new();
        for _ in 0..3 {
            let message = recv_plain(conn, tls).unwrap();
            match message.channel {
                11 => {
                    let report = InputEventIndication::decode(&message.payload[2..]).unwrap();
                    let touch = report.touch_event.unwrap();
                    assert_eq!(touch.touch_location[0].x, 137);
                    assert_eq!(touch.touch_location[0].y, 44);
                    actions.push(touch.touch_action.unwrap());
                }
                CONTROL_CHANNEL => {}
                other => panic!("tile input leaked to channel {other}"),
            }
        }
        assert_eq!(actions, [TouchAction::Down as i32, TouchAction::Up as i32]);
    }

    #[test]
    fn video_setup_focus_input_and_disconnect_share_one_state() {
        struct Focus(std::sync::Arc<std::sync::Mutex<Vec<bool>>>);
        impl MediaSink for Focus {
            fn media(&mut self, _ch: u8, _ts: Option<u64>, _data: &[u8]) {}
            fn video_focus(&mut self, on: bool) {
                self.0.lock().unwrap().push(on);
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, input) = input_queue(|| {});
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut conn = FramedConn::new(stream);
            let (_, mut tls) =
                serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
            auxiliary_input_binding(&mut conn, &mut tls);
            for channel in [8, 9] {
                auxiliary_focus_roundtrip(&mut conn, &mut tls, channel);
            }
            for _ in 0..2 {
                send_cipher(
                    &mut conn,
                    &mut tls,
                    VIDEO_CHANNEL,
                    MessageType::Specific,
                    &with_message_id(av_id::SETUP_REQUEST, &[]),
                )
                .unwrap();
                let setup = recv_plain(&mut conn, &mut tls).unwrap();
                assert_eq!(&setup.payload[..2], &av_id::SETUP_RESPONSE.to_be_bytes());
                let focus = recv_plain(&mut conn, &mut tls).unwrap();
                assert_eq!(
                    VideoFocusIndication::decode(&focus.payload[2..])
                        .unwrap()
                        .focus_mode,
                    Some(FOCUS_PROJECTED)
                );
            }
            for channel in [8, 9] {
                auxiliary_focus_roundtrip(&mut conn, &mut tls, channel);
            }
            sender.send(InputEvent::Rotary { delta: 1 });
            ping_focus_peer(&mut conn, &mut tls, 42);
            let responses = [
                recv_plain(&mut conn, &mut tls).unwrap(),
                recv_plain(&mut conn, &mut tls).unwrap(),
            ];
            assert!(
                responses.iter().any(|m| m.channel == INPUT_CHANNEL),
                "setup granted focus but input remained native"
            );
            request_peer_focus(&mut conn, &mut tls, FOCUS_NATIVE);
            let focus = recv_plain(&mut conn, &mut tls).unwrap();
            assert_eq!(
                VideoFocusIndication::decode(&focus.payload[2..])
                    .unwrap()
                    .focus_mode,
                Some(FOCUS_NATIVE)
            );
            sender.send(InputEvent::Rotary { delta: 99 });
            auxiliary_touch_while_main_native(&sender, &mut conn, &mut tls);
            request_peer_focus(&mut conn, &mut tls, FOCUS_PROJECTED);
            recv_plain(&mut conn, &mut tls).unwrap();
        });
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut sink = Focus(events.clone());
        let mut conn = FramedConn::connect(address).unwrap();
        conn.get_mut()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut session = HeadUnitSession::new(conn).unwrap();
        let descriptor = video_test_descriptor();
        session.run_handshake(&descriptor).unwrap();
        session
            .conn_mut()
            .get_mut()
            .set_read_timeout(Some(POLL_TICK))
            .unwrap();
        let _ = session.project(Some(Duration::from_secs(4)), &mut sink, &input);
        phone.join().unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            [true, false, true, false],
            "every focus transition and disconnect must reach the sink once"
        );
    }

    #[test]
    fn encrypted_audio_focus_uses_all_native_admissions_and_releases_on_disconnect() {
        struct Policy {
            events: std::sync::Arc<std::sync::Mutex<Vec<i32>>>,
            refuse: bool,
        }
        impl MediaSink for Policy {
            fn media(&mut self, _channel: u8, _timestamp: Option<u64>, _data: &[u8]) {}
            fn audio_focus(&mut self, request: i32) -> bool {
                self.events.lock().unwrap().push(request);
                !self.refuse || request != 2
            }
            fn stop(&mut self, channel: u8) {
                self.events.lock().unwrap().push(-i32::from(channel));
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut conn = FramedConn::new(stream);
            let (_, mut tls) =
                serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
            for (request, expected) in [(1, 1), (2, 3), (3, 2), (4, 3), (99, 3)] {
                send_cipher(
                    &mut conn,
                    &mut tls,
                    CONTROL_CHANNEL,
                    MessageType::Specific,
                    &with_message_id(
                        0x0012,
                        &AudioFocusRequest {
                            audio_focus_type: Some(request),
                        }
                        .encode_to_vec(),
                    ),
                )
                .unwrap();
                let response = recv_plain(&mut conn, &mut tls).unwrap();
                assert_eq!(response.channel, CONTROL_CHANNEL);
                assert_eq!(&response.payload[..2], &0x0013u16.to_be_bytes());
                assert_eq!(
                    AudioFocusResponse::decode(&response.payload[2..])
                        .unwrap()
                        .audio_focus_state,
                    expected
                );
            }
        });
        let first = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let second = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut sink = TeeSink(vec![
            Box::new(Policy {
                events: first.clone(),
                refuse: true,
            }),
            Box::new(Policy {
                events: second.clone(),
                refuse: false,
            }),
        ]);
        let mut session = HeadUnitSession::new(FramedConn::connect(address).unwrap()).unwrap();
        session
            .run_handshake(&ServiceDiscoveryResponse::default())
            .unwrap();
        let _ = session.project(Some(Duration::from_secs(3)), &mut sink, &InputQueue::none());
        phone.join().unwrap();
        for events in [first, second] {
            // Projection teardown stops video (-2) before audio release.
            assert_eq!(*events.lock().unwrap(), [1, 2, 4, 3, 4, 99, -2, 4, -5, -4]);
        }
    }

    #[test]
    fn encrypted_microphone_open_pcm_close_and_disconnect() {
        struct Source {
            open: bool,
            sent: bool,
            fail_first: bool,
            events: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
        }
        impl MicrophoneSource for Source {
            fn set_open(&mut self, open: bool) -> io::Result<()> {
                self.open = open;
                self.events.lock().unwrap().push(open);
                if open && self.fail_first {
                    self.fail_first = false;
                    self.open = false;
                    return Err(io::Error::other("MIC busy"));
                }
                Ok(())
            }
            fn next_packet(&mut self) -> Option<MicrophonePacket> {
                if self.open && !self.sent {
                    self.sent = true;
                    Some(MicrophonePacket::new(42, vec![0x34, 0x12]).unwrap())
                } else {
                    None
                }
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut conn = FramedConn::new(stream);
            let (_, mut tls) =
                serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
            for (index, open) in [true, true, false].into_iter().enumerate() {
                send_cipher(
                    &mut conn,
                    &mut tls,
                    MIC_CHANNEL,
                    MessageType::Specific,
                    &with_message_id(
                        av_id::INPUT_OPEN_REQUEST,
                        &AvInputOpenRequest {
                            open: Some(open),
                            ..Default::default()
                        }
                        .encode_to_vec(),
                    ),
                )
                .unwrap();
                let response = recv_plain(&mut conn, &mut tls).unwrap();
                assert_eq!(response.channel, MIC_CHANNEL);
                assert_eq!(response.message_type, MessageType::Specific);
                assert_eq!(
                    &response.payload[..2],
                    &av_id::INPUT_OPEN_RESPONSE.to_be_bytes()
                );
                assert_eq!(
                    AvInputOpenResponse::decode(&response.payload[2..])
                        .unwrap()
                        .session,
                    Some(i32::from(index == 0))
                );
                if index == 1 {
                    let pcm = recv_plain(&mut conn, &mut tls).unwrap();
                    assert_eq!(pcm.channel, MIC_CHANNEL);
                    assert_eq!(pcm.message_type, MessageType::Specific);
                    assert_eq!(pcm.payload, [0, 0, 0, 0, 0, 0, 0, 0, 0, 42, 0x34, 0x12]);
                }
            }
        });
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut session = HeadUnitSession::new(FramedConn::connect(address).unwrap()).unwrap();
        session.configure_microphone(Box::new(Source {
            open: false,
            sent: false,
            fail_first: true,
            events: events.clone(),
        }));
        session
            .run_handshake(&ServiceDiscoveryResponse::default())
            .unwrap();
        let _ = session.project(
            Some(Duration::from_secs(3)),
            &mut NullSink,
            &InputQueue::none(),
        );
        phone.join().unwrap();
        assert_eq!(*events.lock().unwrap(), [true, false, true, false, false]);
    }

    #[test]
    fn encrypted_navigation_reaches_sink_and_clears_on_disconnect() {
        struct Collector(Vec<navigation::Guidance>);
        impl MediaSink for Collector {
            fn media(&mut self, _channel: u8, _timestamp: Option<u64>, _data: &[u8]) {}
            fn navigation(&mut self, value: &navigation::Guidance) {
                self.0.push(value.clone());
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut conn = FramedConn::new(stream);
            let (_, mut tls) =
                serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
            let open = with_message_id(ControlMessageId::ChannelOpenRequest.as_u16(), &[]);
            send_cipher(
                &mut conn,
                &mut tls,
                NAVIGATION_CHANNEL,
                MessageType::Control,
                &open,
            )
            .unwrap();
            let answer = recv_plain(&mut conn, &mut tls).unwrap();
            assert_eq!(answer.channel, NAVIGATION_CHANNEL);
            for (id, body) in [
                (0x8003, &[8, 1][..]),
                (0x8006, &[10, 4, 10, 2, 8, 8][..]),
                (0x8007, &[26, 2, 16, 100][..]),
            ] {
                send_cipher(
                    &mut conn,
                    &mut tls,
                    NAVIGATION_CHANNEL,
                    MessageType::Specific,
                    &with_message_id(id, body),
                )
                .unwrap();
            }
        });
        let mut session = HeadUnitSession::new(FramedConn::connect(addr).unwrap()).unwrap();
        session
            .run_handshake(&ServiceDiscoveryResponse::default())
            .unwrap();
        let mut sink = Collector(vec![]);
        let _ = session.project(Some(Duration::from_secs(5)), &mut sink, &InputQueue::none());
        phone.join().unwrap();
        assert!(sink
            .0
            .iter()
            .any(|v| v.active && v.main == 13 && v.direction == 192 && v.distance_m == Some(100)));
        assert_eq!(sink.0.last(), Some(&navigation::Guidance::default()));
    }

    #[test]
    fn unsolicited_ev_after_channel_open_without_video_or_navigation() {
        unsolicited_ev_fixture(false);
    }

    #[test]
    fn static_demo_sends_two_ev_batches_then_stops() {
        unsolicited_ev_fixture(true);
    }

    fn unsolicited_ev_fixture(startup_only: bool) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut conn = FramedConn::new(stream);
            let (_, mut tls) =
                serve_phone_handshake_tls(&mut conn, &ServiceDiscoveryRequest::default()).unwrap();
            let open = with_message_id(ControlMessageId::ChannelOpenRequest.as_u16(), &[]);
            send_cipher(
                &mut conn,
                &mut tls,
                SENSOR_CHANNEL,
                MessageType::Control,
                &open,
            )
            .unwrap();
            let answer = recv_plain(&mut conn, &mut tls).unwrap();
            assert_eq!(answer.message_type, MessageType::Control);
            let mut batches = vec![];
            loop {
                let msg = recv_plain(&mut conn, &mut tls).unwrap();
                if msg.channel == SENSOR_CHANNEL {
                    batches.push(msg);
                    if !startup_only {
                        break;
                    }
                } else if msg.channel == CONTROL_CHANNEL {
                    let id = u16::from_be_bytes([msg.payload[0], msg.payload[1]]);
                    if id == ControlMessageId::ShutdownRequest.as_u16() {
                        break;
                    }
                    if id == ControlMessageId::PingRequest.as_u16() {
                        send_cipher(
                            &mut conn,
                            &mut tls,
                            CONTROL_CHANNEL,
                            MessageType::Specific,
                            &with_message_id(
                                ControlMessageId::PingResponse.as_u16(),
                                &msg.payload[2..],
                            ),
                        )
                        .unwrap();
                    }
                }
            }
            batches
        });
        let conn = FramedConn::connect(addr).unwrap();
        let mut session = HeadUnitSession::new(conn).unwrap();
        let model = vec![
            0xba, 1, 14, 10, 12, 26, 4, 8, 128, 128, 0, 34, 4, 8, 128, 128, 0,
        ];
        let mut config = ev::EvConfig::new(model, 30000, vec![2, 5]).unwrap();
        if startup_only {
            config.limit_to_startup_batches();
        }
        session.configure_ev(config);
        session
            .run_handshake(&ServiceDiscoveryResponse::default())
            .unwrap();
        let (sender, input) = input_queue(|| {});
        sender.vehicle(ev::VehicleUpdate::Soc(Some(50)));
        session
            .conn_mut()
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let _ = session.project(Some(Duration::from_secs(5)), &mut NullSink, &input);
        if startup_only {
            session.byebye().unwrap();
        }
        let batches = phone.join().unwrap();
        assert_eq!(batches.len(), if startup_only { 2 } else { 1 });
        let batch = &batches[0];
        assert_eq!(batch.channel, SENSOR_CHANNEL);
        assert_eq!(batch.message_type, MessageType::Specific);
        assert_eq!(
            batch.payload,
            vec![0x80, 3, 0xba, 1, 14, 10, 12, 26, 4, 8, 0x98, 0xf5, 0, 34, 4, 8, 0xb0, 0xea, 1]
        );
    }

    #[test]
    fn full_handshake_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut conn = FramedConn::new(stream);
            let request = ServiceDiscoveryRequest {
                device_name: Some("Pixel".to_owned()),
                device_brand: Some("Google".to_owned()),
                ..Default::default()
            };
            serve_phone_handshake(&mut conn, &request).unwrap()
        });

        let conn = FramedConn::connect(addr).unwrap();
        let mut session = HeadUnitSession::new(conn).unwrap();
        let descriptor = ServiceDiscoveryResponse {
            head_unit_name: Some("mib1-aa".to_owned()),
            car_model: Some("first-gen MIB".to_owned()),
            ..Default::default()
        };
        let request = session.run_handshake(&descriptor).unwrap();

        // The head unit received the phone's request...
        assert_eq!(request.device_name.as_deref(), Some("Pixel"));
        assert_eq!(request.device_brand.as_deref(), Some("Google"));
        // ...and the phone received the head unit's response.
        let response = phone.join().unwrap();
        assert_eq!(response.head_unit_name.as_deref(), Some("mib1-aa"));
        assert_eq!(response.car_model.as_deref(), Some("first-gen MIB"));
    }

    /// The phone sends `ChannelOpenRequest` on a service channel with the
    /// `CONTROL` message-type bit and only accepts the response with the same
    /// bit. A response sent as `SPECIFIC` left a real phone waiting: every
    /// channel "opened" and no `AVChannelSetupRequest` ever followed.
    #[test]
    fn channel_open_response_carries_the_control_bit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut conn = FramedConn::new(stream);
            let request = ServiceDiscoveryRequest::default();
            let (_, mut tls) = serve_phone_handshake_tls(&mut conn, &request).unwrap();
            let open = with_message_id(ControlMessageId::ChannelOpenRequest.as_u16(), &[]);
            send_cipher(
                &mut conn,
                &mut tls,
                VIDEO_CHANNEL,
                MessageType::Control,
                &open,
            )
            .unwrap();
            recv_plain(&mut conn, &mut tls).unwrap()
        });

        let conn = FramedConn::connect(addr).unwrap();
        let mut session = HeadUnitSession::new(conn).unwrap();
        session
            .run_handshake(&ServiceDiscoveryResponse::default())
            .unwrap();
        // The phone closes after reading the answer, which ends the loop.
        let _ = session.project(
            Some(Duration::from_secs(5)),
            &mut NullSink,
            &InputQueue::none(),
        );

        let answer = phone.join().unwrap();
        assert_eq!(answer.channel, VIDEO_CHANNEL);
        assert_eq!(answer.message_type, MessageType::Control);
        assert_eq!(
            answer.payload,
            with_message_id(
                ControlMessageId::ChannelOpenResponse.as_u16(),
                &ChannelOpenResponse { status: 0 }.encode_to_vec()
            )
        );
    }

    /// A message larger than one frame arrives as several frames, each its own
    /// TLS record, and a frame of another channel can sit between them. All of
    /// them must come out intact.
    #[test]
    fn fragmented_message_with_an_interleaved_frame_decrypts() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let big: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
        let expect = big.clone();
        let phone = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut conn = FramedConn::new(stream);
            let request = ServiceDiscoveryRequest::default();
            let (_, mut tls) = serve_phone_handshake_tls(&mut conn, &request).unwrap();
            // Hand-fragment the video message so a control-channel frame can
            // be written between its FIRST and LAST frames.
            let template = aa_frame::FrameHeader {
                channel: VIDEO_CHANNEL,
                frame_type: aa_frame::FrameType::Bulk,
                message_type: MessageType::Specific,
                encryption: EncryptionType::Encrypted,
            };
            let frames = aa_frame::fragment(template, &big, 16 * 1024).unwrap();
            assert!(frames.len() >= 3);
            let mut wire = Vec::new();
            for (i, frame) in frames.iter().enumerate() {
                let records = tls.encrypt(&frame.payload).unwrap();
                wire.extend(
                    aa_frame::encode_frame(frame.header, frame.total_size, &records).unwrap(),
                );
                if i == 0 {
                    let ping = tls.encrypt(&with_message_id(0x000c, &[])).unwrap();
                    let header = aa_frame::FrameHeader {
                        channel: CONTROL_CHANNEL,
                        ..template
                    };
                    wire.extend(aa_frame::encode_frame(header, None, &ping).unwrap());
                }
            }
            conn.get_mut().write_all(&wire).unwrap();
        });

        let conn = FramedConn::connect(addr).unwrap();
        let mut session = HeadUnitSession::new(conn).unwrap();
        session
            .run_handshake(&ServiceDiscoveryResponse::default())
            .unwrap();
        let first = recv_plain(&mut session.conn, &mut session.tls).unwrap();
        let second = recv_plain(&mut session.conn, &mut session.tls).unwrap();
        phone.join().unwrap();
        assert_eq!(first.channel, CONTROL_CHANNEL);
        assert_eq!(first.payload, with_message_id(0x000c, &[]));
        assert_eq!(second.channel, VIDEO_CHANNEL);
        assert_eq!(second.payload, expect);
    }
}
