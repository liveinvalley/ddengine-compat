# Design

How the DLL (the `ddengine` crate) is built. Terms follow the [glossary](../glossary.md).
What winvnc expects is in the [contract specification](../spec/ultravnc-ddengine-contract.md); why things are the way they are is in the [ADRs](../adr/README.md); the facts about Windows and winvnc that the design reacts to are in the [findings](../findings.md).

---

## 1. Overview

```
 winvnc.exe (service)                            ddengine64.dll
┌──────────────────────────────┐   LoadLibrary  ┌──────────────────────────────────────┐
│ vncDesktopThread             │ ─────────────▶ │ StartW8V2 / StopW8 / LockW8 / …       │
│  - LockW8 / UnlockW8         │                │                                      │
│  - reads the change ring     │ ◀─ change recs ─│ one capture thread                    │
│                              │  shared memory │   ├ follows the input desktop         │
│                              │                │   ├ DXGI Desktop Duplication          │
│ vncDesktopSink (WM_APP+10)   │ ◀── frame ──── │   ├ GDI BitBlt (first fill, fallback) │
│                              │  shared memory │   └ cursor overlay                    │
└──────────────────────────────┘ ◀── events ─── └──────────────────────────────────────┘
```

- The DLL runs inside the winvnc process. While an engine is running there is exactly one capture thread.
- The DLL creates four named objects (two file mappings, two events); winvnc opens them after `StartW8V2` has returned true.
- The capture thread keeps a private copy of the screen without the cursor (the clean copy), copies changed parts into the shared framebuffer under the framebuffer lock, and then tells winvnc which rectangles changed.

## 2. Modules

Portable modules build and are unit-tested on any host. The Windows modules are under `win/`.

| Module | Role | Main items |
|---|---|---|
| `abi` | Names, values and layout fixed by winvnc. Layout pinned by compile-time assertions | `ChangesBuf`, `ChangesRecord`, `RecordType`, `NAME_*`, `WM_RESTART`, `SINK_CLASS` |
| `geometry` | Rectangles with their coordinate system in the type, the framebuffer geometry, pixel-row copies, tile differences | `Rect<S>`, `FbGeometry`, `Inside`, `Dirty`, `clip_to_framebuffer`, `copy_rows`, `copy_clipped`, `diff_tiles` |
| `deadline` | Times on the `GetTickCount` clock and the retry backoff | `Tick`, `Deadline`, `next_backoff` |
| `ring` | Producer side of the change ring | `ChangeRing`, `RingMemory` |
| `region` | A span of raw memory with its checked length: the only code that writes through the addresses Windows maps | `Region` |
| `slot` | The one current engine, and what `LockW8` / `UnlockW8` keep per thread | `EngineSlot`, `FbLock`, `HasFbLock` |
| `log` | `OutputDebugString` and `ddengine.log` | `dlog!` |
| `win::exports` | The seven exports and `DllMain`. Serialises start and stop, catches panics, pins the DLL when a thread was let go | `StartW8V2`, `StopW8`, `LockW8`, `UnlockW8`, `ShowCursorW8`, `HideCursorW8`, `StartW8` |
| `win::engine` | One capture session: start, stop, the capture thread and its loop | `Running`, `Shared`, `StartError`, `Stopped` |
| `win::shared` | The four named objects, and the only way to write the shared framebuffer | `SharedSession`, `FbWriter`, `FbLocked`, `CreateError` |
| `win::desktop` | Following the input desktop | `InputDesktop`, `AttachResult` |
| `win::output` | Desktop Duplication for one output, copying a frame into the clean copy, the black-frame guard | `CaptureOutput`, `Capture`, `DxgiDup`, `DupError`, `AdapterDevice` |
| `win::gdi` | Capturing with `BitBlt` (whole rectangle, or 64 px tile differences) | `GdiCapturer`, `GdiMode` |
| `win::cursor` | Drawing the cursor into the shared framebuffer and erasing it again | `CursorOverlay` |
| `win::util` | Small conversions at the Windows boundary | `rect_in`, `hr`, `win32_code` |

Unsafe code is confined to `ring`, `win` and the Windows half of `log`. `abi`, `geometry`, `deadline` and `slot` forbid it (`#![forbid(unsafe_code)]`), and every unsafe block carries a `// SAFETY:` comment (enforced by `clippy::undocumented_unsafe_blocks`).

## 3. Ownership and threads

Three kinds of thread touch the DLL: the thread that calls `StartW8V2` / `StopW8`, any thread that calls `LockW8` / `UnlockW8` / `ShowCursorW8` / `HideCursorW8`, and the capture thread. In the winvnc source that was read, one thread makes all the calls, but the interface does not promise it and the DLL does not depend on it ([F-4](../findings.md)).

