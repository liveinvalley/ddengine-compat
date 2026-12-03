# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Version numbers follow [Semantic Versioning](https://semver.org/).
At release time, the section whose heading matches the tag (`## [X.Y.Z]`) becomes the Release notes ([releasing.md](docs/releasing.md)).

## [Unreleased]

## [0.4.0] - 2026-12-03

This release makes the DLL check at run time what it gets from Windows, and adds formal proofs of its portable code. In normal use it behaves as 0.3.0: the new checks only act on inputs a real machine should not produce, and each then fails cleanly with a line in the log instead of writing out of bounds, wrapping around or panicking.

### Installing
1. Download the zip that matches your winvnc: `x64` for a 64-bit winvnc (`ddengine64.dll`), `x86` for a 32-bit one (`ddengine.dll`) ([usage.md §2](docs/usage.md#2-64-bit-and-32-bit)).
2. Check the download against `SHA256SUMS.txt`, for example with `Get-FileHash <zip> -Algorithm SHA256` in PowerShell.
3. Stop the UltraVNC service, keep the original DLL, put the new one next to `winvnc.exe` and start the service again ([usage.md §3](docs/usage.md#3-installing)).
4. To roll back, put the original DLL back ([usage.md §5](docs/usage.md#5-rolling-back)).

Try it on one machine of your own first.

### Environment checked and known limitations
- Checked on one real machine (Windows 11, x64, UltraVNC 1.8.3.0 with "Video driver" on): `ddtest` capture run and API walk, and inside winvnc UAC, lock, sign-out, sign-in, resolution changes, a second monitor connected and disconnected, and resume from sleep ([verification.md](docs/verification.md)).
- That check used a cross-built x64 DLL of the same source. The released files are built with the MSVC targets and have not been tried on a real machine yet; neither has the 32-bit DLL.
- Not tried: a monitor to the left of or above the primary one, more than two monitors, Windows 10, RDP, machines without a GPU.
- Windows 10 or later. winvnc does not use ddengine on the UAC, lock and logon desktops; it captures those itself ([known-issues.md](docs/known-issues.md)).

### Added
- Formal verification of the portable code, run by CI on every change ([testing.md §1.1](docs/testing.md#11-proofs)):
  - [Verus](https://github.com/verus-lang/verus) proves, for every input: the change ring writes each record to a valid slot (never index 0) in the order winvnc reads them, folds as specified and keeps the unread count right; rects and their rows stay inside the framebuffer, for 32- and 64-bit builds; the pixel copies copy exactly the rect and refuse buffers that do not fit; the tile comparison reports exactly the tiles that changed; deadlines hold across the wrap of the tick counter.
  - [Kani](https://model-checking.github.io/kani/) proves what Verus trusts: the raw writes into the shared memory, the atomic counter, the handling of the mapped memory, and one assumed specification of the standard library ([testing.md §1.2](docs/testing.md#12-kani-proofs-of-what-verus-trusts)).
  - The proofs are erased when the DLL is built; nothing of them runs in it.
- For building from source: `scripts/install-proof-tools.sh` installs the pinned proof tools, and `scripts/build-cross.sh` also lints the Windows modules.

### Changed
- The functions the Windows modules call in the portable code now accept any input, so the Verus proofs no longer rest on assumptions about it ([testing.md §1.1](docs/testing.md#11-proofs)):
  - `StartW8V2` fails, with a line in the log, when the virtual screen lies outside -32768..32767 or its framebuffer would not fit in memory. Windows keeps the virtual screen within that range, so a real machine should not see this.
  - Coordinates from Windows that would leave the 32-bit range are saturated instead of overflowing. They are then outside the framebuffer and are dropped as before.
  - A changed rect that belongs to another framebuffer makes the whole screen dirty. The engine has one framebuffer, so this does not happen.
  - A changed rect that DXGI reports outside the captured frame is skipped, with a line in the log, instead of stopping the capture thread with a panic. A GDI capture whose buffer is smaller than the framebuffer fails the same way. Neither should happen.
- Building from source needs Rust 1.95 or later. `Cargo.toml` said 1.85, but a dependency (`parking_lot` 0.13) already needed 1.95; CI now builds with the declared version. The released DLLs are not affected.

### Fixed
- The view of the change ring is mapped with its length, and the real size of both views is checked (`VirtualQuery`). Before, the change ring's view took whatever size the mapping had: a mapping of that name that already existed with a smaller size (Windows then hands back the existing one) would have been written past its end. `StartW8V2` now fails instead, with a line in the log. The length checked is kept with the address from then on (`Region`), and every write to the shared framebuffer is checked against it.
- The unread count of the change ring saturates at 4,294,967,295 instead of overflowing. Before, after 2^32 records without a read (about 2.3 years at 60 publishes per second), it panicked in debug builds and wrapped to 0 in the released DLL.
- In the 32-bit DLL, a framebuffer whose size does not fit in 32 bits (a virtual screen over 2^30 pixels) is refused at start. Before, its size wrapped around.

## [0.3.0] - 2026-11-30

The first public release. Versions up to 0.2.0 were not published.

The DLL behaves as in 0.2.0: its code is unchanged apart from comments.

### What this is
A drop-in replacement for `ddengine64.dll` / `ddengine.dll`, the screen-capture DLL that the UltraVNC server (winvnc) loads when "Video driver" is on. It fixes the screen staying black after returning from a UAC prompt, the lock screen or the logon screen. Only the DLL is replaced; winvnc itself is not modified. This is an unofficial, independent project, not affiliated with or endorsed by the UltraVNC team.

### Installing
1. Download the zip that matches your winvnc: `x64` for a 64-bit winvnc (`ddengine64.dll`), `x86` for a 32-bit one (`ddengine.dll`) ([usage.md §2](docs/usage.md#2-64-bit-and-32-bit)).
2. Check the download against `SHA256SUMS.txt`, for example with `Get-FileHash <zip> -Algorithm SHA256` in PowerShell.
3. Stop the UltraVNC service, keep the original DLL, put the new one next to `winvnc.exe` and start the service again ([usage.md §3](docs/usage.md#3-installing)).
4. To roll back, put the original DLL back ([usage.md §5](docs/usage.md#5-rolling-back)).

Try it on one machine of your own first.

### Environment checked and known limitations
- Checked on one real machine (Windows 11, x64, a single 1920×1080 monitor, UltraVNC running as a service): no black screen after UAC, lock, sign-out, sign-in or reboot ([verification.md](docs/verification.md)).
- That check used a cross-built x64 DLL. The released files are built with the MSVC targets and have not been tried on a real machine yet; neither has the 32-bit DLL.
- Several monitors, resolution changes, resume from sleep, RDP and machines without a GPU are untested.
- Windows 10 or later. winvnc does not use ddengine on the UAC, lock and logon desktops; it captures those itself ([known-issues.md](docs/known-issues.md)).

### Added
- `ddtest`, the test tool, as a Rust crate in this workspace. It states the contract with winvnc on its own, independently of the DLL ([ADR-0015](docs/adr/0015-ddtest-states-the-contract-independently.md)), and refuses to read a framebuffer smaller than the virtual screen it sees
- `docs/findings.md`: what was learned about winvnc, Windows and the tools, with the evidence
- `docs/verification.md`: what has been checked and what has not
- `THIRD-PARTY-NOTICES.md`, also included in the release zips

### Changed
- The repository is a Cargo workspace with the crates `ddengine` and `ddtest`. The version is set once, in the top-level `Cargo.toml`
- The documents describe the DLL as it is: design, decisions, glossary, use cases, logging, testing and known issues were rewritten. Known issues are numbered `KI-n`, limitations `L-n`, findings `F-n`, test items `T-nn`
- `scripts/build-cross.sh` runs the unit tests and clippy, cross-builds both crates for x64 and x86 and checks the exports. CI and the release workflow build with cargo only
- Stated requirement: Windows 10 or later

## [0.2.0] - 2026-11-02

Not published. The version whose DLL was checked on a real machine ([verification.md](docs/verification.md)).
