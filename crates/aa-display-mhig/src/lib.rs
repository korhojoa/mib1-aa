//! The first-gen MIB High screen as a video output.
//!
//! On this unit a process gets screen area by creating a window through the
//! unit's own helper library and naming it with a numeric "displayable id";
//! the display manager composites the windows of the display context that is
//! switched in. [`Screen`] opens such a window, sets up EGL and an OpenGL ES 2
//! program that converts planar YUV 4:2:0 to RGB, and draws each decoded
//! picture as one full-window quad. It implements
//! [`aa_video::FrameOutput`], so
//! `DecodingSink::new(Screen::open(id)?, 1)` is a complete video sink.
//!
//! The prototypes, the EGL attribute lists and the call order come from the
//! disassembly of the firmware's `libdisplayinit.so` and of its small client
//! `dmminimal`. This crate drew the phone picture on a unit, with displayable
//! 64. [`Screen`] logs the GL extension list when it opens.
//!
//! The libraries are opened at run time by their unversioned sonames
//! (`libdisplayinit.so`, `libEGL.so`, `libGLESv2.so`). That is deliberate:
//! the unit also carries stock QNX libraries named `libEGL.so.1` and
//! `libGLESv2.so.1`, which a link-time dependency taken from the QNX SDK
//! would name and which are not the NVIDIA ones; and the NVIDIA files in the
//! firmware image have no section headers to link against. It also keeps this
//! crate, and a binary that contains it, loadable on machines without those
//! libraries (the bench): opening the screen fails there with a message.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::fmt;

use aa_video::{FrameOutput, Yuv420Frame};

// dlfcn.h (the same values on QNX 6.5 and Linux).
const RTLD_NOW: c_int = 0x0002;
const RTLD_GLOBAL: c_int = 0x0100;

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

// EGL 1.4 names.
const EGL_BLUE_SIZE: c_int = 0x3022;
const EGL_GREEN_SIZE: c_int = 0x3023;
const EGL_RED_SIZE: c_int = 0x3024;
const EGL_DEPTH_SIZE: c_int = 0x3025;
const EGL_SAMPLES: c_int = 0x3031;
const EGL_SAMPLE_BUFFERS: c_int = 0x3032;
const EGL_NONE: c_int = 0x3038;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_ES2_BIT: c_int = 4;
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;

// OpenGL ES 2.0 names.
const GL_TRIANGLE_STRIP: c_uint = 0x0005;
const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_UNPACK_ALIGNMENT: c_uint = 0x0CF5;
const GL_MAX_TEXTURE_SIZE: c_uint = 0x0D33;
const GL_UNSIGNED_BYTE: c_uint = 0x1401;
const GL_FLOAT: c_uint = 0x1406;
const GL_LUMINANCE: c_uint = 0x1909;
const GL_VENDOR: c_uint = 0x1F00;
const GL_RENDERER: c_uint = 0x1F01;
const GL_VERSION: c_uint = 0x1F02;
const GL_EXTENSIONS: c_uint = 0x1F03;
const GL_LINEAR: c_int = 0x2601;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;
const GL_TEXTURE0: c_uint = 0x84C0;
const GL_FRAGMENT_SHADER: c_uint = 0x8B30;
const GL_VERTEX_SHADER: c_uint = 0x8B31;
const GL_COMPILE_STATUS: c_uint = 0x8B81;
const GL_LINK_STATUS: c_uint = 0x8B82;
const GL_COLOR_BUFFER_BIT: c_uint = 0x4000;

/// The panel size `display_init` reports (it writes these constants).
pub const PANEL_WIDTH: c_int = 800;
/// See [`PANEL_WIDTH`].
pub const PANEL_HEIGHT: c_int = 480;

/// The vertex shader: a full-window quad, with one texture coordinate scale
/// per plane size because a plane's texture is as wide as its row stride.
const VERTEX_SHADER: &CStr = c"attribute vec2 position;
attribute vec2 corner;
uniform vec2 luma_scale;
uniform vec2 chroma_scale;
varying vec2 luma_at;
varying vec2 chroma_at;
void main() {
    luma_at = corner * luma_scale;
    chroma_at = corner * chroma_scale;
    gl_Position = vec4(position, 0.0, 1.0);
}
";

