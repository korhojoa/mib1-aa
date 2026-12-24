//! What every video path of the receiver shares.
//!
//! * [`Yuv420Frame`]: one decoded picture.
//! * [`H264Decode`]: a decoder, hardware or software: Annex B units in,
//!   pictures out on the caller's thread.
//! * [`FrameOutput`]: where pictures go (a screen).
//! * [`DecodingSink`]: a decoder and an output as an
//!   [`aa_session::MediaSink`].
//! * [`HardwareVideoSink`] and [`FallbackSink`]: the rule "hardware decode
//!   first, software decode if that does not work". The hardware path gets
//!   the stream; if it cannot be used, or shows no picture, the software path
//!   takes over, with the units of the stream so far if the hardware never
//!   showed one, and with a stream restart asked of the phone otherwise.
//!
//! Nothing here knows a particular decoder or screen: `aa-video-ffmpeg`
//! (libavcodec), `aa-video-omx` (the unit's hardware decoder),
//! and `aa-display-mhig` (the unit's screen) implement these interfaces.

use std::fmt;
use std::time::Instant;

use aa_session::{MediaSink, VIDEO_CHANNEL};

/// One decoded picture: three planes, 8 bits per sample, chroma at half
/// width and half height. Each plane's rows are `stride` bytes apart and only
/// the first `width` (or `width / 2`) bytes of a row are picture.
pub struct Yuv420Frame<'a> {
    /// Picture width in pixels.
    pub width: usize,
    /// Picture height in pixels.
    pub height: usize,
    /// The luma plane, `y_stride * height` bytes.
    pub y: &'a [u8],
    /// Bytes from one luma row to the next.
    pub y_stride: usize,
    /// The first chroma plane (Cb), `c_stride * ((height + 1) / 2)` bytes.
    pub u: &'a [u8],
    /// The second chroma plane (Cr), the same size as `u`.
    pub v: &'a [u8],
    /// Bytes from one chroma row to the next (the same for both planes).
    pub c_stride: usize,
}

/// Why a decoder did not take a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeFault {
    /// True when the decoder cannot go on at all (the device is gone, a
    /// component reported an error, a request was not answered): the caller
    /// must stop using it. False when only this unit was rejected and later
    /// units may decode again.
    pub fatal: bool,
    /// What happened, for the log.
    pub message: String,
}

impl DecodeFault {
    /// A fault after which the decoder is of no further use.
    #[must_use]
    pub fn fatal(message: impl Into<String>) -> Self {
        DecodeFault {
            fatal: true,
            message: message.into(),
        }
    }

    /// A fault of one unit; the decoder stays usable.
    #[must_use]
    pub fn unit(message: impl Into<String>) -> Self {
        DecodeFault {
            fatal: false,
            message: message.into(),
        }
    }
}

impl fmt::Display for DecodeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DecodeFault {}

/// An H.264 decoder: Annex B data in, [`Yuv420Frame`]s out.
pub trait H264Decode {
    /// A short name for the log ("libavcodec", "OMX.Nvidia.h264.decode").
    fn name(&self) -> &str;

