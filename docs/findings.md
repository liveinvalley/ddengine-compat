# Findings

Facts about winvnc, Windows and the tools that were learned by building and testing this DLL, and that the design depends on. Each entry says what is true, how it is known, and what follows from it. They are grouped by subject, not by date.

Unless an entry says otherwise, the evidence comes from one machine: Windows 11, x64, a single 1920×1080 monitor, UltraVNC (installer named `UltraVNC_1830_…`) running as a service. Observations dated before 2026-11-02 were made with pre-publication builds of the same design, with the same log messages and timings. They are evidence about Windows and winvnc; what has been verified for the current DLL is listed in [verification.md](verification.md).

Evidence marked "source" was read in the winvnc source ([contract specification](spec/ultravnc-ddengine-contract.md)); "log" means `ddengine.log` and `WinVNC.log` (`DebugLevel=10`) matched by time.

---

## A. winvnc

### F-1 winvnc uses ddengine only on the `Default` desktop
- **Fact**: when the input desktop changes, winvnc stops the engine. On `Winlogon` (UAC prompt, lock screen, logon screen) it runs without the driver and captures with its own GDI and hook path. When the input desktop is `Default` again, it starts the engine again.
- **Evidence** (log, 2026-10-31): on a switch, `handle_display_change : ++++InputDesktopSelected` → `m_desktop->Shutdown` in `WinVNC.log`, and `Stopped` in `ddengine.log` about 10 to 170 ms after the DLL's own `input desktop: Default -> Winlogon`. On `Winlogon`: `Startup : no default desktop` → `InitBitmap : No driver used` → `SethookMechanism : ... driver=0`, and no `Start` in `ddengine.log`. Back on `Default`: `InitVideoDriver : Try DDEngine` → `Driver Used`, and `Start` → `duplicating output` → `StartW8V2 -> 1`.
- **Consequences**: how the UAC, lock and logon screens look depends on winvnc, not on this DLL. What the DLL must get right is the restart on returning to `Default`: the framebuffer has to hold an image before `StartW8V2` returns ([ADR-0004](adr/0004-gdi-fill-before-ready.md)). The DLL's own following of the input desktop ([ADR-0003](adr/0003-follow-input-desktop.md)) acts in the short time before winvnc stops it, and for callers other than winvnc. Test criteria must not require a duplication on `Winlogon` when winvnc is the caller ([testing.md](testing.md)).
- **Limits**: observed with one winvnc version.

### F-2 winvnc unloads the DLL every time it shuts the engine down
- **Fact**: the object that wraps the DLL (`DeskDupEngine`) calls `FreeLibrary` in its destructor, and winvnc deletes it at every Shutdown of the video driver and creates a new one, which loads the DLL again, at every Startup.
- **Evidence**: source (`DeskdupEngine.cpp`, `vncdesktop.cpp`: `InitVideoDriver`, `ShutdownVideoDriver`).
- **Consequences**: a capture thread that is still running after a stop gave up would execute unloaded code. The DLL pins itself in that case ([ADR-0007](adr/0007-let-the-thread-go-on-stop-timeout.md)).

### F-3 On sign-out winvnc itself exits and is started again
- **Fact**: winvnc ends on `WM_ENDSESSION` and the service starts a new process, which loads the DLL afresh.
- **Evidence** (log, 2026-10-31): `WM_ENDSESSION` → `quitting from WM_DESTROY` → `WinVNCAppMain : server created ok` within about 3 seconds; the next `Start` in `ddengine.log` comes from a different thread ID. The viewer reconnected by itself.
- **Consequences**: sign-out can only be tested with winvnc running as a service. `ddtest`, a process in the user's session, ends with the session.

