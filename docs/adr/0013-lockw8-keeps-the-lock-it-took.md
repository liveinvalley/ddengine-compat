# ADR-0013: `LockW8` keeps the lock it took, and the matching `UnlockW8` releases that lock

- Status: Accepted (2026-10-31)

## Context
winvnc brackets its reads of the framebuffer with `LockW8` / `UnlockW8`. The interface does not say which threads call the exports. In the winvnc source that was read, the same thread locks, starts and stops ([F-4](../findings.md)), but the DLL must not depend on that: other versions and other callers may differ, and a mistake here is a crash inside a SYSTEM service.

If the calls can come from different threads, an engine can be stopped or replaced

- while another thread is inside `LockW8`, or
- between a thread's `LockW8` and its `UnlockW8`.

If `LockW8` used "the current engine" without holding on to it, it could touch a freed engine, and `UnlockW8` could release the lock of a different engine than the one that was locked. A test that races the two crashed such a design within about 5 seconds ([F-4](../findings.md)).

Making `LockW8` wait for the lock that serialises start and stop is not an option: it would block the caller's drawing thread for as long as a stop takes (up to 10 seconds).

## Decision
- The framebuffer lock is a reentrant mutex behind an `Arc` (`FbLock`), owned jointly by the engine and by whoever holds it.
- The current engine sits in `EngineSlot`. Its own lock is held only long enough to copy an `Arc`, and is separate from the lock that serialises start and stop.
- `LockW8` takes the framebuffer lock of the engine current at that moment and pushes the **guard** onto a per-thread list. The guard owns an `Arc` of the lock. When no engine is running it pushes "nothing".
- `UnlockW8` pops the most recent entry of that thread and drops it. With no entry it does nothing.

## Consequences
- Pro: `UnlockW8` cannot release a different lock than the one its `LockW8` took, and a lock cannot be destroyed while held, whatever `StartW8V2` / `StopW8` do in between. The guard is not `Send`, so it is released on the thread that took it.
- Pro: `LockW8` never waits for a start or a stop.
- Pro: the engine itself does not have to outlive `UnlockW8`; only its lock does.
- Con: a thread that ends between `LockW8` and `UnlockW8` is not handled specially. winvnc always calls them in pairs.
- The unit tests ES-01 to ES-06 (`slot.rs`) cover the pairing, replacement in between, nesting and a race against 1000 replacements. `ddtest --api-walk` (API-06) races the real exports.