    /// Take `data` (Annex B: the codec configuration, or one access unit,
    /// exactly as the phone sends them) and call `on_frame`, on the calling
    /// thread, for every picture that is ready. Returns how many that was.
    ///
    /// A decoder that works on another thread or in hardware delivers here
    /// whatever has become ready, which may be the picture of an earlier
    /// unit; it should wait a bounded time for the picture of this unit so
    /// that the last picture of a burst is not held back until the next unit.
    ///
    /// # Errors
    ///
    /// Returns a [`DecodeFault`]: fatal when the decoder cannot go on, not
    /// fatal when only this unit was rejected.
    fn decode(
        &mut self,
        data: &[u8],
        on_frame: &mut dyn FnMut(&Yuv420Frame<'_>),
    ) -> Result<u32, DecodeFault>;
}

/// Opens a decoder: called once at the start, and again for every later
/// stream so that nothing of an old stream is carried into a new one.
pub type OpenDecoder = Box<dyn FnMut() -> Result<Box<dyn H264Decode>, DecodeFault>>;

/// Where decoded pictures go (the display binding).
pub trait FrameOutput {
    /// Show one picture. `timestamp_us` is the phone's presentation time of
    /// the access unit it came from.
    fn frame(&mut self, frame: &Yuv420Frame<'_>, timestamp_us: Option<u64>);

    /// Show the pictures (`true`) or hide them so what is behind shows
    /// (`false`: the phone gave video focus up, the user chose "Exit").
    /// An output with nothing behind it ignores this.
    fn set_shown(&mut self, _shown: bool) {}
}

/// A [`FrameOutput`] that shows nothing: decode only, to measure a decoder
/// in a live session on a machine without a screen.
pub struct NoOutput;

impl FrameOutput for NoOutput {
    fn frame(&mut self, _frame: &Yuv420Frame<'_>, _timestamp_us: Option<u64>) {}
}

/// Running numbers of a [`DecodingSink`].
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct DecodeStats {
    /// Access units given to the decoder.
    pub units: u64,
    /// Pictures that came out.
    pub frames: u64,
    /// Calls the decoder rejected.
    pub errors: u64,
    /// Time spent inside the decoder and the output, in microseconds.
    pub busy_us: u64,
}

/// A [`DecodingSink`] logs its running numbers after this many units (a few
/// seconds into a stream, so a short test run shows them) ...
const STATS_FIRST_UNITS: u64 = 300;
/// ... and then once per this many (about once a minute at 60 pictures a
/// second: a receiver that stays up writes its log into the unit's RAM).
const STATS_EVERY_UNITS: u64 = 3600;

/// An [`aa_session::MediaSink`] that decodes the video channel with an
/// [`H264Decode`] and hands each picture to a [`FrameOutput`]. Other channels
/// are ignored.
///
/// A decoder is held only while a video stream runs: it is opened at the
/// stream's first unit and closed when the stream stops. A receiver that
/// stays up between phone sessions therefore holds no decoder (on the unit,
/// no hardware decoder instance) while no phone projects.
pub struct DecodingSink<O: FrameOutput> {
    decoder: Option<Box<dyn H264Decode>>,
    open: OpenDecoder,
    // The decoder's name, for the log while none is open.
    name: String,
    // Set by a fatal fault: no decoder is opened or called again.
    failure: Option<String>,
    output: O,
    stats: DecodeStats,
}

impl<O: FrameOutput> DecodingSink<O> {
    /// A sink that decodes with the decoders `open` returns into `output`.
    /// `open` is called once here to show that a decoder can be opened (that
    /// one is closed again) and then at the start of every stream.
    ///
    /// # Errors
    ///
    /// Returns the [`DecodeFault`] of `open` together with the output, so
    /// the caller can give the output to another decoder.
    pub fn new(output: O, mut open: OpenDecoder) -> Result<Self, (DecodeFault, O)> {
        match open() {
            Ok(decoder) => Ok(DecodingSink {
                name: decoder.name().to_owned(),
                decoder: None,
                open,
                failure: None,
                output,
                stats: DecodeStats::default(),
            }),
            Err(fault) => Err((fault, output)),
        }
    }

    /// The decoder for the next unit, opened if none is.
    fn decoder(&mut self) -> Option<&mut Box<dyn H264Decode>> {
        if self.decoder.is_none() && self.failure.is_none() {
            match (self.open)() {
                Ok(decoder) => self.decoder = Some(decoder),
                Err(fault) => {
                    self.log(format_args!("no decoder for the stream: {fault}"));
                    self.failure = Some(format!("a decoder could not be opened: {fault}"));
                }
            }
        }
        self.decoder.as_mut()
    }

    /// The numbers so far.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        self.stats
    }

    /// The output, for reading back what it collected.
    pub fn output(&mut self) -> &mut O {
        &mut self.output
    }

    /// Give the output back (to hand it to another decoder).
    #[must_use]
    pub fn into_output(self) -> O {
        self.output
    }

    fn log(&self, text: fmt::Arguments<'_>) {
        aa_session::diagnostic("video", format_args!("{}: {text}", self.name));
    }
}

impl<O: FrameOutput> MediaSink for DecodingSink<O> {
    /// A new video stream starts: a decoder left from an earlier stream is
    /// closed, so nothing of the old stream is carried into this one; the
    /// new one opens with the stream's first unit.
    fn start(&mut self, channel: u8, _session: i32, _config: u32) {
        if channel == VIDEO_CHANNEL {
            self.decoder = None;
        }
    }

