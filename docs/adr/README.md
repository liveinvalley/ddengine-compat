# Architecture decision records

The decisions in force, one file each. Format: Context, Decision, Consequences.
Each record states the decision as it stands; the facts it rests on are in the [findings](../findings.md).

| No. | Decision | Date |
|---|---|---|
| [0001](0001-clean-room-implementation.md) | Do not use the original DLL's code; implement independently against the contract | 2026-10-30 |
| [0002](0002-dxgi-desktop-duplication.md) | Capture with DXGI Desktop Duplication, with GDI as the auxiliary path | 2026-10-30 |
| [0003](0003-follow-input-desktop.md) | Follow the input desktop and recreate the duplications on every switch | 2026-10-31 |
| [0004](0004-gdi-fill-before-ready.md) | Fill the whole screen with GDI before start completes; fail the start if that takes too long | 2026-10-31 |
| [0005](0005-black-first-frame-guard.md) | Skip all-black first frames, a bounded number of times | 2026-10-30 |
| [0006](0006-always-virtual-screen.md) | Always capture the whole virtual screen and ignore `primonly` | 2026-10-30 |
| [0007](0007-let-the-thread-go-on-stop-timeout.md) | Let the capture thread go when the stop times out, and pin the DLL | 2026-10-31 |
| [0008](0008-ring-overflow-full-screen.md) | Fold unread change records into one full-screen record when they pile up | 2026-10-30 |
| [0009](0009-no-winvnc-patch.md) | Do not touch winvnc; replace only the DLL | 2026-10-30 |
| [0010](0010-release-via-github-actions.md) | Distribute through GitHub Releases built from tags by GitHub Actions | 2026-10-31 |
| [0011](0011-license-gpl3.md) | License under GPL-3.0-or-later | 2026-10-30 |
| [0012](0012-devcontainer-cross-build.md) | Develop in a dev container and cross-build with zig | 2026-10-30 |
| [0013](0013-lockw8-keeps-the-lock-it-took.md) | `LockW8` keeps the lock it took, and the matching `UnlockW8` releases that lock | 2026-10-31 |
| [0014](0014-rust-and-rules-in-types.md) | Implement in Rust and hold the rules in types | 2026-11-02 |
| [0015](0015-ddtest-states-the-contract-independently.md) | The test tool states the contract independently of the DLL | 2026-11-30 |
