# ADR-0003: Follow the input desktop and recreate the duplications on every switch

- Status: Accepted (2026-10-31)

## Context
The UAC prompt, the lock screen and the logon screen are shown on a different desktop (`Winlogon`). After a switch, a duplication stays bound to the previous desktop and the image goes black; GDI, too, reads the desktop of the calling thread. This is the main cause of the black screen this project set out to fix ([F-8](../findings.md)).

## Decision
- Every 200 ms, open the input desktop (`OpenInputDesktop`) and compare its name with the desktop the capture thread is on.
- If it differs, move the thread with `SetThreadDesktop`. The order is:
  1. `SetThreadDesktop(new)`. If it fails, change nothing and try again at the next check.
  2. Close the handle of the previous desktop.
  3. Drop the duplications of the previous desktop.
  4. Mark a full GDI fill as pending and recreate the duplications immediately, with the retry backoff back at its start.
- If the name cannot be read, treat the desktop as unknown and do nothing (comparing an empty name would give a wrong answer).
- The capture thread never creates a window or installs a hook.
- When the thread ends, it returns to its original desktop. `InputDesktop` is not `Send` and does this in `Drop`, so it happens on the owning thread, also after a panic.

## Consequences
- Pro: capture recovers after UAC, lock and logon switches. On a real machine a switch was followed within 30 to 200 ms and a duplication on `Winlogon` was recreated within 38 to 68 ms ([F-8](../findings.md)).
- Con: `SetThreadDesktop` fails when the thread owns a window or a hook (error 170, `ERROR_BUSY`), hence the rule above ([F-9](../findings.md)).
- Con: `OpenInputDesktop` fails unless the process runs as SYSTEM. Running winvnc as a service is assumed.
- Note: with winvnc as the caller, this mostly matters in the short time before winvnc stops the engine, because winvnc itself does not use ddengine on desktops other than `Default` ([F-1](../findings.md)).
