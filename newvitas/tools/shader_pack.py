# SPDX-License-Identifier: GPL-3.0-or-later
"""shader_pack.py <folder> [out]: the program's shaders as the Vita compiled them, in one file for the package.

<folder>: `ux0:data/shader_cache/NVTS00001/v<n>` of a console that ran the game, with every setting that draws
something of its own put on once: v/xx/<hash>.gxp and f/xx/<hash>.gxp. Take it away before that run, so that no shader
of an older build is in it. Without [out] it is written to static/shaders.pack, which every package takes along; the
name of a shader is the sum of its text, so one that changed since is compiled on the console as before (its log:
"Shaders of this start"). Read by vitagl/nvv_shader_pack.c."""
import pathlib
import re
import struct
import sys

MAGIC, VERSION, MOST, BYTES = 0x5053564E, 1, 512, 8 << 20


def pack(folder: pathlib.Path) -> bytes:
    found = []
    for kind in "vf":
        for f in sorted((folder / kind).rglob("*.gxp")):
            if not re.fullmatch(r"[0-9A-F]{16}", f.stem) or not f.stat().st_size:
                raise SystemExit(f"{f}: not a whole shader of the cache")
            found.append((int(f.stem, 16), ord(kind), f.read_bytes()))
    if not found or len(found) > MOST:
        raise SystemExit(f"{len(found)} shaders in {folder}")
    at = 24 + 24 * len(found)
    entries, bodies = [], []
    for name, kind, body in found:
        entries.append(struct.pack("<QIIII", name, kind, at, len(body), 0))
        bodies.append(body)
        at += len(body)
    if at > BYTES:
        raise SystemExit(f"{at} bytes, at most {BYTES}")
    # No sum: the package's own checks stand for it.
    return struct.pack("<IIIIQ", MAGIC, VERSION, len(found), at, 0) + b"".join(entries + bodies)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    out = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else pathlib.Path(__file__).resolve().parent.parent / "static" / "shaders.pack"
    data = pack(pathlib.Path(sys.argv[1]))
    out.write_bytes(data)
    print(f"{out}: {struct.unpack_from('<I', data, 8)[0]} shaders, {len(data)} bytes")
