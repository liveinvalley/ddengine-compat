# ADR-0004: Fill the whole screen with GDI before start completes; fail the start if that takes too long

- Status: Accepted (2026-10-31)

## Context
Right after it is created, or while the screen is still, Desktop Duplication may not deliver a frame. If winvnc reads the framebuffer in that time, it is still all zeros (black).

## Decision
- Before the capture loop starts, the capture thread fills the whole framebuffer with a GDI capture, publishes it, and only then reports "ready".
- `StartW8V2` waits up to 3 seconds for "ready". If it does not arrive, or the thread ends first, `StartW8V2` stops the thread and returns false. winvnc then continues without the driver.
- Right after an input desktop switch or a lost duplication, the whole framebuffer is filled with GDI again, and this stays pending until it succeeds.

## Consequences
- Pro: the first frame winvnc reads always contains an image, and winvnc never starts from a black buffer.
- Con: one extra full-screen GDI copy at start and after each switch.
- Note: GDI captures the desktop of the calling thread. The thread must have followed the input desktop first ([ADR-0003](0003-follow-input-desktop.md)); the loop does that before the fill.
