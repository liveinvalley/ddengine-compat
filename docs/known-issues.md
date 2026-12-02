# Known issues

What is currently open, and what the DLL does not do by design. What has and has not been verified on real machines is in [verification.md](verification.md).

## Open issues

### KI-1 Memory use of the 32-bit DLL
- The DLL holds three framebuffer-sized images ([architecture.md §13](design/architecture.md#13-memory)). With a large virtual screen (several 4K monitors) a 32-bit winvnc may not have the address space.
- Effect: `StartW8V2` returns false with `out of memory: cannot allocate …` in the log, and winvnc continues without the driver. It does not crash.
- Workaround: use the 64-bit winvnc and `ddengine64.dll`.

### KI-2 The whole output is copied when a frame carries no usable change list
- When a frame has no move or dirty rectangles, or more than 128, the whole output is copied and reported as changed.
- Effect: more CPU use than necessary on such frames. The display is correct.

### KI-3 Recreation covers all outputs at once
- When the duplication of one output fails, all outputs are recreated together. While the failure lasts, that happens at each retry (at intervals that grow from 1 to 30 seconds), each time with a full-screen GDI fill.
- Effect: a short extra load and a full-screen update on monitors that were fine.

### KI-4 `BitBlt failed` can be logged many times per second
- A full fill that fails stays pending and is retried on every loop iteration, and each failure is logged.
- Effect: the log grows quickly while the condition lasts.

### KI-5 `ddengine.log` is not rotated
- The file keeps growing while `ddengine.debug` is in place.
- Workaround: remove `ddengine.debug` once you are done checking ([logging.md](logging.md)).

### KI-6 The DLL has no version resource
- Explorer's properties do not show a version.
- Workaround: the version is in the name of the release zip and in `CHANGELOG.md`.

### KI-7 The black test samples coarsely
- The black-frame guard looks at 32×32 points of the first frame. A first frame that is black except for small details between the sample points is treated as black and skipped (at most 20 times; [ADR-0005](adr/0005-black-first-frame-guard.md)).
- Effect: such a screen appears up to 20 frames late.

### KI-8 The cursor is drawn as a still image
- An animated cursor (the busy cursor, for example) shows the frame it had when it was drawn. It is redrawn when its shape or position changes.

### KI-9 A restart request cannot be sent from another desktop
- `WM_APP+10` goes to winvnc's sink window, which can only be found from the desktop winvnc created it on ([F-6](findings.md)). The log then shows `sink=0x0`.
- Effect: after a resolution change seen while the capture thread is on `Winlogon`, restarting the engine is left to winvnc's own handling.

### KI-10 The unread count restarts one batch early
- The ring takes "the screen event is not set" to mean that winvnc has read everything published so far. winvnc resets the event when it wakes, before it reads ([F-26](findings.md)), so the batch that woke it is counted as read while it is still unread.
- Effect: up to two bounds' worth of records (2 × 1000) can really be unread, one more than the ring's 1999 slots. If winvnc reads at the moment exactly 1999 or 2000 fine-grained records are unread, it cannot tell that the ring has lapped and misses them; the affected areas stay stale until they change again. This needs about 1000 records to be published between winvnc waking and reading, right after about 1000 were already pending, with no fold into a full-screen record in between. It has not been observed.
- Possible fix: lower `ChangeRing::MAX_UNREAD` so that two batches always fit in the ring. Not done: it changes the DLL's behaviour and would need a real-machine check.
- The current behaviour is pinned by the unit test `ring_03b`.

### KI-11 A capture thread that was let go shares the named objects with the next engine
- A thread that did not stop within 10 seconds keeps the mappings and events open ([ADR-0007](adr/0007-let-the-thread-go-on-stop-timeout.md)). The next start gets the existing objects: the log shows `framebuffer mapping already existed (stale instance?)` and the same for the change ring.
- Effect: if the virtual screen is the same size or smaller than before, the start succeeds and two threads write to the same framebuffer and ring. If it is larger, mapping the old, smaller object fails (`MapViewOfFile(fb) failed`), `StartW8V2` returns false, and winvnc continues without the driver.
- Workaround: restart winvnc. The condition is announced by `leaking engine` in the log.

### KI-12 After a device creation failure, creation is tried again for each output of that adapter
- Effect: the failure is logged once per output of the adapter instead of once. No functional harm.

### KI-13 The unread count overflows after 2^32 records without a read
- `ChangeRing::publish` adds the records it wrote to the unread count with no upper bound. If winvnc never resets the screen event, every publish past 1000 unread adds one more (a full-screen record), and at 4,294,967,295 the addition overflows: a panic in builds with overflow checks (tests, debug), a wrap to 0 in the released DLL, after which fine-grained records are published again although nothing was read. In the 32-bit DLL, `unread as usize + pending.len()` overflows near the same point.
- Effect: none in practice. At 60 publishes per second it takes about 2.3 years of winvnc not waking once while the engine keeps capturing.
- Found by proofs of `publish` from any ring state: with Kani on 2026-12-01 (not kept), and again with Verus ([testing.md §1.1](testing.md#11-proofs)), where `publish` requires that neither sum overflows.
- Possible fix: a saturating addition. Not done: it changes the DLL's code for a state that cannot be reached.

### KI-14 In the 32-bit DLL the framebuffer size can overflow `usize`
- `FbGeometry::bytes` (width × 4 × height) and `Inside::row_range` are computed in `usize`. Desktop coordinates allow up to 65535 × 65535 pixels, 16 GiB; in the 32-bit DLL the size wraps from 4 GiB on, in the released build without a panic. The mapping and the clean copy would then both be made with the wrapped size; the copies into the shared framebuffer index the clean copy first (bounds-checked), so the result is a panic or wrong rows, not a write outside the view.
- Effect: none in practice. It needs a virtual screen of more than 2^30 pixels (for example 32768 × 32768), which no 32-bit process could map anyway.
- Found by the Verus proof of the geometry, which covers a 32-bit `usize` ([testing.md §1.1](testing.md#11-proofs)); `bytes` and `row_range` therefore require that the size fits. On 64 bits it follows from the coordinate range.
- Possible fix: have `FbGeometry::of_area` refuse an area whose size does not fit (`checked_mul`). Not done: it changes the DLL's code for a size that cannot be used.

## Limitations

### L-1 `onlyVirtual` and `primonly` are ignored
- The whole virtual screen is always captured ([ADR-0006](adr/0006-always-virtual-screen.md)). winvnc only ever passes `primonly = false`.

### L-2 Rotated outputs and formats other than BGRA are captured with GDI
- Slower: polled every 100 ms.

### L-3 Windows 10 and later
- The binaries are built with Rust's standard Windows targets, which guarantee Windows 10 and later. winvnc would select ddengine on Windows 8 and 8.1 as well, but this DLL is untested there and may fail to load.

### L-4 The SC (Single Click) edition
- It embeds ddengine in the exe, so there is no DLL to replace.

### L-5 The UAC, lock and logon screens are not captured by this DLL when winvnc is the caller
- winvnc stops the engine on those desktops and captures them itself ([F-1](findings.md)). How they look depends on winvnc.

### L-6 The behaviour of the original DLL is unknown
- Its source is not published. Where this DLL may differ is listed in [§8 of the contract specification](spec/ultravnc-ddengine-contract.md#8-where-this-dll-differs-from-the-original).
