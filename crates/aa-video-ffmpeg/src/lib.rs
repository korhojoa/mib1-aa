//! Software H.264 decode for the Android Auto video channel, with libavcodec.
//!
//! [`H264Decoder`] takes Annex B data (the codec configuration, then one
//! access unit per call, exactly as the phone sends them) and hands back
//! planar YUV 4:2:0 frames. It is an [`aa_video::H264Decode`], so an
//! [`aa_video::DecodingSink`] can run it ([`software_decoder`]), on its own
//! or as what an [`aa_video::FallbackSink`] falls back to when the hardware
//! decoder does not work. [`split_access_units`] cuts a captured elementary
//! stream back into the units the phone sent, for tests and benchmarks.
//!
//! The ffmpeg libraries are prebuilt and differ in release between the host
//! and the QNX target (see `build.rs`). Only functions and the leading struct
//! fields that are identical in both are used; the struct prefixes below were
//! checked against the headers of both (`AVPacket`: `buf, pts, dts, data,
//! size`; `AVFrame`: `data[8], linesize[8], extended_data, width, height,
//! nb_samples, format`). Objects are always allocated and freed by ffmpeg.

use std::ffi::{c_char, c_int, c_void};
use std::fmt;
use std::ptr;

use aa_video::{DecodeFault, H264Decode, OpenDecoder, Yuv420Frame};

// On MHIG, QNX libc can position an aligned allocation too close to the
// end of a free block, using the last eight bytes for heap bookkeeping.
// The H.264 slice context's zero fill overwrote those bytes in receiver
// 0.1.4+2. Keep the same allocator and reserve room for its two words.
#[cfg(all(target_os = "nto", target_arch = "arm"))]
#[no_mangle]
unsafe extern "C" fn __wrap_posix_memalign(
    result: *mut *mut c_void,
    alignment: usize,
    size: usize,
) -> c_int {
    extern "C" {
        fn __real_posix_memalign(result: *mut *mut c_void, alignment: usize, size: usize) -> c_int;
    }

    const HEAP_OVERHEAD: usize = 2 * std::mem::size_of::<u32>();
    const ENOMEM: c_int = 12;
    let Some(size) = size.checked_add(HEAP_OVERHEAD) else {
        return ENOMEM;
    };
    // SAFETY: the allocator receives the caller's result pointer and alignment.
    unsafe { __real_posix_memalign(result, alignment, size) }
}

/// `AV_CODEC_ID_H264` (27 in both prebuilt releases).
const AV_CODEC_ID_H264: c_int = 27;
/// `AV_INPUT_BUFFER_PADDING_SIZE`: zero bytes libavcodec may read past the
/// end of a packet.
const PADDING: usize = 64;
/// `AVERROR(EAGAIN)`: `EAGAIN` is 11 on Linux and on QNX.
const AVERROR_EAGAIN: c_int = -11;
/// `AV_PIX_FMT_YUV420P`.
const PIX_FMT_YUV420P: c_int = 0;
/// `AV_PIX_FMT_YUVJ420P` (the same layout with full-range levels).
const PIX_FMT_YUVJ420P: c_int = 12;
/// `AV_LOG_ERROR`.
const AV_LOG_ERROR: c_int = 16;

/// The leading fields of `AVPacket`.
#[repr(C)]
struct PacketPrefix {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
}

/// The leading fields of `AVFrame`.
#[repr(C)]
struct FramePrefix {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
}

extern "C" {
    fn avcodec_find_decoder(id: c_int) -> *const c_void;
    fn avcodec_alloc_context3(codec: *const c_void) -> *mut c_void;
    fn avcodec_open2(ctx: *mut c_void, codec: *const c_void, options: *mut c_void) -> c_int;
    fn avcodec_free_context(ctx: *mut *mut c_void);
    fn avcodec_send_packet(ctx: *mut c_void, pkt: *const PacketPrefix) -> c_int;
    fn avcodec_receive_frame(ctx: *mut c_void, frame: *mut FramePrefix) -> c_int;
    fn av_packet_alloc() -> *mut PacketPrefix;
    fn av_packet_free(pkt: *mut *mut PacketPrefix);
    fn av_frame_alloc() -> *mut FramePrefix;
    fn av_frame_free(frame: *mut *mut FramePrefix);
    fn av_frame_unref(frame: *mut FramePrefix);
    fn av_opt_set(obj: *mut c_void, name: *const c_char, val: *const c_char, flags: c_int)
        -> c_int;
    fn av_opt_set_int(obj: *mut c_void, name: *const c_char, val: i64, flags: c_int) -> c_int;
    fn av_log_set_level(level: c_int);
    fn avcodec_version() -> u32;
}

