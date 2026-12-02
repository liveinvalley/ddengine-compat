# Testing

How to check the DLL, and what counts as a pass. Results are recorded in [verification.md](verification.md).

| Level | What | Where | Needs |
|---|---|---|---|
| L0 Build and unit tests | Both crates build; the portable logic passes its unit tests; clippy is clean | Any host, CI | A Rust toolchain |
| L0 Proofs | The Verus proofs of the portable logic ([§1.1](#11-proofs)) and the Kani proofs of what they trust ([§1.2](#12-kani-proofs-of-what-verus-trusts)) hold | Verus: any host; Kani: Linux, macOS. CI | Verus, Kani |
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

Some properties of the portable modules are proved with [Verus](https://github.com/verus-lang/verus), a verifier for Rust: the code carries pre- and postconditions and loop invariants, and an SMT solver (Z3) proves that they hold. A unit test checks the values it was given; a proof covers every value the inputs can take, and every number of loop iterations.

```
# once: unpack a Verus release (the one in .github/workflows/ci.yml, VERUS_VERSION),
# put it on PATH, and install the Rust toolchain `verus --version` names
./scripts/verus.sh       # cargo verus focus in ddengine, under a time limit
```

CI runs the same in its `verus` job. All of it took 25 to 30 seconds and 0.9 GB on one machine (aarch64, Verus 0.2026.11.29.f823b28), most of it in checking `vstd`.

**How the specifications are written.** In `deadline.rs`, `geometry.rs` and `ring.rs` (and the constant and record types of `abi.rs` they use), as attributes on ordinary Rust:

- `#[verus_verify]` on the types, impls and functions Verus is to check; anything without it is not checked.
- `#[verus_spec(...)]` on a function: its `requires` / `ensures`.
- Loop invariants as `#[cfg_attr(verus_only, verus_spec(invariant ...))]` on the `while`. Stable Rust does not accept an attribute macro there, so it is present only when Verus builds the crate (`lib.rs` enables the feature it needs in that build only).
- `proof! { ... }` and `proof_decl! { ... }` for hints and ghost variables inside a function.
- The specification functions, type invariants and lemmas, which have no Rust form, in one `verus! { ... }` block at the end of each module.

A normal `cargo build` erases all of it: the code stays plain Rust, formatted by `rustfmt`, and nothing of Verus runs in the DLL. This needs `vstd` as a dependency of `ddengine`, and `[package.metadata.verus] verify = true` in its `Cargo.toml`.

| Module | What is proved | Assumed |
|---|---|---|
| `deadline` | A deadline is due exactly from its delay on, across the wrap of the tick counter; `since` gives back what `plus` added; `elapsed` is exact for any wait under 2^32 ms (49.7 days), across the wrap, and "never" (`None`) counts as elapsed; the backoff stays at or below its cap and does not shrink | The deadline is checked within 2^31 ms (24.8 days) of it |
| `geometry` | No arithmetic overflows and no index is out of range in the verified functions. Four type invariants, checked wherever a verified function makes or changes a value: an `FbGeometry` is non-empty, its corners lie within -32768 to 32767 and its size in bytes fits in `usize` (`of_area` checks all three and returns `None` otherwise); every `Inside` is non-empty and inside its framebuffer; every rect in a `Dirty` belongs to the `Dirty`'s framebuffer (`mark` replaces everything by the whole framebuffer when it does not); a `Placement` is an exact difference of two i32 coordinates. Every row range of an `Inside` is non-empty and inside its row of the buffer and inside a framebuffer-sized buffer. `to_fb`, `to_desktop` and `clip_to_framebuffer` are exact unless a coordinate leaves i32, and saturate beyond, which clips to the same result. `clip_to_framebuffer`, for any rects and any placement: each result reads inside the output-local rect it came from. `diff_tiles`, for any tile size (below 1: one tile): every tile it returns lies inside the rect it was given; its comparison of one tile (`rows_differ`) is true exactly when a byte of the tile's rows differs or a buffer is shorter than the framebuffer. The pixel copies, byte by byte, for buffers of any size: `copy_rows` copies the rows of the rect from `src` and leaves every other byte of `dst` as it was; `copy_clipped` copies each framebuffer row of the rect from its source row (origin `src_x`, `src_y`, any pitch) and leaves every other byte as it was. Each copies nothing and returns false exactly when its buffers do not fit (for `copy_clipped`: a negative origin, a last source row past the end of `src` or beyond `usize`, or a short `dst`). For a 32-bit and a 64-bit `usize` alike | Nothing |
| `ring` | Exactly what one call of `publish` does, on a ring in any state (any counter, any unread count, winvnc idle or not), with any pending rects. It writes `rects_to_write`: the pending rects in order, or their union (`join_all`) past 200, or the whole framebuffer past 1000 unread; record k goes to the (k+1)-th index after the counter it found, by the contract's rule, 1 to 1999 and never 0 (the `requires` of `write_record`, which holds the `unsafe` write), no two to the same index; each record is a blit of its rect with a zero point (`blit_record`); the counter is stored once, after the records, naming the last one, and not at all when nothing is written; the unread count becomes (0 if winvnc was idle, else what it was) plus the records written, saturating. `Dirty::union` is the smallest rect containing every pending rect | Nothing |

What to know when changing the code:

- **A proof that no longer holds fails, with the line of the condition it could not prove.** It does not hang. `scripts/verus.sh` still runs under a time limit.
- **The `requires` of a function are proved only where verified code calls it**, and the Windows modules are not verified. So no function they call has one: what comes from Windows is checked at run time instead (`of_area` returns `None`, coordinates saturate, `row_range` returns `None` for a row outside the rect, `Dirty::mark` falls back to the whole framebuffer). Keep it that way: a new `requires` on a function `win/` calls is an assumption nothing checks. The functions that still have one are private or called only from verified code (`Inside::union`, `Dirty::get`), plus the trusted ones in `ring` (§1.2).
- Inside a verified function, Verus checks every arithmetic operation for overflow and every index for range. Code it cannot reason about is marked `#[verus_verify(external_body)]`: the body is trusted, the signature and `requires` are used. These are the four functions of `ring` that touch the shared memory through raw pointers (`write_at`, `slot`, `store_counter`, `counter_atomic`), whose bodies Kani proves instead ([§1.2](#12-kani-proofs-of-what-verus-trusts)), and `RingMemory::buf`, whose implementations hand out that memory (the DLL's is `Region::init_changes_buf`, proved by Kani too). `write_record` itself is verified: it makes the record (`blit_record`), takes its place (`slot`) and writes it (`write_at`, which is only `ptr::write`). Nothing in the portable modules is marked `#[verus_verify(external)]` (not seen by Verus at all): prefer `external_body`, which keeps the function's signature and callers under Verus. `counter` and `load_counter` are verified: `vstd` specifies the std atomics, so only making the atomic from the raw pointer (`counter_atomic`) is trusted.
- One fact about std is trusted: what `std::mem::replace` does, stated with `assume_specification` in `std_specs.rs` (`vstd` has no specification for it). `Dirty` uses it to move its vector out and back in, because Verus does not let a call that may unwind (`Vec::push`) hold a `&mut` to a field of a type with a type invariant.
- Some code is written the way Verus reads it: `match` instead of `Option::map` with a closure (with `#[allow(clippy::manual_map)]`), comparisons instead of `RangeInclusive::contains` in `is_coord` (with `#[allow(clippy::manual_range_contains)]`), `match` instead of `Option::is_none_or` in `Tick::elapsed`, `while` loops instead of iterator chains in `Dirty::union` and `clip_to_framebuffer`, the comparison with 2^31 in `Tick::reached` instead of a cast to `i32`. `Rect::_space` is public because Verus treats a struct with a private field as opaque outside its module. The three coordinate markers, empty enums, are declared to Verus as opaque types.
- Verus fixes its own Rust toolchain (1.100.0 for the release used). The crate itself still builds with any toolchain that builds `vstd` (1.95 did; 1.85 does not, but neither does `parking_lot` 0.13).

What the proofs do not say:

- Nothing about two threads: the write of a record and the store of the counter are trusted by Verus and proved by Kani only as sequential steps (§1.2). That the records are visible before the counter, and anything about winvnc reading at the same time ([KI-10](known-issues.md)), is not proved.
- `publish` is specified per call. Over several calls the unread count follows by applying that specification call after call; no proof states it as one property, and the unit tests check it.
- The writes and stores `publish` reports are ghost values (erased from the DLL) that `write_at` and `store_counter` hand back: their only `ensures` is that the call appends itself to that record (for `write_at`: the record, and the index `slot` named for the place). What the calls do to the shared memory is proved by Kani (§1.2), not by Verus.
- `diff_tiles` is proved to return tiles inside the rect, and its comparison (`rows_differ`) to be right for one tile; that the tiles returned are exactly the differing ones is not stated as a property.
- The Windows modules are not verified.

### 1.2 Kani proofs of what Verus trusts

Verus trusts two kinds of things: the bodies it is told not to check (`#[verus_verify(external_body)]`), and the specifications it is told to assume (`assume_specification`). Where these can be run on a 64-bit host, [Kani](https://model-checking.github.io/kani/), a bounded model checker, checks them instead. Today that is the change ring's raw-pointer write and its atomic counter, the specification of `std::mem::replace`, and `region.rs`: the module that holds the memory mapped from Windows with its length, all raw pointers, which Verus does not read at all. Kani is used for nothing else: what Verus proves is not proved again.

```
cargo install --locked kani-verifier --version 0.68.0 && cargo kani setup    # once
./scripts/kani.sh        # cargo kani -p ddengine, under a time limit
```

CI runs the same in its `kani` job. Nine of the ten proofs take under three seconds each, and one (`Region::init_changes_buf`) about a minute; with the build, about a minute and a quarter (aarch64, Kani 0.68.0).

The proofs are in a `#[cfg(kani)] mod proofs` at the end of `ring.rs`, `geometry.rs` and `region.rs`. The rule that joins them to the Verus proofs: **each proof of a trusted function assumes exactly that function's `requires`, written as the same expression** (`kani::assume(1 <= index && index < MAX_CHANGES_BUF)` for `requires 1 <= index < MAX_CHANGES_BUF`). Nothing checks this mechanically; a change to a `requires` must change the proof with it. The `ensures` of the trusted functions say nothing Kani could check directly: the ghost records described in §1.1 (`log_out == log_in.push(...)`), and for `slot` that its result is the slot of that index, in terms Verus leaves undefined (`is_slot`, `slot_index`); Kani proves what that means, the address. An `ensures` about anything else must be asserted by its Kani proof.

| Function | What is proved | Assumed |
|---|---|---|
| `slot` | For any valid index: the address of record `index` in the buffer, record-sized and aligned, after the counter and slot 0, inside the buffer, and apart from every other slot | The `requires` of `write_record` |
| `write_at` | At a valid place for a record it puts exactly the record it is given, and changes no neighbour: any record, any contents before, any of three adjacent places | A valid place (its safety contract) |
| `write_record` (verified by Verus; run here on the real buffer) | Its write is valid: in bounds, aligned, to live memory | The `requires` of `write_record` |
| `counter_atomic` | The atomic it returns is the buffer's counter: at the start of the buffer, aligned, ending before the first record | Nothing |
| `store_counter` (read back with `load_counter`, which Verus verifies) | Valid accesses; the counter reads back as stored | The `requires` of `store_counter` |
| `Region::as_changes_buf` | It gives a `ChangesBuf` exactly when the region is long enough and aligned, for any start and length; the buffer then starts at the region's base and ends inside it | A region as `Region::new` requires |
| `Region::init_changes_buf` | Every write is valid; the counter is 1; the first and the last record are zero | A region of one `ChangesBuf` or a few bytes more |
| `Region::zero`, `Region::write` | `write` returns true exactly when the bytes fit; then exactly those bytes hold the source; `zero` zeroes the whole region; neither changes a byte outside it | A region of up to 16 bytes inside a larger array; a source of up to 4 bytes |
| `std::mem::replace`, as specified in `std_specs.rs` | The destination holds the new value and the old one is returned: for a `Dirty` of up to two rects replaced by an empty one (the use in `Dirty::take_rects`), and for any `u64` | Nothing. The specification is for every type; Kani checks these two |

Together with Verus (the index of each record, `blit_record`, and `write_record`, which joins them), this says which record lands in which slot and that nothing else in the buffer changes. That last part is a deduction, not a check on the whole buffer: the slots do not overlap (`slot`), and a write changes one record only (`write_at`).

What to know when changing the code:

- `write_record` is split for the proof: `blit_record` (the record, proved by Verus), `slot` (the address, proved by Kani) and `write_at` (the raw write, proved by Kani on three adjacent records). Proving the same by reading the buffer back after the write, at any index, took the solver 80 to 230 seconds: every read from a 56 KB buffer at an unknown index is a case split over all of it. Comparing addresses takes under a second.
- The proof of `Region::init_changes_buf` leaves the region's length open (one `ChangesBuf` or a few bytes more). With the length fixed, CBMC 6.11 crashes on the zero fill of 56 KB instead of proving it.
- **A Kani proof that has stopped working may hang instead of failing.** `scripts/kani.sh` and the CI job run under time limits for that reason.
- Kani runs on the host, so these proofs hold for a 64-bit `usize` only.
- Kani builds `vstd` and the Verus attributes with its own nightly toolchain; that works, but is one more toolchain to keep in step (three in all: the normal one, Verus's, Kani's). Its build prints two warnings that the other toolchains do not (a trailing semicolon in a macro, reported at a `const` assertion in `abi.rs`); they were there before the Kani proofs.
- Kani's function contracts (`#[kani::requires]`, `proof_for_contract`) would let a proof take the `requires` from the function, but need an unstable option (`-Z function-contracts`), and an expression shared by both tools can only use what both accept (no chained comparisons, no `forall`, no spec functions). Not used.

What these proofs do not say: anything about two threads (Kani treats the atomic store and the fences as sequential steps); or that the memory Windows hands out is what `Region::new` requires. That is the one thing trusted about the shared memory: `MappedView::map` in `win/shared.rs` maps a length, checks it with `VirtualQuery`, and vouches for it. The proofs run on memory of the host that stands in for the mapping.

An earlier trial used Kani alone ([PR #3](https://github.com/liveinvalley/ddengine-compat/pull/3), closed without merging): it proved the same properties of `deadline`, `next_index` and the geometry as Verus does now, but only for 64 bits, and its row proof depended on the order of the factors in the code.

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
