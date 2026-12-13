//! `rusttube-webos`: LG webOS 3.5 native SDL2 + OpenGL ES 2.0 renderer (SDF rounded rects,
//! gradients, SVG icon sprite atlas, Roboto font atlas, dynamic JPEG thumbnail textures) & Magic Remote keymap.

pub mod ndl;
pub mod starfish;
use rusttube_core::error::{Error, Result};
use rusttube_core::jpeg::RgbaImage;
use rusttube_ui::font_atlas::{decode_atlas_alpha, find_glyph, ATLAS_H, ATLAS_W, BAKED_SIZE};
use rusttube_ui::icon_atlas::{decode_icon_atlas_rgba, icon_rect, ICON_ATLAS_H, ICON_ATLAS_W};
use rusttube_ui::navigation::RemoteKey;
use rusttube_ui::renderer::{DrawCmd, DrawList};
use rusttube_ui::theme::{LOGICAL_HEIGHT, LOGICAL_WIDTH, Rgba};
use rusttube_core::cache::ByteBoundedLru;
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

    /// Decode SDL_KEYDOWN raw bytes handling both LG webOS SDL_WEBOS_BROKEN_ABI
    /// (which inserts `Uint32 inputSource` at offset 12, shifting `keysym` to offset 20)
    /// and standard desktop SDL2 (where `keysym` starts at offset 16).
    pub fn decode_sdl_keydown(raw: &[u8; 64], webos_abi: bool) -> Option<RemoteKey> {
        let sc_webos = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let sym_webos = i32::from_ne_bytes([raw[24], raw[25], raw[26], raw[27]]);
        let sc_std = i32::from_ne_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let sym_std = i32::from_ne_bytes([raw[20], raw[21], raw[22], raw[23]]);

        let looks_like_webos_abi = raw[16] == 1 && raw[18] == 0 && raw[19] == 0;
        if webos_abi || looks_like_webos_abi {
            if let Some(k) = map_sdl_keycode(sym_webos).or_else(|| map_sdl_scancode(sc_webos)) {
                return Some(k);
            }
        }
        map_sdl_keycode(sym_std).or_else(|| map_sdl_scancode(sc_std))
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
    Background,
    Foreground,
    PointerClick { x: i32, y: i32 },
    Wheel { dy: i32 },
}

pub struct Gles2Renderer {
    _lib: *mut c_void,
    rect_prog: c_uint,
    rect_pos: c_int,
    rect_uv: c_int,
    rect_u_size: c_int,
    rect_u_radius: c_int,
    rect_u_top: c_int,
    rect_u_bot: c_int,
    rect_u_stroke_col: c_int,
    rect_u_stroke_w: c_int,

    tex_prog: c_uint,
    tex_pos: c_int,
    tex_uv: c_int,
    tex_u_tex: c_int,
    tex_u_tint: c_int,
    tex_u_mode: c_int, // 0 = RGBA full color, 1 = alpha-only font, 2 = RGBA tinted by tint
    tex_u_size: c_int,
    tex_u_radius: c_int,
    tex_u_box_uv: c_int,

    font_tex: c_uint,
    icon_tex: c_uint,
    thumb_textures: ByteBoundedLru<String, c_uint>,
    text_pos_buf: Vec<f32>,
    text_uv_buf: Vec<f32>,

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
            let gl_link = sym!("glLinkProgram", unsafe extern "C" fn(c_uint));
            let gl_get_attr = sym!("glGetAttribLocation", unsafe extern "C" fn(c_uint, *const c_char) -> c_int);
            let gl_get_uni = sym!("glGetUniformLocation", unsafe extern "C" fn(c_uint, *const c_char) -> c_int);

