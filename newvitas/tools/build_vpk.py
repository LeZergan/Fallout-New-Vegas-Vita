#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Builds out/Fallout-New-Vegas.vpk with cargo and the VitaSDK alone (no WSL, no cargo-vita); a build with
`--features` (test scripts) is out/Fallout-New-Vegas-lab.vpk, never the release's name.

Usage: python tools/build_vpk.py [--sdk <VitaSDK folder>] [--vitagl <folder of libvitaGL.a>]
       [--thin] [--jobs N] [--cargo-prefix "<words>"]

The ELF, kept unstripped in out/ for crash dumps, then
strip, vita-elf-create, vita-make-fself, vita-mksfoex and vita-pack-vpk. `--thin` links with
thin LTO (minutes faster, for trying things out). The SDK is $VITASDK unless named.
"""
import argparse
import os
import pathlib
import shlex
import shutil
import subprocess
import sys

VERSION = "00.90"
TARGET = "armv7-sony-vita-newlibeabihf"
TITLE_ID, TITLE = "NVTS00001", "Fallout: New Vegas"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--sdk", default=os.environ.get("VITASDK"))
    ap.add_argument("--vitagl", help="folder of the libvitaGL.a to link (build_vitagl.sh) instead of the SDK's")
    ap.add_argument("--thin", action="store_true")
    ap.add_argument("--local-art", action="store_true", help="pack the pictures lying in static/sce_sys (for your own use) instead of art/")
    ap.add_argument("--features", default="", help="cargo features (devscript: scripted test runs)")
    ap.add_argument("--jobs", type=int, default=0)
    ap.add_argument("--cargo-prefix", default="", help="words put before `cargo` (a build lock)")
    ap.add_argument("--storage-source", default=os.environ.get("NVV_STORAGE_SOURCE"),
                    help="test builds only: directory containing the supplied Bloxicon storage sources")
    a = ap.parse_args()
    if a.storage_source and "devscript" not in a.features:
        # It takes the kernel's own memory, and the console with it (src/storage.rs).
        ap.error("no kernel module in a player's package: --storage-source goes with --features devscript")
    if not a.sdk:
        ap.error("name the VitaSDK with --sdk or $VITASDK")
    sdk = pathlib.Path(a.sdk).resolve()
    here = pathlib.Path(__file__).resolve().parent.parent
    out = here / "out"
    out.mkdir(exist_ok=True)
    env = dict(os.environ, VITASDK=sdk.as_posix(), PATH=f"{sdk / 'bin'}{os.pathsep}{os.environ['PATH']}")
    env["CARGO_PROFILE_RELEASE_LTO"] = "thin" if a.thin else "fat"
    if a.vitagl:
        env["NVV_VITAGL"] = pathlib.Path(a.vitagl).resolve().as_posix()
    if a.thin:
        env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = "16"
    if not a.features:
        # A program to give away does not name the builder's folders (file names in its messages).
        # (Its own flags: such a build compiles everything anew beside the test builds.)
        named = [(pathlib.Path.home(), "home"), (here.parent, "fnv-src")]
        before = env.pop("CARGO_ENCODED_RUSTFLAGS", "").split("\x1f") if "CARGO_ENCODED_RUSTFLAGS" in env else env.pop("RUSTFLAGS", "").split()
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([*filter(None, before), *(f"--remap-path-prefix={p}={n}" for p, n in named)])
        for flags in ("TARGET_CFLAGS", "TARGET_CXXFLAGS"):
            env[flags] = " ".join([env.get(flags, ""), *(f"-ffile-prefix-map={q}={n}" for p, n in named for q in (str(p), p.as_posix()) if " " not in q)]).strip()
    env.setdefault("TARGET_CC", "arm-vita-eabi-gcc")
    env.setdefault("TARGET_CXX", "arm-vita-eabi-g++")

    def run(*cmd, cwd=here):
        print("+", " ".join(str(c) for c in cmd), flush=True)
        subprocess.run([str(c) for c in cmd], cwd=cwd, env=env, check=True)

    def tool(name):
        found = shutil.which(name, path=env["PATH"])
        if not found:
            sys.exit(f"{name} is not in {sdk / 'bin'}")
        return found

    schemas = here / "static" / "schemas" / "nif"
    schemas.mkdir(parents=True, exist_ok=True)
    for f in (here.parent / "nvforever" / "schemas" / "nif").glob("*.json"):
        shutil.copy2(f, schemas / f.name)
    run(sys.executable, "tools/build_livearea.py", "static")
    run(sys.executable, "tools/third_party.py", out / "THIRD-PARTY.txt")

    cargo = [*shlex.split(a.cargo_prefix), "cargo", "+nightly", "build", "--release", "-p", "fallout-new-vegas",
             "--manifest-path", here / "Cargo.toml", "--target", TARGET, "-Z", "build-std=std,panic_unwind"]
    if a.features:
        cargo += ["--features", a.features]
    if a.jobs:
        cargo += ["-j", a.jobs]
    run(*cargo, cwd=os.getcwd())
    target = pathlib.Path(env.get("CARGO_TARGET_DIR", here / "target")) / TARGET / "release"
    built = next((p for p in (target / "fallout-new-vegas.elf", target / "fallout-new-vegas") if p.exists()), None)
    if built is None:
        sys.exit(f"no fallout-new-vegas.elf in {target}")
    whole, elf, velf, eboot, sfo, vpk = (out / n for n in ("fnv.unstripped.elf", "fnv.elf", "fnv.velf", "eboot.bin", "param.sfo", "Fallout-New-Vegas-lab.vpk" if a.features else "Fallout-New-Vegas.vpk"))
    shutil.copy2(built, whole)
    run(tool("arm-vita-eabi-strip"), "-g", whole, "-o", elf)
    run(tool("vita-elf-create"), elf, velf)
    run(tool("vita-make-fself"), velf, eboot)
    # ATTRIBUTE2=12: the extended memory mode, as cargo-vita sets it.
    run(tool("vita-mksfoex"), "-d", "ATTRIBUTE2=12", "-s", f"TITLE_ID={TITLE_ID}", "-s", f"APP_VER={VERSION}", "-s", f"VERSION={VERSION}", TITLE, sfo)
    pack = [tool("vita-pack-vpk"), "-s", sfo, "-b", eboot]
    static = here / "static"
    for f in sorted(p for p in static.rglob("*") if p.is_file()):
        name = f.relative_to(static)
        # A trophy pack is made from the game's own text: for one's own use only.
        if name.parts[:2] == ("sce_sys", "trophy") and not a.local_art:
            continue
        if name.parts[0] == "sce_sys" and f.suffix == ".png" and not a.local_art:
            # Only the package's own drawings, not pictures somebody put there.
            f = here / "art" / name.relative_to("sce_sys")
            if not f.is_file():
                continue
        pack += ["--add", f"{f.relative_to(here).as_posix()}={name.as_posix()}"]
    pack += ["--add", "../LICENSE=LICENSE.txt", "--add", "out/THIRD-PARTY.txt=THIRD-PARTY.txt"]
    if a.storage_source:
        run(sys.executable, here / "tools/storage/build.py", pathlib.Path(a.storage_source).resolve(), out / "storage")
        pack += ["--add", "out/storage/nvv_storage.skprx=module/nvv_storage.skprx"]
    run(*pack, vpk)
    for f in (elf, velf, sfo):
        f.unlink()
    print(f"{vpk}: {vpk.stat().st_size / 1048576:.1f} MiB")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
