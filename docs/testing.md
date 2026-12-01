# Testing

How to check the DLL, and what counts as a pass. Results are recorded in [verification.md](verification.md).

| Level | What | Where | Needs |
|---|---|---|---|
| L0 Build and unit tests | Both crates build; the portable logic passes its unit tests; clippy is clean | Any host, CI | A Rust toolchain |
| L0 Proofs | The Kani proofs of the portable logic hold ([§1.1](#11-proofs)) | Linux, CI | Kani; z3 for one set |
| L1 Exports | The DLL exports the seven functions | Any host, CI | Python with `pefile` |
| L2 The DLL alone | `ddtest` drives the DLL the way winvnc does | A real Windows session, as SYSTEM | The DLL and `ddtest` |
| L3 Inside winvnc | Operations checked in a viewer, with the logs | A real machine with UltraVNC as a service | A viewer on another PC |
| L4 Endurance | A connection held for hours | A real machine | Time |

CI covers L0 and L1 only: its runners cannot run Desktop Duplication ([F-25](findings.md)).

---

## 1. L0 and L1: build, unit tests, exports

On Windows (rustup stable, the Visual Studio C++ build tools):

```
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --target x86_64-pc-windows-msvc
cargo build --release --target i686-pc-windows-msvc
python tools/check_exports.py target/x86_64-pc-windows-msvc/release/ddengine.dll target/i686-pc-windows-msvc/release/ddengine.dll
```

On Linux, macOS or in the dev container ([devcontainer.md](devcontainer.md)):

```
./scripts/build-cross.sh      # unit tests, clippy, both crates for x64 and x86, export check → out/
```

- `cargo test` on Windows runs the unit tests with the Windows modules compiled in. On other hosts only the portable modules are built.
- `check_exports.py` exits with 0 when all seven (`StartW8`, `StartW8V2`, `StopW8`, `LockW8`, `UnlockW8`, `ShowCursorW8`, `HideCursorW8`) are present.
- The cross-built files in `out/` are for checking. They are not the released binaries ([F-18](findings.md)).

### 1.1 Proofs

Some properties of the portable modules are proved with [Kani](https://model-checking.github.io/kani/), a model checker for Rust. A unit test checks the values it was given; a proof checks every value the inputs can take.

```
cargo install --locked kani-verifier --version 0.68.0 && cargo kani setup    # once
./scripts/proofs.sh              # all three sets below
cargo kani -p ddengine           # the first set only: needs nothing but Kani
```

The proofs sit next to the code, in `#[cfg(kani)]` modules at the end of `ring.rs`, `geometry.rs` and `deadline.rs`. They are not part of `cargo test` or `build-cross.sh`; CI runs them in their own job. The times below are from one machine (aarch64, Kani 0.68.0); small changes to a proof have moved them by a factor of two. There are three sets, because two of them need more than Kani alone:

| Set | Modules | Needs | Time, memory |
|---|---|---|---|
| `base` | `*::proofs` | Kani | 2.5 minutes, 0.4 GB (the row proof is 1.5 minutes of it) |
| `z3` | `geometry::z3_proofs` | The feature `proofs-extra`, Kani's unstable function contracts and stubbing, z3 5.4.1 started through `tools/z3-intblast` | 30 seconds, 0.2 GB |
| `arrays` | `ring::wide_proofs` | The feature `proofs-extra`, CBMC's array theory (an unstable Kani option) | 40 seconds, 1.5 GB |

What is proved:

| Module | Statement | Set | Assumed |
|---|---|---|---|
| `ring` | For any value of the counter, the next index is 1 to 1999, never 0; a valid counter advances by one and 1999 wraps to 1 | `base` | Nothing |
| `ring` | `publish`, writing two records into a real change buffer, for any value of the counter: no index is out of range, index 0 is not written, the published counter is 1 to 1999; from a valid counter the two records are where the contract's rule puts them | `base` | Two fixed rects, a new ring |
| `ring` | One call of `publish` on a ring in any state (any counter, any unread count, winvnc idle or not), with one or two pending rects of any content: the rects are written in order, or one full-screen record once the unread count would pass 1000; the unread count becomes what it was (0 if idle) plus the records written; the records are where the contract's rule puts them and the counter names the last one; no other slot of the buffer changes, slot 0 included | `arrays` | Unread count below 2^32 - 1 ([KI-13](known-issues.md)); a buffer that is zero except for one arbitrary slot; desktop coordinates within -32768 to 32767 |
| `geometry` | `clip` and `whole` yield only non-empty rects inside the framebuffer; `union` and `intersect` keep them inside; a clipped rect reads inside the output-local rect it came from | `base` | Desktop coordinates, and the output-local rect, within -32768 to 32767; for `union`, both rects from the same framebuffer |
| `geometry` | Every row of such a rect is a non-empty byte range inside a framebuffer-sized buffer (`bytes`), for a framebuffer of any size | `base`, and again in `z3` | Desktop coordinates within -32768 to 32767 (width and height up to 65535); a 64-bit `usize` |
| `deadline` | A deadline is due exactly from its delay on, across the wrap of the tick counter; the backoff stays at or below its cap | `base` | The deadline is checked within 2^31 ms (24.8 days) of it |

The row statement is proved twice. The two proofs share the statement and the way a framebuffer and a rect are generated; they differ in how the hard step is proved. That step is a comparison of two products (row × stride against height × stride), which a SAT solver does not finish on at 16 bits. In `base`, the proof walks the solver through the long multiplication, one bit of the stride at a time. In `z3`, the step is a function contract that z3 proves with integer arithmetic, in a fraction of a second.

What to know when changing the code:

- **A proof that has stopped working usually hangs instead of failing.** `scripts/proofs.sh` and the CI job run under time limits for that reason.
- The `base` row proof depends on the order of the factors: `row_range` and `bytes` both write the stride first. With either one swapped it does not finish. The `z3` proof still passes with `bytes` swapped, but slowly (4 minutes instead of 16 seconds).
- The `z3` proof does not finish on plain z3; it needs the options the wrapper in `tools/z3-intblast` adds.
- The `arrays` proofs do not finish without the array option. The option is given to them alone: on an earlier form of another proof it reported a failure that was not one.

What the proofs do not say:

- `publish` is proved one call at a time, for one or two pending rects. Three or more rects, the path that replaces more than 200 pending rects by their union, and the value 200 itself are covered only by the unit tests.
- Nothing about two threads: Kani treats the atomic store and the fences as ordinary sequential steps. That the records are visible before the counter, and anything about winvnc reading at the same time ([KI-10](known-issues.md)), is not proved.
- They run on a 64-bit host. The 32-bit DLL's `usize` arithmetic is not covered.
- The three sets rest on different things: `base` on Kani and its SAT solver; `z3` also on z3's integer-based solver and on Kani's contract mechanism; `arrays` also on CBMC's array theory.

The unit tests cover the portable modules only. The Windows modules, where the defects that matter would be, are covered by L2 and L3. All unit tests passing says nothing about them.

## 2. L2: ddtest

`ddtest` loads the DLL, starts the engine, opens the named objects and reads the change ring and the framebuffer, as winvnc would. It states the contract on its own ([ADR-0015](adr/0015-ddtest-states-the-contract-independently.md)).

```
ddtest.exe [dllpath] [seconds]      capture run (default: ddengine64.dll or ddengine.dll, 60 s)
ddtest.exe --api-walk [dllpath]     public API state transitions
```

### 2.1 Before you start

- **No other engine in the session.** If winvnc is running with the video driver on, it and `ddtest` open the same named objects ([F-19](findings.md)). Stop the winvnc service or put it in hook mode (`[poll] EnableDriver=0`, `EnableHook=1`), then run `ddtest` for 10 seconds with logging on and make sure `mapping already existed` does **not** appear in `ddengine.log`.
- **Run as SYSTEM in the session you are looking at**, the condition winvnc runs under:
  ```
  psexec -s -i 1 -accepteula -w "C:\path\to\out" "C:\path\to\out\ddtest64.exe" "C:\path\to\out\ddengine64.dll" 120
  ```
  `-i 1` is the session number (`query session` shows it). Use absolute paths ([F-20](findings.md)).
- Put an empty file `ddengine.debug` next to the DLL to get `ddengine.log` ([logging.md](logging.md)).
- Use a wallpaper that is not a single colour. The black share is judged against it.

### 2.2 Capture run

Every second `ddtest` prints one line and writes one snapshot:

```
started 1920x1080
t=  3s counter=  42 records=   315 black=  0.3%  ddtest_002.bmp
```

| Field | Meaning |
|---|---|
| `counter` | Position in the change ring (1 to 1999, then 1 again). It moves while the DLL publishes changes. A drop is one lap, not a restart |
| `records` | Change records counted so far. A lower bound: bursts of more than one lap per second are undercounted ([F-22](findings.md)) |
| `black` | Share of pure black pixels in the framebuffer, from a sample of one pixel in seven |
| `ddtest_NNN.bmp` | The framebuffer at that moment |

Procedure: start a 120-second run, move a window, press Win+L after about 15 seconds, unlock after about 15 more.

Pass:
- `black` does not stay near 100% at any time, and is back near its starting value within 5 seconds of unlocking.
- `counter` keeps moving while locked and after unlocking.
- The snapshot taken while locked shows the lock screen; the one after unlocking shows the desktop.
- In `ddengine.log`, the last `input desktop: … -> Default` is followed by `duplicating output`, and no `duplication lost` follows within 30 seconds. Several switches for one Win+L are normal ([F-7](findings.md)).

Sign-out cannot be tested this way: `ddtest` ends with the session ([F-3](findings.md)).

### 2.3 API walk

`ddtest --api-walk` calls the exports in the orders winvnc may use. Steps that end or may crash the process run in a child process.

| Step | What it does | Pass |
|---|---|---|
| API-02 | While idle: `LockW8`, `UnlockW8`, `ShowCursorW8`, `HideCursorW8` | No crash |
| API-01 | While idle: `StopW8` | Returns true |
| API-03a | `StartW8V2` | Returns true |
| API-03b | `StartW8V2` again while running | Returns true; in `ddengine.log`, `Stopped` comes before the second `Start` |
| API-03c, 03d | `StopW8`, then `StopW8` again | Both return true |
| API-05, 05b | `StartW8` (the older entry point), `StopW8` | Both return true |
| API-04 | A child starts the engine and exits without `StopW8` | The child is gone within 10 seconds with exit code 0 (about 0.1 s is normal, [F-15](findings.md)) |
| API-06a | A child does `StartW8V2` / `StopW8` 100 times | Exit code 0 (15 to 20 s is normal, [F-23](findings.md)) |
| API-06 | The same, while another thread calls `LockW8` / `UnlockW8` every 1 ms | Exit code 0. An exit code such as `0xc0000005` is a crash |

Pass: every line ends in `ok` and the last line is `summary: 0 failure(s)`. If API-06a passes and only API-06 fails, the problem is in the handling of `LockW8` against start and stop ([ADR-0013](adr/0013-lockw8-keeps-the-lock-it-took.md)).

## 3. L3: inside winvnc

Install the DLL as described in [usage.md](usage.md), enable both logs ([logging.md](logging.md)), connect a viewer from another PC, and do the operations with the viewer showing the screen.

### 3.1 How to judge

- **black**: the share of pure black pixels in a screenshot of the viewer. Do not run `ddtest` while winvnc uses the driver (§2.1).
- **Seconds** count from the operation (the key press or click).
- **Followed to X** (X is a desktop name): after the operation, the **last** `input desktop: … -> X` line in `ddengine.log` is followed directly by `duplicating output`, and no `duplication lost` appears after that within the time of the item. `input desktop: (none) -> X`, written when winvnc has restarted the engine, counts. Round trips before the last switch and a `duplication lost` before each switch are allowed ([F-7](findings.md)).
- **Followed to Winlogon when winvnc stops the engine**: winvnc does not use the driver on `Winlogon` ([F-1](findings.md)). The criterion is then: `Stopped` appears within 10 seconds of `input desktop: … -> Winlogon`, and `leaking engine` does not appear. Whether the `Winlogon` screen is visible in the viewer is winvnc's doing; note it, but it does not decide the item.
- If one expectation of an item is missed, the item fails. A screen that looks right with a log line missing also fails: the picture then came by another path.
- Record the relevant lines of both logs with the time of the operation, and enter the result in [verification.md](verification.md).

### 3.2 Items

Priority A is the path the black screen takes (desktop switches, lost duplications). With little time, do T-01 to T-04.

| Item | Operation | Pri. | Pass | Decision |
|---|---|---|---|---|
| T-01 | Bring up a UAC prompt, answer it | A | Within 5 s of answering: black < 50% and followed to `Default`. While the prompt is up: followed to `Winlogon` (winvnc rule) | [0003](adr/0003-follow-input-desktop.md) [0004](adr/0004-gdi-fill-before-ready.md) [0005](adr/0005-black-first-frame-guard.md) |
| T-02 | Lock with Win+L, unlock | A | Within 5 s of unlocking: black < 50% and followed to `Default`. While locked: followed to `Winlogon` (winvnc rule). `WinVNC.log` shows at least one Shutdown and one Startup, the last being a Startup | 0003 0004 0005 |
| T-03 | Sign out | A | Within 10 s: the logon screen is shown in the viewer (possibly after it reconnects, [F-3](findings.md)), and `Stopped` is in `ddengine.log` without `leaking engine` | 0003 0004 |
| T-04 | Sign in again | A | Within 10 s: the desktop is shown with black < 50%, followed to `Default` | 0003 |
| T-05 | Change the resolution (Settings → Display) | A | Within 10 s: the viewer shows the new resolution with black < 50%, and `ddengine.log` has one `Start … area=…` with the new size. A `requesting restart from winvnc (display geometry changed)` may come first if winvnc took more than 3 s | [0002](adr/0002-dxgi-desktop-duplication.md) [0006](adr/0006-always-virtual-screen.md) |
| T-06 | Connect a second monitor, then disconnect it | A | Within 10 s of each: one `Start … area=…` with the new virtual screen, black < 50%. A `duplication lost` is followed by `duplicating output` and does not repeat | 0002 0006 |
| T-07 | Sleep and resume | A | Within 10 s of resuming: black < 50%. `duplication lost` followed by `duplicating output`, settling within 30 s | 0002 |
| T-08 | Watch a PC that has an RDP session connected | B | Within 10 s of connecting: black < 50%. If duplication is unavailable, `DuplicateOutput … failed …: using GDI, will retry` appears and the screen is still shown | 0002 |
| T-09 | Start with the GPU driver disabled | B | Within 10 s: black < 50%, and a `…: using GDI, will retry` line in `ddengine.log` | 0002 |
| T-10 | Backoff: in the state of T-09, watch the log for 2 minutes | B | The gaps between `will retry` lines are 1, 2, 4, 8, 16, 30, 30 s (±0.5 s). black < 50% meanwhile | 0002 |
| T-11 | `ddtest --api-walk` (§2.3; winvnc stopped or in hook mode) | B | `summary: 0 failure(s)` | [0007](adr/0007-let-the-thread-go-on-stop-timeout.md) [0013](adr/0013-lockw8-keeps-the-lock-it-took.md) |
| T-12 | 32-bit winvnc and `ddengine.dll` with a virtual screen of 7680×2160 or more | B | Either it works, or `StartW8V2 -> 0` with `out of memory: cannot allocate …` in the log and winvnc shows the screen without the driver. winvnc does not crash | [KI-1](known-issues.md) |
| T-13 | Watch through a VNC proxy or repeater | B | Within 10 s of connecting: black < 50% | — |
| T-14 | Move a window to another monitor | C | The window is shown on the other monitor within 5 s. No `duplication lost` | 0006 |
| T-15 | Open a semi-transparent window | C | In a viewer screenshot the content behind shows through. Opaque, black or stale all fail | [F-13](findings.md) |
| T-16 | Play a video full screen for 10 s | C | The viewer does not freeze | 0002 |
| T-17 | Move the cursor, with the viewer set not to draw it itself | C | The cursor is shown; after it moves, nothing is left at the old position within 1 s. No crash when the cursor touches the screen edge | — |
| T-18 | A start in which the first GDI fill takes more than 3 s | C | `capture thread not ready within 3000 ms, giving up`, `StartW8V2 -> 0`, and winvnc shows the screen without the driver. There is no way to cause this on purpose | 0004 |

## 4. L4: endurance

- Keep a viewer connected for 8 hours or more; over a day, repeat UAC, lock and sign-in several times.
- Pass: the screen keeps updating, winvnc's memory does not keep growing, and `ddengine.log` does not accumulate errors (`leaking engine`, repeated `duplication lost`, `panic`).

## 5. After a change to the code

1. L0 and L1 pass (`./scripts/build-cross.sh`, or the commands of §1 on Windows).
2. On a real machine: a 120-second capture run with Win+L (§2.2) and one `--api-walk` (§2.3).
3. T-01 to T-04 inside winvnc. If the change touches recreation or geometry, also T-05 to T-07.
4. Enter what was done, with the binary used, in [verification.md](verification.md). Items not done stay "Not done".

## 6. Wine

Wine cannot run Desktop Duplication, so only the GDI path is exercised ([F-24](findings.md)). It is still a quick check of the API state transitions and of thread and lock handling:

```
Xvfb :99 -screen 0 1280x800x24 &
export DISPLAY=:99 WINEDEBUG=-all
cd out && touch ddengine.debug
wine ddtest64.exe --api-walk ddengine64.dll
wine ddtest64.exe ddengine64.dll 5          # the snapshots should show the screen
```
