use crate::font_atlas::{decode_atlas_alpha, find_glyph, ATLAS_H, ATLAS_W, BAKED_SIZE};
use crate::icon_atlas::{decode_icon_atlas_rgba, icon_rect, IconKind, ICON_ATLAS_H, ICON_ATLAS_W};
use crate::renderer::{DrawCmd, DrawList};
use crate::theme::{LOGICAL_HEIGHT, LOGICAL_WIDTH, Rgba};
use rusttube_core::jpeg::RgbaImage;
use std::collections::HashMap;
use std::path::Path;

pub fn render_to_rgba(dl: &DrawList, bg: Rgba, images: &HashMap<String, RgbaImage>) -> Vec<u8> {
    let (w, h) = (LOGICAL_WIDTH as usize, LOGICAL_HEIGHT as usize);
    let mut fb = vec![0u8; w * h * 4];
    for px in fb.chunks_exact_mut(4) { px.copy_from_slice(&bg); }
    let font_atlas = decode_atlas_alpha();
    let icon_atlas = decode_icon_atlas_rgba();
    for cmd in &dl.commands {
        match cmd {
            DrawCmd::RoundedRect { x, y, w: rw, h: rh, radius, fill, stroke } => draw_rounded_rect(&mut fb, w, h, *x, *y, *rw, *rh, *radius, *fill, *stroke),
            DrawCmd::GradientRect { x, y, w: rw, h: rh, radius, top, bottom } => draw_gradient_rect(&mut fb, w, h, *x, *y, *rw, *rh, *radius, *top, *bottom),
            DrawCmd::Circle { cx, cy, r, fill } => draw_rounded_rect(&mut fb, w, h, cx - r, cy - r, r * 2.0, r * 2.0, *r, *fill, None),
            DrawCmd::Icon { kind, cx, cy, size, tint } => draw_icon_sprite(&mut fb, w, h, &icon_atlas, *kind, *cx, *cy, *size, *tint),
            DrawCmd::Image { key, x, y, w: rw, h: rh, radius } => {
                if let Some(img) = images.get(key) { draw_image(&mut fb, w, h, img, *x, *y, *rw, *rh, *radius); }
                else { draw_gradient_rect(&mut fb, w, h, *x, *y, *rw, *rh, *radius, [0x2A, 0x2A, 0x30, 0xFF], [0x1A, 0x1A, 0x1E, 0xFF]); }
            }
            DrawCmd::Text { x, y, size, color, bold, text, max_width } => draw_text(&mut fb, w, h, &font_atlas, *x, *y, *size, *color, *bold, text, *max_width),
        }
    }
    fb
}

pub fn render_to_png(dl: &DrawList, bg: Rgba, images: &HashMap<String, RgbaImage>, path: &Path) -> std::io::Result<()> {
    write_png_rgba(path, LOGICAL_WIDTH as u32, LOGICAL_HEIGHT as u32, &render_to_rgba(dl, bg, images))
}

