//! Passive first-generation HMI input and vehicle feed.
//!
//! The HMI extension sends a copy of each input sample. The HMI also gets the
//! sample. This client cannot stop the input of the HMI. The receiver decides
//! if the phone gets the input.
//!
//! Line formats (lsd-extender's, the same on both unit generations):
//!
//! ```text
//! lsd-extender touch: g=4 f=0 x=400 y=240 p1=0 p2=0 t=1234567 kbd=13 (press)
//! lsd-extender keys: kbd=1 key=78 state=1 (press)
//! lsd-extender keys: encoder kbd=1 key=16 inc=-1
//! lsd-extender menu: item=mirrorlink event=3437
//! ```
//!
//! A line is recognised by its word (`touch:`, `keys:`, `menu:`) wherever it
//! stands, and its `name=value` fields are read by name; anything else on the
//! line, and any other line, is ignored. Coordinates are panel pixels. A
//! `menu:` line tells the receiver to show Android Auto again.
//!
//! This client subscribes with `filter touch:,keys:,menu:,vehicle:`.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use aa_session::{InputEvent, InputSender};
use eso_comm::dsi::Validity;
use eso_comm::keypanel::{self, KeyPanelEvent};

use crate::{failed, log, InputMapping, KeyPanelMapper, ServiceError};

/// Where the HMI's feed listens (lsd-extender's default port).
pub const DEFAULT_FEED: &str = "127.0.0.1:5310";

/// How long the reader waits before it connects again after the feed ended
/// (the HMI restarts in tens of seconds; nothing is gained by trying faster).
const RECONNECT_AFTER: Duration = Duration::from_secs(2);

/// The valid flag of a sample the HMI passed on (it publishes valid ones).
const VALID: Validity = Validity(1);

/// The value of field `name` on a feed line, if it is there and a number.
fn field(line: &str, name: &str) -> Option<i32> {
    line.split_ascii_whitespace().find_map(|token| {
        let (key, value) = token.split_once('=')?;
        if key == name {
            value.parse().ok()
        } else {
            None
        }
    })
}

/// Parse one MHIG vehicle measurement. Invalid readings clear the field.
#[must_use]
pub fn vehicle_line(line: &str) -> Option<aa_session::ev::VehicleUpdate> {
    use aa_session::ev::VehicleUpdate;
    let rest = &line[line.find("vehicle: ")?..];
    let value = rest
        .split_ascii_whitespace()
        .find_map(|token| token.strip_prefix("value="));
    let valid = field(rest, "valid") == Some(1);
    let name = rest
        .split_ascii_whitespace()
        .find_map(|token| token.strip_prefix("field="))?;
    match name {
        "soc_pct" => Some(VehicleUpdate::Soc(
            value.filter(|_| valid).and_then(|v| v.parse().ok()),
        )),
        "residual_energy_wh" => Some(VehicleUpdate::ResidualWh(
            value.filter(|_| valid).and_then(|v| v.parse().ok()),
        )),
        "temp_c" => Some(VehicleUpdate::Temperature(
            value.filter(|_| valid).and_then(|v| v.parse().ok()),
        )),
        "all" if !valid => Some(VehicleUpdate::Disconnected),
        _ => None,
    }
}

/// The key-panel event a feed line stands for, or `None` for any other line.
#[must_use]
pub fn parse_line(line: &str) -> Option<KeyPanelEvent> {
    // The words are matched with their colon and a following space, so a
    // word inside another line's text does not count.
    if let Some(at) = line.find("touch: ") {
        let rest = &line[at..];
        return Some(KeyPanelEvent::Gesture {
            keyboard_id: field(rest, "kbd").unwrap_or(keypanel::keyboard::TOUCHSCREEN_FRONT),
            gesture_id: field(rest, "g")?,
            x: field(rest, "x")?,
            y: field(rest, "y")?,
            par1: field(rest, "p1").unwrap_or(0),
            par2: field(rest, "p2").unwrap_or(0),
            par3: field(rest, "p3").unwrap_or(0),
            validity: VALID,
        });
    }
    if let Some(at) = line.find("keys: ") {
        let rest = &line[at..];
        // A knob turn is a `keys:` line whose first word is `encoder`.
        if rest["keys: ".len()..].starts_with("encoder ") {
            return Some(KeyPanelEvent::Encoder {
                keyboard_id: field(rest, "kbd").unwrap_or(0),
                key_id: field(rest, "key")?,
                increment: field(rest, "inc")?,
                validity: VALID,
            });
        }
        return Some(KeyPanelEvent::Key {
            keyboard_id: field(rest, "kbd").unwrap_or(0),
            key_id: field(rest, "key")?,
            state: field(rest, "state")?,
            validity: VALID,
        });
    }
    None
}

