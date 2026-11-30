#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Runs once after the container is created.
# Adds the Windows targets to the Rust toolchain, installs the pinned Python
# tools into a venv (PEP 668 safe) and runs the cross-build check.
set -euo pipefail

cd "$(dirname "$0")/.."

rustup component add clippy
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
