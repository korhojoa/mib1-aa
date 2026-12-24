//! The first-gen MIB High unit's audio output for the phone's PCM streams.
//!
//! Media on MHIG uses a private stock io-media graph connected to the mixer.
//! The mixer owns the MPL1 output. Its client path is described in
//! `../STOCK-MEDIA-INTERNALS.md`.
//!
//! Guidance uses a named nvaudio channel. Its writer converts 16000 Hz to
//! 48000 Hz and cuts the stream into 512-frame fragments. The nvaudio library
//! must resolve to the unit's normal lib-target build.

use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fmt;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use aa_session::{MediaSink, MEDIA_AUDIO_CHANNEL, SPEECH_AUDIO_CHANNEL};

mod capture;
#[cfg(any(test, target_os = "nto"))]
mod stock_media;
pub use capture::{MicrophoneCapture, MicrophoneConverter};

/// Frames in one fragment (what `nvaudio_pcm_info` reports for every channel).
pub const FRAGMENT_FRAMES: usize = 512;
/// The only sample rate the unit's channels run at.
pub const DEVICE_RATE: u32 = 48_000;
/// The timeout every shipped caller passes to a write, in milliseconds.
const WRITE_TIMEOUT_MS: u32 = 15;
/// `nvaudio_pcm_write` result: the queue stayed full for the whole timeout.
const NVAUDIO_AGAIN: c_int = 3;
/// How long a fragment may be refused before it is dropped. A healthy channel
/// takes one fragment every 10.67 ms.
const WRITE_GIVE_UP: Duration = Duration::from_secs(2);
/// Chunks a channel's queue holds before `media` starts dropping. The phone
/// sends 4096-byte chunks (21 ms of 48000 Hz stereo), so this is about 1.3 s.
const QUEUE_CHUNKS: usize = 64;

// dlfcn.h (the same values on QNX 6.5 and Linux).
const RTLD_NOW: c_int = 0x0002;
const RTLD_GLOBAL: c_int = 0x0100;

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

/// `struct nvaudio_pcm_info` (56 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct PcmInfo {
    num_samples: u32,
    num_channels: u32,
    sample_size: u32,
    num_fragments: u32,
    sample_rate: u32,
    asad_supported: u8,
    read: u8,
    pad0: [u8; 2],
    path: [u8; 30],
    pad1: [u8; 2],
}

/// `struct nvaudio_metadata_src` (20 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct MetadataSource {
    stream_type: u8,
    pcm_conf: u8,
    ca_method: u8,
    codec_type: u8,
    source_sample_width: u8,
    destination_sample_width: u8,
    pad0: [u8; 2],
    source_sample_rate: u32,
    pad1: u32,
    aux: u32,
}

const _: () = assert!(size_of::<PcmInfo>() == 56);
const _: () = assert!(size_of::<MetadataSource>() == 20);

/// `pcm_conf` of the metadata: two channels.
const PCM_CONF_STEREO: u8 = 0xc0;
/// `pcm_conf` of the metadata: one channel.
const PCM_CONF_MONO: u8 = 0x20;
/// `codec_type` of the metadata: what the shipped player and the speech
/// output send for plain PCM.
const CODEC_CDDA: u8 = 1;

/// The library's functions, as recovered (every one returns 0 for success).
#[derive(Clone, Copy)]
struct Api {
    open: unsafe extern "C" fn(*mut *mut c_void, *const c_char) -> c_int,
    info: unsafe extern "C" fn(*mut c_void, *mut PcmInfo) -> c_int,
    create_metadata: unsafe extern "C" fn(*mut c_void, *const MetadataSource, *mut u8) -> c_int,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, u32, *const u8, u32) -> c_int,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, u32, u32) -> c_int,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
}

/// Why the audio output could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioError(String);

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AudioError {}

fn log(args: fmt::Arguments<'_>) {
    aa_session::diagnostic("audio", args);
}

