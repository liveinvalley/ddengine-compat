# ADR-0014: Implement in Rust and hold the rules in types

- Status: Accepted (2026-11-02)

## Context
The DLL runs inside winvnc, a SYSTEM service: a crash there takes remote access to the machine down with it. The rules that keep it from crashing are of a kind that comments and debug assertions do not enforce:

- lifetimes across threads (the capture thread must never use something the API side has freed),
- pairing (the lock released is the lock taken; a frame is released after its mapping),
- ownership by one thread (the capture state, the desktop assignment),
- preconditions of pixel copies (a rectangle lies inside the framebuffer, in the right coordinate system),
- the boundary with a C caller (nothing may unwind into winvnc).

## Decision
- The DLL is written in Rust (`ddengine` crate, a `cdylib`).
- Rules of the kinds above are expressed in types wherever the language allows, so that breaking one is a compile error in release builds too. The list is in [architecture.md §10](../design/architecture.md#10-rules-held-by-types).
- Logic that does not need Windows (`abi`, `geometry`, `deadline`, `ring`, `slot`) is kept in portable modules and unit-tested on any host.
- Unsafe code is confined to `ring`, `win` and the Windows half of `log`. The other portable modules forbid it, and every unsafe block carries a `// SAFETY:` comment (lint-enforced).
- Every export and the capture thread catch panics; a failed large allocation is a `Result`, not an abort ([F-17](../findings.md)).
- Released binaries use the MSVC targets with the C runtime linked statically ([ADR-0010](0010-release-via-github-actions.md)).

## Consequences
- Pro: whole classes of defect (use after free across threads, releasing the wrong lock, releasing in the wrong order, an unhandled failure of an enumeration call) cannot be written without the compiler objecting.
- Con: types cannot hold everything. The contract with winvnc (layout, how the ring is read, the order of events), D3D semantics, pinning the DLL and two sessions sharing a named mapping remain matters for review and testing.
- Con: Rust's standard Windows targets guarantee Windows 10 and later. Windows 8 and 8.1, on which winvnc would also select ddengine, are not covered ([known issues, L-3](../known-issues.md)).