    /// The stream stopped: its decoder is closed.
    fn stop(&mut self, channel: u8) {
        if channel == VIDEO_CHANNEL {
            self.decoder = None;
        }
    }

    /// The output shows its pictures while the phone has video focus.
    fn video_focus(&mut self, projected: bool) {
        self.output.set_shown(projected);
    }

    fn media(&mut self, channel: u8, timestamp_us: Option<u64>, data: &[u8]) {
        if channel != VIDEO_CHANNEL || self.failure.is_some() {
            return;
        }
        let started = Instant::now();
        // Opens the stream's decoder at its first unit.
        if self.decoder().is_none() {
            return;
        }
        let (Some(stream_decoder), output) = (self.decoder.as_mut(), &mut self.output) else {
            return;
        };
        let result = stream_decoder.decode(data, &mut |frame| output.frame(frame, timestamp_us));
        self.stats.busy_us += u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.stats.units += 1;
        match result {
            Ok(frames) => self.stats.frames += u64::from(frames),
            Err(fault) => {
                self.stats.errors += 1;
                self.log(format_args!(
                    "unit {} ({} bytes): {fault}",
                    self.stats.units,
                    data.len()
                ));
                if fault.fatal {
                    self.failure = Some(fault.message);
                }
            }
        }
        if self.stats.units == STATS_FIRST_UNITS
            || self.stats.units.is_multiple_of(STATS_EVERY_UNITS)
        {
            self.log(format_args!(
                "{} unit(s), {} picture(s), {} error(s), mean {} us per unit in decode and output",
                self.stats.units,
                self.stats.frames,
                self.stats.errors,
                self.stats.busy_us / self.stats.units
            ));
        }
    }
}

/// A video sink that decodes in hardware and can say whether that works.
pub trait HardwareVideoSink: MediaSink {
    /// `None` while the hardware path can be used; the reason once it cannot
    /// (a component error, a device that went away, a request with no
    /// answer). It never goes back to `None`.
    fn failure(&self) -> Option<String>;

    /// Pictures the hardware path has produced so far.
    fn pictures(&self) -> u64;
}

impl<O: FrameOutput> HardwareVideoSink for DecodingSink<O> {
    fn failure(&self) -> Option<String> {
        self.failure.clone()
    }

    fn pictures(&self) -> u64 {
        self.stats.frames
    }
}

/// Makes the software path out of the hardware sink that failed (so that it
/// can take over the hardware sink's screen) and the reason of the failure.
pub type MakeSoftware<H> = Box<dyn FnOnce(H, &str) -> Result<Box<dyn MediaSink>, String>>;

/// Hardware that produces no new picture for this many consecutive video
/// units is given up in favor of the software decoder. The first unit of a stream is the
/// codec configuration and the second a key frame, so a working decoder shows
/// a picture within a few units; 30 leaves room for a decoder that holds
/// some back, and is half a second to a second of a moving picture.
pub const NO_PICTURE_UNITS: u64 = 30;

/// The most stream data kept for the software decoder while the hardware
/// decoder has not shown a picture yet. Past it the units so far cannot be
/// replayed and the phone is asked to start the stream again.
const REPLAY_BYTES: usize = 16 * 1024 * 1024;

enum Path<H> {
    Hardware(H, MakeSoftware<H>),
    Software(Box<dyn MediaSink>),
    // Neither works: the hardware failed and the software path could not be
    // made. Video is dropped; audio is not affected (it is another sink).
    Neither,
}

/// "Hardware decode first, software decode if that does not work", as one
/// [`MediaSink`].
///
/// The hardware sink gets the stream. It is given up when it reports a
/// [`HardwareVideoSink::failure`], or when it has received
/// [`NO_PICTURE_UNITS`] consecutive units without a new picture. The software sink is
/// then made (once; the hardware is not tried again in this process) and:
///
/// * if the hardware never showed a picture of the current stream, the
///   stream's units so far are given to the software sink, so nothing is
///   lost;
/// * otherwise the software sink would start in the middle of a stream with
///   no key frame, so the session is asked to have the phone start the
///   stream again ([`MediaSink::take_stream_restart_request`]).
pub struct FallbackSink<H: HardwareVideoSink> {
    path: Path<H>,
    // The arguments of the video stream's `start`, to start the software
    // sink the same way.
    stream: Option<(i32, u32)>,
    // Video units of the current stream, kept until the hardware has shown a
    // picture of it. `None` once it has, or once the units no longer fit.
    replay: Option<Vec<(Option<u64>, Vec<u8>)>>,
    replay_bytes: usize,
    // The last observed picture count, including asynchronous completions.
    last_pictures: u64,
    units_without_picture: u64,
    units_in_stream: u64,
    restart_wanted: bool,
    // A replacement sink must retain the user's native-HMI selection.
    projected: Option<bool>,
}

impl<H: HardwareVideoSink> FallbackSink<H> {
    /// `hardware` gets the stream; `make_software` is called if it has to be
    /// given up.
    #[must_use]
    pub fn new(hardware: H, make_software: MakeSoftware<H>) -> Self {
        let last_pictures = hardware.pictures();
        FallbackSink {
            path: Path::Hardware(hardware, make_software),
            stream: None,
            replay: Some(Vec::new()),
            replay_bytes: 0,
            last_pictures,
            units_without_picture: 0,
            units_in_stream: 0,
            restart_wanted: false,
            projected: None,
        }
    }

