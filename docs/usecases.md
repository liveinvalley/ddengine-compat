# Use cases

What happens, and what the DLL does, seen from the user's actions. Terms follow the [glossary](glossary.md).
Each use case has a **main course** (everything works) and **alternative courses** (branches at a numbered step). The pass criteria in [testing.md](testing.md) are derived from the expectations here, and each alternative course names the log line that shows it ([logging.md](logging.md)).

Actors:

- **Operator**: the person watching and operating the screen through a viewer.
- **Windows**: causes input desktop switches, resolution changes and DXGI failures.
- **winvnc**: starts and stops the engine with `StartW8V2` / `StopW8` and reads the change ring and the framebuffer. It stops the engine when the input desktop leaves `Default` and starts it again on return ([F-1](findings.md)).

Two callers behave differently, and both matter:

- With **winvnc** as the caller, the engine is stopped on every switch. The DLL's part is to stop cleanly and to come back with a picture.
- With **`ddtest`** as the caller, the engine keeps running across switches and has to follow them itself.

---

## UC-01 Returning from a UAC prompt

**Main course**

1. The operator does something that needs administrator rights. Windows switches the input desktop to `Winlogon`.
2. Within 200 ms the capture thread notices the switch and moves to `Winlogon`. It drops the duplications.
3. winvnc notices the switch too and calls `StopW8`. The capture thread ends within the 10-second limit and the session is closed. winvnc shows the prompt by its own means.
4. The operator answers the prompt. Windows returns to `Default`.
5. winvnc calls `StartW8V2`. The new capture thread moves to the input desktop, creates the duplications, fills the framebuffer with a GDI capture and publishes it. `StartW8V2` returns true.
6. The viewer shows the desktop. If the first DXGI frame is all black, the black-frame guard skips it and the GDI image stays.

**Alternative courses**

- 2a. The process is not SYSTEM: `OpenInputDesktop` fails and the switch is not noticed. Capture continues on the previous desktop. Nothing is logged. Expected: the last picture stays; it does not go black.
- 2b. `SetThreadDesktop` fails: `SetThreadDesktop(…) failed N`; capture continues on the old desktop and the move is tried again 200 ms later.
- 2c. The caller does not stop the engine (`ddtest`): the capture thread fills the framebuffer with GDI on `Winlogon`, recreates the duplications there, and does the same again on the way back (steps 2 and 3 of UC-02).
- 3a. The capture thread does not end within 10 seconds: it is let go and the DLL is pinned (`leaking engine`, `DLL pinned`). The next start shares its named objects ([KI-11](known-issues.md)).
- 5a. `DuplicateOutput` fails (for example `E_ACCESSDENIED`): that output falls back to GDI polling (`…: using GDI, will retry`) and recreation is retried after 1, 2, 4 … 30 seconds. The screen is shown, more slowly.
- 5b. The GDI fill does not finish within 3 seconds: `capture thread not ready within 3000 ms, giving up`; `StartW8V2` returns false and winvnc continues without the driver.
- 6a. The first frame is all black 20 times in a row: the 21st is accepted as really black.

---

## UC-02 Returning from the lock screen

**Main course** (written for a caller that keeps the engine running; with winvnc, each switch below is a stop and a start as in UC-01)

1. The operator presses Win+L. Windows switches the input desktop to `Winlogon`. For one Win+L it does so three times: `Winlogon`, back to `Default` within half a second, and `Winlogon` again a few seconds later ([F-7](findings.md)).
2. At each switch the duplications are lost (`duplication lost …`) or the 200 ms check notices the new desktop. The capture thread moves to it and drops the duplications.
3. A GDI capture fills the framebuffer and one full-screen record is published. The viewer shows the lock screen. The duplications are recreated at once.
4. The operator unlocks. Windows returns to `Default`.
5. Steps 2 and 3 repeat for `Default`. The viewer shows the desktop.

**Alternative courses**

- 2a. `OpenInputDesktop` fails: as UC-01 2a.
- 3a. `BitBlt` fails: `BitBlt failed N`; the full fill stays pending and is tried again on the next iteration ([KI-4](known-issues.md)).
- 3b. `DuplicateOutput` fails: as UC-01 5a.
- 3c. The first frame is all black: as UC-01 6 and 6a.
- 5a. winvnc has not read the change ring for a while and more than 1000 records are unread: the next publish is one full-screen record.

