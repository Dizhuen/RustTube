//! `rusttube-webos`: LG webOS 3.5 native SDL2 + OpenGL ES 2.0 renderer and Magic Remote keymap.

use rusttube_core::error::{Error, Result};
use rusttube_ui::navigation::RemoteKey;
use rusttube_ui::renderer::{DrawCmd, DrawList};
use rusttube_ui::theme::{LOGICAL_HEIGHT, LOGICAL_WIDTH, Rgba};
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_float, c_int, c_uint};

pub mod keymap {
    use rusttube_ui::navigation::RemoteKey;
    pub const WEBOS_KEY_BACK: i32 = 461;
    pub const WEBOS_KEY_RED: i32 = 403;
    pub const WEBOS_KEY_PLAY: i32 = 415;

    pub fn map_sdl_keycode(sym: i32) -> Option<RemoteKey> {
        match sym {
            0x4000_0052 => Some(RemoteKey::Up),
            0x4000_0051 => Some(RemoteKey::Down),
            0x4000_0050 => Some(RemoteKey::Left),
            0x4000_004F => Some(RemoteKey::Right),
            13 => Some(RemoteKey::Select),
            27 | 0x4000_010E | WEBOS_KEY_BACK => Some(RemoteKey::Back),
            32 => Some(RemoteKey::PlayPause),
            WEBOS_KEY_PLAY => Some(RemoteKey::Play),
            19 => Some(RemoteKey::Pause),
            413 => Some(RemoteKey::Stop),
            412 => Some(RemoteKey::Rewind),
            417 => Some(RemoteKey::FastForward),
            WEBOS_KEY_RED => Some(RemoteKey::Red),
            404 => Some(RemoteKey::Green),
            405 => Some(RemoteKey::Yellow),
            406 => Some(RemoteKey::Blue),
            _ => None,
        }
    }
}

#[cfg(unix)]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[repr(C)]
union SdlEventRaw { event_type: u32, raw: [u8; 64] }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvent { Quit, Key(RemoteKey) }

pub struct Gles2Renderer {
    _lib: *mut c_void,
    program: c_uint,
    pos_loc: c_int,
    u_color: c_int,
    gl_viewport: unsafe extern "C" fn(c_int, c_int, c_int, c_int),
    gl_clear_color: unsafe extern "C" fn(c_float, c_float, c_float, c_float),
    gl_clear: unsafe extern "C" fn(c_uint),
    gl_enable: unsafe extern "C" fn(c_uint),
    gl_blend_func: unsafe extern "C" fn(c_uint, c_uint),
    gl_use_program: unsafe extern "C" fn(c_uint),
    gl_enable_vattr: unsafe extern "C" fn(c_uint),
    gl_vattr_ptr: unsafe extern "C" fn(c_uint, c_int, c_uint, u8, c_int, *const c_void),
    gl_uniform4f: unsafe extern "C" fn(c_int, c_float, c_float, c_float, c_float),
    gl_draw_arrays: unsafe extern "C" fn(c_uint, c_int, c_int),
}

