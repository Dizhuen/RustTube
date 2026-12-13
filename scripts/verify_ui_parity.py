#!/usr/bin/env python3
import os, sys
from PIL import Image

DIR = sys.argv[1] if len(sys.argv) > 1 else "artifacts_check/screens"

def count_color(img, box, target, tol=18):
    crop = img.crop(box)
    tr, tg, tb = target
    return sum(1 for r, g, b, *_ in crop.getdata() if abs(r - tr) <= tol and abs(g - tg) <= tol and abs(b - tb) <= tol)

checks = []
def check(name, cond, detail):
    status = "PASS" if cond else "FAIL"
    checks.append((status, name, detail))
    print(f"[{status}] {name}: {detail}")

im = Image.open(os.path.join(DIR, "01_splash.png"))
check("Splash resolution", im.size == (1920, 1080), f"{im.size}")
check("Splash dark #181818 background", im.getpixel((20, 20))[:3] == (0x18, 0x18, 0x18), f"{im.getpixel((20, 20))[:3]}")
check("Splash YouTube red SVG badge", count_color(im, (650, 450, 950, 620), (255, 0, 0), 20) > 6000, "ok")
check("Splash YouTube bold wordmark", count_color(im, (850, 470, 1300, 600), (255, 255, 255), 25) > 4000, "ok")

im = Image.open(os.path.join(DIR, "02_home.png"))
check("Home #0F0F0F canvas", im.getpixel((1900, 1060))[:3] == (0x0F, 0x0F, 0x0F), f"{im.getpixel((1900, 1060))[:3]}")
check("Home top-right YouTube SVG badge", count_color(im, (1680, 30, 1760, 80), (255, 0, 0), 25) > 500, "ok")
check("Home focused card 4px white ring", count_color(im, (125, 215, 645, 515), (255, 255, 255), 15) > 4000, "ok")
check("Home active category chip pill", count_color(im, (130, 100, 230, 150), (241, 241, 241), 10) > 2500, "ok")
check("Home left sidebar SVG icons", count_color(im, (20, 140, 84, 590), (241, 241, 241), 85) > 1200, "ok")

im = Image.open(os.path.join(DIR, "03_sidebar_expanded.png"))
check("Expanded sidebar active Home pill", count_color(im, (18, 214, 306, 270), (241, 241, 241), 10) > 10000, "ok")

im = Image.open(os.path.join(DIR, "04_search.png"))
check("Search TV keyboard focused key", count_color(im, (150, 155, 230, 235), (241, 241, 241), 10) > 3500, "ok")

im = Image.open(os.path.join(DIR, "05_watch_osd.png"))
check("Watch seekbar YouTube red progress", count_color(im, (72, 875, 1848, 900), (255, 0, 0), 25) > 1500, "ok")
check("Watch seekbar SponsorBlock green segment", count_color(im, (72, 875, 1848, 900), (0, 212, 0), 25) > 800, "ok")

im = Image.open(os.path.join(DIR, "06_settings.png"))
check("Settings focused row highlight", count_color(im, (168, 256, 1248, 344), (241, 241, 241), 10) > 60000, "ok")

failed = [c for c in checks if c[0] == "FAIL"]
print(f"\nVisual Parity Audit: {len(checks) - len(failed)}/{len(checks)} PASSED")
sys.exit(1 if failed else 0)
