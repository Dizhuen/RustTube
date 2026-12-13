#!/usr/bin/env python3
import os, re
import cairo

ICONS = [
    ("youtube_badge", 28.57, 20.0, [
        ("M27.9727 3.12324C27.6435 1.89323 26.6768 0.926623 25.4468 0.597366C23.2197 0 14.285 0 14.285 0C14.285 0 5.35042 0 3.12323 0.597366C1.89323 0.926623 0.926623 1.89323 0.597366 3.12324C0 5.35042 0 10 0 10C0 10 0 14.6496 0.597366 16.8768C0.926623 18.1068 1.89323 19.0734 3.12323 19.4026C5.35042 20 14.285 20 14.285 20C14.285 20 23.2197 20 25.4468 19.4026C26.6768 19.0734 27.6435 18.1068 27.9727 16.8768C28.5701 14.6496 28.5701 10 28.5701 10C28.5701 10 28.5677 5.35042 27.9727 3.12324Z", (1.0, 0.0, 0.0, 1.0), False),
        ("M11.4253 14.2854L18.8477 10.0004L11.4253 5.71533V14.2854Z", (1.0, 1.0, 1.0, 1.0), False),
    ]),
    ("user", 24.0, 24.0, [("M12 2C6.48 2 2 6.48 2 12C2 17.52 6.48 22 12 22C17.52 22 22 17.52 22 12C22 6.48 17.52 2 12 2ZM12 5C13.66 5 15 6.34 15 8C15 9.66 13.66 11 12 11C10.34 11 9 9.66 9 8C9 6.34 10.34 5 12 5ZM12 19.2C9.5 19.2 7.29 17.92 6 15.98C6.03 13.99 10 12.9 12 12.9C13.99 12.9 17.97 13.99 18 15.98C16.71 17.92 14.5 19.2 12 19.2Z", (1.0, 1.0, 1.0, 1.0), True)]),
    ("search", 24.0, 24.0, [("M15.5 14H14.71L14.43 13.73C15.41 12.59 16 11.11 16 9.5C16 5.91 13.09 3 9.5 3C5.91 3 3 5.91 3 9.5C3 13.09 5.91 16 9.5 16C11.11 16 12.59 15.41 13.73 14.43L14 14.71V15.5L19 20.49L20.49 19L15.5 14ZM9.5 14C7.01 14 5 11.99 5 9.5C5 7.01 7.01 5 9.5 5C11.99 5 14 7.01 14 9.5C14 11.99 11.99 14 9.5 14Z", (1.0, 1.0, 1.0, 1.0), True)]),
    ("home", 24.0, 24.0, [("M4 21V10.08L12 3.12L20 10.08V21H14V15H10V21H4Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("shorts", 24.0, 24.0, [("M17.77 10.32L16.57 9.82L18 9.06C19.84 8.1 20.53 5.83 19.56 4.0C18.59 2.17 16.32 1.47 14.49 2.44L6 6.94C4.71 7.62 3.93 8.98 4 10.43C4.07 11.85 4.93 13.1 6.22 13.68L7.42 14.18L6 14.93C4.17 15.9 3.47 18.17 4.44 20.0C5.41 21.83 7.68 22.53 9.51 21.56L18.01 17.06C19.3 16.38 20.07 15.02 20 13.57C19.93 12.15 19.06 10.89 17.77 10.32ZM10 14.65V9.35L15 12L10 14.65Z", (1.0, 1.0, 1.0, 1.0), True)]),
    ("subscriptions", 24.0, 24.0, [
        ("M20 7H4V6H20V7ZM22 9V21H2V9H22ZM15 15L10 12V18L15 15ZM17 3H7V4H17V3Z", (1.0, 1.0, 1.0, 1.0), True),
    ]),
    ("library", 24.0, 24.0, [
        # Official YouTube TV Bookmark / Library icon
        ("M17 3H7C5.9 3 5 3.9 5 5V21L12 18L19 21V5C19 3.9 18.1 3 17 3Z", (1.0, 1.0, 1.0, 1.0), False),
    ]),
    ("gaming", 24.0, 24.0, [
        # Official YouTube TV Gaming controller icon
        ("M21 6H3C1.9 6 1 6.9 1 8V16C1 17.1 1.9 18 3 18H21C22.1 18 23 17.1 23 16V8C23 6.9 22.1 6 21 6ZM11 13H8V16H6V13H3V11H6V8H8V11H11V13ZM15.5 15C14.67 15 14 14.33 14 13.5C14 12.67 14.67 12 15.5 12C16.33 12 17 12.67 17 13.5C17 14.33 16.33 15 15.5 15ZM19.5 12C18.67 12 18 11.33 18 10.5C18 9.67 18.67 9 19.5 9C20.33 9 21 9.67 21 10.5C21 11.33 20.33 12 19.5 12Z", (1.0, 1.0, 1.0, 1.0), True),
    ]),
    ("music", 24.0, 24.0, [
        # Official YouTube TV Music disc icon
        ("M12 2C6.48 2 2 6.48 2 12C2 17.52 6.48 22 12 22C17.52 22 22 17.52 22 12C22 6.48 17.52 2 12 2ZM12 19C8.13 19 5 15.87 5 12C5 8.13 8.13 5 12 5C15.87 5 19 8.13 19 12C19 15.87 15.87 19 12 19ZM10 15.5L16 12L10 8.5V15.5Z", (1.0, 1.0, 1.0, 1.0), True),
    ]),
    ("sports", 24.0, 24.0, [
        # Official YouTube TV Sports trophy icon
        ("M19 5H17V3H7V5H5C3.9 5 3 5.9 3 7V8C3 10.55 4.92 12.63 7.39 12.94C8.02 14.44 9.37 15.57 11 15.9V19H7V21H17V19H13V15.9C14.63 15.57 15.98 14.44 16.61 12.94C19.08 12.63 21 10.55 21 8V7C21 5.9 20.1 5 19 5ZM5 8V7H7V10.82C5.84 10.4 5 9.3 5 8ZM19 8C19 9.3 18.16 10.4 17 10.82V7H19V8Z", (1.0, 1.0, 1.0, 1.0), True),
    ]),
    ("settings", 24.0, 24.0, [
        ("M19.14 12.94C19.18 12.64 19.2 12.33 19.2 12C19.2 11.68 19.18 11.36 19.13 11.06L21.16 9.48C21.34 9.34 21.39 9.07 21.28 8.87L19.36 5.55C19.24 5.33 18.99 5.26 18.77 5.33L16.38 6.29C15.88 5.91 15.35 5.59 14.76 5.35L14.4 2.81C14.36 2.57 14.16 2.4 13.92 2.4H10.08C9.84 2.4 9.65 2.57 9.61 2.81L9.25 5.35C8.66 5.59 8.12 5.92 7.63 6.29L5.24 5.33C5.02 5.25 4.77 5.33 4.65 5.55L2.74 8.87C2.62 9.08 2.66 9.34 2.86 9.48L4.89 11.06C4.84 11.36 4.8 11.69 4.8 12C4.8 12.31 4.82 12.64 4.87 12.94L2.84 14.52C2.66 14.66 2.61 14.93 2.72 15.13L4.64 18.45C4.76 18.67 5.01 18.74 5.23 18.67L7.62 17.71C8.12 18.09 8.65 18.41 9.24 18.65L9.6 21.19C9.65 21.43 9.84 21.6 10.08 21.6H13.92C14.16 21.6 14.36 21.43 14.39 21.19L14.75 18.65C15.34 18.41 15.88 18.09 16.37 17.71L18.76 18.67C18.98 18.75 19.23 18.67 19.35 18.45L21.27 15.13C21.39 14.91 21.34 14.66 21.15 14.52L19.14 12.94ZM12 15.6C10.02 15.6 8.4 13.98 8.4 12C8.4 10.02 10.02 8.4 12 8.4C13.98 8.4 15.6 10.02 15.6 12C15.6 13.98 13.98 15.6 12 15.6Z", (1.0, 1.0, 1.0, 1.0), True),
    ]),
    ("plus", 24.0, 24.0, [
        ("M19 13H13V19H11V13H5V11H11V5H13V11H19V13Z", (1.0, 1.0, 1.0, 1.0), False),
    ]),
    ("play", 24.0, 24.0, [("M8 5V19L19 12L8 5Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("pause", 24.0, 24.0, [("M6 19H10V5H6V19ZM14 5V19H18V5H14Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("prev", 24.0, 24.0, [("M6 6H8V18H6V6ZM9.5 12L18 18V6L9.5 12Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("next", 24.0, 24.0, [("M6 18L14.5 12L6 6V18ZM16 6V18H18V6H16Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("subtitles", 24.0, 24.0, [("M19 4H5C3.89 4 3 4.9 3 6V18C3 19.1 3.89 20 5 20H19C20.1 20 21 19.1 21 18V6C21 4.9 20.1 4 19 4ZM11 11H9.5V10.5H7.5V13.5H9.5V13H11V14C11 14.55 10.55 15 10 15H7C6.45 15 6 14.55 6 14V10C6 9.45 6.45 9 7 9H10C10.55 9 11 9.45 11 10V11ZM18 11H16.5V10.5H14.5V13.5H16.5V13H18V14C18 14.55 17.55 15 17 15H14C13.45 15 13 14.55 13 14V10C13 9.45 13.45 9 14 9H17C17.55 9 18 9.45 18 10V11Z", (1.0, 1.0, 1.0, 1.0), True)]),
    ("thumb_up", 24.0, 24.0, [("M1 21H5V9H1V21ZM23 10C23 8.9 22.1 8 21 8H14.69L15.64 3.43L15.67 3.11C15.67 2.7 15.5 2.32 15.23 2.05L14.17 1L7.59 7.59C7.22 7.95 7 8.45 7 9V19C7 20.1 7.9 21 9 21H18C18.83 21 19.54 20.5 19.84 19.78L22.86 12.73C22.95 12.5 23 12.26 23 12V10Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("thumb_down", 24.0, 24.0, [("M15 3H6C5.17 3 4.46 3.5 4.16 4.22L1.14 11.27C1.05 11.5 1 11.74 1 12V14C1 15.1 1.9 16 3 16H9.31L8.36 20.57L8.33 20.89C8.33 21.3 8.5 21.68 8.77 21.95L9.83 23L16.42 16.41C16.78 16.05 17 15.55 17 15V5C17 3.9 16.1 3 15 3ZM19 3V15H23V3H19Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("shield", 24.0, 24.0, [("M12 1L3 5V11C3 16.55 6.84 21.74 12 23C17.16 21.74 21 16.55 21 11V5L12 1ZM10 17L6 13L7.41 11.59L10 14.17L16.59 7.58L18 9L10 17Z", (1.0, 1.0, 1.0, 1.0), True)]),
    ("playlist", 24.0, 24.0, [("M3 10H14V12H3V10ZM3 6H14V8H3V6ZM3 14H10V16H3V14ZM16 13V21L22 17L16 13Z", (1.0, 1.0, 1.0, 1.0), False)]),
    ("backspace", 24.0, 24.0, [("M22 3H7C6.31 3 5.77 3.35 5.41 3.88L0 12L5.41 20.11C5.77 20.64 6.31 21 7 21H22C23.1 21 24 20.1 24 19V5C24 3.9 23.1 3 22 3ZM19 15.59L17.59 17L14 13.41L10.41 17L9 15.59L12.59 12L9 8.41L10.41 7L14 10.59L17.59 7L19 8.41L15.41 12L19 15.59Z", (1.0, 1.0, 1.0, 1.0), True)]),
    ("globe", 24.0, 24.0, [("M11.99 2C6.47 2 2 6.48 2 12C2 17.52 6.47 22 11.99 22C17.52 22 22 17.52 22 12C22 6.48 17.52 2 11.99 2ZM18.92 8H15.97C15.65 6.75 15.19 5.55 14.59 4.44C16.43 5.07 17.96 6.35 18.92 8ZM12 4.04C12.83 5.24 13.48 6.57 13.91 8H10.09C10.52 6.57 11.17 5.24 12 4.04ZM4.26 14C4.1 13.36 4 12.69 4 12C4 11.31 4.1 10.64 4.26 10H7.64C7.56 10.66 7.5 11.32 7.5 12C7.5 12.68 7.56 13.34 7.64 14H4.26ZM5.08 16H8.03C8.35 17.25 8.81 18.45 9.41 19.56C7.57 18.93 6.04 17.66 5.08 16ZM8.03 8H5.08C6.04 6.34 7.57 5.07 9.41 4.44C8.81 5.55 8.35 6.75 8.03 8ZM12 19.96C11.17 18.76 10.52 17.43 10.09 16H13.91C13.48 17.43 12.83 18.76 12 19.96ZM14.34 14H9.66C9.57 13.34 9.5 12.68 9.5 12C9.5 11.32 9.57 10.65 9.66 10H14.34C14.43 10.65 14.5 11.32 14.5 12C14.5 12.68 14.43 13.34 14.34 14ZM14.59 19.56C15.19 18.45 15.65 17.25 15.97 16H18.92C17.96 17.65 16.43 18.93 14.59 19.56ZM16.36 14C16.44 13.34 16.5 12.68 16.5 12C16.5 11.32 16.44 10.66 16.36 10H19.74C19.9 10.64 20 11.31 20 12C20 12.69 19.9 13.36 19.74 14H16.36Z", (1.0, 1.0, 1.0, 1.0), True)]),
]

TOKEN_RE = re.compile(r"[MmLlHhVvCcZz]|[-+]?(?:\d*\.\d+|\d+)(?:[eE][-+]?\d+)?")

def draw_svg_path(ctx, d):
    tokens = TOKEN_RE.findall(d)
    i = 0; cx = cy = sx = sy = 0.0; cmd = None
    while i < len(tokens):
        t = tokens[i]
        if t.isalpha(): cmd = t; i += 1
        if cmd in ("M", "m"):
            x, y = float(tokens[i]), float(tokens[i+1]); i += 2
            if cmd == "m": x += cx; y += cy
            ctx.move_to(x, y); cx = sx = x; cy = sy = y
            cmd = "L" if cmd == "M" else "l"
        elif cmd in ("L", "l"):
            x, y = float(tokens[i]), float(tokens[i+1]); i += 2
            if cmd == "l": x += cx; y += cy
            ctx.line_to(x, y); cx, cy = x, y
        elif cmd in ("H", "h"):
            x = float(tokens[i]); i += 1
            if cmd == "h": x += cx
            ctx.line_to(x, cy); cx = x
        elif cmd in ("V", "v"):
            y = float(tokens[i]); i += 1
            if cmd == "v": y += cy
            ctx.line_to(cx, y); cy = y
        elif cmd in ("C", "c"):
            x1, y1, x2, y2, x, y = [float(tokens[i+k]) for k in range(6)]; i += 6
            if cmd == "c": x1 += cx; y1 += cy; x2 += cx; y2 += cy; x += cx; y += cy
            ctx.curve_to(x1, y1, x2, y2, x, y); cx, cy = x, y
        elif cmd in ("Z", "z"):
            ctx.close_path(); cx, cy = sx, sy; cmd = None

ATLAS_W, ATLAS_H = 512, 320
surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, ATLAS_W, ATLAS_H)
ctx = cairo.Context(surf)
ctx.set_antialias(cairo.ANTIALIAS_BEST)
entries = []
x, y, row_h = 4, 4, 0
for name, vw, vh, paths in ICONS:
    tw, th = (128, 90) if name == "youtube_badge" else (56, 56)
    if x + tw + 4 > ATLAS_W: x = 4; y += row_h + 4; row_h = 0
    ctx.save(); ctx.translate(x, y)
    scale = min(tw / vw, th / vh)
    ctx.translate((tw - vw * scale) * 0.5, (th - vh * scale) * 0.5)
    ctx.scale(scale, scale)
    for d, (r, g, b, a), evenodd in paths:
        ctx.new_path(); draw_svg_path(ctx, d)
        ctx.set_fill_rule(cairo.FILL_RULE_EVEN_ODD if evenodd else cairo.FILL_RULE_WINDING)
        ctx.set_source_rgba(r, g, b, a); ctx.fill()
    ctx.restore()
    entries.append((name, x, y, tw, th, name == "youtube_badge"))
    x += tw + 4; row_h = max(row_h, th)

buf = bytes(surf.get_data())
rgba = bytearray(ATLAS_W * ATLAS_H * 4)
for i in range(0, len(buf), 4):
    b, g, r, a = buf[i], buf[i+1], buf[i+2], buf[i+3]
    if 0 < a < 255:
        r = min(255, int(r * 255 / a)); g = min(255, int(g * 255 / a)); b = min(255, int(b * 255 / a))
    rgba[i], rgba[i+1], rgba[i+2], rgba[i+3] = r, g, b, a

rle = bytearray()
i, n = 0, len(rgba)
while i < n:
    px = rgba[i:i+4]; run = 1
    while i + run * 4 < n and rgba[i+run*4:i+run*4+4] == px and run < 255: run += 1
    rle.append(run); rle.extend(px); i += run * 4

with open("crates/rusttube-ui/src/icon_atlas.rs", "w", encoding="utf-8") as f:
    f.write(f"pub const ICON_ATLAS_W: u32 = {ATLAS_W};\npub const ICON_ATLAS_H: u32 = {ATLAS_H};\n")
    f.write("#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum IconKind {\n")
    for name, *_ in entries:
        f.write("    " + "".join(p.capitalize() for p in name.split("_")) + ",\n")
    f.write("}\n#[derive(Debug, Clone, Copy)]\npub struct IconRect { pub x: u16, pub y: u16, pub w: u16, pub h: u16, pub full_color: bool }\n")
    f.write("pub fn icon_rect(kind: IconKind) -> IconRect {\n    match kind {\n")
    for name, ix, iy, iw, ih, fc in entries:
        p = "".join(s.capitalize() for s in name.split("_"))
        f.write(f"        IconKind::{p} => IconRect {{ x: {ix}, y: {iy}, w: {iw}, h: {ih}, full_color: {'true' if fc else 'false'} }},\n")
    f.write("    }\n}\n")
    f.write("pub fn decode_icon_atlas_rgba() -> Vec<u8> { let mut out = Vec::with_capacity((ICON_ATLAS_W * ICON_ATLAS_H * 4) as usize); let mut i = 0; while i + 4 < ICON_ATLAS_RLE.len() { let c = ICON_ATLAS_RLE[i] as usize; let px = [ICON_ATLAS_RLE[i+1], ICON_ATLAS_RLE[i+2], ICON_ATLAS_RLE[i+3], ICON_ATLAS_RLE[i+4]]; for _ in 0..c { out.extend_from_slice(&px); } i += 5; } out }\n")
    f.write("static ICON_ATLAS_RLE: &[u8] = &[\n")
    for idx in range(0, len(rle), 25):
        f.write("    " + ",".join(str(b) for b in rle[idx:idx+25]) + ",\n")
    f.write("];\n")
