#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""The licences of what the Vita program is made of, as one text for the package:
`third_party.py <out file>`. Each Rust crate it links (cargo's own list) with its licence
files, and the C libraries linked beside them."""
import json
import pathlib
import subprocess
import sys

NATIVE = """This program is free software under the GNU General Public License, version 3 or later: see
LICENSE.txt. Its source: https://github.com/LeZergan/Fallout-New-Vegas-Vita.
It is built on New Vitas (https://github.com/elpepi21/NVForever-NewVitas) and
NVForever (https://github.com/LootJunkieAzza/NVForever).

It is made with these C libraries:
  vitaGL        LGPL-3.0   https://github.com/Rinnegatamante/vitaGL
  vitaShaRK     LGPL-3.0   https://github.com/Rinnegatamante/vitaShaRK
  SceShaccCgExt LGPL-2.1   https://github.com/bythos14/SceShaccCgExt
  math-neon     MIT        https://github.com/Rinnegatamante/math-neon
  GameOS SDK    GPL-3.0    https://github.com/shoui520/PSP2-GameOS (1.1.4, sdk/)
  taiHEN        MIT        https://github.com/yifanlu/taiHEN
  VitaSDK and newlib       https://vitasdk.org

and these Rust crates:
"""


def main():
    here = pathlib.Path(__file__).resolve().parent.parent
    meta = json.loads(subprocess.run(["cargo", "+nightly", "metadata", "--format-version", "1", "--locked", "--manifest-path", str(here / "Cargo.toml"),
                                      "--filter-platform", "armv7-sony-vita-newlibeabihf"], capture_output=True, check=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo, seen = [i for i, p in packages.items() if p["name"] == "fallout-new-vegas"], set()
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    crates = sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))
    out = [NATIVE + "".join(f"  {p['name']} {p['version']}  {p['license'] or 'see its files'}  {p['repository'] or ''}\n" for p in crates)]
    texts = {}
    for p in crates:
        for f in sorted(pathlib.Path(p["manifest_path"]).parent.iterdir()):
            if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")):
                texts.setdefault(f.read_text(encoding="utf-8", errors="replace").strip(), []).append(f"{p['name']} {p['version']} ({f.name})")
    for text, names in texts.items():
        out.append("=" * 78 + "\n" + "\n".join(names) + "\n" + "-" * 78 + f"\n{text}\n")
    pathlib.Path(sys.argv[1]).write_text("\n".join(out), encoding="utf-8", newline="\n")
    print(f"{len(crates)} crates, {len(texts)} licence texts")


if __name__ == "__main__":
    main()
