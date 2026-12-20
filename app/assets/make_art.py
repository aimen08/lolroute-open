"""Generates the app's original artwork: banner.png, logo.png, icon.ico.
Run:  python make_art.py   (needs Pillow + numpy). Replace banner with your own by adding banner.png."""
import math, os, random
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = os.path.dirname(os.path.abspath(__file__))
GREEN, CYAN = (31, 224, 116), (44, 183, 255)


def glow(size, draw_fn, blur):
    layer = Image.new("RGBA", size, (0, 0, 0, 0))
    draw_fn(ImageDraw.Draw(layer))
    return layer.filter(ImageFilter.GaussianBlur(blur))


def bezier(p0, p1, p2, n=80):
    return [((1 - t) ** 2 * p0[0] + 2 * (1 - t) * t * p1[0] + t * t * p2[0],
             (1 - t) ** 2 * p0[1] + 2 * (1 - t) * t * p1[1] + t * t * p2[1]) for t in (i / n for i in range(n + 1))]


def banner(w=1600, h=440):
    random.seed(7)
    x = np.linspace(0, 1, w)[None, :]
    y = np.linspace(0, 1, h)[:, None]
    base = np.zeros((h, w, 3))
    left, right = np.array([7, 18, 24]), np.array([10, 84, 58])
    base[:] = left + (right - left) * (x ** 1.4)[..., None]
    base *= (1 - 0.35 * y)[..., None]
    img = Image.fromarray(base.clip(0, 255).astype("uint8")).convert("RGBA")

    # soft colour blobs
    img.alpha_composite(glow((w, h), lambda d: d.ellipse((980, -160, 1700, 420), fill=GREEN + (95,)), 120))
    img.alpha_composite(glow((w, h), lambda d: d.ellipse((620, 260, 1100, 640), fill=CYAN + (70,)), 110))

    # diagonal light streaks
    def streaks(d):
        for sx, sw, col, a in [(760, 90, GREEN, 40), (900, 40, CYAN, 55), (1010, 150, GREEN, 45),
                               (1240, 60, (255, 255, 255), 30), (1360, 170, GREEN, 60), (1560, 80, CYAN, 40)]:
            d.polygon([(sx + 190, 0), (sx + 190 + sw, 0), (sx + sw, h), (sx, h)], fill=col + (a,))
    img.alpha_composite(glow((w, h), streaks, 6))

    # dot grid
    dots = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    dd = ImageDraw.Draw(dots)
    for gx in range(700, w, 28):
        for gy in range(14, h, 28):
            a = int(46 * (gx - 700) / (w - 700))
            dd.ellipse((gx - 1, gy - 1, gx + 1, gy + 1), fill=(255, 255, 255, a))
    img.alpha_composite(dots)

    # route network: one origin fanning out to relay nodes
    origin = (860, 372)
    nodes = [(1120, 96), (1270, 250), (1410, 120), (1500, 310), (1040, 240), (1330, 372)]
    arcs = [bezier(origin, ((origin[0] + n[0]) / 2, min(origin[1], n[1]) - 150), n) for n in nodes]
    arcs.append(bezier(nodes[0], (1260, 20), nodes[2]))
    arcs.append(bezier(nodes[1], (1420, 190), nodes[3]))

    def lines(width, alpha):
        def fn(d):
            for i, pts in enumerate(arcs):
                col = GREEN if i % 3 else CYAN
                d.line(pts, fill=col + (alpha,), width=width, joint="curve")
        return fn
    img.alpha_composite(glow((w, h), lines(10, 150), 12))
    img.alpha_composite(glow((w, h), lines(3, 235), 0.8))

    def dots_fn(r, alpha):
        def fn(d):
            for i, (nx, ny) in enumerate([origin] + nodes):
                col = (255, 255, 255) if i == 0 else (GREEN if i % 2 else CYAN)
                d.ellipse((nx - r, ny - r, nx + r, ny + r), fill=col + (alpha,))
        return fn
    img.alpha_composite(glow((w, h), dots_fn(22, 170), 14))
    img.alpha_composite(glow((w, h), dots_fn(7, 255), 0.6))

    # keep the left side calm so the title stays readable
    fade = np.zeros((h, w, 4), dtype="uint8")
    fade[..., :3] = (6, 14, 19)
    fade[..., 3] = (210 * (1 - np.clip((x - 0.18) / 0.42, 0, 1)) * np.ones((h, 1))).astype("uint8")
    img.alpha_composite(Image.fromarray(fade))
    img.convert("RGB").save(os.path.join(HERE, "banner.png"), optimize=True)


def logo(s=512):
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    y = np.linspace(0, 1, s)[:, None] * np.ones((1, s))
    bg = np.zeros((s, s, 4), dtype="uint8")
    bg[..., 0] = (10 + 4 * y).astype("uint8")
    bg[..., 1] = (26 + 46 * y).astype("uint8")
    bg[..., 2] = (30 + 20 * y).astype("uint8")
    bg[..., 3] = 255
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle((16, 16, s - 16, s - 16), radius=112, fill=255)
    img.paste(Image.fromarray(bg), (0, 0), mask)

    arc = bezier((112, 372), (190, 70), (400, 140), 120)
    bolt = [(282, 120), (176, 282), (250, 282), (226, 400), (340, 228), (262, 228)]

    def shapes(alpha, width):
        def fn(d):
            d.line(arc, fill=CYAN + (alpha,), width=width, joint="curve")
            d.polygon(bolt, fill=GREEN + (alpha,))
            for (nx, ny), r in [((112, 372), 26), ((400, 140), 26)]:
                d.ellipse((nx - r, ny - r, nx + r, ny + r), fill=(255, 255, 255, alpha))
        return fn
    art = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    art.alpha_composite(glow((s, s), shapes(150, 26), 22))
    art.alpha_composite(glow((s, s), shapes(255, 14), 0.8))
    clipped = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    clipped.paste(art, (0, 0), mask)
    img.alpha_composite(clipped)
    img.resize((256, 256), Image.LANCZOS).save(os.path.join(HERE, "logo.png"))
    img.save(os.path.join(HERE, "icon.ico"), sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])


banner()
logo()
print("ok")