    /// True while the hardware path is in use.
    #[must_use]
    pub fn on_hardware(&self) -> bool {
        matches!(self.path, Path::Hardware(..))
    }

    fn log(text: fmt::Arguments<'_>) {
        aa_session::diagnostic("video", text);
    }

    /// Why the hardware path must be given up now, if it must.
    fn hardware_verdict(&self) -> Option<String> {
        let Path::Hardware(hardware, _) = &self.path else {
            return None;
        };
        if let Some(reason) = hardware.failure() {
            return Some(reason);
        }
        if self.units_without_picture >= NO_PICTURE_UNITS {
            return Some(format!(
                "no new picture after {} consecutive video unit(s)",
                self.units_without_picture
            ));
        }
        None
    }

    /// Give the hardware path up for `reason` and bring the software path to
    /// where the stream is.
    fn switch_to_software(&mut self, reason: &str) {
        let Path::Hardware(hardware, make_software) =
            std::mem::replace(&mut self.path, Path::Neither)
        else {
            return;
        };
        Self::log(format_args!(
            "hardware decode given up: {reason}; software decode takes over"
        ));
        let mut software = match make_software(hardware, reason) {
            Ok(software) => software,
            Err(e) => {
                Self::log(format_args!(
                    "software decode could not be started either: {e}; no picture"
                ));
                return;
            }
        };
        if let Some((session, config)) = self.stream {
            software.start(VIDEO_CHANNEL, session, config);
        }
        if let Some(projected) = self.projected {
            software.video_focus(projected);
        }
        if let Some(units) = self.replay.take() {
            Self::log(format_args!(
                "the stream's {} unit(s) so far go to the software decoder",
                units.len()
            ));
            for (timestamp_us, data) in &units {
                software.media(VIDEO_CHANNEL, *timestamp_us, data);
            }
        } else if self.units_in_stream > 0 {
            Self::log(format_args!(
                "the stream is under way: the phone is asked to start it again"
            ));
            self.restart_wanted = true;
        }
        self.replay_bytes = 0;
        self.path = Path::Software(software);
    }
}

impl<H: HardwareVideoSink> MediaSink for FallbackSink<H> {
    fn start(&mut self, channel: u8, session: i32, config: u32) {
        if channel == VIDEO_CHANNEL {
            self.stream = Some((session, config));
            self.units_in_stream = 0;
            self.units_without_picture = 0;
            self.replay_bytes = 0;
        }
        match &mut self.path {
            Path::Hardware(hardware, _) => {
                hardware.start(channel, session, config);
                if channel == VIDEO_CHANNEL {
                    self.last_pictures = hardware.pictures();
                    self.replay = Some(Vec::new());
                }
            }
            Path::Software(software) => software.start(channel, session, config),
            Path::Neither => {}
        }
    }

