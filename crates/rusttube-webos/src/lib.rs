//! `rusttube-webos`: LG webOS 3.5 native SDL2 + OpenGL ES 2.0 single-upload VBO batch renderer
//! (pre-baked 9-slice circle/corner atlas eliminating Mali-450 SDF sqrt(), 1 glBufferData/frame,
//! branchless shaders, frustum culling, GL state cache, SVG icon atlas, Roboto font atlas) & Magic Remote keymap.

pub mod starfish;
use rusttube_core::cache::ByteBoundedLru;
use rusttube_core::error::{Error, Result};
use rusttube_core::jpeg::RgbaImage;
use rusttube_ui::font_atlas::{decode_atlas_alpha, find_glyph, ATLAS_H, ATLAS_W, BAKED_SIZE};
use rusttube_ui::icon_atlas::{decode_icon_atlas_rgba, icon_rect, ICON_ATLAS_H, ICON_ATLAS_W};
use rusttube_ui::navigation::RemoteKey;
use rusttube_ui::renderer::{DrawCmd, DrawList};
use rusttube_ui::theme::{Rgba, LOGICAL_HEIGHT, LOGICAL_WIDTH};
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_float, c_int, c_uint};

pub mod keymap {
    use rusttube_ui::navigation::RemoteKey;
    pub const WEBOS_KEY_BACK: i32 = 461;
    pub const WEBOS_KEY_RED: i32 = 403;
    pub const WEBOS_KEY_PLAY: i32 = 415;
    pub const WEBOS_KEY_EXIT: i32 = 1001;
    pub fn is_exit_keycode(sym: i32, webos_runtime: bool) -> bool { sym == WEBOS_KEY_EXIT || sym == 0x4000_010F || sym == 0x4000_010D || (webos_runtime && sym == 27) }
    pub fn is_exit_scancode(scancode: i32, webos_runtime: bool) -> bool { scancode == WEBOS_KEY_EXIT || (webos_runtime && scancode == 41) }
    pub fn is_webos_key_event_abi(raw: &[u8; 64], webos_abi: bool) -> bool {
        if webos_abi {
            return true;
        }
        let state_valid = raw[16] == 0 || raw[16] == 1;
        let pad_zero = raw[18] == 0 && raw[19] == 0;
        let sym_webos = i32::from_ne_bytes([raw[24], raw[25], raw[26], raw[27]]);
        let sc_webos = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);
        state_valid && pad_zero && (sym_webos != 0 || (raw[16] == 1 && sc_webos != 0))
    }

    pub fn decode_sdl_keydown_event(raw: &[u8; 64], webos_abi: bool) -> Option<crate::PlatformEvent> {
        let sc_webos = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let sym_webos = i32::from_ne_bytes([raw[24], raw[25], raw[26], raw[27]]);
        let sc_std = i32::from_ne_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let sym_std = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let is_webos = is_webos_key_event_abi(raw, webos_abi);
        if is_webos {
            if is_exit_keycode(sym_webos, is_webos) || is_exit_scancode(sc_webos, is_webos) {
                return Some(crate::PlatformEvent::Quit);
            }
            if let Some(k) = map_sdl_keycode(sym_webos).or_else(|| map_sdl_scancode(sc_webos)) {
                return Some(if raw[17] != 0 { crate::PlatformEvent::KeyRepeat(k) } else { crate::PlatformEvent::Key(k) });
            }
        }
        if is_exit_keycode(sym_std, is_webos) || is_exit_scancode(sc_std, is_webos) {
            return Some(crate::PlatformEvent::Quit);
        }
        map_sdl_keycode(sym_std)
            .or_else(|| map_sdl_scancode(sc_std))
            .map(|k| if raw[13] != 0 { crate::PlatformEvent::KeyRepeat(k) } else { crate::PlatformEvent::Key(k) })
    }
    
    pub fn map_sdl_keycode(sym: i32) -> Option<RemoteKey> {
        match sym {
            0x4000_0052 => Some(RemoteKey::Up),
            0x4000_0051 => Some(RemoteKey::Down),
            0x4000_0050 => Some(RemoteKey::Left),
            0x4000_004F => Some(RemoteKey::Right),
            13 | 0x4000_0058 | 0x4000_0077 => Some(RemoteKey::Select),
            27 | 8 | 0x4000_010E | 0x4000_01E2 | 0x4000_01CD | WEBOS_KEY_BACK => Some(RemoteKey::Back),
            32 | 0x4000_0105 => Some(RemoteKey::PlayPause),
            WEBOS_KEY_PLAY => Some(RemoteKey::Play),
            19 | 0x4000_0048 => Some(RemoteKey::Pause),
            413 | 0x4000_0104 => Some(RemoteKey::Stop),
            412 | 0x4000_0103 | 0x4000_011E => Some(RemoteKey::Rewind),
            417 | 0x4000_0102 | 0x4000_011F => Some(RemoteKey::FastForward),
            WEBOS_KEY_RED | 0x4000_01E6 => Some(RemoteKey::Red),
            404 | 0x4000_01E7 => Some(RemoteKey::Green),
            405 | 0x4000_01E8 => Some(RemoteKey::Yellow),
            406 | 0x4000_01E9 => Some(RemoteKey::Blue),
            427 | 0x4000_01E0 | 0x4000_004B => Some(RemoteKey::ChannelUp),
            428 | 0x4000_01E1 | 0x4000_004E => Some(RemoteKey::ChannelDown),
            48..=57 => Some(RemoteKey::Digit((sym - 48) as u8)),
            0x4000_0062 => Some(RemoteKey::Digit(0)),
            0x4000_0059..=0x4000_0061 => Some(RemoteKey::Digit((sym - 0x4000_0059 + 1) as u8)),
            457 | 0x4000_0075 | 105 => Some(RemoteKey::Info),
            409 | 0x4000_0076 | 109 => Some(RemoteKey::Menu),
            _ => None,
        }
    }

    pub fn map_sdl_scancode(scancode: i32) -> Option<RemoteKey> {
        match scancode {
            82 => Some(RemoteKey::Up),
            81 => Some(RemoteKey::Down),
            80 => Some(RemoteKey::Left),
            79 => Some(RemoteKey::Right),
            40 | 88 | 119 => Some(RemoteKey::Select),
            41 | 42 | 270 | 374 | 461 | 482 | 505 => Some(RemoteKey::Back),
            44 | 261 => Some(RemoteKey::PlayPause),
            72 => Some(RemoteKey::Pause),
            260 => Some(RemoteKey::Stop),
            259 | 286 => Some(RemoteKey::Rewind),
            258 | 287 => Some(RemoteKey::FastForward),
            486 => Some(RemoteKey::Red),
            487 => Some(RemoteKey::Green),
            488 => Some(RemoteKey::Yellow),
            489 => Some(RemoteKey::Blue),
            480 | 75 => Some(RemoteKey::ChannelUp),
            481 | 78 => Some(RemoteKey::ChannelDown),
            30..=38 => Some(RemoteKey::Digit((scancode - 29) as u8)),
            39 | 98 => Some(RemoteKey::Digit(0)),
            89..=97 => Some(RemoteKey::Digit((scancode - 88) as u8)),
            117 | 457 => Some(RemoteKey::Info),
            118 | 409 => Some(RemoteKey::Menu),
            _ => None,
        }
    }

    pub fn decode_sdl_key_with_repeat(raw: &[u8; 64], webos_abi: bool) -> Option<(RemoteKey, bool)> {
        let sc_webos = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let sym_webos = i32::from_ne_bytes([raw[24], raw[25], raw[26], raw[27]]);
        let sc_std = i32::from_ne_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let sym_std = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);

        if is_webos_key_event_abi(raw, webos_abi) {
            if let Some(k) = map_sdl_keycode(sym_webos).or_else(|| map_sdl_scancode(sc_webos)) {
                return Some((k, raw[17] != 0));
            }
        }
        map_sdl_keycode(sym_std)
            .or_else(|| map_sdl_scancode(sc_std))
            .map(|k| (k, raw[13] != 0))
    }

    pub fn decode_sdl_keydown(raw: &[u8; 64], webos_abi: bool) -> Option<RemoteKey> {
        decode_sdl_key_with_repeat(raw, webos_abi).map(|(k, _)| k)
    }
}

