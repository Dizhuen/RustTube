//! Pure-Rust Baseline & Progressive (SOF0/SOF1/SOF2) JPEG decoder + PNG (`libz.so.1`)
//! + optional WebP (`libwebp.so`) decoder for YouTube thumbnails, channel banners, and avatars.

use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_int, c_ulong};
use std::sync::{Mutex, Once};

const MAX_JPEG_DIM: usize = 2560;
const MAX_PNG_WEBP_DIM: usize = 2048;
const MAX_IMAGE_PIXELS: usize = 4_194_304; // 16 MiB RGBA ceiling

#[cfg(unix)]
struct CachedZlib {
    _handle: *mut c_void,
    uncompress: unsafe extern "C" fn(*mut u8, *mut c_ulong, *const u8, c_ulong) -> c_int,
}
#[cfg(unix)]
unsafe impl Send for CachedZlib {}
#[cfg(unix)]
static ZLIB_INIT: Once = Once::new();
#[cfg(unix)]
static ZLIB_LIB: Mutex<Option<CachedZlib>> = Mutex::new(None);

#[cfg(unix)]
struct CachedWebp {
    _handle: *mut c_void,
    decode: unsafe extern "C" fn(*const u8, usize, *mut c_int, *mut c_int) -> *mut u8,
    free: unsafe extern "C" fn(*mut c_void),
}
#[cfg(unix)]
unsafe impl Send for CachedWebp {}
#[cfg(unix)]
static WEBP_INIT: Once = Once::new();
#[cfg(unix)]
static WEBP_LIB: Mutex<Option<CachedWebp>> = Mutex::new(None);

#[cfg(unix)]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Clone)]
struct HuffTable {
    /// 256-entry fast lookup table for Huffman codes <= 8 bits: `(symbol, bit_len)`.
    /// `bit_len == 0` indicates a >8-bit code handled by the fallback table.
    fast_lut: [(u8, u8); 256],
    codes: [Vec<(u16, u8)>; 17],
}

impl Default for HuffTable {
    fn default() -> Self {
        Self {
            fast_lut: [(0, 0); 256],
            codes: Default::default(),
        }
    }
}

impl HuffTable {
    fn build(&mut self, bits: &[u8; 16], vals: &[u8]) {
        self.fast_lut = [(0, 0); 256];
        for v in &mut self.codes {
            v.clear();
        }
        let mut code: u16 = 0;
        let mut idx = 0usize;
        for len in 1..=16 {
            let count = bits[len - 1] as usize;
            for _ in 0..count {
                if idx < vals.len() {
                    let sym = vals[idx];
                    self.codes[len].push((code, sym));
                    if len <= 8 {
                        let shift = 8 - len;
                        let start = (code as usize) << shift;
                        let end = start + (1usize << shift);
                        for slot in &mut self.fast_lut[start..end] {
                            *slot = (sym, len as u8);
                        }
                    }
                    idx += 1;
                }
                code = code.wrapping_add(1);
            }
            code <<= 1;
        }
    }

    #[inline(always)]
    fn decode(&self, br: &mut BitReader<'_>) -> Option<u8> {
        if br.bits < 8 {
            br.fill();
        }
        if br.bits >= 8 {
            let idx = ((br.buf >> (br.bits - 8)) & 0xFF) as usize;
            let (sym, len) = self.fast_lut[idx];
            if len > 0 {
                br.bits -= len;
                return Some(sym);
            }
        }
        self.decode_slow(br)
    }

    #[inline(never)]
    fn decode_slow(&self, br: &mut BitReader<'_>) -> Option<u8> {
        let mut code: u16 = 0;
        for len in 1..=16 {
            code = (code << 1) | (br.read_bit()? as u16);
            for &(c, v) in &self.codes[len] {
                if c == code {
                    return Some(v);
                }
            }
        }
        None
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
    hit_marker: bool,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos, buf: 0, bits: 0, hit_marker: false }
    }

    fn fill(&mut self) {
        while self.bits <= 24 && self.pos < self.data.len() && !self.hit_marker {
            let b = self.data[self.pos];
            self.pos += 1;
            if b == 0xFF {
                if self.pos < self.data.len() {
                    let next = self.data[self.pos];
                    if next == 0x00 {
                        self.pos += 1;
                    } else {
                        // Marker encountered — rewind to 0xFF and stop filling
                        self.pos -= 1;
                        self.hit_marker = true;
                        break;
                    }
                }
            }
            self.buf = (self.buf << 8) | (b as u32);
            self.bits += 8;
        }
    }

    #[inline(always)]
    fn read_bit(&mut self) -> Option<u8> {
        if self.bits == 0 {
            self.fill();
        }
        if self.bits == 0 {
            return None;
        }
        self.bits -= 1;
        Some(((self.buf >> self.bits) & 1) as u8)
    }

    #[inline(always)]
    fn read_bits(&mut self, n: u8) -> Option<u16> {
        if n == 0 {
            return Some(0);
        }
        if self.bits < n {
            self.fill();
        }
        if self.bits < n {
            return None;
        }
        self.bits -= n;
        Some(((self.buf >> self.bits) & ((1u32 << n) - 1)) as u16)
    }

    /// Consume DRI restart marker (0xFF 0xD0..=0xD7), rewinding any unread whole bytes first.
    fn consume_restart_marker(&mut self) {
        // Rewind whole bytes that were prefetched into `buf` (ignoring stuffed 0x00 handled during fill)
        let unread_bytes = (self.bits / 8) as usize;
        if !self.hit_marker && unread_bytes > 0 {
            let mut rewound = 0;
            while rewound < unread_bytes && self.pos > 0 {
                self.pos -= 1;
                if self.pos > 0 && self.data[self.pos] == 0x00 && self.data[self.pos - 1] == 0xFF {
                    self.pos -= 1;
                }
                rewound += 1;
            }
        }
        self.buf = 0;
        self.bits = 0;
        self.hit_marker = false;
        while self.pos + 1 < self.data.len() {
            if self.data[self.pos] == 0xFF {
                let m = self.data[self.pos + 1];
                if m == 0xFF {
                    self.pos += 1;
                    continue;
                }
                if (0xD0..=0xD7).contains(&m) {
                    self.pos += 2;
                }
                break;
            }
            self.pos += 1;
        }
    }

    /// Advance `pos` to the next JPEG marker after a scan finishes (for multi-scan Progressive JPEGs).
    fn finish_scan_pos(&mut self) -> usize {
        if !self.hit_marker {
            let unread_bytes = (self.bits / 8) as usize;
            let mut rewound = 0;
            while rewound < unread_bytes && self.pos > 0 {
                self.pos -= 1;
                if self.pos > 0 && self.data[self.pos] == 0x00 && self.data[self.pos - 1] == 0xFF {
                    self.pos -= 1;
                }
                rewound += 1;
            }
        }
        while self.pos + 1 < self.data.len() {
            if self.data[self.pos] == 0xFF {
                let next = self.data[self.pos + 1];
                if next != 0x00 && next != 0xFF && !(0xD0..=0xD7).contains(&next) {
                    break;
                }
                self.pos += 2;
                continue;
            }
            self.pos += 1;
        }
        self.pos
    }
}

