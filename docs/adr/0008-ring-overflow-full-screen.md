# ADR-0008: Fold unread change records into one full-screen record when they pile up

- Status: Accepted (2026-10-30)

## Context
The change ring holds 1999 records and wraps. If records wrap while winvnc is not reading (during a desktop switch or a wait), unread records are overwritten and those changes are lost: the screen stays stale. Bursts are real: at the moment of locking and unlocking, well over a thousand records were published within one second ([F-22](../findings.md)).

## Decision
- The ring counts the records published since winvnc last reset the screen event (`unread`). winvnc resets the event when it has been woken.
- When `unread` plus the new records would exceed 1000, the new records are replaced by one record covering the whole framebuffer.
- Independently, when more than 200 rectangles are pending in one publish, they are replaced by their bounding rectangle.

## Consequences
- Pro: even if winvnc pauses, the next publish updates the whole screen, so the image always catches up.
- Con: one full-screen comparison on the winvnc side after a long pause.
- Note: `unread` is an approximation. winvnc resets the event before it reads, so the count restarts one batch early ([F-26](../findings.md)). The bound of 1000 is about half of the ring, so two batches almost always fit; how tight that is, is described in [KI-10](../known-issues.md).
