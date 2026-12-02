#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Installs the proof tools at the versions this project pins (docs/testing.md
# §1.1 and §1.2). This file is the one place that names those versions; CI
# and the dev container both run it.
#
#   scripts/install-proof-tools.sh            # Verus and Kani
#   scripts/install-proof-tools.sh verus      # only one of them
#   scripts/install-proof-tools.sh kani
#
# Verus: the pinned release from GitHub, checked against its SHA-256, unpacked
# under $DD_TOOLS_DIR (default ~/tools) with a link `verus` to it, and the
# Rust toolchain that release names. Put $DD_TOOLS_DIR/verus on PATH, or let
# scripts/verus.sh find it there.
# Kani: `cargo install`, then `cargo kani setup` (which downloads its own
# toolchain and CBMC).
#
# Needs: rustup and cargo, curl, unzip, sha256sum (shasum on macOS is not
# handled: Linux on x86-64 or arm64 only). Does nothing for a tool that is
# already there at the pinned version.
set -euo pipefail

VERUS_VERSION=0.2026.11.29.f823b28
VERUS_SHA256_x86=1cb9ec46bb68674a46697f1abb50b2471eda7bd91604cc5fca616821678acb16
VERUS_SHA256_arm64=04d4734090552428266cf1b15435f0b604603c4b9ec02dbb1dd1120e62bc3e09
KANI_VERSION=0.68.0

TOOLS="${DD_TOOLS_DIR:-$HOME/tools}"

install_verus() {
  local arch sha
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) arch=x86; sha=$VERUS_SHA256_x86 ;;
    Linux-aarch64|Linux-arm64) arch=arm64; sha=$VERUS_SHA256_arm64 ;;
    *) echo "install-proof-tools: no pinned Verus build for $(uname -s) $(uname -m);" \
            "get release $VERUS_VERSION from https://github.com/verus-lang/verus/releases" >&2
       return 1 ;;
  esac
  local dir="$TOOLS/verus-$arch-linux"
  if [ -x "$dir/verus" ] && grep -q "\"$VERUS_VERSION\"" "$dir/version.json" 2>/dev/null; then
    echo "verus $VERUS_VERSION: already in $dir"
  else
    local zip="verus-$VERUS_VERSION-$arch-linux.zip" tmp
    tmp="$(mktemp -d)"
    echo "verus $VERUS_VERSION: downloading $zip"
    curl -sSfL -o "$tmp/$zip" \
      "https://github.com/verus-lang/verus/releases/download/release%2F$VERUS_VERSION/$zip"
    echo "$sha  $tmp/$zip" | sha256sum -c - >/dev/null
    mkdir -p "$TOOLS"
    rm -rf "$dir"
    unzip -q "$tmp/$zip" -d "$TOOLS"
    rm -rf "$tmp"
  fi
  ln -sfn "$dir" "$TOOLS/verus"
  # the Rust toolchain this release was built for, e.g. "1.100.0-x86_64-unknown-linux-gnu"
  local toolchain
  toolchain="$(sed -n 's/.*"toolchain": *"\([0-9][0-9.]*\)-.*/\1/p' "$dir/version.json")"
  if [ -z "$toolchain" ]; then
    echo "install-proof-tools: cannot read the toolchain from $dir/version.json" >&2
    return 1
  fi
  if ! rustup toolchain list | grep "^$toolchain-" >/dev/null; then
    rustup toolchain install "$toolchain" --profile minimal
  fi
  echo "verus: $TOOLS/verus (Rust $toolchain)"
}

install_kani() {
  # (read into a variable first: cargo-kani panics when its pipe closes early)
  local have
  have="$(cargo kani --version 2>/dev/null || true)"
  if [[ "$have" == *" $KANI_VERSION "* ]]; then
    echo "kani $KANI_VERSION: already installed"
  else
    echo "kani $KANI_VERSION: installing (a few minutes)"
    cargo install --quiet --locked kani-verifier --version "$KANI_VERSION"
  fi
  cargo kani setup >/dev/null 2>&1 || cargo kani setup
  have="$(cargo kani --version)"
  echo "kani: ${have%%$'\n'*}"
}

[ $# -gt 0 ] || set -- verus kani
for tool in "$@"; do
  case "$tool" in
    verus) install_verus ;;
    kani) install_kani ;;
    *) echo "usage: $0 [verus] [kani]" >&2; exit 2 ;;
  esac
done