/// The fragment shader: BT.601 limited-range YCbCr to RGB, the matrix H.264
/// video without colour description uses.
const FRAGMENT_SHADER: &CStr = c"precision mediump float;
uniform sampler2D luma;
uniform sampler2D cb;
uniform sampler2D cr;
varying vec2 luma_at;
varying vec2 chroma_at;
void main() {
    float y = 1.1643 * (texture2D(luma, luma_at).r - 0.0627);
    float u = texture2D(cb, chroma_at).r - 0.5020;
    float v = texture2D(cr, chroma_at).r - 0.5020;
    gl_FragColor = vec4(y + 1.5958 * v, y - 0.3917 * u - 0.8129 * v, y + 2.0172 * u, 1.0);
}
";

/// Why the screen could not be opened or drawn to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenError(String);

impl fmt::Display for ScreenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScreenError {}

fn err<T>(message: impl Into<String>) -> Result<T, ScreenError> {
    Err(ScreenError(message.into()))
}

/// Open a shared library by soname for the lifetime of the process.
fn open_library(name: &CStr) -> Result<*mut c_void, ScreenError> {
    // SAFETY: `name` is a NUL-terminated string; dlopen has no other
    // precondition. dlerror returns null or a NUL-terminated string that is
    // valid until the next dl call on this thread.
    unsafe {
        let handle = dlopen(name.as_ptr(), RTLD_NOW | RTLD_GLOBAL);
        if handle.is_null() {
            let why = dlerror();
            let why = if why.is_null() {
                String::from("no reason given")
            } else {
                CStr::from_ptr(why).to_string_lossy().into_owned()
            };
            return err(format!("cannot open {}: {why}", name.to_string_lossy()));
        }
        Ok(handle)
    }
}

/// Look up `name` in `library` as a function pointer of type `F`.
///
/// # Safety
///
/// `F` must be an `extern "C"` function pointer type that matches the real
/// signature of the symbol.
unsafe fn symbol<F: Copy>(library: *mut c_void, name: &CStr) -> Result<F, ScreenError> {
    assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
    // SAFETY: `library` is a live dlopen handle and `name` is NUL-terminated.
    let address = unsafe { dlsym(library, name.as_ptr()) };
    if address.is_null() {
        return err(format!("symbol {} not found", name.to_string_lossy()));
    }
    // SAFETY: the caller guarantees `F` is the function pointer type of this
    // symbol, and it has the size of a pointer (asserted above).
    Ok(unsafe { std::mem::transmute_copy(&address) })
}

