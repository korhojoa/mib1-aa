//! Hardware H.264 decode on the first-generation MIB High unit: a client of
//! the unit's `OpenMAX` IL core (`libnvomx.so`, component
//! `OMX.Nvidia.h264.decode`) behind [`aa_video::H264Decode`].
//!
//! What the client relies on is in `docs/MHIG-OMX-DECODE.md`: the IL version
//! word, the structure layouts, the decoder's ports (0: H.264 in, 1: planar
//! YUV 4:2:0 out). The library is opened at run time, so the binary loads on
//! machines without it; [`hardware_decoder`] then fails with a message and
//! the receiver decodes with libavcodec instead.
//!
//! Every wait on the component is bounded. A command that is not completed
//! in time, an input buffer that is not returned in time, an error event or
//! a failed call is a fatal [`DecodeFault`]: the receiver gives the hardware
//! decoder up. A picture that is not ready within [`OmxConfig::picture_wait`]
//! is not a fault; it comes with a later call.
//!
//! Callbacks arrive on the component's threads. They only queue what they
//! got and wake the caller; every call into the component is made from the
//! thread that calls [`aa_video::H264Decode::decode`].

mod il;

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fmt;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aa_video::{DecodeFault, H264Decode, OpenDecoder, Yuv420Frame};

use il::{
    BufferHeader, Callbacks, Core, Handle, OmxError, PortDefinition, BUFFERFLAG_CODECCONFIG,
    BUFFERFLAG_ENDOFFRAME, COLOR_YUV420_PACKED_PLANAR, COLOR_YUV420_PLANAR,
    COLOR_YUV420_SEMI_PLANAR, COMMAND_PORT_DISABLE, COMMAND_PORT_ENABLE, COMMAND_STATE_SET,
    EVENT_CMD_COMPLETE, EVENT_ERROR, EVENT_PORT_SETTINGS_CHANGED, INDEX_PARAM_PORT_DEFINITION,
    OMX_ERROR_NONE, PORT_DOMAIN_VIDEO, STATE_EXECUTING, STATE_IDLE, STATE_LOADED, VIDEO_CODING_AVC,
};

/// Settings of an [`OmxH264Decoder`].
#[derive(Clone, Debug)]
pub struct OmxConfig {
    /// The `OpenMAX` core library, opened with `dlopen`.
    pub library: String,
    /// The decoder component.
    pub component: String,
    /// Picture size set on both ports before the decoder starts (the
    /// component's default is 640x480).
    pub width: u32,
    pub height: u32,
    /// Bound of every command (state change, port disable or enable).
    pub command_timeout: Duration,
    /// Bound of the wait for a free input buffer.
    pub input_wait: Duration,
    /// How long `decode` waits for the picture of the unit it was given
    /// before it returns without it.
    pub picture_wait: Duration,
}

impl Default for OmxConfig {
    fn default() -> Self {
        OmxConfig {
            library: String::from("libnvomx.so"),
            component: String::from("OMX.Nvidia.h264.decode"),
            width: 800,
            height: 480,
            // A state change allocates and maps buffers in the driver; 2 s is
            // far above anything an IL component should need and short
            // enough that the fall-back takes over in a session.
            command_timeout: Duration::from_secs(2),
            input_wait: Duration::from_millis(500),
            // Below one picture interval at 60 pictures a second.
            picture_wait: Duration::from_millis(12),
        }
    }
}

/// The hardware decoder as an [`aa_video::OpenDecoder`]: each call opens a
/// new decoder (a new component) with `config`.
#[must_use = "the opener opens nothing until a sink calls it"]
pub fn hardware_decoder(config: OmxConfig) -> OpenDecoder {
    Box::new(move || {
        let core = load_core(&config.library).map_err(DecodeFault::fatal)?;
        OmxH264Decoder::open(core, config.clone())
            .map(|d| Box::new(d) as Box<dyn aa_video::H264Decode>)
    })
}

fn log(text: fmt::Arguments<'_>) {
    aa_session::diagnostic("video", format_args!("omx: {text}"));
}

// dlfcn.h (the same values on QNX 6.5 and Linux).
const RTLD_NOW: c_int = 0x0002;
const RTLD_GLOBAL: c_int = 0x0100;

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