What each may touch is separated into three values (`win::engine`):

| Value | Contents | Who owns it |
|---|---|---|
| `Shared` | The framebuffer lock, the stop flag, the "draw the cursor" flag | Everyone, through `Arc<Shared>`. It is `Sync` |
| `Running` | The thread handle, the "ended" channel, an `Arc` of the session | The API side. `stop` consumes it |
| `CaptureState` | Everything else: outputs, GDI capturer, clean copy, framebuffer writer, cursor overlay, change ring, input desktop, retry state | The capture thread. It is created on that thread and is not `Send`, so no other thread can reach it |

Two statics in `win::exports` hold the current engine:

- `API: Mutex<Option<Running>>`. Locking it serialises `StartW8V2` and `StopW8`; the running engine cannot be reached without it.
- `SLOT: EngineSlot<Shared>`. What `LockW8`, `UnlockW8` and the cursor calls use. Its own lock is held only to copy a pointer, so these calls never wait for a start or a stop ([ADR-0013](../adr/0013-lockw8-keeps-the-lock-it-took.md)).

| Object | Written by | Read by | Protection |
|---|---|---|---|
| Shared framebuffer | Capture thread | winvnc, between `LockW8` and `UnlockW8` | The framebuffer lock (`FbLock`, reentrant). Writing is only possible through `FbLocked`, which holds the lock |
| Clean copy | Capture thread | Capture thread | None needed (one thread) |
| Change ring | Capture thread | winvnc | Order of publishing: records, then the counter, then the event |
| DXGI and GDI objects | Capture thread | Capture thread | None needed (the types are not `Send`) |

`LockW8` records, per thread, the lock guard it took. `UnlockW8` releases the most recent one. The guard owns an `Arc` of the lock, so the matching `UnlockW8` always releases the lock that was taken, even if the engine was replaced in between, and the lock cannot be destroyed while held. A `LockW8` while no engine runs records "nothing", which keeps the calls paired.

## 4. Starting and stopping

### 4.1 Start (`StartW8V2` → `Running::start`)

1. Stop the current engine, if any (§4.2).
2. Read the virtual screen rectangle. This is the capture area; `primonly` and `onlyVirtual` are ignored ([ADR-0006](../adr/0006-always-virtual-screen.md)).
3. Create the four named objects (`SharedSession::create`). The change ring is zeroed and its counter set to 1; the framebuffer is zeroed.
4. Allocate the clean copy. The allocation is fallible (`try_reserve_exact`): if it fails, start fails instead of aborting winvnc.
5. Spawn the capture thread, handing it everything it will use.
6. Wait up to 3 seconds for the thread to report "ready", which it does after it has filled the framebuffer once with GDI and published it ([ADR-0004](../adr/0004-gdi-fill-before-ready.md)). If it does not (or the thread ends first), stop it and return false. winvnc then continues without the driver.

`StartW8` is `StartW8V2(primonly, false, 0)`.

### 4.2 Stop (`StopW8` → `Running::stop`)

1. Take the engine out of `SLOT` and `API`, set the stop flag.
2. Wait up to 10 seconds: first for the thread function to return (the "ended" channel disconnects), then for the OS thread itself to exit.
3. If it stopped: join it, close the shared objects, log `Stopped`.
4. If it did not: let it go. The thread owns `Arc`s of everything it uses, so nothing is freed under it. The DLL is pinned so that its code stays loaded ([ADR-0007](../adr/0007-let-the-thread-go-on-stop-timeout.md)).

`StopW8` always returns true. `DllMain` on process detach only sets the stop flag; it never waits (waiting for a thread under the loader lock deadlocks).

### 4.3 Panics

No panic may cross into winvnc: Rust would abort the process. Every export runs its body under `catch_unwind` and returns false (or nothing) after logging; the capture thread does the same and simply ends. A panic hook writes the location to the log first.

## 5. The capture loop

Before the loop, on the capture thread: follow the input desktop, create the duplications, fill the whole framebuffer with GDI, draw the cursor if asked to, publish, report "ready".

One iteration (`run` in `win::engine`), in this order:

