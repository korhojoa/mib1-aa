//! The Android Auto USB/AOA transport.
//!
//! [`UsbAoaStream`] is a [`Read`] + [`Write`] over the Android Auto accessory's
//! two bulk endpoints, so it drops in behind `aa_transport::FramedConn` exactly
//! like the TCP backend: reads pull from bulk IN (phone -> head unit), writes
//! push to bulk OUT (head unit -> phone).
//!
//! Two entry points open the same stream:
//!
//! * [`UsbAoaStream::open`] connects for the AOAP ident (18D1:2D00) and waits
//!   for a device that is already in accessory mode. The bench `devu-vaa`
//!   device presents that directly, so this is the bench path.
//! * [`UsbAoaStream::open_phone`] connects wildcard, finds a real phone in
//!   normal mode, drives the AOA control-request switch (51/52/53) so the
//!   phone re-enumerates as 18D1:2Dxx, then opens its bulk pipes. This is the
//!   real-hardware path on the unit's own `io-usb`.
//!
//! On a non-QNX host `qnx-usbdi` is stubs, so both openers return an error
//! there; the crate still compiles, which keeps the workspace gate green.

#[cfg(target_os = "nto")]
mod shared;

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use qnx_usbdi::{BulkIn, BulkOut, Device, Event, Host, Ident, Instance};

/// Milliseconds on the clock the transport stamps its own log lines with.
/// The binary hands this to the session so both logs share one origin.
pub use qnx_usbdi::clock::now_ms as clock_ms;
/// Install the receiver's native diagnostic backend before USB workers start.
pub use qnx_usbdi::clock::set_log_sink;
/// Stop the receiver through the same flag as its USB waits.
pub use qnx_usbdi::stop;

/// Google's vendor id, shared by every Android device in accessory mode.
pub const AA_VENDOR: u16 = 0x18d1;

/// The product id of a device already in Android Auto accessory mode.
pub const AA_ACCESSORY_PID: u32 = 0x2d00;

/// URBs queued per pipe.
const SLOTS: usize = 4;

/// Bytes per slot: comfortably over one 16 KiB AA frame plus its header.
const SLOT_BYTES: usize = 32 * 1024;

/// How long the phone has to come back on the bus after it was asked to
/// re-enumerate (`SET_CONFIGURATION` on a leftover accessory, or the AOA
/// start). When the bound passes the open fails and the caller starts over.
///
/// Measured on an SM-G991B, from the re-issued
/// `SET_CONFIGURATION` to the removal that starts the re-enumeration: 0.05
/// to 4.3 s in the 9 cases where the earlier session had been closed with
/// BYEBYE; 9.7 and 19.9 s when the earlier receiver had been
/// killed in mid-session; and once nothing within 90 s, after a session
/// whose first write the phone had not taken. Inferred from those numbers,
/// not read from the phone: the phone leaves accessory mode only once its
/// Android Auto has let go of the accessory, which takes longer while it
/// still believes in a session.
const REENUMERATION_BOUND: Duration = Duration::from_secs(30);

/// Overall bound for one logical bulk read or write, in milliseconds.
const IO_TIMEOUT_MS: u32 = 30_000;

/// How long one attempt of the first bulk OUT write waits before the retry
/// loop checks the overall deadline again.
const READ_SLICE_MS: u32 = 500;

/// How long to wait after an accessory re-enumerates before the first bulk
/// transfer. Kept short: the phone's Android Auto binds to the accessory a
/// moment after it re-appears, and a transfer sent before then is answered
/// with `DEV_NOANSWER`, which the first-write/read retry loops absorb.
const ACCESSORY_SETTLE_MS: u64 = 250;

/// How long to wait after an accepted AOA switch before looking again. Right
/// after a power-cycle the phone can re-enumerate in normal mode (Android not
/// ready) rather than accessory mode; the switch is retried until it sticks,
/// and this gap keeps the retries from spinning while it re-enumerates.
const SWITCH_GAP_MS: u64 = 1_500;

