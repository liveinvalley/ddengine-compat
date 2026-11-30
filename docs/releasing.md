# Releasing

Release files (zips with the DLL and `ddtest`) are built by GitHub Actions from a tag. Nothing built on a developer machine is distributed ([ADR-0010](adr/0010-release-via-github-actions.md)).

## Version numbers

- `MAJOR.MINOR.PATCH` (Semantic Versioning); `0.x.y` while real-machine coverage is thin ([verification.md](verification.md)).
- The one version is `version` under `[workspace.package]` in the top-level `Cargo.toml`. Both crates use it.
- Release candidates carry `-rc.N` (for example `v0.3.0-rc.1`). A tag containing `-` becomes a prerelease automatically; the version in `Cargo.toml` stays without the suffix.

## Steps

### 1. Prepare

1. Move the contents of `## [Unreleased]` in `CHANGELOG.md` under a heading for the new version (`## [X.Y.Z] - YYYY-MM-DD`).
2. Set the version in the top-level `Cargo.toml`, then run `cargo check` so that `Cargo.lock` follows.
3. If a dependency changed, bring `THIRD-PARTY-NOTICES.md` in step with `Cargo.lock` (the command is at the top of that file).
4. Check locally: `./scripts/build-cross.sh`, or on Windows the commands in [testing.md §1](testing.md#1-l0-and-l1-build-unit-tests-exports).
5. Merge the change into `main` through a pull request (direct pushes to `main` are blocked) and make sure CI passes.

### 2. Tag

```
git tag -a v0.3.0-rc.1 -m "ddengine-compat v0.3.0-rc.1"
git push origin v0.3.0-rc.1
```

Pushing the tag starts `release.yml`.

### 3. What happens automatically

One job on a Windows runner; the built files go straight from that job to the Release, without workflow artifacts.

1. Checks that the tag matches the version in `Cargo.toml` (fails otherwise).
2. Runs clippy and the unit tests (x64), builds both crates for x64 and x86 with the MSVC targets (static C runtime), and checks the exports.
3. Creates two zips and `SHA256SUMS.txt`:
   - `ddengine-compat-vX.Y.Z-x64.zip`: `ddengine64.dll`, `ddtest64.exe`, `README.md`, `CHANGELOG.md`, `LICENSE`, `THIRD-PARTY-NOTICES.md` and the `docs/` folder
   - `ddengine-compat-vX.Y.Z-x86.zip`: `ddengine.dll`, `ddtest32.exe`, and the same documents

   The documents keep their names and folders so that the links between them work inside the zip.
4. Creates the GitHub Release with `gh release create --verify-tag` and attaches the three files. The notes are the section of `CHANGELOG.md` headed `## [X.Y.Z]` (for a release candidate, `## [X.Y.Z-rc.N]`) plus the generated list of changes. Relative links in that section are rewritten to point at the files as of the tag, since the Release page does not resolve them.

### 4. Check the released files

A release candidate exists so that the files users will get can be tried before the final tag:

1. Download the zip from the prerelease and compare its hash with `SHA256SUMS.txt`.
2. On a real machine, do step 2 and 3 of [testing.md §5](testing.md#5-after-a-change-to-the-code) with these files.
3. Record it in [verification.md](verification.md), naming the release as the binary.
4. Tag the final version from the same commit.

### 5. After publishing

- Add to the Release notes what users should know from [known-issues.md](known-issues.md) and [verification.md](verification.md).
- Start a new `## [Unreleased]` in `CHANGELOG.md`.

## Checklist before tagging

- [ ] `CHANGELOG.md` has a section for the version
- [ ] The version in `Cargo.toml` matches the tag
- [ ] CI passes on `main`
- [ ] `THIRD-PARTY-NOTICES.md` matches `Cargo.lock`
- [ ] The checks of [testing.md §5](testing.md#5-after-a-change-to-the-code) that this change calls for are done and recorded
- [ ] Nothing unfit to publish is in the tree (logs, snapshots, machine names)

## When something fails

| Symptom | What to do |
|---|---|
| The version check fails | Fix `Cargo.toml` and `CHANGELOG.md`. Delete the wrong tag with `git push --delete origin <tag>` and tag again |
| The build or a test fails | Read the Actions log and reproduce the step locally |
| Creating the Release fails because one with that name exists | Delete the existing Release and re-run the workflow |
| A published version has a serious problem | Mark the Release as a prerelease, or delete it. Publish the fix under a new version; never move an existing tag |

## Rolling back

Users go back by installing the DLL from the previous zip, or the original DLL they kept ([usage.md](usage.md#5-rolling-back)).