#[inline]
fn blend_px(fb: &mut [u8], idx: usize, col: Rgba, cov: f32) {
    let a = (col[3] as f32 / 255.0) * cov;
    if a <= 0.001 { return; }
    if a >= 0.999 { fb[idx] = col[0]; fb[idx+1] = col[1]; fb[idx+2] = col[2]; fb[idx+3] = 255; return; }
    let inv = 1.0 - a;
    fb[idx] = (col[0] as f32 * a + fb[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    fb[idx+1] = (col[1] as f32 * a + fb[idx+1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    fb[idx+2] = (col[2] as f32 * a + fb[idx+2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    fb[idx+3] = 255;
}

#[inline]
fn sdf_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let r = r.min(hx).min(hy).max(0.0);
    let (qx, qy) = ((px - cx).abs() - (hx - r), (py - cy).abs() - (hy - r));
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn draw_rounded_rect(fb: &mut [u8], fw: usize, fh: usize, x: f32, y: f32, rw: f32, rh: f32, radius: f32, fill: Rgba, stroke: Option<(f32, Rgba)>) {
    if rw <= 0.0 || rh <= 0.0 { return; }
    let pad = stroke.map(|(sw, _)| sw + 2.0).unwrap_or(2.0);
    let (x0, y0) = (((x - pad).floor() as isize).max(0) as usize, ((y - pad).floor() as isize).max(0) as usize);
    let (x1, y1) = (((x + rw + pad).ceil() as isize).min(fw as isize) as usize, ((y + rh + pad).ceil() as isize).min(fh as isize) as usize);
    let (cx, cy, hx, hy) = (x + rw * 0.5, y + rh * 0.5, rw * 0.5, rh * 0.5);
    for py in y0..y1 {
        let pfy = py as f32 + 0.5;
        for px in x0..x1 {
            let d = sdf_rounded_box(px as f32 + 0.5, pfy, cx, cy, hx, hy, radius);
            let idx = (py * fw + px) * 4;
            if let Some((sw, sc)) = stroke {
                let scov = (sw - d + 0.5).clamp(0.0, 1.0) * (d + sw * 0.2 + 0.5).clamp(0.0, 1.0);
                if scov > 0.001 && sc[3] > 0 { blend_px(fb, idx, sc, scov); }
            }
            if fill[3] > 0 { let cov = (0.5 - d).clamp(0.0, 1.0); if cov > 0.001 { blend_px(fb, idx, fill, cov); } }
        }
    }
}

fn draw_gradient_rect(fb: &mut [u8], fw: usize, fh: usize, x: f32, y: f32, rw: f32, rh: f32, radius: f32, top: Rgba, bottom: Rgba) {
    if rw <= 0.0 || rh <= 0.0 { return; }
    let (x0, y0) = ((x.floor() as isize).max(0) as usize, (y.floor() as isize).max(0) as usize);
    let (x1, y1) = (((x + rw).ceil() as isize).min(fw as isize) as usize, ((y + rh).ceil() as isize).min(fh as isize) as usize);
    let (cx, cy, hx, hy) = (x + rw * 0.5, y + rh * 0.5, rw * 0.5, rh * 0.5);
    for py in y0..y1 {
        let pfy = py as f32 + 0.5; let t = ((pfy - y) / rh).clamp(0.0, 1.0);
        let col = [(top[0] as f32*(1.0-t)+bottom[0] as f32*t) as u8, (top[1] as f32*(1.0-t)+bottom[1] as f32*t) as u8, (top[2] as f32*(1.0-t)+bottom[2] as f32*t) as u8, (top[3] as f32*(1.0-t)+bottom[3] as f32*t) as u8];
        for px in x0..x1 {
            let cov = if radius > 0.5 { (0.5 - sdf_rounded_box(px as f32 + 0.5, pfy, cx, cy, hx, hy, radius)).clamp(0.0, 1.0) } else { 1.0 };
            if cov > 0.001 { blend_px(fb, (py * fw + px) * 4, col, cov); }
        }
    }
}

fn draw_icon_sprite(fb: &mut [u8], fw: usize, fh: usize, atlas: &[u8], kind: IconKind, cx: f32, cy: f32, size: f32, tint: Rgba) {
    let r = icon_rect(kind); let (dh, dw) = (size, size * (r.w as f32 / r.h as f32));
    let (x, y) = (cx - dw * 0.5, cy - dh * 0.5);
    let (x0, y0) = ((x.floor() as isize).max(0) as usize, (y.floor() as isize).max(0) as usize);
    let (x1, y1) = (((x + dw).ceil() as isize).min(fw as isize) as usize, ((y + dh).ceil() as isize).min(fh as isize) as usize);
    let (aw, ah) = (ICON_ATLAS_W as usize, ICON_ATLAS_H as usize);
    for py in y0..y1 {
        let sy = (r.y as usize + (((py as f32 + 0.5 - y) / dh).clamp(0.0, 0.999) * (r.h as f32 - 1.0)).round() as usize).min(ah - 1);
        for px in x0..x1 {
            let sx = (r.x as usize + (((px as f32 + 0.5 - x) / dw).clamp(0.0, 0.999) * (r.w as f32 - 1.0)).round() as usize).min(aw - 1);
            let si = (sy * aw + sx) * 4; let a = atlas[si + 3]; if a == 0 { continue; }
            let col = if r.full_color { [atlas[si], atlas[si+1], atlas[si+2], ((a as u16 * tint[3] as u16) / 255) as u8] } else { [tint[0], tint[1], tint[2], ((a as u16 * tint[3] as u16) / 255) as u8] };
            blend_px(fb, (py * fw + px) * 4, col, 1.0);
        }
    }
}

fn draw_image(fb: &mut [u8], fw: usize, fh: usize, img: &RgbaImage, x: f32, y: f32, rw: f32, rh: f32, radius: f32) {
    if rw <= 0.0 || rh <= 0.0 || img.width == 0 || img.height == 0 { return; }
    let (x0, y0) = ((x.floor() as isize).max(0) as usize, (y.floor() as isize).max(0) as usize);
    let (x1, y1) = (((x + rw).ceil() as isize).min(fw as isize) as usize, ((y + rh).ceil() as isize).min(fh as isize) as usize);
    let (cx, cy, hx, hy) = (x + rw * 0.5, y + rh * 0.5, rw * 0.5, rh * 0.5);
    for py in y0..y1 {
        let pfy = py as f32 + 0.5; let sy = (((pfy - y) / rh).clamp(0.0, 0.9999) * img.height as f32) as usize;
        for px in x0..x1 {
            let pfx = px as f32 + 0.5;
            let cov = if radius > 0.5 { (0.5 - sdf_rounded_box(pfx, pfy, cx, cy, hx, hy, radius)).clamp(0.0, 1.0) } else { 1.0 };
            if cov <= 0.001 { continue; }
            let sx = (((pfx - x) / rw).clamp(0.0, 0.9999) * img.width as f32) as usize;
            let si = (sy * img.width as usize + sx) * 4;
            blend_px(fb, (py * fw + px) * 4, [img.data[si], img.data[si+1], img.data[si+2], img.data[si+3]], cov);
        }
    }
}

fn draw_text(fb: &mut [u8], fw: usize, fh: usize, atlas: &[u8], x: f32, y: f32, size: f32, color: Rgba, bold: bool, text: &str, max_width: Option<f32>) {
    let scale = size / BAKED_SIZE; let mut pen_x = x; let limit = max_width.map(|mw| x + mw).unwrap_or(LOGICAL_WIDTH);
    for ch in text.chars() {
        let g = match find_glyph(ch, bold) { Some(g) => g, None => { pen_x += size * 0.45; continue; } };
        let adv = (g.adv_16 as f32 / 16.0) * scale;
        if pen_x + adv > limit { break; }
        if g.w > 0 && g.h > 0 {
            let (gx, gy, gw, gh) = (pen_x + g.xoff as f32 * scale, y + g.yoff as f32 * scale, g.w as f32 * scale, g.h as f32 * scale);
            let (x0, y0) = ((gx.floor() as isize).max(0) as usize, (gy.floor() as isize).max(0) as usize);
            let (x1, y1) = (((gx + gw).ceil() as isize).min(fw as isize) as usize, ((gy + gh).ceil() as isize).min(fh as isize) as usize);
            for py in y0..y1 {
                let ty = ((py as f32 + 0.5 - gy) / gh).clamp(0.0, 0.999) * (g.h as f32 - 1.0);
                let (ay0, fy) = (g.y as usize + ty.floor() as usize, ty - ty.floor()); let ay1 = (ay0 + 1).min(ATLAS_H as usize - 1);
                for px in x0..x1 {
                    let tx = ((px as f32 + 0.5 - gx) / gw).clamp(0.0, 0.999) * (g.w as f32 - 1.0);
                    let (ax0, fx) = (g.x as usize + tx.floor() as usize, tx - tx.floor()); let ax1 = (ax0 + 1).min(ATLAS_W as usize - 1);
                    let a = ((atlas[ay0*ATLAS_W as usize+ax0] as f32*(1.0-fx) + atlas[ay0*ATLAS_W as usize+ax1] as f32*fx)*(1.0-fy) + (atlas[ay1*ATLAS_W as usize+ax0] as f32*(1.0-fx) + atlas[ay1*ATLAS_W as usize+ax1] as f32*fx)*fy) / 255.0;
                    if a > 0.01 { blend_px(fb, (py * fw + px) * 4, color, a); }
                }
            }
        }
        pen_x += adv;
    }
}

pub fn write_png_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for y in 0..height as usize { raw.push(0); let s = y * width as usize * 4; raw.extend_from_slice(&rgba[s..s + width as usize * 4]); }
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13); ihdr.extend_from_slice(&width.to_be_bytes()); ihdr.extend_from_slice(&height.to_be_bytes()); ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut out, b"IHDR", &ihdr); push_chunk(&mut out, b"IDAT", &zlib_store(&raw)); push_chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out)
}

fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01]; let mut pos = 0;
    while pos < data.len() {
        let cl = (data.len() - pos).min(65535); out.push(if pos + cl >= data.len() { 1 } else { 0 });
        let len = cl as u16; out.extend_from_slice(&len.to_le_bytes()); out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(&data[pos..pos + cl]); pos += cl;
    }
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in data { s1 = (s1 + b as u32) % 65521; s2 = (s2 + s1) % 65521; }
    out.extend_from_slice(&((s2 << 16) | s1).to_be_bytes()); out
}

fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes()); out.extend_from_slice(tag); out.extend_from_slice(data);
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in tag.iter().chain(data.iter()) { crc ^= b as u32; for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }; } }
    out.extend_from_slice(&(!crc).to_be_bytes());
}