/// Timeout for one AOA control request, in milliseconds.
const CONTROL_TIMEOUT_MS: u32 = 1_000;

/// `bmRequestType` for an AOA vendor request (`USB_TYPE_VENDOR` |
/// `USB_RECIPIENT_DEVICE`). The direction bit comes from `dir_in`, so the
/// same value serves `control_in` and `control_out`.
const AOA_VENDOR_RTYPE: u8 = 0x40;

/// AOA `GET_PROTOCOL` (device -> host): returns the supported AOA version.
const AOA_GET_PROTOCOL: u8 = 51;

/// AOA `SEND_STRING` (host -> device): one identification string, selected by
/// `wIndex`.
const AOA_SEND_STRING: u8 = 52;

/// AOA `START_ACCESSORY` (host -> device): re-enumerate in accessory mode.
const AOA_START: u8 = 53;

/// AOA identification strings, in `(wIndex, value)` order, matching aasdk's
/// `AccessoryModeQueryFactory`. The phone re-enumerates as Android Auto when
/// the model string is "Android Auto".
const AOA_STRINGS: [(u16, &str); 6] = [
    (0, "Android"),      // MANUFACTURER
    (1, "Android Auto"), // MODEL
    (2, "Android Auto"), // DESCRIPTION
    (3, "1.0"),          // VERSION (aa-proxy-rs uses 1.0)
    (4, ""),             // URI    (empty, as aa-proxy-rs sends it)
    (5, ""), // SERIAL (empty; a custom id makes the phone see a different, untrusted accessory)
];

/// Vendor ids that are never a phone to switch: the SMSC hub / ECM bridge on
/// the bench board and the Linux/QNXBench USB gadget.
const SKIP_VENDORS: [u16; 2] = [0x0424, 0x1d6b];

/// `bDeviceClass` for a USB hub.
const CLASS_HUB: u8 = 0x09;

// Takes the error by value because `map_err` hands it ownership; it is only
// read to render the message.
#[allow(clippy::needless_pass_by_value)]
fn to_io(e: qnx_usbdi::Error) -> io::Error {
    io::Error::other(e.to_string())
}

fn not_found(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, msg)
}

/// True for `USBD_STATUS_CMP_ERR` (`0x0200_0000`) carrying the USB-level code
/// `USBD_STATUS_DEV_NOANSWER` (`0x05`). On the accessory IN pipe this means the
/// phone has not queued its next message yet and the controller reported
/// no-answer rather than NAK-waiting, so the read is retried, not failed.
fn is_dev_noanswer(status: u32) -> bool {
    status & 0xFF00_0000 == 0x0200_0000 && status & 0x0000_00FF == 0x05
}

/// True for a URB that ended because its own time bound passed
/// (`USBD_STATUS_TIMEOUT`, `0x0400_0000`) or because this side then took it
/// back (`USBD_STATUS_ABORTED`, `0x0800_0000`), with or without the
/// completed-with-error bit. On the first bulk OUT after the accessory
/// appears this is taken to mean that the phone has not opened the pipe for
/// reading yet (it answers OUT with NAK until its Android Auto has started),
/// so the first write is tried again. Seen once, on an SM-G991B
/// whose previous session was about an hour old: the write URB ended with
/// status `0x0600_0000` after its 500 ms; the same phone, used a minute
/// before, took the same write at once in six runs. The cause is inferred
/// from that, not observed on the phone.
fn is_urb_timeout(status: u32) -> bool {
    status & 0x0C00_0000 != 0
}

/// Collect every insertion io-usb reports within `timeout_ms`. At connect
/// io-usb replays the devices already present as insertions, so one call after
/// connect returns the current bus; after a switch it returns the
/// re-enumerated device.
fn drain_insertions(host: &Host, timeout_ms: u32) -> Vec<Instance> {
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    let mut found = Vec::new();
    loop {
        // Blocks until io-usb reports something or the deadline passes.
        let left = deadline.saturating_duration_since(Instant::now());
        for event in host.next_events(Some(left)) {
            if let Event::Inserted(inst) = event {
                found.push(inst);
            }
        }
        if !found.is_empty() || Instant::now() >= deadline {
            return found;
        }
    }
}