```
1. follow_input_desktop    every 200 ms: compare the name of the input desktop
                           switched → drop duplications, full GDI fill pending, recreate now
2. check_geometry          every 1 s: does the capture area still equal the virtual screen?
                           mismatch for 3 s → post WM_APP+10 to winvnc (at most every 3 s)
3. create_duplications     when a recreate is pending and its deadline has passed
4. GDI fill (Overwrite)    while a full fill is pending, until it succeeds
5. pace_frame              sleep so that frames are at least waitMs apart (1000 / MaxFPS)
6. pump_duplications       AcquireNextFrame per duplicated output → copy changed parts into the
                           clean copy → copy those into the framebuffer under the lock
                           a failure → drop all duplications, full GDI fill pending, recreate after 100 ms,
                           and start the next iteration
7. poll_gdi_outputs        every 100 ms, outputs without a duplication: BitBlt and compare 64 px tiles
8. cursor overlay, flush   redraw the cursor if needed, publish the pending rectangles
```

Why this order:

- **1 first**: after a switch, duplications of the previous desktop are useless. Follow the desktop before anything else.
- **4 before 6**: the first frame of a new duplication may be black or late. The framebuffer already holds the GDI image by then.
- **6 before 8**: the cursor is drawn after the frame is final. Copying a rectangle that overlaps the drawn cursor erases the whole cursor, and step 8 draws it again in the same iteration.

With exactly one duplicated output the thread blocks in `AcquireNextFrame` for up to 100 ms, so an idle screen costs almost nothing. With several, each is polled with a zero timeout and the thread sleeps 10 ms per iteration, so that one still monitor does not hold back the others ([F-14](../findings.md)). With none, it sleeps 30 ms.

## 6. Outputs and duplications

An output is one monitor that intersects the capture area. Its capture is `Capture::Dxgi(DxgiDup)` or `Capture::Gdi`.

`create_duplications` rebuilds the list of outputs from scratch: it enumerates adapters and outputs, skips those not attached to the desktop or outside the capture area, and tries to create a duplication for each (`DxgiDup::create`: D3D11 device per adapter, `DuplicateOutput1` with BGRA or else `DuplicateOutput`, format check, staging texture).

| Outcome | The output becomes | Retried |
|---|---|---|
| Duplication created | `Dxgi` | — |
| Rotated output, or a format other than BGRA | `Gdi` | No (permanent) |
| Device, `DuplicateOutput` or staging texture failed | `Gdi` | Yes |
| No DXGI factory, or no output intersects the capture area | One `Gdi` output covering the whole capture area | Yes |
| Enumeration itself failed part-way | The outputs found so far are used | Yes |

The retry state is one value:

```
enum Duplications { Live, Recreate { at: Deadline, backoff_ms } }

   Recreate ──create_duplications, nothing to retry──▶ Live
      ▲  │                                              │
      │  └─ something to retry: at = now + backoff,     │ a frame could not be acquired
      │     backoff doubles (1 s → 30 s)                │ (recreate after 100 ms)
      └──────────────────────────────────────────────── ┘
   input desktop switched (from either state): Recreate now, backoff back to 1 s
```

Recreation always covers all outputs ([KI-3](../known-issues.md)).

### 6.1 One frame (`DxgiDup::acquire_into`)

1. `AcquireNextFrame`. A timeout is not an error. Any other failure (`DXGI_ERROR_ACCESS_LOST` and so on) means the duplications must be recreated.
2. A frame with `LastPresentTime == 0` carries only pointer information; its image is not used.
3. Decide what to copy: the whole frame for the first frame after creation, otherwise the move and dirty rectangles (the whole frame when there is no metadata or more than 128 rectangles).
4. Copy on the GPU into the staging texture, then `Map` it. `Map` waits for the copies. The frame is released only after the mapping is gone: the mapping borrows the frame, so the other order does not compile ([F-10](../findings.md)).
5. First frame only: if a 32×32 sample of it is pure black, skip it, up to 20 times ([ADR-0005](../adr/0005-black-first-frame-guard.md)).
6. Copy the rectangles, clipped to the framebuffer, into the clean copy and report them.

## 7. Publishing changes

Rectangles written to the clean copy are copied to the shared framebuffer under the lock and collected in `pending` (a `Dirty`). `flush` publishes them:

```
flush
   │ pointer changed → SetEvent(pointer event)
   │ pending empty → done
   │ consumer_idle = the screen event is not set (winvnc has reset it)
   ▼
ChangeRing::publish(pending, consumer_idle)
   │ consumer_idle → unread = 0
   │ unread + pending > 1000 → replace pending by one full-screen rectangle
   │ else pending > 200 → replace pending by its bounding rectangle
   ▼
write the records at counter+1 … (indices cycle 1..1999, index 0 is never used)
fence, store the counter, fence
unread += records written
   ▼
flush: at least one record written → SetEvent(screen event)
```