fn extend(v: u16, n: u8) -> i32 {
    if n == 0 {
        return 0;
    }
    let vt = 1u16 << (n - 1);
    if v < vt {
        (v as i32) - ((1i32 << n) - 1)
    } else {
        v as i32
    }
}

const ZIGZAG: [usize; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10,
    17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

/// Fast 2-pass fixed-point (`i32`) 8x8 Loeffler/IJG IDCT (zero `f32`, DC-only row fast path).
#[inline]
fn clamp_u8(v: i32) -> u8 {
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

fn idct_8x8(block: &[i32; 64], out: &mut [u8; 64]) {
    let mut tmp = [0i32; 64];

    // Pass 1: 1D IDCT on rows
    for row in 0..8 {
        let r = row * 8;
        let s0 = block[r];
        let s1 = block[r + 1];
        let s2 = block[r + 2];
        let s3 = block[r + 3];
        let s4 = block[r + 4];
        let s5 = block[r + 5];
        let s6 = block[r + 6];
        let s7 = block[r + 7];

        if (s1 | s2 | s3 | s4 | s5 | s6 | s7) == 0 {
            let dc = s0 << 2;
            tmp[r] = dc;
            tmp[r + 1] = dc;
            tmp[r + 2] = dc;
            tmp[r + 3] = dc;
            tmp[r + 4] = dc;
            tmp[r + 5] = dc;
            tmp[r + 6] = dc;
            tmp[r + 7] = dc;
            continue;
        }

        let p1 = (s2 + s6).wrapping_mul(2217);
        let t2 = p1.wrapping_add(s6.wrapping_mul(-7568));
        let t3 = p1.wrapping_add(s2.wrapping_mul(3135));
        let t0 = (s0 + s4) << 12;
        let t1 = (s0 - s4) << 12;
        let x0 = t0.wrapping_add(t3).wrapping_add(512);
        let x3 = t0.wrapping_sub(t3).wrapping_add(512);
        let x1 = t1.wrapping_add(t2).wrapping_add(512);
        let x2 = t1.wrapping_sub(t2).wrapping_add(512);

        let p3 = s7 + s3;
        let p4 = s5 + s1;
        let p1 = s7 + s1;
        let p2 = s5 + s3;
        let p5 = (p3 + p4).wrapping_mul(4816);
        let mut o0 = s7.wrapping_mul(1223);
        let mut o1 = s5.wrapping_mul(8410);
        let mut o2 = s3.wrapping_mul(12586);
        let mut o3 = s1.wrapping_mul(6149);
        let p1 = p5.wrapping_add(p1.wrapping_mul(-3686));
        let p2 = p5.wrapping_add(p2.wrapping_mul(-10498));
        let p3 = p3.wrapping_mul(-8035);
        let p4 = p4.wrapping_mul(-1598);
        o3 = o3.wrapping_add(p1).wrapping_add(p4);
        o2 = o2.wrapping_add(p2).wrapping_add(p3);
        o1 = o1.wrapping_add(p2).wrapping_add(p4);
        o0 = o0.wrapping_add(p1).wrapping_add(p3);

        tmp[r] = x0.wrapping_add(o3) >> 10;
        tmp[r + 7] = x0.wrapping_sub(o3) >> 10;
        tmp[r + 1] = x1.wrapping_add(o2) >> 10;
        tmp[r + 6] = x1.wrapping_sub(o2) >> 10;
        tmp[r + 2] = x2.wrapping_add(o1) >> 10;
        tmp[r + 5] = x2.wrapping_sub(o1) >> 10;
        tmp[r + 3] = x3.wrapping_add(o0) >> 10;
        tmp[r + 4] = x3.wrapping_sub(o0) >> 10;
    }

    // Pass 2: 1D IDCT on columns
    for col in 0..8 {
        let s0 = tmp[col];
        let s1 = tmp[col + 8];
        let s2 = tmp[col + 16];
        let s3 = tmp[col + 24];
        let s4 = tmp[col + 32];
        let s5 = tmp[col + 40];
        let s6 = tmp[col + 48];
        let s7 = tmp[col + 56];

        let p1 = (s2 + s6).wrapping_mul(2217);
        let t2 = p1.wrapping_add(s6.wrapping_mul(-7568));
        let t3 = p1.wrapping_add(s2.wrapping_mul(3135));
        let t0 = (s0 + s4) << 12;
        let t1 = (s0 - s4) << 12;
        let bias = 65536 + (128 << 17);
        let x0 = t0.wrapping_add(t3).wrapping_add(bias);
        let x3 = t0.wrapping_sub(t3).wrapping_add(bias);
        let x1 = t1.wrapping_add(t2).wrapping_add(bias);
        let x2 = t1.wrapping_sub(t2).wrapping_add(bias);

        let p3 = s7 + s3;
        let p4 = s5 + s1;
        let p1 = s7 + s1;
        let p2 = s5 + s3;
        let p5 = (p3 + p4).wrapping_mul(4816);
        let mut o0 = s7.wrapping_mul(1223);
        let mut o1 = s5.wrapping_mul(8410);
        let mut o2 = s3.wrapping_mul(12586);
        let mut o3 = s1.wrapping_mul(6149);
        let p1 = p5.wrapping_add(p1.wrapping_mul(-3686));
        let p2 = p5.wrapping_add(p2.wrapping_mul(-10498));
        let p3 = p3.wrapping_mul(-8035);
        let p4 = p4.wrapping_mul(-1598);
        o3 = o3.wrapping_add(p1).wrapping_add(p4);
        o2 = o2.wrapping_add(p2).wrapping_add(p3);
        o1 = o1.wrapping_add(p2).wrapping_add(p4);
        o0 = o0.wrapping_add(p1).wrapping_add(p3);

        out[col] = clamp_u8(x0.wrapping_add(o3) >> 17);
        out[col + 56] = clamp_u8(x0.wrapping_sub(o3) >> 17);
        out[col + 8] = clamp_u8(x1.wrapping_add(o2) >> 17);
        out[col + 48] = clamp_u8(x1.wrapping_sub(o2) >> 17);
        out[col + 16] = clamp_u8(x2.wrapping_add(o1) >> 17);
        out[col + 40] = clamp_u8(x2.wrapping_sub(o1) >> 17);
        out[col + 24] = clamp_u8(x3.wrapping_add(o0) >> 17);
        out[col + 32] = clamp_u8(x3.wrapping_sub(o0) >> 17);
    }
}

#[inline(always)]
fn ycbcr_to_rgb_i32(yv: u8, cbv: u8, crv: u8) -> (u8, u8, u8) {
    let y = yv as i32;
    let cb = cbv as i32 - 128;
    let cr = crv as i32 - 128;
    let r = clamp_u8(y + ((cr * 91881 + 32768) >> 16));
    let g = clamp_u8(y + ((-cb * 22554 - cr * 46802 + 32768) >> 16));
    let b = clamp_u8(y + ((cb * 116130 + 32768) >> 16));
    (r, g, b)
}

#[derive(Clone, Default)]
struct Component {
    id: u8,
    h_samp: usize,
    v_samp: usize,
    q_id: usize,
    dc_id: usize,
    ac_id: usize,
    dc_pred: i32,
}

pub fn decode_jpeg_rgba(data: &[u8]) -> Option<RgbaImage> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut qtables = [[1u16; 64]; 4];
    let mut dc_huff = [
        HuffTable::default(),
        HuffTable::default(),
        HuffTable::default(),
        HuffTable::default(),
    ];
    let mut ac_huff = [
        HuffTable::default(),
        HuffTable::default(),
        HuffTable::default(),
        HuffTable::default(),
    ];
    let mut width = 0usize;
    let mut height = 0usize;
    let mut comps: Vec<Component> = Vec::new();
    let mut restart_interval = 0usize;
    let mut is_progressive = false;

    // Progressive coefficient storage: per component -> Vec<[i32; 64]> in block-row order
    let mut prog_coeffs: Vec<Vec<[i32; 64]>> = Vec::new();
    let mut prog_blocks_w: Vec<usize> = Vec::new();
    let mut prog_blocks_h: Vec<usize> = Vec::new();
    let mut max_h = 1usize;
    let mut max_v = 1usize;
    let mut mcu_cols = 0usize;
    let mut mcu_rows = 0usize;
    let mut had_scan = false;

    let mut pos = 2usize;
    while pos + 2 <= data.len() {
        while pos < data.len() && data[pos] != 0xFF {
            pos += 1;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xD9 {
            break;
        }
        if marker == 0x00 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if pos + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            break;
        }
        let seg = &data[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            0xDB => {
                let mut p = 0;
                while p < seg.len() {
                    let pq_tq = seg[p];
                    p += 1;
                    let prec = pq_tq >> 4;
                    let tid = (pq_tq & 0x0F) as usize;
                    if tid >= 4 {
                        break;
                    }
                    if prec == 0 {
                        if p + 64 > seg.len() {
                            break;
                        }
                        for i in 0..64 {
                            qtables[tid][ZIGZAG[i]] = seg[p + i] as u16;
                        }
                        p += 64;
                    } else {
                        if p + 128 > seg.len() {
                            break;
                        }
                        for i in 0..64 {
                            qtables[tid][ZIGZAG[i]] = u16::from_be_bytes([seg[p + i * 2], seg[p + i * 2 + 1]]);
                        }
                        p += 128;
                    }
                }
            }
            0xC4 => {
                let mut p = 0;
                while p + 17 <= seg.len() {
                    let tc_th = seg[p];
                    p += 1;
                    let tc = tc_th >> 4;
                    let th = (tc_th & 0x0F) as usize;
                    let mut bits = [0u8; 16];
                    bits.copy_from_slice(&seg[p..p + 16]);
                    p += 16;
                    let total: usize = bits.iter().map(|&b| b as usize).sum();
                    if p + total > seg.len() {
                        break;
                    }
                    if th < 4 {
                        if tc == 0 {
                            dc_huff[th].build(&bits, &seg[p..p + total]);
                        } else {
                            ac_huff[th].build(&bits, &seg[p..p + total]);
                        }
                    }
                    p += total;
                }
            }
            0xDD => {
                if seg.len() >= 2 {
                    restart_interval = u16::from_be_bytes([seg[0], seg[1]]) as usize;
                }
            }
            0xC0 | 0xC1 | 0xC2 => {
                if seg.len() < 6 {
                    return None;
                }
                is_progressive = marker == 0xC2;
                height = u16::from_be_bytes([seg[1], seg[2]]) as usize;
                width = u16::from_be_bytes([seg[3], seg[4]]) as usize;
                let ncomp = seg[5] as usize;
                let pixels = match width.checked_mul(height) {
                    Some(p) if p > 0 && p <= MAX_IMAGE_PIXELS => p,
                    _ => return None,
                };
                let _ = pixels;
                if width == 0
                    || height == 0
                    || width > MAX_JPEG_DIM
                    || height > MAX_JPEG_DIM
                    || ncomp == 0
                    || ncomp > 4
                    || seg.len() < 6 + ncomp * 3
                {
                    return None;
                }
                comps.clear();
                for i in 0..ncomp {
                    let o = 6 + i * 3;
                    let h_samp = (seg[o + 1] >> 4) as usize;
                    let v_samp = (seg[o + 1] & 0x0F) as usize;
                    if h_samp == 0 || h_samp > 4 || v_samp == 0 || v_samp > 4 {
                        return None;
                    }
                    comps.push(Component {
                        id: seg[o],
                        h_samp,
                        v_samp,
                        q_id: (seg[o + 2] as usize).min(3),
                        ..Component::default()
                    });
                }
                max_h = comps.iter().map(|c| c.h_samp).max().unwrap_or(1);
                max_v = comps.iter().map(|c| c.v_samp).max().unwrap_or(1);
                let mcu_w = max_h * 8;
                let mcu_h = max_v * 8;
                mcu_cols = (width + mcu_w - 1) / mcu_w;
                mcu_rows = (height + mcu_h - 1) / mcu_h;
                if is_progressive {
                    prog_coeffs.clear();
                    prog_blocks_w.clear();
                    prog_blocks_h.clear();
                    for c in &comps {
                        let bw = mcu_cols.checked_mul(c.h_samp)?;
                        let bh = mcu_rows.checked_mul(c.v_samp)?;
                        let blocks = bw.checked_mul(bh)?;
                        if blocks > 131_072 {
                            return None;
                        }
                        prog_blocks_w.push(bw);
                        prog_blocks_h.push(bh);
                        prog_coeffs.push(vec![[0i32; 64]; blocks]);
                    }
                }
            }
            0xDA => {
                if width == 0 || height == 0 || comps.is_empty() || seg.is_empty() {
                    return None;
                }
                let ns = seg[0] as usize;
                if seg.len() < 1 + ns * 2 + 3 {
                    return None;
                }
                let mut scan_comps: Vec<usize> = Vec::with_capacity(ns);
                for i in 0..ns {
                    let cid = seg[1 + i * 2];
                    let td_ta = seg[2 + i * 2];
                    if let Some((ci, c)) = comps.iter_mut().enumerate().find(|(_, c)| c.id == cid) {
                        c.dc_id = ((td_ta >> 4) as usize).min(3);
                        c.ac_id = ((td_ta & 0x0F) as usize).min(3);
                        scan_comps.push(ci);
                    }
                }
                let ss = seg[1 + ns * 2] as usize;
                let se = seg[2 + ns * 2] as usize;
                let ah_al = seg[3 + ns * 2];
                let ah = ah_al >> 4;
                let al = ah_al & 0x0F;
                had_scan = true;

                let mut br = BitReader::new(data, pos);

                if !is_progressive {
                    // Baseline / Extended Sequential single-scan decode
                    let mcu_w = max_h * 8;
                    let mcu_h = max_v * 8;
                    let rgba_len = width.checked_mul(height).and_then(|p| p.checked_mul(4))?;
                    let mut rgba = vec![255u8; rgba_len];
                    let mut mcu_count = 0usize;
                    let mut planes: Vec<Vec<u8>> = comps
                        .iter()
                        .map(|c| vec![128u8; c.h_samp * 8 * c.v_samp * 8])
                        .collect();

                    for mr in 0..mcu_rows {
                        for mc in 0..mcu_cols {
                            if restart_interval > 0 && mcu_count > 0 && mcu_count % restart_interval == 0 {
                                br.consume_restart_marker();
                                for c in &mut comps {
                                    c.dc_pred = 0;
                                }
                            }
                            mcu_count += 1;

                            for (ci, c) in comps.iter_mut().enumerate() {
                                let pw = c.h_samp * 8;
                                let plane = &mut planes[ci];
                                for bv in 0..c.v_samp {
                                    for bh in 0..c.h_samp {
                                        let mut block = [0i32; 64];
                                        let s = match dc_huff[c.dc_id].decode(&mut br) {
                                            Some(v) => v,
                                            None => return Some(RgbaImage { width: width as u32, height: height as u32, data: rgba }),
                                        };
                                        let diff = if s > 0 {
                                            let bits = br.read_bits(s).unwrap_or(0);
                                            extend(bits, s)
                                        } else {
                                            0
                                        };
                                        c.dc_pred += diff;
                                        block[0] = c.dc_pred * qtables[c.q_id][0] as i32;

                                        let mut k = 1usize;
                                        while k < 64 {
                                            let rs = match ac_huff[c.ac_id].decode(&mut br) {
                                                Some(v) => v,
                                                None => break,
                                            };
                                            if rs == 0 {
                                                break;
                                            }
                                            let run = (rs >> 4) as usize;
                                            let size = rs & 0x0F;
                                            if size == 0 {
                                                if run == 15 {
                                                    k += 16;
                                                    continue;
                                                }
                                                break;
                                            }
                                            k += run;
                                            if k >= 64 {
                                                break;
                                            }
                                            let bits = br.read_bits(size).unwrap_or(0);
                                            let val = extend(bits, size);
                                            let zz = ZIGZAG[k];
                                            block[zz] = val * qtables[c.q_id][zz] as i32;
                                            k += 1;
                                        }
                                        let mut px8 = [0u8; 64];
                                        idct_8x8(&block, &mut px8);
                                        for y in 0..8 {
                                            let dst_y = bv * 8 + y;
                                            for x in 0..8 {
                                                plane[dst_y * pw + bh * 8 + x] = px8[y * 8 + x];
                                            }
                                        }
                                    }
                                }
                            }

                            for py in 0..mcu_h {
                                let iy = mr * mcu_h + py;
                                if iy >= height {
                                    continue;
                                }
                                for px in 0..mcu_w {
                                    let ix = mc * mcu_w + px;
                                    if ix >= width {
                                        continue;
                                    }
                                    let yv = sample_plane(&planes[0], comps[0].h_samp, comps[0].v_samp, px, py, max_h, max_v);
                                    let (r, g, b) = if comps.len() >= 3 {
                                        let cb = sample_plane(&planes[1], comps[1].h_samp, comps[1].v_samp, px, py, max_h, max_v);
                                        let cr = sample_plane(&planes[2], comps[2].h_samp, comps[2].v_samp, px, py, max_h, max_v);
                                        ycbcr_to_rgb_i32(yv, cb, cr)
                                    } else {
                                        (yv, yv, yv)
                                    };
                                    let di = (iy * width + ix) * 4;
                                    rgba[di] = r;
                                    rgba[di + 1] = g;
                                    rgba[di + 2] = b;
                                    rgba[di + 3] = 255;
                                }
                            }
                        }
                    }
                    return Some(RgbaImage { width: width as u32, height: height as u32, data: rgba });
                } else {
                    // Progressive JPEG (SOF2) scan decoder: DC first, DC refine, AC first, AC refine
                    for c in &mut comps {
                        c.dc_pred = 0;
                    }
                    let mut eobrun = 0usize;
                    let mut mcu_count = 0usize;

                    if ss == 0 && se == 0 {
                        // DC scan (interleaved or single-component)
                        if scan_comps.len() == 1 {
                            let ci = scan_comps[0];
                            let bw = prog_blocks_w[ci];
                            let bh = prog_blocks_h[ci];
                            let act_w = (width * comps[ci].h_samp + max_h * 8 - 1) / (max_h * 8);
                            let act_h = (height * comps[ci].v_samp + max_v * 8 - 1) / (max_v * 8);
                            let dc_id = comps[ci].dc_id;
                            for by in 0..act_h.min(bh) {
                                for bx in 0..act_w.min(bw) {
                                    if restart_interval > 0 && mcu_count > 0 && mcu_count % restart_interval == 0 {
                                        br.consume_restart_marker();
                                        comps[ci].dc_pred = 0;
                                    }
                                    mcu_count += 1;
                                    let blk = &mut prog_coeffs[ci][by * bw + bx];
                                    if ah == 0 {
                                        if let Some(s) = dc_huff[dc_id].decode(&mut br) {
                                            let diff = if s > 0 { extend(br.read_bits(s).unwrap_or(0), s) } else { 0 };
                                            comps[ci].dc_pred += diff;
                                            blk[0] = comps[ci].dc_pred << al;
                                        }
                                    } else if let Some(bit) = br.read_bit() {
                                        blk[0] |= (bit as i32) << al;
                                    }
                                }
                            }
                        } else {
                            for mr in 0..mcu_rows {
                                for mc in 0..mcu_cols {
                                    if restart_interval > 0 && mcu_count > 0 && mcu_count % restart_interval == 0 {
                                        br.consume_restart_marker();
                                        for &ci in &scan_comps {
                                            comps[ci].dc_pred = 0;
                                        }
                                    }
                                    mcu_count += 1;
                                    for &ci in &scan_comps {
                                        let h_s = comps[ci].h_samp;
                                        let v_s = comps[ci].v_samp;
                                        let dc_id = comps[ci].dc_id;
                                        let bw = prog_blocks_w[ci];
                                        for bv in 0..v_s {
                                            for bh_i in 0..h_s {
                                                let by = mr * v_s + bv;
                                                let bx = mc * h_s + bh_i;
                                                let blk = &mut prog_coeffs[ci][by * bw + bx];
                                                if ah == 0 {
                                                    if let Some(s) = dc_huff[dc_id].decode(&mut br) {
                                                        let diff = if s > 0 { extend(br.read_bits(s).unwrap_or(0), s) } else { 0 };
                                                        comps[ci].dc_pred += diff;
                                                        blk[0] = comps[ci].dc_pred << al;
                                                    }
                                                } else if let Some(bit) = br.read_bit() {
                                                    blk[0] |= (bit as i32) << al;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if scan_comps.len() == 1 {
                        // AC scan (always single component per JPEG spec)
                        let ci = scan_comps[0];
                        let bw = prog_blocks_w[ci];
                        let bh = prog_blocks_h[ci];
                        let act_w = (width * comps[ci].h_samp + max_h * 8 - 1) / (max_h * 8);
                        let act_h = (height * comps[ci].v_samp + max_v * 8 - 1) / (max_v * 8);
                        let ac_id = comps[ci].ac_id;
                        let se_clamped = se.min(63);

                        for by in 0..act_h.min(bh) {
                            for bx in 0..act_w.min(bw) {
                                if restart_interval > 0 && mcu_count > 0 && mcu_count % restart_interval == 0 {
                                    br.consume_restart_marker();
                                    eobrun = 0;
                                }
                                mcu_count += 1;
                                let blk = &mut prog_coeffs[ci][by * bw + bx];
                                if ah == 0 {
                                    if eobrun > 0 {
                                        eobrun -= 1;
                                        continue;
                                    }
                                    let mut k = ss.max(1);
                                    while k <= se_clamped {
                                        let rs = match ac_huff[ac_id].decode(&mut br) {
                                            Some(v) => v,
                                            None => break,
                                        };
                                        let r = (rs >> 4) as usize;
                                        let s = rs & 0x0F;
                                        if s == 0 {
                                            if r == 15 {
                                                k += 16;
                                            } else {
                                                eobrun = (1usize << r) + br.read_bits(r as u8).unwrap_or(0) as usize - 1;
                                                break;
                                            }
                                        } else {
                                            k += r;
                                            if k > se_clamped {
                                                break;
                                            }
                                            let v = extend(br.read_bits(s).unwrap_or(0), s);
                                            blk[ZIGZAG[k]] = v << al;
                                            k += 1;
                                        }
                                    }
                                } else {
                                    // AC refinement scan
                                    let p1 = 1i32 << al;
                                    let m1 = (-1i32) << al;
                                    let mut k = ss.max(1);
                                    if eobrun == 0 {
                                        while k <= se_clamped {
                                            let rs = match ac_huff[ac_id].decode(&mut br) {
                                                Some(v) => v,
                                                None => break,
                                            };
                                            let mut r = (rs >> 4) as usize;
                                            let s = rs & 0x0F;
                                            let new_val = if s != 0 {
                                                if br.read_bit().unwrap_or(0) != 0 { p1 } else { m1 }
                                            } else if r != 15 {
                                                eobrun = (1usize << r) + br.read_bits(r as u8).unwrap_or(0) as usize;
                                                break;
                                            } else {
                                                0
                                            };
                                            while k <= se_clamped {
                                                let zz = ZIGZAG[k];
                                                if blk[zz] != 0 {
                                                    if br.read_bit().unwrap_or(0) != 0 && (blk[zz] & p1) == 0 {
                                                        if blk[zz] >= 0 { blk[zz] += p1; } else { blk[zz] += m1; }
                                                    }
                                                } else if r == 0 {
                                                    if s != 0 { blk[zz] = new_val; }
                                                    k += 1;
                                                    break;
                                                } else {
                                                    r -= 1;
                                                }
                                                k += 1;
                                            }
                                        }
                                    }
                                    if eobrun > 0 {
                                        while k <= se_clamped {
                                            let zz = ZIGZAG[k];
                                            if blk[zz] != 0 && br.read_bit().unwrap_or(0) != 0 && (blk[zz] & p1) == 0 {
                                                if blk[zz] >= 0 { blk[zz] += p1; } else { blk[zz] += m1; }
                                            }
                                            k += 1;
                                        }
                                        eobrun -= 1;
                                    }
                                }
                            }
                        }
                    }
                    pos = br.finish_scan_pos();
                }
            }
            _ => {}
        }
    }

    if is_progressive && had_scan && width > 0 && height > 0 && !comps.is_empty() {
        // Dequantize + IDCT all progressive blocks into final RGBA image
        let mcu_w = max_h * 8;
        let mcu_h = max_v * 8;
        let rgba_len = width.checked_mul(height).and_then(|p| p.checked_mul(4))?;
        let mut rgba = vec![255u8; rgba_len];
        let mut planes: Vec<Vec<u8>> = comps
            .iter()
            .map(|c| vec![128u8; c.h_samp * 8 * c.v_samp * 8])
            .collect();
        for mr in 0..mcu_rows {
            for mc in 0..mcu_cols {
                for (ci, c) in comps.iter().enumerate() {
                    let pw = c.h_samp * 8;
                    let bw = prog_blocks_w[ci];
                    let plane = &mut planes[ci];
                    for bv in 0..c.v_samp {
                        for bh_i in 0..c.h_samp {
                            let by = mr * c.v_samp + bv;
                            let bx = mc * c.h_samp + bh_i;
                            let raw = &prog_coeffs[ci][by * bw + bx];
                            let mut deq = [0i32; 64];
                            for i in 0..64 {
                                deq[i] = raw[i] * qtables[c.q_id][i] as i32;
                            }
                            let mut px8 = [0u8; 64];
                            idct_8x8(&deq, &mut px8);
                            for y in 0..8 {
                                let dst_y = bv * 8 + y;
                                for x in 0..8 {
                                    plane[dst_y * pw + bh_i * 8 + x] = px8[y * 8 + x];
                                }
                            }
                        }
                    }
                }
                for py in 0..mcu_h {
                    let iy = mr * mcu_h + py;
                    if iy >= height { continue; }
                    for px in 0..mcu_w {
                        let ix = mc * mcu_w + px;
                        if ix >= width { continue; }
                        let yv = sample_plane(&planes[0], comps[0].h_samp, comps[0].v_samp, px, py, max_h, max_v);
                        let (r, g, b) = if comps.len() >= 3 {
                            let cb = sample_plane(&planes[1], comps[1].h_samp, comps[1].v_samp, px, py, max_h, max_v);
                            let cr = sample_plane(&planes[2], comps[2].h_samp, comps[2].v_samp, px, py, max_h, max_v);
                            ycbcr_to_rgb_i32(yv, cb, cr)
                        } else {
                            (yv, yv, yv)
                        };
                        let di = (iy * width + ix) * 4;
                        rgba[di] = r;
                        rgba[di + 1] = g;
                        rgba[di + 2] = b;
                        rgba[di + 3] = 255;
                    }
                }
            }
        }
        return Some(RgbaImage { width: width as u32, height: height as u32, data: rgba });
    }
    None
}

/// Pure-Rust PNG decoder using system `libz.so.1` (`uncompress`) — handles 8-bit RGB, RGBA, Gray, GrayA, Indexed PLTE.
pub fn decode_png_rgba(data: &[u8]) -> Option<RgbaImage> {
    if data.len() < 33 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut width = 0usize;
    let mut height = 0usize;
    let mut color_type = 0u8;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();

    let mut pos = 8usize;
    while pos.checked_add(12).map(|e| e <= data.len()).unwrap_or(false) {
        let len = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let kind = &data[pos + 4..pos + 8];
        let next_pos = match pos.checked_add(12).and_then(|p| p.checked_add(len)) {
            Some(np) if np <= data.len() => np,
            _ => break,
        };
        let body = &data[pos + 8..pos + 8 + len];
        match kind {
            b"IHDR" if body.len() >= 13 => {
                width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
                height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                let bit_depth = body[8];
                color_type = body[9];
                let pixels = width.checked_mul(height).unwrap_or(usize::MAX);
                if body[12] != 0
                    || bit_depth != 8
                    || width == 0
                    || height == 0
                    || width > MAX_PNG_WEBP_DIM
                    || height > MAX_PNG_WEBP_DIM
                    || pixels > MAX_IMAGE_PIXELS
                {
                    return None;
                }
            }
            b"PLTE" => {
                for c in body.chunks_exact(3) {
                    palette.push([c[0], c[1], c[2]]);
                }
            }
            b"tRNS" => trns.extend_from_slice(body),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        pos = next_pos;
    }
    if width == 0 || height == 0 || idat.is_empty() {
        return None;
    }
    let bpp: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let stride = width.checked_mul(bpp)?;
    let row_raw = stride.checked_add(1)?;
    let expected = height.checked_mul(row_raw)?;
    let raw = zlib_decompress(&idat, expected)?;
    if raw.len() < expected {
        return None;
    }

    let recon_len = height.checked_mul(stride)?;
    let mut recon = vec![0u8; recon_len];
    for y in 0..height {
        let ftype = raw[y * (1 + stride)];
        let src = &raw[y * (1 + stride) + 1..y * (1 + stride) + 1 + stride];
        let row_off = y * stride;
        for x in 0..stride {
            let a = if x >= bpp { recon[row_off + x - bpp] } else { 0 };
            let b = if y > 0 { recon[row_off - stride + x] } else { 0 };
            let c = if x >= bpp && y > 0 { recon[row_off - stride + x - bpp] } else { 0 };
            let v = match ftype {
                0 => src[x],
                1 => src[x].wrapping_add(a),
                2 => src[x].wrapping_add(b),
                3 => src[x].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => src[x].wrapping_add(paeth(a, b, c)),
                _ => src[x],
            };
            recon[row_off + x] = v;
        }
    }

    let rgba_len = width.checked_mul(height).and_then(|p| p.checked_mul(4))?;
    let mut rgba = vec![255u8; rgba_len];
    for y in 0..height {
        for x in 0..width {
            let si = y * stride + x * bpp;
            let di = (y * width + x) * 4;
            match color_type {
                0 => {
                    let g = recon[si];
                    rgba[di] = g; rgba[di + 1] = g; rgba[di + 2] = g; rgba[di + 3] = 255;
                }
                2 => {
                    rgba[di] = recon[si]; rgba[di + 1] = recon[si + 1]; rgba[di + 2] = recon[si + 2]; rgba[di + 3] = 255;
                }
                3 => {
                    let idx = recon[si] as usize;
                    let rgb = palette.get(idx).copied().unwrap_or([0, 0, 0]);
                    let alpha = trns.get(idx).copied().unwrap_or(255);
                    rgba[di] = rgb[0]; rgba[di + 1] = rgb[1]; rgba[di + 2] = rgb[2]; rgba[di + 3] = alpha;
                }
                4 => {
                    let g = recon[si];
                    rgba[di] = g; rgba[di + 1] = g; rgba[di + 2] = g; rgba[di + 3] = recon[si + 1];
                }
                6 => {
                    rgba[di..di + 4].copy_from_slice(&recon[si..si + 4]);
                }
                _ => {}
            }
        }
    }
    Some(RgbaImage { width: width as u32, height: height as u32, data: rgba })
}

#[inline]
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (a as i32, b as i32, c as i32);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc { a as u8 } else if pb <= pc { b as u8 } else { c as u8 }
}

#[cfg(unix)]
fn zlib_decompress(input: &[u8], expected_len: usize) -> Option<Vec<u8>> {
    ZLIB_INIT.call_once(|| unsafe {
        let mut h = std::ptr::null_mut();
        for name in ["libz.so.1", "libz.so"] {
            if let Ok(cs) = CString::new(name) {
                h = dlopen(cs.as_ptr(), 1);
                if !h.is_null() {
                    break;
                }
            }
        }
        if !h.is_null() {
            if let Ok(sym) = CString::new("uncompress") {
                let p = dlsym(h, sym.as_ptr());
                if !p.is_null() {
                    if let Ok(mut g) = ZLIB_LIB.lock() {
                        *g = Some(CachedZlib {
                            _handle: h,
                            uncompress: std::mem::transmute(p),
                        });
                    }
                }
            }
        }
    });
    let uncompress_fn = {
        let g = ZLIB_LIB.lock().ok()?;
        g.as_ref()?.uncompress
    };
    let alloc_len = expected_len.checked_add(64)?;
    let mut out = vec![0u8; alloc_len];
    let mut dest_len = out.len() as c_ulong;
    let rc = unsafe {
        uncompress_fn(out.as_mut_ptr(), &mut dest_len, input.as_ptr(), input.len() as c_ulong)
    };
    if rc == 0 {
        out.truncate(dest_len as usize);
        Some(out)
    } else {
        None
    }
}

/// Optional native WebP decoder via `libwebp.so.7` / `libwebp.so.6` (`WebPDecodeRGBA`).
#[cfg(unix)]
pub fn decode_webp_rgba(data: &[u8]) -> Option<RgbaImage> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    WEBP_INIT.call_once(|| unsafe {
        let mut h = std::ptr::null_mut();
        for name in ["libwebp.so.7", "libwebp.so.6", "libwebp.so"] {
            if let Ok(cs) = CString::new(name) {
                h = dlopen(cs.as_ptr(), 1);
                if !h.is_null() {
                    break;
                }
            }
        }
        if !h.is_null() {
            if let (Ok(dec_sym), Ok(free_sym)) = (CString::new("WebPDecodeRGBA"), CString::new("WebPFree")) {
                let dec_p = dlsym(h, dec_sym.as_ptr());
                let free_p = dlsym(h, free_sym.as_ptr());
                if !dec_p.is_null() && !free_p.is_null() {
                    if let Ok(mut g) = WEBP_LIB.lock() {
                        *g = Some(CachedWebp {
                            _handle: h,
                            decode: std::mem::transmute(dec_p),
                            free: std::mem::transmute(free_p),
                        });
                    }
                }
            }
        }
    });
    let (decode_fn, free_fn) = {
        let g = WEBP_LIB.lock().ok()?;
        let lib = g.as_ref()?;
        (lib.decode, lib.free)
    };
    unsafe {
        let mut w: c_int = 0;
        let mut hh: c_int = 0;
        let ptr = decode_fn(data.as_ptr(), data.len(), &mut w, &mut hh);
        if ptr.is_null() {
            return None;
        }
        let valid_len = if w > 0 && hh > 0 {
            let wu = w as usize;
            let hu = hh as usize;
            if wu <= MAX_PNG_WEBP_DIM && hu <= MAX_PNG_WEBP_DIM {
                wu.checked_mul(hu)
                    .filter(|&p| p <= MAX_IMAGE_PIXELS)
                    .and_then(|p| p.checked_mul(4))
            } else {
                None
            }
        } else {
            None
        };
        let len = match valid_len {
            Some(l) => l,
            None => {
                free_fn(ptr as *mut c_void);
                return None;
            }
        };
        let out = std::slice::from_raw_parts(ptr, len).to_vec();
        free_fn(ptr as *mut c_void);
        Some(RgbaImage { width: w as u32, height: hh as u32, data: out })
    }
}

#[inline]
fn sample_plane(plane: &[u8], h_samp: usize, v_samp: usize, px: usize, py: usize, max_h: usize, max_v: usize) -> u8 {
    let sx = (px * h_samp) / max_h;
    let sy = (py * v_samp) / max_v;
    let pw = h_samp * 8;
    plane[(sy * pw + sx).min(plane.len() - 1)]
}

/// Fast bilinear downscale to bound GPU VRAM footprint per thumbnail on LG webOS 3.5.
pub fn downscale_rgba(img: RgbaImage, max_w: u32, max_h: u32) -> RgbaImage {
    if (img.width <= max_w && img.height <= max_h) || max_w == 0 || max_h == 0 {
        return img;
    }
    let scale = (max_w as f32 / img.width as f32).min(max_h as f32 / img.height as f32);
    let nw = ((img.width as f32 * scale).round() as u32).max(1);
    let nh = ((img.height as f32 * scale).round() as u32).max(1);
    let mut out = vec![255u8; (nw * nh * 4) as usize];
    let sx_ratio = img.width as f32 / nw as f32;
    let sy_ratio = img.height as f32 / nh as f32;
    for y in 0..nh {
        let sy = ((y as f32 + 0.5) * sy_ratio - 0.5).clamp(0.0, (img.height - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(img.height - 1);
        let fy = sy - y0 as f32;
        for x in 0..nw {
            let sx = ((x as f32 + 0.5) * sx_ratio - 0.5).clamp(0.0, (img.width - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(img.width - 1);
            let fx = sx - x0 as f32;
            let i00 = ((y0 * img.width + x0) * 4) as usize;
            let i10 = ((y0 * img.width + x1) * 4) as usize;
            let i01 = ((y1 * img.width + x0) * 4) as usize;
            let i11 = ((y1 * img.width + x1) * 4) as usize;
            let dst = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                let top = img.data[i00 + c] as f32 * (1.0 - fx) + img.data[i10 + c] as f32 * fx;
                let bot = img.data[i01 + c] as f32 * (1.0 - fx) + img.data[i11 + c] as f32 * fx;
                out[dst + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    RgbaImage { width: nw, height: nh, data: out }
}


pub fn crop_rgba(img: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Option<RgbaImage> {
    if w == 0 || h == 0 || x >= img.width || y >= img.height {
        return None;
    }
    let cw = w.min(img.width - x);
    let ch = h.min(img.height - y);
    let mut out = vec![0u8; (cw * ch * 4) as usize];
    for row in 0..ch {
        let src_off = (((y + row) * img.width + x) * 4) as usize;
        let dst_off = ((row * cw) * 4) as usize;
        let len = (cw * 4) as usize;
        if src_off + len <= img.data.len() {
            out[dst_off..dst_off + len].copy_from_slice(&img.data[src_off..src_off + len]);
        }
    }
    Some(RgbaImage { width: cw, height: ch, data: out })
}

pub fn decode_image_rgba(data: &[u8], max_w: u32, max_h: u32) -> Option<RgbaImage> {
    let img = if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xD8 {
        decode_jpeg_rgba(data)?
    } else if data.len() >= 8 && &data[0..8] == b"\x89PNG\r\n\x1a\n" {
        decode_png_rgba(data)?
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        decode_webp_rgba(data)?
    } else {
        return None;
    };
    Some(downscale_rgba(img, max_w, max_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_png_2x2_rgba() {
        // Minimal valid 2x2 RGBA PNG (uncompressed zlib store block)
        let mut raw = Vec::new();
        for _ in 0..2 {
            raw.push(0); // filter None
            raw.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 255]);
        }
        let mut z = vec![0x78, 0x01, 0x01];
        let len = raw.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(&raw);
        let (mut s1, mut s2) = (1u32, 0u32);
        for &b in &raw { s1 = (s1 + b as u32) % 65521; s2 = (s2 + s1) % 65521; }
        z.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let push = |out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(body);
            out.extend_from_slice(&[0, 0, 0, 0]);
        };
        push(&mut png, b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0]);
        push(&mut png, b"IDAT", &z);
        push(&mut png, b"IEND", &[]);

        let img = decode_image_rgba(&png, 64, 64).expect("PNG decode failed");
        assert_eq!(img.width, 2);
        assert_eq!(img.height, 2);
        assert_eq!(&img.data[0..4], &[255, 0, 0, 255]);
        assert_eq!(&img.data[4..8], &[0, 255, 0, 255]);
    }

    const TEST_JPEG_BASELINE_16X16: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
        0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x02, 0x01, 0x01, 0x01, 0x01, 0x01, 0x02,
        0x01, 0x01, 0x01, 0x02, 0x02, 0x02, 0x02, 0x02, 0x04, 0x03, 0x02, 0x02, 0x02, 0x02, 0x05, 0x04,
        0x04, 0x03, 0x04, 0x06, 0x05, 0x06, 0x06, 0x06, 0x05, 0x06, 0x06, 0x06, 0x07, 0x09, 0x08, 0x06,
        0x07, 0x09, 0x07, 0x06, 0x06, 0x08, 0x0B, 0x08, 0x09, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x06, 0x08,
        0x0B, 0x0C, 0x0B, 0x0A, 0x0C, 0x09, 0x0A, 0x0A, 0x0A, 0xFF, 0xDB, 0x00, 0x43, 0x01, 0x02, 0x02,
        0x02, 0x02, 0x02, 0x02, 0x05, 0x03, 0x03, 0x05, 0x0A, 0x07, 0x06, 0x07, 0x0A, 0x0A, 0x0A, 0x0A,
        0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A,
        0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A,
        0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0xFF, 0xC0,
        0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x10, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11,
        0x01, 0xFF, 0xC4, 0x00, 0x1F, 0x00, 0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
        0x0A, 0x0B, 0xFF, 0xC4, 0x00, 0xB5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05,
        0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7D, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21,
        0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23,
        0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17,
        0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A,
        0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A,
        0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A,
        0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99,
        0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7,
        0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5,
        0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1,
        0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFF, 0xC4, 0x00, 0x1F, 0x01, 0x00, 0x03,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
        0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0xFF, 0xC4, 0x00, 0xB5, 0x11, 0x00,
        0x02, 0x01, 0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02, 0x77, 0x00,
        0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13,
        0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0, 0x15,
        0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26, 0x27,
        0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
        0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88,
        0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6,
        0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4,
        0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE2,
        0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9,
        0xFA, 0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00, 0xF9,
        0xDE, 0xBE, 0xA8, 0xAF, 0x8B, 0xEB, 0xF7, 0x12, 0xBF, 0x2B, 0xFA, 0x50, 0xF0, 0x3F, 0xFC, 0x40,
        0x2F, 0xEC, 0x8F, 0xF6, 0x8F, 0xAE, 0xFD, 0x77, 0xEB, 0x1F, 0x63, 0xD8, 0xF2, 0x7B, 0x1F, 0x63,
        0xFD, 0xEA, 0xBC, 0xDC, 0xDE, 0xD7, 0xFB, 0xB6, 0xE5, 0xEB, 0x7D, 0x3B, 0xBC, 0x5E, 0xCE, 0x7F,
        0xE2, 0x6C, 0x3E, 0xA5, 0xFB, 0xBF, 0xEC, 0xDF, 0xEC, 0xDF, 0x69, 0xD7, 0xEB, 0x1E, 0xD3, 0xEB,
        0x1E, 0xCF, 0xCA, 0x87, 0x27, 0x27, 0xB0, 0xFE, 0xF7, 0x37, 0x37, 0xD9, 0xE5, 0xD7, 0xFF, 0xD9,
    ];

    const TEST_JPEG_PROGRESSIVE_16X16: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
        0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x02, 0x01, 0x01, 0x01, 0x01, 0x01, 0x02,
        0x01, 0x01, 0x01, 0x02, 0x02, 0x02, 0x02, 0x02, 0x04, 0x03, 0x02, 0x02, 0x02, 0x02, 0x05, 0x04,
        0x04, 0x03, 0x04, 0x06, 0x05, 0x06, 0x06, 0x06, 0x05, 0x06, 0x06, 0x06, 0x07, 0x09, 0x08, 0x06,
        0x07, 0x09, 0x07, 0x06, 0x06, 0x08, 0x0B, 0x08, 0x09, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x06, 0x08,
        0x0B, 0x0C, 0x0B, 0x0A, 0x0C, 0x09, 0x0A, 0x0A, 0x0A, 0xFF, 0xDB, 0x00, 0x43, 0x01, 0x02, 0x02,
        0x02, 0x02, 0x02, 0x02, 0x05, 0x03, 0x03, 0x05, 0x0A, 0x07, 0x06, 0x07, 0x0A, 0x0A, 0x0A, 0x0A,
        0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A,
        0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A,
        0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0xFF, 0xC2,
        0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x10, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11,
        0x01, 0xFF, 0xC4, 0x00, 0x15, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, 0x08, 0xFF, 0xC4, 0x00, 0x15, 0x01, 0x01, 0x01, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x06, 0xFF,
        0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x10, 0x03, 0x10, 0x00, 0x00, 0x01, 0x3B, 0x54, 0x17,
        0xB8, 0xA5, 0x5F, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00,
        0x01, 0x05, 0x02, 0x1F, 0xFF, 0xC4, 0x00, 0x20, 0x11, 0x00, 0x02, 0x00, 0x04, 0x07, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x12, 0x00, 0x04, 0x13, 0x14, 0x06,
        0x17, 0x22, 0x41, 0x61, 0x63, 0x72, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x03, 0x01, 0x01, 0x3F, 0x01,
        0xC5, 0xF3, 0x99, 0xB1, 0x47, 0x4D, 0xB5, 0xB3, 0x76, 0x35, 0x45, 0xF0, 0x02, 0x72, 0x4E, 0xC2,
        0x3F, 0xFF, 0xC4, 0x00, 0x20, 0x11, 0x00, 0x01, 0x02, 0x05, 0x05, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x12, 0x11, 0x13, 0x00, 0x02, 0x05, 0x07, 0x61, 0x14, 0x16,
        0x23, 0x31, 0x41, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x02, 0x01, 0x01, 0x3F, 0x01, 0xBA, 0x14, 0x3D,
        0x83, 0xA4, 0xE4, 0x79, 0xE7, 0x3C, 0x04, 0x00, 0xCC, 0xCA, 0xA5, 0x8E, 0xA3, 0xFF, 0xC4, 0x00,
        0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x20, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x06, 0x3F, 0x02, 0x1F, 0xFF, 0xC4,
        0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x20, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x01, 0x3F, 0x21, 0x1F, 0xFF,
        0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x00, 0x00, 0x10, 0x03, 0xFF, 0xC4,
        0x00, 0x17, 0x11, 0x00, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x21, 0xA1, 0xB1, 0xF0, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x03, 0x01, 0x01, 0x3F,
        0x10, 0xAA, 0x08, 0x37, 0x81, 0x7F, 0xFF, 0xC4, 0x00, 0x18, 0x11, 0x00, 0x02, 0x03, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x21, 0x51, 0xF0, 0xF1,
        0xFF, 0xDA, 0x00, 0x08, 0x01, 0x02, 0x01, 0x01, 0x3F, 0x10, 0xB6, 0xD4, 0xC4, 0xA4, 0x57, 0xFF,
        0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x20, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x01, 0x3F, 0x10, 0x1F,
        0xFF, 0xD9,
    ];

    fn assert_quadrant_rgb_within(img: &RgbaImage, x: u32, y: u32, expected: [u8; 3], tol: i32) {
        let idx = ((y * img.width + x) * 4) as usize;
        let px = &img.data[idx..idx + 4];
        for c in 0..3 {
            let diff = (px[c] as i32 - expected[c] as i32).abs();
            assert!(
                diff <= tol,
                "pixel ({}, {}) ch {}: got {}, expected {}, diff {} > {}",
                x, y, c, px[c], expected[c], diff, tol
            );
        }
        assert_eq!(px[3], 255, "alpha must be opaque at ({}, {})", x, y);
    }

    #[test]
    fn test_decode_jpeg_baseline_sof0_16x16() {
        assert!(TEST_JPEG_BASELINE_16X16.windows(2).any(|w| w == [0xFF, 0xC0]));
        let img = decode_jpeg_rgba(TEST_JPEG_BASELINE_16X16).expect("baseline SOF0 JPEG decode failed");
        assert_eq!(img.width, 16);
        assert_eq!(img.height, 16);
        assert_eq!(img.data.len(), 16 * 16 * 4);
        assert_quadrant_rgb_within(&img, 3, 3, [220, 40, 40], 12);
        assert_quadrant_rgb_within(&img, 12, 3, [40, 200, 60], 12);
        assert_quadrant_rgb_within(&img, 3, 12, [40, 80, 220], 12);
        assert_quadrant_rgb_within(&img, 12, 12, [230, 210, 40], 12);
    }

    #[test]
    fn test_decode_jpeg_progressive_sof2_16x16() {
        assert!(TEST_JPEG_PROGRESSIVE_16X16.windows(2).any(|w| w == [0xFF, 0xC2]));
        let img = decode_jpeg_rgba(TEST_JPEG_PROGRESSIVE_16X16).expect("progressive SOF2 JPEG decode failed");
        assert_eq!(img.width, 16);
        assert_eq!(img.height, 16);
        assert_eq!(img.data.len(), 16 * 16 * 4);
        assert_quadrant_rgb_within(&img, 3, 3, [220, 40, 40], 12);
        assert_quadrant_rgb_within(&img, 12, 3, [40, 200, 60], 12);
        assert_quadrant_rgb_within(&img, 3, 12, [40, 80, 220], 12);
        assert_quadrant_rgb_within(&img, 12, 12, [230, 210, 40], 12);
    }
}
