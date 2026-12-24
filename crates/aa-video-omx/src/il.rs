//! The `OpenMAX` IL 1.1 types, constants and entry points this client uses,
//! written from the Khronos IL 1.1 headers and checked against the unit's
//! `libnvomx.so` where the layout matters (`docs/MHIG-OMX-DECODE.md`
//! section 2).

use std::ffi::{c_char, c_void};

/// `OMX_ERRORTYPE`: 0 is `OMX_ErrorNone`; errors are `0x8000_xxxx`.
pub type OmxError = u32;
pub const OMX_ERROR_NONE: OmxError = 0;
/// `OMX_ErrorUnsupportedIndex` (what the tests' stand-in answers).
#[cfg(test)]
pub const OMX_ERROR_UNSUPPORTED_INDEX: OmxError = 0x8000_101A;

/// The library's own version word, IL 1.1.0.0 (`.data` 0x2a490).
pub const IL_VERSION: u32 = 0x0000_0101;

/// `OMX_IndexParamPortDefinition`.
pub const INDEX_PARAM_PORT_DEFINITION: u32 = 0x0200_0001;

/// `OMX_COMMANDTYPE`.
pub const COMMAND_STATE_SET: u32 = 0;
pub const COMMAND_PORT_DISABLE: u32 = 2;
pub const COMMAND_PORT_ENABLE: u32 = 3;

/// `OMX_STATETYPE`.
pub const STATE_LOADED: u32 = 1;
pub const STATE_IDLE: u32 = 2;
pub const STATE_EXECUTING: u32 = 3;

/// `OMX_EVENTTYPE`.
pub const EVENT_CMD_COMPLETE: u32 = 0;
pub const EVENT_ERROR: u32 = 1;
pub const EVENT_PORT_SETTINGS_CHANGED: u32 = 3;

/// `OMX_BUFFERFLAG_*`.
pub const BUFFERFLAG_ENDOFFRAME: u32 = 0x10;
pub const BUFFERFLAG_CODECCONFIG: u32 = 0x80;

/// `OMX_PortDomainVideo`.
pub const PORT_DOMAIN_VIDEO: u32 = 1;
/// `OMX_VIDEO_CodingAVC`.
pub const VIDEO_CODING_AVC: u32 = 7;

/// `OMX_COLOR_FORMATTYPE` values this client can read.
pub const COLOR_YUV420_PLANAR: u32 = 19;
pub const COLOR_YUV420_PACKED_PLANAR: u32 = 20;
pub const COLOR_YUV420_SEMI_PLANAR: u32 = 21;

/// `OMX_VIDEO_PORTDEFINITIONTYPE`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VideoPortFormat {
    pub mime_type: *mut c_char,
    pub native_render: *mut c_void,
    pub frame_width: u32,
    pub frame_height: u32,
    pub stride: i32,
    pub slice_height: u32,
    pub bitrate: u32,
    pub framerate_q16: u32,
    pub error_concealment: u32,
    pub compression_format: u32,
    pub color_format: u32,
    pub native_window: *mut c_void,
}

/// `OMX_PARAM_PORTDEFINITIONTYPE` (96 bytes on the unit).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PortDefinition {
    pub size: u32,
    pub version: u32,
    pub port_index: u32,
    pub direction: u32,
    pub buffer_count_actual: u32,
    pub buffer_count_min: u32,
    pub buffer_size: u32,
    pub enabled: u32,
    pub populated: u32,
    pub domain: u32,
    pub video: VideoPortFormat,
    pub buffers_contiguous: u32,
    pub buffer_alignment: u32,
}

impl PortDefinition {
    /// An empty definition for `port`, ready for `GetParameter`.
    #[must_use]
    pub fn query(port: u32) -> Self {
        PortDefinition {
            size: u32::try_from(std::mem::size_of::<PortDefinition>()).unwrap_or(0),
            version: IL_VERSION,
            port_index: port,
            direction: 0,
            buffer_count_actual: 0,
            buffer_count_min: 0,
            buffer_size: 0,
            enabled: 0,
            populated: 0,
            domain: 0,
            video: VideoPortFormat {
                mime_type: std::ptr::null_mut(),
                native_render: std::ptr::null_mut(),
                frame_width: 0,
                frame_height: 0,
                stride: 0,
                slice_height: 0,
                bitrate: 0,
                framerate_q16: 0,
                error_concealment: 0,
                compression_format: 0,
                color_format: 0,
                native_window: std::ptr::null_mut(),
            },
            buffers_contiguous: 0,
            buffer_alignment: 0,
        }
    }

