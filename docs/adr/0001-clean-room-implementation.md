# ADR-0001: Do not use the original DLL's code; implement independently against the contract

- Status: Accepted (2026-10-30)

## Context
The source of UltraVNC's `ddengine.dll` is not published (the repository has no folder for it, and the forum says it is closed). The source of winvnc (GPL-3.0) is published, and what winvnc expects from the DLL can be read from it.

## Decision
- Read **only the interface** (functions, shared objects, structures, rules) from the winvnc source, and write it down in the [contract specification](../spec/ultravnc-ddengine-contract.md).
- Implement with Microsoft's public APIs only (DXGI, D3D11, GDI). Use neither the binary nor any code of the original DLL.
- Do not reverse-engineer the original DLL.

## Consequences
- Pro: licensing problems are unlikely. The distribution terms are decided in [ADR-0011](0011-license-gpl3.md).
- Pro: the behaviour can be explained by pointing at the specification.
- Con: identical behaviour to the original is not guaranteed. Known differences are listed in §8 of the specification.
