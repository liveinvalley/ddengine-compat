// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! The Windows side of ddtest: loading the DLL, the capture run and the API walk.

use std::ffi::c_void;
use std::fs::File;
use std::io::BufWriter;
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{
    FILE_MAP_ALL_ACCESS, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::Threading::{
    EVENT_ALL_ACCESS, OpenEventW, ResetEvent, Sleep, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
};
use windows::core::{PCSTR, PCWSTR};

use crate::contract::{self, ChangesBuf};
use crate::image;

/// The exports, with the signatures winvnc declares:
///   bool StartW8(bool primonly);
///   bool StartW8V2(bool primonly, bool onlyVirtual, UINT waitMs);
///   bool StopW8();
///   void LockW8();  void UnlockW8();  void ShowCursorW8();  void HideCursorW8();
/// C `bool` results are read as a byte and compared with 0: any non-zero byte
/// is true in C, but only 0 and 1 are valid for a Rust `bool`.
#[derive(Clone, Copy)]
struct Exports {
    start_w8: unsafe extern "C" fn(bool) -> u8,
    start_w8_v2: unsafe extern "C" fn(bool, bool, u32) -> u8,
    stop_w8: unsafe extern "C" fn() -> u8,
    lock_w8: unsafe extern "C" fn(),
    unlock_w8: unsafe extern "C" fn(),
    show_cursor_w8: unsafe extern "C" fn(),
    hide_cursor_w8: unsafe extern "C" fn(),
}

/// What GetProcAddress returns (FARPROC).
type RawProc = unsafe extern "system" fn() -> isize;

/// What winvnc passes: primonly false (it always sizes for the whole virtual
/// screen), onlyVirtual false, waitMs = 1000 / MaxFPS.
const WAIT_MS: u32 = 33;

impl Exports {
    fn resolve(module: HMODULE) -> Option<Exports> {
        let get = |name: &str| -> Option<RawProc> {
            let z = format!("{name}\0");
            // SAFETY: valid module handle and NUL-terminated name
            unsafe { GetProcAddress(module, PCSTR(z.as_ptr())) }
        };
        let [s1, s2, stop, lock, unlock, show, hide] = contract::EXPORTS.map(get);
        // SAFETY: the DLL declares these exports with exactly these signatures
        // (see the type's comment); a function pointer may be cast to another
        // function pointer type and called through its real signature.
        unsafe {
            Some(Exports {
                start_w8: std::mem::transmute::<RawProc, unsafe extern "C" fn(bool) -> u8>(s1?),
                start_w8_v2: std::mem::transmute::<
                    RawProc,
                    unsafe extern "C" fn(bool, bool, u32) -> u8,
                >(s2?),
                stop_w8: std::mem::transmute::<RawProc, unsafe extern "C" fn() -> u8>(stop?),
                lock_w8: std::mem::transmute::<RawProc, unsafe extern "C" fn()>(lock?),
                unlock_w8: std::mem::transmute::<RawProc, unsafe extern "C" fn()>(unlock?),
                show_cursor_w8: std::mem::transmute::<RawProc, unsafe extern "C" fn()>(show?),
                hide_cursor_w8: std::mem::transmute::<RawProc, unsafe extern "C" fn()>(hide?),
            })
        }
    }

    // The exports have no preconditions of their own: any order and any thread
    // is allowed by the contract, which is what --api-walk exercises.
    fn start_v2(&self) -> bool {
        // SAFETY: see above
        unsafe { (self.start_w8_v2)(false, false, WAIT_MS) != 0 }
    }
    fn start_v1(&self) -> bool {
        // SAFETY: see above
        unsafe { (self.start_w8)(false) != 0 }
    }
    fn stop(&self) -> bool {
        // SAFETY: see above
        unsafe { (self.stop_w8)() != 0 }
    }
    fn lock(&self) {
        // SAFETY: see above
        unsafe { (self.lock_w8)() }
    }
    fn unlock(&self) {
        // SAFETY: see above
        unsafe { (self.unlock_w8)() }
    }
    fn show_cursor(&self) {
        // SAFETY: see above
        unsafe { (self.show_cursor_w8)() }
    }
    fn hide_cursor(&self) {
        // SAFETY: see above
        unsafe { (self.hide_cursor_w8)() }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// winvnc is per-monitor-v2 DPI aware; match it, or the virtual screen size
/// ddtest computes differs from the one the DLL uses. Resolved at run time
/// because the function does not exist before Windows 10 1703.
fn match_winvnc_dpi_awareness() {
    const PER_MONITOR_AWARE_V2: isize = -4;
    let user32 = wide("user32.dll");
    // SAFETY: NUL-terminated names; the function, when present, takes a
    // DPI_AWARENESS_CONTEXT (pointer-sized) and returns BOOL.
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR(user32.as_ptr())) else {
            return;
        };
        if let Some(f) = GetProcAddress(
            module,
            PCSTR(c"SetProcessDpiAwarenessContext".as_ptr().cast()),
        ) {
            let set = std::mem::transmute::<RawProc, unsafe extern "system" fn(isize) -> i32>(f);
            set(PER_MONITOR_AWARE_V2);
        }
    }
}

/// Loads the DLL and resolves the exports; prints why when it cannot.
fn load(dll: &str) -> Option<(HMODULE, Exports)> {
    match_winvnc_dpi_awareness();
    let path = wide(dll);
    // SAFETY: NUL-terminated path
    let module = match unsafe { LoadLibraryW(PCWSTR(path.as_ptr())) } {
        Ok(m) => m,
        Err(e) => {
            println!("LoadLibrary({dll}) failed {}", e.code().0 as u32 & 0xFFFF);
            return None;
        }
    };
    match Exports::resolve(module) {
        Some(e) => Some((module, e)),
        None => {
            println!("missing exports");
            None
        }
    }
}

/// A named file mapping opened and mapped the way winvnc does; unmapped and
/// closed on drop.
struct View {
    handle: HANDLE,
    base: *mut c_void,
    len: Option<usize>, // size of the mapped region (rounded up to pages), when Windows reports it
}

impl View {
    fn open(name: &str) -> Option<View> {
        let name = wide(name);
        // SAFETY: NUL-terminated name
        let handle =
            unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())) }
                .ok()?;
        // SAFETY: valid mapping handle; length 0 maps the whole object
        let base = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0) }.Value;
        if base.is_null() {
            // SAFETY: handle opened above
            let _ = unsafe { CloseHandle(handle) };
            return None;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: valid out-parameter of the given size
        let got =
            unsafe { VirtualQuery(Some(base), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        let len = (got != 0).then_some(info.RegionSize);
        Some(View { handle, base, len })
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: mapped and opened in `open`, released once
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.base });
            let _ = CloseHandle(self.handle);
        }
    }
}