---

## UC-03 Signing out and signing in again

**Main course**

1. The operator signs out. Windows ends the processes of the session and switches the input desktop to `Winlogon`.
2. The capture thread notices the switch; winvnc calls `StopW8`; the engine stops.
3. winvnc itself exits (`WM_ENDSESSION`) and the service starts a new winvnc, which loads the DLL afresh ([F-3](findings.md)). The viewer reconnects. winvnc shows the logon screen by its own means.
4. The operator signs in. Windows switches to `Default` of the new session.
5. winvnc calls `StartW8V2`. The engine starts as in UC-01 step 5, and the viewer shows the desktop.

**Alternative courses**

- 1a. The caller is `ddtest`: it ends with the session. Sign-out can only be tested with winvnc as a service.
- 5a. Right after sign-in the first DXGI frames are all black: the black-frame guard skips them (up to 20) and the GDI image stays.
- 5b. Many windows open at once and more than 200 rectangles are pending in one iteration: they are published as one bounding rectangle.
- 5c. The logon screen and the desktop have different resolutions: the engine reads the virtual screen at each start, so the new engine has the right capture area.

---

## UC-04 Changing the resolution

**Main course**

1. The operator changes the resolution in Settings → Display. The duplications fail (`duplication lost …`).
2. The capture thread drops all duplications, marks a full GDI fill as pending and recreates after 100 ms.
3. winvnc notices the change and restarts the engine: `StopW8`, then `StartW8V2`. The new engine reads the new virtual screen (`Start … area=…` with the new size) and creates a session of the new size.
4. The viewer shows the screen at the new resolution.

**Alternative courses**

- 2a. Recreation keeps failing: the screen is shown through GDI while retries continue with a doubling interval.
- 2b. DXGI itself is unavailable (`CreateDXGIFactory1 failed …: using GDI, will retry`): as 2a.
- 3a. winvnc does not restart the engine within 3 seconds: the once-per-second geometry check has seen the mismatch for 3 seconds, and `WM_APP+10` is sent to winvnc's sink window (`requesting restart from winvnc (display geometry changed)`), at most once every 3 seconds.
- 3b. The sink window is not found, because the capture thread is on another desktop: the log shows `sink=0x0` and nothing is sent ([KI-9](known-issues.md)). It is left to winvnc.
- 3c. A capture thread from before was let go and still holds the old, smaller mapping: `MapViewOfFile(fb) failed`, `StartW8V2` returns false ([KI-11](known-issues.md)).

---

## The same flow without the technology

UC-02 for a caller that keeps the engine running, in words that do not name DXGI or GDI. It shows what would stay if the capture technology were replaced.

```
Operator      Windows            Capture thread             Shared area        Reader (winvnc, ddtest)
  |  Win+L      |                     |                        |                     |
  |------------>| switches the input  |                        |                     |
  |             | desktop to Winlogon |                        |                     |
  |             |<--- asks "where is the input?" every 200 ms  |                     |
  |             |---- switch seen --->| drops the capture source                     |
  |             |                     | reads the whole screen once                  |
  |             |                     |---- writes the screen ->|                     |
  |             |                     |---- publishes "the whole screen changed" --->| shows the lock screen
  |             |                     | recreates the capture source                 |
  |             |                     | (skips its first frame if it is black)       |
  |  unlock     |                     |                        |                     |
  |------------>| returns to Default  |                        |                     |
  |             |---- switch seen --->| same steps             |                     | shows the desktop
```

Two things depend on the technology: the "capture source" (the DXGI duplication) and "reading the whole screen" (GDI `BitBlt`). Noticing the switch, the order of writing and publishing, and the handling of a black first frame do not.

## Adding to this document

- Write a use case in the order "what the operator does, what Windows causes, what the DLL does".
- Take alternative courses from the failure branches in the code. Every `dlog!` line should be reachable from a course here or be listed in [logging.md](logging.md).
- Write expectations ("is shown", "not black") so that they can become a pass criterion in [testing.md](testing.md): seconds, percentages, log lines.
