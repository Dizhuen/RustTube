//! `rusttube-webos`: LG webOS 3.5 native SDL2 + OpenGL ES 2.0 platform shell and Magic Remote keymap.

use rusttube_core::error::{Error, Result};
use rusttube_ui::navigation::RemoteKey;
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_int, c_uint};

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
            let create_window = sym!("SDL_CreateWindow", unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, c_int, c_uint) -> *mut c_void);
            let gl_create_ctx = sym!("SDL_GL_CreateContext", unsafe extern "C" fn(*mut c_void) -> *mut c_void);
            let poll_event_fn = sym!("SDL_PollEvent", unsafe extern "C" fn(*mut SdlEventRaw) -> c_int);
            let swap_window_fn = sym!("SDL_GL_SwapWindow", unsafe extern "C" fn(*mut c_void));
            let destroy_window_fn = sym!("SDL_DestroyWindow", unsafe extern "C" fn(*mut c_void));
            let gl_delete_ctx_fn = sym!("SDL_GL_DeleteContext", unsafe extern "C" fn(*mut c_void));
            let quit_fn = sym!("SDL_Quit", unsafe extern "C" fn());
            if sdl_init(0x20) != 0 { return Err(Error::Platform("SDL_Init failed".into())); }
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