#[cfg(unix)]
extern "C" {
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[repr(C)]
union SdlEventRaw { event_type: u32, raw: [u8; 64] }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvent {
    Quit,
    Key(RemoteKey),
    KeyRepeat(RemoteKey),
    KeyUp(RemoteKey),
    Background,
    Foreground,
    PointerClick { x: i32, y: i32 },
    Wheel { dy: i32 },
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BatchVert {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    col: [u8; 4],
}

#[derive(Clone, Copy)]
struct TexEntry {
    tex: c_uint,
    prerounded: bool,
}

#[derive(Clone, Copy)]
enum DrawRunKind {
    Solid,
    AlphaTex(c_uint),
    RgbaTex(c_uint),
    SdfRect { w: f32, h: f32, radius: f32, top: Rgba, bot: Rgba, sc: Rgba, sw: f32 },
    RoundedTex { tex: c_uint, w: f32, h: f32, radius: f32, alpha: u8 },
}

#[derive(Clone, Copy)]
struct DrawRun {
    kind: DrawRunKind,
    start: c_int,
    count: c_int,
}

const INV_W2: f32 = 2.0 / LOGICAL_WIDTH;
const INV_H2: f32 = 2.0 / LOGICAL_HEIGHT;
const INV_ATLAS_W: f32 = 1.0 / ATLAS_W as f32;
const INV_ATLAS_H: f32 = 1.0 / ATLAS_H as f32;
const INV_ICON_W: f32 = 1.0 / ICON_ATLAS_W as f32;
const INV_ICON_H: f32 = 1.0 / ICON_ATLAS_H as f32;
const INV_255: f32 = 1.0 / 255.0;

#[inline]
fn ndc_x(x: f32) -> f32 { x * INV_W2 - 1.0 }

#[inline]
fn ndc_y(y: f32) -> f32 { 1.0 - y * INV_H2 }

#[inline]
fn is_offscreen(x: f32, y: f32, w: f32, h: f32) -> bool {
    w <= 0.0 || h <= 0.0 || x + w <= 0.0 || x >= LOGICAL_WIDTH || y + h <= 0.0 || y >= LOGICAL_HEIGHT
}

fn generate_circle_atlas_64() -> Vec<u8> {
    let mut data = vec![0u8; 64 * 64];
    for y in 0..64 {
        for x in 0..64 {
            let dx = x as f32 - 31.5;
            let dy = y as f32 - 31.5;
            let d = (dx * dx + dy * dy).sqrt() - 30.5;
            let a = (0.5 - d).clamp(0.0, 1.0);
            data[y * 64 + x] = (a * 255.0).round() as u8;
        }
    }
    data
}

pub struct Gles2Renderer {
    _lib: *mut c_void,
    solid_prog: c_uint,
    alpha_prog: c_uint,
    rgba_prog: c_uint,
    rect_prog: c_uint,
    rect_u_size: c_int,
    rect_u_radius: c_int,
    rect_u_top: c_int,
    rect_u_bot: c_int,
    rect_u_stroke_col: c_int,
    rect_u_stroke_w: c_int,

    tex_prog: c_uint,
    tex_u_tex: c_int,
    tex_u_tint: c_int,
    tex_u_mode: c_int,
    tex_u_size: c_int,
    tex_u_radius: c_int,
    tex_u_box_uv: c_int,

    batch_vbos: [c_uint; 2],
    vbo_idx: usize,
    batch_verts: Vec<BatchVert>,
    runs: Vec<DrawRun>,
    active_prog: c_uint,
    active_tex: c_uint,

    circle_tex: c_uint,
    font_tex: c_uint,
    icon_tex: c_uint,
    thumb_textures: ByteBoundedLru<String, TexEntry>,
    thumb_uploaded_at: std::collections::HashMap<String, std::time::Instant>,

    gl_viewport: unsafe extern "C" fn(c_int, c_int, c_int, c_int),
    gl_clear_color: unsafe extern "C" fn(c_float, c_float, c_float, c_float),
    gl_clear: unsafe extern "C" fn(c_uint),
    gl_enable: unsafe extern "C" fn(c_uint),
    gl_blend_func: unsafe extern "C" fn(c_uint, c_uint),
    gl_blend_func_separate: Option<unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint)>,
    gl_use_program: unsafe extern "C" fn(c_uint),
    gl_delete_program: Option<unsafe extern "C" fn(c_uint)>,
    gl_enable_vattr: unsafe extern "C" fn(c_uint),
    gl_disable_vattr: unsafe extern "C" fn(c_uint),
    gl_vattr_ptr: unsafe extern "C" fn(c_uint, c_int, c_uint, u8, c_int, *const c_void),
    gl_uniform1i: unsafe extern "C" fn(c_int, c_int),
    gl_uniform1f: unsafe extern "C" fn(c_int, c_float),
    gl_uniform2f: unsafe extern "C" fn(c_int, c_float, c_float),
    gl_uniform4f: unsafe extern "C" fn(c_int, c_float, c_float, c_float, c_float),
    gl_draw_arrays: unsafe extern "C" fn(c_uint, c_int, c_int),
    #[allow(dead_code)]
    gl_gen_buffers: unsafe extern "C" fn(c_int, *mut c_uint),
    gl_delete_buffers: Option<unsafe extern "C" fn(c_int, *const c_uint)>,
    gl_bind_buffer: unsafe extern "C" fn(c_uint, c_uint),
    gl_buffer_data: unsafe extern "C" fn(c_uint, isize, *const c_void, c_uint),
    gl_gen_textures: unsafe extern "C" fn(c_int, *mut c_uint),
    gl_delete_textures: unsafe extern "C" fn(c_int, *const c_uint),
    gl_bind_texture: unsafe extern "C" fn(c_uint, c_uint),
    gl_active_texture: unsafe extern "C" fn(c_uint),
    gl_tex_param_i: unsafe extern "C" fn(c_uint, c_uint, c_int),
    gl_tex_image_2d: unsafe extern "C" fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void),
    gl_pixel_store_i: unsafe extern "C" fn(c_uint, c_int),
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
            macro_rules! opt_sym {
                ($n:expr, $t:ty) => {{
                    let cs = CString::new($n).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, $t>(p)) }
                }};
            }
            let gl_create_shader = sym!("glCreateShader", unsafe extern "C" fn(c_uint) -> c_uint);
            let gl_shader_src = sym!("glShaderSource", unsafe extern "C" fn(c_uint, c_int, *const *const c_char, *const c_int));
            let gl_compile = sym!("glCompileShader", unsafe extern "C" fn(c_uint));
            let gl_create_prog = sym!("glCreateProgram", unsafe extern "C" fn() -> c_uint);
            let gl_delete_shader = opt_sym!("glDeleteShader", unsafe extern "C" fn(c_uint));
            let gl_delete_program = opt_sym!("glDeleteProgram", unsafe extern "C" fn(c_uint));
            let gl_attach = sym!("glAttachShader", unsafe extern "C" fn(c_uint, c_uint));
            let gl_bind_attr = sym!("glBindAttribLocation", unsafe extern "C" fn(c_uint, c_uint, *const c_char));
            let gl_link = sym!("glLinkProgram", unsafe extern "C" fn(c_uint));
            let gl_get_shader_iv = opt_sym!("glGetShaderiv", unsafe extern "C" fn(c_uint, c_uint, *mut c_int));
            let gl_get_shader_log = opt_sym!("glGetShaderInfoLog", unsafe extern "C" fn(c_uint, c_int, *mut c_int, *mut c_char));
            let gl_get_prog_iv = opt_sym!("glGetProgramiv", unsafe extern "C" fn(c_uint, c_uint, *mut c_int));
            let gl_get_prog_log = opt_sym!("glGetProgramInfoLog", unsafe extern "C" fn(c_uint, c_int, *mut c_int, *mut c_char));
            let gl_get_uni = sym!("glGetUniformLocation", unsafe extern "C" fn(c_uint, *const c_char) -> c_int);
            let gl_use_program = sym!("glUseProgram", unsafe extern "C" fn(c_uint));
            let gl_uniform1i = sym!("glUniform1i", unsafe extern "C" fn(c_int, c_int));

            let c_apos = CString::new("a_pos").unwrap();
            let c_auv = CString::new("a_uv").unwrap();
            let c_acol = CString::new("a_col").unwrap();

            let compile_prog = |vs_s: &str, fs_s: &str, has_col: bool| -> Result<c_uint> {
                let vs_c = CString::new(vs_s).unwrap();
                let fs_c = CString::new(fs_s).unwrap();
                let vs = gl_create_shader(0x8B31);
                let vp = vs_c.as_ptr();
                gl_shader_src(vs, 1, &vp, std::ptr::null());
                gl_compile(vs);
                if let Some(get_iv) = gl_get_shader_iv {
                    let mut ok: c_int = 0;
                    get_iv(vs, 0x8B81, &mut ok);
                    if ok == 0 {
                        let mut buf = [0u8; 512];
                        let mut len: c_int = 0;
                        if let Some(get_log) = gl_get_shader_log {
                            get_log(vs, buf.len() as c_int, &mut len, buf.as_mut_ptr() as *mut c_char);
                        }
                        if let Some(del) = gl_delete_shader { del(vs); }
                        let msg = String::from_utf8_lossy(&buf[..(len.max(0) as usize).min(buf.len())]).into_owned();
                        return Err(Error::Platform(format!("GLES2 VS compile failed: {}", msg)));
                    }
                }
                let fs = gl_create_shader(0x8B30);
                let fp = fs_c.as_ptr();
                gl_shader_src(fs, 1, &fp, std::ptr::null());
                gl_compile(fs);
                if let Some(get_iv) = gl_get_shader_iv {
                    let mut ok: c_int = 0;
                    get_iv(fs, 0x8B81, &mut ok);
                    if ok == 0 {
                        let mut buf = [0u8; 512];
                        let mut len: c_int = 0;
                        if let Some(get_log) = gl_get_shader_log {
                            get_log(fs, buf.len() as c_int, &mut len, buf.as_mut_ptr() as *mut c_char);
                        }
                        if let Some(del) = gl_delete_shader { del(vs); del(fs); }
                        let msg = String::from_utf8_lossy(&buf[..(len.max(0) as usize).min(buf.len())]).into_owned();
                        return Err(Error::Platform(format!("GLES2 FS compile failed: {}", msg)));
                    }
                }
                let p = gl_create_prog();
                gl_attach(p, vs);
                gl_attach(p, fs);
                gl_bind_attr(p, 0, c_apos.as_ptr());
                gl_bind_attr(p, 1, c_auv.as_ptr());
                if has_col { gl_bind_attr(p, 2, c_acol.as_ptr()); }
                gl_link(p);
                if let Some(del) = gl_delete_shader {
                    del(vs);
                    del(fs);
                }
                if let Some(get_iv) = gl_get_prog_iv {
                    let mut ok: c_int = 0;
                    get_iv(p, 0x8B82, &mut ok);
                    if ok == 0 {
                        let mut buf = [0u8; 512];
                        let mut len: c_int = 0;
                        if let Some(get_log) = gl_get_prog_log {
                            get_log(p, buf.len() as c_int, &mut len, buf.as_mut_ptr() as *mut c_char);
                        }
                        if let Some(del_p) = gl_delete_program { del_p(p); }
                        let msg = String::from_utf8_lossy(&buf[..(len.max(0) as usize).min(buf.len())]).into_owned();
                        return Err(Error::Platform(format!("GLES2 program link failed: {}", msg)));
                    }
                }
                Ok(p)
            };

            let tex_batch_vs = "
                attribute vec2 a_pos;
                attribute vec2 a_uv;
                attribute vec4 a_col;
                varying vec2 v_uv;
                varying vec4 v_col;
                void main() {
                    v_uv = a_uv;
                    v_col = a_col;
                    gl_Position = vec4(a_pos, 0.0, 1.0);
                }
            ";
            let alpha_tex_fs = "
                #ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
                varying vec2 v_uv;
                varying vec4 v_col;
                uniform sampler2D u_tex;
                void main() {
                    gl_FragColor = vec4(v_col.rgb, texture2D(u_tex, v_uv).a * v_col.a);
                }
            ";
            let rgba_tex_fs = "
                precision mediump float;
                varying vec2 v_uv;
                varying vec4 v_col;
                uniform sampler2D u_tex;
                void main() {
                    gl_FragColor = texture2D(u_tex, v_uv) * v_col;
                }
            ";
            let rect_vs = "
                attribute vec2 a_pos;
                attribute vec2 a_uv;
                varying vec2 v_uv;
                void main() {
                    v_uv = a_uv;
                    gl_Position = vec4(a_pos, 0.0, 1.0);
                }
            ";
            let rect_fs = "
                precision mediump float;
                varying vec2 v_uv;
                uniform vec2 u_size;
                uniform float u_radius;
                uniform vec4 u_top;
                uniform vec4 u_bot;
                uniform vec4 u_stroke_col;
                uniform float u_stroke_w;
                float sdfBox(vec2 p, vec2 b, float r) {
                    vec2 q = abs(p) - b + vec2(r);
                    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
                }
                void main() {
                    vec4 fill = mix(u_top, u_bot, clamp(v_uv.y, 0.0, 1.0));
                    vec2 p = (v_uv - 0.5) * u_size;
                    vec2 half_s = u_size * 0.5 - vec2(u_stroke_w);
                    float r = min(u_radius, min(half_s.x, half_s.y));
                    float d = sdfBox(p, half_s, r);
                    float fill_a = clamp(0.5 - d, 0.0, 1.0) * fill.a;
                    vec4 out_col = vec4(fill.rgb, fill_a);
                    if (u_stroke_w > 0.05) {
                        float sa = clamp(u_stroke_w - d + 0.5, 0.0, 1.0) * clamp(d + 0.5, 0.0, 1.0) * u_stroke_col.a;
                        out_col = vec4(mix(out_col.rgb, u_stroke_col.rgb, sa), max(out_col.a, sa));
                    }
                    gl_FragColor = out_col;
                }
            ";
            let tex_fs = "
                precision mediump float;
                varying vec2 v_uv;
                uniform sampler2D u_tex;
                uniform vec4 u_tint;
                uniform int u_mode;
                uniform vec2 u_size;
                uniform float u_radius;
                uniform vec4 u_box_uv;
                float sdfBox(vec2 p, vec2 b, float r) {
                    vec2 q = abs(p) - b + vec2(r);
                    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
                }
                void main() {
                    vec4 s = texture2D(u_tex, v_uv);
                    vec4 col = vec4(s.rgb * u_tint.rgb, s.a * u_tint.a);
                    vec2 local_uv = (v_uv - u_box_uv.xy) / max(u_box_uv.zw, vec2(0.0001));
                    vec2 p = (local_uv - 0.5) * u_size;
                    float d = sdfBox(p, u_size * 0.5, min(u_radius, min(u_size.x, u_size.y) * 0.5));
                    col.a *= clamp(0.5 - d, 0.0, 1.0);
                    gl_FragColor = col;
                }
            ";

            let solid_fs = "precision lowp float; varying vec4 v_col; void main(){ gl_FragColor = v_col; }";
            let solid_prog = compile_prog(tex_batch_vs, solid_fs, true)?;
            let alpha_prog = compile_prog(tex_batch_vs, alpha_tex_fs, true)?;
            let rgba_prog = compile_prog(tex_batch_vs, rgba_tex_fs, true)?;
            let rect_prog = compile_prog(rect_vs, rect_fs, false)?;
            let tex_prog = compile_prog(rect_vs, tex_fs, false)?;

            macro_rules! uni { ($p:expr, $n:expr) => { gl_get_uni($p, CString::new($n).unwrap().as_ptr()) }; }

            gl_use_program(alpha_prog);
            gl_uniform1i(uni!(alpha_prog, "u_tex"), 0);
            gl_use_program(rgba_prog);
            gl_uniform1i(uni!(rgba_prog, "u_tex"), 0);
            gl_use_program(0);

            let gl_gen_buffers = sym!("glGenBuffers", unsafe extern "C" fn(c_int, *mut c_uint));
            let gl_delete_buffers = opt_sym!("glDeleteBuffers", unsafe extern "C" fn(c_int, *const c_uint));
            let gl_bind_buffer = sym!("glBindBuffer", unsafe extern "C" fn(c_uint, c_uint));
            let gl_buffer_data = sym!("glBufferData", unsafe extern "C" fn(c_uint, isize, *const c_void, c_uint));
            let mut batch_vbos: [c_uint; 2] = [0, 0];
            gl_gen_buffers(2, batch_vbos.as_mut_ptr());
            let gl_disable = sym!("glDisable", unsafe extern "C" fn(c_uint));
            gl_disable(0x0BD0);
            gl_disable(0x0B71);

            let gl_gen_textures = sym!("glGenTextures", unsafe extern "C" fn(c_int, *mut c_uint));
            let gl_delete_textures = sym!("glDeleteTextures", unsafe extern "C" fn(c_int, *const c_uint));
            let gl_bind_texture = sym!("glBindTexture", unsafe extern "C" fn(c_uint, c_uint));
            let gl_tex_param_i = sym!("glTexParameteri", unsafe extern "C" fn(c_uint, c_uint, c_int));
            let gl_tex_image_2d = sym!("glTexImage2D", unsafe extern "C" fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void));
            let gl_pixel_store_i = sym!("glPixelStorei", unsafe extern "C" fn(c_uint, c_int));

            gl_pixel_store_i(0x0CF5, 1);

            // Pre-baked 64x64 antialiased circle / 9-slice corner alpha texture
            let mut circle_tex: c_uint = 0;
            gl_gen_textures(1, &mut circle_tex);
            gl_bind_texture(0x0DE1, circle_tex);
            gl_tex_param_i(0x0DE1, 0x2801, 0x2601);
            gl_tex_param_i(0x0DE1, 0x2800, 0x2601);
            gl_tex_param_i(0x0DE1, 0x2802, 0x812F);
            gl_tex_param_i(0x0DE1, 0x2803, 0x812F);
            let circle_alpha = generate_circle_atlas_64();
            gl_tex_image_2d(0x0DE1, 0, 0x1906, 64, 64, 0, 0x1906, 0x1401, circle_alpha.as_ptr() as *const c_void);

            let gl_gen_mipmap = opt_sym!("glGenerateMipmap", unsafe extern "C" fn(c_uint));
            let mut font_tex: c_uint = 0;
            gl_gen_textures(1, &mut font_tex);
            gl_bind_texture(0x0DE1, font_tex);
            let font_pot = ATLAS_W.is_power_of_two() && ATLAS_H.is_power_of_two();
            let font_min_filter = if font_pot && gl_gen_mipmap.is_some() { 0x2703 } else { 0x2601 };
            gl_tex_param_i(0x0DE1, 0x2801, font_min_filter);
            gl_tex_param_i(0x0DE1, 0x2800, 0x2601);
            gl_tex_param_i(0x0DE1, 0x2802, 0x812F);
            gl_tex_param_i(0x0DE1, 0x2803, 0x812F);
            let font_alpha = decode_atlas_alpha();
            gl_tex_image_2d(0x0DE1, 0, 0x1906, ATLAS_W as c_int, ATLAS_H as c_int, 0, 0x1906, 0x1401, font_alpha.as_ptr() as *const c_void);
            if font_pot {
                if let Some(gen_mm) = gl_gen_mipmap {
                    gen_mm(0x0DE1);
                }
            }

            let mut icon_tex: c_uint = 0;
            gl_gen_textures(1, &mut icon_tex);
            gl_bind_texture(0x0DE1, icon_tex);
            gl_tex_param_i(0x0DE1, 0x2801, 0x2601);
            gl_tex_param_i(0x0DE1, 0x2800, 0x2601);
            gl_tex_param_i(0x0DE1, 0x2802, 0x812F);
            gl_tex_param_i(0x0DE1, 0x2803, 0x812F);
            let icon_rgba = decode_icon_atlas_rgba();
            gl_tex_image_2d(0x0DE1, 0, 0x1908, ICON_ATLAS_W as c_int, ICON_ATLAS_H as c_int, 0, 0x1908, 0x1401, icon_rgba.as_ptr() as *const c_void);

            Ok(Self {
                _lib: handle,
                solid_prog,
                alpha_prog,
                rgba_prog,
                rect_prog,
                rect_u_size: uni!(rect_prog, "u_size"),
                rect_u_radius: uni!(rect_prog, "u_radius"),
                rect_u_top: uni!(rect_prog, "u_top"),
                rect_u_bot: uni!(rect_prog, "u_bot"),
                rect_u_stroke_col: uni!(rect_prog, "u_stroke_col"),
                rect_u_stroke_w: uni!(rect_prog, "u_stroke_w"),
                tex_prog,
                tex_u_tex: uni!(tex_prog, "u_tex"),
                tex_u_tint: uni!(tex_prog, "u_tint"),
                tex_u_mode: uni!(tex_prog, "u_mode"),
                tex_u_size: uni!(tex_prog, "u_size"),
                tex_u_radius: uni!(tex_prog, "u_radius"),
                tex_u_box_uv: uni!(tex_prog, "u_box_uv"),
                batch_vbos,
                vbo_idx: 0,
                batch_verts: Vec::with_capacity(4096),
                runs: Vec::with_capacity(64),
                active_prog: 0,
                active_tex: 0,
                circle_tex,
                font_tex,
                icon_tex,
                thumb_textures: ByteBoundedLru::new(24 * 1024 * 1024),
                thumb_uploaded_at: std::collections::HashMap::new(),
                gl_viewport: sym!("glViewport", unsafe extern "C" fn(c_int, c_int, c_int, c_int)),
                gl_clear_color: sym!("glClearColor", unsafe extern "C" fn(c_float, c_float, c_float, c_float)),
                gl_clear: sym!("glClear", unsafe extern "C" fn(c_uint)),
                gl_enable: sym!("glEnable", unsafe extern "C" fn(c_uint)),
                gl_blend_func: sym!("glBlendFunc", unsafe extern "C" fn(c_uint, c_uint)),
                gl_blend_func_separate: opt_sym!("glBlendFuncSeparate", unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint)),
                gl_use_program,
                gl_delete_program,
                gl_enable_vattr: sym!("glEnableVertexAttribArray", unsafe extern "C" fn(c_uint)),
                gl_disable_vattr: sym!("glDisableVertexAttribArray", unsafe extern "C" fn(c_uint)),
                gl_vattr_ptr: sym!("glVertexAttribPointer", unsafe extern "C" fn(c_uint, c_int, c_uint, u8, c_int, *const c_void)),
                gl_uniform1i,
                gl_uniform1f: sym!("glUniform1f", unsafe extern "C" fn(c_int, c_float)),
                gl_uniform2f: sym!("glUniform2f", unsafe extern "C" fn(c_int, c_float, c_float)),
                gl_uniform4f: sym!("glUniform4f", unsafe extern "C" fn(c_int, c_float, c_float, c_float, c_float)),
                gl_draw_arrays: sym!("glDrawArrays", unsafe extern "C" fn(c_uint, c_int, c_int)),
                gl_gen_buffers,
                gl_delete_buffers,
                gl_bind_buffer,
                gl_buffer_data,
                gl_gen_textures,
                gl_delete_textures,
                gl_bind_texture,
                gl_active_texture: sym!("glActiveTexture", unsafe extern "C" fn(c_uint)),
                gl_tex_param_i,
                gl_tex_image_2d,
                gl_pixel_store_i,
            })
        }
    }

    pub fn set_vram_limit_mb(&mut self, mb: usize) {
        let bytes = mb.clamp(16, 64) * 1024 * 1024;
        let evicted = self.thumb_textures.set_max_bytes(bytes);
        if !evicted.is_empty() {
            let tex_ids: Vec<c_uint> = evicted.into_iter().map(|e| e.tex).collect();
            unsafe { (self.gl_delete_textures)(tex_ids.len() as c_int, tex_ids.as_ptr()); }
        }
    }

    /// Uploads a decoded RGBA texture to GLES2 VRAM and returns any LRU-evicted keys
    /// so the caller can keep its download dedup set synchronized with VRAM.
    pub fn upload_image(&mut self, key: &str, img: &RgbaImage) -> Vec<String> {
        self.upload_image_with_flags(key, img, false)
    }

    /// Uploads a decoded RGBA texture with `prerounded` metadata so already CPU-rounded
    /// thumbnails/avatars render through fast `RgbaTex` instead of the `RoundedTex` SDF shader.
    pub fn upload_image_with_flags(&mut self, key: &str, img: &RgbaImage, prerounded: bool) -> Vec<String> {
        if self.thumb_textures.contains_key(key) || img.width == 0 || img.height == 0 {
            return Vec::new();
        }
        self.upload_image_inner(key, img, true, prerounded)
    }

    /// Replaces (or inserts) a texture in GLES2 VRAM without fade-in (used for live storyboard tiles).
    pub fn replace_image(&mut self, key: &str, img: &RgbaImage) -> Vec<String> {
        if img.width == 0 || img.height == 0 {
            return Vec::new();
        }
        self.upload_image_inner(key, img, false, false)
    }

    /// Removes a specific texture from GLES2 VRAM (e.g. clearing storyboard preview on video switch).
    pub fn remove_image(&mut self, key: &str) {
        self.thumb_uploaded_at.remove(key);
        if let Some(entry) = self.thumb_textures.remove(key) {
            if self.active_tex == entry.tex {
                self.active_tex = 0;
            }
            unsafe { (self.gl_delete_textures)(1, &entry.tex); }
        }
    }

    pub fn has_fading_textures(&self) -> bool {
        self.thumb_uploaded_at.values().any(|t| t.elapsed().as_secs_f32() < 0.25)
    }

    fn upload_image_inner(&mut self, key: &str, img: &RgbaImage, with_fade: bool, prerounded: bool) -> Vec<String> {
        if img.width == 0 || img.height == 0 {
            return Vec::new();
        }
        let size_bytes = match (img.width as usize)
            .checked_mul(img.height as usize)
            .and_then(|p| p.checked_mul(4))
        {
            Some(sz) if img.data.len() >= sz => sz,
            _ => {
                rusttube_core::rt_warn!("gles2", "upload_image_inner: truncated RGBA buffer for key={} ({}x{}, len={})", key, img.width, img.height, img.data.len());
                return Vec::new();
            }
        };
        unsafe {
            let mut tex: c_uint = 0;
            (self.gl_gen_textures)(1, &mut tex);
            if tex == 0 {
                rusttube_core::rt_warn!("gles2", "upload_image_inner: glGenTextures returned 0 for key={}", key);
                return Vec::new();
            }
            (self.gl_bind_texture)(0x0DE1, tex);
            self.active_tex = tex;
            (self.gl_pixel_store_i)(0x0CF5, 1);
            (self.gl_tex_param_i)(0x0DE1, 0x2801, 0x2601);
            (self.gl_tex_param_i)(0x0DE1, 0x2800, 0x2601);
            (self.gl_tex_param_i)(0x0DE1, 0x2802, 0x812F);
            (self.gl_tex_param_i)(0x0DE1, 0x2803, 0x812F);
            (self.gl_tex_image_2d)(0x0DE1, 0, 0x1908, img.width as c_int, img.height as c_int, 0, 0x1908, 0x1401, img.data.as_ptr() as *const c_void);
            let evicted = self.thumb_textures.insert_with_keys(key.to_string(), TexEntry { tex, prerounded }, size_bytes);
            if with_fade {
                self.thumb_uploaded_at.insert(key.to_string(), std::time::Instant::now());
            } else {
                self.thumb_uploaded_at.remove(key);
            }
            if evicted.is_empty() {
                return Vec::new();
            }
            let mut evicted_keys = Vec::with_capacity(evicted.len());
            let mut evicted_tex = Vec::with_capacity(evicted.len());
            for (k, t) in evicted {
                if k != key {
                    self.thumb_uploaded_at.remove(&k);
                    evicted_keys.push(k);
                }
                evicted_tex.push(t.tex);
            }
            (self.gl_delete_textures)(evicted_tex.len() as c_int, evicted_tex.as_ptr());
            evicted_keys
        }
    }

    #[inline]
    unsafe fn use_prog(&mut self, prog: c_uint) {
        if self.active_prog != prog {
            (self.gl_use_program)(prog);
            self.active_prog = prog;
        }
    }

    #[inline]
    unsafe fn bind_tex(&mut self, tex: c_uint) {
        if self.active_tex != tex {
            (self.gl_bind_texture)(0x0DE1, tex);
            self.active_tex = tex;
        }
    }

    #[inline]
    fn push_quad(&mut self, kind: DrawRunKind, x0: f32, y0: f32, x1: f32, y1: f32, u0: f32, v0: f32, u1: f32, v1: f32, top: Rgba, bot: Rgba) {
        let start = self.batch_verts.len() as c_int;
        self.batch_verts.extend_from_slice(&[
            BatchVert { x: x0, y: y0, u: u0, v: v0, col: top },
            BatchVert { x: x1, y: y0, u: u1, v: v0, col: top },
            BatchVert { x: x0, y: y1, u: u0, v: v1, col: bot },
            BatchVert { x: x1, y: y0, u: u1, v: v0, col: top },
            BatchVert { x: x1, y: y1, u: u1, v: v1, col: bot },
            BatchVert { x: x0, y: y1, u: u0, v: v1, col: bot },
        ]);
        let can_merge = match (self.runs.last(), kind) {
            (Some(last), DrawRunKind::Solid) => matches!(last.kind, DrawRunKind::Solid),
            (Some(last), DrawRunKind::AlphaTex(t)) => matches!(last.kind, DrawRunKind::AlphaTex(lt) if lt == t),
            (Some(last), DrawRunKind::RgbaTex(t)) => matches!(last.kind, DrawRunKind::RgbaTex(lt) if lt == t),
            _ => false,
        };
        if can_merge {
            if let Some(last) = self.runs.last_mut() {
                last.count += 6;
            }
        } else {
            self.runs.push(DrawRun { kind, start, count: 6 });
        }
    }

    #[inline]
    fn push_9slice_rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, top: Rgba, bot: Rgba) {
        let k = DrawRunKind::AlphaTex(self.circle_tex);
        let r = radius.min(w * 0.5).min(h * 0.5);
        if r < 1.0 {
            self.push_quad(DrawRunKind::Solid, ndc_x(x), ndc_y(y), ndc_x(x + w), ndc_y(y + h), 0.5, 0.5, 0.5, 0.5, top, bot);
            return;
        }
        let lerp_col = |t: f32| -> Rgba {
            [
                (top[0] as f32 + (bot[0] as f32 - top[0] as f32) * t).round() as u8,
                (top[1] as f32 + (bot[1] as f32 - top[1] as f32) * t).round() as u8,
                (top[2] as f32 + (bot[2] as f32 - top[2] as f32) * t).round() as u8,
                (top[3] as f32 + (bot[3] as f32 - top[3] as f32) * t).round() as u8,
            ]
        };
        let c_top_mid = if top == bot { top } else { lerp_col(r / h) };
        let c_bot_mid = if top == bot { bot } else { lerp_col((h - r) / h) };

        let x0 = ndc_x(x);
        let x1 = ndc_x(x + r);
        let x2 = ndc_x(x + w - r);
        let x3 = ndc_x(x + w);
        let y0 = ndc_y(y);
        let y1 = ndc_y(y + r);
        let y2 = ndc_y(y + h - r);
        let y3 = ndc_y(y + h);

        // 4 antialiased corners from pre-baked 64x64 circle_tex
        self.push_quad(k, x0, y0, x1, y1, 0.0, 0.0, 0.5, 0.5, top, c_top_mid);
        self.push_quad(k, x2, y0, x3, y1, 0.5, 0.0, 1.0, 0.5, top, c_top_mid);
        self.push_quad(k, x0, y2, x1, y3, 0.0, 0.5, 0.5, 1.0, c_bot_mid, bot);
        self.push_quad(k, x2, y2, x3, y3, 0.5, 0.5, 1.0, 1.0, c_bot_mid, bot);
        // 3 interior non-overlapping strips using opaque center pixel (0.5, 0.5)
        if w > r * 2.0 {
            self.push_quad(k, x1, y0, x2, y1, 0.5, 0.5, 0.5, 0.5, top, c_top_mid);
            self.push_quad(k, x1, y2, x2, y3, 0.5, 0.5, 0.5, 0.5, c_bot_mid, bot);
        }
        if h > r * 2.0 {
            self.push_quad(k, x0, y1, x3, y2, 0.5, 0.5, 0.5, 0.5, c_top_mid, c_bot_mid);
        }
    }

    pub fn render(&mut self, dl: &DrawList, bg: Rgba, width: i32, height: i32) {
        self.batch_verts.clear();
        self.runs.clear();

        // Phase 1: Build ENTIRE frame geometry in CPU RAM (zero GL calls!)
        for cmd in &dl.commands {
            match cmd {
                DrawCmd::RoundedRect { x, y, w, h, radius, fill, stroke } => {
                    let (sw, sc) = stroke.unwrap_or((0.0, [0, 0, 0, 0]));
                    let rx = *x - sw;
                    let ry = *y - sw;
                    let rw = *w + sw * 2.0;
                    let rh = *h + sw * 2.0;
                    if is_offscreen(rx, ry, rw, rh) { continue; }
                    if sw < 0.05 {
                        self.push_9slice_rounded_rect(rx, ry, rw, rh, *radius, *fill, *fill);
                    } else if *radius >= 2.0 && fill[3] == 0 && sc[3] > 0 {
                        let c = (*radius + sw).min(rw * 0.5).min(rh * 0.5);
                        if rw > c * 2.0 + 1.0 && rh > c * 2.0 + 1.0 {
                            let quads = build_hollow_rounded_frame_quads(rx, ry, rw, rh, *radius, sc, sw);
                            for q in &quads {
                                self.push_quad(
                                    q.kind,
                                    ndc_x(q.x0), ndc_y(q.y0), ndc_x(q.x1), ndc_y(q.y1),
                                    q.u0, q.v0, q.u1, q.v1,
                                    q.color, q.color,
                                );
                            }
                        } else {
                            let k = DrawRunKind::SdfRect { w: rw, h: rh, radius: *radius, top: *fill, bot: *fill, sc, sw };
                            self.push_quad(k, ndc_x(rx), ndc_y(ry), ndc_x(rx + rw), ndc_y(ry + rh), 0.0, 0.0, 1.0, 1.0, *fill, *fill);
                        }
                    } else if *radius >= 2.0 {
                        let k = DrawRunKind::SdfRect { w: rw, h: rh, radius: *radius, top: *fill, bot: *fill, sc, sw };
                        self.push_quad(k, ndc_x(rx), ndc_y(ry), ndc_x(rx + rw), ndc_y(ry + rh), 0.0, 0.0, 1.0, 1.0, *fill, *fill);
                    } else {
                      if fill[3] > 0 {
    self.push_9slice_rounded_rect(rx, ry, rw, rh, *radius, *fill, *fill);
}
if sc[3] > 0 {
    let side_h = (rh - sw * 2.0).max(0.0);
    self.push_quad(DrawRunKind::Solid, ndc_x(rx), ndc_y(ry), ndc_x(rx + rw), ndc_y(ry + sw), 0.5, 0.5, 0.5, 0.5, sc, sc);
    self.push_quad(DrawRunKind::Solid, ndc_x(rx), ndc_y(ry + rh - sw), ndc_x(rx + rw), ndc_y(ry + rh), 0.5, 0.5, 0.5, 0.5, sc, sc);
    if side_h > 0.0 {
        self.push_quad(DrawRunKind::Solid, ndc_x(rx), ndc_y(ry + sw), ndc_x(rx + sw), ndc_y(ry + sw + side_h), 0.5, 0.5, 0.5, 0.5, sc, sc);
        self.push_quad(DrawRunKind::Solid, ndc_x(rx + rw - sw), ndc_y(ry + sw), ndc_x(rx + rw), ndc_y(ry + sw + side_h), 0.5, 0.5, 0.5, 0.5, sc, sc);
    }
}
                    }
                }
                DrawCmd::GradientRect { x, y, w, h, radius, top, bottom } => {
                    if is_offscreen(*x, *y, *w, *h) { continue; }
                    self.push_9slice_rounded_rect(*x, *y, *w, *h, *radius, *top, *bottom);
                }
                DrawCmd::Circle { cx, cy, r, fill } => {
                    let x = *cx - *r;
                    let y = *cy - *r;
                    let d = *r * 2.0;
                    if is_offscreen(x, y, d, d) { continue; }
                    let k = DrawRunKind::AlphaTex(self.circle_tex);
                    self.push_quad(k, ndc_x(x), ndc_y(y), ndc_x(x + d), ndc_y(y + d), 0.0, 0.0, 1.0, 1.0, *fill, *fill);
                }
                DrawCmd::Icon { kind, cx, cy, size, tint } => {
                    let r = icon_rect(*kind);
                    let dh = *size;
                    let dw = *size * (r.w as f32 / r.h as f32);
                    let x = *cx - dw * 0.5;
                    let y = *cy - dh * 0.5;
                    if is_offscreen(x, y, dw, dh) { continue; }
                    let u0 = r.x as f32 * INV_ICON_W;
                    let v0 = r.y as f32 * INV_ICON_H;
                    let u1 = (r.x + r.w) as f32 * INV_ICON_W;
                    let v1 = (r.y + r.h) as f32 * INV_ICON_H;
                    let k = if r.full_color {
                        DrawRunKind::RgbaTex(self.icon_tex)
                    } else {
                        DrawRunKind::AlphaTex(self.icon_tex)
                    };
                    self.push_quad(k, ndc_x(x), ndc_y(y), ndc_x(x + dw), ndc_y(y + dh), u0, v0, u1, v1, *tint, *tint);
                }
                DrawCmd::Image { key, x, y, w, h, radius } => {
                    if is_offscreen(*x, *y, *w, *h) { continue; }
                    if let Some(entry) = self.thumb_textures.get(key).copied() {
                        let gpu_r = *radius;
                        let mut fade_done = false;
                        let alpha_f = match self.thumb_uploaded_at.get(key) {
                            Some(t) => {
                                let p = (t.elapsed().as_secs_f32() / 0.18).min(1.0);
                                if p >= 1.0 {
                                    fade_done = true;
                                    1.0
                                } else {
                                    let inv = 1.0 - p;
                                    1.0 - inv * inv * inv
                                }
                            }
                            None => 1.0,
                        };
                        if fade_done {
                            self.thumb_uploaded_at.remove(key);
                        }
                        let alpha_u8 = (alpha_f * 255.0).round().clamp(0.0, 255.0) as u8;
                        if alpha_u8 < 255 {
                            self.push_9slice_rounded_rect(*x, *y, *w, *h, *radius, [0x2A, 0x2A, 0x30, 0xFF], [0x1A, 0x1A, 0x1E, 0xFF]);
                        }
                        let tint = [255, 255, 255, alpha_u8];
                        let img_kind = select_image_run_kind(entry, *w, *h, gpu_r, alpha_u8);
                        self.push_quad(img_kind, ndc_x(*x), ndc_y(*y), ndc_x(*x + *w), ndc_y(*y + *h), 0.0, 0.0, 1.0, 1.0, tint, tint);
                    } else {
                        self.push_9slice_rounded_rect(*x, *y, *w, *h, *radius, [0x2A, 0x2A, 0x30, 0xFF], [0x1A, 0x1A, 0x1E, 0xFF]);
                    }
                }
                DrawCmd::Text { x, y, size, color, bold, text, max_width } => {
                    if text.is_empty() || *y > LOGICAL_HEIGHT || *y + *size * 1.4 < 0.0 || *x >= LOGICAL_WIDTH {
                        continue;
                    }
                    let scale = *size / BAKED_SIZE;
                    let mut pen_x = *x;
                    let limit = max_width.map(|mw| *x + mw).unwrap_or(LOGICAL_WIDTH).min(LOGICAL_WIDTH + 64.0);
                    let k = DrawRunKind::AlphaTex(self.font_tex);
                    for ch in text.chars() {
                        let g = match find_glyph(ch, *bold) {
                            Some(g) => g,
                            None => {
    let fb = match ch {
        '\u{00A0}' | '\u{2009}' | '\u{202F}' => ' ',
        '\u{201C}' | '\u{201D}' | '\u{201E}' => '"',
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '`' => '\'',
        '\u{2212}' => '-',
        '\u{0406}' | '\u{0407}' => 'I',
        '\u{0456}' | '\u{0457}' => 'i',
        '\u{0404}' => '\u{042D}',
        '\u{0454}' => '\u{044D}',
        '\u{0490}' => '\u{0413}',
        '\u{0491}' => '\u{0433}',
        '\u{040E}' => '\u{0423}',
        '\u{045E}' => '\u{0443}',
        _ => ch,
    };
    if fb != ch {
        match find_glyph(fb, *bold) {
            Some(g) => g,
            None => { pen_x += *size * 0.45; continue; }
        }
    } else {
        pen_x += *size * 0.45;
        continue;
    }
                        }
                        };
                        let adv = (g.adv_16 as f32 / 16.0) * scale;
                        if pen_x + adv > limit + 2.0 { break; }
                        if g.w > 0 && g.h > 0 {
                            let gx = pen_x + g.xoff as f32 * scale;
                            let gy = *y + g.yoff as f32 * scale;
                            let gw = g.w as f32 * scale;
                            let gh = g.h as f32 * scale;
                            if gx + gw > 0.0 && gx < LOGICAL_WIDTH && gy + gh > 0.0 && gy < LOGICAL_HEIGHT {
                                let u0 = g.x as f32 * INV_ATLAS_W;
                                let v0 = g.y as f32 * INV_ATLAS_H;
                                let u1 = (g.x + g.w) as f32 * INV_ATLAS_W;
                                let v1 = (g.y + g.h) as f32 * INV_ATLAS_H;
                                self.push_quad(k, ndc_x(gx), ndc_y(gy), ndc_x(gx + gw), ndc_y(gy + gh), u0, v0, u1, v1, *color, *color);
                            }
                        }
                        pen_x += adv;
                    }
                }
            }
        }

        // Phase 2: SINGLE glBufferData upload for the entire frame + replay minimal DrawRuns
        unsafe {
            (self.gl_viewport)(0, 0, width, height);
            (self.gl_enable)(0x0BE2);
            if let Some(bfs) = self.gl_blend_func_separate {
                bfs(0x0302, 0x0303, 0x0001, 0x0303);
            } else {
                (self.gl_blend_func)(0x0302, 0x0303);
            }
            (self.gl_clear_color)(
                bg[0] as f32 * INV_255,
                bg[1] as f32 * INV_255,
                bg[2] as f32 * INV_255,
                bg[3] as f32 * INV_255,
            );
            (self.gl_clear)(0x4000);
            if self.batch_verts.is_empty() {
                return;
            }
            (self.gl_active_texture)(0x84C0);
            self.vbo_idx ^= 1;
            let vbo = self.batch_vbos[self.vbo_idx];
            (self.gl_bind_buffer)(0x8892, vbo);
            let stride = std::mem::size_of::<BatchVert>() as c_int;
            let byte_len = (self.batch_verts.len() * std::mem::size_of::<BatchVert>()) as isize;
            (self.gl_buffer_data)(0x8892, byte_len, self.batch_verts.as_ptr() as *const c_void, 0x88E0);

            (self.gl_enable_vattr)(0);
            (self.gl_enable_vattr)(1);
            (self.gl_enable_vattr)(2);
            (self.gl_vattr_ptr)(0, 2, 0x1406, 0, stride, std::ptr::null());
            (self.gl_vattr_ptr)(1, 2, 0x1406, 0, stride, 8 as *const c_void);
            (self.gl_vattr_ptr)(2, 4, 0x1401, 1, stride, 16 as *const c_void);

            self.active_prog = 0;
            self.active_tex = 0;
            let n_runs = self.runs.len();
            for i in 0..n_runs {
                let run = self.runs[i];
                match run.kind {
                    DrawRunKind::Solid => {
                        self.use_prog(self.solid_prog);
                    }
                    DrawRunKind::AlphaTex(tex) => {
                        self.use_prog(self.alpha_prog);
                        self.bind_tex(tex);
                    }
                    DrawRunKind::RgbaTex(tex) => {
                        self.use_prog(self.rgba_prog);
                        self.bind_tex(tex);
                    }
                    DrawRunKind::SdfRect { w, h, radius, top, bot, sc, sw } => {
                        self.use_prog(self.rect_prog);
                        (self.gl_uniform2f)(self.rect_u_size, w, h);
                        (self.gl_uniform1f)(self.rect_u_radius, radius);
                        (self.gl_uniform4f)(self.rect_u_top, top[0] as f32 * INV_255, top[1] as f32 * INV_255, top[2] as f32 * INV_255, top[3] as f32 * INV_255);
                        (self.gl_uniform4f)(self.rect_u_bot, bot[0] as f32 * INV_255, bot[1] as f32 * INV_255, bot[2] as f32 * INV_255, bot[3] as f32 * INV_255);
                        (self.gl_uniform4f)(self.rect_u_stroke_col, sc[0] as f32 * INV_255, sc[1] as f32 * INV_255, sc[2] as f32 * INV_255, sc[3] as f32 * INV_255);
                        (self.gl_uniform1f)(self.rect_u_stroke_w, sw);
                    }
                    DrawRunKind::RoundedTex { tex, w, h, radius, alpha } => {
                        self.use_prog(self.tex_prog);
                        self.bind_tex(tex);
                        (self.gl_uniform1i)(self.tex_u_tex, 0);
                        (self.gl_uniform4f)(self.tex_u_tint, 1.0, 1.0, 1.0, alpha as f32 * INV_255);
                        (self.gl_uniform1i)(self.tex_u_mode, 0);
                        (self.gl_uniform2f)(self.tex_u_size, w, h);
                        (self.gl_uniform1f)(self.tex_u_radius, radius);
                        (self.gl_uniform4f)(self.tex_u_box_uv, 0.0, 0.0, 1.0, 1.0);
                    }
                }
                (self.gl_draw_arrays)(0x0004, run.start, run.count);
            }

            (self.gl_disable_vattr)(2);
            (self.gl_disable_vattr)(1);
            (self.gl_disable_vattr)(0);
            (self.gl_bind_buffer)(0x8892, 0);
        }
    }
}

