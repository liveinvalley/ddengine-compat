// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! The contract between winvnc and ddengine(64).dll, as the consumer (winvnc,
//! and so ddtest) sees it. Written from docs/spec/ultravnc-ddengine-contract.md
//! and deliberately not shared with the ddengine crate: if the DLL's own copy
//! of a name or of the layout were wrong, a shared definition would hide it.

/// Slots in the change ring; the valid indices are 1 ..= MAX_CHANGES_BUF - 1.
pub const MAX_CHANGES_BUF: u32 = 2000;

/// `CHANGES_RECORD`: `ULONG type; RECT rect; POINT point;`
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ChangesRecord {
    pub kind: u32,
    pub rect: [i32; 4],
    pub point: [i32; 2],
}

/// `CHANGES_BUF`: `ULONG counter; CHANGES_RECORD pointrect[MAXCHANGES_BUF];`
#[repr(C)]
pub struct ChangesBuf {
    pub counter: u32,
    pub pointrect: [ChangesRecord; MAX_CHANGES_BUF as usize],
}

const _: () = assert!(size_of::<ChangesRecord>() == 28);
const _: () = assert!(size_of::<ChangesBuf>() == 56004);

// Named objects the DLL creates and winvnc opens after StartW8V2 returned true.
pub const NAME_CHANGES: &str = "{3DA76AC7-62E7-44AF-A8D1-45022044BB3E}";
pub const NAME_BITMAP: &str = "{0E3D996F-B070-4503-9090-198A9DA092D5}";
pub const NAME_SCREEN_EV: &str = "{3BFBA3A0-2133-48B5-B5BD-E58C72853FFB}";
pub const NAME_POINTER_EV: &str = "{3A77E11C-B0B4-40F9-BC8B-D249116A76FE}";

/// The seven exports winvnc resolves with GetProcAddress.
pub const EXPORTS: [&str; 7] = [
    "StartW8",
    "StartW8V2",
    "StopW8",
    "LockW8",
    "UnlockW8",
    "ShowCursorW8",
    "HideCursorW8",
];

/// Records published between two readings of the counter. The index runs
/// 1 ..= MAX_CHANGES_BUF - 1 and wraps back to 1, so a smaller value means one
/// lap. More than one lap between two readings cannot be seen: the result is
/// then a lower bound.
pub fn records_between(prev: u32, cur: u32) -> u32 {
    if cur >= prev {
        cur - prev
    } else {
        (MAX_CHANGES_BUF - 1 - prev) + cur
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_what_winvnc_expects() {
        assert_eq!(size_of::<ChangesRecord>(), 4 + 16 + 8);
        assert_eq!(size_of::<ChangesBuf>(), 4 + 2000 * 28);
        assert_eq!(std::mem::offset_of!(ChangesBuf, pointrect), 4);
        assert_eq!(align_of::<ChangesBuf>(), 4);
    }

    #[test]
    fn records_between_counts_forward_and_across_the_wrap() {
        assert_eq!(records_between(1, 1), 0);
        assert_eq!(records_between(1, 17), 16);
        assert_eq!(records_between(1998, 1999), 1);
        // 1999 is the last index; the next record is written at 1
        assert_eq!(records_between(1999, 1), 1);
        assert_eq!(records_between(1998, 1), 2);
        assert_eq!(records_between(619, 53), 1380 + 53);
    }
}
