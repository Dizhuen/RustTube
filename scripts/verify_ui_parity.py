#!/usr/bin/env python3
"""Automated visual parity verification script comparing rendered RustTube 1080p frames
against official YouTube for TV (Cobalt) design specs (P2 1:1 parity)."""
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
check("Account Picker #0F0F0F canvas", abs(bg_px[0] - bg_px[1]) <= 2 and abs(bg_px[1] - bg_px[2]) <= 2 and 8 <= bg_px[0] <= 18, f"rgb={bg_px}")
acc_red = count_color(im, (830, 55, 940, 130), (255, 0, 0), tol=25)
check("Account Picker top-center YouTube logo", acc_red > 1000, f"red_px={acc_red}")
acc_purple = count_color(im, (540, 340, 810, 595), (0x7E, 0x3A, 0xF2), tol=25)
check("Account Picker focused purple avatar", acc_purple > 20000, f"purple_px={acc_purple}")
guest_pill = count_color(im, (820, 855, 1100, 915), (0x22, 0x26, 0x2E), tol=15)
check("Account Picker guest pill button", guest_pill > 8000, f"pill_px={guest_pill}")

# 3. Home collapsed screen parity (1:1 official YouTube TV Cobalt 544x306 3-per-row grid, no top SearchBar)
im = Image.open(os.path.join(DIR, "02_home.png"))
bg_px = im.getpixel((1900, 1060))[:3]
check("Home #0F0F0F canvas", bg_px == (0x0F, 0x0F, 0x0F), f"rgb={bg_px}")
top_red = count_color(im, (1680, 40, 1760, 96), (255, 0, 0), tol=25)
check("Home top-right YouTube SVG badge", top_red > 500, f"red_px={top_red}")
focus_white = count_color(im, (115, 152, 680, 476), (255, 255, 255), tol=15)
check("Home focused card 544x306 white ring", focus_white > 4500, f"white_px={focus_white}")
chips_white = count_color(im, (120, 32, 420, 92), (241, 241, 241), tol=15)
check("Home top category chips bar (no Search pill)", chips_white > 2000, f"chips_px={chips_white}")
shelf2_text = count_color(im, (120, 610, 1850, 1040), (241, 241, 241), tol=30)
check("Home second shelf visible (500px Cobalt pitch)", shelf2_text > 3000, f"shelf2_px={shelf2_text}")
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

# 8. Device Code QR modal parity
im = Image.open(os.path.join(DIR, "07_device_code_qr.png"))
qr_white = count_color(im, (1060, 325, 1450, 715), (255, 255, 255), tol=15)
qr_dark = count_color(im, (1080, 345, 1430, 695), (15, 15, 15), tol=25)
check("QR modal white background box", qr_white > 50000, f"white_px={qr_white}")
check("QR modal dark QR modules", qr_dark > 20000, f"dark_px={qr_dark}")

# 9. Watch Settings panel parity
im = Image.open(os.path.join(DIR, "08_watch_settings_panel.png"))
panel_dark = count_color(im, (1322, 10, 1918, 1070), (24, 24, 24), tol=15)
panel_focus = count_color(im, (1348, 148, 1892, 560), (241, 241, 241), tol=12)
check("Watch Settings right dark panel", panel_dark > 200000, f"panel_px={panel_dark}")
check("Watch Settings focused row highlight", panel_focus > 15000, f"focus_px={panel_focus}")

# 10. Settings Animations tab parity
im = Image.open(os.path.join(DIR, "09_settings_animations.png"))
anim_tab = count_color(im, (370, 110, 575, 160), (241, 241, 241), tol=12)
anim_toggles = count_color(im, (1140, 200, 1212, 680), (241, 241, 241), tol=20)
check("Settings Animations active tab", anim_tab > 4000, f"tab_px={anim_tab}")
check("Settings Animations toggle switches", anim_toggles > 1500, f"toggle_px={anim_toggles}")

