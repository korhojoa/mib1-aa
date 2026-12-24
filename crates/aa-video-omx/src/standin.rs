//! A stand-in `OpenMAX` core for the tests: the four core entry points and
//! a component behind the IL method table, following the IL contract
//! (commands complete asynchronously through the callbacks, buffers come
//! back from another thread). Its decoder is libavcodec, so the pictures are
//! real. A [`Scenario`] makes it misbehave in the ways the client must
//! survive.

use std::collections::VecDeque;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use aa_video::{H264Decode, Yuv420Frame};
use aa_video_ffmpeg::{split_access_units, H264Decoder};

use super::il::{self, BufferHeader, Callbacks, Component, Core, Handle, OmxError, PortDefinition};
use super::{OmxConfig, OmxH264Decoder};

/// How the stand-in behaves.
#[derive(Clone, Copy, Debug)]
struct Scenario {
    complete_commands: bool,
    return_inputs: bool,
    /// Raise an error event after this many input buffers.
    error_after: Option<u32>,
    /// Keep the 640x480 output default whatever the client sets, and raise
    /// a port-settings change at the first picture.
    keep_output_default: bool,
    /// Hold every picture this long before handing it out.
    picture_delay: Duration,
}

impl Default for Scenario {
    fn default() -> Self {
        Scenario {
            complete_commands: true,
            return_inputs: true,
            error_after: None,
            keep_output_default: false,
            picture_delay: Duration::ZERO,
        }
    }
}

static SCENARIO: Mutex<Option<Scenario>> = Mutex::new(None);
static SERIAL: Mutex<()> = Mutex::new(());
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static FREED: AtomicUsize = AtomicUsize::new(0);
static HANDLES: AtomicUsize = AtomicUsize::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
struct Ptr(usize);

enum Msg {
    Command(u32, u32),
    Empty(Ptr),
    Fill(Ptr),
    Stop,
}

struct Ports {
    defs: [PortDefinition; 2],
}

// SAFETY: the pointers in a port definition are never set by the stand-in
// (always null); the definitions are plain data behind a mutex.
unsafe impl Send for Ports {}

/// The component's private part.
struct StandIn {
    tx: Sender<Msg>,
    ports: &'static Mutex<Ports>,
    worker: Option<JoinHandle<()>>,
    scenario: Scenario,
}

fn standin(handle: Handle) -> &'static mut StandIn {
    // SAFETY: the stand-in's own handle, whose private pointer it set.
    unsafe { &mut *(*handle).private_data.cast::<StandIn>() }
}

fn initial_ports() -> Ports {
    let mut input = PortDefinition::query(0);
    input.domain = il::PORT_DOMAIN_VIDEO;
    input.buffer_count_actual = 10;
    input.buffer_count_min = 2;
    input.buffer_size = 307_200;
    input.enabled = 1;
    input.video.frame_width = 176;
    input.video.frame_height = 144;
    input.video.compression_format = il::VIDEO_CODING_AVC;
    let mut output = PortDefinition::query(1);
    output.direction = 1;
    output.domain = il::PORT_DOMAIN_VIDEO;
    output.buffer_count_actual = 4;
    output.buffer_count_min = 2;
    output.buffer_size = 460_800;
    output.enabled = 1;
    output.video.frame_width = 640;
    output.video.frame_height = 480;
    output.video.stride = 640;
    output.video.slice_height = 480;
    output.video.color_format = il::COLOR_YUV420_PLANAR;
    Ports {
        defs: [input, output],
    }
}

