// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! One capture session: the shared objects winvnc opens, the capture thread
//! and its state machine (docs/design/architecture.md).
//!
//! Rules held by types:
//! - What each thread may touch is three separate values:
//!   - `Shared`: what other threads may touch (framebuffer lock, stop and
//!     cursor flags); `Sync`, behind an `Arc`.
//!   - `Running`: what the API thread owns while capturing (the thread
//!     handle and the exit channel); consumed by `stop`.
//!   - `CaptureState`: everything else; created *on* the capture thread and
//!     not `Send`, so no other thread can reach it.
//! - The thread gets `Arc`s, never a borrowed engine. Whatever it uses stays
//!   alive until it ends, so a thread that does not stop in time is simply
//!   let go: memory it still uses cannot be freed under it (ADR-0007). The
//!   DLL is then pinned, see exports.rs.
//! - "ready" and "ended" are channels: a channel whose sender is gone reports
//!   `Disconnected`, so "the thread ended before it was ready" is seen by the
//!   same wait, and there is no event handle to close or leak.
//! - Writing the framebuffer needs `FbLocked`.
//! - `Duplications`: a pending retry has a deadline and a backoff, a live set
//!   of duplications has neither.
//! - `Pumped::Lost` carries no per-output flags: they mean nothing once the
//!   duplications are gone.
//! - Pending change rects are a `Dirty` (only proven-inside rects), so
//!   nothing empty or out of range can be published.

