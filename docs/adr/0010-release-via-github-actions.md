# ADR-0010: Distribute through GitHub Releases built from tags by GitHub Actions

- Status: Accepted (2026-10-31)

## Context
Released binaries should be reproducible from the tagged source by the same steps every time, and not depend on a developer's PC.

## Decision
- Pushing a tag of the form `vX.Y.Z` makes `release.yml` build the DLL and `ddtest` for x64 and x86 with the MSVC targets (C runtime linked statically) and attach two zips and `SHA256SUMS.txt` to a GitHub Release.
- A tag containing `-` (for example `v0.3.0-rc.1`) becomes a prerelease.
- The run fails if the tag does not match the version in `Cargo.toml`.
- Binaries are not committed to the repository.
- Everything from the tests to creating the Release happens in one job on one runner, without workflow artifacts, so a release does not depend on artifact storage.
- The zips contain `LICENSE`, `THIRD-PARTY-NOTICES.md` ([ADR-0011](0011-license-gpl3.md)) and the documents, with their names and folders unchanged.

## Consequences
- Pro: the same steps produce the same files, whoever triggers the build, and every zip corresponds to a tag whose source is public.
- Con: the Windows runners have no display, so DXGI behaviour cannot be checked there ([F-25](../findings.md)). Behaviour is checked by hand ([testing.md](../testing.md)).
