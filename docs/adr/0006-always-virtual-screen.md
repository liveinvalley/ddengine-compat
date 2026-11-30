# ADR-0006: Always capture the whole virtual screen and ignore `primonly`

- Status: Accepted (2026-10-30)

## Context
The `primonly` argument of `StartW8V2` looks like "capture only the primary monitor". But winvnc allocates its framebuffer with the size of the whole virtual screen whenever the driver is active, and the `primonly` it computes is in practice always false (specification §3.1). A framebuffer of any other size would not match what winvnc reads.

## Decision
- The capture area is always the virtual screen (`SM_XVIRTUALSCREEN`, `SM_YVIRTUALSCREEN`, `SM_CXVIRTUALSCREEN`, `SM_CYVIRTUALSCREEN`), read when the engine starts.
- `primonly` and `onlyVirtual` are accepted and ignored. A note is logged when either is true.
- If the virtual screen later differs from the capture area for 3 seconds, winvnc is asked to restart the engine (`WM_APP+10`), at most once every 3 seconds. The 3 seconds give winvnc time to restart it by itself ([F-5](../findings.md)).

## Consequences
- Pro: the size always matches winvnc's framebuffer.
- Con: capturing only the primary monitor, and `onlyVirtual`, are not available.
