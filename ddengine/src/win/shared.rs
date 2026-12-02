// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! The named objects shared with winvnc for one StartW8V2 .. StopW8: the change
//! ring mapping, the framebuffer mapping and the screen / pointer events
//! (names and layout in `abi.rs`).
//!
//! Rules held by types:
//! - `create` returns a complete session or a `CreateError` saying which step
//!   failed (its `Display` is the log line). There is no half-built session.
//! - Every handle and view closes itself (`OwnedHandle`, `MappedView`), also
//!   when `create` fails part-way.
//! - The two producers are separate values that keep the session alive:
//!   `ChangeRing<SharedSession>` and `FbWriter`. There is exactly one of each
//!   per session (they are created here and not `Clone`). The named objects
//!   themselves can still be shared with a capture thread that did not stop
//!   (docs/known-issues.md KI-11): types cannot see another session's view of
//!   the same mapping.
//! - The framebuffer is written only through `FbWriter::lock`, which takes
//!   the engine's framebuffer lock, and `FbLocked` offers copy operations
//!   instead of a `&mut [u8]`: no Rust reference to this memory ever exists,
//!   so GDI (the cursor DIB) and winvnc touching the same bytes cannot
//!   conflict with one.

use std::fmt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::NonNull;
use std::sync::Arc;

use parking_lot::ReentrantMutexGuard;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::PCWSTR;

use super::util::{wide, win32_code};
use crate::abi::{self, ChangesBuf};
use crate::geometry::{FbGeometry, Inside};
use crate::region::Region;
use crate::ring::{ChangeRing, RingMemory};
use crate::slot::FbLock;

/// Which step of `SharedSession::create` failed; `Display` is the log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateError {
    ChangesMapping(u32),
    ChangesView(ViewError),
    /// The change ring's view cannot hold a `ChangesBuf` (too short or misaligned).
    ChangesLayout,
    FbMapping(u32),
    FbView(ViewError),
    Event(u32),
}

/// Why a view could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewError {
    /// MapViewOfFile or VirtualQuery failed (GetLastError).
    Failed(u32),
    /// The view is shorter than asked for: the named mapping already existed
    /// with a smaller size (CreateFileMapping then returns the existing one).
    TooSmall { have: usize, need: usize },
}

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(e) => write!(f, "failed {e}"),
            Self::TooSmall { have, need } => {
                write!(
                    f,
                    "gave {have} bytes, {need} needed (an older mapping of that name?)"
                )
            }
        }
    }
}

impl fmt::Display for CreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChangesMapping(e) => write!(f, "CreateFileMapping(changes) failed {e}"),
            Self::ChangesView(e) => write!(f, "MapViewOfFile(changes) {e}"),
            Self::ChangesLayout => write!(f, "the change ring's view cannot hold the ring"),
            Self::FbMapping(e) => write!(f, "CreateFileMapping(fb) failed {e}"),
            Self::FbView(e) => write!(f, "MapViewOfFile(fb) {e}"),
            Self::Event(e) => write!(f, "CreateEvent failed {e}"),
        }
    }
}

/// A mapped view with its checked length; unmapped on drop.
struct MappedView {
    region: Region,
}
// SAFETY: a view is plain memory owned by this value; access is governed by
// the types that hand it out (ChangeRing, FbWriter).
unsafe impl Send for MappedView {}
// SAFETY: as above
unsafe impl Sync for MappedView {}