            let compile_prog = |vs_s: &str, fs_s: &str| -> c_uint {
                let vs_c = CString::new(vs_s).unwrap();
                let fs_c = CString::new(fs_s).unwrap();
                let vs = gl_create_shader(0x8B31);
                let vp = vs_c.as_ptr();
                gl_shader_src(vs, 1, &vp, std::ptr::null());
                gl_compile(vs);
                let fs = gl_create_shader(0x8B30);
                let fp = fs_c.as_ptr();
                gl_shader_src(fs, 1, &fp, std::ptr::null());
                gl_compile(fs);
                let p = gl_create_prog();
                gl_attach(p, vs);
                gl_attach(p, fs);
                gl_link(p);
                if let Some(del) = gl_delete_shader {
                    del(vs);
                    del(fs);
                }
                p
            };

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
                    if (u_radius < 0.5 && u_stroke_w < 0.05) {
                        gl_FragColor = fill;
                        return;
                    }
                    vec2 p = (v_uv - 0.5) * u_size;
                    vec2 half_s = u_size * 0.5 - vec2(u_stroke_w);
                    float r = min(u_radius, min(half_s.x, half_s.y));
                    float d = sdfBox(p, half_s, r);
                    float fill_a = clamp(0.5 - d, 0.0, 1.0) * fill.a;
                    vec4 out_col = vec4(fill.rgb, fill_a);
                    if (u_stroke_w > 0.05) {
                        float sa = clamp(u_stroke_w - d + 0.5, 0.0, 1.0) * clamp(d + u_stroke_w * 0.25 + 0.5, 0.0, 1.0) * u_stroke_col.a;
                        out_col = vec4(mix(out_col.rgb, u_stroke_col.rgb, sa), max(out_col.a, sa));
                    }
                    gl_FragColor = out_col;
                }
            ";

            let tex_vs = "
                attribute vec2 a_pos;
                attribute vec2 a_uv;
                varying vec2 v_uv;
                void main() {
                    v_uv = a_uv;
                    gl_Position = vec4(a_pos, 0.0, 1.0);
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
                    vec4 col;
                    if (u_mode == 1) {
                        col = vec4(u_tint.rgb, s.a * u_tint.a);
                    } else if (u_mode == 2) {
                        col = vec4(u_tint.rgb, s.a * u_tint.a);
                    } else {
                        col = vec4(s.rgb * u_tint.rgb, s.a * u_tint.a);
                    }
                    if (u_radius > 0.5) {
                        vec2 local_uv = (v_uv - u_box_uv.xy) / max(u_box_uv.zw, vec2(0.0001));
                        vec2 p = (local_uv - 0.5) * u_size;
                        float d = sdfBox(p, u_size * 0.5, min(u_radius, min(u_size.x, u_size.y) * 0.5));
                        col.a *= clamp(0.5 - d, 0.0, 1.0);
                    }
                    gl_FragColor = col;
                }
            ";

            let rect_prog = compile_prog(rect_vs, rect_fs);
            let tex_prog = compile_prog(tex_vs, tex_fs);

            macro_rules! attr { ($p:expr, $n:expr) => { gl_get_attr($p, CString::new($n).unwrap().as_ptr()) }; }
            macro_rules! uni { ($p:expr, $n:expr) => { gl_get_uni($p, CString::new($n).unwrap().as_ptr()) }; }

            let gl_gen_textures = sym!("glGenTextures", unsafe extern "C" fn(c_int, *mut c_uint));
            let gl_delete_textures = sym!("glDeleteTextures", unsafe extern "C" fn(c_int, *const c_uint));
            let gl_bind_texture = sym!("glBindTexture", unsafe extern "C" fn(c_uint, c_uint));
            let gl_tex_param_i = sym!("glTexParameteri", unsafe extern "C" fn(c_uint, c_uint, c_int));
            let gl_tex_image_2d = sym!("glTexImage2D", unsafe extern "C" fn(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void));
            let gl_pixel_store_i = sym!("glPixelStorei", unsafe extern "C" fn(c_uint, c_int));

            gl_pixel_store_i(0x0CF5, 1); // GL_UNPACK_ALIGNMENT = 1

            // Upload Roboto font alpha atlas
            let mut font_tex: c_uint = 0;
            gl_gen_textures(1, &mut font_tex);
            gl_bind_texture(0x0DE1, font_tex);
            gl_tex_param_i(0x0DE1, 0x2801, 0x2601); // MIN_FILTER = LINEAR
            gl_tex_param_i(0x0DE1, 0x2800, 0x2601); // MAG_FILTER = LINEAR
            gl_tex_param_i(0x0DE1, 0x2802, 0x812F); // CLAMP_TO_EDGE
            gl_tex_param_i(0x0DE1, 0x2803, 0x812F);
            let font_alpha = decode_atlas_alpha();
            gl_tex_image_2d(0x0DE1, 0, 0x1906, ATLAS_W as c_int, ATLAS_H as c_int, 0, 0x1906, 0x1401, font_alpha.as_ptr() as *const c_void);

            // Upload SVG-rasterized Icon Sprite Atlas (RGBA)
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
                rect_prog,
                rect_pos: attr!(rect_prog, "a_pos"),
                rect_uv: attr!(rect_prog, "a_uv"),
                rect_u_size: uni!(rect_prog, "u_size"),
                rect_u_radius: uni!(rect_prog, "u_radius"),
                rect_u_top: uni!(rect_prog, "u_top"),
                rect_u_bot: uni!(rect_prog, "u_bot"),
                rect_u_stroke_col: uni!(rect_prog, "u_stroke_col"),
                rect_u_stroke_w: uni!(rect_prog, "u_stroke_w"),
                tex_prog,
                tex_pos: attr!(tex_prog, "a_pos"),
                tex_uv: attr!(tex_prog, "a_uv"),
                tex_u_tex: uni!(tex_prog, "u_tex"),
                tex_u_tint: uni!(tex_prog, "u_tint"),
                tex_u_mode: uni!(tex_prog, "u_mode"),
                tex_u_size: uni!(tex_prog, "u_size"),
                tex_u_radius: uni!(tex_prog, "u_radius"),
                tex_u_box_uv: uni!(tex_prog, "u_box_uv"),
                font_tex,
                icon_tex,
                thumb_textures: ByteBoundedLru::new(48 * 1024 * 1024),
                text_pos_buf: Vec::with_capacity(512),
                text_uv_buf: Vec::with_capacity(512),
                gl_viewport: sym!("glViewport", unsafe extern "C" fn(c_int, c_int, c_int, c_int)),
                gl_clear_color: sym!("glClearColor", unsafe extern "C" fn(c_float, c_float, c_float, c_float)),
                gl_clear: sym!("glClear", unsafe extern "C" fn(c_uint)),
                gl_enable: sym!("glEnable", unsafe extern "C" fn(c_uint)),
                gl_blend_func: sym!("glBlendFunc", unsafe extern "C" fn(c_uint, c_uint)),
            gl_blend_func_separate: {
                let cs = CString::new("glBlendFuncSeparate").unwrap();
                let p = dlsym(handle, cs.as_ptr());
                if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint)>(p)) }
            },
                gl_use_program: sym!("glUseProgram", unsafe extern "C" fn(c_uint)),
                gl_enable_vattr: sym!("glEnableVertexAttribArray", unsafe extern "C" fn(c_uint)),
                gl_disable_vattr: sym!("glDisableVertexAttribArray", unsafe extern "C" fn(c_uint)),
                gl_vattr_ptr: sym!("glVertexAttribPointer", unsafe extern "C" fn(c_uint, c_int, c_uint, u8, c_int, *const c_void)),
                gl_uniform1i: sym!("glUniform1i", unsafe extern "C" fn(c_int, c_int)),
                gl_uniform1f: sym!("glUniform1f", unsafe extern "C" fn(c_int, c_float)),
                gl_uniform2f: sym!("glUniform2f", unsafe extern "C" fn(c_int, c_float, c_float)),
                gl_uniform4f: sym!("glUniform4f", unsafe extern "C" fn(c_int, c_float, c_float, c_float, c_float)),
                gl_draw_arrays: sym!("glDrawArrays", unsafe extern "C" fn(c_uint, c_int, c_int)),
                gl_gen_textures,
                gl_delete_textures,
            gl_delete_program: Some(sym!("glDeleteProgram", unsafe extern "C" fn(c_uint))),
                gl_bind_texture,
                gl_active_texture: sym!("glActiveTexture", unsafe extern "C" fn(c_uint)),
                gl_tex_param_i,
                gl_tex_image_2d,
                gl_pixel_store_i,
            })
        }
    }

    pub fn set_vram_limit_mb(&mut self, mb: usize) {
        let bytes = mb.clamp(8, 256) * 1024 * 1024;
        let evicted = self.thumb_textures.set_max_bytes(bytes);
        if !evicted.is_empty() {
            unsafe { (self.gl_delete_textures)(evicted.len() as c_int, evicted.as_ptr()); }
        }
    }

    pub fn upload_image(&mut self, key: &str, img: &RgbaImage) {
        if self.thumb_textures.contains_key(&key.to_string()) || img.width == 0 || img.height == 0 { return; }
        let size_bytes = (img.width as usize).saturating_mul(img.height as usize).saturating_mul(4);
        unsafe {
            let mut tex: c_uint = 0;
            (self.gl_gen_textures)(1, &mut tex);
            (self.gl_bind_texture)(0x0DE1, tex);
            (self.gl_pixel_store_i)(0x0CF5, 1);
            (self.gl_tex_param_i)(0x0DE1, 0x2801, 0x2601);
            (self.gl_tex_param_i)(0x0DE1, 0x2800, 0x2601);
            (self.gl_tex_param_i)(0x0DE1, 0x2802, 0x812F);
            (self.gl_tex_param_i)(0x0DE1, 0x2803, 0x812F);
            (self.gl_tex_image_2d)(0x0DE1, 0, 0x1908, img.width as c_int, img.height as c_int, 0, 0x1908, 0x1401, img.data.as_ptr() as *const c_void);
            let evicted = self.thumb_textures.insert(key.to_string(), tex, size_bytes);
            if !evicted.is_empty() {
                (self.gl_delete_textures)(evicted.len() as c_int, evicted.as_ptr());
            }
        }
    }

    pub fn render(&mut self, dl: &DrawList, bg: Rgba, width: i32, height: i32) {
        unsafe {
            (self.gl_viewport)(0, 0, width, height);
            (self.gl_enable)(0x0BE2);
            if let Some(bfs) = self.gl_blend_func_separate { bfs(0x0302, 0x0303, 0x0001, 0x0303); } else { (self.gl_blend_func)(0x0302, 0x0303); }
            (self.gl_clear_color)(bg[0] as f32 / 255.0, bg[1] as f32 / 255.0, bg[2] as f32 / 255.0, bg[3] as f32 / 255.0);
            (self.gl_clear)(0x4000);
            (self.gl_active_texture)(0x84C0);

            for cmd in &dl.commands {
                match cmd {
                    DrawCmd::RoundedRect { x, y, w, h, radius, fill, stroke } => {
                        let (sw, sc) = stroke.unwrap_or((0.0, [0, 0, 0, 0]));
                        self.draw_sdf_rect(*x - sw, *y - sw, *w + sw * 2.0, *h + sw * 2.0, *radius, *fill, *fill, sc, sw);
                    }
                    DrawCmd::GradientRect { x, y, w, h, radius, top, bottom } => {
                        self.draw_sdf_rect(*x, *y, *w, *h, *radius, *top, *bottom, [0, 0, 0, 0], 0.0);
                    }
                    DrawCmd::Circle { cx, cy, r, fill } => {
                        self.draw_sdf_rect(*cx - *r, *cy - *r, *r * 2.0, *r * 2.0, *r, *fill, *fill, [0, 0, 0, 0], 0.0);
                    }
                    DrawCmd::Icon { kind, cx, cy, size, tint } => {
                        let r = icon_rect(*kind);
                        let dh = *size;
                        let dw = *size * (r.w as f32 / r.h as f32);
                        let u0 = r.x as f32 / ICON_ATLAS_W as f32;
                        let v0 = r.y as f32 / ICON_ATLAS_H as f32;
                        let u1 = (r.x + r.w) as f32 / ICON_ATLAS_W as f32;
                        let v1 = (r.y + r.h) as f32 / ICON_ATLAS_H as f32;
                        let mode = if r.full_color { 0 } else { 2 };
                        self.draw_tex_quad(self.icon_tex, *cx - dw * 0.5, *cy - dh * 0.5, dw, dh, u0, v0, u1, v1, *tint, mode, 0.0);
                    }
                    DrawCmd::Image { key, x, y, w, h, radius } => {
                        if let Some(tex) = self.thumb_textures.get(key).copied() {
                            let gpu_r = if key.starts_with("acc:") { *radius } else { 0.0 };
                            self.draw_tex_quad(tex, *x, *y, *w, *h, 0.0, 0.0, 1.0, 1.0, [255, 255, 255, 255], 0, gpu_r);
                        } else {
                            self.draw_sdf_rect(*x, *y, *w, *h, *radius, [0x2A, 0x2A, 0x30, 0xFF], [0x1A, 0x1A, 0x1E, 0xFF], [0, 0, 0, 0], 0.0);
                        }
                    }
                    DrawCmd::Text { x, y, size, color, bold, text, max_width } => {
                        if self.tex_pos < 0 || self.tex_uv < 0 || text.is_empty() { continue; }
                        let scale = *size / BAKED_SIZE;
                        let mut pen_x = *x;
                        let limit = max_width.map(|mw| *x + mw).unwrap_or(LOGICAL_WIDTH);
                        self.text_pos_buf.clear();
                        self.text_uv_buf.clear();
                        for ch in text.chars() {
                            let g = match find_glyph(ch, *bold) {
                                Some(g) => g,
                                None => { pen_x += *size * 0.45; continue; }
                            };
                            let adv = (g.adv_16 as f32 / 16.0) * scale;
                            if pen_x + adv > limit { break; }
                            if g.w > 0 && g.h > 0 {
                                let gx = pen_x + g.xoff as f32 * scale;
                                let gy = *y + g.yoff as f32 * scale;
                                let gw = g.w as f32 * scale;
                                let gh = g.h as f32 * scale;
                                let x0 = (gx / LOGICAL_WIDTH) * 2.0 - 1.0;
                                let x1 = ((gx + gw) / LOGICAL_WIDTH) * 2.0 - 1.0;
                                let y0 = 1.0 - (gy / LOGICAL_HEIGHT) * 2.0;
                                let y1 = 1.0 - ((gy + gh) / LOGICAL_HEIGHT) * 2.0;
                                let u0 = g.x as f32 / ATLAS_W as f32;
                                let v0 = g.y as f32 / ATLAS_H as f32;
                                let u1 = (g.x + g.w) as f32 / ATLAS_W as f32;
                                let v1 = (g.y + g.h) as f32 / ATLAS_H as f32;
                                self.text_pos_buf.extend_from_slice(&[x0, y0, x1, y0, x0, y1, x1, y0, x1, y1, x0, y1]);
                                self.text_uv_buf.extend_from_slice(&[u0, v0, u1, v0, u0, v1, u1, v0, u1, v1, u0, v1]);
                            }
                            pen_x += adv;
                        }
                        if !self.text_pos_buf.is_empty() {
                            let verts = (self.text_pos_buf.len() / 2) as c_int;
                            (self.gl_use_program)(self.tex_prog);
                            (self.gl_bind_texture)(0x0DE1, self.font_tex);
                            (self.gl_uniform1i)(self.tex_u_tex, 0);
                            (self.gl_uniform4f)(self.tex_u_tint, color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0, color[3] as f32 / 255.0);
                            (self.gl_uniform1i)(self.tex_u_mode, 1);
                            (self.gl_uniform2f)(self.tex_u_size, 0.0, 0.0);
                            (self.gl_uniform1f)(self.tex_u_radius, 0.0);
                            (self.gl_uniform4f)(self.tex_u_box_uv, 0.0, 0.0, 1.0, 1.0);
                            (self.gl_enable_vattr)(self.tex_pos as c_uint);
                            (self.gl_enable_vattr)(self.tex_uv as c_uint);
                            (self.gl_vattr_ptr)(self.tex_pos as c_uint, 2, 0x1406, 0, 0, self.text_pos_buf.as_ptr() as *const c_void);
                            (self.gl_vattr_ptr)(self.tex_uv as c_uint, 2, 0x1406, 0, 0, self.text_uv_buf.as_ptr() as *const c_void);
                            (self.gl_draw_arrays)(0x0004, 0, verts);
                            (self.gl_disable_vattr)(self.tex_pos as c_uint);
                            (self.gl_disable_vattr)(self.tex_uv as c_uint);
                        }
                    }
                }
            }
        }
    }

    unsafe fn draw_sdf_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, top: Rgba, bot: Rgba, sc: Rgba, sw: f32) {
        if w <= 0.0 || h <= 0.0 || self.rect_pos < 0 || self.rect_uv < 0 { return; }
        let x0 = (x / LOGICAL_WIDTH) * 2.0 - 1.0;
        let x1 = ((x + w) / LOGICAL_WIDTH) * 2.0 - 1.0;
        let y0 = 1.0 - (y / LOGICAL_HEIGHT) * 2.0;
        let y1 = 1.0 - ((y + h) / LOGICAL_HEIGHT) * 2.0;
        let pos: [f32; 12] = [x0, y0, x1, y0, x0, y1, x1, y0, x1, y1, x0, y1];
        let uvs: [f32; 12] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
        (self.gl_use_program)(self.rect_prog);
        (self.gl_uniform2f)(self.rect_u_size, w, h);
        (self.gl_uniform1f)(self.rect_u_radius, radius);
        (self.gl_uniform4f)(self.rect_u_top, top[0] as f32 / 255.0, top[1] as f32 / 255.0, top[2] as f32 / 255.0, top[3] as f32 / 255.0);
        (self.gl_uniform4f)(self.rect_u_bot, bot[0] as f32 / 255.0, bot[1] as f32 / 255.0, bot[2] as f32 / 255.0, bot[3] as f32 / 255.0);
        (self.gl_uniform4f)(self.rect_u_stroke_col, sc[0] as f32 / 255.0, sc[1] as f32 / 255.0, sc[2] as f32 / 255.0, sc[3] as f32 / 255.0);
        (self.gl_uniform1f)(self.rect_u_stroke_w, sw);
        (self.gl_enable_vattr)(self.rect_pos as c_uint);
        (self.gl_enable_vattr)(self.rect_uv as c_uint);
        (self.gl_vattr_ptr)(self.rect_pos as c_uint, 2, 0x1406, 0, 0, pos.as_ptr() as *const c_void);
        (self.gl_vattr_ptr)(self.rect_uv as c_uint, 2, 0x1406, 0, 0, uvs.as_ptr() as *const c_void);
        (self.gl_draw_arrays)(0x0004, 0, 6);
        (self.gl_disable_vattr)(self.rect_pos as c_uint);
        (self.gl_disable_vattr)(self.rect_uv as c_uint);
    }

    unsafe fn draw_tex_quad(&self, tex: c_uint, x: f32, y: f32, w: f32, h: f32, u0: f32, v0: f32, u1: f32, v1: f32, tint: Rgba, mode: c_int, radius: f32) {
        if w <= 0.0 || h <= 0.0 || self.tex_pos < 0 || self.tex_uv < 0 { return; }
        let x0 = (x / LOGICAL_WIDTH) * 2.0 - 1.0;
        let x1 = ((x + w) / LOGICAL_WIDTH) * 2.0 - 1.0;
        let y0 = 1.0 - (y / LOGICAL_HEIGHT) * 2.0;
        let y1 = 1.0 - ((y + h) / LOGICAL_HEIGHT) * 2.0;
        let pos: [f32; 12] = [x0, y0, x1, y0, x0, y1, x1, y0, x1, y1, x0, y1];
        let uvs: [f32; 12] = [u0, v0, u1, v0, u0, v1, u1, v0, u1, v1, u0, v1];
        (self.gl_use_program)(self.tex_prog);
        (self.gl_bind_texture)(0x0DE1, tex);
        (self.gl_uniform1i)(self.tex_u_tex, 0);
        (self.gl_uniform4f)(self.tex_u_tint, tint[0] as f32 / 255.0, tint[1] as f32 / 255.0, tint[2] as f32 / 255.0, tint[3] as f32 / 255.0);
        (self.gl_uniform1i)(self.tex_u_mode, mode);
        (self.gl_uniform2f)(self.tex_u_size, w, h);
        (self.gl_uniform1f)(self.tex_u_radius, radius);
        (self.gl_uniform4f)(self.tex_u_box_uv, u0, v0, u1 - u0, v1 - v0);
        (self.gl_enable_vattr)(self.tex_pos as c_uint);
        (self.gl_enable_vattr)(self.tex_uv as c_uint);
        (self.gl_vattr_ptr)(self.tex_pos as c_uint, 2, 0x1406, 0, 0, pos.as_ptr() as *const c_void);
        (self.gl_vattr_ptr)(self.tex_uv as c_uint, 2, 0x1406, 0, 0, uvs.as_ptr() as *const c_void);
        (self.gl_draw_arrays)(0x0004, 0, 6);
        (self.gl_disable_vattr)(self.tex_pos as c_uint);
        (self.gl_disable_vattr)(self.tex_uv as c_uint);
    }
}

