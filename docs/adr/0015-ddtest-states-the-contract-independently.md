# ADR-0015: The test tool states the contract independently of the DLL

- Status: Accepted (2026-11-30)

## Context
`ddtest` stands in for winvnc: it loads the DLL, calls the exports, opens the named objects and reads the change ring and the framebuffer. It is the instrument that real-machine checks rely on.

Both `ddtest` and the DLL need the same facts: the object names, the layout of the change ring, the export names and signatures. If both took them from one shared definition, a mistake in that definition (a wrong name, a mis-sized structure) would be invisible: the two would agree with each other and disagree with winvnc.

## Decision
- `ddtest` is its own crate and does not depend on the `ddengine` crate.
- It states the contract in its own module (`ddtest/src/contract.rs`), written from the [contract specification](../spec/ultravnc-ddengine-contract.md), with its own layout assertions.
- It resolves the exports with `GetProcAddress`, as winvnc does, instead of linking to the DLL.
- Its portable parts (counting records across the wrap, the black-pixel share, the BMP header, argument parsing) are unit-tested on any host.

## Consequences
- Pro: a disagreement between the DLL and the specification shows up as a failing `ddtest`, not as a silent agreement.
- Pro: `ddtest` can be pointed at any DLL with the same exports, including the original one.
- Con: the contract is written twice in this repository. A change to the specification has to be made in both places.
