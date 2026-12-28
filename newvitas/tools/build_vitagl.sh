#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds vitaGL with the port's options: build_vitagl.sh <vitaGL source> <out folder> [vita3k]
# ($VITASDK must be set). The source is copied, never changed. build_vpk.py --vitagl <out folder>
# links it instead of the SDK's.
set -euo pipefail
src="$1"; out="$2"; here="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$VITASDK/bin:$PATH"
flags=(NO_DEBUG=1 HAVE_SHADER_CACHE=1 HAVE_VERTEX_LAYOUT_CACHE=1 HAVE_SHARK_LOG=1)
[[ "${3:-}" == vita3k ]] && flags+=(HAVE_VITA3K_SUPPORT=1)
mkdir -p "$out/build"
cp -r "$src/source" "$src/Makefile" "$out/build/"
grep -rq "vglForceAllocAligned" "$src/source" || cp "$here/vitagl/nvv_alloc.c" "$out/build/source/"
# Uniforms of frames still being drawn are never overwritten (see the patch).
patch --batch --forward -p1 -d "$out/build" < "$here/vitagl/uniform_ring.patch"
# The compiled shaders of a start in one file (nvv_shader_pack.c).
cp "$here/vitagl/nvv_shader_pack.c" "$out/build/source/"
patch --batch --forward -p1 -d "$out/build" < "$here/vitagl/shader_pack.patch"
# Going back to a blend state a program was drawn with before asks nothing of the shader patcher.
patch --binary --batch --forward -p1 -d "$out/build" < "$here/vitagl/blend_cache.patch"
# A vertex layout known from one buffer is not worked out again for the next one.
patch --binary --batch --forward -p1 -d "$out/build" < "$here/vitagl/layout_cache.patch"
# A shader that does not compile is tried again, then told of; nothing of it is kept.
patch --binary --batch --forward -p1 -d "$out/build" < "$here/vitagl/failed_shader.patch"
# Out of memory, it waits for the collector itself and not a second each time.
patch --binary --batch --forward -p1 -d "$out/build" < "$here/vitagl/quick_collection.patch"
# With four pictures the graphics chip may be a frame further behind: what it still draws with is kept as long.
patch --binary --batch --forward -p1 -d "$out/build" < "$here/vitagl/four_pictures.patch"
# An older vitashark has no shader association path; the game never sets one.
if ! grep -q "shark_set_shader_association_path" "$VITASDK/arm-vita-eabi/include/vitashark.h"; then
    echo 'void shark_set_shader_association_path(const char *path) { (void)path; }' > "$out/build/source/nvv_shark.c"
    sed -i '1i void shark_set_shader_association_path(const char *path);' "$out/build/source/vgl.c"
fi
make -C "$out/build" -j8 "${flags[@]}"
cp "$out/build/libvitaGL.a" "$out/"