fn dl_error() -> String {
    // SAFETY: dlerror returns null or a NUL-terminated string.
    let text = unsafe { dlerror() };
    if text.is_null() {
        String::from("unknown error")
    } else {
        // SAFETY: checked non-null above.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Opens the core library once per process and returns its entry points.
/// The library stays loaded (its threads may outlive a decoder).
fn load_core(library: &str) -> Result<Core, String> {
    static CORE: Mutex<Option<(String, Core)>> = Mutex::new(None);
    let mut cached = CORE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((path, core)) = cached.as_ref() {
        if path == library {
            return Ok(*core);
        }
    }
    let name = CString::new(library).map_err(|_| format!("{library:?} contains a NUL byte"))?;
    // SAFETY: a NUL-terminated name; the result is checked.
    let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
    if handle.is_null() {
        return Err(format!("dlopen {library}: {}", dl_error()));
    }
    let symbol = |name: &CStr| -> Result<*mut c_void, String> {
        // SAFETY: a live handle and a NUL-terminated name.
        let address = unsafe { dlsym(handle, name.as_ptr()) };
        if address.is_null() {
            Err(format!(
                "{library}: no {}: {}",
                name.to_string_lossy(),
                dl_error()
            ))
        } else {
            Ok(address)
        }
    };
    // SAFETY: the symbols are the IL core functions of the standard, whose
    // signatures `Core` declares.
    let core = unsafe {
        Core {
            init: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> OmxError>(symbol(
                c"OMX_Init",
            )?),
            deinit: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> OmxError>(symbol(
                c"OMX_Deinit",
            )?),
            get_handle: std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(
                    *mut Handle,
                    *const c_char,
                    *mut c_void,
                    *mut Callbacks,
                ) -> OmxError,
            >(symbol(c"OMX_GetHandle")?),
            free_handle: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Handle) -> OmxError>(
                symbol(c"OMX_FreeHandle")?,
            ),
        }
    };
    log(format_args!("loaded {library}"));
    *cached = Some((library.to_owned(), core));
    Ok(core)
}

/// A buffer header pointer that may move between threads (the component
/// owns the header; this side only passes it back).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Hdr(*mut BufferHeader);
// SAFETY: the pointer is only dereferenced on the decoding thread while the
// component has handed the buffer back.
unsafe impl Send for Hdr {}

#[derive(Default)]
struct Events {
    /// Commands the component reported complete: (command, parameter).
    completed: Vec<(u32, u32)>,
    /// The first error event: (error code, detail).
    error: Option<(u32, u32)>,
    settings_changed: bool,
    free_inputs: VecDeque<Hdr>,
    filled: VecDeque<Hdr>,
    /// Output buffers the component holds.
    outputs_out: usize,
}

/// What the callbacks and the decoding thread share.
struct Shared {
    events: Mutex<Events>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Events> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until `ready` holds or `timeout` passes; true when it holds.
    fn wait(&self, timeout: Duration, mut ready: impl FnMut(&mut Events) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut events = self.lock();
        loop {
            if ready(&mut events) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            events = self
                .changed
                .wait_timeout(events, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

unsafe extern "C" fn on_event(
    _component: Handle,
    app: *mut c_void,
    event: u32,
    data1: u32,
    data2: u32,
    _data: *mut c_void,
) -> OmxError {
    // SAFETY: `app` is the `Shared` the decoder passed to OMX_GetHandle and
    // keeps alive until the handle is freed.
    let shared = unsafe { &*(app as *const Shared) };
    let mut events = shared.lock();
    match event {
        EVENT_CMD_COMPLETE => events.completed.push((data1, data2)),
        EVENT_ERROR => {
            events.error.get_or_insert((data1, data2));
        }
        EVENT_PORT_SETTINGS_CHANGED if data1 == 1 => events.settings_changed = true,
        _ => {}
    }
    drop(events);
    shared.changed.notify_all();
    OMX_ERROR_NONE
}

unsafe extern "C" fn on_empty_done(
    _c: Handle,
    app: *mut c_void,
    header: *mut BufferHeader,
) -> OmxError {
    // SAFETY: as in `on_event`.
    let shared = unsafe { &*(app as *const Shared) };
    shared.lock().free_inputs.push_back(Hdr(header));
    shared.changed.notify_all();
    OMX_ERROR_NONE
}

unsafe extern "C" fn on_fill_done(
    _c: Handle,
    app: *mut c_void,
    header: *mut BufferHeader,
) -> OmxError {
    // SAFETY: as in `on_event`.
    let shared = unsafe { &*(app as *const Shared) };
    let mut events = shared.lock();
    events.outputs_out = events.outputs_out.saturating_sub(1);
    events.filled.push_back(Hdr(header));
    drop(events);
    shared.changed.notify_all();
    OMX_ERROR_NONE
}

/// The NAL unit types in `data` (Annex B) include a coded slice.
fn has_picture(data: &[u8]) -> bool {
    let mut zeros = 0;
    for (i, &byte) in data.iter().enumerate() {
        if byte == 0 {
            zeros += 1;
            continue;
        }
        if byte == 1 && zeros >= 2 {
            if let Some(&header) = data.get(i + 1) {
                if matches!(header & 0x1f, 1 | 5) {
                    return true;
                }
            }
        }
        zeros = 0;
    }
    false
}

/// Running numbers, for the log.
#[derive(Default)]
struct Counts {
    units: u64,
    pictures: u64,
    pending: u64,
}

/// An `OpenMAX` H.264 decoder component in the Executing state.
pub struct OmxH264Decoder {
    core: Core,
    handle: Handle,
    shared: *const Shared,
    _callbacks: Box<Callbacks>,
    config: OmxConfig,
    inputs: Vec<Hdr>,
    outputs: Vec<Hdr>,
    output: PortDefinition,
    executing: bool,
    counts: Counts,
    first_picture_unit: Option<Instant>,
    first_picture_logged: bool,
    scratch: Vec<u8>,
    name: String,
}

const PORT_IN: u32 = 0;
const PORT_OUT: u32 = 1;

/// Progress lines after this many units, then every `COUNTS_EVERY`.
const COUNTS_FIRST: u64 = 300;
const COUNTS_EVERY: u64 = 3600;

fn check(step: &str, rc: OmxError) -> Result<(), DecodeFault> {
    if rc == OMX_ERROR_NONE {
        Ok(())
    } else {
        Err(DecodeFault::fatal(format!(
            "{step} failed with OMX error 0x{rc:08x}"
        )))
    }
}

impl OmxH264Decoder {
    /// Create the component with `core`, configure both ports and bring it
    /// to Executing.
    ///
    /// # Errors
    ///
    /// A fatal [`DecodeFault`] naming the step that failed; what was set up
    /// is undone.
    pub(crate) fn open(core: Core, config: OmxConfig) -> Result<Self, DecodeFault> {
        let started = Instant::now();
        // SAFETY: an IL core entry point without arguments.
        check("OMX_Init", unsafe { (core.init)() })?;
        let shared = Box::into_raw(Box::new(Shared {
            events: Mutex::new(Events::default()),
            changed: Condvar::new(),
        }));
        let mut callbacks = Box::new(Callbacks {
            event_handler: on_event,
            empty_buffer_done: on_empty_done,
            fill_buffer_done: on_fill_done,
        });
        let name = CString::new(config.component.clone())
            .map_err(|_| DecodeFault::fatal("component name contains a NUL byte"))?;
        let mut handle: Handle = std::ptr::null_mut();
        // SAFETY: valid out pointer, name, app data and callbacks; the last
        // two stay alive as long as the handle.
        let rc = unsafe {
            (core.get_handle)(
                &raw mut handle,
                name.as_ptr(),
                shared.cast::<c_void>(),
                &raw mut *callbacks,
            )
        };
        if rc != OMX_ERROR_NONE || handle.is_null() {
            // SAFETY: no handle refers to `shared`; balance OMX_Init.
            unsafe {
                drop(Box::from_raw(shared));
                (core.deinit)();
            }
            return Err(DecodeFault::fatal(format!(
                "OMX_GetHandle({}) failed with OMX error 0x{rc:08x}",
                config.component
            )));
        }
        let mut decoder = OmxH264Decoder {
            core,
            handle,
            shared,
            _callbacks: callbacks,
            name: config.component.clone(),
            config,
            inputs: Vec::new(),
            outputs: Vec::new(),
            output: PortDefinition::query(PORT_OUT),
            executing: false,
            counts: Counts::default(),
            first_picture_unit: None,
            first_picture_logged: false,
            scratch: Vec::new(),
        };
        match decoder.start() {
            Ok(()) => {
                log(format_args!(
                    "{} executing after {} ms",
                    decoder.name,
                    started.elapsed().as_millis()
                ));
                Ok(decoder)
            }
            Err(fault) => {
                log(format_args!("setup failed: {fault}; undoing it"));
                Err(fault)
            }
        }
    }

    fn shared(&self) -> &Shared {
        // SAFETY: alive until `Drop` frees it after the handle.
        unsafe { &*self.shared }
    }

    fn component(&self) -> &il::Component {
        // SAFETY: a live handle from OMX_GetHandle.
        unsafe { &*self.handle }
    }

    fn get_port(&self, port: u32) -> Result<PortDefinition, DecodeFault> {
        let mut definition = PortDefinition::query(port);
        let get = self
            .component()
            .get_parameter
            .ok_or_else(|| DecodeFault::fatal("component has no GetParameter"))?;
        // SAFETY: a live handle and a definition of the size it states.
        let rc = unsafe {
            get(
                self.handle,
                INDEX_PARAM_PORT_DEFINITION,
                (&raw mut definition).cast::<c_void>(),
            )
        };
        check(&format!("GetParameter(port definition {port})"), rc)?;
        Ok(definition)
    }

    fn set_port(&self, definition: &mut PortDefinition) -> Result<(), DecodeFault> {
        let set = self
            .component()
            .set_parameter
            .ok_or_else(|| DecodeFault::fatal("component has no SetParameter"))?;
        // SAFETY: as in `get_port`.
        let rc = unsafe {
            set(
                self.handle,
                INDEX_PARAM_PORT_DEFINITION,
                std::ptr::from_mut(definition).cast::<c_void>(),
            )
        };
        check(
            &format!("SetParameter(port definition {})", definition.port_index),
            rc,
        )
    }

    fn command(&self, command: u32, parameter: u32) -> Result<(), DecodeFault> {
        let send = self
            .component()
            .send_command
            .ok_or_else(|| DecodeFault::fatal("component has no SendCommand"))?;
        // SAFETY: a live handle; no command data.
        let rc = unsafe { send(self.handle, command, parameter, std::ptr::null_mut()) };
        check(&format!("SendCommand({command}, {parameter})"), rc)
    }

    /// Wait for the completion of `(command, parameter)`.
    fn complete(&self, command: u32, parameter: u32, what: &str) -> Result<(), DecodeFault> {
        let started = Instant::now();
        let mut error = None;
        let done = self.shared().wait(self.config.command_timeout, |events| {
            if let Some(found) = events.error {
                error = Some(found);
                return true;
            }
            if let Some(at) = events
                .completed
                .iter()
                .position(|&c| c == (command, parameter))
            {
                events.completed.remove(at);
                return true;
            }
            false
        });
        if let Some((code, detail)) = error {
            return Err(DecodeFault::fatal(format!(
                "{what}: error event 0x{code:08x} (detail {detail})"
            )));
        }
        if !done {
            return Err(DecodeFault::fatal(format!(
                "{what}: not completed within {} ms",
                self.config.command_timeout.as_millis()
            )));
        }
        log(format_args!(
            "{what} in {} ms",
            started.elapsed().as_millis()
        ));
        Ok(())
    }

    fn allocate(&self, port: u32, count: u32, size: u32) -> Result<Vec<Hdr>, DecodeFault> {
        let allocate = self
            .component()
            .allocate_buffer
            .ok_or_else(|| DecodeFault::fatal("component has no AllocateBuffer"))?;
        let mut buffers = Vec::new();
        for n in 0..count {
            let mut header: *mut BufferHeader = std::ptr::null_mut();
            // SAFETY: a live handle and a valid out pointer.
            let rc = unsafe {
                allocate(
                    self.handle,
                    &raw mut header,
                    port,
                    std::ptr::null_mut(),
                    size,
                )
            };
            if rc != OMX_ERROR_NONE || header.is_null() {
                for buffer in buffers {
                    self.free(port, buffer);
                }
                return Err(DecodeFault::fatal(format!(
                    "AllocateBuffer(port {port}, buffer {n} of {count}, {size} bytes) failed with OMX error 0x{rc:08x}"
                )));
            }
            buffers.push(Hdr(header));
        }
        Ok(buffers)
    }

    fn free(&self, port: u32, buffer: Hdr) {
        if let Some(free) = self.component().free_buffer {
            // SAFETY: a header this component allocated, not in use.
            let rc = unsafe { free(self.handle, port, buffer.0) };
            if rc != OMX_ERROR_NONE {
                log(format_args!(
                    "FreeBuffer(port {port}) failed with OMX error 0x{rc:08x}"
                ));
            }
        }
    }

    fn fill(&self, buffer: Hdr) -> Result<(), DecodeFault> {
        let fill = self
            .component()
            .fill_this_buffer
            .ok_or_else(|| DecodeFault::fatal("component has no FillThisBuffer"))?;
        // SAFETY: a header of the output port, handed back by the component.
        unsafe {
            (*buffer.0).filled_len = 0;
            (*buffer.0).offset = 0;
            (*buffer.0).flags = 0;
        }
        self.shared().lock().outputs_out += 1;
        // SAFETY: as above.
        let rc = unsafe { fill(self.handle, buffer.0) };
        if rc != OMX_ERROR_NONE {
            self.shared().lock().outputs_out -= 1;
        }
        check("FillThisBuffer", rc)
    }

    fn check_output_format(definition: &PortDefinition) -> Result<(), DecodeFault> {
        match definition.video.color_format {
            COLOR_YUV420_PLANAR | COLOR_YUV420_PACKED_PLANAR | COLOR_YUV420_SEMI_PLANAR => Ok(()),
            other => Err(DecodeFault::fatal(format!(
                "output colour format {other} (0x{other:x}) is not one this client reads (19, 20, 21)"
            ))),
        }
    }

    fn start(&mut self) -> Result<(), DecodeFault> {
        if let Some(get_version) = self.component().get_component_version {
            let mut name = [0 as c_char; 128];
            let (mut component_version, mut spec_version) = (0u32, 0u32);
            let mut uuid = [0u8; 128];
            // SAFETY: buffers of the sizes the standard specifies.
            let rc = unsafe {
                get_version(
                    self.handle,
                    name.as_mut_ptr(),
                    &raw mut component_version,
                    &raw mut spec_version,
                    uuid.as_mut_ptr().cast::<c_void>(),
                )
            };
            if rc == OMX_ERROR_NONE {
                // SAFETY: the component wrote a NUL-terminated name.
                let name = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy();
                log(format_args!(
                    "{name}: component version 0x{component_version:08x}, IL version 0x{spec_version:08x}"
                ));
            }
        }
        let (width, height) = (self.config.width, self.config.height);

        let mut input = self.get_port(PORT_IN)?;
        log(format_args!("as created: {}", input.describe()));
        if input.domain != PORT_DOMAIN_VIDEO {
            return Err(DecodeFault::fatal(format!(
                "port 0 is not a video port (domain {})",
                input.domain
            )));
        }
        input.video.frame_width = width;
        input.video.frame_height = height;
        input.video.compression_format = VIDEO_CODING_AVC;
        self.set_port(&mut input)?;
        let input = self.get_port(PORT_IN)?;

        let mut output = self.get_port(PORT_OUT)?;
        log(format_args!("as created: {}", output.describe()));
        output.video.frame_width = width;
        output.video.frame_height = height;
        output.video.stride = i32::try_from(width).unwrap_or(0);
        output.video.slice_height = height;
        output.video.color_format = COLOR_YUV420_PLANAR;
        output.buffer_size = output.buffer_size.max(width * height * 3 / 2);
        self.set_port(&mut output)?;
        let output = self.get_port(PORT_OUT)?;
        log(format_args!("set: {}", input.describe()));
        log(format_args!("set: {}", output.describe()));
        Self::check_output_format(&output)?;
        self.output = output;

        self.command(COMMAND_STATE_SET, STATE_IDLE)?;
        self.inputs = self.allocate(PORT_IN, input.buffer_count_actual, input.buffer_size)?;
        self.outputs = self.allocate(PORT_OUT, output.buffer_count_actual, output.buffer_size)?;
        self.shared()
            .lock()
            .free_inputs
            .extend(self.inputs.iter().copied());
        self.complete(COMMAND_STATE_SET, STATE_IDLE, "Loaded -> Idle")?;
        self.command(COMMAND_STATE_SET, STATE_EXECUTING)?;
        self.complete(COMMAND_STATE_SET, STATE_EXECUTING, "Idle -> Executing")?;
        self.executing = true;
        for buffer in self.outputs.clone() {
            self.fill(buffer)?;
        }
        Ok(())
    }

    /// The output port's settings changed (a new picture size): take its
    /// buffers back, read the new definition, and give it new buffers.
    fn reconfigure_output(&mut self) -> Result<(), DecodeFault> {
        log(format_args!(
            "port settings changed on the output; reconfiguring"
        ));
        self.command(COMMAND_PORT_DISABLE, PORT_OUT)?;
        let returned = self.shared().wait(self.config.command_timeout, |events| {
            events.outputs_out == 0
        });
        if !returned {
            return Err(DecodeFault::fatal(format!(
                "output port disable: buffers not returned within {} ms",
                self.config.command_timeout.as_millis()
            )));
        }
        self.shared().lock().filled.clear();
        for buffer in std::mem::take(&mut self.outputs) {
            self.free(PORT_OUT, buffer);
        }
        self.complete(COMMAND_PORT_DISABLE, PORT_OUT, "output port disable")?;
        let output = self.get_port(PORT_OUT)?;
        log(format_args!("new: {}", output.describe()));
        Self::check_output_format(&output)?;
        self.command(COMMAND_PORT_ENABLE, PORT_OUT)?;
        self.outputs = self.allocate(PORT_OUT, output.buffer_count_actual, output.buffer_size)?;
        self.complete(COMMAND_PORT_ENABLE, PORT_OUT, "output port enable")?;
        self.output = output;
        for buffer in self.outputs.clone() {
            self.fill(buffer)?;
        }
        Ok(())
    }

    /// A fatal fault if the component reported an error, and the output
    /// reconfigured if its settings changed.
    fn service(&mut self) -> Result<(), DecodeFault> {
        let (error, changed) = {
            let mut events = self.shared().lock();
            (events.error, std::mem::take(&mut events.settings_changed))
        };
        if let Some((code, detail)) = error {
            return Err(DecodeFault::fatal(format!(
                "error event 0x{code:08x} (detail {detail})"
            )));
        }
        if changed {
            self.reconfigure_output()?;
        }
        Ok(())
    }

    fn take_free_input(&self) -> Result<Hdr, DecodeFault> {
        let mut taken = None;
        let mut error = None;
        self.shared().wait(self.config.input_wait, |events| {
            if events.error.is_some() {
                error = events.error;
                return true;
            }
            taken = events.free_inputs.pop_front();
            taken.is_some()
        });
        if let Some((code, detail)) = error {
            return Err(DecodeFault::fatal(format!(
                "error event 0x{code:08x} (detail {detail})"
            )));
        }
        taken.ok_or_else(|| {
            DecodeFault::fatal(format!(
                "no input buffer returned by the decoder within {} ms",
                self.config.input_wait.as_millis()
            ))
        })
    }

    fn feed(&mut self, data: &[u8], picture: bool) -> Result<(), DecodeFault> {
        let empty = self
            .component()
            .empty_this_buffer
            .ok_or_else(|| DecodeFault::fatal("component has no EmptyThisBuffer"))?;
        let mut rest = data;
        loop {
            let buffer = self.take_free_input()?;
            // SAFETY: an input header handed back by the component; its
            // buffer has `alloc_len` bytes.
            let header = unsafe { &mut *buffer.0 };
            let room = header.alloc_len as usize;
            if room == 0 {
                return Err(DecodeFault::fatal("input buffer of 0 bytes"));
            }
            let (chunk, after) = rest.split_at(rest.len().min(room));
            // SAFETY: `chunk.len()` <= `alloc_len`.
            unsafe { std::ptr::copy_nonoverlapping(chunk.as_ptr(), header.buffer, chunk.len()) };
            header.filled_len = u32::try_from(chunk.len()).unwrap_or(0);
            header.offset = 0;
            header.timestamp = i64::try_from(self.counts.units).unwrap_or(0) * 16_667;
            header.flags = if after.is_empty() {
                BUFFERFLAG_ENDOFFRAME
            } else {
                0
            } | if picture { 0 } else { BUFFERFLAG_CODECCONFIG };
            // SAFETY: as above.
            let rc = unsafe { empty(self.handle, buffer.0) };
            if rc != OMX_ERROR_NONE {
                self.shared().lock().free_inputs.push_back(buffer);
                return check("EmptyThisBuffer", rc);
            }
            rest = after;
            if rest.is_empty() {
                return Ok(());
            }
        }
    }

    /// Hand every filled output buffer to `on_frame` and back to the
    /// component. Returns the number of pictures.
    fn deliver(&mut self, on_frame: &mut dyn FnMut(&Yuv420Frame<'_>)) -> Result<u32, DecodeFault> {
        let mut pictures = 0;
        loop {
            let next = self.shared().lock().filled.pop_front();
            let Some(buffer) = next else {
                return Ok(pictures);
            };
            // SAFETY: an output header handed back by the component.
            let header = unsafe { &*buffer.0 };
            if header.filled_len > 0 {
                // SAFETY: the component filled `filled_len` bytes from
                // `offset`.
                let data = unsafe {
                    std::slice::from_raw_parts(
                        header.buffer.add(header.offset as usize),
                        header.filled_len as usize,
                    )
                };
                if self.show(data, on_frame) {
                    pictures += 1;
                }
            }
            self.fill(buffer)?;
        }
    }

    /// Present one output buffer as a [`Yuv420Frame`]. False when it is too
    /// short for the port's picture.
    fn show(&mut self, data: &[u8], on_frame: &mut dyn FnMut(&Yuv420Frame<'_>)) -> bool {
        let video = &self.output.video;
        let width = video.frame_width as usize;
        let height = video.frame_height as usize;
        let stride = usize::try_from(video.stride)
            .ok()
            .filter(|&s| s >= width)
            .unwrap_or(width);
        let slice = (video.slice_height as usize).max(height);
        let luma = stride * slice;
        let chroma_rows = height.div_ceil(2);
        if video.color_format == COLOR_YUV420_SEMI_PLANAR {
            {
                // NV12: one plane of interleaved U and V after the luma.
                if data.len() < luma + stride * chroma_rows {
                    return false;
                }
                let c_stride = width.div_ceil(2);
                self.scratch.resize(c_stride * chroma_rows * 2, 0);
                let (u, v) = self.scratch.split_at_mut(c_stride * chroma_rows);
                for row in 0..chroma_rows {
                    let line = &data[luma + row * stride..];
                    for col in 0..c_stride {
                        u[row * c_stride + col] = line[2 * col];
                        v[row * c_stride + col] = line[2 * col + 1];
                    }
                }
                on_frame(&Yuv420Frame {
                    width,
                    height,
                    y: &data[..stride * height],
                    y_stride: stride,
                    u,
                    v,
                    c_stride,
                });
            }
        } else {
            {
                // Planar: the U plane, then the V plane, each with half the
                // stride and half the slice height.
                let c_stride = stride / 2;
                let c_plane = c_stride * (slice / 2);
                if data.len() < luma + c_plane + c_stride * chroma_rows {
                    return false;
                }
                on_frame(&Yuv420Frame {
                    width,
                    height,
                    y: &data[..stride * height],
                    y_stride: stride,
                    u: &data[luma..luma + c_stride * chroma_rows],
                    v: &data[luma + c_plane..luma + c_plane + c_stride * chroma_rows],
                    c_stride,
                });
            }
        }
        true
    }

    fn teardown(&mut self) -> bool {
        let mut clean = true;
        if self.executing {
            self.executing = false;
            let _ = self.command(COMMAND_STATE_SET, STATE_IDLE);
            if let Err(fault) = self.complete(COMMAND_STATE_SET, STATE_IDLE, "Executing -> Idle") {
                log(format_args!("teardown: {fault}"));
                clean = false;
            }
        }
        // In Idle the component has handed every buffer back. One it still
        // holds must not be freed under it: then nothing is freed, and the
        // buffers and the callback state are left allocated.
        let inputs = self.inputs.len();
        let all_back = self.shared().wait(self.config.command_timeout, |events| {
            events.outputs_out == 0 && events.free_inputs.len() >= inputs
        });
        if !all_back {
            let events = self.shared().lock();
            log(format_args!(
                "teardown: the decoder still holds {} output and {} input buffer(s); they are not freed",
                events.outputs_out,
                inputs.saturating_sub(events.free_inputs.len())
            ));
            drop(events);
            self.inputs.clear();
            self.outputs.clear();
            clean = false;
        }
        self.shared().lock().filled.clear();
        if !self.inputs.is_empty() || !self.outputs.is_empty() {
            let _ = self.command(COMMAND_STATE_SET, STATE_LOADED);
            for buffer in std::mem::take(&mut self.inputs) {
                self.free(PORT_IN, buffer);
            }
            for buffer in std::mem::take(&mut self.outputs) {
                self.free(PORT_OUT, buffer);
            }
            if let Err(fault) = self.complete(COMMAND_STATE_SET, STATE_LOADED, "Idle -> Loaded") {
                log(format_args!("teardown: {fault}"));
                clean = false;
            }
        }
        // SAFETY: the handle from OMX_GetHandle, freed once.
        let rc = unsafe { (self.core.free_handle)(self.handle) };
        if rc != OMX_ERROR_NONE {
            log(format_args!(
                "OMX_FreeHandle failed with OMX error 0x{rc:08x}"
            ));
            clean = false;
        }
        // SAFETY: balances the OMX_Init of `open`.
        unsafe { (self.core.deinit)() };
        clean
    }
}

impl H264Decode for OmxH264Decoder {
    fn name(&self) -> &str {
        &self.name
    }

    fn decode(
        &mut self,
        data: &[u8],
        on_frame: &mut dyn FnMut(&Yuv420Frame<'_>),
    ) -> Result<u32, DecodeFault> {
        self.service()?;
        let picture = has_picture(data);
        self.feed(data, picture)?;
        self.counts.units += 1;
        if picture {
            self.counts.pending += 1;
            self.first_picture_unit.get_or_insert_with(Instant::now);
        }
        let mut pictures = self.deliver(on_frame)?;
        if pictures == 0 && self.counts.pending > 0 {
            // Give the picture of this unit a moment to come out.
            self.shared().wait(self.config.picture_wait, |events| {
                !events.filled.is_empty() || events.settings_changed || events.error.is_some()
            });
            self.service()?;
            pictures += self.deliver(on_frame)?;
        }
        self.counts.pending = self.counts.pending.saturating_sub(u64::from(pictures));
        self.counts.pictures += u64::from(pictures);
        if pictures > 0 && !self.first_picture_logged {
            self.first_picture_logged = true;
            log(format_args!(
                "first picture {} ms after the first coded unit",
                self.first_picture_unit
                    .map_or(0, |at| at.elapsed().as_millis())
            ));
        }
        if self.counts.units == COUNTS_FIRST || self.counts.units.is_multiple_of(COUNTS_EVERY) {
            log(format_args!(
                "{} unit(s), {} picture(s), {} waiting in the decoder",
                self.counts.units, self.counts.pictures, self.counts.pending
            ));
        }
        Ok(pictures)
    }
}

impl Drop for OmxH264Decoder {
    fn drop(&mut self) {
        let clean = self.teardown();
        if clean {
            // SAFETY: the handle is freed, so no callback refers to it.
            unsafe { drop(Box::from_raw(self.shared.cast_mut())) };
        } else {
            // A component that did not finish its teardown may still call
            // back: its shared state is left allocated rather than freed
            // under it.
            log(format_args!(
                "teardown incomplete; the callback state is kept"
            ));
        }
    }
}

#[cfg(test)]
mod standin;