/// Attach `inst` and build a bulk stream from its first bulk IN/OUT pair.
fn bulk_from(host: Host, dev: Device) -> io::Result<UsbAoaStream> {
    // Only set the configuration if io-usb did not already enumerate the
    // device on it. Re-issuing SET_CONFIGURATION on a device that is already
    // configured resets it, which tears down a phone's active Android Auto
    // accessory session and makes it re-enumerate.
    if dev.instance().config() != 1 {
        dev.select_config(1).map_err(to_io)?;
    }
    dev.select_interface(0, 0).map_err(to_io)?;

    let endpoints = dev.endpoints(0, 0).map_err(to_io)?;
    let ep_in = endpoints
        .iter()
        .copied()
        .find(|e| e.is_bulk() && e.is_in())
        .ok_or_else(|| not_found("no bulk IN endpoint"))?;
    let ep_out = endpoints
        .iter()
        .copied()
        .find(|e| e.is_bulk() && e.is_out())
        .ok_or_else(|| not_found("no bulk OUT endpoint"))?;

    let bulk_in = dev.open_bulk_in(ep_in, SLOTS, SLOT_BYTES).map_err(to_io)?;
    let bulk_out = dev
        .open_bulk_out(ep_out, SLOTS, SLOT_BYTES)
        .map_err(to_io)?;
    Ok(UsbAoaStream {
        bulk_in,
        bulk_out,
        primed: false,
        io_timeout_ms: IO_TIMEOUT_MS,
        read_timeout_ms: IO_TIMEOUT_MS,
        transfer: vec![0; SLOT_BYTES],
        transfer_len: 0,
        transfer_pos: 0,
        _dev: dev,
        _host: host,
    })
}

/// Wait, bounded by `timeout_ms`, for a device whose descriptor vendor is
/// [`AA_VENDOR`] (Android Auto accessory mode), and return it attached.
fn await_accessory(host: &Host, timeout_ms: u32) -> io::Result<Device> {
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let left_ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX);
        for inst in drain_insertions(host, left_ms) {
            // Interface 0 is the AOA accessory interface; io-usb also fires an
            // insertion for the ADB interface (1) of an 18D1:2D01 device.
            if inst.iface() != 0 {
                continue;
            }
            if let Ok(dev) = host.attach(&inst) {
                if dev.descriptor().vendor == AA_VENDOR {
                    return Ok(dev);
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(not_found("no Android Auto accessory (18D1:2Dxx) appeared"));
        }
    }
}

/// The AOA control requests of a device.
trait AoaControl {
    fn aoa_in(&self, request: u8, data: &mut [u8]) -> qnx_usbdi::Result<usize>;
    fn aoa_out(&self, request: u8, index: u16, data: &[u8]) -> qnx_usbdi::Result<()>;
}
impl AoaControl for Device {
    fn aoa_in(&self, request: u8, data: &mut [u8]) -> qnx_usbdi::Result<usize> {
        self.control_in(request, AOA_VENDOR_RTYPE, 0, 0, data, CONTROL_TIMEOUT_MS)
    }
    fn aoa_out(&self, request: u8, index: u16, data: &[u8]) -> qnx_usbdi::Result<()> {
        self.control_out(
            request,
            AOA_VENDOR_RTYPE,
            0,
            index,
            data,
            CONTROL_TIMEOUT_MS,
        )
    }
}
#[cfg(target_os = "nto")]
impl AoaControl for shared::SharedControl {
    fn aoa_in(&self, request: u8, data: &mut [u8]) -> qnx_usbdi::Result<usize> {
        self.control(
            request,
            AOA_VENDOR_RTYPE,
            (0, 0),
            data,
            true,
            CONTROL_TIMEOUT_MS,
        )
    }
    fn aoa_out(&self, request: u8, index: u16, data: &[u8]) -> qnx_usbdi::Result<()> {
        self.control(
            request,
            AOA_VENDOR_RTYPE,
            (0, index),
            &mut data.to_vec(),
            false,
            CONTROL_TIMEOUT_MS,
        )
        .map(|_| ())
    }
}

