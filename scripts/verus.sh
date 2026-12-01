#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
#
# Runs the Verus proofs written into the portable modules (docs/testing.md
# §1.1): `cargo verus focus` in ddengine.
#
# Needs: a Verus release (https://github.com/verus-lang/verus/releases), with
# `verus` and `cargo-verus` on PATH, and the Rust toolchain that release names
# (`verus --version` says which). CI uses VERUS_VERSION in .github/workflows/ci.yml.
#
# Verus reports a proof it cannot finish as a failure, but a time limit
# (DD_VERUS_TIMEOUT, seconds) guards against a solver that does not stop.
set -euo pipefail
cd "$(dirname "$0")/../ddengine"
LIMIT="${DD_VERUS_TIMEOUT:-900}"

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
