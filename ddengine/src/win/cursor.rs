// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Draws the mouse cursor into the shared framebuffer (through a DIB section
//! on the same file mapping), remembers where it was drawn and erases it again
//! by restoring those pixels from the clean copy.
//!
//! Rules held by types:
//! - The DIB keeps the framebuffer mapping alive (`Arc<SharedSession>`), so
//!   the mapping cannot go while GDI can still draw into it.
//! - `drawn: Option<Inside>`: there is no rect to read while nothing is drawn,
//!   and the erase needs no clipping (the rect is proven inside).
//! - `draw` / `erase` take `&mut FbLocked`: they cannot be called without the
//!   framebuffer lock.
//! - Not `Send` (capture thread only).

use std::sync::Arc;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GdiFlush, GetObjectW, HGDIOBJ};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HCURSOR, HICON, ICONINFO,
};

use super::gdi::Dib;
use super::shared::{FbLocked, SharedSession};
use super::util::win32_code;
use crate::geometry::{Desktop, FbGeometry, Inside, Rect};

pub struct Poll {
    pub ci: CURSORINFO,
    pub shape_changed: bool, // hCursor differs from the previous poll
    pub moved: bool,         // position differs from the previous poll
}

struct OverlayDib {
    dib: Dib,
    _mapping: Arc<SharedSession>, // the DIB's bits live on this mapping
}

pub struct CursorOverlay {
    dib: Option<OverlayDib>, // None: overlay unavailable (harmless)
    fb: FbGeometry,
    drawn: Option<Inside>,
    last_cursor: HCURSOR,
    last_pos: POINT,
}

impl CursorOverlay {
    /// Creates the DIB section on the session's framebuffer mapping. When that
    /// fails (logged) the overlay is disabled but harmless.
    pub fn new(session: &Arc<SharedSession>, fb: FbGeometry) -> Self {
        let dib = match Dib::create(&fb, Some(session.fb_mapping())) {
            Ok(dib) => Some(OverlayDib {
                dib,
                _mapping: Arc::clone(session),
            }),
            Err(e) => {
                dlog!("cursor overlay DIB unavailable ({})", win32_code(&e));
                None
            }
        };
        Self {
            dib,
            fb,
            drawn: None,
            last_cursor: HCURSOR::default(),
            last_pos: POINT {
                x: -100000,
                y: -100000,
            },
        }
    }

    pub fn available(&self) -> bool {
        self.dib.is_some()
    }
    pub fn drawn(&self) -> bool {
        self.drawn.is_some()
    }
    /// Cursor handles from a previous desktop are meaningless: force shape_changed.
    pub fn forget_cursor(&mut self) {
        self.last_cursor = HCURSOR::default();
    }

    /// GetCursorInfo plus the comparison with the previous poll. None when the
    /// call failed (nothing updated).
    pub fn poll_cursor(&mut self) -> Option<Poll> {
        let mut ci = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: cbSize is set
        unsafe { GetCursorInfo(&mut ci) }.ok()?;
        let p = Poll {
            ci,
            shape_changed: ci.hCursor != self.last_cursor,
            moved: ci.ptScreenPos.x != self.last_pos.x || ci.ptScreenPos.y != self.last_pos.y,
        };
        self.last_cursor = ci.hCursor;
        self.last_pos = ci.ptScreenPos;
        Some(p)
    }

    /// Draws ci.hCursor at its hotspot-corrected position. Returns the drawn
    /// rect (clipped to the framebuffer) when any part is inside it.
    pub fn draw(&mut self, _locked: &mut FbLocked<'_>, ci: &CURSORINFO) -> Option<Inside> {
        let od = self.dib.as_ref()?;
        let icon = HICON(ci.hCursor.0);
        let mut ii = ICONINFO::default();
        // SAFETY: valid out-parameter; the two bitmaps it returns are ours to delete
        unsafe { GetIconInfo(icon, &mut ii) }.ok()?;
        let (mut cw, mut ch) = (32, 32);
        let mut bm = BITMAP::default();
        let obj = |h: HGDIOBJ, bm: &mut BITMAP| {
            // SAFETY: bm is a BITMAP-sized out-parameter
            !h.is_invalid()
                && unsafe {
                    GetObjectW(
                        h,
                        size_of::<BITMAP>() as i32,
                        Some((bm as *mut BITMAP).cast()),
                    )
                } != 0
        };
        if obj(ii.hbmColor.into(), &mut bm) {
            (cw, ch) = (bm.bmWidth, bm.bmHeight);
        } else if obj(ii.hbmMask.into(), &mut bm) {
            (cw, ch) = (bm.bmWidth, bm.bmHeight / 2);
        }
        // SAFETY: GetIconInfo handed us these bitmaps
        unsafe {
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor.into());
            }
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask.into());
            }
        }
        let x = ci.ptScreenPos.x - ii.xHotspot as i32;
        let y = ci.ptScreenPos.y - ii.yHotspot as i32;
        let at = self.fb.to_fb(Rect::<Desktop>::new(x, y, x + cw, y + ch));
        let clipped = self.fb.clip(at)?;
        // SAFETY: the DIB's DC is valid; the lock is held (`_locked`)
        unsafe {
            let _ = DrawIconEx(od.dib.dc, at.left, at.top, icon, 0, 0, 0, None, DI_NORMAL);
            let _ = GdiFlush();
        }
        self.drawn = Some(clipped);
        Some(clipped)
    }

    /// When drawn: copies the pixels under the cursor from `clean` to the
    /// framebuffer, marks it undrawn and returns the erased rect.
    pub fn erase(&mut self, locked: &mut FbLocked<'_>, clean: &[u8]) -> Option<Inside> {
        let r = self.drawn.take()?;
        locked.copy_rows_from(clean, &r);
        Some(r)
    }

    /// Same, but only when the drawn cursor overlaps `r`: the owner has just
    /// overwritten `r` from `clean`, which wiped part of the cursor.
    pub fn erase_if_overlapping(
        &mut self,
        r: &Inside,
        locked: &mut FbLocked<'_>,
        clean: &[u8],
    ) -> Option<Inside> {
        self.drawn?.intersect(&r.rect())?;
        self.erase(locked, clean)
    }
}
