#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 ddengine-compat contributors
# See LICENSE for terms.
"""Check that a ddengine DLL exports every function winvnc needs.

usage: python tools/check_exports.py <dll> [<dll> ...]
exit status 0: all DLLs export the full set; 1: something is missing.
"""
import sys

import pefile

REQUIRED = {
    "StartW8", "StartW8V2", "StopW8",
    "LockW8", "UnlockW8", "ShowCursorW8", "HideCursorW8",
}


def exports_of(path):
    pe = pefile.PE(path, fast_load=True)
    pe.parse_data_directories(
        directories=[pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_EXPORT"]])
    if not hasattr(pe, "DIRECTORY_ENTRY_EXPORT"):
        return set()
    return {s.name.decode() for s in pe.DIRECTORY_ENTRY_EXPORT.symbols if s.name}


def main(paths):
    if not paths:
        print(__doc__)
        return 2
    status = 0
    for path in paths:
        try:
            names = exports_of(path)
        except (OSError, pefile.PEFormatError) as e:
            print(f"NG  {path}: {e}")
            status = 1
            continue
        missing = sorted(REQUIRED - names)
        extra = sorted(names - REQUIRED)
        if missing:
            print(f"NG  {path}: missing {', '.join(missing)}")
            status = 1
        else:
            print(f"OK  {path}")
        if extra:
            print(f"    note: extra exports {', '.join(extra)}")
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
