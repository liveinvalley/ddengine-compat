# ADR-0005: Skip all-black first frames, a bounded number of times

- Status: Accepted (2026-10-30)

## Context
Right after a desktop switch or a driver change, the first frame of a new duplication can arrive all black ([F-11](../findings.md)). Using it would overwrite the GDI image of [ADR-0004](0004-gdi-fill-before-ready.md) with black.

## Decision
- For the first frame after a duplication is created, sample 32×32 points. If all are pure black (B, G and R are 0), skip the frame and keep the GDI image.
- Skip at most 20 frames per duplication. After that, accept the frame even if it is black.
- Once a frame is accepted, only the reported changes are copied; the guard does not apply again until the duplication is recreated.

## Consequences
- Pro: no false black screen right after a switch.
- Con: a screen that really is black (a full-screen black application, for example) appears up to 20 frames late.
- Note: 20 and the sample grid are rules of thumb ([KI-7](../known-issues.md)).