/// A named event opened the way winvnc does; closed on drop.
struct Event(HANDLE);

impl Event {
    fn open(name: &str) -> Option<Event> {
        let name = wide(name);
        // SAFETY: NUL-terminated name
        unsafe { OpenEventW(EVENT_ALL_ACCESS, false, PCWSTR(name.as_ptr())) }
            .ok()
            .map(Event)
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn write_snapshot(path: &str, px: &[u8], w: i32, h: i32) {
    // A snapshot that cannot be written is skipped; the printed line still
    // carries the numbers.
    if let Ok(f) = File::create(path) {
        let _ = image::write_bmp(&mut BufWriter::new(f), px, w, h);
    }
}

/// Starts the engine, then reads the change ring and the framebuffer for
/// `seconds`, one report line and one snapshot per second.
pub fn capture_run(dll: &str, seconds: u32) -> i32 {
    let Some((module, e)) = load(dll) else {
        return 1;
    };
    // SAFETY: no preconditions
    let (w, h) = unsafe {
        (
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if !e.start_v2() {
        println!("StartW8V2 failed");
        return 1;
    }
    e.show_cursor();

    // winvnc opens the shared objects only after StartW8V2 returned true.
    let (Some(changes), Some(fb), Some(screen_ev), Some(pointer_ev)) = (
        View::open(contract::NAME_CHANGES),
        View::open(contract::NAME_BITMAP),
        Event::open(contract::NAME_SCREEN_EV),
        Event::open(contract::NAME_POINTER_EV),
    ) else {
        println!("open shared objects failed");
        return 1;
    };
    let fb_bytes = w.max(0) as usize * h.max(0) as usize * 4;
    // Reading past the end of a view would crash ddtest. A size that cannot be
    // queried is taken as sufficient, as winvnc does not check either.
    let too_small = |v: &View, need: usize| v.len.is_some_and(|len| len < need);
    if too_small(&changes, size_of::<ChangesBuf>()) || too_small(&fb, fb_bytes) {
        println!(
            "shared objects are too small: changes {:?} (need {}), framebuffer {:?} (need {} for {}x{})",
            changes.len,
            size_of::<ChangesBuf>(),
            fb.len,
            fb_bytes,
            w,
            h
        );
        return 1;
    }
    println!("started {w}x{h}");

    let counter_ptr = changes.base.cast::<u32>(); // ChangesBuf.counter is the first field
    let (mut prev, mut records, mut snap) = (1u32, 0u32, 0u32);
    let t0 = Instant::now();
    let mut last_report = t0;
    while t0.elapsed().as_millis() < u128::from(seconds) * 1000 {
        // SAFETY: valid event handles
        let r = unsafe { WaitForMultipleObjects(&[screen_ev.0, pointer_ev.0], false, 1000) };
        // SAFETY: valid event handles. winvnc resets the event it was woken by.
        unsafe {
            if r.0 == WAIT_OBJECT_0.0 {
                let _ = ResetEvent(screen_ev.0);
            } else if r.0 == WAIT_OBJECT_0.0 + 1 {
                let _ = ResetEvent(pointer_ev.0);
            }
        }
        // SAFETY: the view is at least a ChangesBuf (checked above); the DLL
        // writes the counter concurrently, so it is read as a volatile u32.
        let c = unsafe { counter_ptr.read_volatile() };
        if c != prev {
            records = records.wrapping_add(contract::records_between(prev, c));
            prev = c;
        }
        if last_report.elapsed().as_millis() >= 1000 {
            last_report = Instant::now();
            let name = format!("ddtest_{snap:03}.bmp");
            snap += 1;
            e.lock();
            // SAFETY: the view is at least fb_bytes long (checked above) and
            // the DLL does not write the framebuffer while LockW8 is held.
            let px = unsafe { std::slice::from_raw_parts(fb.base.cast::<u8>(), fb_bytes) };
            let black = image::black_percent(px);
            write_snapshot(&name, px, w, h);
            e.unlock();
            println!(
                "t={:3}s counter={:4} records={:6} black={:5.1}%  {}",
                t0.elapsed().as_secs(),
                c,
                records,
                black,
                name
            );
        }
    }
    drop((changes, fb, screen_ev, pointer_ev));
    e.stop();
    // SAFETY: module loaded by `load`; nothing of it is used afterwards
    let _ = unsafe { FreeLibrary(module) };
    0
}

const EXIT_DEADLINE_MS: u32 = 10_000; // API-04: the process must end within this
const RACE_DEADLINE_MS: u32 = 300_000; // API-06: generous, 100 starts take 10 to 60 s
const RACE_ROUNDS: u32 = 100;

/// Result of one child process.
struct Child {
    ended: bool, // false: timed out and was terminated
    elapsed_ms: u128,
    exit_code: u32,
}

/// Runs `ddtest --api-walk-child <mode> <dll>` and waits up to `timeout_ms`.
fn run_child(mode: &str, dll: &str, timeout_ms: u32) -> Child {
    let failed = Child {
        ended: false,
        elapsed_ms: 0,
        exit_code: u32::MAX,
    };
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            println!("cannot find the path of ddtest itself: {e}");
            return failed;
        }
    };
    let mut child = match std::process::Command::new(&exe)
        .args(["--api-walk-child", mode, dll])
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            println!(
                "CreateProcess({} --api-walk-child {mode} {dll}) failed: {e}",
                exe.display()
            );
            return failed;
        }
    };
    let t0 = Instant::now();
    // SAFETY: the Child owns a valid process handle
    let ended =
        unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), timeout_ms) } == WAIT_OBJECT_0;
    let elapsed_ms = t0.elapsed().as_millis();
    if !ended {
        let _ = child.kill();
    }
    // An exception exit code such as 0xC0000005 is a negative i32 here.
    let exit_code = child
        .wait()
        .ok()
        .and_then(|s| s.code())
        .map_or(u32::MAX, |c| c as u32);
    Child {
        ended,
        elapsed_ms,
        exit_code,
    }
}

