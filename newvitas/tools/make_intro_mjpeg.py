#!/usr/bin/env python3
"""Converts the cooked intro film (cooked/video/intro.mp4, the player's own FNVIntro.bik run through
ffmpeg: personal use, never distributed) into cooked/video/intro.nvj, the file the Vita's film player
reads (`nvv_game::jpeg::Film`): `NVJ1`, width, height, frames a second x 1000, the number of pictures
(u32 little endian), per picture its offset and length, then the JPEGs (baseline, 4:2:0).

    python tools/make_intro_mjpeg.py <ffmpeg.exe> <cooked dir> [work dir] [fps] [quality] [source]

Source can be the original FNVIntro.bik. The optional work directory argument remains
for older callers. Frames now come over a pipe so the work directory is never cleared.

The system's AvPlayer never showed a picture on the device (2026-11-29), so the film is decoded by
New Vitas itself, a picture at a time, on a thread of its own; the pictures a slow frame misses are
skipped. A separate cooked/video/intro.ogg is kept when supplied. Otherwise the MP4's
first audio track is converted to Ogg Vorbis for playback with the pictures.
"""
import os
import struct
import subprocess
import sys

W, H = 480, 272
MAX_AUDIO = 16 * 1024 * 1024  # src/intro.rs prepare_audio


def soundtrack(ffmpeg, src, directory=None):
    dest = os.path.join(directory or os.path.dirname(src), "intro.ogg")
    if os.path.exists(dest):
        print(f"Keeping supplied soundtrack {dest}")
        return
    result = subprocess.run([
        ffmpeg, "-v", "error", "-nostdin", "-i", src, "-map", "0:a:0", "-vn",
        "-c:a", "libvorbis", "-ac", "2", "-ar", "48000", "-q:a", "4",
        "-fs", str(MAX_AUDIO), "-f", "ogg", "pipe:1",
    ], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode or not result.stdout:
        detail = result.stderr.decode(errors="replace").strip()
        print(f"No soundtrack generated. Film will be silent. {detail}", file=sys.stderr)
        return
    if len(result.stdout) >= MAX_AUDIO:
        raise ValueError("Soundtrack exceeds the Vita intro budget of 16 MiB")
    with open(dest, "xb") as f:
        f.write(result.stdout)
    print(f"{len(result.stdout)} bytes of Vorbis audio -> {dest}")


def main():
    ffmpeg, cooked = sys.argv[1], sys.argv[2]
    fps = int(sys.argv[4]) if len(sys.argv) > 4 else 24
    quality = sys.argv[5] if len(sys.argv) > 5 else "7"
    video = os.path.join(cooked, "video")
    src = sys.argv[6] if len(sys.argv) > 6 else os.path.join(video, "intro.mp4")
    if not 1 <= fps <= 60:
        raise ValueError("Expected 1 to 60 frames per second")
    os.makedirs(video, exist_ok=True)
    cmd = [
        ffmpeg, "-v", "error", "-nostdin", "-i", src, "-an",
        "-vf", f"fps={fps},scale={W}:{H}:flags=lanczos",
        "-q:v", quality, "-pix_fmt", "yuvj420p", "-c:v", "mjpeg", "-huffman", "default",
        "-map_metadata", "-1", "-f", "image2pipe", "pipe:1",
    ]
    # Only the fixed-header FFmpeg encoder above supplies this stream. JPEG
    # entropy data byte-stuffs FF, so FF D9 terminates each encoded picture.
    data, buf, total = [], bytearray(), 0
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
        while chunk := proc.stdout.read(65536):
            total += len(chunk)
            if total > 256 * 1024 * 1024:
                raise ValueError("Intro exceeds 256 MiB")
            buf.extend(chunk)
            while (end := buf.find(b"\xff\xd9")) >= 0:
                if not buf.startswith(b"\xff\xd8") or len(data) >= 36000:
                    raise ValueError("Invalid or oversized intro")
                data.append(bytes(buf[:end + 2]))
                del buf[:end + 2]
            if len(buf) > 1024 * 1024:
                raise ValueError("Oversized intro frame")
    if proc.returncode or buf or not data:
        raise ValueError("Incomplete intro stream")
    n = len(data)
    table, off = [], 20 + 8 * n
    for b in data:
        table.append(struct.pack("<II", off, len(b)))
        off += len(b)
    out = os.path.join(cooked, "video", "intro.nvj")
    with open(out, "wb") as o:
        o.write(b"NVJ1" + struct.pack("<IIII", W, H, fps * 1000, n))
        o.write(b"".join(table))
        o.writelines(data)
    print(f"{n} pictures {W}x{H} at {fps} fps ({n / fps:.1f} s), {off / 1048576:.1f} MiB -> {out}")
    soundtrack(ffmpeg, src, video)


if __name__ == "__main__":
    main()
