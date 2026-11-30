# ddengine-compat

A drop-in replacement for `ddengine64.dll` / `ddengine.dll`, the screen-capture DLL that the UltraVNC server (winvnc) loads.
The original DLL is closed source. This one was written to fix one problem:
**the screen staying black after returning from a UAC prompt, the lock screen or the logon screen.**

It is written in Rust, captures with DXGI Desktop Duplication, and replaces only the DLL: winvnc itself is not modified.

This is an unofficial, independent project. It is not affiliated with or endorsed by the UltraVNC team.

> **Status**: checked on one machine (Windows 11, x64, one monitor) for UAC, lock, sign-out, sign-in and reboot.
> Everything else is untested; see [verification.md](docs/verification.md). Try it on one machine of your own first.

## Using it

1. Download the zip for your winvnc (x64 or x86) from GitHub Releases.
2. Replace the DLL next to winvnc.exe, keeping the original. The steps, and how to roll back, are in [usage.md](docs/usage.md).

Requirements: Windows 10 or later, UltraVNC running as a service with "Video driver" on. The SC (Single Click) edition cannot use it.

## Documentation

For users:

| Document | Contents |
|---|---|
| [Usage](docs/usage.md) | Installing, checking that it is used, rolling back, troubleshooting |
| [Logging](docs/logging.md) | Enabling `ddengine.log`, what each message means |
| [Known issues](docs/known-issues.md) | Open issues and limitations |
| [Verification status](docs/verification.md) | What has been checked, on what, and what has not |
| [CHANGELOG](CHANGELOG.md) | Changes per version |

For developers:

| Document | Contents |
|---|---|
| [Design](docs/design/architecture.md) | Modules, threads and ownership, the capture loop, the rules held by types |
| [Contract specification](docs/spec/ultravnc-ddengine-contract.md) | What winvnc expects from the DLL, read from the winvnc source |
| [ADRs](docs/adr/README.md) | The decisions in force and their reasons |
| [Findings](docs/findings.md) | What was learned about winvnc, Windows and the tools, with the evidence |
| [Use cases](docs/usecases.md) | UAC, lock, sign-out and resolution change, step by step |
| [Glossary](docs/glossary.md) | Terms and the matching names in the code |
| [Testing](docs/testing.md) | How to check the DLL and what counts as a pass |
| [Releasing](docs/releasing.md) | How a tag becomes a GitHub Release |
| [Dev container](docs/devcontainer.md) | Building and cross-building in a container |

## Layout

```
ddengine/       The DLL (crate `ddengine`)
  src/          abi, geometry, deadline, ring, slot, log (portable), win/ (Windows)
  ddengine.def  Export names for the GNU targets
ddtest/         The test tool: drives the DLL the way winvnc does (crate `ddtest`)
docs/           Documents
scripts/        build-cross.sh (unit tests, clippy, cross-build, export check)
tools/          check_exports.py
.devcontainer/  Dev container definition
.github/        CI (ci.yml) and release (release.yml)
```

## Building

On Windows, with rustup (stable) and the Visual Studio C++ build tools:

```
rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
cargo test
cargo build --release --target x86_64-pc-windows-msvc   # target/x86_64-pc-windows-msvc/release/ddengine.dll → install as ddengine64.dll
cargo build --release --target i686-pc-windows-msvc     # target/i686-pc-windows-msvc/release/ddengine.dll   → install as ddengine.dll
```

Each build also produces `ddtest.exe` in the same folder. The C runtime is linked statically, so no VC++ redistributable is needed.

On Linux, macOS or in the [dev container](docs/devcontainer.md): `./scripts/build-cross.sh` (output in `out/`).

## License

GPL-3.0-or-later; the full text is in [LICENSE](LICENSE). This is the same license as UltraVNC; the reasoning is in [ADR-0011](docs/adr/0011-license-gpl3.md).
The Rust crates linked into the binaries are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