/// The child side of API-04 / API-06a / API-06. Exit code 0: the steps it
/// could check passed; 3: StartW8V2 returned false; 1: could not run.
pub fn api_walk_child(mode: &str, dll: &str) -> i32 {
    let Some((_module, e)) = load(dll) else {
        return 1;
    };
    match mode {
        // Leaving now ends the process with the engine running, without StopW8.
        "exit" => {
            if e.start_v2() {
                0
            } else {
                3
            }
        }
        // cycle: start and stop only. race: the same, with LockW8 / UnlockW8
        // every 1 ms on another thread.
        "cycle" | "race" => {
            let done = Arc::new(AtomicBool::new(false));
            let locker = (mode == "race").then(|| {
                let done = Arc::clone(&done);
                std::thread::spawn(move || {
                    while !done.load(Ordering::SeqCst) {
                        e.lock();
                        e.unlock();
                        // Win32 Sleep (rounds up to the timer tick), not
                        // thread::sleep: the pace of this loop is part of the test.
                        // SAFETY: no preconditions
                        unsafe { Sleep(1) };
                    }
                })
            });
            let mut start_failures = 0;
            for _ in 0..RACE_ROUNDS {
                if !e.start_v2() {
                    start_failures += 1;
                }
                e.stop();
            }
            done.store(true, Ordering::SeqCst);
            if let Some(t) = locker {
                let _ = t.join();
            }
            println!("  {mode}: {RACE_ROUNDS} round(s), {start_failures} StartW8V2 failure(s)");
            if start_failures == 0 { 0 } else { 3 }
        }
        _ => {
            println!("unknown child mode {mode}");
            1
        }
    }
}