/// Declares a struct of function pointers and its loader from one library.
macro_rules! library_api {
    ($(#[$meta:meta])* struct $name:ident { $( $field:ident : fn($($arg:ty),*) $(-> $ret:ty)? = $symbol:literal; )* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy)]
        struct $name { $( $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )* }

        impl $name {
            fn load(library: *mut c_void) -> Result<Self, ScreenError> {
                // SAFETY: each field's type is the C prototype of the symbol
                // it is loaded from (the disassembly of the display helper;
                // the Khronos EGL 1.4 and OpenGL ES 2.0
                // headers for the rest).
                unsafe { Ok($name { $( $field: symbol(library, $symbol)?, )* }) }
            }
        }
    };
}

library_api! {
    /// `libdisplayinit.so`: every function returns 1 for success, 0 for failure.
    struct DisplayApi {
        init: fn(*mut c_int, *mut c_int) -> c_int = c"display_init";
        create_window: fn(*mut c_void, *mut c_void, c_int, c_int, c_int, *mut *mut c_void, *mut *mut c_void) -> c_int = c"display_create_window";
        destroy_window: fn(*mut c_void) -> c_int = c"display_destroy_window";
        deinit: fn() -> c_int = c"display_deinit";
    }
}

library_api! {
    /// `libEGL.so`.
    struct EglApi {
        get_display: fn(*mut c_void) -> *mut c_void = c"eglGetDisplay";
        initialize: fn(*mut c_void, *mut c_int, *mut c_int) -> c_uint = c"eglInitialize";
        choose_config: fn(*mut c_void, *const c_int, *mut *mut c_void, c_int, *mut c_int) -> c_uint = c"eglChooseConfig";
        create_window_surface: fn(*mut c_void, *mut c_void, *mut c_void, *const c_int) -> *mut c_void = c"eglCreateWindowSurface";
        create_context: fn(*mut c_void, *mut c_void, *mut c_void, *const c_int) -> *mut c_void = c"eglCreateContext";
        make_current: fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> c_uint = c"eglMakeCurrent";
        swap_buffers: fn(*mut c_void, *mut c_void) -> c_uint = c"eglSwapBuffers";
        destroy_context: fn(*mut c_void, *mut c_void) -> c_uint = c"eglDestroyContext";
        destroy_surface: fn(*mut c_void, *mut c_void) -> c_uint = c"eglDestroySurface";
        terminate: fn(*mut c_void) -> c_uint = c"eglTerminate";
        get_error: fn() -> c_int = c"eglGetError";
    }
}

library_api! {
    /// `libGLESv2.so`.
    struct GlApi {
        viewport: fn(c_int, c_int, c_int, c_int) = c"glViewport";
        clear_color: fn(f32, f32, f32, f32) = c"glClearColor";
        clear: fn(c_uint) = c"glClear";
        create_shader: fn(c_uint) -> c_uint = c"glCreateShader";
        shader_source: fn(c_uint, c_int, *const *const c_char, *const c_int) = c"glShaderSource";
        compile_shader: fn(c_uint) = c"glCompileShader";
        get_shader_iv: fn(c_uint, c_uint, *mut c_int) = c"glGetShaderiv";
        get_shader_info_log: fn(c_uint, c_int, *mut c_int, *mut c_char) = c"glGetShaderInfoLog";
        create_program: fn() -> c_uint = c"glCreateProgram";
        attach_shader: fn(c_uint, c_uint) = c"glAttachShader";
        bind_attrib_location: fn(c_uint, c_uint, *const c_char) = c"glBindAttribLocation";
        link_program: fn(c_uint) = c"glLinkProgram";
        get_program_iv: fn(c_uint, c_uint, *mut c_int) = c"glGetProgramiv";
        get_program_info_log: fn(c_uint, c_int, *mut c_int, *mut c_char) = c"glGetProgramInfoLog";
        use_program: fn(c_uint) = c"glUseProgram";
        get_uniform_location: fn(c_uint, *const c_char) -> c_int = c"glGetUniformLocation";
        uniform_1i: fn(c_int, c_int) = c"glUniform1i";
        uniform_2f: fn(c_int, f32, f32) = c"glUniform2f";
        gen_textures: fn(c_int, *mut c_uint) = c"glGenTextures";
        active_texture: fn(c_uint) = c"glActiveTexture";
        bind_texture: fn(c_uint, c_uint) = c"glBindTexture";
        tex_parameter_i: fn(c_uint, c_uint, c_int) = c"glTexParameteri";
        pixel_store_i: fn(c_uint, c_int) = c"glPixelStorei";
        tex_image_2d: fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void) = c"glTexImage2D";
        tex_sub_image_2d: fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void) = c"glTexSubImage2D";
        vertex_attrib_pointer: fn(c_uint, c_int, c_uint, u8, c_int, *const c_void) = c"glVertexAttribPointer";
        enable_vertex_attrib_array: fn(c_uint) = c"glEnableVertexAttribArray";
        draw_arrays: fn(c_uint, c_int, c_int) = c"glDrawArrays";
        get_error: fn() -> c_uint = c"glGetError";
        get_string: fn(c_uint) -> *const c_char = c"glGetString";
        get_integer_v: fn(c_uint, *mut c_int) = c"glGetIntegerv";
    }
}