/// True for the line that the extension sends when the user releases the
/// Android Auto entry. The entry uses the `MirrorLink` item of the main menu,
/// so the line contains the name of that item.
#[must_use]
pub fn is_menu_entry(line: &str) -> bool {
    line.find("menu: ").is_some_and(|at| {
        line[at..]
            .split_ascii_whitespace()
            .any(|token| token == "item=mirrorlink")
    })
}

/// The current owned connection, replaced by the reader after reconnect.
struct Shared {
    writer: Option<TcpStream>,
    // A separate existing native-app session binds entry availability to
    // this receiver. Registering on the input socket would silence its feed.
    entry: Option<TcpStream>,
}

/// A connection to the HMI's feed that delivers the unit's input.
pub struct HmiFeed {
    shared: Arc<Mutex<Shared>>,
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Send one command line. Errors end up at the reader, which sees the same
/// broken connection and connects again, so they are only reported.
fn send_command(writer: &mut TcpStream, command: &str) -> std::io::Result<()> {
    writer.write_all(command.as_bytes())?;
    writer.write_all(b"\n")
}

impl HmiFeed {
    /// Publish native guidance on the existing connection. The HMI owns BAP.
    pub fn guidance(&self, guidance: &aa_session::navigation::Guidance) {
        let mut shared = lock(&self.shared);
        if let Some(writer) = shared.writer.as_mut() {
            if let Err(error) = send_command(writer, &guidance.command()) {
                log(format_args!("feed: guidance send failed: {error}"));
            }
        }
    }
    /// Connect to the feed at `address` and start delivering mapped input
    /// into `input`. The first connection is made here, so a missing feed is
    /// an error now, not a silent lack of touch later; after that the reader
    /// thread connects again by itself whenever the feed ends.
    ///
    /// # Errors
    ///
    /// Returns a [`ServiceError`] if the feed cannot be reached.
    pub fn connect(
        address: &str,
        mapping: InputMapping,
        input: InputSender,
    ) -> Result<Self, ServiceError> {
        Self::connect_inner(address, mapping, input, None)
    }

    /// Connect passive input and register the live Android Auto entry using
    /// the HMI's existing native-app protocol on a separate local socket.
    /// The displayable must match the receiver's actual window (64..=99).
    ///
    /// # Errors
    ///
    /// Refuses a nonlocal address, invalid displayable or refused registration.
    pub fn connect_with_entry(
        address: &str,
        mapping: InputMapping,
        input: InputSender,
        displayable: i32,
    ) -> Result<Self, ServiceError> {
        validate_entry(address, displayable)?;
        Self::connect_inner(address, mapping, input, Some(displayable))
    }

    fn connect_inner(
        address: &str,
        mapping: InputMapping,
        input: InputSender,
        displayable: Option<i32>,
    ) -> Result<Self, ServiceError> {
        let (stream, entry) = open_connection(address, displayable)?;
        let shared = Arc::new(Mutex::new(Shared {
            writer: Some(stream.try_clone().map_err(|e| failed("feed: socket", e))?),
            entry,
        }));
        let thread_shared = Arc::clone(&shared);
        let address = address.to_owned();
        std::thread::Builder::new()
            .name(String::from("hmi feed"))
            .spawn(move || {
                let mut mapper = KeyPanelMapper::new(mapping);
                let mut stream = Some(stream);
                loop {
                    if let Some(connected) = stream.take() {
                        let entry = lock(&thread_shared)
                            .entry
                            .as_ref()
                            .map(TcpStream::try_clone)
                            .transpose();
                        match entry {
                            Ok(mut entry) => {
                                read_feed_live(connected, &mut mapper, &input, entry.as_mut());
                            }
                            Err(error) => {
                                log(format_args!("entry: socket monitoring failed: {error}"));
                            }
                        }
                        input.vehicle(aa_session::ev::VehicleUpdate::Disconnected);
                        {
                            let mut shared = lock(&thread_shared);
                            shared.writer = None;
                            shared.entry = None;
                        }
                        log(format_args!("feed: connection ended; connecting again"));
                    }
                    std::thread::sleep(RECONNECT_AFTER);
                    if let Ok((connected, entry)) = open_connection(&address, displayable) {
                        let mut shared = lock(&thread_shared);
                        if let Ok(writer) = connected.try_clone() {
                            shared.writer = Some(writer);
                            shared.entry = entry;
                            stream = Some(connected);
                        }
                    }
                }
            })
            .map_err(|e| failed("feed: starting the reader thread", e))?;
        Ok(HmiFeed { shared })
    }
}

fn validate_entry(address: &str, displayable: i32) -> Result<SocketAddr, ServiceError> {
    let endpoint: SocketAddr = address
        .parse()
        .map_err(|e| failed("entry: a numeric local HMI address is required", e))?;
    if endpoint.ip() != std::net::Ipv4Addr::LOCALHOST || !(64..=99).contains(&displayable) {
        return Err(ServiceError(String::from(
            "entry: requires 127.0.0.1 and the actual displayable in 64..=99",
        )));
    }
    Ok(endpoint)
}

fn register_entry(address: &str, displayable: i32) -> Result<TcpStream, ServiceError> {
    let endpoint = validate_entry(address, displayable)?;
    let mut socket = TcpStream::connect_timeout(&endpoint, Duration::from_secs(2))
        .map_err(|e| failed("entry: connecting", e))?;
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| failed("entry: reply timeout", e))?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| failed("entry: request timeout", e))?;
    send_command(
        &mut socket,
        &format!("app register 1 android-auto {displayable} 800 480"),
    )
    .map_err(|e| failed("entry: sending registration", e))?;
    registration_reply(&mut socket, Duration::from_secs(2))?;
    log(format_args!(
        "entry: Android Auto registered on displayable {displayable}"
    ));
    Ok(socket)
}