/// API-01 .. API-06: one line per step with ok / FAIL. Compare the lines of
/// ddengine.log by eye where a step says so.
pub fn api_walk(dll: &str) -> i32 {
    let Some((module, e)) = load(dll) else {
        return 1;
    };
    let mut failures = 0;
    let mut report = |id: &str, what: &str, ok: bool| {
        println!("{id} {what:<58} {}", if ok { "ok" } else { "FAIL" });
        if !ok {
            failures += 1;
        }
    };

    // API-02: while idle, these four must be harmless no-ops
    e.lock();
    e.unlock();
    e.show_cursor();
    e.hide_cursor();
    report(
        "API-02",
        "Idle -> LockW8/UnlockW8/ShowCursorW8/HideCursorW8 (no crash)",
        true,
    );

    // API-01
    report("API-01", "Idle -> StopW8 returns true", e.stop());

    // API-03: StartW8V2 while running stops the old engine and starts a new one
    report("API-03a", "Idle -> StartW8V2 returns true", e.start_v2());
    e.lock();
    e.unlock();
    report(
        "API-03b",
        "Running -> StartW8V2 returns true (log: 'Stopped' then 'Start')",
        e.start_v2(),
    );
    report("API-03c", "Running -> StopW8 returns true", e.stop());
    report(
        "API-03d",
        "Idle (after Stop) -> StopW8 returns true",
        e.stop(),
    );

    // StartW8 (V1) is the same engine
    report("API-05", "Idle -> StartW8 returns true", e.start_v1());
    report("API-05b", "Running -> StopW8 returns true", e.stop());

    // SAFETY: module loaded by `load`; the children load their own copy
    let _ = unsafe { FreeLibrary(module) };

    let mut child_step = |id: &str, mode: &str, what: &str, timeout_ms: u32| {
        let c = run_child(mode, dll, timeout_ms);
        println!(
            "  {mode}: ended={} after {} ms, exit code 0x{:08x}",
            c.ended as i32, c.elapsed_ms, c.exit_code
        );
        report(id, what, c.ended && c.exit_code == 0);
    };
    // API-04: DLL_PROCESS_DETACH must not wait under the loader lock.
    child_step(
        "API-04",
        "exit",
        "Running -> exit without StopW8: process ends within 10 s",
        EXIT_DEADLINE_MS,
    );
    // API-06a: the control. If this crashes too, an API-06 crash is not (only)
    // about LockW8 on another thread.
    child_step(
        "API-06a",
        "cycle",
        "100x StartW8V2/StopW8, no other thread (no crash)",
        RACE_DEADLINE_MS,
    );
    // API-06: a crash shows as an exception exit code such as 0xc0000005.
    child_step(
        "API-06",
        "race",
        "LockW8 on another thread vs 100x StartW8V2/StopW8 (no crash)",
        RACE_DEADLINE_MS,
    );

    println!("summary: {failures} failure(s)");
    if failures == 0 { 0 } else { 2 }
}