/// The quad's corners as a triangle strip: clip-space position, then the
/// picture corner it shows (0,0 is the picture's top left, which is the first
/// row uploaded and therefore texture row 0).
static QUAD: [f32; 16] = [
    -1.0, 1.0, 0.0, 0.0, // top left
    -1.0, -1.0, 0.0, 1.0, // bottom left
    1.0, 1.0, 1.0, 0.0, // top right
    1.0, -1.0, 1.0, 1.0, // bottom right
];

/// The scale that maps the picture's corner coordinate onto a texture that is
/// `stride` texels wide but holds only `visible` picture texels per row. Half
/// a texel is held back so linear filtering at the right edge does not blend
/// in the padding column.
#[must_use]
pub fn texture_scale(visible: usize, stride: usize) -> f32 {
    if stride == 0 {
        return 1.0;
    }
    // Plane sizes are far below 2^24, so the conversions are exact.
    #[allow(clippy::cast_precision_loss)]
    let scale = (visible as f32 - 0.5) / stride as f32;
    scale.clamp(0.0, 1.0)
}

/// The size of the three textures the last picture was uploaded with.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Layout {
    y_stride: usize,
    c_stride: usize,
    width: usize,
    height: usize,
}

/// A window on the unit's screen that shows YUV pictures.
///
/// All of it belongs to the thread that opened it: the EGL context is current
/// on that thread, so [`FrameOutput::frame`] must be called there (the
/// projection loop's thread).
pub struct Screen {
    display_api: DisplayApi,
    egl: EglApi,
    gl: GlApi,
    display: *mut c_void,
    surface: *mut c_void,
    context: *mut c_void,
    window: *mut c_void,
    textures: [c_uint; 3],
    luma_scale: c_int,
    chroma_scale: c_int,
    layout: Layout,
    frames: u64,
}

fn log(args: fmt::Arguments<'_>) {
    aa_session::diagnostic("screen", args);
}

impl Screen {
    /// Open a window named `displayable_id` and prepare to draw pictures.
    ///
    /// The window is created with the display manager; that call does not
    /// return until the manager answers. Whether the window is then visible
    /// depends on the display context that is switched in: see
    /// `docs/MHIG-SINK-PATHS.md` section 2.
    ///
    /// # Errors
    ///
    /// Returns a [`ScreenError`] naming the step that failed: a library that
    /// cannot be opened (any machine but the unit), an EGL call, the window,
    /// or the shader program.
    pub fn open(displayable_id: i32) -> Result<Self, ScreenError> {
        let display_api = DisplayApi::load(open_library(c"libdisplayinit.so")?)?;
        let egl = EglApi::load(open_library(c"libEGL.so")?)?;
        let gl = GlApi::load(open_library(c"libGLESv2.so")?)?;
        let mut screen = Screen {
            display_api,
            egl,
            gl,
            display: std::ptr::null_mut(),
            surface: std::ptr::null_mut(),
            context: std::ptr::null_mut(),
            window: std::ptr::null_mut(),
            textures: [0; 3],
            luma_scale: -1,
            chroma_scale: -1,
            layout: Layout::default(),
            frames: 0,
        };
        // SAFETY: the calls follow the firmware's own minimal client in
        // order and arguments, on this one thread; every handle is checked
        // before it is used. A failure part-way returns the partly opened
        // screen to `Drop`, which releases what exists.
        unsafe {
            screen.open_window(displayable_id)?;
            screen.prepare_program()?;
        }
        Ok(screen)
    }