/// Whether `dev` answers AOA `GET_PROTOCOL` with a non-zero version. A real
/// Android phone does, in normal mode and in accessory mode alike.
fn speaks_aoa(dev: &impl AoaControl) -> bool {
    let mut ver = [0u8; 2];
    let got = dev.aoa_in(AOA_GET_PROTOCOL, &mut ver);
    matches!(got, Ok(n) if n >= 2) && u16::from_le_bytes(ver) != 0
}

/// Switch a busy normal-mode phone using shared EP0, leaving its current
/// interface owner attached until the phone re-enumerates. Never opens bulk pipes.
///
/// # Errors
/// Returns an I/O error if shared attachment or an accepted AOA switch fails.
#[cfg(target_os = "nto")]
pub fn switch_busy_phone(path: Option<&str>, instance: &Instance) -> io::Result<bool> {
    let dev = shared::SharedControl::open(path, instance).map_err(to_io)?;
    let desc = dev.descriptor();
    if SKIP_VENDORS.contains(&desc.vendor) || desc.class == CLASS_HUB || desc.vendor == AA_VENDOR {
        return Ok(false);
    }
    qnx_usbdi::clock::log(format_args!(
        "aa-usb: {:04x}:{:04x} interface is busy; trying AOA on shared EP0 without releasing its owner",
        desc.vendor, desc.product
    ));
    aoa_switch(&dev)
}
#[cfg(not(target_os = "nto"))]
fn switch_busy_phone(_path: Option<&str>, _instance: &Instance) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "shared USB control requires QNX",
    ))
}

/// Drive the AOA accessory-mode switch on `dev`: read the protocol version,
/// send the identification strings, and request START. Returns `true` when the
/// device accepted the switch (so it will re-enumerate in accessory mode).
///
/// A device that is not AOA-capable fails `GET_PROTOCOL` or reports version 0;
/// that is reported as `Ok(false)`, not an error, so the caller moves on.
fn aoa_switch(dev: &impl AoaControl) -> io::Result<bool> {
    if !speaks_aoa(dev) {
        return Ok(false);
    }
    for (index, value) in AOA_STRINGS {
        let mut data = value.as_bytes().to_vec();
        data.push(0); // AOA strings are NUL-terminated.
        dev.aoa_out(AOA_SEND_STRING, index, &data).map_err(to_io)?;
    }
    dev.aoa_out(AOA_START, 0, &[]).map_err(to_io)?;
    Ok(true)
}

/// A bidirectional bulk stream to an Android Auto accessory.
pub struct UsbAoaStream {
    bulk_in: BulkIn,
    bulk_out: BulkOut,
    // False until the first OUT write has completed. The phone's Android Auto
    // can take a moment after the accessory re-enumerates to open the pipe for
    // reading; until it does, an OUT write completes `DEV_NOANSWER`. The first
    // write therefore drains synchronously and retries over that window; once
    // it lands, the phone is reading and later writes stay async for
    // throughput.
    primed: bool,
    // Deadline of one write, in ms. Not lowered with the read deadline: a
    // bulk OUT can legitimately wait tens of milliseconds while the phone is
    // busy sending, and a write that times out ends the session.
    io_timeout_ms: u32,
    // Deadline of one read, in ms (default `IO_TIMEOUT_MS`). Lowered during
    // projection to the session's poll tick, where a timed-out read only
    // means "nothing from the phone right now".
    read_timeout_ms: u32,
    // The bulk IN transfer being handed out. `BulkIn::read` delivers one whole
    // completed transfer per call and DROPS what does not fit the buffer it is
    // given, so a transfer is always taken into this slot-sized buffer first
    // and `Read::read` serves the caller from it across as many calls as the
    // caller's buffer needs. (Reading a transfer straight into a smaller
    // caller buffer lost the tail of every transfer above that size: the
    // session ran until the first video frame over 8 KiB and then failed
    // record authentication.)
    transfer: Vec<u8>,
    transfer_len: usize,
    transfer_pos: usize,
    // The device and host outlive the pipes: fields drop in declaration order,
    // so the pipes (abort + close) go before the device (detach) and the host
    // (disconnect), which is the libusbdi teardown order.
    _dev: Device,
    _host: Host,
}

