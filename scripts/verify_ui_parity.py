#!/usr/bin/env python3
"""Automated visual parity verification script comparing rendered RustTube 1080p frames
against official YouTube for TV (Cobalt) design specs (v0.6.0)."""
import os, sys
from PIL import Image

DIR = sys.argv[1] if len(sys.argv) > 1 else "artifacts_check/screens"

def count_color(img, box, target, tol=18):
    crop = img.crop(box)
    tr, tg, tb = target
    hits = 0
    for r, g, b, *_ in crop.getdata():
        if abs(r - tr) <= tol and abs(g - tg) <= tol and abs(b - tb) <= tol:
            hits += 1
    return hits

checks = []
def check(name, cond, detail):
    status = "PASS" if cond else "FAIL"
    checks.append((status, name, detail))
    print(f"[{status}] {name}: {detail}")

# 1. Splash screen parity
im = Image.open(os.path.join(DIR, "01_splash.png"))
check("Splash resolution", im.size == (1920, 1080), f"{im.size}")
bg_px = im.getpixel((20, 20))[:3]
check("Splash dark #0F0F0F background", bg_px == (0x0F, 0x0F, 0x0F), f"rgb={bg_px}")
red_logo = count_color(im, (650, 450, 950, 620), (255, 0, 0), tol=20)
white_word = count_color(im, (850, 470, 1300, 600), (255, 255, 255), tol=25)
check("Splash YouTube red SVG badge", red_logo > 6000, f"red_px={red_logo}")
check("Splash YouTube bold wordmark", white_word > 4000, f"white_px={white_word}")

# 2. Account Picker screen parity (1:1 official YouTube TV)
im = Image.open(os.path.join(DIR, "02_account_picker.png"))
bg_px = im.getpixel((1900, 20))[:3]
check("Account Picker #0F0F0F canvas", bg_px == (0x0F, 0x0F, 0x0F), f"rgb={bg_px}")
acc_red = count_color(im, (830, 55, 940, 130), (255, 0, 0), tol=25)
check("Account Picker top-center YouTube logo", acc_red > 1000, f"red_px={acc_red}")
acc_purple = count_color(im, (540, 340, 810, 595), (0x7E, 0x3A, 0xF2), tol=25)
check("Account Picker focused purple avatar", acc_purple > 20000, f"purple_px={acc_purple}")
guest_pill = count_color(im, (820, 855, 1100, 915), (0x22, 0x26, 0x2E), tol=15)
check("Account Picker guest pill button", guest_pill > 8000, f"pill_px={guest_pill}")

# 3. Home collapsed screen parity (1:1 official YouTube TV)
im = Image.open(os.path.join(DIR, "02_home.png"))
bg_px = im.getpixel((1900, 1060))[:3]
check("Home #0F0F0F canvas", bg_px == (0x0F, 0x0F, 0x0F), f"rgb={bg_px}")
top_red = count_color(im, (1680, 40, 1760, 96), (255, 0, 0), tol=25)
check("Home top-right YouTube SVG badge", top_red > 500, f"red_px={top_red}")
focus_white = count_color(im, (115, 165, 675, 485), (255, 255, 255), tol=15)
check("Home focused card 4.5px white ring", focus_white > 4000, f"white_px={focus_white}")
search_pill = count_color(im, (124, 40, 684, 96), (0x22, 0x26, 0x2E), tol=12)
check("Home top Search pill", search_pill > 20000, f"pill_px={search_pill}")
sidebar_icons = count_color(im, (20, 120, 76, 660), (180, 180, 180), tol=90)
check("Home left collapsed sidebar SVG icons", sidebar_icons > 900, f"icon_px={sidebar_icons}")

# 4. Expanded sidebar parity (1:1 official YouTube TV)
im = Image.open(os.path.join(DIR, "03_sidebar_expanded.png"))
active_pill = count_color(im, (20, 192, 320, 246), (241, 241, 241), tol=10)
check("Expanded sidebar active Home pill", active_pill > 10000, f"pill_px={active_pill}")

# 5. Search keyboard parity
im = Image.open(os.path.join(DIR, "04_search.png"))
kb_focus = count_color(im, (130, 145, 220, 225), (241, 241, 241), tol=10)
check("Search TV keyboard focused key", kb_focus > 3000, f"key_px={kb_focus}")

# 6. Watch Player OSD + SponsorBlock parity
im = Image.open(os.path.join(DIR, "05_watch_osd.png"))
sb_green = count_color(im, (80, 695, 1840, 725), (0, 212, 0), tol=25)
yt_red_bar = count_color(im, (80, 695, 1840, 725), (255, 0, 0), tol=25)
check("Watch seekbar YouTube red progress", yt_red_bar > 1500, f"red_px={yt_red_bar}")
check("Watch seekbar SponsorBlock green segment", sb_green > 800, f"green_px={sb_green}")

# 7. Settings parity
im = Image.open(os.path.join(DIR, "06_settings.png"))
set_focus = count_color(im, (156, 256, 1236, 344), (241, 241, 241), tol=10)
check("Settings focused row highlight", set_focus > 60000, f"row_px={set_focus}")

failed = [c for c in checks if c[0] == "FAIL"]
print(f"\nVisual Parity Audit: {len(checks) - len(failed)}/{len(checks)} PASSED")
sys.exit(1 if failed else 0)
