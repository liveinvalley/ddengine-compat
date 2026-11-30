# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Version numbers follow [Semantic Versioning](https://semver.org/).
At release time, the section whose heading matches the tag (`## [X.Y.Z]`) becomes the Release notes ([releasing.md](docs/releasing.md)).

## [Unreleased]

The first public release. Versions up to 0.2.0 were not published.

The DLL behaves as in 0.2.0: its code is unchanged apart from comments.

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