impl UsbAoaStream {
    /// Connect to io-usb at `mountpoint` (default when `None`), wait up to
    /// `connect_timeout_ms` for a device already in AOAP accessory mode
    /// (18D1:2Dxx), attach, and open its bulk IN and OUT pipes. This is the
    /// bench path: `devu-vaa` presents an accessory-mode device directly.
    ///
    /// # Errors
    ///
    /// Returns an [`io::Error`] if the connection, enumeration, attach, config
    /// or interface selection, endpoint search, or pipe open fails, or on a
    /// non-QNX host where libusbdi is unavailable.
    pub fn open(mountpoint: Option<&str>, connect_timeout_ms: u32) -> io::Result<Self> {
        let ident = Ident {
            vendor: u32::from(AA_VENDOR),
            device: AA_ACCESSORY_PID,
            ..Ident::default()
        };
        let host = Host::connect(mountpoint, ident).map_err(to_io)?;
        let dev = await_accessory(&host, connect_timeout_ms)?;
        bulk_from(host, dev)
    }

    /// Connect to io-usb at `mountpoint` wildcard, find a real phone in normal
    /// mode, switch it into Android Auto accessory mode over the AOA control
    /// requests, wait for it to re-enumerate, and open its bulk pipes. This is
    /// the real-hardware path. `connect_timeout_ms` bounds both the search for
    /// the phone and the wait for the accessory-mode re-enumeration (which can
    /// include the user approving Android Auto on the phone).
    ///
    /// # Errors
    ///
    /// Returns an [`io::Error`] if no AOA-capable phone is found, the switch
    /// fails, the device does not re-enumerate, or the pipe open fails, or on
    /// a non-QNX host where libusbdi is unavailable.
    pub fn open_phone(mountpoint: Option<&str>, connect_timeout_ms: u32) -> io::Result<Self> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(connect_timeout_ms));
        Self::open_phone_until(mountpoint, Some(deadline))
    }

    /// As [`UsbAoaStream::open_phone`], with no bound: it returns when a
    /// phone has been plugged in, switched and opened, however long that
    /// takes. The wait is a sleep in the kernel until io-usb reports a
    /// device; nothing is polled. For a receiver that stays up between
    /// phone sessions.
    ///
    /// # Errors
    ///
    /// Returns an [`io::Error`] if the connection to io-usb, the switch or
    /// the pipe open fails, or on a non-QNX host where libusbdi is
    /// unavailable.
    pub fn wait_for_phone(mountpoint: Option<&str>) -> io::Result<Self> {
        Self::open_phone_until(mountpoint, None)
    }

    fn open_phone_until(mountpoint: Option<&str>, deadline: Option<Instant>) -> io::Result<Self> {
        let host = Host::connect(mountpoint, Ident::default()).map_err(to_io)?;

        // Keep sweeping until an accessory appears or the deadline passes. io-usb
        // replays current devices as insertions at connect and fires one per
        // interface; only interface 0 is the AOA accessory interface (and, in
        // normal mode, the one the switch is driven on). The switch is retried:
        // right after a power-cycle the phone can re-enumerate in normal mode
        // (Android not ready) instead of accessory, and must be switched again.
        // True once this process has asked a device to start accessory mode.
        // An accessory seen before that was left by an earlier session: the
        // phone keeps the 18D1:2D00 identity after the session ends, but its
        // Android Auto no longer reads the pipe, so a bulk OUT to it never
        // completes (URB status 0x06000000 on the first write). Sending the
        // AOA start to it again changes nothing (verified on an SM-G991B: it
        // accepts the request and does not re-enumerate). Re-issuing
        // SET_CONFIGURATION does: Android then leaves accessory mode and the
        // phone re-enumerates under its normal identity, where the sweep
        // below switches it and gets a new accessory session.
        let mut started = false;
        // Set when this process has asked the phone to re-enumerate
        // (SET_CONFIGURATION on a leftover accessory, or the AOA start): the
        // insertion that must follow is expected by this instant. Without it
        // an unbounded wait would sit on a phone that stayed as it was.
        let mut reenumeration_due: Option<Instant> = None;
        loop {
            if stop::requested() {
                return Err(to_io(qnx_usbdi::Error::Interrupted));
            }
            // Blocks until io-usb reports an insertion or a removal (or a
            // bound passes): the phone being plugged in, and its
            // re-enumeration after a switch, both arrive as insertions.
            let until = match (deadline, reenumeration_due) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let left = until.map(|u| u.saturating_duration_since(Instant::now()));
            for event in host.next_events(left) {
                let Event::Inserted(inst) = event else {
                    continue;
                };
                if inst.iface() != 0 {
                    continue;
                }
                let dev = match host.attach(&inst) {
                    Ok(dev) => dev,
                    Err(error) => {
                        qnx_usbdi::clock::log(format_args!(
                            "aa-usb: cannot claim path {} device {} interface {}: {error}",
                            inst.path(),
                            inst.devno(),
                            inst.iface()
                        ));
                        if matches!(error, qnx_usbdi::Error::Errno(16))
                            && switch_busy_phone(mountpoint, &inst)?
                        {
                            started = true;
                            reenumeration_due = Some(Instant::now() + REENUMERATION_BOUND);
                            qnx_usbdi::clock::log(format_args!(
                                "aa-usb: shared EP0 AOA start accepted; waiting for exclusive accessory attachment"
                            ));
                            std::thread::sleep(Duration::from_millis(SWITCH_GAP_MS));
                        }
                        continue;
                    }
                };
                let desc = dev.descriptor();
                if SKIP_VENDORS.contains(&desc.vendor) || desc.class == CLASS_HUB {
                    continue;
                }
                if desc.vendor == AA_VENDOR && started {
                    // The accessory this process started: let the phone's app
                    // bind, then use it.
                    std::thread::sleep(Duration::from_millis(ACCESSORY_SETTLE_MS));
                    return bulk_from(host, dev);
                }
                if desc.vendor == AA_VENDOR {
                    if !speaks_aoa(&dev) {
                        // An accessory that does not answer AOA requests (the
                        // bench virtual device): there is no phone session to
                        // restart, so use it as it is.
                        std::thread::sleep(Duration::from_millis(ACCESSORY_SETTLE_MS));
                        return bulk_from(host, dev);
                    }
                    let rc = dev.select_config(1);
                    qnx_usbdi::clock::log(format_args!(
                        "aa-usb: {:04x}:{:04x} is an accessory from an earlier session; \
                         SET_CONFIGURATION re-issued ({rc:?}) so the phone leaves accessory mode",
                        desc.vendor, desc.product
                    ));
                    drop(dev);
                    reenumeration_due = Some(Instant::now() + REENUMERATION_BOUND);
                    std::thread::sleep(Duration::from_millis(SWITCH_GAP_MS));
                    continue;
                }
                if aoa_switch(&dev)? {
                    // Switched: drop so io-usb can re-enumerate it. If it comes
                    // back in normal mode (Android not ready), a later pass
                    // switches it again.
                    started = true;
                    qnx_usbdi::clock::log(format_args!(
                        "aa-usb: AOA start accepted by {:04x}:{:04x}",
                        desc.vendor, desc.product
                    ));
                    drop(dev);
                    reenumeration_due = Some(Instant::now() + REENUMERATION_BOUND);
                    std::thread::sleep(Duration::from_millis(SWITCH_GAP_MS));
                }
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Err(not_found("no Android Auto accessory appeared after switch"));
            }
            if reenumeration_due.is_some_and(|d| Instant::now() >= d) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the phone was asked to re-enumerate and did not come back on the bus in time",
                ));
            }
        }
    }

    /// Set the deadline of one read (ms). The write deadline is not affected.
    pub fn set_read_timeout_ms(&mut self, ms: u32) {
        self.read_timeout_ms = ms;
    }

    /// Lower the deadline of one bulk OUT write (ms) for the projection phase.
    /// The default 30 s exists for the FIRST write (the phone may not have
    /// opened the accessory pipe for reading yet); after that a bulk OUT that
    /// blocks for seconds means the phone stopped draining, and the session
    /// must learn it in seconds, not 30 (an unresponsive phone left the loop
    /// parked in a ping write for the full window). Only meaningful once the
    /// pipe is primed; the unprimed first-write retry loop keeps the default.
    pub fn set_io_timeout_ms(&mut self, ms: u32) {
        self.io_timeout_ms = ms;
    }

    /// A function another thread calls to end this stream's current read (or,
    /// if none is waiting, its next one) at once: that read returns
    /// [`io::ErrorKind::TimedOut`] before its deadline. Data that has already
    /// arrived is delivered first. This is how the thread that owns the stream
    /// learns, without polling, that something is waiting to be sent.
    pub fn waker(&self) -> impl Fn() + Send + Sync + 'static {
        let waker = self.bulk_in.waker();
        move || waker.wake()
    }
}

