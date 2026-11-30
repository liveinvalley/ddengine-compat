# Logging

## 1. Where the log goes

| Output | How to enable | Contents |
|---|---|---|
| `OutputDebugString` | Always on | Visible in a debugger or DebugView |
| The file `ddengine.log` | Put an empty file named `ddengine.debug` in the same folder as the DLL. It is looked for when the DLL is loaded; restarting the winvnc service makes sure of that | Appended to; never deleted or rotated |

Format of one line:

```
[ddengine HH:MM:SS.mmm Tnnnn] message
```

- `Tnnnn` is the thread ID. The capture thread is the one that logs `capture thread started`.
- Only starts, stops, switches, recreations and failures are logged. There is no per-frame logging.
- Lines longer than about 740 bytes are cut.

## 2. The winvnc log

Use both logs together: matching them by time shows when winvnc started or stopped the engine and when the DLL saw a switch. Set the following in the ini and restart the service; `WinVNC.log` appears next to winvnc.exe.

```ini
[admin]
DebugMode=2
DebugLevel=10
```

- `DebugMode=2` writes to a file. `DebugLevel` 9 or more includes winvnc's internal information.
- Put both back when you are done: the log grows quickly.

## 3. Messages

### Start and stop

| Message | Meaning | What to do |
|---|---|---|
| `Start primonly=… onlyVirtual=… waitMs=… area=(x,y)-(x,y) WxH` | A start. The capture area and its size | If the area is not what you expect, check the display layout |
| `note: onlyVirtual is not supported, capturing the normal area`<br>`note: primonly is ignored, winvnc always expects the virtual screen` | The argument was true and is ignored | By design ([L-1](known-issues.md)) |
| `capture thread started` | The capture thread is running | — |
| `StartW8V2 -> 1` | The start succeeded | — |
| `StartW8V2 -> 0` | The start failed; winvnc continues without the driver | See the lines just before |
| `capture thread not ready within 3000 ms, giving up` | The first GDI fill did not finish in 3 seconds, or the capture thread ended first | Report it if it happens on a real machine |
| `CreateFileMapping(changes) failed N`<br>`MapViewOfFile(changes) failed N`<br>`CreateFileMapping(fb) failed N`<br>`MapViewOfFile(fb) failed N`<br>`CreateEvent failed N`<br>`CreateThread failed N` | A shared object or the thread could not be created (N is the Windows error code) | Suspect low memory. `MapViewOfFile(fb) failed` after an `already existed` warning: see [KI-11](known-issues.md) |
| `out of memory: cannot allocate the N byte framebuffer copy` | The clean copy could not be allocated | With the 32-bit DLL and a large screen, use the 64-bit version ([KI-1](known-issues.md)) |
| `warning: framebuffer mapping already existed (stale instance?)`<br>`warning: change ring mapping already existed (stale instance?)` | Another engine in this session has the same named objects open | Another program using ddengine (a second winvnc, `ddtest`), or a capture thread that was let go ([KI-11](known-issues.md)) |
| `capture thread exiting` | The capture thread is ending | — |
| `Stopped` | A normal stop | — |
| `warning: capture thread did not stop in 10 s, leaking engine` | The stop gave up; the thread was let go | Restart winvnc. Report it |
| `leaked engine: DLL pinned until the process exits` | Follows the line above: the DLL will stay loaded | Same |
| `warning: could not pin the DLL (N); unloading it may crash the process` | Pinning failed | Restart winvnc at once. Report it |

### Input desktop

| Message | Meaning | What to do |
|---|---|---|
| `input desktop: A -> B` | The capture thread moved from desktop A to B (`(none)` the first time). `Winlogon` is the UAC, lock and logon desktop | Normal |
| `SetThreadDesktop(B) failed N` | The move failed; capture continues on the old desktop and it is tried again | N = 170 would mean the thread owns a window (unexpected). Report it |
| `GetUserObjectInformation(UOI_NAME) failed N` | The name of the input desktop could not be read; tried again 200 ms later. Logged once per error code | Report it if capture stops following |

### Outputs and duplications