/// Look up `name` in `library` as a function pointer of type `F`.
///
/// # Safety
///
/// `F` must be the `extern "C"` function pointer type of the symbol.
unsafe fn symbol<F: Copy>(library: *mut c_void, name: &CStr) -> Result<F, AudioError> {
    assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
    // SAFETY: `library` is a live dlopen handle and `name` is NUL-terminated.
    let address = unsafe { dlsym(library, name.as_ptr()) };
    if address.is_null() {
        return Err(AudioError(format!(
            "symbol {} not found in the audio library",
            name.to_string_lossy()
        )));
    }
    // SAFETY: guaranteed by the caller; the size is asserted above.
    Ok(unsafe { std::mem::transmute_copy(&address) })
}

impl Api {
    /// Open the library `name` and resolve its functions. The library's own
    /// load-time code opens the driver's device once; `device_fd` is -1 when
    /// that failed (the driver was not running), and nothing works then.
    fn load(name: &CStr) -> Result<Self, AudioError> {
        // SAFETY: dlopen/dlerror with a NUL-terminated name; the symbol types
        // are the prototypes from the disassembled library; `device_fd` is an
        // `int` object in the library, read once.
        unsafe {
            let library = dlopen(name.as_ptr(), RTLD_NOW | RTLD_GLOBAL);
            if library.is_null() {
                let why = dlerror();
                let why = if why.is_null() {
                    String::from("no reason given")
                } else {
                    CStr::from_ptr(why).to_string_lossy().into_owned()
                };
                return Err(AudioError(format!(
                    "cannot open {}: {why}",
                    name.to_string_lossy()
                )));
            }
            let device_fd = dlsym(library, c"device_fd".as_ptr()).cast::<c_int>();
            if !device_fd.is_null() && *device_fd == -1 {
                return Err(AudioError(String::from(
                    "the audio library could not open its driver device when it was loaded \
                     (device_fd is -1): is deva-nvaudio running?",
                )));
            }
            Ok(Api {
                open: symbol(library, c"nvaudio_pcm_open")?,
                info: symbol(library, c"nvaudio_pcm_info")?,
                create_metadata: symbol(library, c"nvaudio_create_metadata")?,
                write: symbol(library, c"nvaudio_pcm_write")?,
                read: symbol(library, c"nvaudio_pcm_read")?,
                close: symbol(library, c"nvaudio_pcm_close")?,
            })
        }
    }
}

/// Converts 16-bit mono samples from 16000 Hz to 48000 Hz: each input sample
/// becomes three, on the straight line from the previous sample to it. The
/// previous sample is kept between calls, so chunk boundaries are seamless.
#[derive(Default)]
pub struct Upsampler {
    previous: i16,
}

impl Upsampler {
    /// A converter that starts from silence.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append the conversion of `input` (little-endian 16-bit samples; a
    /// trailing odd byte is ignored) to `output`.
    pub fn convert(&mut self, input: &[u8], output: &mut Vec<u8>) {
        output.reserve(input.len() * 3);
        for pair in input.as_chunks::<2>().0 {
            let next = i16::from_le_bytes(*pair);
            let (a, b) = (i32::from(self.previous), i32::from(next));
            for step in 1..=3 {
                let value = a + (b - a) * step / 3;
                let value = i16::try_from(value).unwrap_or(next);
                output.extend_from_slice(&value.to_le_bytes());
            }
            self.previous = next;
        }
    }

    /// Forget the previous sample (a new stream starts from silence).
    pub fn reset(&mut self) {
        self.previous = 0;
    }
}

/// Cuts a byte stream into fragments of a fixed size.
pub struct Fragmenter {
    fragment_bytes: usize,
    pending: Vec<u8>,
}

impl Fragmenter {
    /// A fragmenter for fragments of `fragment_bytes` bytes.
    #[must_use]
    pub fn new(fragment_bytes: usize) -> Self {
        Fragmenter {
            fragment_bytes: fragment_bytes.max(1),
            pending: Vec::new(),
        }
    }

    /// Add `data` and call `emit` once for every whole fragment now available.
    pub fn push(&mut self, data: &[u8], mut emit: impl FnMut(&[u8])) {
        self.pending.extend_from_slice(data);
        let whole = self.pending.len() / self.fragment_bytes * self.fragment_bytes;
        for fragment in self.pending[..whole].chunks_exact(self.fragment_bytes) {
            emit(fragment);
        }
        self.pending.drain(..whole);
    }