// The normal Publisher acceptor can send its connection log before the
// registration command switches this socket to a private stream. Accept
// only that feed prefix before the exact acknowledgement, under one bound.
fn registration_reply(socket: &mut TcpStream, budget: Duration) -> Result<(), ServiceError> {
    let deadline = Instant::now() + budget;
    let mut line = Vec::new();
    for _ in 0..4096 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ServiceError(String::from(
                "entry: registration reply deadline",
            )));
        }
        socket
            .set_read_timeout(Some(remaining))
            .map_err(|e| failed("entry: reply timeout", e))?;
        let mut byte = [0];
        if socket
            .read(&mut byte)
            .map_err(|e| failed("entry: reading registration", e))?
            == 0
        {
            return Err(ServiceError(String::from(
                "entry: incomplete registration reply",
            )));
        }
        line.push(byte[0]);
        if line.len() > 1024 {
            break;
        }
        if byte[0] == b'\n' {
            if line == b"ok app registered 1\n" {
                return Ok(());
            }
            if !line.starts_with(b"lsd-extender ") {
                return Err(ServiceError(format!(
                    "entry: HMI refused native-app registration: {:?}",
                    String::from_utf8_lossy(&line)
                )));
            }
            line.clear();
        }
    }
    Err(ServiceError(String::from(
        "entry: registration reply exceeds limit",
    )))
}

fn open_connection(
    address: &str,
    displayable: Option<i32>,
) -> Result<(TcpStream, Option<TcpStream>), ServiceError> {
    let stream = open(address)?;
    let entry = displayable
        .map(|id| register_entry(address, id))
        .transpose()?;
    Ok((stream, entry))
}

/// Connect and ask for the input lines only.
fn open(address: &str) -> Result<TcpStream, ServiceError> {
    let mut stream = TcpStream::connect(address)
        .map_err(|e| failed(&format!("feed: connecting to {address}"), e))?;
    stream.set_nodelay(true).ok();
    send_command(&mut stream, "filter touch:,keys:,menu:,vehicle:")
        .map_err(|e| failed("feed: sending the filter", e))?;
    log(format_args!("feed: connected to {address}"));
    Ok(stream)
}

/// Read lines until the connection ends, pushing each mapped event.
#[cfg(test)]
fn read_feed(stream: TcpStream, mapper: &mut KeyPanelMapper, input: &InputSender) {
    read_feed_live(stream, mapper, input, None);
}

