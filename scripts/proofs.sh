#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Runs the Kani proofs of the portable modules (docs/testing.md §1.1):
# `cargo kani -p ddengine` under a time limit.
#
# Needs: Kani 0.68.0 (cargo install --locked kani-verifier --version 0.68.0 &&
# cargo kani setup).
#
# A proof that has stopped working usually does not fail, it stops finishing
# (for instance when the factors of a product it follows are swapped). Hence
# the time limit (DD_PROOFS_TIMEOUT, seconds), far above what the proofs need.
set -euo pipefail
cd "$(dirname "$0")/.."
LIMIT="${DD_PROOFS_TIMEOUT:-900}"

# GNU timeout (gtimeout on macOS with coreutils); without it there is no limit.
TIMEOUT=()
if command -v timeout >/dev/null; then TIMEOUT=(timeout -k 10 "$LIMIT")
elif command -v gtimeout >/dev/null; then TIMEOUT=(gtimeout -k 10 "$LIMIT")
else echo "proofs: no timeout command found; a proof that hangs will not be stopped" >&2
fi

rc=0
"${TIMEOUT[@]}" cargo kani -p ddengine "$@" || rc=$?
case $rc in
  0) echo "proofs OK" ;;
  124|137) echo "proofs: NO RESULT within $LIMIT s (a proof stopped finishing; see docs/testing.md §1.1)" >&2; exit 1 ;;
  *) echo "proofs: FAILED (exit $rc)" >&2; exit 1 ;;
esac