    /// Steps 1 to 7 of the recovered client sequence.
    unsafe fn open_window(&mut self, displayable_id: i32) -> Result<(), ScreenError> {
        let config_attributes = [
            EGL_RED_SIZE,
            1,
            EGL_GREEN_SIZE,
            1,
            EGL_BLUE_SIZE,
            1,
            EGL_DEPTH_SIZE,
            16,
            EGL_SAMPLE_BUFFERS,
            0,
            EGL_SAMPLES,
            0,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_NONE,
        ];
        let context_attributes = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let (mut width, mut height) = (PANEL_WIDTH, PANEL_HEIGHT);
        // SAFETY: see `open`; out-pointers refer to live locals or fields.
        unsafe {
            // The firmware's client ignores this result too.
            (self.display_api.init)(&raw mut width, &raw mut height);
            self.display = (self.egl.get_display)(std::ptr::null_mut());
            if self.display.is_null() {
                return err("eglGetDisplay returned no display");
            }
            if (self.egl.initialize)(self.display, std::ptr::null_mut(), std::ptr::null_mut()) == 0
            {
                return err(format!(
                    "eglInitialize failed ({:#x})",
                    (self.egl.get_error)()
                ));
            }
            let mut config = std::ptr::null_mut();
            let mut count = 0;
            if (self.egl.choose_config)(
                self.display,
                config_attributes.as_ptr(),
                &raw mut config,
                1,
                &raw mut count,
            ) == 0
                || count == 0
            {
                return err(format!(
                    "eglChooseConfig found no configuration ({:#x})",
                    (self.egl.get_error)()
                ));
            }
            log(format_args!(
                "creating window for displayable {displayable_id} ({width}x{height}); this waits for the display manager"
            ));
            let mut native = std::ptr::null_mut();
            if (self.display_api.create_window)(
                self.display,
                config,
                width,
                height,
                displayable_id,
                &raw mut native,
                &raw mut self.window,
            ) == 0
            {
                return err(format!(
                    "display_create_window failed for displayable {displayable_id}"
                ));
            }
            self.surface =
                (self.egl.create_window_surface)(self.display, config, native, std::ptr::null());
            if self.surface.is_null() {
                return err(format!(
                    "eglCreateWindowSurface failed ({:#x})",
                    (self.egl.get_error)()
                ));
            }
            self.context = (self.egl.create_context)(
                self.display,
                config,
                std::ptr::null_mut(),
                context_attributes.as_ptr(),
            );
            if self.context.is_null() {
                return err(format!(
                    "eglCreateContext failed ({:#x})",
                    (self.egl.get_error)()
                ));
            }
            if (self.egl.make_current)(self.display, self.surface, self.surface, self.context) == 0
            {
                return err(format!(
                    "eglMakeCurrent failed ({:#x})",
                    (self.egl.get_error)()
                ));
            }
        }
        Ok(())
    }

    /// The text of a `glGetString` value, for the log.
    unsafe fn gl_string(&self, name: c_uint) -> String {
        // SAFETY: with a current context glGetString returns null or a
        // NUL-terminated static string.
        unsafe {
            let text = (self.gl.get_string)(name);
            if text.is_null() {
                String::from("(none)")
            } else {
                CStr::from_ptr(text).to_string_lossy().into_owned()
            }
        }
    }

    unsafe fn compile(&self, kind: c_uint, source: &CStr) -> Result<c_uint, ScreenError> {
        // SAFETY: a context is current; the source is NUL-terminated and the
        // log buffer is as long as the length passed.
        unsafe {
            let shader = (self.gl.create_shader)(kind);
            let text = source.as_ptr();
            (self.gl.shader_source)(shader, 1, &raw const text, std::ptr::null());
            (self.gl.compile_shader)(shader);
            let mut ok = 0;
            (self.gl.get_shader_iv)(shader, GL_COMPILE_STATUS, &raw mut ok);
            if ok == 0 {
                let mut log_text = [0 as c_char; 512];
                (self.gl.get_shader_info_log)(
                    shader,
                    511,
                    std::ptr::null_mut(),
                    log_text.as_mut_ptr(),
                );
                return err(format!(
                    "shader {kind:#x} does not compile: {}",
                    CStr::from_ptr(log_text.as_ptr()).to_string_lossy()
                ));
            }
            Ok(shader)
        }
    }