impl Read for UsbAoaStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + Duration::from_millis(u64::from(self.read_timeout_ms));
        loop {
            if self.transfer_pos < self.transfer_len {
                let n = buf.len().min(self.transfer_len - self.transfer_pos);
                buf[..n].copy_from_slice(&self.transfer[self.transfer_pos..self.transfer_pos + n]);
                self.transfer_pos += n;
                return Ok(n);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "bulk IN timed out"));
            }
            let wait = u32::try_from(remaining.as_millis()).unwrap_or(u32::MAX);
            match self.bulk_in.read(&mut self.transfer, wait) {
                // A zero-length transfer carries nothing: wait for the next.
                Ok(n) => {
                    self.transfer_len = n;
                    self.transfer_pos = 0;
                }
                // The deadline passed, or a waker ended the wait early (see
                // `waker`): either way nothing arrived, and the caller is
                // told now so it can do what it was woken for.
                Err(qnx_usbdi::Error::Timeout) => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "bulk IN timed out"));
                }
                // The phone had nothing queued on the IN pipe yet; re-arm the
                // disarmed slot and keep waiting for the real response. Other
                // armed slots stay in flight and will catch it meanwhile.
                Err(qnx_usbdi::Error::Status(s)) if is_dev_noanswer(s) => {
                    let _ = self.bulk_in.rearm();
                }
                Err(e) => return Err(to_io(e)),
            }
        }
    }
}

