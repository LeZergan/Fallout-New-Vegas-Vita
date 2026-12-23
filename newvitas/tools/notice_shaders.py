# SPDX-License-Identifier: GPL-3.0-or-later
"""Draws src/notice_shaders.bits, the notice shown when libshacccg.suprx is missing or cannot
start, and src/notice_data.bits, the one shown without the cooked game data (nothing else can
draw text then): 960 x 544, one bit a pixel, rows of 120 bytes, the
leftmost pixel the highest bit. Needs Pillow and matplotlib (its DejaVu Sans)."""
import os
import matplotlib
from PIL import Image, ImageDraw, ImageFont

SHADERS = [
    (40, "New Vitas cannot start the shader compiler"),
    (26, ""),
    (26, "The file ur0:data/libshacccg.suprx is missing or damaged."),
    (26, "Without it nothing can be drawn."),
    (26, ""),
    (26, "1. Install and run the homebrew ShaRKBR33D: it puts the file there."),
    (26, "2. Start New Vitas again."),
    (26, ""),
    (26, "Press X to close."),
]
DATA = [
    (40, "New Vitas has no game data"),
    (26, ""),
    (26, "The folder ux0:data/newvitas/cooked is missing, damaged or not complete."),
    (26, "It is made on a PC from your own copy of Fallout: New Vegas."),
    (26, ""),
    (26, "1. Run nvv-cooker on the PC (README, Install)."),
    (26, "2. Copy the folder it makes to ux0:data/newvitas/cooked."),
    (26, "3. Start New Vitas again."),
    (26, ""),
    (26, "Press X to close."),
]
here = os.path.dirname(os.path.abspath(__file__))
font = os.path.join(os.path.dirname(matplotlib.__file__), "mpl-data", "fonts", "ttf", "DejaVuSans.ttf")
for name, lines in (("shaders", SHADERS), ("data", DATA)):
    im = Image.new("1", (960, 544), 0)
    d = ImageDraw.Draw(im)
    d.fontmode = "1"
    y = 90
    for size, text in lines:
        f = ImageFont.truetype(font, size - 4)
        assert d.textlength(text, font=f) < 900, text
        d.text((40, y), text, 1, font=f)
        y += size + 14
    open(os.path.join(here, "..", "src", f"notice_{name}.bits"), "wb").write(im.tobytes())