- Every record has type `Blit` (12). winvnc treats a rectangle as a hint and compares that area itself, so reporting too much is correct but slower, and reporting too little leaves stale pixels.
- `unread` counts the records published since winvnc last reset the event. winvnc resets it on waking, before it reads ([F-26](../findings.md)), so the count is an approximation of what is really unread ([KI-10](../known-issues.md)). Folding into one full-screen record keeps the ring from lapping winvnc while it is not reading ([ADR-0008](../adr/0008-ring-overflow-full-screen.md)).

## 8. Keeping the screen from going black

The reason this DLL exists. Three measures work together:

| Stage | Mechanism | Where |
|---|---|---|
| 1 | Fill the whole framebuffer with GDI before `StartW8V2` returns | Before the loop; `Running::start` waits for it |
| 2 | Fill it again with GDI right after an input desktop switch or a lost duplication | Step 4 of the loop |
| 3 | Do not let an all-black first DXGI frame overwrite that image (at most 20 skips per duplication) | `DxgiDup::acquire_into` |

All three depend on step 1 of the loop: GDI reads the desktop of the calling thread, so the thread must already be on the input desktop ([ADR-0003](../adr/0003-follow-input-desktop.md)).

## 9. Cursor overlay

When `ShowCursorW8` is in effect (the viewer does not draw the cursor itself), the cursor is part of the image. `CursorOverlay` draws it with `DrawIconEx` into a DIB section placed on the framebuffer mapping, and remembers the rectangle. To erase it, the pixels under it are restored from the clean copy. The overlay is redrawn when the cursor shape, its position or the flag changes, and after any update that overlapped it. The cursor is drawn as a still image ([KI-8](../known-issues.md)).

## 10. Rules held by types

Rules that would otherwise live in comments are part of the types, so breaking them is a compile error, in release builds too.

| Rule | How it is held |
|---|---|
| The capture thread never uses memory that has been freed | The thread owns `Arc`s of everything it uses. A thread that does not stop is let go, not torn down |
| `UnlockW8` releases the lock that the matching `LockW8` took, and that lock still exists | The per-thread record holds the guard (`ArcReentrantMutexGuard`), which owns the lock. The guard is not `Send` |
| Only the capture thread touches the capture state | `CaptureState` is created on that thread and is not `Send` |
| The shared framebuffer is written only under the framebuffer lock | Writing needs an `FbLocked`, obtained from `FbWriter::lock`. Drawing and erasing the cursor take `&mut FbLocked` |
| No Rust reference to the shared framebuffer exists (GDI and winvnc touch the same bytes) | `FbLocked` offers copy operations, never a `&mut [u8]` |
| A session is complete or does not exist | `SharedSession::create` returns `Result`. Every handle and view closes itself |
| The mappings outlive everything that points into them | The change ring and the cursor DIB hold an `Arc` of the session |
| Capture calls are made only on a duplicated output; a half-built duplication cannot exist | `enum Capture { Dxgi(DxgiDup), Gdi }`. `DxgiDup::create` returns a complete value or a `DupError` |
| A frame is released after the staging texture is unmapped, on every path | `AcquiredFrame` and `Mapped` are guards, and `Mapped` borrows the frame |
| Coordinate systems are not mixed up | `Rect<Desktop>`, `Rect<Fb>`, `Rect<Local>`. Conversions are named functions |
| Memory mapped from Windows is used only within its checked length | `Region` pairs the address with the length `MappedView::map` checked; it offers copies that refuse what does not fit, and gives the ring only when it is long enough and aligned |
| A pixel copy stays inside the framebuffer | `Inside` can only be made by `FbGeometry::clip` / `whole`. The copy functions take `&Inside` |
| Nothing empty or out of range reaches the change ring | `Dirty` only accepts `Inside` |
| The rects to publish all belong to one framebuffer | `Dirty` is made for one `FbGeometry`; a rect of another one makes it the whole framebuffer |
| A framebuffer has a positive width and height, lies within the coordinate range and fits in memory | `FbGeometry::of_area` checks all three and returns `Option` |
| A retry deadline exists only while a retry is pending | `enum Duplications { Live, Recreate { at, backoff_ms } }` |
| The black-frame count exists only while the first frame is awaited | `enum FrameState { AwaitingFirst { black_skips }, Streaming }` |
| Tick arithmetic wraps; "never" is not a tick value | `Tick` offers only wrapping operations. "Never" is `Option<Tick>` |
| The thread returns to its original desktop on the same thread, also after a panic | `InputDesktop` is not `Send` and does it in `Drop` |
| A failure that needs the DLL pinned cannot be ignored | `StartError` and `Stopped` are `#[must_use]` |

