// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Captures part of the screen with GDI (BitBlt) into the caller's "clean"
//! buffer. Fills the buffer before Desktop Duplication delivers its first
//! frame (ADR-0004) and polls outputs that cannot be duplicated. Reads the
//! screen of the calling thread's desktop.
//!
//! Not `Send` (capture thread only); the DIB is freed by `Drop` on that thread.

use std::marker::PhantomData;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    SRCCOPY, SelectObject,
};

use super::util::win32_code;
use crate::geometry::{self, Dirty, FbGeometry, Inside};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GdiMode {
    Overwrite, // copy the whole rect into clean and report it as changed
    DiffTiles, // compare TILE_PX tiles against clean and report only differing tiles
}

pub const TILE_PX: i32 = 64;

/// A framebuffer-sized 32bpp top-down DIB selected into a memory DC.
pub(super) struct Dib {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}

impl Dib {
    /// `section`: a file mapping to place the bits on (the cursor overlay), or
    /// None for private memory.
    pub fn create(
        fb: &FbGeometry,
        section: Option<windows::Win32::Foundation::HANDLE>,
    ) -> windows::core::Result<Dib> {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: fb.width(),
                biHeight: -fb.height(), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: plain GDI calls with valid arguments; every object created
        // here is owned by the returned Dib (or freed on the error path).
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let mut bits = std::ptr::null_mut();
            let bmp = match CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, section, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let old = SelectObject(dc, bmp.into());
            Ok(Dib {
                dc,
                bmp,
                old,
                bits: bits.cast(),
                len: fb.bytes(),
            })
        }
    }

    /// The DIB's pixels (valid until drop). Only for the private-memory DIB.
    fn bits(&self) -> &[u8] {
        // SAFETY: CreateDIBSection returned `len` bytes owned by the bitmap.
        unsafe { std::slice::from_raw_parts(self.bits, self.len) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: objects owned by this value
        unsafe {
            if !self.old.is_invalid() {
                SelectObject(self.dc, self.old);
            }
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

pub struct GdiCapturer {
    dib: Option<Dib>,
    _thread_bound: PhantomData<*const ()>,
}

impl Default for GdiCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl GdiCapturer {
    pub fn new() -> Self {
        Self {
            dib: None,
            _thread_bound: PhantomData,
        }
    }

    /// Captures `r` into `clean` (laid out as `r`'s framebuffer) and marks the
    /// changed rects in `changed`. Returns false when GDI failed (nothing
    /// written; logged).
    pub fn capture(
        &mut self,
        r: &Inside,
        mode: GdiMode,
        clean: &mut [u8],
        changed: &mut Dirty,
    ) -> bool {
        let fb = r.geometry();
        if self.dib.is_none() {
            match Dib::create(fb, None) {
                Ok(d) => self.dib = Some(d),
                Err(e) => {
                    dlog!("CreateDIBSection(gdi) failed {}", win32_code(&e));
                    return false;
                }
            }
        }
        let Some(dib) = &self.dib else { return false };
        let rc = r.rect();
        let src = fb.to_desktop(rc);
        // SAFETY: plain GDI calls; the screen DC is released before returning.
        let ok = unsafe {
            let scr = GetDC(None); // DC of this thread's (= input) desktop
            if scr.is_invalid() {
                return false;
            }
            let ok = BitBlt(
                dib.dc,
                rc.left,
                rc.top,
                rc.width(),
                rc.height(),
                Some(scr),
                src.left,
                src.top,
                SRCCOPY | CAPTUREBLT,
            );
            ReleaseDC(None, scr);
            ok
        };
        if let Err(e) = ok {
            dlog!("BitBlt failed {}", win32_code(&e));
            return false;
        }
        // SAFETY: no preconditions
        let _ = unsafe { GdiFlush() };

        let bits = dib.bits();
        match mode {
            GdiMode::Overwrite => {
                if !geometry::copy_rows(clean, bits, r) {
                    dlog!("gdi: a buffer is smaller than the framebuffer, nothing copied");
                    return false;
                }
                changed.mark(*r);
            }
            GdiMode::DiffTiles => {
                for t in geometry::diff_tiles(clean, bits, r, TILE_PX) {
                    if !geometry::copy_rows(clean, bits, &t) {
                        dlog!("gdi: a buffer is smaller than the framebuffer, nothing copied");
                        return false;
                    }
                    changed.mark(t);
                }
            }
        }
        true
    }
}
