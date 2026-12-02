# Verification status

What has been checked for the current DLL, on what, and what has not. The procedures and pass criteria are in [testing.md](testing.md); this page holds the results. Update it whenever a check is done.

Summary: the source as it is now (unreleased, after 0.3.0) has been checked on **one machine** (Windows 11, x64) on 2026-12-02: with `ddtest`, and inside winvnc for UAC, lock, sign-out, sign-in, resolution changes, a second monitor connected and disconnected, and resume from sleep (T-01 to T-07; §2 says which of these rest on the log and which on the tester's report). The binary was a cross-build, not the released one. Everything else in the list of §3 is open. Try it on one machine of your own before relying on it.

## 1. Checked automatically

`scripts/build-cross.sh` runs these locally (for the host and, cross-built, for Windows); CI (`ci.yml`) runs them on every push with the MSVC toolchain. The proofs are run by `scripts/verus.sh` and `scripts/kani.sh`, and by their own CI jobs.

| Check | Covers | Does not cover |
|---|---|---|
| Unit tests of `ddengine` (40) | The portable modules: ABI layout, change ring (wrap, unread, folding), geometry (clipping, tile differences, row copies), deadlines and backoff, the engine slot (`LockW8` / `UnlockW8` pairing, including a race) | Anything under `win/` |
| Unit tests of `ddtest` (10) | Counting records across the wrap, the black share, the BMP header, argument parsing, the layout as `ddtest` states it | Its Windows side |
| Verus proofs of `ddengine` ([testing.md §1.1](testing.md#11-proofs)). Run locally on 2026-12-02 with Verus 0.2026.11.29.f823b28: all pass (116) | For every input: deadlines across the tick wrap; that clipped rects and their rows lie inside the framebuffer, for 32 and 64 bits; what the pixel copies copy, byte by byte, and that they refuse buffers that do not fit; that the tile comparison reports the differing tiles, no more and no fewer; exactly what one call of `publish` writes, where, and what it does to the unread count, from any ring state with any rects | Two threads, anything under `win/` |
| Kani proofs of `ddengine` (10; [testing.md §1.2](testing.md#12-kani-proofs-of-what-verus-trusts)). Run locally on 2026-12-02 with Kani 0.68.0: all pass | What the Verus proofs trust in the change ring: the raw write puts one record at its place and changes no other, and each slot is its own place inside the buffer; the atomic is the buffer's counter, and reads back as stored; the memory mapped from Windows is used only within its checked length, and holds the ring only when long enough and aligned (`region.rs`); `std::mem::replace` does what its assumed specification says | Two threads, the 32-bit build, that Windows maps what was asked for |
| Clippy with warnings as errors, including `undocumented_unsafe_blocks` | Both crates, for Windows and for the host | — |
| Build for x64 and x86 | That both crates compile and link for Windows | Behaviour |
| Export check (`tools/check_exports.py`) | The DLL exports the seven functions with undecorated names | Their behaviour |

The Windows modules of the DLL (about 2,400 lines: capture, desktops, shared objects, exports) have no automated tests. They are covered only by the manual checks below.

## 2. Checked on a real machine

| Date | Machine | Binary | What | Result |
|---|---|---|---|---|
| 2026-11-02 | Windows 11, x64, single 1920×1080 monitor, UltraVNC (`UltraVNC_1830_…`) as a service, "Video driver" on | `ddengine64.dll`, GNU-target cross-build of the 0.2.0 source (1,160,192 bytes) | `ddtest` capture run with Win+L (T-02 with `ddtest` as the caller) | Pass |
| 2026-11-02 | same | same | `ddtest --api-walk` (T-11) | Pass, 0 failures |
| 2026-11-02 | same | same, installed into winvnc | UAC (T-01), lock and unlock (T-02), sign-out (T-03), sign-in (T-04), reboot | No black screen |
| 2026-12-02 | Windows 11, x64, single 1280×1024 monitor | `ddengine64.dll` (1,161,728 bytes) and `ddtest64.exe`, GNU-target cross-build of `main` at `484976c` (`scripts/build-cross.sh`) | `ddtest`, 10 seconds: no `mapping already existed` in the log ([testing.md §2.1](testing.md#21-before-you-start)) | Pass |
| 2026-12-02 | same | same | `ddtest` capture run, 120 seconds, with Win+L ([testing.md §2.2](testing.md#22-capture-run)) | Pass, including the log criterion after the last desktop switch. None of the lines that refuse an input appeared (see below) |
| 2026-12-02 | same | same | `ddtest --api-walk` (T-11) | Pass, 0 failures |
| 2026-12-02 | Windows 11, x64, UltraVNC 1.8.3.0 with "Video driver" on, watched with the UltraVNC viewer. 1280×720 at the start | same DLL, installed into winvnc | UAC, lock and unlock, sign-out, sign-in (T-01 to T-04) | Pass, as reported. `ddengine.log` shows four round trips to `Winlogon` that meet the log criteria (below) |
| 2026-12-02 | same | same | Resolution changes (T-05): 1280×720 → 1920×1080 → 1600×900 | Pass, by the log |
| 2026-12-02 | same, a 3840×2160 monitor added to the right of the 1920×1080 one | same | Second monitor connected and disconnected (T-06) | Pass, by the log |
| 2026-12-02 | same, both monitors connected | same | Sleep and resume (T-07) | Pass, by the log |

- These results are as reported by the tester. Log excerpts were not kept, so there is no verdict by the log criteria of [testing.md](testing.md) for them.
- The `ddtest` used on 2026-11-02 was the tool as it existed then. The `ddtest` in this repository is a rewrite with the same output format; it was first run on a real machine on 2026-12-02 (64-bit).
- What `ddengine.log` of the winvnc session of 2026-12-02 shows (18:55:54 to 19:08:43; the verdicts "by the log" are by its criteria, and the picture in the viewer was not reported item by item; `WinVNC.log` was not examined, so the winvnc half of T-02's criterion is open):
  - Four switches `Default -> Winlogon`. Each time `Stopped` follows within 0.4 s, without `leaking engine`; each later `Start` is followed by `input desktop: (none) -> Default` and `duplicating output` within 0.2 s. The fourth `Start` comes from another thread of winvnc, 17 s later (a sign-out and sign-in).
  - Resolution, twice: `duplication lost`, the output duplicated at its new size, `requesting restart from winvnc (display geometry changed)` after 3.3 to 3.5 s, and a `Start` with the new `area=` 4.6 and 4.8 s after the loss (`area=(0,0)-(1920,1080)`, then `(0,0)-(1600,900)`). In those seconds the framebuffer and the output had different sizes; nothing was refused and nothing panicked.
  - Second monitor: winvnc restarted the engine itself; `Start … area=(0,0)-(5760,2160)`, then `duplicating output 0/0 (0,0) 1920x1080` and `duplicating output 0/1 (1920,0) 3840x2160`. Whether the viewer showed the second monitor was not reported.
  - Once, with both monitors: `duplication lost`, then `DuplicateOutput 0/0 failed 0x80070005: using GDI, will retry` and the same for `0/1`, and both duplicated again 1.7 s later. The first time the GDI fallback and its retry were seen on a real machine; what caused it was not reported.
  - Resume from sleep (19:08:24, after seven minutes without a line): `duplication lost`, and both outputs duplicated again 1.1 s later. No desktop switch and no `0x80070005` this time.
  - Second monitor disconnected (19:08:38): `duplication lost`, `duplicating output 0/0 (0,0) 1600x900` alone, `requesting restart from winvnc (display geometry changed)` after 3.0 s, and `Start … area=(0,0)-(1600,900)` 4.3 s after the loss. The framebuffer shrank from 5760×2160; the new, smaller views passed the length check.
  - None of the lines that refuse an input (next item), no `panic`, no `mapping already existed`.
- The run of 2026-12-02 was the first on a real machine for the changes made after 0.3.0, which check at run time what comes from Windows ([CHANGELOG](../CHANGELOG.md), Unreleased). The start succeeded, so the views passed the new length check (`VirtualQuery`), and `ddengine.log` had none of these lines: `MapViewOfFile(…) gave … bytes, … needed`, `the change ring's view cannot hold the ring`, `a framebuffer row lies outside the view`, `cannot capture this area`, `a changed rect lies outside the mapped frame`, `gdi: a buffer is smaller than the framebuffer`.

Under Wine + Xvfb (no Desktop Duplication, so the GDI path only; [F-24](findings.md)): `ddtest --api-walk` had 0 failures for the 64-bit and the 32-bit DLL (2026-10-31), and a capture run produced snapshots of the screen.

## 3. Not verified

### 3.1 Binaries and tools

| Item | Why it matters |
|---|---|
| The released DLL (MSVC target) on a real machine | The checks in §2 used a cross-built DLL: the same source, a different binary ([F-18](findings.md)) |
| The 32-bit DLL (`ddengine.dll`) on a real machine | Only run under Wine |
| The 32-bit `ddtest` (`ddtest32.exe`) of this repository on a real machine | The 64-bit one was run on 2026-12-02 (§2); the 32-bit one only under Wine |
| The release workflow (`release.yml`) in this repository layout | Only its parts have been run locally (tests, clippy, a cross-build). Push a release-candidate tag first |

### 3.2 Environments

Tried once, on one machine (§2): a resolution change, a second monitor to the right of the first connected and disconnected, resume from sleep. Not tried: Windows 10, Windows Server, a monitor to the left of or above the primary (negative coordinates), more than two monitors, what the viewer shows of a second monitor, an RDP session connected (T-08), no GPU or a disabled driver (T-09), several GPUs, HDR, protected (DRM) content, rotated monitors.

### 3.3 Paths that cannot be triggered on purpose

These are implemented and reviewed but have never run on a real machine, because there is no way to cause the condition:

| Path | Log line that would show it | Decision |
|---|---|---|
| The stop does not finish in 10 seconds; the thread is let go and the DLL pinned | `leaking engine`, `DLL pinned until the process exits` | [ADR-0007](adr/0007-let-the-thread-go-on-stop-timeout.md) |
| The first GDI fill does not finish in 3 seconds; the start is abandoned | `capture thread not ready within 3000 ms, giving up` (seen once under Wine, [F-24](findings.md)) | [ADR-0004](adr/0004-gdi-fill-before-ready.md) |
| A panic inside an export or the capture thread | `panic at …`, `…: panic: …` | [ADR-0014](adr/0014-rust-and-rules-in-types.md) |
| The clean copy cannot be allocated (T-12 would trigger it) | `out of memory: cannot allocate …` | [KI-1](known-issues.md) |
| No DXGI factory | `CreateDXGIFactory1 failed …: using GDI, will retry` | [ADR-0002](adr/0002-dxgi-desktop-duplication.md) |
| DXGI enumeration fails part-way | `EnumAdapters1(…) failed …`, `EnumOutputs(…) failed …` | [ADR-0002](adr/0002-dxgi-desktop-duplication.md) |

### 3.4 Not measured

- Performance (CPU and memory while idle, during video playback, on a full-screen rebuild, on the GDI path).
- Endurance (a connection held for hours; repeated UAC, lock and sign-in over a day).

## 4. Results by checklist item

| Item | Result | Date | Notes |
|---|---|---|---|
| T-01 UAC | Pass (as reported) | 2026-12-02 | §2; the log criteria hold for the four `Winlogon` round trips, which were not told apart. Before: 2026-11-02 with the 0.2.0 source |
| T-02 Lock and unlock | Pass (as reported) | 2026-12-02 | §2; as T-01. `WinVNC.log` not examined. Also with `ddtest` as the caller |
| T-03 Sign-out | Pass (as reported) | 2026-12-02 | §2; `Stopped` without `leaking engine` in the log |
| T-04 Sign-in | Pass (as reported) | 2026-12-02 | §2; followed to `Default` in the log |
| T-05 Resolution change | Pass | 2026-12-02 | §2; by the log, to a larger and to a smaller size |
| T-06 Monitor connected and disconnected | Pass | 2026-12-02 | §2; by the log |
| T-07 Resume from sleep | Pass | 2026-12-02 | §2; by the log, with two monitors |
| T-08 RDP session connected | Not done | | |
| T-09 No GPU | Not done | | |
| T-10 Backoff intervals | Not done | | |
| T-11 API walk | Pass | 2026-12-02 | §2; with the `ddtest` of this repository, 64-bit. Before: 2026-11-02 with the earlier `ddtest` |
| T-12 32-bit DLL with a large screen | Not done | | |
| T-13 Through a VNC proxy | Not done | | |
| T-14 Window moved between monitors | Not done | | |
| T-15 Semi-transparent window | Not done | | |
| T-16 Full-screen video | Not done | | |
| T-17 Cursor | Not done | | |
| T-18 Start-wait timeout | Cannot be triggered | | §3.3 |