    /// Emit what is left as one last fragment padded with silence, if
    /// anything is left.
    pub fn flush(&mut self, mut emit: impl FnMut(&[u8])) {
        if !self.pending.is_empty() {
            self.pending.resize(self.fragment_bytes, 0);
            emit(&self.pending);
            self.pending.clear();
        }
    }
}

/// The format of a stream the phone starts on a channel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StreamFormat {
    /// Samples per second (16000 or 48000).
    pub rate: u32,
    /// 1 for mono, 2 for stereo.
    pub channels: u8,
}

/// What a channel's writer thread is told.
enum Command {
    /// A new stream with this format follows.
    Start(StreamFormat),
    /// PCM of the current stream.
    Data(Vec<u8>),
    /// The stream ended: pad and write what is left.
    Stop,
}

/// One unit channel with its writer thread.
struct Output {
    name: String,
    commands: SyncSender<Command>,
    thread: Option<JoinHandle<()>>,
    dropped: u64,
    last_drop_report: Option<Instant>,
}

/// The names of the unit's channels to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioConfig {
    /// The library to open (a name the loader resolves, or a path).
    pub library: String,
    /// `MPL1` uses the stock io-media mixer. Explicit alternate names
    /// select a direct nvaudio output.
    pub media_channel: String,
    /// The channel for the phone's guidance stream (mono): `ANN1` or `ANN2`.
    pub guidance_channel: String,
}

impl Default for AudioConfig {
    fn default() -> Self {
        AudioConfig {
            library: String::from("libnvaudio.so"),
            media_channel: String::from("MPL1"),
            guidance_channel: String::from("ANN1"),
        }
    }
}

/// The unit's audio output for the phone's media and guidance streams.
pub struct AudioSink {
    outputs: BTreeMap<u8, Output>,
    #[cfg(any(target_os = "nto", test))]
    stock_media: Option<stock_media::StockOutput>,
}