### F-4 Which thread calls which export is not part of the contract
- **Fact**: nothing in the interface says which threads call the exports. In the winvnc source as read on 2026-11-30 (`main`, commit `80c52d3`), `LockW8` / `UnlockW8` are called only by the desktop thread, around `CheckRegion`, and the same thread starts and stops the engine (`Startup` / `Shutdown` in `run_undetached` and `handle_display_change`). With that winvnc a `LockW8` does not race a `StopW8`. Other versions and other callers are free to differ.
- **Evidence**: source (`vncdesktopthread.cpp`). The source of the winvnc version installed on the test machine was not compared.
- **What a race does** (2026-10-31): a build in which `LockW8` used the current engine without holding on to it crashed with `0xC0000005` after about 4.9 seconds when `ddtest` called `LockW8` / `UnlockW8` every 1 ms on one thread against 100 rounds of `StartW8V2` / `StopW8` on another (`ddtest --api-walk`, API-06; repeated runs, 4.86 to 4.97 s). The control without the other thread (API-06a) completed. With the lock guard kept per thread, API-06 completed all 100 rounds. The race was produced by the test tool, not observed with winvnc.
- **Consequences**: the DLL does not rely on the threading of one winvnc version; the exports are safe on any thread ([ADR-0013](adr/0013-lockw8-keeps-the-lock-it-took.md)). The cost of being wrong would be a crash inside a SYSTEM service.

### F-5 Announcing a resolution change at once collides with winvnc's own handling
- **Fact**: winvnc notices a display change by itself and restarts the engine. On `WM_APP+10` it sets `m_displaychanged` and blocks further handling (`setBlocked(true)`); a `WM_APP+10` that arrives while it is already handling the change can make it ignore the next one.
- **Evidence**: source (`vncdesktopsink.cpp`); found in code review, not reproduced on a machine.
- **Consequences**: the DLL waits 3 seconds for winvnc to restart the engine by itself and only then sends `WM_APP+10`, at most once every 3 seconds ([ADR-0006](adr/0006-always-virtual-screen.md)).

### F-6 winvnc's sink window can only be found from its own desktop
- **Fact**: `FindWindow` searches the desktop of the calling thread. From a capture thread that has moved to `Winlogon`, the window of class `WinVNC desktop sink` is not found.
- **Evidence**: documented Windows behaviour; the log line shows `sink=0x0` when it is not found.
- **Consequences**: a restart request cannot be sent from another desktop ([KI-9](known-issues.md)).

### F-26 winvnc resets the screen event when it wakes, before it reads the ring
- **Fact**: winvnc's desktop thread waits on the screen event, resets it as soon as it has been woken, and reads the change ring later in the same pass.
- **Evidence**: source (`vncdesktopthread.cpp`: `ResetEvent(trigger_events[6])` in the `WAIT_OBJECT_0+6` case, `handle_driver_changes` afterwards).
- **Consequences**: "the event is not set" means "winvnc has woken since the last publish", not "winvnc has read everything". The ring's unread count therefore starts again from zero one batch too early ([KI-10](known-issues.md)).

## B. Input desktop

### F-7 One Win+L causes three switches
- **Fact**: locking with Win+L switches the input desktop `Default → Winlogon → Default → Winlogon`: one round trip within about 0.4 seconds, then `Winlogon` again a few seconds later. A `duplication lost` precedes each switch.
- **Evidence** (log, 2026-10-31, `ddtest` as the caller, Win+L at 01:56:02, unlocked at 01:56:13):
  ```
  01:56:02.356 duplication lost 0x887a0001, recreating
  01:56:02.383 input desktop: Default -> Winlogon
  01:56:02.582 duplicating output 0/0 (0,0) 1920x1080
  01:56:02.752 duplication lost 0x887a0001, recreating
  01:56:02.791 input desktop: Winlogon -> Default
  01:56:02.981 duplicating output 0/0 (0,0) 1920x1080
  01:56:07.020 duplication lost 0x887a0026, recreating
  01:56:07.022 input desktop: Default -> Winlogon
  01:56:07.227 duplicating output 0/0 (0,0) 1920x1080
  01:56:13.294 duplication lost 0x887a0001, recreating
  01:56:13.386 input desktop: Winlogon -> Default
  01:56:13.585 duplicating output 0/0 (0,0) 1920x1080
  ```
  With winvnc as the caller the same shows as `Stopped` / `Start` pairs: a `Start` on `Default` about a second after locking, then `Default -> Winlogon` again 3 to 10 seconds later.
