# Dev container

`.devcontainer/` defines a development environment for VS Code "Dev Containers" and GitHub Codespaces ([ADR-0012](adr/0012-devcontainer-cross-build.md)).

## What it is for

| Task | In the container | Why |
|---|---|---|
| Unit tests and clippy | ✅ | The portable modules build on any host |
| Cross-building the DLL and `ddtest` for Windows, x64 and x86 | ✅ | `cargo-zigbuild` links with zig |
| Checking the exports | ✅ | `tools/check_exports.py` |
| Editing code and documents, using `gh` | ✅ | `gh` is installed; authenticate yourself |
| Checking capture behaviour | ❌ | Needs a real Windows session ([testing.md](testing.md)) |
| Building the released binaries | ❌ | Those come from GitHub Actions with the MSVC targets ([releasing.md](releasing.md)) |

## Using it

1. Open the repository in VS Code and choose "Reopen in Container". The first time takes a few minutes.
2. `post-create.sh` runs once: it adds clippy and the Windows targets to the Rust toolchain, installs the pinned Python tools into a virtual environment, and runs the cross-build.
3. To check by hand:
   ```
   ./scripts/build-cross.sh        # unit tests, clippy, both crates for x64 and x86, export check
   ```
4. Output goes to `out/` (not tracked by Git): `ddengine64.dll`, `ddengine.dll`, `ddtest64.exe`, `ddtest32.exe`. Copy them to a Windows machine by hand to try them.

The same script works outside the container on Linux or macOS with rustup and `pip install -r .devcontainer/requirements.txt`. If a Windows target cannot be installed with rustup, the script builds the standard library from source instead (needs the `rust-src` component).

## Pinned versions

| Item | Version | Where |
|---|---|---|
| Base image | `mcr.microsoft.com/devcontainers/base:ubuntu-24.04` | `devcontainer.json` |
| Python | 3.12 (feature) | `devcontainer.json` |
| Rust | stable (feature) | `devcontainer.json` |
| ziglang | 0.17.1 | `.devcontainer/requirements.txt` |
| cargo-zigbuild | 0.24.1 | `.devcontainer/requirements.txt` |
| pefile | 2024.8.26 | `.devcontainer/requirements.txt` |

To raise a version, change `requirements.txt`, make sure `./scripts/build-cross.sh` passes, then commit.

## Verification status

| Check | Result |
|---|---|
| `scripts/build-cross.sh` with the pinned Python tools, on Linux with rustup stable | ✅ Passed (2026-11-30) |
| `post-create.sh` inside the official base image with the features of `devcontainer.json` | ❌ Not verified. Fill this in after the first "Reopen in Container" |

## Notes

- Do not put credentials into the container image. Run `gh auth login` yourself.
- `ddtest` and the DLL run only on Windows.
- Do not distribute binaries built in the container: they are not the released ones ([F-18](findings.md)).
