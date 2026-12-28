#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds out/Fallout-New-Vegas.vpk on Linux or WSL: tools/build_vpk.py with the VitaSDK of
# ../vita-env.sh (or $VITASDK). That script alone decides what goes into the package: only
# The port's own pictures, never what lies in static/sce_sys, unless --local-art is given.
#   bash ./newvitas/build-vpk.sh [options of build_vpk.py]
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
[[ -f "$here/../vita-env.sh" ]] && source "$here/../vita-env.sh"
# Build on the Linux filesystem: much faster than /mnt/c.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/fnv-target}"
exec python3 "$here/tools/build_vpk.py" "$@"
