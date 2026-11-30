# ADR-0009: Do not touch winvnc; replace only the DLL

- Status: Accepted (2026-10-30)

## Context
The black screen comes from capture inside the DLL not recovering after a desktop switch, not from winvnc's own restart handling. Modifying winvnc would mean maintaining a fork: publishing the modified source under the GPL and keeping up with upstream updates.

## Decision
- winvnc.exe is not changed at all.
- The only replacement is overwriting `ddengine64.dll` / `ddengine.dll` next to winvnc.exe. The original DLL is kept as `.orig`.

## Consequences
- Pro: rolling back is easy (put `.orig` back).
- Pro: upstream updates of UltraVNC can be used as they are.
- Con: what winvnc decides cannot be changed, for example that it does not use ddengine on desktops other than `Default` ([F-1](../findings.md)).
- Con: the SC (Single Click) edition embeds ddengine in the exe and cannot use this DLL.