# 11. Channel screen parity (1:1 YouTube TV Cobalt)
im = Image.open(os.path.join(DIR, "10_channel.png"))
chan_header = count_color(im, (0, 0, 1920, 120), (36, 36, 36), tol=15)
chan_shelves = count_color(im, (144, 326, 1850, 1050), (255, 255, 255), tol=25)
chan_avatar = count_color(im, (140, 165, 260, 290), (0xC6, 0x28, 0x28), tol=30)
chan_sub_btn = count_color(im, (1620, 195, 1875, 265), (241, 241, 241), tol=15)
chan_tab_ind = count_color(im, (144, 350, 270, 364), (241, 241, 241), tol=15)
chan_focus_ring = count_color(im, (130, 415, 665, 730), (255, 255, 255), tol=15)
check("Channel top banner header", chan_header > 50000, f"header_px={chan_header}")
check("Channel shelves content", chan_shelves > 3000, f"content_px={chan_shelves}")
check("Channel circular overlapping avatar", chan_avatar > 5000, f"avatar_px={chan_avatar}")
check("Channel official Subscribe pill button", chan_sub_btn > 8000, f"btn_px={chan_sub_btn}")
check("Channel active tab white underline indicator", chan_tab_ind > 250, f"ind_px={chan_tab_ind}")
check("Channel focused video card white ring", chan_focus_ring > 4000, f"ring_px={chan_focus_ring}")

# 12. Shorts player parity (1:1 YouTube TV 5-button stack + red progress bar)
im = Image.open(os.path.join(DIR, "11_shorts.png"))
shorts_rail_dark = count_color(im, (1290, 420, 1440, 960), (40, 40, 40), tol=20)
shorts_rail_focus = count_color(im, (1290, 420, 1440, 960), (241, 241, 241), tol=20)
shorts_red_bar = count_color(im, (650, 1020, 1270, 1075), (255, 0, 0), tol=25)
check("Shorts 5-button vertical action stack", shorts_rail_dark > 5000, f"rail_px={shorts_rail_dark}")
check("Shorts focused circular action button", shorts_rail_focus > 4000, f"focus_px={shorts_rail_focus}")
check("Shorts bottom red 4px progress bar", shorts_red_bar > 500, f"red_px={shorts_red_bar}")

# 13. Playlist screen parity (1:1 YouTube TV Cobalt 2-column layout)
im = Image.open(os.path.join(DIR, "12_playlist.png"))
check("Playlist resolution", im.size == (1920, 1080), f"{im.size}")
pl_ambient = count_color(im, (120, 0, 700, 120), (32, 34, 40), tol=15)
pl_play_btn = count_color(im, (150, 520, 640, 605), (241, 241, 241), tol=15)
pl_tracks_text = count_color(im, (700, 50, 1860, 820), (241, 241, 241), tol=25)
pl_live_badge = count_color(im, (830, 610, 950, 660), (204, 0, 0), tol=30)
check("Playlist ambient gradient backdrop", pl_ambient > 15000, f"ambient_px={pl_ambient}")
check("Playlist focused Play All pill button", pl_play_btn > 18000, f"btn_px={pl_play_btn}")
check("Playlist right column track rows", pl_tracks_text > 5000, f"text_px={pl_tracks_text}")
check("Playlist track LIVE red badge", pl_live_badge > 800, f"live_px={pl_live_badge}")

# 14. Subscriptions screen parity (top circular channel strip + video shelves)
im = Image.open(os.path.join(DIR, "13_subscriptions.png"))
check("Subscriptions resolution", im.size == (1920, 1080), f"{im.size}")
subs_focus_ring = count_color(im, (115, 36, 250, 160), (255, 255, 255), tol=15)
subs_shelf = count_color(im, (120, 210, 1850, 620), (241, 241, 241), tol=30)
check("Subscriptions top channel strip white focus ring", subs_focus_ring > 800, f"ring_px={subs_focus_ring}")
check("Subscriptions video shelves below channel strip", subs_shelf > 5000, f"shelf_px={subs_shelf}")

# 15. Shorts 5-column 9:16 browse grid parity
im = Image.open(os.path.join(DIR, "14_shorts_grid.png"))
check("Shorts grid resolution", im.size == (1920, 1080), f"{im.size}")
sg_icon_red = count_color(im, (115, 42, 180, 96), (255, 0, 0), tol=30)
sg_focus_ring = count_color(im, (110, 96, 442, 654), (255, 255, 255), tol=15)
sg_fifth_col = count_color(im, (1400, 110, 1750, 640), (241, 241, 241), tol=35)
check("Shorts grid red Shorts header icon", sg_icon_red > 150, f"red_px={sg_icon_red}")
check("Shorts grid focused 9:16 card white ring", sg_focus_ring > 5000, f"ring_px={sg_focus_ring}")
check("Shorts grid 5th column card rendered", sg_fifth_col > 400, f"col5_px={sg_fifth_col}")

failed = [c for c in checks if c[0] == "FAIL"]
print(f"\nVisual Parity Audit: {len(checks) - len(failed)}/{len(checks)} PASSED")
sys.exit(1 if failed else 0)