    /// One line for the log.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "port {}: {} x {} bytes (min {}), {}x{} stride {} slice {}, coding {}, color {}, enabled {}",
            self.port_index,
            self.buffer_count_actual,
            self.buffer_size,
            self.buffer_count_min,
            self.video.frame_width,
            self.video.frame_height,
            self.video.stride,
            self.video.slice_height,
            self.video.compression_format,
            self.video.color_format,
            self.enabled
        )
    }
}

/// `OMX_BUFFERHEADERTYPE` (80 bytes on the unit, nTimeStamp at 56).
#[repr(C)]
#[derive(Debug)]
pub struct BufferHeader {
    pub size: u32,
    pub version: u32,
    pub buffer: *mut u8,
    pub alloc_len: u32,
    pub filled_len: u32,
    pub offset: u32,
    pub app_private: *mut c_void,
    pub platform_private: *mut c_void,
    pub input_port_private: *mut c_void,
    pub output_port_private: *mut c_void,
    pub mark_target: *mut c_void,
    pub mark_data: *mut c_void,
    pub tick_count: u32,
    pub timestamp: i64,
    pub flags: u32,
    pub output_port_index: u32,
    pub input_port_index: u32,
}

pub type Handle = *mut Component;

pub type EventHandler =
    unsafe extern "C" fn(Handle, *mut c_void, u32, u32, u32, *mut c_void) -> OmxError;
pub type BufferDone = unsafe extern "C" fn(Handle, *mut c_void, *mut BufferHeader) -> OmxError;

/// `OMX_CALLBACKTYPE`.
#[repr(C)]
pub struct Callbacks {
    pub event_handler: EventHandler,
    pub empty_buffer_done: BufferDone,
    pub fill_buffer_done: BufferDone,
}

type Opaque = Option<unsafe extern "C" fn()>;

/// `OMX_COMPONENTTYPE`: the component's method table. Field names follow
/// the standard's (`pComponentPrivate` = `private_data`, `ComponentDeInit` =
/// `deinit`, and so on).
#[repr(C)]
pub struct Component {
    pub size: u32,
    pub version: u32,
    pub private_data: *mut c_void,
    pub application_private: *mut c_void,
    pub get_component_version: Option<
        unsafe extern "C" fn(Handle, *mut c_char, *mut u32, *mut u32, *mut c_void) -> OmxError,
    >,
    pub send_command: Option<unsafe extern "C" fn(Handle, u32, u32, *mut c_void) -> OmxError>,
    pub get_parameter: Option<unsafe extern "C" fn(Handle, u32, *mut c_void) -> OmxError>,
    pub set_parameter: Option<unsafe extern "C" fn(Handle, u32, *mut c_void) -> OmxError>,
    pub get_config: Opaque,
    pub set_config: Opaque,
    pub get_extension_index: Opaque,
    pub get_state: Option<unsafe extern "C" fn(Handle, *mut u32) -> OmxError>,
    pub tunnel_request: Opaque,
    pub use_buffer: Opaque,
    pub allocate_buffer: Option<
        unsafe extern "C" fn(Handle, *mut *mut BufferHeader, u32, *mut c_void, u32) -> OmxError,
    >,
    pub free_buffer: Option<unsafe extern "C" fn(Handle, u32, *mut BufferHeader) -> OmxError>,
    pub empty_this_buffer: Option<unsafe extern "C" fn(Handle, *mut BufferHeader) -> OmxError>,
    pub fill_this_buffer: Option<unsafe extern "C" fn(Handle, *mut BufferHeader) -> OmxError>,
    pub set_callbacks: Opaque,
    pub deinit: Opaque,
    pub use_egl_image: Opaque,
    pub role_enum: Opaque,
}

/// The four core entry points the client calls.
#[derive(Clone, Copy)]
pub struct Core {
    pub init: unsafe extern "C" fn() -> OmxError,
    pub deinit: unsafe extern "C" fn() -> OmxError,
    pub get_handle:
        unsafe extern "C" fn(*mut Handle, *const c_char, *mut c_void, *mut Callbacks) -> OmxError,
    pub free_handle: unsafe extern "C" fn(Handle) -> OmxError,
}

#[cfg(all(test, target_pointer_width = "32"))]
mod layout {
    #[test]
    fn the_structures_have_the_unit_libraries_sizes_and_offsets() {
        assert_eq!(std::mem::size_of::<super::PortDefinition>(), 96);
        assert_eq!(std::mem::size_of::<super::BufferHeader>(), 80);
        assert_eq!(std::mem::offset_of!(super::BufferHeader, timestamp), 56);
        assert_eq!(std::mem::offset_of!(super::BufferHeader, flags), 64);
        assert_eq!(std::mem::offset_of!(super::PortDefinition, video), 40);
    }
}
