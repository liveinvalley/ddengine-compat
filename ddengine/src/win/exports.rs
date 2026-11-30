// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! The seven functions winvnc resolves with GetProcAddress, and DllMain.
//!
//! C ABI (`extern "C"` = the platform default __cdecl on x86), undecorated
//! names (`#[unsafe(no_mangle)]`, and ddengine.def for the GNU targets),
//! `bool` = 1 byte as in winvnc's C++ declarations:
//!   bool StartW8(bool primonly);
//!   bool StartW8V2(bool primonly, bool onlyVirtual, UINT waitMs);
//!   bool StopW8();
//!   void LockW8();   void UnlockW8();
//!   void ShowCursorW8();  void HideCursorW8();
//!
//! Rules held here:
//! - The running engine (`Running`, consumed by `stop`) lives inside the API
//!   lock: `API: Mutex<Option<Running>>`. It cannot be reached without the
//!   lock that serialises StartW8V2 / StopW8.
//! - Both statics are initialised at compile time; nothing is created in
//!   DllMain except the log path.
//! - No panic may cross the C ABI into winvnc: Rust aborts the process there,
//!   which would end winvnc. Each export catches it (`guarded`).

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use parking_lot::Mutex;
use windows::Win32::Foundation::{HINSTANCE, HMODULE};
use windows::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows::core::{BOOL, PCWSTR};

use super::engine::{Running, Shared, StartError, Stopped};
use super::panic_message;
use super::util::win32_code;
use crate::slot::EngineSlot;

/// The running engine; locking it serialises StartW8V2 / StopW8.
static API: Mutex<Option<Running>> = Mutex::new(None);
/// What LockW8 / UnlockW8 and the cursor calls use, from any thread (ADR-0013).
static SLOT: EngineSlot<Shared> = EngineSlot::new();

/// Keeps this DLL loaded until the process exits. A thread that did not stop
/// may still be running our code, and winvnc calls FreeLibrary on every
/// Startup (ADR-0007).
fn pin_self() {
    let mut h = HMODULE::default();
    // SAFETY: the address of a function in this module identifies the module
    let r = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            PCWSTR(pin_self as *const () as *const u16),
            &mut h,
        )
    };
    match r {
        Ok(()) => dlog!("leaked engine: DLL pinned until the process exits"),
        Err(e) => dlog!(
            "warning: could not pin the DLL ({}); unloading it may crash the process",
            win32_code(&e)
        ),
    }
}

fn stop_current(api: &mut Option<Running>) {
    SLOT.exchange(None);
    if let Some(r) = api.take() {
        if let Stopped::Leaked = r.stop() {
            pin_self();
        }
    }
}

/// Runs an export's body; a panic is logged and `on_error` returned.
fn guarded<R>(api: &str, on_error: R, body: impl FnOnce() -> R) -> R {
    super::install_panic_hook();
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(r) => r,
        Err(p) => {
            dlog!("{}: panic: {}", api, panic_message(&p));
            on_error
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn StartW8V2(primonly: bool, only_virtual: bool, wait_ms: u32) -> bool {
    let ok = guarded("StartW8V2", false, || {
        let mut api = API.lock();
        stop_current(&mut api);
        match Running::start(primonly, only_virtual, wait_ms) {
            Ok(r) => {
                SLOT.exchange(Some(r.shared()));
                *api = Some(r);
                true
            }
            Err(StartError::Leaked) => {
                pin_self();
                false
            }
            Err(StartError::Failed) => false,
        }
    });
    dlog!("StartW8V2 -> {}", ok as i32);
    ok
}

#[unsafe(no_mangle)]
pub extern "C" fn StartW8(primonly: bool) -> bool {
    StartW8V2(primonly, false, 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn StopW8() -> bool {
    guarded("StopW8", (), || stop_current(&mut API.lock()));
    true
}

/// Any thread. UnlockW8 unlocks the lock this thread's LockW8 locked, even if
/// StartW8V2 / StopW8 replaced the engine in between (ADR-0013).
#[unsafe(no_mangle)]
pub extern "C" fn LockW8() {
    guarded("LockW8", (), || SLOT.lock_current());
}

#[unsafe(no_mangle)]
pub extern "C" fn UnlockW8() {
    guarded("UnlockW8", (), || SLOT.unlock_as_locked());
}

/// winvnc calls ShowCursorW8 when the viewer does not draw the cursor itself
/// (no rich cursor): the cursor must then be part of the image.
#[unsafe(no_mangle)]
pub extern "C" fn ShowCursorW8() {
    guarded("ShowCursorW8", (), || {
        if let Some(s) = SLOT.current() {
            s.set_draw_cursor(true);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn HideCursorW8() {
    guarded("HideCursorW8", (), || {
        if let Some(s) = SLOT.current() {
            s.set_draw_cursor(false);
        }
    });
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(hinst: HINSTANCE, reason: u32, _reserved: *mut c_void) -> BOOL {
    match reason {
        DLL_PROCESS_ATTACH => {
            // SAFETY: our own module handle
            let _ = unsafe { DisableThreadLibraryCalls(HMODULE(hinst.0)) };
            crate::log::init(HMODULE(hinst.0));
        }
        DLL_PROCESS_DETACH => {
            // StopW8 should have been called; never wait under the loader lock.
            // try_current: a thread killed at process exit may hold the slot's lock.
            if let Some(s) = SLOT.try_current() {
                s.request_stop_no_wait();
            }
        }
        _ => {}
    }
    BOOL(1)
}