    /// Build the YUV program and the three plane textures, and log what the
    /// driver reports about itself (the facts the firmware could not give).
    unsafe fn prepare_program(&mut self) -> Result<(), ScreenError> {
        // SAFETY: a context is current on this thread (set by `open_window`);
        // all pointers passed refer to live data of the stated length.
        unsafe {
            let mut max_texture = 0;
            (self.gl.get_integer_v)(GL_MAX_TEXTURE_SIZE, &raw mut max_texture);
            log(format_args!(
                "GL vendor {:?}, renderer {:?}, version {:?}, max texture {max_texture}",
                self.gl_string(GL_VENDOR),
                self.gl_string(GL_RENDERER),
                self.gl_string(GL_VERSION)
            ));
            log(format_args!(
                "GL extensions: {}",
                self.gl_string(GL_EXTENSIONS)
            ));

            let vertex = self.compile(GL_VERTEX_SHADER, VERTEX_SHADER)?;
            let fragment = self.compile(GL_FRAGMENT_SHADER, FRAGMENT_SHADER)?;
            let program = (self.gl.create_program)();
            (self.gl.attach_shader)(program, vertex);
            (self.gl.attach_shader)(program, fragment);
            (self.gl.bind_attrib_location)(program, 0, c"position".as_ptr());
            (self.gl.bind_attrib_location)(program, 1, c"corner".as_ptr());
            (self.gl.link_program)(program);
            let mut ok = 0;
            (self.gl.get_program_iv)(program, GL_LINK_STATUS, &raw mut ok);
            if ok == 0 {
                let mut log_text = [0 as c_char; 512];
                (self.gl.get_program_info_log)(
                    program,
                    511,
                    std::ptr::null_mut(),
                    log_text.as_mut_ptr(),
                );
                return err(format!(
                    "program does not link: {}",
                    CStr::from_ptr(log_text.as_ptr()).to_string_lossy()
                ));
            }
            (self.gl.use_program)(program);
            self.luma_scale = (self.gl.get_uniform_location)(program, c"luma_scale".as_ptr());
            self.chroma_scale = (self.gl.get_uniform_location)(program, c"chroma_scale".as_ptr());
            for (unit, name) in [(0, c"luma"), (1, c"cb"), (2, c"cr")] {
                let location = (self.gl.get_uniform_location)(program, name.as_ptr());
                (self.gl.uniform_1i)(location, unit);
            }

            (self.gl.gen_textures)(3, self.textures.as_mut_ptr());
            for (unit, texture) in (0..).zip(self.textures) {
                (self.gl.active_texture)(GL_TEXTURE0 + unit);
                (self.gl.bind_texture)(GL_TEXTURE_2D, texture);
                // Clamp and linear without mipmaps: what OpenGL ES 2 allows
                // for a texture whose size is not a power of two.
                (self.gl.tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                (self.gl.tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                (self.gl.tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                (self.gl.tex_parameter_i)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            }
            (self.gl.pixel_store_i)(GL_UNPACK_ALIGNMENT, 1);

            let stride = c_int::try_from(4 * size_of::<f32>()).unwrap_or(16);
            let base = QUAD.as_ptr();
            (self.gl.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, stride, base.cast());
            (self.gl.enable_vertex_attrib_array)(0);
            (self.gl.vertex_attrib_pointer)(1, 2, GL_FLOAT, 0, stride, base.add(2).cast());
            (self.gl.enable_vertex_attrib_array)(1);

            (self.gl.viewport)(0, 0, PANEL_WIDTH, PANEL_HEIGHT);
            (self.gl.clear_color)(0.0, 0.0, 0.0, 1.0);
            (self.gl.clear)(GL_COLOR_BUFFER_BIT);
            (self.egl.swap_buffers)(self.display, self.surface);
            let error = (self.gl.get_error)();
            if error != 0 {
                return err(format!(
                    "GL error {error:#x} while preparing the video program"
                ));
            }
        }
        Ok(())
    }

    /// Upload one plane into texture unit `unit`. The texture is `stride`
    /// texels wide, so the plane goes in as it lies in memory, padding and
    /// all, without a copy; the shader's scale crops the padding off.
    unsafe fn upload(&self, unit: c_uint, plane: &[u8], stride: usize, rows: usize, fresh: bool) {
        let (Ok(width), Ok(height)) = (c_int::try_from(stride), c_int::try_from(rows)) else {
            return;
        };
        if plane.len() < stride * rows {
            return;
        }
        // SAFETY: a context is current; `plane` holds `stride * rows` bytes
        // (checked above), which is what the driver reads with an unpack
        // alignment of 1.
        unsafe {
            (self.gl.active_texture)(GL_TEXTURE0 + unit);
            let pixels = plane.as_ptr().cast();
            if fresh {
                (self.gl.tex_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    GL_LUMINANCE.cast_signed(),
                    width,
                    height,
                    0,
                    GL_LUMINANCE,
                    GL_UNSIGNED_BYTE,
                    pixels,
                );
            } else {
                (self.gl.tex_sub_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    0,
                    0,
                    width,
                    height,
                    GL_LUMINANCE,
                    GL_UNSIGNED_BYTE,
                    pixels,
                );
            }
        }
    }

    /// Pictures drawn so far.
    #[must_use]
    pub fn frames(&self) -> u64 {
        self.frames
    }
}

impl FrameOutput for Screen {
    fn frame(&mut self, frame: &Yuv420Frame<'_>, _timestamp_us: Option<u64>) {
        let layout = Layout {
            y_stride: frame.y_stride,
            c_stride: frame.c_stride,
            width: frame.width,
            height: frame.height,
        };
        let fresh = layout != self.layout;
        let chroma_rows = frame.height.div_ceil(2);
        // SAFETY: called on the thread that opened the screen (see the type's
        // documentation), so the context is current; `upload` checks the
        // plane lengths.
        unsafe {
            self.upload(0, frame.y, frame.y_stride, frame.height, fresh);
            self.upload(1, frame.u, frame.c_stride, chroma_rows, fresh);
            self.upload(2, frame.v, frame.c_stride, chroma_rows, fresh);
            if fresh {
                self.layout = layout;
                (self.gl.uniform_2f)(
                    self.luma_scale,
                    texture_scale(frame.width, frame.y_stride),
                    1.0,
                );
                (self.gl.uniform_2f)(
                    self.chroma_scale,
                    texture_scale(frame.width.div_ceil(2), frame.c_stride),
                    1.0,
                );
                log(format_args!(
                    "picture {}x{}, luma stride {}, chroma stride {}; GL error {:#x} after the first upload",
                    frame.width,
                    frame.height,
                    frame.y_stride,
                    frame.c_stride,
                    (self.gl.get_error)()
                ));
            }
            (self.gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
            if (self.egl.swap_buffers)(self.display, self.surface) == 0
                && self.frames.is_multiple_of(300)
            {
                log(format_args!(
                    "eglSwapBuffers failed ({:#x}) at picture {}",
                    (self.egl.get_error)(),
                    self.frames
                ));
            }
        }
        self.frames += 1;
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: the firmware client's teardown order; each handle is
        // released only if it was created.
        unsafe {
            if !self.display.is_null() {
                (self.egl.make_current)(
                    self.display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                if !self.context.is_null() {
                    (self.egl.destroy_context)(self.display, self.context);
                }
                if !self.surface.is_null() {
                    (self.egl.destroy_surface)(self.display, self.surface);
                }
            }
            if !self.window.is_null() {
                (self.display_api.destroy_window)(self.window);
            }
            if !self.display.is_null() {
                (self.egl.terminate)(self.display);
            }
            (self.display_api.deinit)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_scale_crops_the_stride_padding() {
        // 800 visible texels in an 832-wide texture: just under 800/832.
        let scale = texture_scale(800, 832);
        assert!(scale < 800.0 / 832.0 && scale > 799.0 / 832.0);
        assert!((texture_scale(400, 400) - 399.5 / 400.0).abs() < 1e-6);
        assert!((texture_scale(0, 0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn opening_the_screen_off_the_unit_fails_with_the_library_name() {
        // No machine but the unit has libdisplayinit.so.
        let error = Screen::open(3).err().expect("no display helper here");
        assert!(error.to_string().contains("libdisplayinit.so"), "{error}");
    }

    #[test]
    fn shaders_are_plain_ascii() {
        assert!(VERTEX_SHADER.to_bytes().is_ascii());
        assert!(FRAGMENT_SHADER.to_bytes().is_ascii());
    }
}