impl Gles2Renderer {
    #[cfg(unix)]
    pub fn try_init() -> Result<Self> {
        unsafe {
            let mut handle = std::ptr::null_mut();
            for name in ["libGLESv2.so.2", "libGLESv2.so"] {
                let c = CString::new(name).unwrap();
                handle = dlopen(c.as_ptr(), 1);
                if !handle.is_null() { break; }
            }
            if handle.is_null() { return Err(Error::Platform("libGLESv2.so.2 not found".into())); }
            macro_rules! sym {
                ($n:expr, $t:ty) => {{
                    let cs = CString::new($n).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() { return Err(Error::Platform(format!("Missing GL {}", $n))); }
                    std::mem::transmute::<*mut c_void, $t>(p)
                }};
            }
            let gl_create_shader = sym!("glCreateShader", unsafe extern "C" fn(c_uint) -> c_uint);
            let gl_shader_src = sym!("glShaderSource", unsafe extern "C" fn(c_uint, c_int, *const *const c_char, *const c_int));
            let gl_compile = sym!("glCompileShader", unsafe extern "C" fn(c_uint));
            let gl_create_prog = sym!("glCreateProgram", unsafe extern "C" fn() -> c_uint);
            let gl_attach = sym!("glAttachShader", unsafe extern "C" fn(c_uint, c_uint));
            let gl_link = sym!("glLinkProgram", unsafe extern "C" fn(c_uint));
            let gl_get_attr = sym!("glGetAttribLocation", unsafe extern "C" fn(c_uint, *const c_char) -> c_int);
            let gl_get_uni = sym!("glGetUniformLocation", unsafe extern "C" fn(c_uint, *const c_char) -> c_int);

            let vs_src = CString::new("attribute vec2 a_pos; void main() { gl_Position = vec4(a_pos, 0.0, 1.0); }").unwrap();
            let fs_src = CString::new("precision mediump float; uniform vec4 u_color; void main() { gl_FragColor = u_color; }").unwrap();
            let vs = gl_create_shader(0x8B31);
            let vs_p = vs_src.as_ptr();
            gl_shader_src(vs, 1, &vs_p, std::ptr::null());
            gl_compile(vs);
            let fs = gl_create_shader(0x8B30);
            let fs_p = fs_src.as_ptr();
            gl_shader_src(fs, 1, &fs_p, std::ptr::null());
            gl_compile(fs);
            let prog = gl_create_prog();
            gl_attach(prog, vs);
            gl_attach(prog, fs);
            gl_link(prog);
            let pos_name = CString::new("a_pos").unwrap();
            let col_name = CString::new("u_color").unwrap();
            Ok(Self {
                _lib: handle,
                program: prog,
                pos_loc: gl_get_attr(prog, pos_name.as_ptr()),
                u_color: gl_get_uni(prog, col_name.as_ptr()),
                gl_viewport: sym!("glViewport", unsafe extern "C" fn(c_int, c_int, c_int, c_int)),
                gl_clear_color: sym!("glClearColor", unsafe extern "C" fn(c_float, c_float, c_float, c_float)),
                gl_clear: sym!("glClear", unsafe extern "C" fn(c_uint)),
                gl_enable: sym!("glEnable", unsafe extern "C" fn(c_uint)),
                gl_blend_func: sym!("glBlendFunc", unsafe extern "C" fn(c_uint, c_uint)),
                gl_use_program: sym!("glUseProgram", unsafe extern "C" fn(c_uint)),
                gl_enable_vattr: sym!("glEnableVertexAttribArray", unsafe extern "C" fn(c_uint)),
                gl_vattr_ptr: sym!("glVertexAttribPointer", unsafe extern "C" fn(c_uint, c_int, c_uint, u8, c_int, *const c_void)),
                gl_uniform4f: sym!("glUniform4f", unsafe extern "C" fn(c_int, c_float, c_float, c_float, c_float)),
                gl_draw_arrays: sym!("glDrawArrays", unsafe extern "C" fn(c_uint, c_int, c_int)),
            })
        }
    }

    pub fn render(&self, dl: &DrawList, bg: Rgba, width: i32, height: i32) {
        unsafe {
            (self.gl_viewport)(0, 0, width, height);
            (self.gl_enable)(0x0BE2); // GL_BLEND
            (self.gl_blend_func)(0x0302, 0x0303); // SRC_ALPHA, ONE_MINUS_SRC_ALPHA
            (self.gl_clear_color)(bg[0] as f32 / 255.0, bg[1] as f32 / 255.0, bg[2] as f32 / 255.0, bg[3] as f32 / 255.0);
            (self.gl_clear)(0x4000); // GL_COLOR_BUFFER_BIT
            (self.gl_use_program)(self.program);
            if self.pos_loc < 0 { return; }
            (self.gl_enable_vattr)(self.pos_loc as c_uint);
            for cmd in &dl.commands {
                match cmd {
                    DrawCmd::RoundedRect { x, y, w, h, fill, stroke, .. } => {
                        if let Some((sw, sc)) = stroke {
                            self.draw_quad(x - sw, y - sw, w + sw * 2.0, h + sw * 2.0, *sc);
                        }
                        self.draw_quad(*x, *y, *w, *h, *fill);
                    }
                    DrawCmd::Circle { cx, cy, r, fill } => {
                        self.draw_quad(cx - r, cy - r, r * 2.0, r * 2.0, *fill);
                    }
                    DrawCmd::Text { x, y, size, color, text, .. } => {
                        let tw = (text.chars().count() as f32 * size * 0.52).min(LOGICAL_WIDTH - *x);
                        self.draw_quad(*x, *y, tw, size * 0.65, *color);
                    }
                }
            }
        }
    }

    unsafe fn draw_quad(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        let x0 = (x / LOGICAL_WIDTH) * 2.0 - 1.0;
        let x1 = ((x + w) / LOGICAL_WIDTH) * 2.0 - 1.0;
        let y0 = 1.0 - (y / LOGICAL_HEIGHT) * 2.0;
        let y1 = 1.0 - ((y + h) / LOGICAL_HEIGHT) * 2.0;
        let verts: [f32; 12] = [x0, y0, x1, y0, x0, y1, x1, y0, x1, y1, x0, y1];
        (self.gl_uniform4f)(self.u_color, c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0);
        (self.gl_vattr_ptr)(self.pos_loc as c_uint, 2, 0x1406, 0, 0, verts.as_ptr() as *const c_void);
        (self.gl_draw_arrays)(0x0004, 0, 6);
    }
}