fn read_feed_live(
    stream: TcpStream,
    mapper: &mut KeyPanelMapper,
    input: &InputSender,
    mut entry: Option<&mut TcpStream>,
) {
    if let Some(socket) = entry.as_mut() {
        if socket.set_nonblocking(true).is_err()
            || stream
                .set_read_timeout(Some(Duration::from_millis(250)))
                .is_err()
        {
            return;
        }
    }
    let mut reader = BufReader::new(stream);
    let mut partial = String::new();
    let mut logged = 0u32;
    loop {
        // Registration has its own connection. Losing it must retire and
        // reconnect passive input too, even while that feed remains idle.
        if let Some(socket) = entry.as_mut() {
            let mut discard = [0u8; 512];
            match socket.read(&mut discard) {
                Ok(0) => return,
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return,
            }
        }
        match reader.read_line(&mut partial) {
            Ok(0) => return,
            Ok(_) if !partial.ends_with('\n') => continue,
            Ok(_) => {}
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue
            }
            Err(_) => return,
        }
        let line = std::mem::take(&mut partial);
        if line.starts_with("err guidance") {
            log(format_args!("feed: {line}"));
        }
        if let Some(update) = vehicle_line(&line) {
            input.vehicle(update);
            continue;
        }
        if is_menu_entry(&line) {
            // Rare and the user's own action: every one is logged. With no
            // phone session, or with Android Auto already on the screen, the
            // receiver has nothing to do for it.
            log(format_args!("feed: {line} -> show Android Auto"));
            input.send(InputEvent::ShowProjection);
            continue;
        }
        let Some(event) = parse_line(&line) else {
            continue;
        };
        // The first samples are logged in full: on the first run on a unit
        // they show the coordinate range and the codes that really arrive.
        if logged < 40 {
            logged += 1;
            log(format_args!("feed: {line}"));
        }
        for mapped in mapper.map(&event) {
            input.send(mapped);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn entry_registration_uses_the_existing_exact_protocol_and_releases_on_drop() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut input = BufReader::new(socket.try_clone().unwrap());
            let mut request = String::new();
            input.read_line(&mut request).unwrap();
            assert_eq!(request, "app register 1 android-auto 64 800 480\n");
            socket.write_all(b"ok app registered 1\n").unwrap();
            request.clear();
            assert_eq!(input.read_line(&mut request).unwrap(), 0);
        });
        let entry = register_entry(&address, 64).unwrap();
        drop(entry);
        server.join().unwrap();
    }

    #[test]
    fn entry_refuses_unknown_partial_or_overlong_registration_replies() {
        for reply in [
            b"err HMI native app host not ready\n".to_vec(),
            b"lsd-extender publish: client connected\nerr refused\n".to_vec(),
            b"unrecognised feed\nok app registered 1\n".to_vec(),
            [b"lsd-extender ".as_slice(), &[b'x'; 1024], b"\n"].concat(),
            b"lsd-extender preface\n".repeat(220),
            b"ok app registered 2\n".to_vec(),
            b"ok app registered 1 extra\n".to_vec(),
            b"ok app registered 1".to_vec(),
            vec![b'x'; 128],
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(socket.try_clone().unwrap())
                    .read_line(&mut request)
                    .unwrap();
                socket.write_all(&reply).unwrap();
            });
            assert!(register_entry(&address, 64).is_err());
            server.join().unwrap();
        }
        for (address, displayable) in [
            ("192.0.2.1:5310", 64),
            ("[::1]:5310", 64),
            ("127.0.0.1:5310", 56),
            ("127.0.0.1:5310", 100),
        ] {
            assert!(validate_entry(address, displayable).is_err());
        }
    }

    #[test]
    fn registration_preface_cannot_extend_the_absolute_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..20 {
                if peer.write_all(b"lsd-extender connecting\n").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = Instant::now();
        assert!(registration_reply(&mut client, Duration::from_millis(100)).is_err());
        assert!(started.elapsed() < Duration::from_millis(300));
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn entry_loss_retires_an_idle_but_still_connected_passive_feed() {
        let feed_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let entry_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let feed = TcpStream::connect(feed_listener.local_addr().unwrap()).unwrap();
        let (_passive_peer, _) = feed_listener.accept().unwrap();
        let mut entry = TcpStream::connect(entry_listener.local_addr().unwrap()).unwrap();
        let (mut entry_peer, _) = entry_listener.accept().unwrap();
        let peer = std::thread::spawn(move || {
            entry_peer.write_all(b"app focus 1 0 800 480 1\n").unwrap();
            std::thread::sleep(Duration::from_millis(100));
            // The ordinary feed stays open; only registration disappears.
            drop(entry_peer);
        });
        let (sender, _queue) = aa_session::input_queue(|| {});
        let begin = std::time::Instant::now();
        read_feed_live(
            feed,
            &mut KeyPanelMapper::new(InputMapping::default()),
            &sender,
            Some(&mut entry),
        );
        assert!(begin.elapsed() < Duration::from_secs(2));
        peer.join().unwrap();
    }

    #[test]
    fn entry_monitor_preserves_partial_input_across_timeouts() {
        let feed_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let entry_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let feed = TcpStream::connect(feed_listener.local_addr().unwrap()).unwrap();
        let (mut passive_peer, _) = feed_listener.accept().unwrap();
        let mut entry = TcpStream::connect(entry_listener.local_addr().unwrap()).unwrap();
        let (_entry_peer, _) = entry_listener.accept().unwrap();
        let peer = std::thread::spawn(move || {
            passive_peer
                .write_all(b"lsd-extender menu: item=mir")
                .unwrap();
            std::thread::sleep(Duration::from_millis(600));
            passive_peer.write_all(b"rorlink event=3437\n").unwrap();
        });
        let (sender, queue) = aa_session::input_queue(|| {});
        let _active = queue.activate();
        read_feed_live(
            feed,
            &mut KeyPanelMapper::new(InputMapping::default()),
            &sender,
            Some(&mut entry),
        );
        assert_eq!(queue.next().unwrap().1, InputEvent::ShowProjection);
        peer.join().unwrap();
    }

    #[test]
    fn native_entry_registration_does_not_replace_the_passive_input_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut feed, _) = listener.accept().unwrap();
            feed.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut filter = String::new();
            BufReader::new(feed.try_clone().unwrap())
                .read_line(&mut filter)
                .unwrap();
            assert_eq!(filter, "filter touch:,keys:,menu:,vehicle:\n");
            let (mut entry, _) = listener.accept().unwrap();
            entry
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = String::new();
            BufReader::new(entry.try_clone().unwrap())
                .read_line(&mut request)
                .unwrap();
            assert_eq!(request, "app register 1 android-auto 72 800 480\n");
            entry
                .write_all(
                    b"lsd-extender publish: client 127.0.0.1 connected (2)\n\
                              ok app registered 1\n",
                )
                .unwrap();
            feed.write_all(b"lsd-extender menu: item=mirrorlink event=3437\n")
                .unwrap();
        });
        let (feed, entry) = open_connection(&address, Some(72)).unwrap();
        assert!(entry.is_some());
        let (sender, queue) = aa_session::input_queue(|| {});
        let _active = queue.activate();
        read_feed(
            feed,
            &mut KeyPanelMapper::new(InputMapping::default()),
            &sender,
        );
        assert_eq!(queue.next().unwrap().1, InputEvent::ShowProjection);
        server.join().unwrap();
    }

    #[test]
    fn touch_key_and_encoder_lines_parse_and_other_lines_do_not() {
        let touch = parse_line(
            "lsd-extender touch: g=4 f=0 x=640 y=320 p1=0 p2=0 t=1234567 kbd=13 (press)",
        );
        assert_eq!(
            touch,
            Some(KeyPanelEvent::Gesture {
                keyboard_id: 13,
                gesture_id: 4,
                x: 640,
                y: 320,
                par1: 0,
                par2: 0,
                par3: 0,
                validity: VALID,
            })
        );
        assert_eq!(
            parse_line("lsd-extender keys: kbd=1 key=16 state=1 (press)"),
            Some(KeyPanelEvent::Key {
                keyboard_id: 1,
                key_id: 16,
                state: 1,
                validity: VALID,
            })
        );
        assert_eq!(
            parse_line("lsd-extender keys: encoder kbd=1 key=16 inc=-2"),
            Some(KeyPanelEvent::Encoder {
                keyboard_id: 1,
                key_id: 16,
                increment: -2,
                validity: VALID,
            })
        );
        assert_eq!(parse_line("lsd-extender features: core touch"), None);
        assert_eq!(
            parse_line("lsd-extender touch: x=1 y=2"),
            None,
            "no gesture code"
        );
        assert_eq!(parse_line(""), None);
    }

    /// A stand-in feed: checks the filter command, sends a press and a
    /// release, and reports the commands it received afterwards.
    #[test]
    fn events_reach_the_input_queue_and_the_client_sends_only_the_filter() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
            let filter = lines.next().unwrap().unwrap();
            socket
                .write_all(
                    b"lsd-extender hello\n\
                      lsd-extender touch: g=4 f=0 x=100 y=200 p1=0 p2=0 t=1 kbd=13 (press)\n\
                      lsd-extender touch: g=3 f=0 x=110 y=210 p1=0 p2=0 t=2 kbd=13 (release)\n\
                      lsd-extender keys: kbd=1 key=78 state=1 (press)\n\
                      lsd-extender keys: kbd=1 key=78 state=0 (release)\n\
                      lsd-extender menu: item=mirrorlink event=3437 t=3\n",
                )
                .unwrap();
            socket
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let next = lines.next();
            assert!(
                matches!(&next, Some(Err(e)) if matches!(e.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::TimedOut)),
                "the client sent a second command: {next:?}"
            );
            filter
        });

        let (sender, queue) = aa_session::input_queue(|| {});
        let _active = queue.activate();
        let _feed = HmiFeed::connect(&address, InputMapping::default(), sender).unwrap();
        let filter = server.join().unwrap();
        assert_eq!(filter, "filter touch:,keys:,menu:,vehicle:");

        // Down, the move to the release position, up; then the unit's MENU
        // key (the screen goes back to the HMI, once, at the press) and the
        // main-menu entry (Android Auto is shown again).
        let mut got = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while got.len() < 5 && std::time::Instant::now() < deadline {
            match queue.next() {
                Some((_, event)) => got.push(event),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(got.len(), 5, "{got:?}");
        assert_eq!(
            got[3..],
            [InputEvent::HideProjection, InputEvent::ShowProjection]
        );
    }

    #[test]
    fn the_menu_entry_line_is_recognised_by_its_word_and_item() {
        assert!(is_menu_entry(
            "lsd-extender menu: item=mirrorlink event=3437"
        ));
        assert!(is_menu_entry(
            "[12.345] lsd-extender menu: item=mirrorlink event=3437 t=99"
        ));
        assert!(!is_menu_entry("lsd-extender menu: item=radio event=3432"));
        assert!(!is_menu_entry(
            "lsd-extender touch: g=4 x=1 y=2 (item=mirrorlink)"
        ));
        assert_eq!(
            parse_line("lsd-extender menu: item=mirrorlink event=3437"),
            None
        );
    }

    /// A test with the extension for this unit on a JVM (`tests/mhig-feed` in
    /// lsd-extender, `KeyPanelFeedTest serve`). It sends a touch, a held key, a
    /// knob step and a key that is not forwarded once a second. Run it with
    /// `AA_TEST_FEED=<address>` and `--ignored`.
    #[test]
    #[ignore = "needs lsd-extender's MHIG bundle serving its feed; set AA_TEST_FEED"]
    fn against_the_real_feed_of_the_units_hmi_extension() {
        use aa_session::input::key as aa_key;
        use aa_session::{InputEvent, TouchAction};

        let address = std::env::var("AA_TEST_FEED").expect("AA_TEST_FEED=<address of the feed>");
        let (sender, queue) = aa_session::input_queue(|| {});
        let _active = queue.activate();
        let _feed = HmiFeed::connect(&address, InputMapping::default(), sender).unwrap();

        let collect = |for_how_long: Duration| {
            let mut got = Vec::new();
            let deadline = std::time::Instant::now() + for_how_long;
            while std::time::Instant::now() < deadline {
                match queue.next() {
                    Some((_, event)) => got.push(event),
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            got
        };
        let has = |events: &[InputEvent]| {
            let down = events.iter().any(|e| {
                matches!(
                    e,
                    InputEvent::Touch {
                        action: TouchAction::Down,
                        ..
                    }
                )
            });
            let up = events.iter().any(|e| {
                matches!(
                    e,
                    InputEvent::Touch {
                        action: TouchAction::Up,
                        ..
                    }
                )
            });
            let select = events.iter().any(|e| {
                matches!(e, InputEvent::Key { keycode, pressed: true } if *keycode == aa_key::DPAD_CENTER)
            });
            let rotary = events
                .iter()
                .any(|e| matches!(e, InputEvent::Rotary { delta: 1 }));
            // Key 78 (the unit's MENU) is never forwarded as a key.
            let other_key = events.iter().any(
                |e| matches!(e, InputEvent::Key { keycode, .. } if *keycode != aa_key::DPAD_CENTER),
            );
            (down, up, select, rotary, other_key)
        };
        // Key 78 gives the screen back to the HMI; the main-menu entry
        // (fired by the JVM once a round) shows Android Auto again.
        let leaves_and_returns = |events: &[InputEvent]| {
            (
                events.contains(&InputEvent::HideProjection),
                events.contains(&InputEvent::ShowProjection),
            )
        };

        let events = collect(Duration::from_secs(3));
        assert_eq!(has(&events), (true, true, true, true, false), "{events:?}");
        assert_eq!(leaves_and_returns(&events), (true, true), "{events:?}");
    }
}