impl Drop for Gles2Renderer {
    fn drop(&mut self) {
        let all = self.thumb_textures.drain_all();
        let all_ids: Vec<c_uint> = all.into_iter().map(|e| e.tex).collect();
        unsafe {
            if !all_ids.is_empty() {
                (self.gl_delete_textures)(all_ids.len() as c_int, all_ids.as_ptr());
            }
            let static_tex = [self.circle_tex, self.font_tex, self.icon_tex];
            (self.gl_delete_textures)(static_tex.len() as c_int, static_tex.as_ptr());
            if let Some(del_buf) = self.gl_delete_buffers {
                del_buf(2, self.batch_vbos.as_ptr());
            }
            if let Some(del_prog) = self.gl_delete_program {
                del_prog(self.solid_prog);
                del_prog(self.alpha_prog);
                del_prog(self.rgba_prog);
                del_prog(self.rect_prog);
                del_prog(self.tex_prog);
            }
        }
    }
}

pub struct WebOsWindow {
    _lib: *mut c_void,
    window: *mut c_void,
    gl_ctx: *mut c_void,
    poll_event_fn: unsafe extern "C" fn(*mut SdlEventRaw) -> c_int,
    wait_event_timeout_fn: Option<unsafe extern "C" fn(*mut SdlEventRaw, c_int) -> c_int>,
    swap_window_fn: unsafe extern "C" fn(*mut c_void),
    destroy_window_fn: unsafe extern "C" fn(*mut c_void),
    gl_delete_ctx_fn: unsafe extern "C" fn(*mut c_void),
    quit_fn: unsafe extern "C" fn(),
    enable_screensaver_fn: Option<unsafe extern "C" fn()>,
    disable_screensaver_fn: Option<unsafe extern "C" fn()>,
}