- **Consequences**: a pass criterion of "one switch each way" fails a correct implementation. The criterion looks at the last switch and allows round trips before it ([testing.md](testing.md)).

### F-8 A duplication stays bound to the desktop it was created on
- **Fact**: after an input desktop switch, an existing duplication fails (`DXGI_ERROR_INVALID_CALL` 0x887a0001 or `DXGI_ERROR_ACCESS_LOST` 0x887a0026) or delivers black. Capture works again once the thread has moved to the new desktop with `SetThreadDesktop` and created a new duplication there. This works on `Winlogon` too, for a SYSTEM process.
- **Evidence** (log, 2026-10-31): in the excerpt of F-7, each switch is followed within 30 to 200 ms and a new duplication exists about 200 ms later; the black share stayed at 0.0 to 0.1% throughout and the snapshots show the lock screen while locked. With winvnc as the caller, when Windows switched to `Winlogon` before winvnc stopped the engine, a duplication was created on `Winlogon` 38 ms and 68 ms after the switch (two occasions).
- **Consequences**: [ADR-0003](adr/0003-follow-input-desktop.md).

### F-9 Conditions for moving a thread between desktops
- **Fact**:
  - `OpenInputDesktop` fails unless the process may open the input desktop; for `Winlogon` that means SYSTEM.
  - `SetThreadDesktop` fails with error 170 (`ERROR_BUSY`) if the thread owns a window or a hook.
  - A desktop handle cannot be closed while a thread is assigned to it.
  - DXGI and GDI objects are neither windows nor hooks: the thread can be moved first and the objects of the previous desktop released afterwards.
  - `GetUserObjectInformation(UOI_NAME)` can fail; an empty name must not be compared.
- **Evidence**: documented Windows behaviour for the first three. The order "`SetThreadDesktop` → close the previous handle → release the duplications" was exercised on a real machine (2026-10-31): four `Default -> Winlogon` switches, each followed by a clean `Stopped` within about 170 ms.
- **Consequences**: the capture thread never creates a window; the order in [ADR-0003](adr/0003-follow-input-desktop.md); returning to the original desktop before closing the current one at thread exit.

## C. DXGI Desktop Duplication

