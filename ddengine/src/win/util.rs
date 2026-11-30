// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Small conversions at the Windows boundary.

use windows::Win32::Foundation::RECT;

use crate::geometry::{Rect, Space};

/// The Win32 error code inside an HRESULT_FROM_WIN32 (what GetLastError()
/// would give, and what the log shows); other HRESULTs are returned unchanged.
pub fn win32_code(e: &windows::core::Error) -> u32 {
    let h = e.code().0 as u32;
    if h & 0xFFFF_0000 == 0x8007_0000 {
        h & 0xFFFF
    } else {
        h
    }
}

/// The HRESULT as an unsigned value, for `0x{:08x}` in the log.
pub fn hr(e: &windows::core::Error) -> u32 {
    e.code().0 as u32
}

/// A RECT from Windows, declared to be in the coordinate system `S`.
/// This is the one place where the caller states which system a RECT is in.
pub fn rect_in<S: Space>(r: RECT) -> Rect<S> {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

/// NUL-terminated UTF-16 for the W APIs.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 up to the first NUL, for the log.
pub fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

impl crate::deadline::Tick {
    /// The current GetTickCount() reading.
    pub fn now() -> Self {
        // SAFETY: GetTickCount has no preconditions.
        Self(unsafe { windows::Win32::System::SystemInformation::GetTickCount() })
    }
}
