#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Runs the Verus proofs written into the portable modules (docs/testing.md
# §1.1): `cargo verus focus` in ddengine.
#
# Needs: Verus at the pinned version, with the Rust toolchain its release
# names: scripts/install-proof-tools.sh verus. `verus` and `cargo-verus` are
# taken from PATH, or from where that script puts them ($DD_TOOLS_DIR/verus,
# default ~/tools/verus).
#
# Verus reports a proof it cannot finish as a failure, but a time limit
# (DD_VERUS_TIMEOUT, seconds) guards against a solver that does not stop.
set -euo pipefail
cd "$(dirname "$0")/../ddengine"
LIMIT="${DD_VERUS_TIMEOUT:-900}"

VERUS_DIR="${DD_TOOLS_DIR:-$HOME/tools}/verus"
if ! command -v cargo-verus >/dev/null && [ -x "$VERUS_DIR/cargo-verus" ]; then
  PATH="$VERUS_DIR:$PATH"
fi
if ! command -v cargo-verus >/dev/null; then
  echo "verus: cargo-verus not found; run scripts/install-proof-tools.sh verus" >&2
  exit 1
fi

TIMEOUT=()
if command -v timeout >/dev/null; then TIMEOUT=(timeout -k 10 "$LIMIT")
elif command -v gtimeout >/dev/null; then TIMEOUT=(gtimeout -k 10 "$LIMIT")
else echo "verus: no timeout command found; a proof that hangs will not be stopped" >&2
fi

rc=0
"${TIMEOUT[@]}" cargo verus focus "$@" || rc=$?
case $rc in
  0) echo "verus OK" ;;
  124|137) echo "verus: NO RESULT within $LIMIT s" >&2; exit 1 ;;
  *) echo "verus: FAILED (exit $rc)" >&2; exit 1 ;;
esac
