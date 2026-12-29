"""Draws the wide pattern behind each game on the Play page: assets/look/*-hero.jpg. No game art is used.
    python make_patterns.py"""
import math
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter
HERE = Path(__file__).resolve().parent
OUT = HERE / "look"
W, H = 1400, 420
GROUND = (20, 23, 26)

def fade(im, stops, down=False):
    n = im.height if down else im.width
    line = Image.new("L", (1, n) if down else (n, 1))
    for i in range(n):
        f = i / (n - 1)
        for (a, x), (b, y) in zip(stops, stops[1:]):
            if a <= f <= b:
                line.putpixel((0, i) if down else (i, 0), round(255 * (x + (y - x) * (f - a) / (b - a))))
                break
    return Image.composite(Image.new("RGB", im.size, GROUND), im, line.resize(im.size))

def finish(im, name):
    im = fade(im, [(0, .97), (.22, .9), (.5, .42), (.75, .05), (1, 0)])
    im = fade(im, [(0, 0), (.6, 0), (1, .6)], True)
    im.save(OUT / f"{name}-hero.jpg", quality=90)

def drawn(name, color, kind):
    k = 2
    im = Image.new("RGB", (W * k, H * k), GROUND)
    glow = Image.new("RGB", (W, H), GROUND)
    ImageDraw.Draw(glow).ellipse((820, -180, 1500, 520), fill=tuple(round(c * .42 + 12) for c in color))
    im.paste(glow.filter(ImageFilter.GaussianBlur(110)).resize(im.size, Image.LANCZOS))
    d = ImageDraw.Draw(im)
    dim = tuple(round(c * .55 + 10) for c in color)
    cx, cy = 1090 * k, 205 * k
    if kind == "rings":
        for i, r in enumerate((60, 118, 176, 234)): d.ellipse((cx - r * k, cy - r * k, cx + r * k, cy + r * k), outline=color if i % 2 == 0 else dim, width=(9 - 2 * i) * k)
        d.ellipse((cx - 16 * k, cy - 16 * k, cx + 16 * k, cy + 16 * k), fill=color)
    elif kind == "cross":
        for a in range(4):
            c, s = math.cos(a * math.pi / 2), math.sin(a * math.pi / 2)
            d.line((cx + c * 70 * k, cy + s * 70 * k, cx + c * 230 * k, cy + s * 230 * k), fill=color, width=10 * k)
        d.ellipse((cx - 150 * k, cy - 150 * k, cx + 150 * k, cy + 150 * k), outline=dim, width=6 * k)
    elif kind == "bars":
        for i in range(13):
            h = (70 + 120 * abs(math.sin(i * .9 + .4))) * k; x = (850 + i * 40) * k
            d.rounded_rectangle((x, cy - h, x + 18 * k, cy + h), 9 * k, fill=color if i % 3 == 0 else dim)
    elif kind == "peaks":
        for i, (x, h) in enumerate(((820, 230), (960, 330), (1120, 270), (1240, 350))):
            pts = [(x * k, H * k), ((x + 110) * k, (H - h) * k), ((x + 230) * k, H * k)]
            d.line(pts, fill=color if i % 2 else dim, width=9 * k, joint="curve")
    elif kind == "hex":
        for r in range(4):
            for q in range(6):
                x = (850 + q * 104 + (r % 2) * 52) * k; y = (40 + r * 92) * k; s = 52 * k
                p = [(x + s * math.cos(math.pi / 6 + i * math.pi / 3), y + s * math.sin(math.pi / 6 + i * math.pi / 3)) for i in range(6)]
                d.line(p + [p[0]], fill=color if (r + q) % 4 == 0 else dim, width=5 * k, joint="curve")
    else:  # lanes
        for i in range(9):
            y = (30 + i * 45) * k
            d.line((800 * k, y + 60 * k, 1400 * k, y - 60 * k), fill=color if i % 3 == 1 else dim, width=(10 if i % 3 == 1 else 4) * k)
    finish(im.resize((W, H), Image.LANCZOS), name)

for n, c, k in [("cs2", (238, 164, 62), "cross"), ("fn", (86, 156, 255), "peaks"), ("cod", (156, 199, 96), "lanes"), ("rl", (66, 170, 255), "rings"), ("apex", (240, 82, 70), "peaks"),
                ("ow", (250, 158, 52), "hex"), ("r6", (120, 190, 255), "cross"), ("fivem", (244, 90, 60), "lanes"), ("auto", (187, 246, 74), "bars"), ("all", (150, 170, 190), "hex")]:
    drawn(n, c, k)
# one per kind of game, for the long list (the colours in games.rs)
for n, c, k in [("shoot", (240, 160, 80), "cross"), ("moba", (183, 156, 255), "hex"), ("drive", (127, 200, 255), "lanes"), ("quest", (121, 214, 168), "peaks"), ("party", (255, 147, 196), "bars"), ("sport", (244, 219, 98), "rings")]:
    drawn(n, c, k)