### F-10 A frame must stay acquired until its pixels have been read
- **Fact**: copying from the acquired frame to a staging texture is a GPU operation that completes asynchronously; `Map` on the staging texture waits for it. If `ReleaseFrame` is called before that, the pixels read can be stale or corrupt.
- **Evidence**: found in code review (D3D11 semantics); not reproduced on a machine.
- **Consequences**: the order is copy → `Map` → read → `Unmap` → `ReleaseFrame`. The mapping borrows the frame, so the wrong order does not compile ([architecture.md §6.1](design/architecture.md#61-one-frame-dxgidupacquire_into)).

### F-11 The first frames of a new duplication cannot be trusted
- **Fact**:
  - A frame with `LastPresentTime == 0` carries only pointer updates; its image may not be valid yet.
  - Right after a desktop switch or a driver change, the first frame with an image can be all black.
  - While the screen is still, a new duplication may deliver no frame at all for a while.
- **Evidence**: the first is documented DXGI behaviour. The second was raised in code review as a known driver behaviour; it was not observed on the test machine.
- **Consequences**: fill with GDI before relying on DXGI ([ADR-0004](adr/0004-gdi-fill-before-ready.md)); skip all-black first frames, with a bound ([ADR-0005](adr/0005-black-first-frame-guard.md)).

### F-12 Failure codes seen and expected
- **Fact**:

  | Code | Name | When |
  |---|---|---|
  | 0x887a0026 | `DXGI_ERROR_ACCESS_LOST` | From `AcquireNextFrame`, around a desktop switch. Also expected on a mode change or resume |
  | 0x887a0001 | `DXGI_ERROR_INVALID_CALL` | From `AcquireNextFrame`, around a desktop switch |
  | 0x80070005 | `E_ACCESSDENIED` | From `DuplicateOutput` while the secure desktop is not accessible |
  | 0x887a0022 | `DXGI_ERROR_NOT_CURRENTLY_AVAILABLE` | From `DuplicateOutput`: too many duplications |
  | 0x887a0004 | `DXGI_ERROR_UNSUPPORTED` | From `DuplicateOutput`: some RDP and hybrid-GPU setups |
  | 0x80004001 | `E_NOTIMPL` | From `DuplicateOutput` under Wine (F-24) |

- **Evidence**: the first two and the last were seen in logs; the others are documented and have not been observed here.
- **Consequences**: every failure of `AcquireNextFrame` other than a timeout is handled the same way (drop, refill with GDI, recreate). Failures of `DuplicateOutput` fall back to GDI and are retried.

### F-13 What GDI capture needs
- **Fact**: `BitBlt` from the screen DC reads the desktop of the calling thread. Without `CAPTUREBLT`, layered (semi-transparent) windows can be missing from the result. `BitBlt` can fail, for example right after the screen is locked.
- **Evidence**: documented GDI behaviour, raised in code review. Not measured on the test machine.
- **Consequences**: `SRCCOPY | CAPTUREBLT`; a failed fill stays pending and is tried again; the thread follows the input desktop before any GDI capture.

### F-14 With several outputs, waiting on one holds back the others
- **Fact**: `AcquireNextFrame` with a timeout blocks until that output changes. Waiting 100 ms on a still monitor limits every other monitor to about 10 frames per second.
- **Evidence**: follows from the API; found in code review. Not measured (the test machine has one monitor).
- **Consequences**: with exactly one duplicated output, block for up to 100 ms; with several, poll each with a zero timeout and sleep 10 ms per iteration.

## D. DLL lifetime and threads

### F-15 `DllMain` must not wait for the capture thread
- **Fact**: waiting for a thread to exit under the loader lock deadlocks, because a thread needs the loader lock to exit.
- **Evidence** (2026-10-31): with `DllMain` only setting the stop flag, a process that exits with the engine running and without `StopW8` is gone after 109 to 141 ms (`ddtest --api-walk`, API-04, three runs).
- **Consequences**: on process detach the DLL requests the stop and returns ([architecture.md §4.2](design/architecture.md#42-stop-stopw8--runningstop)).

### F-16 A thread function returning is not the thread having exited
- **Fact**: after the thread's function has returned, the OS thread still has to run its exit path, which needs the loader lock. Joining it without a limit can block for as long as someone else holds that lock.
- **Evidence**: found in code review of the stop path.
- **Consequences**: `stop` waits on the thread handle with what remains of its 10 seconds and joins only after that succeeded ([ADR-0007](adr/0007-let-the-thread-go-on-stop-timeout.md)).

### F-17 Rust defaults that are wrong inside someone else's process
- **Fact**:
  - A panic that reaches an `extern "C"` boundary aborts the process.
  - A failed allocation in `Vec` aborts the process. The clean copy is about 130 MB at 8K, which a 32-bit process may not be able to allocate.
  - `std::thread::sleep` creates a high-resolution waitable timer on each call. It paces a loop differently from Win32 `Sleep`, which rounds up to the timer tick.
  - The panic hook must not be installed in `DllMain` (it takes a lock and allocates).
- **Evidence**: Rust standard library behaviour; the difference in loop pacing was noticed in code review.
- **Consequences**: `catch_unwind` in every export and around the capture thread; `try_reserve_exact` for the clean copy; Win32 `Sleep` in the capture loop; the panic hook is installed by the first export call ([ADR-0014](adr/0014-rust-and-rules-in-types.md)).

### F-18 GNU-target and MSVC-target builds are different binaries
- **Fact**: the cross-build (`scripts/build-cross.sh`, GNU targets linked with zig) and the release build (MSVC targets, static C runtime) come from the same source but differ as binaries. The GNU-target ones import the UCRT (`api-ms-win-crt-*.dll`, part of Windows 10 and later); the MSVC-target ones do not.
- **Evidence**: import tables of the built files.
- **Consequences**: a check done with a cross-built DLL does not verify the released file ([verification.md](verification.md)).

## E. Testing

### F-19 Two engines in one session share the same named objects
- **Fact**: the mappings and events have fixed names in the session namespace. If winvnc is running with the video driver on, a `ddtest` in the same session opens the same objects: the log shows `framebuffer mapping already existed (stale instance?)` at every start, and two engines write to one framebuffer.
- **Evidence** (2026-10-31): the warning appeared at every start of `ddtest` until winvnc was switched to hook mode (`[poll] EnableDriver=0`, `EnableHook=1`); after that it did not appear.
- **Consequences**: before using `ddtest`, stop winvnc or put it in hook mode, and check that the warning is absent ([testing.md](testing.md)). The same mechanism is behind [KI-11](known-issues.md).

### F-20 Running a test as SYSTEM in the user's session
- **Fact**: `psexec -s -i <session>` does it. PsExec starts with `C:\Windows\system32` as the working folder, so relative paths to the tool or the DLL are not found. The session number is shown by `query session`.
- **Evidence** (2026-10-30): a run with relative paths failed to start.
- **Consequences**: absolute paths and `-w` in the command line given in [testing.md](testing.md).

### F-21 The test tool must have the same DPI awareness as winvnc
- **Fact**: winvnc is per-monitor-v2 DPI aware. A process with a different awareness gets a different virtual screen size from `GetSystemMetrics`, and would read the framebuffer with the wrong size.
- **Evidence**: follows from Windows DPI virtualisation; `ddtest` sets the awareness before loading the DLL.
- **Consequences**: `ddtest` calls `SetProcessDpiAwarenessContext` (resolved at run time) and refuses to read a framebuffer smaller than it expects.

### F-22 Change records come in bursts
- **Fact**: at the moment of locking and unlocking, more than a thousand change records are published within one second. A reader that samples the counter once per second cannot tell one lap of the ring (1999 records) from two.
- **Evidence** (2026-10-31, `ddtest`): the counter went 619 → 53 and 332 → 2 between two one-second reports (one lap of the ring each time), and the total rose from 556 to 2,269 in the seven seconds around locking.
- **Consequences**: the `records` total printed by `ddtest` is a lower bound. The DLL folds records when winvnc falls behind ([ADR-0008](adr/0008-ring-overflow-full-screen.md)).

### F-23 Cost of starting and stopping
- **Fact**: one `StartW8V2` plus `StopW8` takes about 150 to 190 ms.
- **Evidence** (2026-10-31): 100 rounds took 15.4, 15.8, 18.7 and 19.4 seconds (`ddtest --api-walk`, API-06a and API-06).
- **Consequences**: winvnc's restart on every desktop switch (F-1) costs about that much on the DLL side; most of the 1 to 2 seconds until the picture is back after unlocking is winvnc's own restart.

### F-24 Wine can check the API, not the capture
- **Fact**: Wine has no Desktop Duplication: `DuplicateOutput` returns `E_NOTIMPL` (0x80004001), so everything runs on the GDI path. Occasionally the first `DuplicateOutput` in a process takes more than 10 seconds under Wine; the start then gives up after 3 seconds, as designed.
- **Evidence**: runs under Wine + Xvfb (2026-10-31, 2026-11-01); the slow call happened once in three runs of the 32-bit build.
- **Consequences**: Wine is useful for the API state transitions and for thread and lock handling, and is no substitute for a real machine. A `capture thread not ready` under Wine is not by itself a defect.

### F-25 CI cannot check capture behaviour
- **Fact**: GitHub's Windows runners have no display on which Desktop Duplication works.
- **Evidence**: assumed from the runners being headless; not tried.
- **Consequences**: CI covers building, unit tests, clippy and the export check. Behaviour is checked by hand on a real machine ([testing.md](testing.md)).
