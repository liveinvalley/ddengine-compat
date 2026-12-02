# Dev container

`.devcontainer/` defines a development environment for VS Code "Dev Containers" and GitHub Codespaces ([ADR-0012](adr/0012-devcontainer-cross-build.md)).

## What it is for

| Task | In the container | Why |
|---|---|---|
| Unit tests and clippy | ✅ | The portable modules build on any host |
| Cross-building the DLL and `ddtest` for Windows, x64 and x86 | ✅ | `cargo-zigbuild` links with zig |
| Checking the exports | ✅ | `tools/check_exports.py` |
| Running the proofs | ✅ | Verus and Kani are installed at their pinned versions ([testing.md §1.1](testing.md#11-proofs)) |
| Editing code and documents, using `gh` | ✅ | `gh` is installed; authenticate yourself |
| Checking capture behaviour | ❌ | Needs a real Windows session ([testing.md](testing.md)) |
| Building the released binaries | ❌ | Those come from GitHub Actions with the MSVC targets ([releasing.md](releasing.md)) |

## Using it

1. Open the repository in VS Code and choose "Reopen in Container". The first time takes a few minutes.
2. `post-create.sh` runs once: it adds clippy, rustfmt and the Windows targets to the Rust toolchain, installs the pinned Python tools into a virtual environment and the pinned proof tools (`scripts/install-proof-tools.sh`: Verus under `~/tools`, Kani with `cargo install`), then runs the cross-build and the proofs. Kani takes a few minutes to install; set `DD_SKIP_PROOF_TOOLS=1` to leave the proof tools out and run that script later.
3. To check by hand:
   ```
   ./scripts/build-cross.sh        # unit tests, clippy (host and Windows modules), both crates for x64 and x86, export check
   ./scripts/verus.sh              # the Verus proofs
   ./scripts/kani.sh               # the Kani proofs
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
| Verus | 0.2026.11.29.f823b28, with its SHA-256, and the Rust toolchain it names (1.100.0) | `scripts/install-proof-tools.sh` |
| Kani | 0.68.0 | `scripts/install-proof-tools.sh` |
| `vstd` (Verus's library, a dependency of `ddengine`) | 0.0.0-2026-11-29-0413, matching the Verus release | `ddengine/Cargo.toml` |

To raise a version, change `requirements.txt`, make sure `./scripts/build-cross.sh` passes, then commit. For Verus, change the version and both digests in `install-proof-tools.sh` and `vstd` in `ddengine/Cargo.toml` together, and make sure `./scripts/verus.sh` and `./scripts/kani.sh` pass (Kani builds `vstd` too).

The oldest Rust that builds the workspace is `rust-version` in `Cargo.toml` (1.95: `parking_lot` 0.13 needs it). CI builds with exactly that version, so a dependency or a language feature that needs a newer one fails there.

## Verification status

| Check | Result |
|---|---|
| `scripts/build-cross.sh` with the pinned Python tools, on Linux with rustup stable | ✅ Passed (2026-12-02) |
| `scripts/install-proof-tools.sh`, then `verus.sh` and `kani.sh`, on Linux arm64 | ✅ Passed (2026-12-02; Kani was already installed, so its fresh install is checked by CI only, on x86-64) |
| `post-create.sh` inside the official base image with the features of `devcontainer.json` | ❌ Not verified. Fill this in after the first "Reopen in Container" |

## Notes

- Do not put credentials into the container image. Run `gh auth login` yourself.
- `ddtest` and the DLL run only on Windows.
- Do not distribute binaries built in the container: they are not the released ones ([F-18](findings.md)).