    fn media(&mut self, channel: u8, timestamp_us: Option<u64>, data: &[u8]) {
        let too_large = match &mut self.path {
            Path::Software(software) => {
                software.media(channel, timestamp_us, data);
                return;
            }
            Path::Neither => return,
            Path::Hardware(hardware, _) => {
                if channel != VIDEO_CHANNEL {
                    hardware.media(channel, timestamp_us, data);
                    return;
                }
                self.units_in_stream += 1;
                let mut too_large = false;
                if let Some(units) = &mut self.replay {
                    if self.replay_bytes + data.len() <= REPLAY_BYTES {
                        self.replay_bytes += data.len();
                        units.push((timestamp_us, data.to_vec()));
                    } else {
                        too_large = true;
                    }
                }
                if too_large {
                    // Too much to keep: the switch below asks the phone to
                    // start the stream again instead.
                    self.replay = None;
                    self.replay_bytes = 0;
                } else {
                    hardware.media(channel, timestamp_us, data);
                    let pictures = hardware.pictures();
                    if pictures > self.last_pictures {
                        self.units_without_picture = 0;
                        // The hardware shows this stream: nothing to replay.
                        self.replay = None;
                        self.replay_bytes = 0;
                    } else {
                        self.units_without_picture = self.units_without_picture.saturating_add(1);
                    }
                    self.last_pictures = pictures;
                }
                too_large
            }
        };
        let verdict = if too_large {
            Some(String::from(
                "no picture, and the stream so far is too large to keep",
            ))
        } else {
            self.hardware_verdict()
        };
        if let Some(reason) = verdict {
            self.switch_to_software(&reason);
        }
    }

    fn stop(&mut self, channel: u8) {
        match &mut self.path {
            Path::Hardware(hardware, _) => hardware.stop(channel),
            Path::Software(software) => software.stop(channel),
            Path::Neither => {}
        }
    }

    fn video_focus(&mut self, projected: bool) {
        self.projected = Some(projected);
        match &mut self.path {
            Path::Hardware(hardware, _) => hardware.video_focus(projected),
            Path::Software(software) => software.video_focus(projected),
            Path::Neither => {}
        }
    }

