# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a separate, New Vitas-only variant of the supplied Bloxicon read accelerator.

Usage: python build.py PATH_TO_BLOXICON_STORAGE EMPTY_BUILD_DIR
Requires VitaSDK on PATH. The original source and MIT attribution remain intact.
No device access, system configuration changes or automatic installation.
"""
import subprocess
import sys
from pathlib import Path

def run(*args):
    subprocess.run(args, cwd=out, check=True)

src, out = (Path(arg).resolve() for arg in sys.argv[1:])
out.mkdir(exist_ok=True, parents=True)
code = (src / "main.c").read_text(encoding="utf-8")
spec = (src / "bloxicon_storage.yml").read_text(encoding="utf-8")
guard = 'memcmp(title, "RBXV00001", 10) == 0'
if code.count(guard) != 1 or spec.count("bloxicon_storage:") != 1:
    raise SystemExit("Unrecognized source or title guard")
code = code.replace("RBXV00001", "NVTS00001").replace("Bloxicon", "NewVitas").replace("bloxicon_storage", "nvv_storage")
if 'memcmp(title, "NVTS00001", 10) == 0' not in code or "RBXV" in code:
    raise SystemExit("Wrong title")
(out / "main.c").write_text(code, encoding="utf-8")
(out / "nvv_storage.yml").write_text(spec.replace("bloxicon_storage:", "nvv_storage:"), encoding="utf-8")
run("arm-vita-eabi-gcc", "-std=gnu11", "-O2", "-Wall", "-nostdlib", "-fno-builtin", "-Wl,-q",
    "-o", "nvv_storage.elf", "main.c", "-ltaihenForKernel_stub", "-ltaihenModuleUtils_stub",
    "-lSceSysmemForDriver_stub", "-lSceSysclibForDriver_stub", "-lSceThreadmgrForDriver_stub",
    "-lSceProcessmgrForDriver_stub", "-lSceSdifForDriver_stub", "-lgcc")
run("vita-elf-create", "-e", "nvv_storage.yml", "nvv_storage.elf", "nvv_storage.velf")
run("vita-make-fself", "-c", "-a", "0x2F00000000000001", "nvv_storage.velf", "nvv_storage.skprx")
elf = (out / "nvv_storage.elf").read_bytes()
if b"NVTS00001\0" not in elf or b"RBXV" in elf:
    raise SystemExit("Unexpected compiled title guard")
reference = src / "build/bloxicon_storage.skprx"
if reference.is_file():
    header = (out / "nvv_storage.skprx").read_bytes()[:144]
    if header[128:144] != reference.read_bytes()[128:144]:
        raise SystemExit("Module type differs from supplied plugin")