impl AudioSink {
    /// Start the output writers. The stock media writer opens its graph on
    /// the first PCM block after the route has been granted. Direct outputs
    /// open their channels on the threads that write and close them.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] naming what failed: the library (any machine
    /// but the unit), the driver, or a channel (for example one that another
    /// process owns).
    pub fn open(config: &AudioConfig) -> Result<Self, AudioError> {
        let library = CString::new(config.library.as_str())
            .map_err(|_| AudioError(String::from("the library name contains a NUL byte")))?;
        let uses_stock = cfg!(target_os = "nto") && config.media_channel == "MPL1";
        #[cfg(target_os = "nto")]
        let stock_media = uses_stock
            .then(stock_media::StockOutput::new)
            .transpose()
            .map_err(|error| AudioError(format!("cannot start stock media writer: {error}")))?;
        #[cfg(all(test, not(target_os = "nto")))]
        let stock_media = None;
        let api = match Api::load(&library) {
            Ok(api) => Some(api),
            Err(error) if uses_stock => {
                log(format_args!("native guidance unavailable: {error}"));
                None
            }
            Err(error) => return Err(error),
        };
        let mut outputs = BTreeMap::new();
        for (aa_channel, name, device_channels) in [
            (MEDIA_AUDIO_CHANNEL, &config.media_channel, 2u8),
            (SPEECH_AUDIO_CHANNEL, &config.guidance_channel, 1u8),
        ] {
            if aa_channel == MEDIA_AUDIO_CHANNEL && uses_stock {
                continue;
            }
            if let Some(api) = api {
                match Output::start(api, name, device_channels) {
                    Ok(output) => {
                        outputs.insert(aa_channel, output);
                    }
                    Err(error) if uses_stock => {
                        log(format_args!("native guidance unavailable: {error}"));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(AudioSink {
            outputs,
            #[cfg(any(target_os = "nto", test))]
            stock_media,
        })
    }
}

impl Output {
    /// Start the writer thread for the unit channel `name`, which takes
    /// `device_channels` channels per frame, and wait for it to open it.
    fn start(api: Api, name: &str, device_channels: u8) -> Result<Self, AudioError> {
        let c_name = CString::new(name)
            .map_err(|_| AudioError(format!("channel name {name:?} contains a NUL byte")))?;
        let (commands, queue) = mpsc::sync_channel(QUEUE_CHUNKS);
        let (opened, open_result) = mpsc::channel();
        let thread_name = name.to_owned();
        let thread = std::thread::Builder::new()
            .name(format!("audio-{name}"))
            .spawn(move || {
                writer_thread(api, &thread_name, &c_name, device_channels, &queue, &opened);
            })
            .map_err(|e| AudioError(format!("cannot start the writer thread for {name}: {e}")))?;
        match open_result.recv() {
            Ok(Ok(())) => Ok(Output {
                name: name.to_owned(),
                commands,
                thread: Some(thread),
                dropped: 0,
                last_drop_report: None,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(AudioError(format!(
                "the writer thread for {name} ended before it opened the channel"
            ))),
        }
    }

    /// Queue a command without waiting. Audio that does not fit is dropped
    /// and counted, and the count is logged at most once a second.
    fn send(&mut self, command: Command) {
        // A closed queue means the writer has ended; there is nobody to tell.
        if let Err(TrySendError::Full(_)) = self.commands.try_send(command) {
            self.dropped += 1;
            let due = self
                .last_drop_report
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1));
            if due {
                self.last_drop_report = Some(Instant::now());
                log(format_args!(
                    "{}: the writer is behind, {} chunk(s) dropped so far",
                    self.name, self.dropped
                ));
            }
        }
    }
}

/// A channel's writer: open it, then turn commands into fragments until the
/// command queue closes.
fn writer_thread(
    api: Api,
    name: &str,
    c_name: &CStr,
    device_channels: u8,
    queue: &Receiver<Command>,
    opened: &mpsc::Sender<Result<(), AudioError>>,
) {
    let mut handle: *mut c_void = std::ptr::null_mut();
    // SAFETY: the recovered call order of the shipped player: open with a
    // NUL-terminated name and an out-pointer, then info into a struct of the
    // library's size.
    let info = unsafe {
        if (api.open)(&raw mut handle, c_name.as_ptr()) != 0 || handle.is_null() {
            let _ = opened.send(Err(AudioError(format!(
                "nvaudio_pcm_open({name}) failed (unknown name, or another process owns the channel)"
            ))));
            return;
        }
        let mut info: PcmInfo = std::mem::zeroed();
        let rc = (api.info)(handle, &raw mut info);
        (rc, info)
    };
    let (rc, info) = info;
    log(format_args!(
        "{name}: opened; info rc {rc}: {} frames x {} channel(s) x {} byte(s), {} fragment(s), {} Hz, capture {}",
        info.num_samples, info.num_channels, info.sample_size, info.num_fragments, info.sample_rate, info.read
    ));
    if let Err(error) = validate_info(rc, &info, device_channels, false) {
        let _ = opened.send(Err(error));
        // No samples have been submitted, so there is nothing to drain.
        unsafe {
            (api.close)(handle);
        }
        return;
    }

    let mut writer = ChannelWriter {
        api,
        handle,
        name,
        device_channels,
        metadata: [0; 8],
        format: StreamFormat {
            rate: DEVICE_RATE,
            channels: device_channels,
        },
        upsampler: Upsampler::new(),
        fragmenter: Fragmenter::new(FRAGMENT_FRAMES * 2 * usize::from(device_channels)),
        fragments: 0,
        refused: 0,
        scratch: Vec::new(),
    };
    if let Err(error) = writer.set_format(writer.format) {
        let _ = opened.send(Err(error));
        unsafe {
            (api.close)(handle);
        }
        return;
    }
    let _ = opened.send(Ok(()));
    // Blocks until a command arrives; ends when the sink drops its sender.
    for command in queue {
        match command {
            Command::Start(format) => {
                if let Err(error) = writer.set_format(format) {
                    log(format_args!("{name}: {error}"));
                    break;
                }
            }
            Command::Data(data) => writer.data(&data),
            Command::Stop => writer.finish_stream(),
        }
    }
    writer.finish_stream();
    log(format_args!(
        "{name}: closing after {} fragment(s), {} refused",
        writer.fragments, writer.refused
    ));
    // SAFETY: the handle this thread opened, closed once. Close waits for
    // the channel's queue (at most three fragments) to play out.
    unsafe {
        (api.close)(handle);
    }
}

fn validate_info(rc: c_int, info: &PcmInfo, channels: u8, capture: bool) -> Result<(), AudioError> {
    let (physical_channels, width, asad) = if !capture && channels == 2 {
        (8, 4, 1)
    } else {
        (1, 2, 0)
    };
    if rc != 0
        || info.num_samples != 512
        || info.num_channels != physical_channels
        || info.sample_size != width
        || info.num_fragments != 3
        || info.sample_rate != DEVICE_RATE
        || info.read != u8::from(capture)
        || info.asad_supported != asad
    {
        return Err(AudioError(String::from(
            "nvaudio channel format does not match the recovered API",
        )));
    }
    Ok(())
}

/// The state of one channel's writer thread.
struct ChannelWriter<'a> {
    api: Api,
    handle: *mut c_void,
    name: &'a str,
    device_channels: u8,
    metadata: [u8; 8],
    format: StreamFormat,
    upsampler: Upsampler,
    fragmenter: Fragmenter,
    fragments: u64,
    refused: u64,
    scratch: Vec<u8>,
}

impl ChannelWriter<'_> {
    /// Take a new stream's format: build the fragment metadata for the layout
    /// (the media channel reads its layout from it per fragment) and restart
    /// the converters.
    fn set_format(&mut self, format: StreamFormat) -> Result<(), AudioError> {
        self.finish_stream();
        self.format = format;
        self.upsampler.reset();
        let layout_channels = format.channels.min(self.device_channels).max(1);
        self.fragmenter = Fragmenter::new(FRAGMENT_FRAMES * 2 * usize::from(layout_channels));
        let source = MetadataSource {
            pcm_conf: if layout_channels == 2 {
                PCM_CONF_STEREO
            } else {
                PCM_CONF_MONO
            },
            codec_type: CODEC_CDDA,
            source_sample_width: 16,
            destination_sample_width: 16,
            source_sample_rate: DEVICE_RATE,
            ..MetadataSource::default()
        };
        // SAFETY: the handle is open; the source struct and the 8-byte output
        // have the library's sizes. The shipped player ignores the result.
        let rc = unsafe {
            (self.api.create_metadata)(self.handle, &raw const source, self.metadata.as_mut_ptr())
        };
        log(format_args!(
            "{}: stream {} Hz, {} channel(s); metadata rc {rc}",
            self.name, format.rate, format.channels
        ));
        if rc != 0 {
            return Err(AudioError(format!(
                "{}: metadata creation failed status={rc}",
                self.name
            )));
        }
        Ok(())
    }

    /// Convert one chunk to the device rate and write its whole fragments.
    fn data(&mut self, data: &[u8]) {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        let at_device_rate: &[u8] = if self.format.rate == DEVICE_RATE {
            data
        } else {
            // The only other rate the receiver advertises is 16000 Hz mono.
            self.upsampler.convert(data, &mut scratch);
            &scratch
        };
        let mut fragmenter = std::mem::replace(&mut self.fragmenter, Fragmenter::new(1));
        fragmenter.push(at_device_rate, |fragment| self.write_fragment(fragment));
        self.fragmenter = fragmenter;
        self.scratch = scratch;
    }

    /// Write the padded remainder of the stream.
    fn finish_stream(&mut self) {
        let mut fragmenter = std::mem::replace(&mut self.fragmenter, Fragmenter::new(1));
        fragmenter.flush(|fragment| self.write_fragment(fragment));
        self.fragmenter = fragmenter;
    }

    /// Write one fragment. The library returns "again" while the channel's
    /// queue is full; that is the pacing (one fragment leaves every 10.67 ms),
    /// so the write is repeated until it is taken or [`WRITE_GIVE_UP`] passes.
    fn write_fragment(&mut self, fragment: &[u8]) {
        let Ok(size) = u32::try_from(fragment.len()) else {
            return;
        };
        let started = Instant::now();
        loop {
            // SAFETY: the handle is open; `fragment` is `size` bytes; the
            // metadata is the 8 bytes the library filled for this stream.
            let rc = unsafe {
                (self.api.write)(
                    self.handle,
                    fragment.as_ptr().cast(),
                    size,
                    self.metadata.as_ptr(),
                    WRITE_TIMEOUT_MS,
                )
            };
            if rc == 0 {
                self.fragments += 1;
                return;
            }
            if rc != NVAUDIO_AGAIN || started.elapsed() >= WRITE_GIVE_UP {
                self.refused += 1;
                if self.refused == 1 || self.refused.is_multiple_of(100) {
                    log(format_args!(
                        "{}: write returned {rc} after {} ms; fragment dropped ({} so far)",
                        self.name,
                        started.elapsed().as_millis(),
                        self.refused
                    ));
                }
                return;
            }
        }
    }
}

/// The format of the stream the phone starts on `channel` with configuration
/// index `config`, in the order `mib1-aa` advertises the configurations.
#[must_use]
pub fn advertised_format(channel: u8, config: u32) -> Option<StreamFormat> {
    match (channel, config) {
        (MEDIA_AUDIO_CHANNEL, _) => Some(StreamFormat {
            rate: 48_000,
            channels: 2,
        }),
        (SPEECH_AUDIO_CHANNEL, 0) => Some(StreamFormat {
            rate: 16_000,
            channels: 1,
        }),
        (SPEECH_AUDIO_CHANNEL, _) => Some(StreamFormat {
            rate: 48_000,
            channels: 1,
        }),
        _ => None,
    }
}

impl MediaSink for AudioSink {
    fn start(&mut self, channel: u8, _session: i32, config: u32) {
        #[cfg(any(target_os = "nto", test))]
        if channel == MEDIA_AUDIO_CHANNEL {
            if let Some(output) = &self.stock_media {
                output.set_active(advertised_format(channel, config).is_some());
                return;
            }
        }
        if let (Some(output), Some(format)) = (
            self.outputs.get_mut(&channel),
            advertised_format(channel, config),
        ) {
            output.send(Command::Start(format));
        }
    }

    fn media(&mut self, channel: u8, _timestamp_us: Option<u64>, data: &[u8]) {
        #[cfg(any(target_os = "nto", test))]
        if channel == MEDIA_AUDIO_CHANNEL {
            if let Some(output) = &self.stock_media {
                output.push(data);
                return;
            }
        }
        if let Some(output) = self.outputs.get_mut(&channel) {
            output.send(Command::Data(data.to_vec()));
        }
    }

    fn stop(&mut self, channel: u8) {
        #[cfg(any(target_os = "nto", test))]
        if channel == MEDIA_AUDIO_CHANNEL {
            if let Some(output) = &self.stock_media {
                output.set_active(false);
                return;
            }
        }
        if let Some(output) = self.outputs.get_mut(&channel) {
            output.send(Command::Stop);
        }
    }
}

impl Drop for AudioSink {
    fn drop(&mut self) {
        #[cfg(any(target_os = "nto", test))]
        drop(self.stock_media.take());
        self.outputs.clear();
    }
}

// Also runs when opening the second channel fails: the already opened first
// channel must not leave a detached writer holding its native connection.
impl Drop for Output {
    fn drop(&mut self) {
        let (empty, _) = mpsc::sync_channel(0);
        drop(std::mem::replace(&mut self.commands, empty));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_info_requires_exact_capture_and_playback_contracts() {
        let mut info: PcmInfo = unsafe { std::mem::zeroed() };
        info.num_samples = 512;
        info.num_channels = 8;
        info.sample_size = 4;
        info.num_fragments = 3;
        info.sample_rate = 48_000;
        info.asad_supported = 1;
        assert!(validate_info(0, &info, 2, false).is_ok());
        assert!(validate_info(1, &info, 2, false).is_err());
        assert!(validate_info(0, &info, 1, false).is_err());
        info.num_channels = 1;
        info.sample_size = 2;
        info.asad_supported = 0;
        assert!(validate_info(0, &info, 1, false).is_ok());
        assert!(validate_info(0, &info, 1, true).is_err());
        info.read = 1;
        assert!(validate_info(0, &info, 1, true).is_ok());
        info.sample_rate = 16_000;
        assert!(validate_info(0, &info, 1, true).is_err());
        info.sample_rate = 48_000;
        info.num_samples = 256;
        assert!(validate_info(0, &info, 1, true).is_err());
    }

    #[test]
    fn partial_sink_open_failure_joins_already_opened_writer() {
        let (commands, queue) = mpsc::sync_channel(QUEUE_CHUNKS);
        let (ended, done) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            assert!(queue.recv().is_err());
            ended.send(()).unwrap();
        });
        let result: Result<(), AudioError> = {
            let mut outputs = BTreeMap::new();
            outputs.insert(
                MEDIA_AUDIO_CHANNEL,
                Output {
                    name: "MPL1".into(),
                    commands,
                    thread: Some(thread),
                    dropped: 0,
                    last_drop_report: None,
                },
            );
            Err(AudioError("ANN1 busy".into()))
        };
        assert!(result.is_err());
        assert_eq!(done.try_recv(), Ok(()));
    }

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| i16::from_le_bytes(*p))
            .collect()
    }

    #[test]
    fn upsampler_triples_and_interpolates_across_chunks() {
        let mut up = Upsampler::new();
        let mut out = Vec::new();
        up.convert(&300i16.to_le_bytes(), &mut out);
        up.convert(&600i16.to_le_bytes(), &mut out);
        up.convert(&(-300i16).to_le_bytes(), &mut out);
        assert_eq!(samples(&out), [100, 200, 300, 400, 500, 600, 300, 0, -300]);
        up.reset();
        out.clear();
        up.convert(&900i16.to_le_bytes(), &mut out);
        assert_eq!(samples(&out), [300, 600, 900]);
    }

    #[test]
    fn upsampler_keeps_full_scale_in_range() {
        let mut up = Upsampler::new();
        let mut out = Vec::new();
        let mut input = Vec::new();
        for value in [i16::MAX, i16::MIN, i16::MAX] {
            input.extend_from_slice(&value.to_le_bytes());
        }
        up.convert(&input, &mut out);
        let values = samples(&out);
        assert_eq!(values.len(), 9);
        assert_eq!(values[2], i16::MAX);
        assert_eq!(values[5], i16::MIN);
    }

    #[test]
    fn fragmenter_emits_whole_fragments_and_pads_the_last() {
        let mut fragmenter = Fragmenter::new(4);
        let mut got: Vec<Vec<u8>> = Vec::new();
        fragmenter.push(&[1, 2, 3], |f| got.push(f.to_vec()));
        assert_eq!(got, Vec::<Vec<u8>>::new());
        fragmenter.push(&[4, 5, 6, 7, 8, 9], |f| got.push(f.to_vec()));
        assert_eq!(got, [[1, 2, 3, 4], [5, 6, 7, 8]]);
        fragmenter.flush(|f| got.push(f.to_vec()));
        assert_eq!(got.last().unwrap(), &[9, 0, 0, 0]);
        let before = got.len();
        fragmenter.flush(|f| got.push(f.to_vec()));
        assert_eq!(got.len(), before, "nothing left to flush");
    }

    #[test]
    fn formats_follow_the_advertised_order() {
        assert_eq!(
            advertised_format(SPEECH_AUDIO_CHANNEL, 0),
            Some(StreamFormat {
                rate: 16_000,
                channels: 1
            })
        );
        assert_eq!(
            advertised_format(SPEECH_AUDIO_CHANNEL, 1).unwrap().rate,
            48_000
        );
        assert_eq!(
            advertised_format(MEDIA_AUDIO_CHANNEL, 0).unwrap().channels,
            2
        );
        assert_eq!(advertised_format(2, 0), None);
    }

    #[test]
    fn opening_off_the_unit_fails_with_the_library_name() {
        let error = AudioSink::open(&AudioConfig::default())
            .err()
            .expect("no unit audio library here");
        assert!(error.to_string().contains("libnvaudio.so"), "{error}");
    }
}
