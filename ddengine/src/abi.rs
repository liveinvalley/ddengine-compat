// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Binary contract between UltraVNC winvnc.exe and ddengine(64).dll
//! (described in docs/spec/ultravnc-ddengine-contract.md).
//!
//! Everything here is fixed by winvnc: values, layout and names must not
//! change. The layout is pinned with compile-time assertions (the type system
//! cannot help: the contract lives in another program). No unsafe code: the
//! memory itself is handled by `ring` and `win::shared`.

#![forbid(unsafe_code)]

use vstd::prelude::*;

/// Number of slots in the change ring; valid indices are 1 .. MAX_CHANGES_BUF-1.
#[verus_verify]
pub const MAX_CHANGES_BUF: u32 = 2000;

/// Record types understood by winvnc (`ChangesRecord::kind`).
#[verus_verify]
#[allow(dead_code)]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordType {
    ScreenScreen = 11, // copyrect: rect = destination, point = delta
    Blit = 12,
    SolidFill = 13,
    Blend = 14,
    Trans = 15,
    Plg = 17,
    TextOut = 18,
    PointerChange = 19,
}

/// `RECT` as laid out in the shared memory.
#[verus_verify]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbiRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// `POINT` as laid out in the shared memory.
#[verus_verify]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbiPoint {
    pub x: i32,
    pub y: i32,
}

#[verus_verify]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangesRecord {
    pub kind: u32, // RecordType
    pub rect: AbiRect,
    pub point: AbiPoint,
}

// Opaque to Verus: only `ring`'s unverified code (proved by Kani) touches it.
#[verus_verify(external_body)]
#[repr(C)]
pub struct ChangesBuf {
    pub counter: u32,
    pub pointrect: [ChangesRecord; MAX_CHANGES_BUF as usize],
}

const _: () = assert!(
    size_of::<ChangesRecord>() == 28,
    "ABI layout: record is 4 + 16 + 8 bytes, unpadded"
);
const _: () = assert!(
    std::mem::offset_of!(ChangesBuf, pointrect) == 4,
    "ABI layout: records follow the counter directly"
);
const _: () = assert!(
    size_of::<ChangesBuf>() == 4 + 28 * MAX_CHANGES_BUF as usize,
    "ABI layout: 56004 bytes"
);
const _: () = assert!(size_of::<ChangesBuf>() == 56004);

// Object names (no "Global\\" prefix: same process, session-local namespace)
pub const NAME_CHANGES: &str = "{3DA76AC7-62E7-44AF-A8D1-45022044BB3E}";
pub const NAME_BITMAP: &str = "{0E3D996F-B070-4503-9090-198A9DA092D5}";
pub const NAME_SCREEN_EV: &str = "{3BFBA3A0-2133-48B5-B5BD-E58C72853FFB}";
pub const NAME_POINTER_EV: &str = "{3A77E11C-B0B4-40F9-BC8B-D249116A76FE}";

/// winvnc's hidden window (NUL-terminated for FindWindowA) and its messages.
pub const SINK_CLASS: &[u8] = b"WinVNC desktop sink\0";
pub const WM_APP: u32 = 0x8000;
pub const WM_RESTART: u32 = WM_APP + 10;
#[allow(dead_code)]
pub const WM_POINTER: u32 = WM_APP + 11;
#[allow(dead_code)]
pub const WM_SCREEN: u32 = WM_APP + 12;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_layout_matches_winvnc() {
        assert_eq!(size_of::<ChangesRecord>(), 28);
        assert_eq!(size_of::<ChangesBuf>(), 4 + 28 * MAX_CHANGES_BUF as usize);
        assert_eq!(size_of::<ChangesBuf>(), 56004);
        assert_eq!(RecordType::Blit as u32, 12);
        assert_eq!(WM_RESTART, 0x8000 + 10);
        assert_eq!(*SINK_CLASS.last().unwrap(), 0);
    }
}