What types cannot hold, and review has to: the contract with winvnc (layout, how the ring is read, the order of events), D3D semantics (`Map` waits for the GPU), pinning the DLL, and two sessions having the same named mapping open ([KI-11](../known-issues.md)).

## 11. Timing and limits

The values are constants in the code; if this table disagrees, the code is right.

| Meaning | Constant | Value | Module |
|---|---|---|---|
| Input desktop check interval | `DESKTOP_POLL_MS` | 200 ms | `win::engine` |
| Geometry check interval | `GEOMETRY_POLL_MS` | 1000 ms | `win::engine` |
| Geometry mismatch tolerated before asking winvnc to restart | `RESTART_GRACE_MS` | 3000 ms | `win::engine` |
| Minimum interval between restart requests | `RESTART_POST_MIN_MS` | 3000 ms | `win::engine` |
| First retry after a failed duplication | `DUP_RETRY_INITIAL_MS` | 1000 ms | `win::engine` |
| Retry backoff cap (doubling) | `DUP_RETRY_MAX_MS` | 30000 ms | `win::engine` |
| Recreate delay after a lost duplication | `DUP_RECREATE_AFTER_LOST_MS` | 100 ms | `win::engine` |
| `AcquireNextFrame` wait, one duplicated output | `ACQUIRE_TIMEOUT_SINGLE_MS` | 100 ms | `win::engine` |
| `AcquireNextFrame` wait, several | `ACQUIRE_TIMEOUT_MULTI_MS` | 0 ms | `win::engine` |
| Sleep per iteration, several duplicated outputs | `MULTI_OUTPUT_SLEEP_MS` | 10 ms | `win::engine` |
| GDI polling interval | `GDI_POLL_MS` | 100 ms | `win::engine` |
| Sleep per iteration, no duplicated output | `IDLE_SLEEP_MS` | 30 ms | `win::engine` |
| Start waits for the first fill | `START_READY_TIMEOUT_MS` | 3000 ms | `win::engine` |
| Stop waits for the thread | `STOP_TIMEOUT_MS` | 10000 ms | `win::engine` |
| GDI tile size | `TILE_PX` | 64 px | `win::gdi` |
| Black first frames skipped | `MAX_BLACK_SKIPS` | 20 | `win::output` |
| Black test sample grid | `BLACK_SAMPLE_GRID` | 32 × 32 | `win::output` |
| Move and dirty rectangles before copying the whole frame | `MAX_DIRTY_RECTS` | 128 | `win::output` |
| Pending rectangles before publishing their union | `ChangeRing::MAX_PENDING_BEFORE_UNION` | 200 | `ring` |
| Unread records before publishing one full-screen record | `ChangeRing::MAX_UNREAD` | 1000 | `ring` |
| Ring slots (valid indices 1..1999) | `MAX_CHANGES_BUF` | 2000 | `abi` |

## 12. Behaviour on failure

| Failure | Behaviour |
|---|---|
| A named object cannot be created, or the clean copy cannot be allocated | `StartW8V2` returns false. winvnc continues without the driver |
| The first GDI fill does not finish in 3 seconds | `StartW8V2` stops the thread and returns false |
| No DXGI factory, device or duplication | The affected outputs are captured with GDI; retried with a doubling interval |
| `AcquireNextFrame` fails | All duplications are dropped, the framebuffer is refilled with GDI, recreation after 100 ms |
| `BitBlt` fails | Logged. A pending full fill stays pending and is tried again on the next iteration |
| `OpenInputDesktop` or `SetThreadDesktop` fails | Capture continues on the current desktop; tried again 200 ms later |
| The cursor DIB cannot be created | The cursor is not drawn; everything else works |
| The capture area no longer matches the virtual screen | After 3 seconds, `WM_APP+10` asks winvnc to restart the engine |
| The stop does not finish in 10 seconds | The thread is let go and the DLL is pinned |
| A panic | Logged; the export returns false or nothing, or the capture thread ends |

The log line for each case is in [logging.md](../logging.md).

## 13. Memory

Three framebuffer-sized images exist while an engine runs: the shared framebuffer, the clean copy, and the DIB that GDI captures into. The cursor DIB lies on the shared framebuffer and costs nothing extra.

| Virtual screen | One image | Total |
|---|---|---|
| 1920 × 1080 | about 8.3 MB | about 25 MB |
| 3840 × 2160 | about 33 MB | about 100 MB |
| 7680 × 2160 | about 66 MB | about 200 MB |

This matters for the 32-bit DLL ([KI-1](../known-issues.md)).
