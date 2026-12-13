//! Pure-Rust baseline JPEG decoder for YouTube thumbnails (`mqdefault.jpg` / `hqdefault.jpg`).

#[derive(Debug, Clone)]
pub struct RgbaImage { pub width: u32, pub height: u32, pub data: Vec<u8> }

#[derive(Clone, Default)]
struct HuffTable { codes: [Vec<(u16, u8)>; 17] }

impl HuffTable {
    fn build(&mut self, bits: &[u8; 16], vals: &[u8]) {
        for v in &mut self.codes { v.clear(); }
        let mut code: u16 = 0; let mut idx = 0usize;
        for len in 1..=16 {
            for _ in 0..bits[len - 1] as usize {
                if idx < vals.len() { self.codes[len].push((code, vals[idx])); idx += 1; }
                code = code.wrapping_add(1);
            }
            code <<= 1;
        }
    }
    fn decode(&self, br: &mut BitReader<'_>) -> Option<u8> {
        let mut code: u16 = 0;
        for len in 1..=16 {
            code = (code << 1) | (br.read_bit()? as u16);
            for &(c, v) in &self.codes[len] { if c == code { return Some(v); } }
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

    fn read_bits(&mut self, n: u8) -> Option<u16> {
        if n == 0 {
            return Some(0);
        }
        let mut v: u16 = 0;
        for _ in 0..n {
            v = (v << 1) | (self.read_bit()? as u16);
        }
        Some(v)
    }

    /// Consume DRI restart marker (0xFF 0xD0..=0xD7), rewinding any unread whole bytes first.
    fn consume_restart_marker(&mut self) {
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
    if n == 0 { return 0; }
    if v < (1u16 << (n - 1)) { (v as i32) - ((1i32 << n) - 1) } else { v as i32 }
}

const ZIGZAG: [usize; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10, 17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const COS_TBL: [[f32; 8]; 8] = [
    [1.0000000, 1.0000000, 1.0000000, 1.0000000, 1.0000000, 1.0000000, 1.0000000, 1.0000000],
    [0.9807853, 0.8314696, 0.5555702, 0.1950903, -0.1950903, -0.5555702, -0.8314696, -0.9807853],
    [0.9238795, 0.3826834, -0.3826834, -0.9238795, -0.9238795, -0.3826834, 0.3826834, 0.9238795],
    [0.8314696, -0.1950903, -0.9807853, -0.5555702, 0.5555702, 0.9807853, 0.1950903, -0.8314696],
    [0.7071068, -0.7071068, -0.7071068, 0.7071068, 0.7071068, -0.7071068, -0.7071068, 0.7071068],
    [0.5555702, -0.9807853, 0.1950903, 0.8314696, -0.8314696, -0.1950903, 0.9807853, -0.5555702],
    [0.3826834, -0.9238795, 0.9238795, -0.3826834, -0.3826834, 0.9238795, -0.9238795, 0.3826834],
    [0.1950903, -0.5555702, 0.8314696, -0.9807853, 0.9807853, -0.8314696, 0.5555702, -0.1950903],
];

fn idct_8x8(block: &[i32; 64], out: &mut [u8; 64]) {
    let mut tmp = [0.0f32; 64];
    const PI_16: f32 = std::f32::consts::PI / 16.0;
    const INV_SQRT2: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let cos_tbl = &COS_TBL;
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0.0f32;
            for u in 0..8 { sum += (if u == 0 { INV_SQRT2 } else { 1.0 }) * (block[y * 8 + u] as f32) * cos_tbl[u][x]; }
            tmp[y * 8 + x] = sum * 0.5;
        }
    }
    for x in 0..8 {
        for y in 0..8 {
            let mut sum = 0.0f32;
            for v in 0..8 { sum += (if v == 0 { INV_SQRT2 } else { 1.0 }) * tmp[v * 8 + x] * cos_tbl[v][y]; }
            out[y * 8 + x] = (sum * 0.5 + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[derive(Clone, Default)]
struct Component { id: u8, h_samp: usize, v_samp: usize, qt_id: usize, dc_id: usize, ac_id: usize, dc_pred: i32 }

pub fn decode_jpeg_rgba(data: &[u8]) -> Option<RgbaImage> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 { return None; }
    let mut pos = 2usize;
    let mut qtables = [[16u16; 64]; 4];
    let mut dc_tables = [HuffTable::default(), HuffTable::default(), HuffTable::default(), HuffTable::default()];
    let mut ac_tables = [HuffTable::default(), HuffTable::default(), HuffTable::default(), HuffTable::default()];
    let (mut width, mut height, mut restart_interval) = (0usize, 0usize, 0usize);
    let mut comps: Vec<Component> = Vec::new();
    while pos + 1 < data.len() {
        while pos < data.len() && data[pos] != 0xFF { pos += 1; }
        while pos < data.len() && data[pos] == 0xFF { pos += 1; }
        if pos >= data.len() { break; }
        let marker = data[pos]; pos += 1;
        if marker == 0xD9 { break; }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) { continue; }
        if pos + 2 > data.len() { break; }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() { break; }
        let seg = &data[pos + 2..pos + seg_len]; pos += seg_len;
        match marker {
            0xDB => {
                let mut i = 0;
                while i < seg.len() {
                    let (pq, tq) = ((seg[i] >> 4) as usize, (seg[i] & 0x0F) as usize); i += 1;
                    if tq >= 4 { break; }
                    if pq == 0 && i + 64 <= seg.len() { for k in 0..64 { qtables[tq][ZIGZAG[k]] = seg[i + k] as u16; } i += 64; }
                    else if pq == 1 && i + 128 <= seg.len() { for k in 0..64 { qtables[tq][ZIGZAG[k]] = u16::from_be_bytes([seg[i + k*2], seg[i + k*2 + 1]]); } i += 128; }
                    else { break; }
                }
            }
            0xC0 | 0xC1 | 0xC2 => {
                if seg.len() < 6 { return None; }
                height = u16::from_be_bytes([seg[1], seg[2]]) as usize;
                width = u16::from_be_bytes([seg[3], seg[4]]) as usize;
                let ncomp = seg[5] as usize;
                if width == 0 || height == 0 || width > 4096 || height > 4096 || seg.len() < 6 + ncomp * 3 { return None; }
                comps.clear();
                for c in 0..ncomp {
                    let b = 6 + c * 3;
                    comps.push(Component { id: seg[b], h_samp: ((seg[b+1] >> 4) & 0x0F).max(1) as usize, v_samp: (seg[b+1] & 0x0F).max(1) as usize, qt_id: (seg[b+2] as usize).min(3), ..Default::default() });
                }
            }
            0xC4 => {
                let mut i = 0;
                while i + 17 <= seg.len() {
                    let (tc, th) = ((seg[i] >> 4) as usize, (seg[i] & 0x0F) as usize); i += 1;
                    let mut bits = [0u8; 16]; bits.copy_from_slice(&seg[i..i+16]); i += 16;
                    let total: usize = bits.iter().map(|&b| b as usize).sum();
                    if i + total > seg.len() || th >= 4 { break; }
                    if tc == 0 { dc_tables[th].build(&bits, &seg[i..i+total]); } else { ac_tables[th].build(&bits, &seg[i..i+total]); }
                    i += total;
                }
            }
            0xDD => if seg.len() >= 2 { restart_interval = u16::from_be_bytes([seg[0], seg[1]]) as usize; },
            0xDA => {
                if comps.is_empty() || seg.is_empty() { return None; }
                for i in 0..seg[0] as usize {
                    if 1 + i * 2 + 1 >= seg.len() { break; }
                    if let Some(c) = comps.iter_mut().find(|c| c.id == seg[1 + i * 2]) {
                        c.dc_id = ((seg[2 + i * 2] >> 4) & 0x0F) as usize;
                        c.ac_id = (seg[2 + i * 2] & 0x0F) as usize;
                    }
                }
                let max_h = comps.iter().map(|c| c.h_samp).max().unwrap_or(1);
                let max_v = comps.iter().map(|c| c.v_samp).max().unwrap_or(1);
                let (mcu_w, mcu_h) = (max_h * 8, max_v * 8);
                let (mcus_x, mcus_y) = ((width + mcu_w - 1) / mcu_w, (height + mcu_h - 1) / mcu_h);
                let mut rgba = vec![255u8; width * height * 4];
                let mut br = BitReader::new(data, pos);
                let mut mcu_count = 0usize;
                for my in 0..mcus_y {
                    for mx in 0..mcus_x {
                        if restart_interval > 0 && mcu_count > 0 && mcu_count % restart_interval == 0 {
                            br.align_byte();
                            for c in &mut comps { c.dc_pred = 0; }
                            if br.pos + 1 < data.len() && data[br.pos] == 0xFF && (0xD0..=0xD7).contains(&data[br.pos + 1]) {
                                br.pos += 2; br.buf = 0; br.bits = 0;
                            }
                        }
                        mcu_count += 1;
                        let mut planes = Vec::with_capacity(comps.len());
                        for c in &mut comps {
                            let (pw, ph) = (c.h_samp * 8, c.v_samp * 8);
                            let mut plane = vec![128u8; pw * ph];
                            for vy in 0..c.v_samp {
                                for hx in 0..c.h_samp {
                                    let mut coeff = [0i32; 64];
                                    let dc_cat = dc_tables[c.dc_id].decode(&mut br)?;
                                    c.dc_pred += extend(br.read_bits(dc_cat)?, dc_cat);
                                    coeff[0] = c.dc_pred * (qtables[c.qt_id][0] as i32);
                                    let mut k = 1usize;
                                    while k < 64 {
                                        let sym = ac_tables[c.ac_id].decode(&mut br)?;
                                        if sym == 0 { break; }
                                        if sym == 0xF0 { k += 16; continue; }
                                        k += (sym >> 4) as usize;
                                        if k >= 64 { break; }
                                        let zi = ZIGZAG[k];
                                        coeff[zi] = extend(br.read_bits(sym & 0x0F)?, sym & 0x0F) * (qtables[c.qt_id][zi] as i32);
                                        k += 1;
                                    }
                                    let mut pixels = [0u8; 64]; idct_8x8(&coeff, &mut pixels);
                                    for py in 0..8 { for px in 0..8 { plane[(vy * 8 + py) * pw + (hx * 8 + px)] = pixels[py * 8 + px]; } }
                                }
                            }
                            planes.push(plane);
                        }
                        for py in 0..mcu_h {
                            let iy = my * mcu_h + py; if iy >= height { break; }
                            for px in 0..mcu_w {
                                let ix = mx * mcu_w + px; if ix >= width { break; }
                                let (r, g, b) = if comps.len() >= 3 {
                                    let yv = sample_plane(&planes[0], comps[0].h_samp, comps[0].v_samp, px, py, max_h, max_v) as f32;
                                    let cb = sample_plane(&planes[1], comps[1].h_samp, comps[1].v_samp, px, py, max_h, max_v) as f32 - 128.0;
                                    let cr = sample_plane(&planes[2], comps[2].h_samp, comps[2].v_samp, px, py, max_h, max_v) as f32 - 128.0;
                                    ((yv + 1.402 * cr).round().clamp(0.0, 255.0) as u8, (yv - 0.344136 * cb - 0.714136 * cr).round().clamp(0.0, 255.0) as u8, (yv + 1.772 * cb).round().clamp(0.0, 255.0) as u8)
                                } else {
                                    let l = sample_plane(&planes[0], comps[0].h_samp, comps[0].v_samp, px, py, max_h, max_v); (l, l, l)
                                };
                                let o = (iy * width + ix) * 4;
                                rgba[o] = r; rgba[o+1] = g; rgba[o+2] = b; rgba[o+3] = 255;
                            }
                        }
                    }
                }
                return Some(RgbaImage { width: width as u32, height: height as u32, data: rgba });
            }
            _ => {}
        }
    }
    None
}

#[inline]
fn sample_plane(plane: &[u8], hs: usize, vs: usize, px: usize, py: usize, mh: usize, mv: usize) -> u8 {
    plane[(((py * vs) / mv) * (hs * 8) + ((px * hs) / mh)).min(plane.len() - 1)]
}

/// Fast bilinear downscale to bound GPU VRAM footprint per thumbnail on LG webOS 3.5.
pub fn downscale_rgba(img: RgbaImage, max_w: u32, max_h: u32) -> RgbaImage {
    if img.width <= max_w && img.height <= max_h || max_w == 0 || max_h == 0 {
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

pub fn decode_image_rgba(data: &[u8], max_w: u32, max_h: u32) -> Option<RgbaImage> {
    let img = decode_jpeg_rgba(data)?;
    Some(downscale_rgba(img, max_w, max_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_png_2x2_rgba() {
        let mut raw = Vec::new();
        for _ in 0..2 {
            raw.push(0);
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
}