use std::os::windows::io::AsRawHandle;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIFactory1};
use windows::Win32::System::Threading::{SetEvent, Sleep, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, FindWindowA, GetSystemMetrics, PostMessageA, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows::core::PCSTR;

use super::cursor::CursorOverlay;
use super::desktop::{AttachResult, InputDesktop};
use super::gdi::{GdiCapturer, GdiMode};
use super::output::{AdapterDevice, Capture, CaptureOutput, DxgiDup};
use super::shared::{FbLocked, FbWriter, SharedSession};
use super::util::{hr, rect_in};
use crate::abi;
use crate::deadline::{Deadline, Tick, next_backoff};
use crate::geometry::{Desktop, Dirty, FbGeometry, Inside, Rect};
use crate::ring::ChangeRing;
use crate::slot::{FbLock, HasFbLock};

// timing (docs/design/architecture.md, "Timing and limits")
const DESKTOP_POLL_MS: u32 = 200; // input-desktop check interval
const GEOMETRY_POLL_MS: u32 = 1000; // virtual-screen geometry check interval
const RESTART_GRACE_MS: u32 = 3000; // wait for winvnc to restart us on its own before WM_APP+10
const RESTART_POST_MIN_MS: u32 = 3000; // minimum interval between WM_APP+10 posts
const DUP_RETRY_INITIAL_MS: u32 = 1000; // first retry after a failed DuplicateOutput
const DUP_RETRY_MAX_MS: u32 = 30000; // backoff cap
const DUP_RECREATE_AFTER_LOST_MS: u32 = 100; // recreate delay after AcquireNextFrame failure
const ACQUIRE_TIMEOUT_SINGLE_MS: u32 = 100; // AcquireNextFrame wait when exactly one output is duplicated
const ACQUIRE_TIMEOUT_MULTI_MS: u32 = 0; // ... when several are (poll)
const MULTI_OUTPUT_SLEEP_MS: u32 = 10;
const GDI_POLL_MS: u32 = 100; // GDI polling interval for non-duplicated outputs
const IDLE_SLEEP_MS: u32 = 30; // sleep when no output is duplicated
const START_READY_TIMEOUT_MS: u64 = 3000; // start waits this long for the first GDI fill (ADR-0004)
const STOP_TIMEOUT_MS: u64 = 10000; // stop waits this long, then lets the thread go (ADR-0007)

/// What the API threads, LockW8 callers and the capture thread share.
pub struct Shared {
    fb_lock: Arc<FbLock>,
    stop: AtomicBool,
    draw_cursor: AtomicBool,
}

impl HasFbLock for Shared {
    fn fb_lock(&self) -> &Arc<FbLock> {
        &self.fb_lock
    }
}

impl Shared {
    pub fn set_draw_cursor(&self, on: bool) {
        self.draw_cursor.store(on, Ordering::Relaxed);
    }
    /// From DllMain only: never wait under the loader lock.
    pub fn request_stop_no_wait(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// A started engine, owned by the API (StartW8V2 / StopW8, under their lock).
pub struct Running {
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
    ended: Receiver<()>, // Disconnected once the capture thread has finished
    _session: Arc<SharedSession>,
}

#[must_use = "Leaked means the DLL must be pinned"]
pub enum StartError {
    Failed, // nothing is left running
    Leaked, // the thread did not become ready and then did not stop either
}

#[must_use = "Leaked means the DLL must be pinned"]
pub enum Stopped {
    Clean,
    Leaked, // still running; it keeps what it uses alive by itself
}

/// Win32 Sleep: rounds up to the timer tick, which the loop timing is tuned
/// for. std's thread::sleep uses a high-resolution timer object per call and
/// would pace the loop differently.
fn sleep_ms(ms: u32) {
    // SAFETY: no preconditions
    unsafe { Sleep(ms) };
}

/// winvnc sizes its framebuffer from the virtual screen whenever the driver
/// is active, regardless of primonly (ADR-0006). Always match that.
fn virtual_screen() -> Rect<Desktop> {
    // SAFETY: no preconditions
    unsafe {
        let (x, y) = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        );
        Rect::new(
            x,
            y,
            x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

impl Running {
    /// Creates the shared objects and the capture thread and waits (bounded)
    /// for the first GDI fill. primOnly / onlyVirtual are accepted for ABI
    /// compatibility and ignored (ADR-0006).
    pub fn start(prim_only: bool, only_virtual: bool, wait_ms: u32) -> Result<Running, StartError> {
        let a = virtual_screen();
        dlog!(
            "Start primonly={} onlyVirtual={} waitMs={} area=({},{})-({},{}) {}x{}",
            prim_only as i32,
            only_virtual as i32,
            wait_ms,
            a.left,
            a.top,
            a.right,
            a.bottom,
            a.width(),
            a.height()
        );
        if only_virtual {
            dlog!("note: onlyVirtual is not supported, capturing the normal area");
        }
        if prim_only {
            dlog!("note: primonly is ignored, winvnc always expects the virtual screen");
        }
        let Some(geom) = FbGeometry::of_area(a) else {
            dlog!(
                "cannot capture this area: empty, outside -32768..32767, or too large for memory"
            );
            return Err(StartError::Failed);
        };

        let shared = Arc::new(Shared {
            fb_lock: Arc::new(FbLock::new(())),
            stop: AtomicBool::new(false),
            draw_cursor: AtomicBool::new(false),
        });
        let parts = SharedSession::create(&geom, Arc::clone(&shared.fb_lock)).map_err(|e| {
            dlog!("{}", e);
            StartError::Failed
        })?;
        // ~130 MB at 8K: a failed allocation is a Result here, not an abort of
        // winvnc (Vec's normal growth would abort the process).
        let mut clean = Vec::new();
        if clean.try_reserve_exact(geom.bytes()).is_err() {
            dlog!(
                "out of memory: cannot allocate the {} byte framebuffer copy",
                geom.bytes()
            );
            return Err(StartError::Failed);
        }
        clean.resize(geom.bytes(), 0);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        let seed = Seed {
            shared: Arc::clone(&shared),
            geom,
            min_frame_ms: wait_ms,
            session: Arc::clone(&parts.session),
            ring: parts.ring,
            fb: parts.fb,
            clean,
            ready: ready_tx,
        };
        let spawned = thread::Builder::new()
            .name("ddengine capture".into())
            .spawn(move || {
                let _ended = ended_tx; // dropped last: "ended" means everything else is gone
                // A panic must not leave the thread (it would end winvnc): the
                // thread just ends; stop() then finds it finished.
                if let Err(p) = catch_unwind(AssertUnwindSafe(|| run(seed))) {
                    dlog!(
                        "capture thread: panic: {}; capture stopped",
                        super::panic_message(&p)
                    );
                }
            });
        let thread = match spawned {
            Ok(t) => t,
            Err(e) => {
                dlog!("CreateThread failed {}", e.raw_os_error().unwrap_or(0));
                return Err(StartError::Failed);
            }
        };
        let running = Running {
            shared,
            thread,
            ended: ended_rx,
            _session: parts.session,
        };

        // Wait until the capture thread has filled the buffer once (GDI) and
        // published it, so winvnc never starts from black. If that does not
        // happen in time (or the thread ends first: Disconnected), fail so
        // that winvnc falls back to GDI / hooks (ADR-0004).
        match ready_rx.recv_timeout(Duration::from_millis(START_READY_TIMEOUT_MS)) {
            Ok(()) => Ok(running),
            Err(_) => {
                dlog!(
                    "capture thread not ready within {} ms, giving up",
                    START_READY_TIMEOUT_MS
                );
                match running.stop() {
                    Stopped::Clean => Err(StartError::Failed),
                    Stopped::Leaked => Err(StartError::Leaked),
                }
            }
        }
    }

    pub fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// Stops the thread. The shared objects are closed when the last `Arc`
    /// goes (here, or by the thread itself when it was let go).
    pub fn stop(self) -> Stopped {
        self.shared.stop.store(true, Ordering::Release);
        let t0 = Instant::now();
        let total = Duration::from_millis(STOP_TIMEOUT_MS);
        // The closure has returned when `ended` disconnects; the OS thread
        // still has to exit (thread detach needs the loader lock), so the
        // rest of the 10 s is spent waiting on the thread handle itself.
        // join() only once that has succeeded: it never blocks then.
        let exited = matches!(
            self.ended.recv_timeout(total),
            Err(RecvTimeoutError::Disconnected)
        ) && {
            let left = total.saturating_sub(t0.elapsed()).as_millis() as u32;
            // SAFETY: the JoinHandle owns a valid thread handle
            (unsafe { WaitForSingleObject(HANDLE(self.thread.as_raw_handle()), left) })
                == WAIT_OBJECT_0
        };
        if exited {
            let _ = self.thread.join();
            drop(self._session);
            dlog!("Stopped");
            Stopped::Clean
        } else {
            // Never free memory the thread may still touch: it holds its own
            // Arcs, so dropping ours only detaches it. The caller pins the DLL.
            dlog!(
                "warning: capture thread did not stop in {} s, leaking engine",
                STOP_TIMEOUT_MS / 1000
            );
            Stopped::Leaked
        }
    }
}

/// What the API thread hands to the capture thread (all `Send`).
struct Seed {
    shared: Arc<Shared>,
    geom: FbGeometry,
    min_frame_ms: u32,
    session: Arc<SharedSession>,
    ring: ChangeRing<SharedSession>,
    fb: FbWriter,
    clean: Vec<u8>,
    ready: SyncSender<()>,
}

/// The framebuffer side of the capture thread: the private clean copy, the
/// shared framebuffer, the cursor drawn on it and the pending change rects.
struct Canvas {
    geom: FbGeometry,
    fb: FbWriter,
    clean: Vec<u8>, // private copy of the screen without the cursor
    overlay: CursorOverlay,
    ring: ChangeRing<SharedSession>,
    session: Arc<SharedSession>,
    pending: Dirty,
    pointer_dirty: bool,
}

/// Copies `r` from clean to the framebuffer under the lock; a cursor partly
/// overwritten by that is erased completely (the overlay redraws it in the
/// same loop iteration).
fn copy_clean_to_fb(
    locked: &mut FbLocked<'_>,
    clean: &[u8],
    overlay: &mut CursorOverlay,
    pending: &mut Dirty,
    r: &Inside,
) {
    locked.copy_rows_from(clean, r);
    if let Some(erased) = overlay.erase_if_overlapping(r, locked, clean) {
        pending.mark(erased);
    }
}

impl Canvas {
    /// Locks the framebuffer, copies each rect from clean and marks it dirty.
    fn publish_rects(&mut self, rects: &Dirty) {
        if rects.is_empty() {
            return;
        }
        let mut locked = self.fb.lock();
        for r in rects.iter() {
            copy_clean_to_fb(
                &mut locked,
                &self.clean,
                &mut self.overlay,
                &mut self.pending,
                r,
            );
            self.pending.mark(*r);
        }
    }

    fn update_cursor_overlay(&mut self, draw_cursor: bool, force: bool) {
        let Some(p) = self.overlay.poll_cursor() else {
            return;
        };
        if p.shape_changed {
            self.pointer_dirty = true;
        }
        let want = draw_cursor
            && self.overlay.available()
            && (p.ci.flags.0 & CURSOR_SHOWING.0) != 0
            && !p.ci.hCursor.is_invalid();
        let nothing_changed = !p.shape_changed && !p.moved && self.overlay.drawn() == want;
        if !force && nothing_changed {
            return;
        }
        let mut locked = self.fb.lock();
        // restore the pixels under the old cursor
        if let Some(old) = self.overlay.erase(&mut locked, &self.clean) {
            self.pending.mark(old);
        }
        if want {
            if let Some(c) = self.overlay.draw(&mut locked, &p.ci) {
                self.pending.mark(c);
            }
        }
    }

    fn flush(&mut self) {
        if self.pointer_dirty {
            self.pointer_dirty = false;
            // SAFETY: valid event handle owned by the session
            let _ = unsafe { SetEvent(self.session.pointer_event()) };
        }
        if self.pending.is_empty() {
            return;
        }
        // winvnc resets the screen event when it has consumed the ring; while
        // it is still set, earlier records are unread (the ring never laps them).
        // SAFETY: valid event handle
        let consumer_idle =
            unsafe { WaitForSingleObject(self.session.screen_event(), 0) } == WAIT_TIMEOUT;
        if self.ring.publish(&mut self.pending, consumer_idle) > 0 {
            // SAFETY: valid event handle
            let _ = unsafe { SetEvent(self.session.screen_event()) };
        }
    }
}

/// Whether the duplications need to be (re)created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Duplications {
    /// Every output that can be duplicated is; the rest is on GDI for good.
    Live,
    /// (Re)create at `at`; `backoff_ms` is the delay after the *next* failure.
    Recreate { at: Deadline, backoff_ms: u32 },
}

/// Result of one `pump_duplications`.
enum Pumped {
    /// A duplication failed: torn down, recreate scheduled.
    Lost,
    Done {
        any_dup: bool, // at least one output is duplicated
        any_gdi: bool, // at least one output needs GDI polling
    },
}

/// Everything only the capture thread uses. Not `Send` (InputDesktop,
/// GdiCapturer and CursorOverlay are not), so it is built on the thread.
/// Fields drop in this order when the thread ends, also by a panic.
struct CaptureState {
    outs: Vec<CaptureOutput>,
    gdi: GdiCapturer,
    canvas: Canvas,
    desktop: InputDesktop,
    shared: Arc<Shared>,
    min_frame_ms: u32,
    dups: Duplications,
    need_gdi_full: bool,
    last_gdi_poll: Option<Tick>,
    last_restart_post: Option<Tick>,
    geometry_bad_since: Option<Tick>, // None = geometry ok
}

fn run(seed: Seed) {
    dlog!("capture thread started");
    let Seed {
        shared,
        geom,
        min_frame_ms,
        session,
        ring,
        fb,
        clean,
        ready,
    } = seed;
    let overlay = CursorOverlay::new(&session, geom);
    let mut st = CaptureState {
        outs: Vec::new(),
        gdi: GdiCapturer::new(),
        canvas: Canvas {
            geom,
            fb,
            clean,
            overlay,
            ring,
            session,
            pending: Dirty::new(geom),
            pointer_dirty: false,
        },
        desktop: InputDesktop::new(),
        shared,
        min_frame_ms,
        dups: Duplications::Recreate {
            at: Deadline::Now,
            backoff_ms: DUP_RETRY_INITIAL_MS,
        }, // first attempt is immediate
        need_gdi_full: true,
        last_gdi_poll: None,
        last_restart_post: None,
        geometry_bad_since: None,
    };

    st.attach_input_desktop();
    st.create_duplications();
    // Never hand winvnc an empty buffer: fill it with GDI first.
    if st.gdi_capture(&geom.whole(), GdiMode::Overwrite) {
        st.need_gdi_full = false;
    }
    st.update_cursor_overlay(true);
    st.canvas.flush();
    let _ = ready.send(());
    drop(ready);

    let mut last_desk_check = Tick::now();
    let mut last_geom_check = last_desk_check;
    let mut last_frame: Option<Tick> = None;

    while !st.shared.stop.load(Ordering::Acquire) {
        let now = Tick::now();
        st.follow_input_desktop(now, &mut last_desk_check);
        st.check_geometry(now, &mut last_geom_check);
        if let Duplications::Recreate { at, .. } = st.dups {
            if at.due(now) {
                st.create_duplications(); // schedules its own retry on failure
            }
        }
        // full GDI refresh after a switch / failure, until it succeeds
        if st.need_gdi_full && st.gdi_capture(&geom.whole(), GdiMode::Overwrite) {
            st.need_gdi_full = false;
        }
        st.pace_frame(now, last_frame);

        let (any_dup, any_gdi) = match st.pump_duplications() {
            Pumped::Lost => continue,
            Pumped::Done { any_dup, any_gdi } => (any_dup, any_gdi),
        };
        st.poll_gdi_outputs(any_gdi);
        if !any_dup {
            sleep_ms(IDLE_SLEEP_MS);
        }

        st.update_cursor_overlay(false);
        if !st.canvas.pending.is_empty() {
            last_frame = Some(Tick::now());
        }
        st.canvas.flush();
    }

    // release order: duplications, GDI, then back to the original desktop
    let CaptureState {
        outs,
        gdi,
        canvas,
        desktop,
        ..
    } = st;
    drop(outs);
    drop(gdi);
    drop(desktop);
    drop(canvas);
    dlog!("capture thread exiting");
}

impl CaptureState {
    // ---------------------------------------------------------------- desktop
    /// true when the thread switched desktop
    fn attach_input_desktop(&mut self) -> bool {
        if self.desktop.attach() != AttachResult::Switched {
            return false;
        }
        // the old-desktop duplications are dropped once the switch has
        // succeeded; every caller sets the retry deadline right after
        self.release_duplications(Deadline::Now);
        self.canvas.overlay.forget_cursor(); // handles from the previous desktop are meaningless now
        true
    }

    // ---------------------------------------------------------------- dxgi
    /// Drops every duplication and schedules a recreate at `retry_at`. The
    /// backoff of a pending retry is kept and returned.
    fn release_duplications(&mut self, retry_at: Deadline) -> u32 {
        self.outs.clear();
        let backoff_ms = match self.dups {
            Duplications::Recreate { backoff_ms, .. } => backoff_ms,
            Duplications::Live => DUP_RETRY_INITIAL_MS,
        };
        self.dups = Duplications::Recreate {
            at: retry_at,
            backoff_ms,
        };
        backoff_ms
    }

    fn create_duplications(&mut self) {
        let backoff_ms = self.release_duplications(Deadline::Now);
        let geom = self.canvas.geom;

        let mut outs = Vec::new();
        let mut any_failed = false;
        let mut enum_failed = false;
        // Every failure path ends here: the output is kept (GDI polling) and,
        // when the failure may be transient, a recreate is scheduled.
        let mut fall_back_to_gdi =
            |outs: &mut Vec<CaptureOutput>, desk, fb, retry: bool, why: &dyn std::fmt::Display| {
                any_failed |= retry;
                dlog!(
                    "{}: using GDI{}",
                    why,
                    if retry { ", will retry" } else { "" }
                );
                outs.push(CaptureOutput {
                    desk,
                    fb,
                    capture: Capture::Gdi,
                });
            };

        // SAFETY: no preconditions
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() };
        if let Ok(factory) = &factory {
            for ai in 0.. {
                // SAFETY: COM calls on valid interfaces
                let adapter = match unsafe { factory.EnumAdapters1(ai) } {
                    Ok(a) => a,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => {
                        // Stop enumerating. Outputs not enumerated yet are
                        // not captured until the retry.
                        dlog!("EnumAdapters1({}) failed 0x{:08x}, will retry", ai, hr(&e));
                        enum_failed = true;
                        break;
                    }
                };
                let mut device = AdapterDevice::default(); // shared by this adapter's outputs
                for oi in 0.. {
                    // SAFETY: as above
                    let out = match unsafe { adapter.EnumOutputs(oi) } {
                        Ok(o) => o,
                        Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                        Err(e) => {
                            // as above: the remaining outputs wait for the retry
                            dlog!(
                                "EnumOutputs({}/{}) failed 0x{:08x}, will retry",
                                ai,
                                oi,
                                hr(&e)
                            );
                            enum_failed = true;
                            break;
                        }
                    };
                    // SAFETY: as above
                    let Ok(od) = (unsafe { out.GetDesc() }) else {
                        continue;
                    };
                    if !od.AttachedToDesktop.as_bool() {
                        continue;
                    }
                    let desk: Rect<Desktop> = rect_in(od.DesktopCoordinates);
                    let Some(fb) = geom.clip(geom.to_fb(desk)) else {
                        continue;
                    };
                    match DxgiDup::create(&adapter, &mut device, &out, &od, (ai, oi)) {
                        Ok(d) => {
                            dlog!(
                                "duplicating output {}/{} ({},{}) {}x{}",
                                ai,
                                oi,
                                desk.left,
                                desk.top,
                                d.width(),
                                d.height()
                            );
                            outs.push(CaptureOutput {
                                desk,
                                fb,
                                capture: Capture::Dxgi(d),
                            });
                        }
                        Err(e) => fall_back_to_gdi(&mut outs, desk, fb, e.retryable(), &e),
                    }
                }
            }
        }
        if outs.is_empty() {
            // Without a factory no output is enumerated: the whole area falls
            // back to GDI and the retry follows the same backoff.
            let why = match &factory {
                Ok(_) => "no DXGI output intersects the capture area".to_string(),
                Err(e) => format!("CreateDXGIFactory1 failed 0x{:08x}", hr(e)),
            };
            fall_back_to_gdi(&mut outs, geom.area(), geom.whole(), true, &why);
        }
        self.outs = outs;
        self.dups = if any_failed || enum_failed {
            Duplications::Recreate {
                at: Deadline::after(Tick::now(), backoff_ms),
                backoff_ms: next_backoff(backoff_ms, DUP_RETRY_MAX_MS),
            }
        } else {
            Duplications::Live
        };
    }

    /// Acquires one frame from every duplicated output. On the first failure
    /// the duplications are torn down and a recreate is scheduled.
    fn pump_duplications(&mut self) -> Pumped {
        let (mut any_dup, mut any_gdi) = (false, false);
        let n_dup = self.outs.iter().filter(|o| o.is_dxgi()).count();
        // one output: block in AcquireNextFrame; several: poll each
        let timeout = if n_dup == 1 {
            ACQUIRE_TIMEOUT_SINGLE_MS
        } else {
            ACQUIRE_TIMEOUT_MULTI_MS
        };
        let mut fail = None;
        for o in &mut self.outs {
            let Capture::Dxgi(d) = &mut o.capture else {
                any_gdi = true;
                continue;
            };
            any_dup = true;
            let c = &mut self.canvas;
            let mut rects = Dirty::new(c.geom);
            let a = d.acquire_into(timeout, &c.geom, o.desk, &mut c.clean, &mut rects);
            if a.pointer_moved {
                c.pointer_dirty = true;
            }
            match a.status {
                Ok(()) => c.publish_rects(&rects),
                Err(e) => {
                    fail = Some(e);
                    break;
                }
            }
        }
        if n_dup > 1 {
            sleep_ms(MULTI_OUTPUT_SLEEP_MS);
        }
        let Some(e) = fail else {
            return Pumped::Done { any_dup, any_gdi };
        };
        dlog!("duplication lost 0x{:08x}, recreating", hr(&e));
        self.release_duplications(Deadline::Now);
        self.attach_input_desktop();
        self.need_gdi_full = true;
        self.release_duplications(Deadline::after(Tick::now(), DUP_RECREATE_AFTER_LOST_MS));
        Pumped::Lost
    }

    // ---------------------------------------------------------------- gdi
    fn gdi_capture(&mut self, r: &Inside, mode: GdiMode) -> bool {
        let c = &mut self.canvas;
        let mut changed = Dirty::new(c.geom);
        if !self.gdi.capture(r, mode, &mut c.clean, &mut changed) {
            return false;
        }
        c.publish_rects(&changed);
        true
    }

    /// Polls the GDI-only outputs every GDI_POLL_MS (tile diff against clean).
    fn poll_gdi_outputs(&mut self, any_gdi: bool) {
        let now = Tick::now();
        if !any_gdi || !now.elapsed(self.last_gdi_poll, GDI_POLL_MS) {
            return;
        }
        self.last_gdi_poll = Some(now);
        let rects: Vec<Inside> = self
            .outs
            .iter()
            .filter(|o| !o.is_dxgi())
            .map(|o| o.fb)
            .collect();
        for r in rects {
            self.gdi_capture(&r, GdiMode::DiffTiles);
        }
    }

    fn update_cursor_overlay(&mut self, force: bool) {
        let draw = self.shared.draw_cursor.load(Ordering::Relaxed);
        self.canvas.update_cursor_overlay(draw, force);
    }

    fn post_restart(&mut self, why: &str) {
        let now = Tick::now();
        if !now.elapsed(self.last_restart_post, RESTART_POST_MIN_MS) {
            return;
        }
        self.last_restart_post = Some(now);
        // SAFETY: NUL-terminated class name
        let sink = unsafe { FindWindowA(PCSTR(abi::SINK_CLASS.as_ptr()), PCSTR::null()) }.ok();
        dlog!(
            "requesting restart from winvnc ({}), sink={:?}",
            why,
            sink.map_or(std::ptr::null_mut(), |h| h.0)
        );
        if let Some(h) = sink {
            // SAFETY: plain message post
            let _ = unsafe { PostMessageA(Some(h), abi::WM_RESTART, WPARAM(0), LPARAM(0)) };
        }
    }

    // ---------------------------------------------------------------- main loop stages
    fn follow_input_desktop(&mut self, now: Tick, last_check: &mut Tick) {
        if now.since(*last_check) < DESKTOP_POLL_MS {
            return;
        }
        *last_check = now;
        if self.attach_input_desktop() {
            self.need_gdi_full = true;
            // recreate immediately on the new desktop, backoff from the start
            self.dups = Duplications::Recreate {
                at: Deadline::Now,
                backoff_ms: DUP_RETRY_INITIAL_MS,
            };
        }
    }

    fn check_geometry(&mut self, now: Tick, last_check: &mut Tick) {
        if now.since(*last_check) < GEOMETRY_POLL_MS {
            return;
        }
        *last_check = now;
        if virtual_screen() == self.canvas.geom.area() {
            self.geometry_bad_since = None;
        } else if let Some(since) = self.geometry_bad_since {
            if now.since(since) >= RESTART_GRACE_MS {
                self.post_restart("display geometry changed"); // winvnc did not restart us: ask
            }
        } else {
            self.geometry_bad_since = Some(now); // winvnc normally restarts us itself
        }
    }

    /// min_frame_ms = 1000 / MaxFPS from winvnc
    fn pace_frame(&self, now: Tick, last_frame: Option<Tick>) {
        if let Some(last) = last_frame {
            let since = now.since(last);
            if self.min_frame_ms > 0 && since < self.min_frame_ms {
                sleep_ms(self.min_frame_ms - since);
            }
        }
    }
}
