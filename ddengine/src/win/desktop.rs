// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Follows the *input desktop* (Default / Winlogon / Screen-saver) for the
//! calling thread (ADR-0003).
//!
//! Rules held by types:
//! - `InputDesktop` is not `Send`: the desktop assignment belongs to one
//!   thread.
//! - Going back to the original desktop happens in `Drop`. Because the value
//!   cannot leave its thread, `Drop` is guaranteed to run on the owning
//!   thread, also when the capture thread ends by a panic.
//! - The current desktop and its name are one value (`Current`): there is no
//!   name without a handle.

use std::marker::PhantomData;

use windows::Win32::Foundation::{GENERIC_ALL, HANDLE};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetThreadDesktop,
    GetUserObjectInformationW, HDESK, OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;

use super::util::{from_wide, win32_code};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachResult {
    NoChange, // the thread is already on the input desktop
    Switched, // the thread now runs on the input desktop; the caller must drop
    // what it created on the previous one
    Failed, // could not open, name or switch to the input desktop (logged)
}

const NAME_LEN: usize = 64;

/// The input desktop the thread is on, with the name it was matched by.
struct Current {
    handle: HDESK,
    name: String,
}

pub struct InputDesktop {
    cur: Option<Current>,
    orig: Option<HDESK>,
    last_name_error: u32, // last logged GetUserObjectInformation error (logged once each)
    _thread_bound: PhantomData<*const ()>,
}

impl Default for InputDesktop {
    fn default() -> Self {
        Self::new()
    }
}

impl InputDesktop {
    /// Remembers the thread's current desktop, so that `Drop` can go back to it.
    pub fn new() -> Self {
        // SAFETY: no preconditions
        let orig = unsafe { GetThreadDesktop(GetCurrentThreadId()) }.ok();
        Self {
            cur: None,
            orig,
            last_name_error: 0,
            _thread_bound: PhantomData,
        }
    }

    /// Opens the input desktop and, when its name differs from the one the
    /// thread is on, switches the thread to it and closes the previous handle.
    /// The caller drops what it created on the previous desktop after this
    /// returns `Switched` (ADR-0003).
    pub fn attach(&mut self) -> AttachResult {
        // SAFETY: no preconditions
        let Ok(input) = (unsafe {
            OpenInputDesktop(
                DESKTOP_CONTROL_FLAGS(0),
                false,
                DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
            )
        }) else {
            return AttachResult::Failed; // e.g. not SYSTEM while the secure desktop is up
        };
        let mut name = [0u16; NAME_LEN];
        let mut needed = 0u32;
        // SAFETY: the buffer is valid for (NAME_LEN - 1) * 2 bytes, leaving a NUL.
        let got = unsafe {
            GetUserObjectInformationW(
                HANDLE(input.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                ((NAME_LEN - 1) * 2) as u32,
                Some(&mut needed),
            )
        };
        if let Err(e) = got {
            // Cannot tell which desktop this is: comparing an empty name would
            // misreport "no change". Try again next time.
            let err = win32_code(&e);
            if err != self.last_name_error {
                self.last_name_error = err;
                dlog!("GetUserObjectInformation(UOI_NAME) failed {}", err);
            }
            // SAFETY: we own `input`
            let _ = unsafe { CloseDesktop(input) };
            return AttachResult::Failed;
        }
        let name = from_wide(&name);
        if self.cur.as_ref().is_some_and(|c| c.name == name) {
            // SAFETY: we own `input`
            let _ = unsafe { CloseDesktop(input) };
            return AttachResult::NoChange;
        }
        // DXGI/GDI objects are not windows or hooks, so switch first; the caller
        // drops the (old-desktop) duplications once the switch has succeeded.
        // SAFETY: valid desktop handle
        if let Err(e) = unsafe { SetThreadDesktop(input) } {
            // 170 (ERROR_BUSY) would mean something created a window on this thread
            dlog!("SetThreadDesktop({}) failed {}", name, win32_code(&e));
            // SAFETY: we own `input`
            let _ = unsafe { CloseDesktop(input) };
            return AttachResult::Failed;
        }
        let old = self.cur.as_ref().map_or("(none)", |c| c.name.as_str());
        dlog!("input desktop: {} -> {}", old, name);
        if let Some(prev) = self.cur.replace(Current {
            handle: input,
            name,
        }) {
            // SAFETY: we own `prev`; the thread is no longer assigned to it
            let _ = unsafe { CloseDesktop(prev.handle) };
        }
        AttachResult::Switched
    }
}

impl Drop for InputDesktop {
    /// Switches the thread back to the original desktop and closes the current
    /// one (CloseDesktop fails while the desktop is still assigned).
    fn drop(&mut self) {
        // SAFETY: handles owned by this value, on the owning thread (not Send)
        unsafe {
            if let Some(orig) = self.orig {
                let _ = SetThreadDesktop(orig);
            }
            if let Some(cur) = self.cur.take() {
                let _ = CloseDesktop(cur.handle);
            }
        }
    }
}