/// A decode failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The linked libavcodec has no H.264 decoder.
    NoDecoder,
    /// An ffmpeg allocation returned null.
    Alloc(&'static str),
    /// An ffmpeg call failed; the code is its negative `AVERROR`.
    Av(&'static str, i32),
    /// The decoder produced a pixel format other than planar YUV 4:2:0.
    PixelFormat(i32),
    /// One call's data is longer than a packet can describe.
    TooLarge(usize),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::NoDecoder => f.write_str("libavcodec has no H.264 decoder"),
            DecodeError::Alloc(what) => write!(f, "{what} returned null"),
            DecodeError::Av(what, code) => write!(f, "{what} failed with AVERROR {code}"),
            DecodeError::PixelFormat(format) => {
                write!(f, "decoder output pixel format {format}, not YUV 4:2:0")
            }
            DecodeError::TooLarge(len) => write!(f, "{len} bytes do not fit one packet"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// An H.264 decoder: Annex B data in, [`Yuv420Frame`]s out.
pub struct H264Decoder {
    ctx: *mut c_void,
    packet: *mut PacketPrefix,
    frame: *mut FramePrefix,
    // The current input with the zero padding libavcodec requires after it.
    input: Vec<u8>,
    // Parameter sets that arrived without a picture, waiting for the next
    // access unit (see `decode`).
    config: Vec<u8>,
}

impl H264Decoder {
    /// Open a decoder that uses `threads` threads (slice threading only, so
    /// a picture comes out with the call that completes it; 1 for none).
    ///
    /// # Errors
    ///
    /// Returns a [`DecodeError`] if the decoder is missing or cannot be
    /// opened.
    pub fn new(threads: u32) -> Result<Self, DecodeError> {
        // SAFETY: plain calls into libavcodec with valid arguments; every
        // returned pointer is checked before use and owned by `Self`, whose
        // `Drop` frees it. A partly built decoder is freed by that `Drop` as
        // well, because the frees accept null.
        unsafe {
            av_log_set_level(AV_LOG_ERROR);
            let codec = avcodec_find_decoder(AV_CODEC_ID_H264);
            if codec.is_null() {
                return Err(DecodeError::NoDecoder);
            }
            let mut decoder = H264Decoder {
                ctx: avcodec_alloc_context3(codec),
                packet: ptr::null_mut(),
                frame: ptr::null_mut(),
                input: Vec::new(),
                config: Vec::new(),
            };
            if decoder.ctx.is_null() {
                return Err(DecodeError::Alloc("avcodec_alloc_context3"));
            }
            // Options by name: the context's field layout differs between
            // releases, its option names do not. A failed option leaves the
            // default, which still decodes, so the results are not checked.
            av_opt_set_int(
                decoder.ctx,
                c"threads".as_ptr(),
                i64::from(threads.max(1)),
                0,
            );
            av_opt_set(decoder.ctx, c"thread_type".as_ptr(), c"slice".as_ptr(), 0);
            av_opt_set(decoder.ctx, c"flags".as_ptr(), c"+low_delay".as_ptr(), 0);
            let rc = avcodec_open2(decoder.ctx, codec, ptr::null_mut());
            if rc < 0 {
                return Err(DecodeError::Av("avcodec_open2", rc));
            }
            decoder.packet = av_packet_alloc();
            if decoder.packet.is_null() {
                return Err(DecodeError::Alloc("av_packet_alloc"));
            }
            decoder.frame = av_frame_alloc();
            if decoder.frame.is_null() {
                return Err(DecodeError::Alloc("av_frame_alloc"));
            }
            Ok(decoder)
        }
    }

    /// The linked libavcodec's version as `(major, minor, micro)`.
    #[must_use]
    pub fn library_version() -> (u32, u32, u32) {
        // SAFETY: a function without arguments or side effects.
        let v = unsafe { avcodec_version() };
        (v >> 16, (v >> 8) & 0xff, v & 0xff)
    }

    /// Decode `data` (Annex B: the codec configuration, or one access unit)
    /// and call `on_frame` for each picture it completes. Returns how many
    /// pictures that was: none for the configuration, one per access unit.
    ///
    /// The phone sends the codec configuration (the parameter sets) as a unit
    /// of its own. libavcodec rejects a packet that holds no picture
    /// (`AVERROR_INVALIDDATA`), so such a unit is kept and goes in front of
    /// the next access unit, which is where an Annex B stream has it anyway.
    ///
    /// # Errors
    ///
    /// Returns a [`DecodeError`] if libavcodec rejects the data. The decoder
    /// stays usable; later access units decode again from the next key frame.
    pub fn decode(
        &mut self,
        data: &[u8],
        on_frame: &mut dyn FnMut(&Yuv420Frame<'_>),
    ) -> Result<u32, DecodeError> {
        let has_picture = nal_starts(data)
            .iter()
            .any(|&(_, payload)| matches!(nal_type(&data[payload..]), 1 | 5));
        if !has_picture {
            self.config.extend_from_slice(data);
            return Ok(0);
        }
        let len = self.config.len() + data.len();
        let size = c_int::try_from(len).map_err(|_| DecodeError::TooLarge(len))?;
        self.input.clear();
        self.input.append(&mut self.config);
        self.input.extend_from_slice(data);
        self.input.resize(len + PADDING, 0);
        // SAFETY: `packet` and `frame` are live ffmpeg objects owned by
        // `self`. The packet borrows `self.input` (not reference counted, so
        // libavcodec copies it inside `avcodec_send_packet`) and is cleared
        // again before `input` can change. A received frame's planes stay
        // valid until `av_frame_unref`, which runs after `on_frame` returns.
        unsafe {
            (*self.packet).data = self.input.as_mut_ptr();
            (*self.packet).size = size;
            let rc = avcodec_send_packet(self.ctx, self.packet);
            (*self.packet).data = ptr::null_mut();
            (*self.packet).size = 0;
            if rc < 0 {
                return Err(DecodeError::Av("avcodec_send_packet", rc));
            }
            let mut frames = 0;
            loop {
                let rc = avcodec_receive_frame(self.ctx, self.frame);
                if rc == AVERROR_EAGAIN {
                    return Ok(frames);
                }
                if rc < 0 {
                    return Err(DecodeError::Av("avcodec_receive_frame", rc));
                }
                let result = Self::view(&*self.frame).map(|view| on_frame(&view));
                av_frame_unref(self.frame);
                result?;
                frames += 1;
            }
        }
    }

    /// Borrow a received frame's planes.
    ///
    /// # Safety
    ///
    /// `frame` must be a frame `avcodec_receive_frame` just filled and that
    /// has not been unreferenced.
    unsafe fn view(frame: &FramePrefix) -> Result<Yuv420Frame<'_>, DecodeError> {
        if frame.format != PIX_FMT_YUV420P && frame.format != PIX_FMT_YUVJ420P {
            return Err(DecodeError::PixelFormat(frame.format));
        }
        let dim = |v: c_int| usize::try_from(v).unwrap_or(0);
        let (width, height) = (dim(frame.width), dim(frame.height));
        let (y_stride, c_stride) = (dim(frame.linesize[0]), dim(frame.linesize[1]));
        let chroma_rows = height.div_ceil(2);
        // SAFETY: for planar YUV 4:2:0 libavcodec allocates `linesize[i]`
        // bytes for every row of plane `i` (full height for luma, half for
        // chroma), and the caller guarantees the frame is still referenced.
        unsafe {
            Ok(Yuv420Frame {
                width,
                height,
                y: std::slice::from_raw_parts(frame.data[0], y_stride * height),
                y_stride,
                u: std::slice::from_raw_parts(frame.data[1], c_stride * chroma_rows),
                v: std::slice::from_raw_parts(frame.data[2], c_stride * chroma_rows),
                c_stride,
            })
        }
    }
}

impl Drop for H264Decoder {
    fn drop(&mut self) {
        // SAFETY: each pointer is null or the live object this decoder owns;
        // the ffmpeg free functions accept a pointer to null.
        unsafe {
            av_frame_free(&raw mut self.frame);
            av_packet_free(&raw mut self.packet);
            avcodec_free_context(&raw mut self.ctx);
        }
    }
}

impl H264Decode for H264Decoder {
    // The trait fixes the signature; this implementation's name happens to
    // be a literal.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        "libavcodec (software)"
    }

    /// As [`H264Decoder::decode`]. No libavcodec error is fatal: the decoder
    /// stays usable and decodes again from the next key frame.
    fn decode(
        &mut self,
        data: &[u8],
        on_frame: &mut dyn FnMut(&Yuv420Frame<'_>),
    ) -> Result<u32, DecodeFault> {
        H264Decoder::decode(self, data, on_frame).map_err(|e| DecodeFault::unit(e.to_string()))
    }
}

/// The software decoder as an [`aa_video::OpenDecoder`]: each call opens a
/// new [`H264Decoder`] with `threads` threads.
#[must_use = "the opener opens nothing until a sink calls it"]
pub fn software_decoder(threads: u32) -> OpenDecoder {
    Box::new(move || match H264Decoder::new(threads) {
        Ok(decoder) => Ok(Box::new(decoder) as Box<dyn H264Decode>),
        Err(e) => Err(DecodeFault::fatal(e.to_string())),
    })
}

/// The NAL unit type of the unit that starts at `nal` (its header byte).
fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| b & 0x1f)
}

/// Cut an Annex B elementary stream into the pieces the phone sent: the codec
/// configuration (parameter sets) and then one access unit per piece.
///
/// A new piece starts at a sequence parameter set, and at a slice whose
/// `first_mb_in_slice` is 0 once the current piece already holds a slice.
/// That matches streams with one or more slices per picture and no access
/// unit delimiters, which is what Android Auto sends.
#[must_use]
pub fn split_access_units(stream: &[u8]) -> Vec<&[u8]> {
    let starts = nal_starts(stream);
    let mut pieces = Vec::new();
    let mut piece_start = starts.first().map_or(0, |s| s.0);
    let mut has_slice = false;
    let mut has_parameter_set = false;
    for &(code, payload) in &starts {
        let nal = &stream[payload..];
        let kind = nal_type(nal);
        let is_slice = kind == 1 || kind == 5;
        // first_mb_in_slice is the first Exp-Golomb value of the slice
        // header: it is 0 exactly when the first payload bit is 1.
        let first_slice = is_slice && nal.get(1).is_some_and(|b| b & 0x80 != 0);
        // Three places start a new piece: a parameter set after pictures, the
        // first slice of the next picture, and the first slice after
        // parameter sets (the phone sends the configuration on its own).
        let boundary = (has_slice && (kind == 7 || first_slice))
            || (is_slice && has_parameter_set && !has_slice);
        if boundary && code > piece_start {
            pieces.push(&stream[piece_start..code]);
            piece_start = code;
            has_slice = false;
            has_parameter_set = false;
        }
        if is_slice {
            has_slice = true;
        } else if kind == 7 || kind == 8 {
            has_parameter_set = true;
        }
    }
    if piece_start < stream.len() {
        pieces.push(&stream[piece_start..]);
    }
    pieces
}

/// Every Annex B start code in `stream`, as `(offset of the start code,
/// offset of the NAL unit header after it)`.
fn nal_starts(stream: &[u8]) -> Vec<(usize, usize)> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 {
            if stream[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
            if i + 4 <= stream.len() && stream[i + 2] == 0 && stream[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    starts
}

/// The linked library's version as text, for logs.
#[must_use]
pub fn library_version_text() -> String {
    let (major, minor, micro) = H264Decoder::library_version();
    format!("libavcodec {major}.{minor}.{micro}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use aa_session::{MediaSink, VIDEO_CHANNEL};
    use aa_video::{DecodingSink, FrameOutput};

    /// Forty generated 800x480 pictures with H.264 Baseline level 3.1.
    const SAMPLE: &[u8] = include_bytes!("../tests/data/aa-800x480-40-frames.h264");

    #[test]
    fn splits_the_sample_into_configuration_and_access_units() {
        let pieces = split_access_units(SAMPLE);
        assert_eq!(pieces.len(), 41);
        assert_eq!(pieces.iter().map(|p| p.len()).sum::<usize>(), SAMPLE.len());
        let kinds = |piece: &[u8]| {
            nal_starts(piece)
                .iter()
                .map(|&(_, payload)| nal_type(&piece[payload..]))
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(pieces[0]), [7, 8]);
        assert_eq!(kinds(pieces[1]), [5]);
        for piece in &pieces[2..] {
            assert_eq!(kinds(piece), [1]);
        }
    }

    #[test]
    fn decodes_every_access_unit_of_the_sample() {
        let mut decoder = H264Decoder::new(1).unwrap();
        let mut frames = 0;
        let mut luma_sum = 0u64;
        for piece in split_access_units(SAMPLE) {
            frames += decoder
                .decode(piece, &mut |frame| {
                    assert_eq!((frame.width, frame.height), (800, 480));
                    assert!(frame.y_stride >= 800 && frame.c_stride >= 400);
                    assert_eq!(frame.y.len(), frame.y_stride * 480);
                    assert_eq!(frame.u.len(), frame.c_stride * 240);
                    luma_sum += frame.y.iter().map(|&b| u64::from(b)).sum::<u64>();
                })
                .unwrap();
        }
        assert_eq!(frames, 40);
        assert!(luma_sum > 0, "every decoded picture was black");
    }

    struct Count(u32);
    impl FrameOutput for Count {
        fn frame(&mut self, _frame: &Yuv420Frame<'_>, _timestamp_us: Option<u64>) {
            self.0 += 1;
        }
    }

    /// A stand-in hardware decoder that takes every unit and never shows a
    /// picture.
    struct NoPictures;
    impl H264Decode for NoPictures {
        #[allow(clippy::unnecessary_literal_bound)]
        fn name(&self) -> &str {
            "stand-in hardware"
        }
        fn decode(
            &mut self,
            _data: &[u8],
            _on_frame: &mut dyn FnMut(&Yuv420Frame<'_>),
        ) -> Result<u32, DecodeFault> {
            Ok(0)
        }
    }

    struct SharedCount(std::rc::Rc<std::cell::Cell<u32>>);
    impl FrameOutput for SharedCount {
        fn frame(&mut self, frame: &Yuv420Frame<'_>, _timestamp_us: Option<u64>) {
            assert_eq!((frame.width, frame.height), (800, 480));
            self.0.set(self.0.get() + 1);
        }
    }

    /// The whole rule with the real software decoder: the hardware path
    /// shows nothing, the fall-back gets the stream from its start, and every
    /// picture of the sample reaches the one output both paths share.
    #[test]
    fn hardware_without_pictures_loses_no_picture_to_the_software_fallback() {
        use aa_video::FallbackSink;

        let shown = std::rc::Rc::new(std::cell::Cell::new(0));
        let Ok(hardware) = DecodingSink::new(
            SharedCount(std::rc::Rc::clone(&shown)),
            Box::new(|| Ok(Box::new(NoPictures) as Box<dyn H264Decode>)),
        ) else {
            panic!("the stand-in opens");
        };
        let mut sink = FallbackSink::new(
            hardware,
            Box::new(|hardware: DecodingSink<SharedCount>, _reason| {
                match DecodingSink::new(hardware.into_output(), software_decoder(1)) {
                    Ok(software) => Ok(Box::new(software) as Box<dyn MediaSink>),
                    Err((fault, _)) => Err(fault.to_string()),
                }
            }),
        );
        sink.start(VIDEO_CHANNEL, 0, 0);
        let pieces = split_access_units(SAMPLE);
        for (n, piece) in pieces.iter().enumerate() {
            sink.media(VIDEO_CHANNEL, Some(n as u64), piece);
            // Still on the hardware until the limit, then software for good.
            assert_eq!(
                sink.on_hardware(),
                (n as u64) + 1 < aa_video::NO_PICTURE_UNITS
            );
        }
        assert_eq!(shown.get(), 40);
        assert!(!sink.take_stream_restart_request());
    }

    #[test]
    fn sink_decodes_only_the_video_channel() {
        let Ok(mut sink) = DecodingSink::new(Count(0), software_decoder(1)) else {
            panic!("the software decoder opens");
        };
        let pieces = split_access_units(SAMPLE);
        sink.media(VIDEO_CHANNEL, None, pieces[0]);
        sink.media(VIDEO_CHANNEL + 1, Some(1), pieces[1]);
        assert_eq!(sink.output().0, 0);
        for (i, piece) in pieces[1..].iter().enumerate() {
            sink.media(VIDEO_CHANNEL, Some(i as u64), piece);
        }
        assert_eq!(sink.output().0, 40);
        let stats = sink.stats();
        assert_eq!((stats.frames, stats.errors), (40, 0));
    }
}