pub struct WebOsWindow {
    _lib: *mut c_void,
    window: *mut c_void,
    gl_ctx: *mut c_void,
    poll_event_fn: unsafe extern "C" fn(*mut SdlEventRaw) -> c_int,
    swap_window_fn: unsafe extern "C" fn(*mut c_void),
    destroy_window_fn: unsafe extern "C" fn(*mut c_void),
    gl_delete_ctx_fn: unsafe extern "C" fn(*mut c_void),
    quit_fn: unsafe extern "C" fn(),
}

impl WebOsWindow {
    #[cfg(unix)]
    pub fn open(title: &str, width: i32, height: i32, fullscreen: bool) -> Result<Self> {
        unsafe {
            let mut handle = std::ptr::null_mut();
            for lib in ["libSDL2-2.0.so.0", "libSDL2.so"] {
                let c_lib = CString::new(lib).unwrap();
                handle = dlopen(c_lib.as_ptr(), 1);
                if !handle.is_null() { break; }
            }
            if handle.is_null() { return Err(Error::Platform("libSDL2-2.0.so.0 not found".into())); }
            macro_rules! sym {
                ($name:expr, $ty:ty) => {{
                    let cs = CString::new($name).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() { return Err(Error::Platform(format!("Missing {}", $name))); }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }
            let sdl_init = sym!("SDL_Init", unsafe extern "C" fn(c_uint) -> c_int);
            let gl_set_attr = sym!("SDL_GL_SetAttribute", unsafe extern "C" fn(c_int, c_int) -> c_int);
            let create_window = sym!("SDL_CreateWindow", unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, c_int, c_uint) -> *mut c_void);
            let gl_create_ctx = sym!("SDL_GL_CreateContext", unsafe extern "C" fn(*mut c_void) -> *mut c_void);
            let poll_event_fn = sym!("SDL_PollEvent", unsafe extern "C" fn(*mut SdlEventRaw) -> c_int);
            let swap_window_fn = sym!("SDL_GL_SwapWindow", unsafe extern "C" fn(*mut c_void));
            let destroy_window_fn = sym!("SDL_DestroyWindow", unsafe extern "C" fn(*mut c_void));
            let gl_delete_ctx_fn = sym!("SDL_GL_DeleteContext", unsafe extern "C" fn(*mut c_void));
            let quit_fn = sym!("SDL_Quit", unsafe extern "C" fn());
            if sdl_init(0x20) != 0 { return Err(Error::Platform("SDL_Init failed".into())); }
            gl_set_attr(21, 4); // SDL_GL_CONTEXT_PROFILE_MASK = SDL_GL_CONTEXT_PROFILE_ES
            gl_set_attr(17, 2); // SDL_GL_CONTEXT_MAJOR_VERSION = 2
            gl_set_attr(18, 0); // SDL_GL_CONTEXT_MINOR_VERSION = 0
            let c_title = CString::new(title).unwrap();
            let window = create_window(c_title.as_ptr(), 0x1FFF_0000, 0x1FFF_0000, width, height, 0x02 | if fullscreen { 0x01 } else { 0 });
            if window.is_null() { quit_fn(); return Err(Error::Platform("SDL_CreateWindow failed".into())); }
            let gl_ctx = gl_create_ctx(window);
            Ok(Self { _lib: handle, window, gl_ctx, poll_event_fn, swap_window_fn, destroy_window_fn, gl_delete_ctx_fn, quit_fn })
        }
    }

    pub fn poll_event(&mut self) -> Option<PlatformEvent> {
        unsafe {
            let mut ev = SdlEventRaw { raw: [0u8; 64] };
            while (self.poll_event_fn)(&mut ev) != 0 {
                match ev.event_type {
                    0x100 => return Some(PlatformEvent::Quit),
                    0x300 => {
                        let sym = i32::from_ne_bytes([ev.raw[20], ev.raw[21], ev.raw[22], ev.raw[23]]);
                        if let Some(key) = keymap::map_sdl_keycode(sym) { return Some(PlatformEvent::Key(key)); }
                    }
                    _ => {}
                }
            }
            None
        }
    }

    pub fn swap_buffers(&mut self) { unsafe { (self.swap_window_fn)(self.window); } }
}

impl Drop for WebOsWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.gl_ctx.is_null() { (self.gl_delete_ctx_fn)(self.gl_ctx); }
            if !self.window.is_null() { (self.destroy_window_fn)(self.window); }
            (self.quit_fn)();
        }
    }
}

pub fn is_webos_runtime() -> bool {
    std::path::Path::new("/usr/lib/libNDL_directmedia.so.1").exists() || std::env::var("WEBOS_APP_ID").is_ok()
}

#[cfg(test)]
mod tests {
    use super::keymap::*;
    use rusttube_ui::navigation::RemoteKey;
    #[test]
    fn test_webos_remote_keys() {
        assert_eq!(map_sdl_keycode(WEBOS_KEY_BACK), Some(RemoteKey::Back));
        assert_eq!(map_sdl_keycode(WEBOS_KEY_PLAY), Some(RemoteKey::Play));
    }
}