impl Write for UsbAoaStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.primed {
            self.bulk_out
                .write(buf, self.io_timeout_ms)
                .map_err(to_io)?;
            return Ok(buf.len());
        }
        // First write: the phone may not have opened the accessory for reading
        // yet. Submit and drain synchronously, retrying from `buf` on a
        // transient no-answer, and on a URB that ran into its own time bound
        // (`is_urb_timeout`), until the phone is reading or the window closes.
        let deadline = Instant::now() + Duration::from_millis(u64::from(self.io_timeout_ms));
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "bulk OUT timed out",
                ));
            }
            let slice = u32::try_from(remaining.as_millis())
                .unwrap_or(u32::MAX)
                .min(READ_SLICE_MS);
            let sent = self
                .bulk_out
                .write(buf, slice)
                .and_then(|()| self.bulk_out.flush(slice));
            match sent {
                Ok(()) => {
                    self.primed = true;
                    return Ok(buf.len());
                }
                Err(qnx_usbdi::Error::Timeout) => {}
                Err(qnx_usbdi::Error::Status(s)) if is_dev_noanswer(s) || is_urb_timeout(s) => {}
                Err(e) => return Err(to_io(e)),
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        // The unprimed first write drains itself; afterwards this drains the
        // async pipe.
        self.bulk_out.flush(self.io_timeout_ms).map_err(to_io)
    }
}