impl MappedView {
    /// Maps the first `len` bytes of the mapping, and checks that the view
    /// really is that long. A named mapping that already existed keeps its
    /// own size, whatever size was asked for when "creating" it, so the
    /// length of a view cannot be taken from the request alone.
    fn map(mapping: &OwnedHandle, len: usize) -> Result<MappedView, ViewError> {
        // SAFETY: valid mapping handle
        let a = unsafe {
            MapViewOfFile(
                HANDLE(mapping.as_raw_handle()),
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                len,
            )
        };
        let base =
            NonNull::new(a.Value.cast::<u8>()).ok_or_else(|| ViewError::Failed(last_error()))?;
        // SAFETY: MapViewOfFile mapped `len` bytes at `base`; the check below
        // confirms the length before the region is handed out, and the view
        // stays mapped until this value is dropped. This is the one place
        // that vouches for the memory (`Region::new`).
        let region = unsafe { Region::new(base, len) };
        let view = MappedView { region }; // unmapped again on every path below
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: `info` is a valid buffer of the size given
        let got = unsafe {
            VirtualQuery(
                Some(base.as_ptr().cast()),
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if got == 0 {
            return Err(ViewError::Failed(last_error()));
        }
        // the pages from `base` on that share its state: the view, rounded up to pages
        if info.RegionSize < len {
            return Err(ViewError::TooSmall {
                have: info.RegionSize,
                need: len,
            });
        }
        Ok(view)
    }
}

impl Drop for MappedView {
    fn drop(&mut self) {
        // SAFETY: base came from MapViewOfFile and is unmapped once.
        let _ = unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.region.base().as_ptr().cast(),
            })
        };
    }
}

fn owned(h: HANDLE) -> OwnedHandle {
    // SAFETY: h is a valid handle that nothing else owns.
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

/// GetLastError as a number, for the log.
fn last_error() -> u32 {
    // SAFETY: no preconditions
    unsafe { GetLastError() }.0
}

/// Creates a named file mapping of `len` bytes; warns when it already existed.
fn create_mapping(name: &str, len: usize, what: &str) -> windows::core::Result<OwnedHandle> {
    let name = wide(name);
    let size = len as u64;
    // SAFETY: valid arguments; the name outlives the call.
    let h = unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            None,
            PAGE_READWRITE,
            (size >> 32) as u32,
            size as u32,
            PCWSTR(name.as_ptr()),
        )
    }?;
    // SAFETY: no preconditions; read right after the successful call
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        dlog!(
            "warning: {} mapping already existed (stale instance?)",
            what
        );
    }
    Ok(owned(h))
}

fn create_event(name: &str) -> windows::core::Result<OwnedHandle> {
    let name = wide(name);
    // SAFETY: valid arguments
    unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) }.map(owned)
}

/// The change ring inside the changes view (`Region::init_changes_buf`).
struct ChangesPtr(NonNull<ChangesBuf>);
// SAFETY: an address into the changes view, which the session owns; access
// is governed by ChangeRing (as for MappedView).
unsafe impl Send for ChangesPtr {}
// SAFETY: as above
unsafe impl Sync for ChangesPtr {}

pub struct SharedSession {
    changes: ChangesPtr,
    // views first: fields drop in declaration order
    _changes_view: MappedView,
    fb_view: MappedView,
    geom: FbGeometry,
    _changes_map: OwnedHandle,
    fb_map: OwnedHandle,
    screen_ev: OwnedHandle,
    pointer_ev: OwnedHandle,
}

// SAFETY: `changes` came from `Region::init_changes_buf` on the changes
// view: long enough and aligned for a ChangesBuf (proved by Kani,
// docs/testing.md §1.2), and mapped for as long as the session lives.
unsafe impl RingMemory for SharedSession {
    fn buf(&self) -> NonNull<ChangesBuf> {
        self.changes.0
    }
}

/// What `SharedSession::create` hands out: the session and its two producers.
pub struct SessionParts {
    pub session: Arc<SharedSession>,
    pub ring: ChangeRing<SharedSession>,
    pub fb: FbWriter,
}