| Message | Meaning | What to do |
|---|---|---|
| `duplicating output a/o (x,y) WxH` | A duplication was created for output o of adapter a | Check the number and size of the outputs |
| `duplication lost 0x…, recreating` | A frame could not be acquired; all duplications are recreated after 100 ms | Normal around a switch or a mode change. A problem if it keeps repeating |
| `DuplicateOutput a/o failed 0x…: using GDI, will retry` | No duplication for this output; it is captured with GDI and retried after 1, 2, 4 … 30 seconds | Check the GPU driver and whether an RDP session is connected |
| `D3D11CreateDevice(adapter a) failed 0x…: using GDI, will retry`<br>`CreateTexture2D(staging) failed 0x…: using GDI, will retry` | The device or the staging texture could not be created | Check the GPU driver |
| `output a/o rotated (n): using GDI` | A rotated output; captured with GDI permanently | By design ([L-2](known-issues.md)); slower |
| `output a/o format N not BGRA: using GDI` | An unexpected pixel format; captured with GDI permanently | Same |
| `CreateDXGIFactory1 failed 0x…: using GDI, will retry` | DXGI is unavailable; the whole screen is captured with GDI | Check the GPU, its driver and DirectX |
| `no DXGI output intersects the capture area: using GDI, will retry` | No usable output was found | Normal for a moment after a layout change. Otherwise check the GPU and driver |
| `EnumAdapters1(a) failed 0x…, will retry`<br>`EnumOutputs(a/o) failed 0x…, will retry` | Enumeration stopped part-way; monitors not found yet are not updated until the retry succeeds | Report it if it continues |
| `requesting restart from winvnc (display geometry changed), sink=…` | The capture area has differed from the virtual screen for 3 seconds; winvnc is asked to restart the engine. `sink=0x0`: its window was not found and nothing was sent ([KI-9](known-issues.md)) | Check in `WinVNC.log` whether the engine was restarted |

### GDI and cursor

| Message | Meaning | What to do |
|---|---|---|
| `BitBlt failed N` | A GDI capture failed; it is tried again | Can appear right after locking. May repeat quickly ([KI-4](known-issues.md)) |
| `CreateDIBSection(gdi) failed N` | The GDI capture buffer could not be created | Suspect low memory |
| `cursor overlay DIB unavailable (N)` | The cursor cannot be drawn into the image; everything else works | Suspect low memory |

### Panics

| Message | Meaning | What to do |
|---|---|---|
| `panic at <file>:<line>: …` | Where a panic happened. One of the next two lines follows | Report it, with this line |
| `<function>: panic: …` | The panic was caught in that export. `StartW8V2` then returns false | Same |
| `capture thread: panic: …; capture stopped` | The capture thread ended; the screen is no longer updated | Restart winvnc. Report it |

## 4. Reading the log

**A UAC prompt with winvnc as the caller** (winvnc stops the engine on `Winlogon` and starts it again on `Default`, [F-1](findings.md)):

```
input desktop: Default -> Winlogon
capture thread exiting
Stopped
Start primonly=0 onlyVirtual=0 waitMs=… area=(0,0)-(1920,1080) 1920x1080
capture thread started
input desktop: (none) -> Default
duplicating output 0/0 (0,0) 1920x1080
StartW8V2 -> 1
```

**A lock and unlock with `ddtest` as the caller** (the engine keeps running and follows the switches itself; several switches for one Win+L are normal, [F-7](findings.md)):

```
duplication lost 0x887a0001, recreating
input desktop: Default -> Winlogon
duplicating output 0/0 (0,0) 1920x1080
…
duplication lost 0x887a0001, recreating
input desktop: Winlogon -> Default
duplicating output 0/0 (0,0) 1920x1080
```

**The screen stays black**

- No `Start` line after returning to the desktop: winvnc did not start the engine. Look in `WinVNC.log`.
- `StartW8V2 -> 0`: the start failed; the lines before it say why.
- `input desktop:` lines appear but no `duplicating output`: creating the duplication fails for every output. Check the driver.
- Everything looks normal but the picture is black: report it, with both logs and, if possible, the output of a `ddtest` run ([testing.md](testing.md)).

## 5. Handling logs

- Look through a log before you share it. It is not expected to contain the computer name, the user name or screen contents.
- `ddengine.log` only grows ([KI-5](known-issues.md)). Remove `ddengine.debug` when you are done.
- With DebugView, run it as administrator and enable `Capture Global Win32`.
