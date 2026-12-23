#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Who holds the memory: reads a `who-<name>.txt` of a test build (src/memwho.rs) with the names
of the unstripped program, and sums the blocks by the first function of the game's own found on
their maker's stack.

    memwho.py <who file> <unstripped elf> [<earlier who file>] [--top N] [--depth N]

With an earlier file the difference is shown beside each sum."""
import argparse, bisect, collections, os, pathlib, re, shutil, subprocess

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument("who"); ap.add_argument("elf"); ap.add_argument("before", nargs="?")
ap.add_argument("--top", type=int, default=45); ap.add_argument("--depth", type=int, default=3)
a = ap.parse_args()

SKIP = re.compile(r"alloc::|core::|std::|hashbrown|__rust|__rdl|Guarded|memwho|log::callers|raw_vec|RawVec|compiler_builtins|^\?\?|_start|pthread|<alloc|<core|<std|finish_grow|^_?_?(m|re|c)alloc|_r$|_malloc_trim|^__|^sem_|^_fini|^memcpy|^memset|_unlock|_lock|small_cache|snap_pool")


def read(path):
    head, small, big = "", [], []
    for l in open(path):
        w = l.split()
        if w[0] == "heap": head = l.strip()
        elif w[0] == "small": small.append((int(w[1]), int(w[2]), int(w[3])))
        else: big.append((int(w[2]), [int(x, 16) for x in w[3:]]))
    return head, small, big


tool = shutil.which("arm-vita-eabi-nm", path=os.pathsep.join([str(pathlib.Path(os.environ.get("VITASDK", "")) / "bin"), os.environ["PATH"]]))
files = [read(a.who)] + ([read(a.before)] if a.before else [])
addrs = sorted({c for f in files for _, cs in f[2] for c in cs})
# From the symbol table: a player's build has no line numbers. (A return address: the call is just before it.)
syms = [l.split(None, 2) for l in subprocess.run([tool, "-n", a.elf], capture_output=True, text=True).stdout.splitlines()]
syms = [(int(s[0], 16), s[2]) for s in syms if len(s) == 3 and s[1] in "tTwW"]
at = [s[0] for s in syms]
raw = {x: syms[bisect.bisect_right(at, (x & ~1) - 2) - 1][1] for x in addrs}
uniq = sorted(set(raw.values()))
plain = subprocess.run([str(pathlib.Path(tool).with_name(pathlib.Path(tool).name.replace("nm", "c++filt")))], input="\n".join(re.sub(r"\.llvm\.\d+$", "", u) for u in uniq), capture_output=True, text=True).stdout.splitlines()
plain = dict(zip(uniq, plain))
names = {x: re.sub(r"\[[0-9a-f]{16}\]|::h[0-9a-f]{16}$", "", plain[raw[x]]) for x in addrs}


def sums(f):
    s = collections.Counter(); n = collections.Counter()
    for size, cs in f[2]:
        own = [names[c] for c in cs if not SKIP.search(names[c])]
        own = [x for i, x in enumerate(own) if i == 0 or x != own[i - 1]]
        k = " < ".join(own[: a.depth]) or "(only the library's)"
        s[k] += size; n[k] += 1
    return s, n


now, count = sums(files[0]); was = sums(files[1])[0] if a.before else {}
print(files[0][0]); print("followed:", round(sum(now.values()) / 2**20, 1), "MiB in", sum(count.values()), "blocks; smaller:", round(sum(s[1] for s in files[0][1]) / 2**20, 1), "MiB", " ".join(f"{s[0]}:{s[1] / 2**20:.1f}" for s in files[0][1]))
if a.before: print("before:", files[1][0], "|", round(sum(was.values()) / 2**20, 1), "MiB; smaller", round(sum(s[1] for s in files[1][1]) / 2**20, 1), "MiB")
keys = sorted(set(now) | set(was), key=lambda k: -(abs(now[k] - was.get(k, 0)) if a.before else now[k]))
for k in keys[: a.top]:
    print(f"{now[k] / 2**20:7.2f} MiB {count[k]:5d}" + (f" {(now[k] - was.get(k, 0)) / 2**20:+7.2f}" if a.before else ""), k[:230])