unsafe extern "C" fn core_init() -> OmxError {
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn core_deinit() -> OmxError {
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn get_version(
    _h: Handle,
    name: *mut c_char,
    component: *mut u32,
    spec: *mut u32,
    _uuid: *mut c_void,
) -> OmxError {
    let text = b"OMX.Standin.h264.decode\0";
    // SAFETY: the client passes a 128-byte name buffer and two words.
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr().cast::<c_char>(), name, text.len());
        *component = 0x0000_0101;
        *spec = il::IL_VERSION;
    }
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn send_command(
    h: Handle,
    command: u32,
    parameter: u32,
    _d: *mut c_void,
) -> OmxError {
    let _ = standin(h).tx.send(Msg::Command(command, parameter));
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn get_parameter(h: Handle, index: u32, data: *mut c_void) -> OmxError {
    if index != il::INDEX_PARAM_PORT_DEFINITION {
        return il::OMX_ERROR_UNSUPPORTED_INDEX;
    }
    // SAFETY: the client passes a port definition.
    let wanted = unsafe { &mut *data.cast::<PortDefinition>() };
    let ports = lock(standin(h).ports);
    *wanted = ports.defs[wanted.port_index as usize];
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn set_parameter(h: Handle, index: u32, data: *mut c_void) -> OmxError {
    if index != il::INDEX_PARAM_PORT_DEFINITION {
        return il::OMX_ERROR_UNSUPPORTED_INDEX;
    }
    let me = standin(h);
    // SAFETY: the client passes a port definition.
    let given = unsafe { &*data.cast::<PortDefinition>() };
    let mut ports = lock(me.ports);
    let port = &mut ports.defs[given.port_index as usize];
    if given.port_index == 1 && me.scenario.keep_output_default {
        return il::OMX_ERROR_NONE;
    }
    port.video.frame_width = given.video.frame_width;
    port.video.frame_height = given.video.frame_height;
    if given.port_index == 1 {
        port.video.stride = i32::try_from(given.video.frame_width).unwrap_or(0);
        port.video.slice_height = given.video.frame_height;
        port.video.color_format = given.video.color_format;
        port.buffer_size = given
            .buffer_size
            .max(given.video.frame_width * given.video.frame_height * 3 / 2);
    }
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn allocate_buffer(
    _h: Handle,
    out: *mut *mut BufferHeader,
    port: u32,
    app: *mut c_void,
    size: u32,
) -> OmxError {
    let data = Box::into_raw(vec![0u8; size as usize].into_boxed_slice()).cast::<u8>();
    let header = Box::new(BufferHeader {
        size: 0,
        version: il::IL_VERSION,
        buffer: data,
        alloc_len: size,
        filled_len: 0,
        offset: 0,
        app_private: app,
        platform_private: std::ptr::null_mut(),
        input_port_private: std::ptr::null_mut(),
        output_port_private: std::ptr::null_mut(),
        mark_target: std::ptr::null_mut(),
        mark_data: std::ptr::null_mut(),
        tick_count: 0,
        timestamp: 0,
        flags: 0,
        output_port_index: port,
        input_port_index: port,
    });
    ALLOCATED.fetch_add(1, Ordering::SeqCst);
    // SAFETY: the client passes a valid out pointer.
    unsafe { *out = Box::into_raw(header) };
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn free_buffer(_h: Handle, _port: u32, header: *mut BufferHeader) -> OmxError {
    // SAFETY: a header `allocate_buffer` made, freed once.
    unsafe {
        let header = Box::from_raw(header);
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            header.buffer,
            header.alloc_len as usize,
        )));
    }
    FREED.fetch_add(1, Ordering::SeqCst);
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn empty_this_buffer(h: Handle, header: *mut BufferHeader) -> OmxError {
    let _ = standin(h).tx.send(Msg::Empty(Ptr(header as usize)));
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn fill_this_buffer(h: Handle, header: *mut BufferHeader) -> OmxError {
    let _ = standin(h).tx.send(Msg::Fill(Ptr(header as usize)));
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn get_handle(
    out: *mut Handle,
    _name: *const c_char,
    app: *mut c_void,
    callbacks: *mut Callbacks,
) -> OmxError {
    let scenario = lock(&SCENARIO).unwrap_or_default();
    let ports: &'static Mutex<Ports> = Box::leak(Box::new(Mutex::new(initial_ports())));
    let (tx, rx) = channel();
    let component = Box::into_raw(Box::new(Component {
        size: 0,
        version: il::IL_VERSION,
        private_data: std::ptr::null_mut(),
        application_private: app,
        get_component_version: Some(get_version),
        send_command: Some(send_command),
        get_parameter: Some(get_parameter),
        set_parameter: Some(set_parameter),
        get_config: None,
        set_config: None,
        get_extension_index: None,
        get_state: None,
        tunnel_request: None,
        use_buffer: None,
        allocate_buffer: Some(allocate_buffer),
        free_buffer: Some(free_buffer),
        empty_this_buffer: Some(empty_this_buffer),
        fill_this_buffer: Some(fill_this_buffer),
        set_callbacks: None,
        deinit: None,
        use_egl_image: None,
        role_enum: None,
    }));
    // SAFETY: the client's callbacks, alive as long as the handle.
    let callbacks = unsafe {
        (
            (*callbacks).event_handler,
            (*callbacks).empty_buffer_done,
            (*callbacks).fill_buffer_done,
        )
    };
    let (handle, app_data) = (Ptr(component as usize), Ptr(app as usize));
    // The decoder holds libavcodec pointers: it is made on the worker's own
    // thread.
    let thread = std::thread::spawn(move || {
        Worker {
            rx,
            handle,
            app: app_data,
            callbacks,
            ports,
            scenario,
            held: VecDeque::new(),
            frames: VecDeque::new(),
            decoder: H264Decoder::new(1).expect("libavcodec"),
            accumulated: Vec::new(),
            units: 0,
            awaiting_enable: false,
            changed: false,
        }
        .run();
    });
    let me = Box::new(StandIn {
        tx,
        ports,
        worker: Some(thread),
        scenario,
    });
    // SAFETY: the component made above.
    unsafe {
        (*component).private_data = Box::into_raw(me).cast::<c_void>();
        *out = component;
    }
    HANDLES.fetch_add(1, Ordering::SeqCst);
    il::OMX_ERROR_NONE
}

unsafe extern "C" fn free_handle(h: Handle) -> OmxError {
    // SAFETY: the stand-in's own handle, freed once.
    unsafe {
        let me = Box::from_raw((*h).private_data.cast::<StandIn>());
        let _ = me.tx.send(Msg::Stop);
        if let Some(worker) = me.worker {
            let _ = worker.join();
        }
        drop(Box::from_raw(h));
    }
    HANDLES.fetch_sub(1, Ordering::SeqCst);
    il::OMX_ERROR_NONE
}

struct Worker {
    rx: Receiver<Msg>,
    handle: Ptr,
    app: Ptr,
    callbacks: (il::EventHandler, il::BufferDone, il::BufferDone),
    ports: &'static Mutex<Ports>,
    scenario: Scenario,
    held: VecDeque<Ptr>,
    frames: VecDeque<Vec<u8>>,
    decoder: H264Decoder,
    accumulated: Vec<u8>,
    units: u32,
    awaiting_enable: bool,
    changed: bool,
}

impl Worker {
    fn event(&self, event: u32, data1: u32, data2: u32) {
        // SAFETY: the client's callback with its own handle and app data.
        unsafe {
            (self.callbacks.0)(
                self.handle.0 as Handle,
                self.app.0 as *mut c_void,
                event,
                data1,
                data2,
                std::ptr::null_mut(),
            );
        }
    }

    fn run(mut self) {
        while let Ok(message) = self.rx.recv() {
            match message {
                Msg::Stop => return,
                Msg::Command(command, parameter) => self.command(command, parameter),
                Msg::Empty(header) => self.empty(header),
                Msg::Fill(header) => {
                    self.held.push_back(header);
                    self.flush();
                }
            }
        }
    }

    fn command(&mut self, command: u32, parameter: u32) {
        if !self.scenario.complete_commands {
            return;
        }
        // Disabling the output port, and going to Idle, hands every output
        // buffer back (IL 1.1, 3.1.1.2 and 3.2.2.6).
        let to_idle = command == il::COMMAND_STATE_SET && parameter == il::STATE_IDLE;
        if to_idle {
            self.frames.clear();
        }
        if command == il::COMMAND_PORT_DISABLE || to_idle {
            while let Some(header) = self.held.pop_front() {
                // SAFETY: an output header the client gave this component.
                unsafe {
                    (*(header.0 as *mut BufferHeader)).filled_len = 0;
                    (self.callbacks.2)(
                        self.handle.0 as Handle,
                        self.app.0 as *mut c_void,
                        header.0 as *mut BufferHeader,
                    );
                }
            }
        }
        if command == il::COMMAND_PORT_ENABLE {
            self.awaiting_enable = false;
        }
        self.event(il::EVENT_CMD_COMPLETE, command, parameter);
        self.flush();
    }

    fn empty(&mut self, header: Ptr) {
        // SAFETY: an input header the client filled.
        let (data, flags) = unsafe {
            let h = &*(header.0 as *mut BufferHeader);
            (
                std::slice::from_raw_parts(h.buffer.add(h.offset as usize), h.filled_len as usize)
                    .to_vec(),
                h.flags,
            )
        };
        self.units += 1;
        self.accumulated.extend_from_slice(&data);
        if flags & il::BUFFERFLAG_ENDOFFRAME != 0 {
            let unit = std::mem::take(&mut self.accumulated);
            let mut decoded = Vec::new();
            let _ =
                H264Decoder::decode(&mut self.decoder, &unit, &mut |frame: &Yuv420Frame<'_>| {
                    decoded.push(pack(frame));
                });
            for (width, height, bytes) in decoded {
                if self.scenario.keep_output_default && !self.changed {
                    self.changed = true;
                    self.awaiting_enable = true;
                    let mut ports = lock(self.ports);
                    let out = &mut ports.defs[1];
                    out.video.frame_width = width;
                    out.video.frame_height = height;
                    out.video.stride = i32::try_from(width).unwrap_or(0);
                    out.video.slice_height = height;
                    out.buffer_size = width * height * 3 / 2;
                    drop(ports);
                    self.event(
                        il::EVENT_PORT_SETTINGS_CHANGED,
                        1,
                        il::INDEX_PARAM_PORT_DEFINITION,
                    );
                }
                self.frames.push_back(bytes);
            }
        }
        if self.scenario.error_after == Some(self.units) {
            self.event(il::EVENT_ERROR, 0x8000_1001, 0);
        }
        if self.scenario.return_inputs {
            // SAFETY: the input header, handed back.
            unsafe {
                (self.callbacks.1)(
                    self.handle.0 as Handle,
                    self.app.0 as *mut c_void,
                    header.0 as *mut BufferHeader,
                );
            }
        }
        self.flush();
    }

    fn flush(&mut self) {
        while !self.awaiting_enable && !self.frames.is_empty() && !self.held.is_empty() {
            let frame = self.frames.pop_front().unwrap_or_default();
            let header = self.held.pop_front().map_or(0, |p| p.0) as *mut BufferHeader;
            if !self.scenario.picture_delay.is_zero() {
                std::thread::sleep(self.scenario.picture_delay);
            }
            // SAFETY: an output header the client gave this component, large
            // enough for the frame (the port's buffer size).
            unsafe {
                let h = &mut *header;
                let n = frame.len().min(h.alloc_len as usize);
                std::ptr::copy_nonoverlapping(frame.as_ptr(), h.buffer, n);
                h.filled_len = u32::try_from(n).unwrap_or(0);
                h.offset = 0;
                h.flags = il::BUFFERFLAG_ENDOFFRAME;
                (self.callbacks.2)(self.handle.0 as Handle, self.app.0 as *mut c_void, header);
            }
        }
    }
}

/// A decoded frame as tightly packed I420: (width, height, bytes).
fn pack(frame: &Yuv420Frame<'_>) -> (u32, u32, Vec<u8>) {
    let mut out = Vec::with_capacity(frame.width * frame.height * 3 / 2);
    for row in 0..frame.height {
        out.extend_from_slice(&frame.y[row * frame.y_stride..row * frame.y_stride + frame.width]);
    }
    let (cw, ch) = (frame.width.div_ceil(2), frame.height.div_ceil(2));
    for plane in [frame.u, frame.v] {
        for row in 0..ch {
            out.extend_from_slice(&plane[row * frame.c_stride..row * frame.c_stride + cw]);
        }
    }
    (
        u32::try_from(frame.width).unwrap_or(0),
        u32::try_from(frame.height).unwrap_or(0),
        out,
    )
}

// Generated stream with one IDR and 39 P pictures.
const SAMPLE: &[u8] = include_bytes!("../../aa-video-ffmpeg/tests/data/aa-800x480-40-frames.h264");

fn core() -> Core {
    Core {
        init: core_init,
        deinit: core_deinit,
        get_handle,
        free_handle,
    }
}

fn config() -> OmxConfig {
    OmxConfig {
        command_timeout: Duration::from_millis(300),
        input_wait: Duration::from_millis(200),
        picture_wait: Duration::from_millis(20),
        ..OmxConfig::default()
    }
}

/// Run with `scenario`, the stand-in's counters reset, one test at a time.
fn with<R>(scenario: Scenario, test: impl FnOnce() -> R) -> R {
    let _serial = lock(&SERIAL);
    *lock(&SCENARIO) = Some(scenario);
    ALLOCATED.store(0, Ordering::SeqCst);
    FREED.store(0, Ordering::SeqCst);
    let result = test();
    *lock(&SCENARIO) = None;
    result
}

/// The luma checksum of every picture libavcodec makes of the sample.
fn reference_checksums() -> Vec<u64> {
    let mut decoder = H264Decoder::new(1).unwrap();
    let mut sums = Vec::new();
    for piece in split_access_units(SAMPLE) {
        H264Decoder::decode(&mut decoder, piece, &mut |frame| sums.push(luma_sum(frame))).unwrap();
    }
    sums
}

fn luma_sum(frame: &Yuv420Frame<'_>) -> u64 {
    (0..frame.height)
        .map(|row| {
            frame.y[row * frame.y_stride..row * frame.y_stride + frame.width]
                .iter()
                .map(|&b| u64::from(b))
                .sum::<u64>()
        })
        .sum()
}

/// Feed the sample; then give late pictures up to `drain` to arrive.
fn decode_sample(decoder: &mut OmxH264Decoder, drain: Duration) -> Vec<(usize, usize, u64)> {
    let mut seen = Vec::new();
    let mut record =
        |frame: &Yuv420Frame<'_>| seen.push((frame.width, frame.height, luma_sum(frame)));
    for piece in split_access_units(SAMPLE) {
        decoder.decode(piece, &mut record).unwrap();
    }
    let deadline = Instant::now() + drain;
    while decoder.counts.pending > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        let n = decoder.deliver(&mut record).unwrap();
        decoder.counts.pending = decoder.counts.pending.saturating_sub(u64::from(n));
    }
    seen
}

#[test]
fn the_sample_decodes_through_the_il_sequence_to_the_reference_pictures() {
    with(Scenario::default(), || {
        let mut decoder = OmxH264Decoder::open(core(), config()).unwrap();
        let seen = decode_sample(&mut decoder, Duration::from_secs(2));
        let reference = reference_checksums();
        assert_eq!(seen.len(), 40);
        assert!(seen.iter().all(|&(w, h, _)| (w, h) == (800, 480)));
        assert_eq!(seen.iter().map(|s| s.2).collect::<Vec<_>>(), reference);
        drop(decoder);
        // 10 input and 4 output buffers, all freed with the handle.
        assert_eq!(ALLOCATED.load(Ordering::SeqCst), 14);
        assert_eq!(FREED.load(Ordering::SeqCst), 14);
        assert_eq!(HANDLES.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn a_port_settings_change_before_the_first_picture_loses_no_picture() {
    let scenario = Scenario {
        keep_output_default: true,
        ..Scenario::default()
    };
    with(scenario, || {
        let mut decoder = OmxH264Decoder::open(core(), config()).unwrap();
        let seen = decode_sample(&mut decoder, Duration::from_secs(2));
        assert_eq!(seen.len(), 40);
        assert!(seen.iter().all(|&(w, h, _)| (w, h) == (800, 480)));
        assert_eq!(
            seen.iter().map(|s| s.2).collect::<Vec<_>>(),
            reference_checksums()
        );
        drop(decoder);
        // The first 4 output buffers were replaced by 4 new ones.
        assert_eq!(ALLOCATED.load(Ordering::SeqCst), 18);
        assert_eq!(FREED.load(Ordering::SeqCst), 18);
    });
}

#[test]
fn a_command_that_is_never_completed_fails_the_open_within_its_bound() {
    let scenario = Scenario {
        complete_commands: false,
        ..Scenario::default()
    };
    with(scenario, || {
        let started = Instant::now();
        let Err(fault) = OmxH264Decoder::open(core(), config()) else {
            panic!("opened");
        };
        assert!(fault.fatal);
        assert!(
            fault
                .message
                .contains("Loaded -> Idle: not completed within 300 ms"),
            "{fault}"
        );
        // Open waits 300 ms, teardown two more bounded waits of 300 ms.
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
    });
}

#[test]
fn input_buffers_that_never_come_back_are_a_fatal_fault_within_the_bound() {
    let scenario = Scenario {
        return_inputs: false,
        ..Scenario::default()
    };
    with(scenario, || {
        let mut decoder = OmxH264Decoder::open(core(), config()).unwrap();
        let pieces = split_access_units(SAMPLE);
        let mut fault = None;
        for piece in &pieces {
            let started = Instant::now();
            if let Err(f) = decoder.decode(piece, &mut |_| {}) {
                assert!(started.elapsed() < Duration::from_millis(400));
                fault = Some(f);
                break;
            }
        }
        let fault = fault.expect("a fault once the 10 input buffers are used up");
        assert!(fault.fatal);
        assert!(
            fault.message.contains("no input buffer returned"),
            "{fault}"
        );
    });
}

#[test]
fn an_error_event_in_mid_stream_is_a_fatal_fault() {
    let scenario = Scenario {
        error_after: Some(5),
        ..Scenario::default()
    };
    with(scenario, || {
        let mut decoder = OmxH264Decoder::open(core(), config()).unwrap();
        let mut result = Ok(0);
        for piece in split_access_units(SAMPLE).iter().take(8) {
            result = decoder.decode(piece, &mut |_| {});
            if result.is_err() {
                break;
            }
        }
        let fault = result.expect_err("the error event is reported");
        assert!(fault.fatal);
        assert!(fault.message.contains("error event 0x80001001"), "{fault}");
    });
}

#[test]
fn late_pictures_do_not_hold_the_caller_and_still_arrive() {
    let scenario = Scenario {
        picture_delay: Duration::from_millis(30),
        ..Scenario::default()
    };
    with(scenario, || {
        let mut decoder = OmxH264Decoder::open(core(), config()).unwrap();
        let mut longest = Duration::ZERO;
        let mut seen = 0;
        for piece in split_access_units(SAMPLE) {
            let started = Instant::now();
            seen += decoder.decode(piece, &mut |_| {}).unwrap();
            longest = longest.max(started.elapsed());
        }
        // Each call waits at most the 20 ms picture wait (plus scheduling).
        assert!(longest < Duration::from_millis(60), "{longest:?}");
        let deadline = Instant::now() + Duration::from_secs(3);
        while decoder.counts.pending > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            let n = decoder.deliver(&mut |_| {}).unwrap();
            decoder.counts.pending = decoder.counts.pending.saturating_sub(u64::from(n));
            seen += n;
        }
        assert_eq!(seen, 40);
    });
}

#[test]
fn two_decoders_open_and_close_one_after_the_other() {
    with(Scenario::default(), || {
        for _ in 0..2 {
            let mut decoder = OmxH264Decoder::open(core(), config()).unwrap();
            assert_eq!(
                decode_sample(&mut decoder, Duration::from_secs(2)).len(),
                40
            );
        }
        assert_eq!(ALLOCATED.load(Ordering::SeqCst), 28);
        assert_eq!(FREED.load(Ordering::SeqCst), 28);
        assert_eq!(HANDLES.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn a_missing_library_is_a_fatal_fault_that_names_it() {
    let open = super::hardware_decoder(OmxConfig {
        library: String::from("libnot-there-omx.so"),
        ..OmxConfig::default()
    });
    let mut open = open;
    let Err(fault) = open() else {
        panic!("opened");
    };
    assert!(fault.fatal);
    assert!(fault.message.contains("libnot-there-omx.so"), "{fault}");
}