impl Drop for Gles2Renderer {
    fn drop(&mut self) {
        let all = self.thumb_textures.drain_all();
        unsafe {
            if !all.is_empty() {
                (self.gl_delete_textures)(all.len() as c_int, all.as_ptr());
            }
            let static_tex = [self.font_tex, self.icon_tex];
            (self.gl_delete_textures)(static_tex.len() as c_int, static_tex.as_ptr());
            if let Some(del_prog) = self.gl_delete_program {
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
if fullscreen { for (k, v) in [("EGL_PLATFORM", "wayland"), ("XDG_RUNTIME_DIR", "/tmp/xdg"), ("XKB_CONFIG_ROOT", "/usr/share/X11/xkb"), ("WAYLAND_DISPLAY", "wayland-0")] { let ck = CString::new(k).unwrap(); let cv = CString::new(v).unwrap(); setenv(ck.as_ptr(), cv.as_ptr(), 0); } }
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
            let enable_screensaver_fn = {
                let cs = CString::new("SDL_EnableScreenSaver").unwrap();
                let p = dlsym(handle, cs.as_ptr());
                if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, unsafe extern "C" fn()>(p)) }
            };
            let disable_screensaver_fn = {
                let cs = CString::new("SDL_DisableScreenSaver").unwrap();
                let p = dlsym(handle, cs.as_ptr());
                if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, unsafe extern "C" fn()>(p)) }
            };