impl SharedSession {
    /// Creates the four named objects. On failure whatever was created is
    /// closed again (by the owned types) and the failed step is returned.
    pub fn create(geom: &FbGeometry, fb_lock: Arc<FbLock>) -> Result<SessionParts, CreateError> {
        let fb_len = geom.bytes();
        let changes_len = size_of::<ChangesBuf>();

        let changes_map = create_mapping(abi::NAME_CHANGES, changes_len, "change ring")
            .map_err(|e| CreateError::ChangesMapping(win32_code(&e)))?;
        let changes_view =
            MappedView::map(&changes_map, changes_len).map_err(CreateError::ChangesView)?;
        // zeroed, counter at 1
        let changes = changes_view
            .region
            .init_changes_buf()
            .map(ChangesPtr)
            .ok_or(CreateError::ChangesLayout)?;

        let fb_map = create_mapping(abi::NAME_BITMAP, fb_len, "framebuffer")
            .map_err(|e| CreateError::FbMapping(win32_code(&e)))?;
        let fb_view = MappedView::map(&fb_map, fb_len).map_err(CreateError::FbView)?;
        fb_view.region.zero();

        let screen_ev =
            create_event(abi::NAME_SCREEN_EV).map_err(|e| CreateError::Event(win32_code(&e)))?;
        let pointer_ev =
            create_event(abi::NAME_POINTER_EV).map_err(|e| CreateError::Event(win32_code(&e)))?;

        let session = Arc::new(SharedSession {
            changes,
            _changes_view: changes_view,
            fb_view,
            geom: *geom,
            _changes_map: changes_map,
            fb_map,
            screen_ev,
            pointer_ev,
        });
        // SAFETY: this is the only ChangeRing made for this session. Known
        // exception (docs/known-issues.md KI-11): a capture thread that did
        // not stop still writes the same named mapping through its own session.
        let ring = unsafe { ChangeRing::new(Arc::clone(&session)) };
        let fb = FbWriter {
            session: Arc::clone(&session),
            lock: fb_lock,
        };
        Ok(SessionParts { session, ring, fb })
    }

    /// The framebuffer mapping, for a DIB section on the same memory.
    pub fn fb_mapping(&self) -> HANDLE {
        HANDLE(self.fb_map.as_raw_handle())
    }
    pub fn screen_event(&self) -> HANDLE {
        HANDLE(self.screen_ev.as_raw_handle())
    }
    pub fn pointer_event(&self) -> HANDLE {
        HANDLE(self.pointer_ev.as_raw_handle())
    }
}

/// The single writer of the shared framebuffer.
pub struct FbWriter {
    session: Arc<SharedSession>,
    lock: Arc<FbLock>,
}

impl FbWriter {
    /// Takes the framebuffer lock (the one LockW8 takes) for writing.
    pub fn lock(&mut self) -> FbLocked<'_> {
        FbLocked {
            _guard: self.lock.lock(),
            fb: self.session.fb_view.region,
            geom: self.session.geom,
        }
    }
}

/// Proof that the framebuffer lock is held; the only way to write the
/// framebuffer. Functions that must run under the lock take `&mut FbLocked`.
pub struct FbLocked<'a> {
    _guard: ReentrantMutexGuard<'a, ()>,
    fb: Region, // the framebuffer view: at least geom.bytes() long
    geom: FbGeometry,
}

impl FbLocked<'_> {
    /// Copies the rows of `r` from `src` (a framebuffer-sized buffer, the
    /// clean copy) into the shared framebuffer.
    pub fn copy_rows_from(&mut self, src: &[u8], r: &Inside) {
        assert_eq!(*r.geometry(), self.geom, "framebuffer geometry mismatch");
        for y in r.rows() {
            let Some(range) = r.row_range(y) else {
                continue;
            };
            let row = &src[range.clone()]; // bounds-checked against src
            // The lock is held. `write` checks the row against the view's
            // length: it fits, because the range ends within geom.bytes()
            // (`Inside::row_range`, proved by Verus) and the view is at least
            // that long (`MappedView::map`).
            if !self.fb.write(range.start, row) {
                dlog!("a framebuffer row lies outside the view, not copied");
                return;
            }
        }
    }
}
