# SPDX-License-Identifier: GPL-3.0-or-later
"""Draws the error pages src/notice_shaders.page (libshacccg.suprx is missing or cannot start) and
src/notice_data.page (no game data, or its copy was cut short), in the manner of the game's own
message boxes, and src/notice_wait.page, what stands there until the loading picture can be drawn.
Nothing else can draw text then, so each is a whole picture of 960 x 544: 16 colours
(red, green, blue), then runs: the colour in the high four bits, in the low four the length less one,
or 15 and the length less one in two bytes. Read by src/gfx.rs `paint`.
notice_shaders.py [folder for PNG copies]. Needs Pillow and matplotlib (its DejaVu Sans Mono)."""
import os
import struct
import sys
import matplotlib
from PIL import Image, ImageDraw, ImageFont

W, H = 960, 544
AMBER, SOFT, DIM = (255, 182, 66), (222, 158, 60), (128, 90, 34)
BACK, LINE, BOX = (10, 7, 3), (15, 11, 5), (22, 15, 6)
SHADERS = ("Shader Compiler Missing", ["Fallout: New Vegas cannot start.", "ur0:data/libshacccg.suprx is missing or damaged."],
           ["Install and run the homebrew ShaRKBR33D.", "Start the game again."], "SHADER-1")
DATA = ("Game Data Not Found", ["Fallout: New Vegas cannot start.", "ux0:data/fnv is missing or was not copied completely."],
        ["Run Fallout New Vegas Cooker on your PC.", "Copy the whole folder fnv it makes to ux0:data.", "Start the game again."], "DATA-1")
fonts = os.path.join(os.path.dirname(matplotlib.__file__), "mpl-data", "fonts", "ttf")
font = lambda size, bold=False: ImageFont.truetype(os.path.join(fonts, f"DejaVuSansMono{'-Bold' if bold else ''}.ttf"), size)


def draw(title, why, steps, code):
    im = Image.new("RGB", (W, H), BACK)
    d = ImageDraw.Draw(im)
    for y in range(0, H, 4):
        d.line((0, y, W, y), LINE)
    head, text, small = font(26, True), font(20), font(16)
    x0, x1 = 110, W - 110
    tall = 74 + 32 * len(why) + 28 + 36 * len(steps) + 76
    y0 = (H - tall) // 2
    y1 = y0 + tall
    d.rectangle((x0, y0, x1, y1), BOX)
    # The frame: heavy corners, a thin line between, open where the title stands.
    d.rectangle((x0, y0, x1, y1), outline=DIM)
    for x, sx in ((x0, 1), (x1, -1)):
        for y, sy in ((y0, 1), (y1, -1)):
            d.line((x, y, x + 46 * sx, y), AMBER, 3)
            d.line((x, y, x, y + 34 * sy), AMBER, 3)
    n = d.textlength(title, font=head)
    d.rectangle((W / 2 - n / 2 - 18, y0 - 6, W / 2 + n / 2 + 18, y0 + 6), BOX)
    d.text((W / 2, y0), title, AMBER, font=head, anchor="mm")
    y = y0 + 58
    for k, t in enumerate(why):
        assert d.textlength(t, font=text) < x1 - x0 - 60, t
        d.text((W / 2, y), t, AMBER if k == 0 else SOFT, font=text, anchor="mm")
        y += 32
    y += 6
    d.line((x0 + 60, y, x1 - 60, y), DIM)
    y += 40
    for k, t in enumerate(steps):
        assert d.textlength(t, font=text) < x1 - x0 - 130, t
        d.rectangle((x0 + 48, y - 13, x0 + 74, y + 13), outline=SOFT)
        d.text((x0 + 61, y), str(k + 1), AMBER, font=text, anchor="mm")
        d.text((x0 + 92, y), t, SOFT, font=text, anchor="lm")
        y += 36
    d.text((x0 + 24, y1 - 30), "Error " + code, DIM, font=small, anchor="lm")
    # The button, with the cross the pad has on it.
    bx, by = x1 - 24, y1 - 30
    d.rectangle((bx - 132, by - 17, bx, by + 17), outline=AMBER, width=2)
    for s in (1, -1):
        d.line((bx - 112, by - 6 * s, bx - 100, by + 6 * s), AMBER, 3)
    d.text((bx - 84, by), "Close", AMBER, font=text, anchor="lm")
    return im


def wait():
    im = Image.new("RGB", (W, H), (0, 0, 0))
    d = ImageDraw.Draw(im)
    d.text((W / 2, H / 2 - 34), "Fallout: New Vegas", AMBER, font=font(44, True), anchor="mm")
    d.line((W / 2 - 236, H / 2 + 6, W / 2 + 236, H / 2 + 6), DIM, 2)
    d.text((W / 2, H / 2 + 40), "Please wait...", SOFT, font=font(20), anchor="mm")
    return im


def page(im):
    q = im.quantize(16, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE, kmeans=8)
    colours = (q.getpalette() + [0] * 48)[:48]
    out, px, at = bytearray(colours), q.tobytes(), 0
    while at < len(px):
        end = at + 1
        while end < len(px) and px[end] == px[at] and end - at < 65536:
            end += 1
        n = end - at - 1
        out += bytes([px[at] << 4 | n]) if n < 15 else bytes([px[at] << 4 | 15]) + struct.pack("<H", n)
        at = end
    return bytes(out), q.convert("RGB")


here = os.path.dirname(os.path.abspath(__file__))
for name, im in (("shaders", draw(*SHADERS)), ("data", draw(*DATA)), ("wait", wait())):
    data, seen = page(im)
    open(os.path.join(here, "..", "src", f"notice_{name}.page"), "wb").write(data)
    print(name, len(data), "bytes")
    if len(sys.argv) > 1:
        seen.save(os.path.join(sys.argv[1], f"notice_{name}.png"))
