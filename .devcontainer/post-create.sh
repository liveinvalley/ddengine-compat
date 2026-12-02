#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Runs once after the container is created.
# Adds the Windows targets to the Rust toolchain, installs the pinned Python
# tools into a venv (PEP 668 safe) and the pinned proof tools (Verus, Kani),
# then runs the cross-build check and the proofs.
# DD_SKIP_PROOF_TOOLS=1 leaves the proof tools out (Kani takes a few minutes
# to install); scripts/install-proof-tools.sh adds them later.
set -euo pipefail

cd "$(dirname "$0")/.."

rustup component add clippy rustfmt
rustup target add x86_64-pc-windows-gnu i686-pc-windows-gnu

VENV="$HOME/.venv"
if [ ! -x "$VENV/bin/python" ]; then
  python3 -m venv "$VENV"
fi
"$VENV/bin/python" -m pip install --quiet --upgrade pip
"$VENV/bin/python" -m pip install --quiet -r .devcontainer/requirements.txt

echo "toolchain:"
rustc --version
"$VENV/bin/python" -m ziglang version
if command -v gh >/dev/null 2>&1; then
  gh --version | head -1
else
  echo "gh: not found (the github-cli feature installs it)"
fi

echo "running cross-build check..."
PATH="$VENV/bin:$PATH" PYTHON="$VENV/bin/python" ./scripts/build-cross.sh

if [ "${DD_SKIP_PROOF_TOOLS:-0}" = 1 ]; then
  echo "proof tools: skipped (DD_SKIP_PROOF_TOOLS=1)"
else
  echo "installing the proof tools..."
  ./scripts/install-proof-tools.sh
  echo "running the proofs..."
  ./scripts/verus.sh
  ./scripts/kani.sh
fi
