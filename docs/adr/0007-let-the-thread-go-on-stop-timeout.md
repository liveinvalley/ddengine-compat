# ADR-0007: Let the capture thread go when the stop times out, and pin the DLL

- Status: Accepted (2026-10-31)

## Context
`StopW8` has to wait for the capture thread, which may be inside a driver call that does not return promptly. Two things must never happen if the wait gives up:

- memory the thread still uses is freed (use after free inside winvnc, a SYSTEM service), or
- the code the thread is running is unloaded. winvnc calls `FreeLibrary` on the DLL at every Startup ([F-2](../findings.md)).

## Decision
- `stop` waits up to 10 seconds: for the thread function to return, then for the OS thread to exit (thread exit needs the loader lock, so the handle is waited on with the remaining time rather than joined without limit; [F-16](../findings.md)).
- If the thread has not exited by then, it is let go. The thread owns `Arc`s of everything it uses (session, framebuffer lock, flags), so dropping the API side's references frees nothing under it.
- In that case the DLL pins itself with `GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN)`, so that it stays loaded until the process exits.
- The same applies when a start is abandoned (the 3-second wait of [ADR-0004](0004-gdi-fill-before-ready.md)) and the thread then does not stop.
- `Stopped` and `StartError` are `#[must_use]`, so the caller cannot ignore the "let go" case and forget to pin.

## Consequences
- Pro: a leak is chosen over a crash.
- Con: the thread, its memory and the DLL stay until winvnc exits. The log says `leaking engine` and `DLL pinned`; investigate if it happens.
- Con: a thread that was let go still has the named objects open. A new engine started meanwhile shares them ([KI-11](../known-issues.md)).
- Note: there is no way to cause the 10-second timeout on purpose, so this path has not been exercised on a real machine ([verification](../verification.md)).
