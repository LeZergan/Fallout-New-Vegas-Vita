#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Draws the package's own artwork into art/ (needs Pillow): a desert road at dusk, original
shapes only, for the icon, the start-up picture and the LiveArea. The drawn PNGs are kept in
the repository; builders do not need this script."""
import math
import pathlib
import random
import sys

from PIL import Image, ImageDraw, ImageFilter

S = 2  # drawn at twice the size, then reduced
SKY = [(0.0, (38, 30, 52)), (0.45, (142, 66, 54)), (0.75, (226, 128, 58)), (1.0, (248, 196, 104))]


def ramp(t):
    for (a, ca), (b, cb) in zip(SKY, SKY[1:]):
        if t <= b:
            k = (t - a) / (b - a)
            return tuple(round(x + (y - x) * k) for x, y in zip(ca, cb))
    return SKY[-1][1]


def scene(w, h, horizon=0.68, sun=0.62, road=True, seed=7):
    rnd = random.Random(seed)
    W, H = w * S, h * S
    im = Image.new("RGB", (W, H))
    d = ImageDraw.Draw(im)
    hy = int(H * horizon)
    for y in range(hy + 1):
        d.line([(0, y), (W, y)], fill=ramp(y / hy))
    # The sun, half set.
    r = int(H * 0.17)
    cx, cy = int(W * sun), hy - int(r * 0.35)
    glow = Image.new("L", (W, H))
    ImageDraw.Draw(glow).ellipse([cx - 2 * r, cy - 2 * r, cx + 2 * r, cy + 2 * r], fill=120)
    im.paste((255, 214, 130), mask=glow.filter(ImageFilter.GaussianBlur(r * 0.6)))
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(255, 232, 170))
    # Ranges of hills, the near ones darker.
    for depth, colour in ((0.16, (120, 62, 58)), (0.09, (84, 44, 46)), (0.04, (54, 30, 34))):
        phase = [rnd.uniform(0, 6.3) for _ in range(3)]
        top = [(x, hy - H * depth * (0.45 + 0.3 * math.sin(x / W * 5 + phase[0]) + 0.18 * math.sin(x / W * 13 + phase[1]) + 0.07 * math.sin(x / W * 37 + phase[2]))) for x in range(0, W + 1, 4)]
        d.polygon([(0, hy + 2)] + top + [(W, hy + 2)], fill=colour)
    for y in range(hy, H):
        t = (y - hy) / max(1, H - hy)
        d.line([(0, y), (W, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip((72, 40, 36), (22, 15, 18))))
    if road:
        vx = W * 0.42
        d.polygon([(vx - 2 * S, hy), (vx + 2 * S, hy), (W * 0.78, H), (W * 0.06, H)], fill=(34, 28, 32))
        for k in range(9):
            a, b = (k / 9) ** 2, ((k + 0.45) / 9) ** 2
            ya, yb = hy + (H - hy) * a, hy + (H - hy) * b
            xa, xb = vx + (W * 0.42 - vx) * a, vx + (W * 0.42 - vx) * b
            wa, wb = W * 0.006 * a + 1, W * 0.006 * b + 1
            d.polygon([(xa - wa, ya), (xa + wa, ya), (xb + wb, yb), (xb - wb, yb)], fill=(214, 150, 78))
    # Telegraph poles going off along the road, with their wires.
    ink = (18, 12, 16)
    poles = []
    for k in range(5 if road else 0):
        t = 0.62 ** k
        x, base, tall = W * (0.42 + 0.44 * t), hy + (H - hy) * 0.42 * t, H * 0.62 * t
        poles.append((x, base - tall, tall))
        wd = max(1, H * 0.013 * t)
        d.rectangle([x - wd / 2, base - tall, x + wd / 2, base], fill=ink)
        for f, half in ((0.06, 0.13), (0.16, 0.10)):
            d.rectangle([x - tall * half, base - tall * (1 - f) - wd / 2, x + tall * half, base - tall * (1 - f) + wd / 2], fill=ink)
    for (x0, y0, t0), (x1, y1, t1) in zip(poles, poles[1:]):
        for side in (-1, 1):
            a, b = (x0 + side * t0 * 0.12, y0 + t0 * 0.05), (x1 + side * t1 * 0.12, y1 + t1 * 0.05)
            pts = [(a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u + (t0 * 0.12) * 4 * u * (1 - u)) for u in (i / 20 for i in range(21))]
            d.line(pts, fill=ink, width=max(1, S // 2))
    return im.resize((w, h), Image.LANCZOS)


# Letters as strokes on a 4 by 6 grid.
STROKES = {
    "N": [[(0, 6), (0, 0), (4, 6), (4, 0)]], "E": [[(4, 0), (0, 0), (0, 6), (4, 6)], [(0, 3), (3, 3)]],
    "W": [[(0, 0), (1, 6), (2, 2), (3, 6), (4, 0)]], "V": [[(0, 0), (2, 6), (4, 0)]], "I": [[(2, 0), (2, 6)]],
    "T": [[(0, 0), (4, 0)], [(2, 0), (2, 6)]], "A": [[(0, 6), (2, 0), (4, 6)], [(0.8, 4), (3.2, 4)]],
    "S": [[(4, 0), (0, 0), (0, 3), (4, 3), (4, 6), (0, 6)]], "R": [[(0, 6), (0, 0), (4, 0), (4, 3), (0, 3)], [(2, 3), (4, 6)]],
    " ": [],
}


def words(im, text, cx, cy, size, colour=(255, 226, 164)):
    """`text` centred at (cx, cy), `size` pixels high, with a dark edge."""
    big = im.resize((im.width * S, im.height * S), Image.LANCZOS)
    d = ImageDraw.Draw(big)
    u = size * S / 6
    x0 = cx * S - (len(text) * 5.8 - 1.8) * u / 2
    for ink, wide in (((24, 14, 18), u * 1.5), (colour, u * 0.8)):
        for n, ch in enumerate(text):
            for stroke in STROKES[ch]:
                pts = [(x0 + (n * 5.8 + x) * u, cy * S + (y - 3) * u) for x, y in stroke]
                d.line(pts, fill=ink, width=round(wide), joint="curve")
                for x, y in pts:
                    d.ellipse([x - wide / 2, y - wide / 2, x + wide / 2, y + wide / 2], fill=ink)
    return big.resize(im.size, Image.LANCZOS)


def save(im, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    pal = im.quantize(256, method=Image.Quantize.MEDIANCUT)
    im.quantize(palette=pal, dither=Image.Dither.FLOYDSTEINBERG).save(path, optimize=True)  # the Vita wants 8-bit indexed PNGs


def main():
    out = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else pathlib.Path(__file__).resolve().parent.parent / "art")
    save(words(scene(128, 128, 0.72, 0.5, road=False), "NV", 64, 60, 44), out / "icon0.png")
    save(words(scene(960, 544), "NEW VEGAS", 400, 140, 68), out / "pic0.png")
    save(scene(840, 500), out / "livearea/contents/bg0.png")
    save(words(scene(448, 184, 0.8, 0.5, road=False, seed=3), "START", 224, 84, 52), out / "livearea/contents/frame1.png")


if __name__ == "__main__":
    main()
