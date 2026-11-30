# ADR-0012: Develop in a dev container and cross-build with zig

- Status: Accepted (2026-10-30)

## Context
Developers work on different systems (Windows, macOS, Linux), while the DLL targets Windows. A build should not break because of differences between their environments, and it should be possible to produce a Windows DLL to try on a real machine without a Windows build host.

## Decision
- `.devcontainer/` defines an Ubuntu container as the development environment.
- Inside it, `scripts/build-cross.sh` runs the unit tests and clippy, cross-builds the DLL and `ddtest` for x64 and x86 with `cargo-zigbuild` (zig as the linker, GNU targets), and checks the exports.
- The Python tools are pinned in `.devcontainer/requirements.txt`.
- Released binaries are not built this way; they come from GitHub Actions with the MSVC targets ([ADR-0010](0010-release-via-github-actions.md)).
- Behaviour (DXGI, the black screen) is checked on a real machine, not in the container.

## Consequences
- Pro: anyone can check the build with the same tool versions, also in Codespaces.
- Con: the cross-built binaries are not the released ones: same source, different toolchain. The GNU-target binaries depend on the UCRT, the MSVC-target ones do not ([F-18](../findings.md)).
- Con: DXGI behaviour cannot be checked inside the container.