    fn take_stream_restart_request(&mut self) -> bool {
        let inner = match &mut self.path {
            Path::Hardware(hardware, _) => hardware.take_stream_restart_request(),
            Path::Software(software) => software.take_stream_restart_request(),
            Path::Neither => false,
        };
        std::mem::take(&mut self.restart_wanted) || inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// What a stand-in sink was given, shared with the test.
    #[derive(Default)]
    struct Seen {
        starts: Vec<(u8, i32, u32)>,
        units: Vec<Vec<u8>>,
        focus: Vec<bool>,
    }

    /// A hardware sink that produces a picture per unit until `works_for`
    /// units, then nothing, and reports `fail_at` as a failure.
    struct Hardware {
        seen: Rc<RefCell<Seen>>,
        pictures: u64,
        works_for: u64,
        fail_at: Option<u64>,
        units: u64,
    }

    impl MediaSink for Hardware {
        fn start(&mut self, channel: u8, session: i32, config: u32) {
            self.seen
                .borrow_mut()
                .starts
                .push((channel, session, config));
        }
        fn media(&mut self, _channel: u8, _timestamp_us: Option<u64>, data: &[u8]) {
            self.units += 1;
            self.seen.borrow_mut().units.push(data.to_vec());
            if self.units <= self.works_for {
                self.pictures += 1;
            }
        }
    }

    impl HardwareVideoSink for Hardware {
        fn failure(&self) -> Option<String> {
            self.fail_at
                .filter(|&at| self.units >= at)
                .map(|at| format!("stand-in failure at unit {at}"))
        }
        fn pictures(&self) -> u64 {
            self.pictures
        }
    }

    struct Software(Rc<RefCell<Seen>>);

    impl MediaSink for Software {
        fn start(&mut self, channel: u8, session: i32, config: u32) {
            self.0.borrow_mut().starts.push((channel, session, config));
        }
        fn media(&mut self, _channel: u8, _timestamp_us: Option<u64>, data: &[u8]) {
            self.0.borrow_mut().units.push(data.to_vec());
        }
        fn video_focus(&mut self, projected: bool) {
            self.0.borrow_mut().focus.push(projected);
        }
    }

    fn fallback(
        works_for: u64,
        fail_at: Option<u64>,
    ) -> (FallbackSink<Hardware>, Rc<RefCell<Seen>>, Rc<RefCell<Seen>>) {
        let hardware_seen = Rc::new(RefCell::new(Seen::default()));
        let software_seen = Rc::new(RefCell::new(Seen::default()));
        let hardware = Hardware {
            seen: Rc::clone(&hardware_seen),
            pictures: 0,
            works_for,
            fail_at,
            units: 0,
        };
        let for_software = Rc::clone(&software_seen);
        let sink = FallbackSink::new(
            hardware,
            Box::new(move |_hardware, _reason| {
                Ok(Box::new(Software(for_software)) as Box<dyn MediaSink>)
            }),
        );
        (sink, hardware_seen, software_seen)
    }

    fn feed(sink: &mut dyn MediaSink, from: u8, to: u8) {
        for n in from..to {
            sink.media(VIDEO_CHANNEL, Some(u64::from(n)), &[n]);
        }
    }

    #[test]
    fn working_hardware_keeps_the_stream_and_nothing_is_kept_for_replay() {
        let (mut sink, hardware, software) = fallback(u64::MAX, None);
        sink.start(VIDEO_CHANNEL, 0, 0);
        feed(&mut sink, 0, 100);
        assert!(sink.on_hardware());
        assert_eq!(hardware.borrow().units.len(), 100);
        assert!(software.borrow().units.is_empty());
        assert!(sink.replay.is_none());
        assert!(!sink.take_stream_restart_request());
    }

    #[test]
    fn hardware_with_no_picture_hands_the_whole_stream_to_software() {
        let (mut sink, _hardware, software) = fallback(0, None);
        sink.start(VIDEO_CHANNEL, 3, 1);
        feed(&mut sink, 0, 40);
        assert!(!sink.on_hardware());
        // Every unit since the stream's start, in order, then the later ones.
        let seen = software.borrow();
        assert_eq!(seen.starts, [(VIDEO_CHANNEL, 3, 1)]);
        assert_eq!(seen.units.len(), 40);
        assert!(seen
            .units
            .iter()
            .enumerate()
            .all(|(n, unit)| unit[..] == [u8::try_from(n).unwrap()]));
        drop(seen);
        // Nothing was lost, so the phone is not asked for anything.
        assert!(!sink.take_stream_restart_request());
    }

    #[test]
    fn a_failure_before_any_picture_switches_at_once_with_replay() {
        let (mut sink, _hardware, software) = fallback(0, Some(2));
        sink.start(VIDEO_CHANNEL, 0, 0);
        feed(&mut sink, 0, 2);
        assert!(!sink.on_hardware());
        assert_eq!(software.borrow().units, [vec![0], vec![1]]);
        assert!(!sink.take_stream_restart_request());
    }

    #[test]
    fn a_failure_in_mid_stream_asks_for_a_stream_restart_once() {
        let (mut sink, _hardware, software) = fallback(u64::MAX, Some(50));
        sink.start(VIDEO_CHANNEL, 0, 0);
        feed(&mut sink, 0, 60);
        assert!(!sink.on_hardware());
        // The software decoder gets what follows the switch; without a key
        // frame that is of no use, hence the restart request.
        assert_eq!(software.borrow().units.len(), 10);
        assert!(sink.take_stream_restart_request());
        assert!(!sink.take_stream_restart_request());
        // The restarted stream goes to the software path from its start.
        sink.start(VIDEO_CHANNEL, 1, 0);
        feed(&mut sink, 100, 103);
        assert_eq!(
            software.borrow().starts,
            [(VIDEO_CHANNEL, 0, 0), (VIDEO_CHANNEL, 1, 0)]
        );
        assert_eq!(software.borrow().units.len(), 13);
    }

    #[test]
    fn hardware_that_stops_showing_pictures_in_a_later_stream_is_caught_there() {
        // Works for the first stream's 10 units, shows nothing afterwards.
        let (mut sink, _hardware, software) = fallback(10, None);
        sink.start(VIDEO_CHANNEL, 0, 0);
        feed(&mut sink, 0, 10);
        assert!(sink.on_hardware());
        sink.start(VIDEO_CHANNEL, 1, 0);
        feed(&mut sink, 50, 90);
        assert!(!sink.on_hardware());
        // The second stream from its start.
        assert_eq!(software.borrow().units.len(), 40);
        assert_eq!(software.borrow().units[0], [50]);
    }

    #[test]
    fn hardware_that_stalls_after_a_picture_falls_back_and_restarts_once() {
        let (mut sink, _hardware, software) = fallback(3, None);
        sink.start(VIDEO_CHANNEL, 0, 0);
        feed(&mut sink, 0, 3);
        assert!(sink.on_hardware());
        feed(&mut sink, 3, 33);
        assert!(
            !sink.on_hardware(),
            "a silent stall must not keep a frozen picture"
        );
        assert!(sink.take_stream_restart_request());
        assert!(!sink.take_stream_restart_request());
        sink.start(VIDEO_CHANNEL, 1, 0);
        feed(&mut sink, 40, 43);
        assert_eq!(software.borrow().units, [vec![40], vec![41], vec![42]]);
    }

    #[test]
    fn fallback_preserves_hidden_video_until_the_user_returns() {
        let (mut sink, _hardware, software) = fallback(0, Some(1));
        sink.start(VIDEO_CHANNEL, 0, 0);
        sink.video_focus(false);
        feed(&mut sink, 0, 1);
        assert!(!sink.on_hardware());
        assert_eq!(software.borrow().focus, [false]);
        sink.video_focus(true);
        assert_eq!(software.borrow().focus, [false, true]);
    }

    #[test]
    fn when_software_cannot_be_made_video_is_dropped_without_a_panic() {
        let hardware = Hardware {
            seen: Rc::new(RefCell::new(Seen::default())),
            pictures: 0,
            works_for: 0,
            fail_at: Some(1),
            units: 0,
        };
        let mut sink = FallbackSink::new(
            hardware,
            Box::new(|_hardware, _reason| Err(String::from("stand-in: no software decoder"))),
        );
        sink.start(VIDEO_CHANNEL, 0, 0);
        feed(&mut sink, 0, 5);
        assert!(!sink.on_hardware());
        assert!(!sink.take_stream_restart_request());
    }

    struct Scripted {
        results: Vec<Result<u32, DecodeFault>>,
    }

    impl H264Decode for Scripted {
        // The trait fixes the signature; this implementation's name happens
        // to be a literal.
        #[allow(clippy::unnecessary_literal_bound)]
        fn name(&self) -> &str {
            "scripted"
        }
        fn decode(
            &mut self,
            _data: &[u8],
            on_frame: &mut dyn FnMut(&Yuv420Frame<'_>),
        ) -> Result<u32, DecodeFault> {
            let result = if self.results.is_empty() {
                Ok(1)
            } else {
                self.results.remove(0)
            };
            if let Ok(frames) = result {
                let plane = [0u8; 4];
                for _ in 0..frames {
                    on_frame(&Yuv420Frame {
                        width: 2,
                        height: 2,
                        y: &plane,
                        y_stride: 2,
                        u: &plane[..1],
                        v: &plane[..1],
                        c_stride: 1,
                    });
                }
            }
            result
        }
    }

    struct Count(u32);
    impl FrameOutput for Count {
        fn frame(&mut self, _frame: &Yuv420Frame<'_>, _timestamp_us: Option<u64>) {
            self.0 += 1;
        }
    }

    #[test]
    fn a_decoding_sink_reports_a_fatal_fault_as_failure_and_keeps_its_output() {
        let open: OpenDecoder = Box::new(|| {
            Ok(Box::new(Scripted {
                results: vec![
                    Ok(0),
                    Ok(1),
                    Err(DecodeFault::unit("one bad unit")),
                    Ok(1),
                    Err(DecodeFault::fatal("the device went away")),
                ],
            }) as Box<dyn H264Decode>)
        });
        let Ok(mut sink) = DecodingSink::new(Count(0), open) else {
            panic!("the scripted decoder opens");
        };
        for n in 0..4u8 {
            sink.media(VIDEO_CHANNEL, None, &[n]);
        }
        assert_eq!(sink.failure(), None);
        assert_eq!((sink.pictures(), sink.stats().errors), (2, 1));
        sink.media(VIDEO_CHANNEL, None, &[4]);
        assert_eq!(sink.failure().as_deref(), Some("the device went away"));
        // After a fatal fault the decoder is not called again.
        sink.media(VIDEO_CHANNEL, None, &[5]);
        assert_eq!(sink.stats().units, 5);
        assert_eq!(sink.into_output().0, 2);
    }

    #[test]
    fn a_decoder_that_cannot_be_opened_gives_the_output_back() {
        let open: OpenDecoder = Box::new(|| Err(DecodeFault::fatal("no such library")));
        match DecodingSink::new(Count(7), open) {
            Err((fault, output)) => {
                assert!(fault.fatal);
                assert_eq!(output.0, 7);
            }
            Ok(_) => panic!("opened"),
        }
    }
}
