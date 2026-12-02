#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Build check from Linux, macOS or the dev container: unit tests and clippy on
# this host, clippy on the Windows modules (when the x86_64-pc-windows-gnu
# target is installed), then the DLL and ddtest for Windows, x64 and x86 (cross-linked
# with zig through cargo-zigbuild), and the export check. Output: out/.
#
# Needs: a rustup toolchain with clippy, python3 with ziglang, cargo-zigbuild
# and pefile (pip install -r .devcontainer/requirements.txt).
# Windows targets: either installed (rustup target add x86_64-pc-windows-gnu
# i686-pc-windows-gnu) or, when a target is missing, the standard library is
# built from source (needs the rust-src component; chosen automatically, or
# forced with DD_BUILD_STD=1).
#
# It does NOT test DXGI behaviour: that needs a real Windows session
# (docs/testing.md). The files in out/ are for checking only; released files
# are built by GitHub Actions with the MSVC targets (docs/releasing.md).
set -euo pipefail
cd "$(dirname "$0")/.."
PY="${PYTHON:-python3}"
OUT=out
TARGET_DIR="${CARGO_TARGET_DIR:-target}"  # where cargo puts its output
mkdir -p "$OUT"

echo "unit tests + clippy (host)..."
cargo test -q
cargo clippy -q --all-targets -- -D warnings

# The Windows modules are not compiled for this host, so clippy above does
# not see them; lint them for a Windows target when one is installed (CI
# does it with the MSVC target either way).
if rustup target list --installed | grep -qx x86_64-pc-windows-gnu; then
  echo "clippy (Windows modules)..."
  cargo clippy -q --all-targets --target x86_64-pc-windows-gnu -- -D warnings
else
  echo "clippy (Windows modules): skipped, x86_64-pc-windows-gnu is not installed" >&2
fi

build() {  # rust-target dll-name exe-name
  local extra=()
  if [ "${DD_BUILD_STD:-0}" = 1 ] || ! rustup target list --installed | grep -qx "$1"; then
    export RUSTC_BOOTSTRAP=1
    extra=(-Zbuild-std=std,panic_unwind)
  fi
  cargo zigbuild -q --release --target "$1" "${extra[@]}"
  cp "$TARGET_DIR/$1/release/ddengine.dll" "$OUT/$2"
  cp "$TARGET_DIR/$1/release/ddtest.exe" "$OUT/$3"
}

build x86_64-pc-windows-gnu ddengine64.dll ddtest64.exe
build i686-pc-windows-gnu   ddengine.dll   ddtest32.exe

"$PY" tools/check_exports.py "$OUT/ddengine64.dll" "$OUT/ddengine.dll"
echo "cross-build OK: $OUT/"
