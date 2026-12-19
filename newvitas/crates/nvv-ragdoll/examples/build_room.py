#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a standalone physics test VPK. Run under the project's Cargo lane.
Requires VITASDK, CARGO_TARGET_DIR and the Vita compiler on PATH.
Use --package-only with an already built physics_room.elf.
"""
import argparse
import os
from pathlib import Path
import subprocess
import zipfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--package-only", action="store_true")
    args = parser.parse_args()
    output = args.output.resolve()
    if output.exists():
        parser.error("choose a fresh output filename")
    sdk = Path(os.environ["VITASDK"]).resolve()
    target = Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    root = Path(__file__).resolve().parents[3]
    triple = "armv7-sony-vita-newlibeabihf"
    stage = target / "physics-room"
    stage.mkdir(exist_ok=True, parents=True)

    def run(*cmd):
        subprocess.run(cmd, check=True, cwd=root)

    if not args.package_only:
        obj = stage / "room.o"
        run("arm-vita-eabi-gcc", "-O2", "-I", sdk / "share/gcc-arm-vita-eabi/samples/common",
            "-c", Path(__file__).with_name("room.c"), "-o", obj)
        run("cargo", "+nightly", "rustc", "--release", "--example", "physics_room",
            "-p", "nvv-ragdoll", "--target", triple, "-Z", "build-std=std,panic_unwind",
            "-j", "8", "--", "-C", f"link-arg={obj}", "-C", f"link-arg=-Wl,-T,{root / 'vita-gap.ld'}",
            "-L", f"native={sdk / 'arm-vita-eabi/lib'}", "-C", "link-arg=-lSceDisplay_stub",
            "-l", "static=SceKernelThreadMgr_stub", "-l", "static=SceSysmem_stub",
            "-l", "static=SceLibKernel_stub", "-l", "static=m")
    elf = target / triple / "release/examples/physics_room.elf"
    run("arm-vita-eabi-strip", "-g", elf, "-o", stage / "room.elf")
    run("vita-elf-create", stage / "room.elf", stage / "room.velf")
    run("vita-make-fself", stage / "room.velf", stage / "eboot.bin")
    run("vita-mksfoex", "-s", "TITLE_ID=NVPH00001", "NV Physics Room", stage / "param.sfo")
    output.parent.mkdir(exist_ok=True, parents=True)
    run("vita-pack-vpk", "-s", stage / "param.sfo", "-b", stage / "eboot.bin", output)
    with zipfile.ZipFile(output) as pkg:
        assert pkg.testzip() is None
        assert set(pkg.namelist()) == {"eboot.bin", "sce_sys/param.sfo"}
        assert b"NVPH00001" in pkg.read("sce_sys/param.sfo")
        assert pkg.read("eboot.bin") == (stage / "eboot.bin").read_bytes()
    print(output, output.stat().st_size)


if __name__ == "__main__":
    main()