let set_hint = sym!("SDL_SetHint", unsafe extern "C" fn(*const c_char, *const c_char) -> c_int); for (k, v) in [("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK", "true"), ("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT", "true")] { let ck = CString::new(k).unwrap(); let cv = CString::new(v).unwrap(); set_hint(ck.as_ptr(), cv.as_ptr()); }
            if sdl_init(0x20) != 0 { return Err(Error::Platform("SDL_Init failed".into())); }
gl_set_attr(0, 8); gl_set_attr(1, 8); gl_set_attr(2, 8); gl_set_attr(3, 8);
            gl_set_attr(21, 4); // SDL_GL_CONTEXT_PROFILE_ES
            gl_set_attr(17, 2); // GLES 2.0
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
            Ok(Self { _lib: handle, window, gl_ctx, poll_event_fn, swap_window_fn, destroy_window_fn, gl_delete_ctx_fn, quit_fn, enable_screensaver_fn, disable_screensaver_fn })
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

    pub fn poll_event(&mut self) -> Option<PlatformEvent> {
        unsafe {
            let mut ev = SdlEventRaw { raw: [0u8; 64] };
            while (self.poll_event_fn)(&mut ev) != 0 {
                match ev.event_type {
                    0x100 => return Some(PlatformEvent::Quit),
                    0x103 => return Some(PlatformEvent::Background), // SDL_APP_WILLENTERBACKGROUND
                    0x106 => return Some(PlatformEvent::Foreground), // SDL_APP_DIDENTERFOREGROUND
                    0x300 => {
                        if let Some(key) = keymap::decode_sdl_keydown(&ev.raw, is_webos_runtime()) {
                            return Some(PlatformEvent::Key(key));
                        }
                    }
                    0x401 => {
                        let off = if is_webos_runtime() { 24 } else { 20 };
                        let x = i32::from_ne_bytes([ev.raw[off], ev.raw[off + 1], ev.raw[off + 2], ev.raw[off + 3]]);
                        let y = i32::from_ne_bytes([ev.raw[off + 4], ev.raw[off + 5], ev.raw[off + 6], ev.raw[off + 7]]);
                        return Some(PlatformEvent::PointerClick { x, y });
                    }
                    0x403 => {
                        let off = if is_webos_runtime() { 24 } else { 20 };
                        let dy = i32::from_ne_bytes([ev.raw[off], ev.raw[off + 1], ev.raw[off + 2], ev.raw[off + 3]]);
                        if dy != 0 {
                            return Some(PlatformEvent::Wheel { dy });
                        }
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
    std::path::Path::new("/usr/lib/libNDL_directmedia.so.1").exists() || std::env::var("WEBOS_APP_ID").is_ok() || std::env::var("APPID").is_ok()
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
    }
}
