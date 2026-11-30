# The ddengine contract (as seen from UltraVNC winvnc)

This document collects the contract that UltraVNC (winvnc.exe) requires from `ddengine(64).dll`.
It is based on the UltraVNC repository (`winvnc/winvnc/` on `main`, GPL-3.0).
Last compared with the source on 2026-11-30 (`main` at commit `80c52d3`, 2026-11-28): §1 to §6 agree with it.

- Nothing is stated without a basis. Each item names the winvnc file and function it comes from.
- The source of the original DLL is not published, so this document can only say what winvnc expects and what has been observed.
- Where this DLL differs from the original, or may differ, is collected in [§8](#8-where-this-dll-differs-from-the-original).

**Legend**: ✅ confirmed in the source / ⚠️ includes observation or inference (with how it was checked) / ❓ unverified

---

## 1. Where ddengine fits

winvnc chooses between three capture paths.

| Path | Implementation | Used when (confirmed) |
|---|---|---|
| Video driver (ddengine) | `DeskDupEngine` (`DeskdupEngine.cpp`) plus the DLL | The video driver is enabled and the OS is Windows 8 or later |
| Mirror driver | `VideoDriver` (`videodriver.cpp`) | The video driver is enabled and the OS is Windows 7 or earlier |
| Hook | `vnchook` and others (`EnableHook`) | The driver is unavailable or disabled |

✅ Selection logic: `vncDesktop::InitVideoDriver()` (`vncdesktop.cpp`)

```cpp
if (IsWindows8OrGreater() && !VNC_OSVersion::getInstance()->OS_WINPE)
    m_screenCapture = new DeskDupEngine;
else
    m_screenCapture = new VideoDriver;
```

✅ The setting that enables the video driver is `[poll] EnableDriver` in the ini (the "Video driver" checkbox in the settings dialog). It is read in `SettingsManager.cpp`.

> **Note**: there is **no** key such as `ddengine=1`. `m_pref_ddEngine` is not read from the ini; it is decided by `IsWindows8OrGreater()` (`SettingsManager.cpp`). When "Video driver" is off, ddengine is not used and the hook path is taken.

---

## 2. Loading and location

✅ `DeskDupEngine::DeskDupEngine()` (`DeskdupEngine.cpp`)

- The OS check is `osVersion()` (`ScreenCapture.cpp`). It returns `OSWIN10` when `IsWindows8OrGreater()` is true. **The constant is named after Windows 10 but actually means Windows 8 or later.**
- The DLL is loaded with `LoadLibrary` from `winvncFolder` (the folder of winvnc.exe).
  - 64-bit winvnc: `ddengine64.dll`
  - 32-bit winvnc: `ddengine.dll`
- After loading, the following seven functions are resolved with `GetProcAddress`. If one is missing, `init = false` and nothing more is done.

| Function | Required | Notes |
|---|---|---|
| `StartW8` | ✅ required (used only when `StartW8V2` is absent) | §3 below |
| `StartW8V2` | optional (preferred when present) | §3 below |
| `StopW8` | ✅ required | |
| `LockW8` / `UnlockW8` | ✅ required | |
| `ShowCursorW8` / `HideCursorW8` | ✅ required | |

> In the implementation a start is attempted when either `StartW8` or `StartW8V2` exists, but the `init` check only looks at whether `StartW8` is NULL. This DLL always exports both.

---

## 3. Exported functions

| Function | Caller (winvnc) | Actual argument values | Expected return |
|---|---|---|---|
| `bool StartW8V2(bool primonly, bool onlyVirtual, UINT waitMs)` | `videoDriver_start()` | `primonly` is normally false (see below), `onlyVirtual` is `singleExtendRequested()`, `waitMs = 1000 / MaxFPS` | true on success. On false, winvnc logs "DDengine V2 failed" and goes to the hook |
| `bool StartW8(bool primonly)` | same (when V2 is absent) | same | same |
| `bool StopW8()` | `videoDriver_Stop()` and the destructor | — | may always be true |
| `void LockW8()` | the desktop thread, around `m_buffer.CheckRegion` | — | makes reading the framebuffer safe (mutual exclusion) |
| `void UnlockW8()` | same | — | same |
| `void ShowCursorW8()` | `hardwareCursor()` (when `XRichCursorEnabled` is false) | — | the cursor may be part of the image |
| `void HideCursorW8()` | `noHardwareCursor()` (when `XRichCursorEnabled` is true) | — | the cursor is kept out of the image |

✅ Basis: `DeskdupEngine.cpp` (the calls), `vncdesktopthread.cpp` (`Lock` / `Unlock`, the call sites of `hardwareCursor`)

In this repository the exports are defined in `ddengine/src/win/exports.rs`, and `ddengine/ddengine.def` fixes their names as undecorated for the GNU targets. `ddtest` declares the same signatures on its own (`ddtest/src/win.rs`, [ADR-0015](../adr/0015-ddtest-states-the-contract-independently.md)).

### 3.1 The actual value of `primonly`

✅ winvnc computes `primonly = !(refw == w && refh == h)` (`DeskdupEngine.cpp`). `w` / `h` are the `mymonitor[...]` passed by `InitVideoDriver`.

- Single monitor: the size of `MULTI_MON_PRIMARY` equals the virtual screen, so `primonly = false`
- Several monitors: the size of `MULTI_MON_ALL` is passed, so `primonly = false`

So **the only value that actually arrives is false**. The framebuffer size, however, is taken from `MULTI_MON_ALL` (the whole virtual screen) in `InitBitmap` (`vncdesktop.cpp`). This DLL therefore ignores `primonly` and always handles the whole virtual screen.

---

## 4. Shared objects (created by the DLL, opened by winvnc)

winvnc calls `OpenFileMapping` / `OpenEvent` **after** `StartW8` / `StartW8V2` has returned true (`videoDriver_start` in `DeskdupEngine.cpp`). The DLL has to create them first.

| Kind | Name (GUID form) | Size | Created by | Read and written by |
|---|---|---|---|---|
| File mapping (change records) | `{3DA76AC7-62E7-44AF-A8D1-45022044BB3E}` | `sizeof(CHANGES_BUF)` = **56004 bytes** | DLL | DLL writes, winvnc reads |
| File mapping (frame) | `{0E3D996F-B070-4503-9090-198A9DA092D5}` | width × height × 4 | DLL | DLL writes, winvnc reads |
| Event (screen update) | `{3BFBA3A0-2133-48B5-B5BD-E58C72853FFB}` | — | DLL (manual reset) | DLL sets, winvnc resets |
| Event (cursor update) | `{3A77E11C-B0B4-40F9-BC8B-D249116A76FE}` | — | DLL (manual reset) | DLL sets, winvnc resets |

✅ Names and types confirmed in `DeskdupEngine.h` (`g_szIPCSharedMMF` and others) and `ScreenCapture.h` (`CHANGES_BUF`).

### 4.1 Structure of the change records

✅ `ScreenCapture.h`

```c
#define MAXCHANGES_BUF 2000
typedef struct _CHANGES_RECORD { ULONG type; RECT rect; POINT point; } CHANGES_RECORD; // 4+16+8 = 28 bytes
typedef struct _CHANGES_BUF   { ULONG counter; CHANGES_RECORD pointrect[MAXCHANGES_BUF]; } CHANGES_BUF; // 4 + 2000*28 = 56004
```

### 4.2 Ring rules

✅ Consumer: `vncDesktopThread::handle_driver_changes()` (`vncdesktopthread.cpp`)

- winvnc remembers the previous `counter` (initially 1) and reads from `prev+1` to `counter`.
- Valid indices are **1 to 1999**. Nothing is read when `counter < 1` or `counter > 1999`.
- When `counter` is smaller than `prev` (wrap-around), it reads from `prev+1` to 1999 and then from 1 to `counter`.
- Index 0 is not used.

Producer rules (this DLL):

```
next = counter + 1;  if (next >= 2000) next = 1;
record[next] = ...;
counter = next;          // publish last
```

> **Risk of overwriting**: if 1999 or more records are written before winvnc reads, unread records are overwritten. winvnc reads once per frame, so this is normally not a problem. Unread records do pile up during a desktop switch or a wait, though (see the protection in §5.3).

### 4.3 Framebuffer rules

✅ `vncDesktop::InitBitmap()` / `SetBitmapRectOffsetAndClipRect`

- Format: 32bpp (BGRX), **top-down**, stride = width × 4.
- Origin: top-left of the virtual screen (`XVIRTUALSCREEN`, `YVIRTUALSCREEN`).
- Size: the whole virtual screen (`SM_CXVIRTUALSCREEN` × `SM_CYVIRTUALSCREEN`).
- The rectangles in change records are relative to this origin.

### 4.4 Event rules

- Both events are **manual reset**. winvnc calls `ResetEvent` after being woken.
- The DLL publishes the records first and then sets the event. The other order creates a race in which the event is reset before winvnc reads.

---

## 5. Meaning of the change rectangles

✅ Consumer handling: `copy_bitmaps_to_buffer()` (`vncdesktopthread.cpp`)

| `type` | Meaning (how winvnc treats it) |
|---|---|
| 11 `SCREEN_SCREEN` | Copy within the screen. `point` is the offset. Treated as CopyRect only when `(dx==0 \|\| dy==0)` |
| 12 `BLIT` | An ordinary change. The rectangle is re-compared and sent |
| 13 `SOLIDFILL` / 14 `BLEND` / 15 `TRANS` / 17 `PLG` / 18 `TEXTOUT` | Same as an ordinary change |
| 19 `POINTERCHANGE` | Nothing (the cursor is handled through the event) |

### 5.1 How rectangles are treated

- winvnc treats a rectangle as a **hint** and re-compares that area against its own buffer (`m_buffer.CheckRegion` inside `LockW8`).
- So **reporting too large an area still displays correctly** (at more CPU cost), while **reporting too small an area leaves stale pixels**.
- Rectangles are clipped to the virtual screen.

### 5.2 ✅ What this DLL does

- It always writes `BLIT` (12). Move rectangles from Desktop Duplication are also written as `BLIT`. winvnc re-compares, so the display is correct.
- At most 200 records per publish. Beyond that they are folded into one bounding rectangle.

### 5.3 ✅ Protection against lost changes

When more than 1000 records are unread because winvnc is not reading, the records are folded into one (the whole screen). This prevents losses from wrap-around ([ADR-0008](../adr/0008-ring-overflow-full-screen.md)).

---

## 6. Window messages

✅ The receiver is `vncDesktopSink` (class name `"WinVNC desktop sink"`, `vncdesktop.cpp`)

| Message | What the receiver does (`vncdesktopsink.cpp`) | Sent by this DLL |
|---|---|---|
| `WM_APP+10` | A restart request, as "ddengine disconnected". `m_displaychanged = TRUE`, `setBlocked(true)` | Yes (when the resolution or layout changed and winvnc has not reacted for 3 seconds) |
| `WM_APP+11` | Sets the pointer change event | No (the event is used) |
| `WM_APP+12` | Sets the screen change event | No |

> ⚠️ `FindWindow` only searches **the desktop of the calling thread**. The message may not arrive from the logon screen (Winlogon) side.

---

## 7. Observed behaviour (not determinable from the source)

⚠️ The following are statements from the UltraVNC forum, paraphrased (checked on 2026-10-30). The behaviour of the original DLL has not been verified.

| Observation | Source |
|---|---|
| DDengine needs a recent video card and driver | forum.uvnc.com `viewtopic.php?p=110294` |
| ddengine also captures special surfaces such as DirectX, and provides a list of changed regions | forum.uvnc.com `viewtopic.php?p=111142` |
| Capturing semi-transparent windows needs ddengine.dll | forum.uvnc.com `viewtopic.php?p=108056` |
| ddengine can capture per screen (Prim / Sec / Third / All) | forum.uvnc.com `viewtopic.php?p=110294` |
| ddengine is the successor of the old mirror driver, with comparable speed on Windows 10 and later | forum.uvnc.com `viewtopic.php?p=110615` |
| ddengine is pure user mode and needs neither administrator rights nor a driver | forum.uvnc.com `viewtopic.php?p=111142` |
| ddengine and SCHook: the hook is the fallback when ddengine fails | forum.uvnc.com `viewtopic.php?p=108056` |

### 7.1 winvnc behaviour observed on a real machine (2026-10-31)

Conditions: Windows 11, a single 1920×1080 monitor, UltraVNC (installer named `UltraVNC_1830_…`) running as a service, "Video driver" on, a pre-publication build of this DLL. `WinVNC.log` (`DebugLevel=10`) and `ddengine.log` were matched. The same observations, with what follows from them, are [F-1 and F-3 of the findings](../findings.md).

| Observation | Lines in `WinVNC.log` | Lines in `ddengine.log` |
|---|---|---|
| winvnc detects the input desktop switch by itself and stops ddengine | `handle_display_change : ++++InputDesktopSelected` → `m_desktop->Shutdown` | About 170 ms after the DLL detects `input desktop: Default -> Winlogon`: `capture thread exiting` → `Stopped` |
| **ddengine is not used on desktops other than Default (Winlogon)** | `SelectHDESK to Winlogon` → `Startup : no default desktop` → `InitBitmap : No driver used` → `m_videodriver == NULL` → `SethookMechanism : ... driver=0` | No `Start` |
| ddengine is started again on return to Default | `SelectHDESK to Default` → `InitVideoDriver : Try DDEngine` → `Driver Used` → `Shared memory mapped` | `Start` → `input desktop: (none) -> Default` → `duplicating output` → `StartW8V2 -> 1` |
| On sign-out winvnc itself ends and the service starts it again | `WM_ENDSESSION` → `quitting from WM_DESTROY` → `WinVNCAppMain : server created ok` | `Stopped`. The next `Start` comes from a different thread ID |

- Result: the UAC prompt, the lock screen and the logon screen are captured by winvnc itself (GDI), not by ddengine. The input desktop following of this DLL ([ADR-0003](../adr/0003-follow-input-desktop.md)) only acts in the short time before winvnc stops it, and for callers other than winvnc (`ddtest`).
- This was observed with this winvnc version only. The winvnc side should behave the same with the original DLL (it is decided by winvnc's code), but differences between versions are unverified.

❓ The source of the original DLL (`ddengine.dll`) is not published (the repository has no folder for it; in the SC edition it is embedded in the exe; `ultravnc/SC` issue #1).

---

## 8. Where this DLL differs from the original

| Item | Original | This DLL |
|---|---|---|
| Following the input desktop | ❓ unknown | Checked every 200 ms; follows with `SetThreadDesktop` and recreates |
| The screen right after a switch | ❓ unknown (black screens have been reported) | Fills the whole screen with GDI at start and on a switch before publishing |
| An all-black first frame | ❓ unknown | Dropped up to 20 times, keeping the GDI image ([ADR-0005](../adr/0005-black-first-frame-guard.md)) |
| Recreation | ❓ unknown | Dropped and recreated on ACCESS_LOST and the like. On failure, fills with GDI and retries with exponential backoff (1 second up to 30 seconds) |
| `onlyVirtual` | ❓ unknown | **Not supported** (ignored; the normal virtual screen is captured) |
| `primonly` | used | **Ignored** (always the virtual screen; winvnc only ever passes false anyway) |
| Cursor | ❓ unknown | Drawn into the frame when `ShowCursorW8` is in effect |
| Notifying a resolution change | ❓ unknown | Sends `WM_APP+10` after a mismatch of 3 seconds or more |
| Rotated and non-BGRA outputs | ❓ unknown | Captured by GDI polling |

---

## 9. Open questions

- ❓ How the original DLL behaves on the Winlogon desktop (the only thing known is that black screens are reported). In the observation of 2026-10-31 (§7.1), however, winvnc does not use ddengine on Winlogon. The reported black screen may occur on the path where ddengine is started again right after returning to Default
- ❓ Handling of HDR and protected content (a screen playing DRM content)
- ❓ Enumeration order and duplicates of outputs with several GPUs (Optimus and the like)
- ❓ Desktop Duplication inside an RDP session (the forum reports it as slow under RDP)
- ❓ Every occasion on which the original sends `WM_APP+10` (this DLL sends it on its own rule)

Until they are checked on a real machine, these stay "unverified" for this DLL too (see the items in [testing.md](../testing.md) and the status in [verification.md](../verification.md)).
