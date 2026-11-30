# ADR-0002: Capture with DXGI Desktop Duplication, with GDI as the auxiliary path

- Status: Accepted (2026-10-30)

## Context
winvnc uses the video driver (ddengine) on Windows 8 and later. The candidates for capturing the screen were:

| Candidate | Pros | Cons |
|---|---|---|
| DXGI Desktop Duplication | Reports changed regions. No driver. Runs in user mode | Becomes invalid on a desktop switch (UAC, logon). May be unavailable under RDP and with old drivers |
| Windows.Graphics.Capture | Newer API | No changed regions. Cannot capture the logon screen |
| GDI BitBlt only | Simplest and most reliable | Copies the whole screen, so it is heavy. No changed regions |
| A custom mirror driver | Fastest | Needs signing and installation. Heavy to operate |

## Decision
- Desktop Duplication is the main path.
- GDI is the auxiliary path: the first fill, the fill right after a switch, and outputs where a duplication cannot be created (rotated outputs, formats other than BGRA, driver failures).
- An output that falls back to GDI because of a failure that may pass is retried with a doubling interval, from 1 second up to 30 seconds.

## Consequences
- Because a duplication becomes invalid on a switch, the capture thread has to follow the input desktop and recreate ([ADR-0003](0003-follow-input-desktop.md)).
- The GDI path is slower: it polls every 100 ms and compares 64 px tiles.
- Recreation covers all outputs together ([KI-3](../known-issues.md)).
