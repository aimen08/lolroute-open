"""Builds assets/icon-on.ico: the app icon with a green 'protected' dot, for the tray."""
import sys
from pathlib import Path
from PIL import Image, ImageDraw

here = Path(__file__).parent
src = Image.open(here / "icon.ico")
src.size = max(src.info.get("sizes", [src.size]))
base = src.convert("RGBA").resize((256, 256), Image.LANCZOS)
d = ImageDraw.Draw(base)
r = 62  # dot radius, large enough to read at 16 px
cx, cy = 256 - r - 4, 256 - r - 4
d.ellipse((cx - r - 12, cy - r - 12, cx + r + 12, cy + r + 12), fill=(8, 12, 18, 255))
d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=(34, 230, 120, 255))
base.save(here / "icon-on.ico", sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (48, 48), (64, 64), (256, 256)])
print("ok", src.info.get("sizes"))