impl WebOsWindow {
    #[cfg(unix)]
    pub fn open(title: &str, width: i32, height: i32, fullscreen: bool) -> Result<Self> {
        unsafe {
            if fullscreen {
                for (k, v) in [
                    ("EGL_PLATFORM", "wayland"),
                    ("XDG_RUNTIME_DIR", "/tmp/xdg"),
                    ("XKB_CONFIG_ROOT", "/usr/share/X11/xkb"),
                    ("WAYLAND_DISPLAY", "wayland-0"),
                ] {
                    let ck = CString::new(k).unwrap();
                    let cv = CString::new(v).unwrap();
                    setenv(ck.as_ptr(), cv.as_ptr(), 0);
                }
            }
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
            macro_rules! opt_sym {
                ($name:expr, $ty:ty) => {{
                    let cs = CString::new($name).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, $ty>(p)) }
                }};
            }
            let sdl_init = sym!("SDL_Init", unsafe extern "C" fn(c_uint) -> c_int);
            let gl_set_attr = sym!("SDL_GL_SetAttribute", unsafe extern "C" fn(c_int, c_int) -> c_int);
            let create_window = sym!("SDL_CreateWindow", unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, c_int, c_uint) -> *mut c_void);
            let gl_create_ctx = sym!("SDL_GL_CreateContext", unsafe extern "C" fn(*mut c_void) -> *mut c_void);
            let gl_set_swap = opt_sym!("SDL_GL_SetSwapInterval", unsafe extern "C" fn(c_int) -> c_int);
            let poll_event_fn = sym!("SDL_PollEvent", unsafe extern "C" fn(*mut SdlEventRaw) -> c_int);
            let wait_event_timeout_fn = opt_sym!("SDL_WaitEventTimeout", unsafe extern "C" fn(*mut SdlEventRaw, c_int) -> c_int);
            let swap_window_fn = sym!("SDL_GL_SwapWindow", unsafe extern "C" fn(*mut c_void));
            let destroy_window_fn = sym!("SDL_DestroyWindow", unsafe extern "C" fn(*mut c_void));
            let gl_delete_ctx_fn = sym!("SDL_GL_DeleteContext", unsafe extern "C" fn(*mut c_void));
            let quit_fn = sym!("SDL_Quit", unsafe extern "C" fn());
            let enable_screensaver_fn = opt_sym!("SDL_EnableScreenSaver", unsafe extern "C" fn());
            let disable_screensaver_fn = opt_sym!("SDL_DisableScreenSaver", unsafe extern "C" fn());
            let set_hint = sym!("SDL_SetHint", unsafe extern "C" fn(*const c_char, *const c_char) -> c_int);
            for (k, v) in [("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK", "true"), ("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT", "true")] {
                let ck = CString::new(k).unwrap();
                let cv = CString::new(v).unwrap();
                set_hint(ck.as_ptr(), cv.as_ptr());
            }
            if sdl_init(0x20) != 0 { return Err(Error::Platform("SDL_Init failed".into())); }
            gl_set_attr(0, 8); gl_set_attr(1, 8); gl_set_attr(2, 8); gl_set_attr(3, 8);
            gl_set_attr(6, 0); gl_set_attr(7, 0);
            gl_set_attr(21, 4);
            gl_set_attr(17, 2);
            gl_set_attr(18, 0);
            let c_title = CString::new(title).unwrap();
            let window = create_window(c_title.as_ptr(), 0x1FFF_0000, 0x1FFF_0000, width, height, 0x02 | 0x04 | if fullscreen { 0x01 } else { 0 });
            if window.is_null() { quit_fn(); return Err(Error::Platform("SDL_CreateWindow failed".into())); }
            let gl_ctx = gl_create_ctx(window);
            if gl_ctx.is_null() {
                destroy_window_fn(window);
                quit_fn();
                return Err(Error::Platform("SDL_GL_CreateContext failed".into()));
            }
            if let Some(set_swap) = gl_set_swap {
                let _ = set_swap(1);
            }
            Ok(Self {
                _lib: handle,
                window,
                gl_ctx,
                poll_event_fn,
                wait_event_timeout_fn,
                swap_window_fn,
                destroy_window_fn,
                gl_delete_ctx_fn,
                quit_fn,
                enable_screensaver_fn,
                disable_screensaver_fn,
            })
        }
    }

    pub fn set_screensaver_enabled(&self, enabled: bool) {
        unsafe {
            if enabled {
                if let Some(f) = self.enable_screensaver_fn { f(); }
            } else if let Some(f) = self.disable_screensaver_fn {
                f();
            }
        }
    }

    fn decode_raw_event(ev: &SdlEventRaw) -> Option<PlatformEvent> {
        unsafe {
            match ev.event_type {
                0x100 => Some(PlatformEvent::Quit),
                0x103 => Some(PlatformEvent::Background),
                0x106 => Some(PlatformEvent::Foreground), 0x200 => if ev.raw[12] == 14 { Some(PlatformEvent::Quit) } else { None },
                0x300 => keymap::decode_sdl_keydown_event(&ev.raw, is_webos_runtime()),
                0x301 => keymap::decode_sdl_keydown(&ev.raw, is_webos_runtime()).map(PlatformEvent::KeyUp),
                0x401 => {
                    let off = if is_webos_runtime() { 24 } else { 20 };
                    let x = i32::from_ne_bytes([ev.raw[off], ev.raw[off + 1], ev.raw[off + 2], ev.raw[off + 3]]);
                    let y = i32::from_ne_bytes([ev.raw[off + 4], ev.raw[off + 5], ev.raw[off + 6], ev.raw[off + 7]]);
                    Some(PlatformEvent::PointerClick { x, y })
                }
                0x403 => {
                    let off = if is_webos_runtime() { 24 } else { 20 };
                    let dy = i32::from_ne_bytes([ev.raw[off], ev.raw[off + 1], ev.raw[off + 2], ev.raw[off + 3]]);
                    if dy != 0 { Some(PlatformEvent::Wheel { dy }) } else { None }
                }
                _ => None,
            }
        }
    }

    pub fn poll_event(&mut self) -> Option<PlatformEvent> {
        unsafe {
            let mut ev = SdlEventRaw { raw: [0u8; 64] };
            while (self.poll_event_fn)(&mut ev) != 0 {
                if let Some(pe) = Self::decode_raw_event(&ev) {
                    return Some(pe);
                }
            }
            None
        }
    }

    pub fn wait_event_timeout(&mut self, timeout_ms: i32) -> Option<PlatformEvent> {
        unsafe {
            if let Some(wait_fn) = self.wait_event_timeout_fn {
                let mut ev = SdlEventRaw { raw: [0u8; 64] };
                if wait_fn(&mut ev, timeout_ms) != 0 {
                    return Self::decode_raw_event(&ev).or_else(|| self.poll_event());
                }
                return None;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(timeout_ms.max(1) as u64));
        self.poll_event()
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
    use std::sync::atomic::{AtomicU8, Ordering};
    static CACHED: AtomicU8 = AtomicU8::new(0);
    match CACHED.load(Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    let detected = std::path::Path::new("/usr/lib/libNDL_directmedia.so.1").exists()
        || std::path::Path::new("/usr/lib/libstarfish.so").exists()
        || std::path::Path::new("/usr/lib/libstarfish.so.1").exists()
        || std::path::Path::new("/etc/palm-build-info").exists()
        || std::path::Path::new("/usr/lib/libPmLogLib.so.3").exists()
        || std::env::var("WEBOS_APP_ID").is_ok()
        || std::env::var("APPID").is_ok();
    CACHED.store(if detected { 2 } else { 1 }, Ordering::Relaxed);
    detected
}


struct FrameQuadSpec {
    kind: DrawRunKind,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    color: Rgba,
}

fn select_image_run_kind(entry: TexEntry, w: f32, h: f32, radius: f32, alpha: u8) -> DrawRunKind {
    if radius < 0.5 || entry.prerounded {
        DrawRunKind::RgbaTex(entry.tex)
    } else {
        DrawRunKind::RoundedTex {
            tex: entry.tex,
            w,
            h,
            radius,
            alpha,
        }
    }
}

/// Decomposes a hollow rounded focus frame (`fill[3] == 0, sw >= 0.05, radius >= 2.0`) into:
/// - 4 cheap `Solid` straight-edge quads (top, bottom, left, right)
/// - 4 `(radius + sw) x (radius + sw)` corner `SdfRect` quads with exact UV sub-ranges
/// Eliminates ~90% of SDF fragment shader overdraw on Mali-450.
fn build_hollow_rounded_frame_quads(
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    radius: f32,
    sc: Rgba,
    sw: f32,
) -> [FrameQuadSpec; 8] {
    let c = (radius + sw).min(rw * 0.5).min(rh * 0.5);
    let u_c = (c / rw).clamp(0.0, 0.5);
    let v_c = (c / rh).clamp(0.0, 0.5);
    let transparent = [0, 0, 0, 0];
    let sdf_kind = DrawRunKind::SdfRect {
        w: rw,
        h: rh,
        radius,
        top: transparent,
        bot: transparent,
        sc,
        sw,
    };
    [
        FrameQuadSpec { kind: DrawRunKind::Solid, x0: rx + c, y0: ry, x1: rx + rw - c, y1: ry + sw, u0: 0.5, v0: 0.5, u1: 0.5, v1: 0.5, color: sc },
        FrameQuadSpec { kind: DrawRunKind::Solid, x0: rx + c, y0: ry + rh - sw, x1: rx + rw - c, y1: ry + rh, u0: 0.5, v0: 0.5, u1: 0.5, v1: 0.5, color: sc },
        FrameQuadSpec { kind: DrawRunKind::Solid, x0: rx, y0: ry + c, x1: rx + sw, y1: ry + rh - c, u0: 0.5, v0: 0.5, u1: 0.5, v1: 0.5, color: sc },
        FrameQuadSpec { kind: DrawRunKind::Solid, x0: rx + rw - sw, y0: ry + c, x1: rx + rw, y1: ry + rh - c, u0: 0.5, v0: 0.5, u1: 0.5, v1: 0.5, color: sc },
        FrameQuadSpec { kind: sdf_kind, x0: rx, y0: ry, x1: rx + c, y1: ry + c, u0: 0.0, v0: 0.0, u1: u_c, v1: v_c, color: transparent },
        FrameQuadSpec { kind: sdf_kind, x0: rx + rw - c, y0: ry, x1: rx + rw, y1: ry + c, u0: 1.0 - u_c, v0: 0.0, u1: 1.0, v1: v_c, color: transparent },
        FrameQuadSpec { kind: sdf_kind, x0: rx, y0: ry + rh - c, x1: rx + c, y1: ry + rh, u0: 0.0, v0: 1.0 - v_c, u1: u_c, v1: 1.0, color: transparent },
        FrameQuadSpec { kind: sdf_kind, x0: rx + rw - c, y0: ry + rh - c, x1: rx + rw, y1: ry + rh, u0: 1.0 - u_c, v0: 1.0 - v_c, u1: 1.0, v1: 1.0, color: transparent },
    ]
}

#[cfg(test)]
mod tests {
    use super::keymap::*;
    use rusttube_ui::navigation::RemoteKey;
    #[test]
    fn test_webos_remote_keys() {
        assert_eq!(map_sdl_keycode(WEBOS_KEY_BACK), Some(RemoteKey::Back));
        assert_eq!(map_sdl_keycode(WEBOS_KEY_PLAY), Some(RemoteKey::Play));
        assert_eq!(map_sdl_scancode(374), Some(RemoteKey::Back));
        assert_eq!(map_sdl_scancode(482), Some(RemoteKey::Back));
        assert_eq!(map_sdl_scancode(486), Some(RemoteKey::Red));
        assert_eq!(map_sdl_keycode(53), Some(RemoteKey::Digit(5)));
        assert_eq!(map_sdl_scancode(30), Some(RemoteKey::Digit(1)));

        let mut raw_webos = [0u8; 64];
        raw_webos[16] = 1;
        raw_webos[20..24].copy_from_slice(&82i32.to_ne_bytes());
        raw_webos[24..28].copy_from_slice(&0x4000_0052i32.to_ne_bytes());
        assert_eq!(decode_sdl_keydown(&raw_webos, true), Some(RemoteKey::Up));

        let mut raw_std = [0u8; 64];
        raw_std[12] = 1;
        raw_std[16..20].copy_from_slice(&79i32.to_ne_bytes());
        raw_std[20..24].copy_from_slice(&0x4000_004Fi32.to_ne_bytes());
        assert_eq!(decode_sdl_keydown(&raw_std, false), Some(RemoteKey::Right));
    } #[test] fn test_webos_exit_key_maps_to_quit() { let mut ev = [0u8; 64]; ev[16] = 1; ev[24..28].copy_from_slice(&WEBOS_KEY_EXIT.to_ne_bytes()); assert_eq!(decode_sdl_keydown_event(&ev, true), Some(super::PlatformEvent::Quit)); ev[24..28].copy_from_slice(&0x4000_010Fi32.to_ne_bytes()); assert_eq!(decode_sdl_keydown_event(&ev, true), Some(super::PlatformEvent::Quit)); ev[24..28].copy_from_slice(&27i32.to_ne_bytes()); assert_eq!(decode_sdl_keydown_event(&ev, true), Some(super::PlatformEvent::Quit)); ev[24..28].copy_from_slice(&WEBOS_KEY_BACK.to_ne_bytes()); assert_eq!(decode_sdl_keydown_event(&ev, true), Some(super::PlatformEvent::Key(RemoteKey::Back))); let mut ev_std = [0u8; 64]; ev_std[20..24].copy_from_slice(&27i32.to_ne_bytes()); assert_eq!(decode_sdl_keydown_event(&ev_std, false), Some(super::PlatformEvent::Key(RemoteKey::Back))); }

    #[test]
    fn test_hollow_rounded_frame_decomposes_to_4_solid_and_4_sdf_corners() {
        use super::*;
        let quads = build_hollow_rounded_frame_quads(100.0, 200.0, 320.0, 180.0, 12.0, [255, 255, 255, 255], 4.0);
        let solid_cnt = quads.iter().filter(|q| matches!(q.kind, DrawRunKind::Solid)).count();
        let sdf_cnt = quads.iter().filter(|q| matches!(q.kind, DrawRunKind::SdfRect { .. })).count();
        assert_eq!(solid_cnt, 4);
        assert_eq!(sdf_cnt, 4);
        let tl = &quads[4];
        let br = &quads[7];
        assert!((tl.u0 - 0.0).abs() < 1e-6 && (tl.u1 - 16.0 / 320.0).abs() < 1e-6);
        assert!((tl.v0 - 0.0).abs() < 1e-6 && (tl.v1 - 16.0 / 180.0).abs() < 1e-6);
        assert!((br.u0 - (1.0 - 16.0 / 320.0)).abs() < 1e-6 && (br.u1 - 1.0).abs() < 1e-6);
        assert!((br.v0 - (1.0 - 16.0 / 180.0)).abs() < 1e-6 && (br.v1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_prerounded_texture_uses_fast_rgba_tex_path() {
        use super::*;
        let pre = TexEntry { tex: 7, prerounded: true };
        assert!(matches!(select_image_run_kind(pre, 320.0, 180.0, 10.0, 255), DrawRunKind::RgbaTex(7)));
        let raw = TexEntry { tex: 8, prerounded: false };
        assert!(matches!(select_image_run_kind(raw, 320.0, 180.0, 10.0, 255), DrawRunKind::RoundedTex { tex: 8, .. }));
    }
}


#[cfg(test)]
mod p0_webos_tests {
    use super::*;

    #[test]
    fn tz003_exit_keycode_returns_quit() {
        let mut raw = [0u8; 64];
        // Standard SDL layout: sym at offset 20..24
        raw[20..24].copy_from_slice(&keymap::WEBOS_KEY_EXIT.to_ne_bytes());
        assert_eq!(keymap::decode_sdl_keydown_event(&raw, false), Some(PlatformEvent::Quit));

        let mut raw2 = [0u8; 64];
        raw2[20..24].copy_from_slice(&0x4000_010Fi32.to_ne_bytes());
        assert_eq!(keymap::decode_sdl_keydown_event(&raw2, false), Some(PlatformEvent::Quit));
    }

    #[test]
    fn test_is_webos_key_event_abi_unified_keydown_keyup() {
        use super::keymap::*;
        use rusttube_ui::navigation::RemoteKey;

        // webOS ABI: KeyDown (state=1 at byte 16) and KeyUp (state=0 at byte 16)
        let mut raw_webos_down = [0u8; 64];
        raw_webos_down[16] = 1;
        raw_webos_down[20..24].copy_from_slice(&40i32.to_ne_bytes());
        raw_webos_down[24..28].copy_from_slice(&13i32.to_ne_bytes());
        let mut raw_webos_up = raw_webos_down;
        raw_webos_up[16] = 0;

        assert!(is_webos_key_event_abi(&raw_webos_down, true));
        assert!(is_webos_key_event_abi(&raw_webos_up, true));
        assert!(is_webos_key_event_abi(&raw_webos_down, false));
        assert!(is_webos_key_event_abi(&raw_webos_up, false));
        assert_eq!(decode_sdl_keydown_event(&raw_webos_down, false), Some(PlatformEvent::Key(RemoteKey::Select)));
        assert_eq!(decode_sdl_keydown(&raw_webos_up, false), Some(RemoteKey::Select));
        assert_eq!(decode_sdl_keydown_event(&raw_webos_down, true), Some(PlatformEvent::Key(RemoteKey::Select)));
        assert_eq!(decode_sdl_keydown(&raw_webos_up, true), Some(RemoteKey::Select));

        // Standard SDL ABI: KeyDown (state=1 at byte 12) and KeyUp (state=0 at byte 12)
        let mut raw_std_down = [0u8; 64];
        raw_std_down[12] = 1;
        raw_std_down[16..20].copy_from_slice(&40i32.to_ne_bytes());
        raw_std_down[20..24].copy_from_slice(&13i32.to_ne_bytes());
        let mut raw_std_up = raw_std_down;
        raw_std_up[12] = 0;

        assert!(!is_webos_key_event_abi(&raw_std_down, false));
        assert!(!is_webos_key_event_abi(&raw_std_up, false));
        assert_eq!(decode_sdl_keydown_event(&raw_std_down, false), Some(PlatformEvent::Key(RemoteKey::Select)));
        assert_eq!(decode_sdl_keydown(&raw_std_up, false), Some(RemoteKey::Select));
    }
}
