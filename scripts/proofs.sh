#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Runs the Kani proofs of the portable modules (docs/testing.md §1.1).
#
#   scripts/proofs.sh            all three sets
#   scripts/proofs.sh base       the proofs plain `cargo kani` can do
#   scripts/proofs.sh z3         geometry::z3_proofs (function contract, z3)
#   scripts/proofs.sh arrays     ring::wide_proofs (CBMC's array theory)
#
# Needs: Kani 0.68.0 (cargo install --locked kani-verifier --version 0.68.0 &&
# cargo kani setup). For `z3`: z3 on PATH (pip install z3-solver==5.4.1.0).
#
# A proof that has stopped working usually does not fail, it stops finishing
# (a factor order changed, plain z3 instead of the wrapper). Each set therefore
# runs under a time limit (DD_PROOFS_TIMEOUT, seconds), far above what it needs.
set -euo pipefail
cd "$(dirname "$0")/.."
LIMIT="${DD_PROOFS_TIMEOUT:-900}"   # seconds per set

# GNU timeout (gtimeout on macOS with coreutils); without it there is no limit.
TIMEOUT=()
if command -v timeout >/dev/null; then TIMEOUT=(timeout -k 10 "$LIMIT")
elif command -v gtimeout >/dev/null; then TIMEOUT=(gtimeout -k 10 "$LIMIT")
else echo "proofs: no timeout command found; a proof that hangs will not be stopped" >&2
fi

run() {  # label, then the cargo kani arguments
  local label=$1 rc=0; shift
  echo "proofs ($label)..."
  "${TIMEOUT[@]}" cargo kani -p ddengine "$@" || rc=$?
  case $rc in
    0) ;;
    124|137) echo "proofs ($label): NO RESULT within $LIMIT s (a proof stopped finishing; see docs/testing.md §1.1)" >&2; exit 1 ;;
    *) echo "proofs ($label): FAILED (exit $rc)" >&2; exit 1 ;;
  esac
}

set_base() { run base; }
set_z3() {
  local shim="$PWD/tools/z3-intblast"
  [ -x "$shim/z3" ] || { echo "proofs (z3): $shim/z3 is missing or not executable" >&2; exit 1; }
  # the wrapper finds the real z3 as the next one on PATH
  PATH="$shim:$PATH" z3 --version >/dev/null || { echo "proofs (z3): z3 not found on PATH" >&2; exit 1; }
  PATH="$shim:$PATH" run z3 --features proofs-extra \
    --harness geometry::z3_proofs -Z function-contracts -Z stubbing
}
set_arrays() {
  run arrays --features proofs-extra --harness ring::wide_proofs \
    -Z unstable-options --cbmc-args --arrays-uf-always
}

case "${1:-all}" in
  base) set_base ;;
  z3) set_z3 ;;
  arrays) set_arrays ;;
  all) set_base; set_z3; set_arrays ;;
  *) echo "usage: $0 [base|z3|arrays|all]" >&2; exit 2 ;;
esac
echo "proofs OK"
