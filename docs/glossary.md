# Glossary

One name per thing, in the documents and in the code. Documents use the term on the left; the code uses the identifier on the right (module paths are relative to the `ddengine` crate).

| Term | Code | Definition |
|---|---|---|
| **Capture area** | `FbGeometry::area()`, `virtual_screen()` in `win::engine` | The rectangle, in desktop coordinates, that the DLL captures. Always the whole virtual screen ([ADR-0006](adr/0006-always-virtual-screen.md)) |
| **Framebuffer** | The mapping named `abi::NAME_BITMAP`; written through `win::shared::FbWriter` / `FbLocked`; size and stride in `geometry::FbGeometry` | The 32bpp top-down bitmap shared with winvnc. Its origin is the top-left of the capture area |
| **Framebuffer lock** | `slot::FbLock` | The lock that `LockW8` takes and that the capture thread holds while it writes the framebuffer. Reentrant |
| **Clean copy** | `clean` in `win::engine::Canvas` | A private copy of the framebuffer, of the same size, without the cursor drawn. Frames are written here first; pixels under the cursor are restored from it |
| **Output** | `win::output::CaptureOutput` | One monitor that intersects the capture area, with its rectangle in desktop coordinates (`desk`) and the part inside the framebuffer (`fb`) |
| **Duplication** | `win::output::DxgiDup` (`Capture::Dxgi`) | The DXGI Desktop Duplication of one output, with its device and staging texture. An output without one is `Capture::Gdi` |
| **GDI capture** | `win::gdi::GdiCapturer`, `GdiMode { Overwrite, DiffTiles }` | Reading the screen with `BitBlt`. `Overwrite` fills a rectangle (at start, after a switch); `DiffTiles` polls an output without a duplication and reports only the 64 px tiles that differ |
| **Change ring** | `abi::ChangesBuf`, `ring::ChangeRing` | The circular buffer in shared memory that tells winvnc what changed. Indices cycle through 1..1999; index 0 is unused |
| **Change record** | `abi::ChangesRecord` | One element of the change ring: a type (always `RecordType::Blit` = 12) and a rectangle in framebuffer coordinates |
| **Pending** | `geometry::Dirty` (`pending` in `Canvas`) | The rectangles written to the framebuffer and not yet published |
| **Publish** | `Canvas::flush` → `ChangeRing::publish` | Writing the pending rectangles as change records, updating the counter and setting the screen event |
| **Unread** | `ChangeRing::unread()` | The number of records published since winvnc last reset the screen event. Above 1000 the next publish is folded into one full-screen record ([ADR-0008](adr/0008-ring-overflow-full-screen.md)) |
| **Screen event, pointer event** | `SharedSession::screen_event()`, `pointer_event()` | Manual-reset events. The DLL sets them; winvnc resets them |
| **Session** | `win::shared::SharedSession` | The four named objects of one start: two mappings and two events |
| **Engine** | `win::engine::Running` (API side), `Shared` (what all threads share), `CaptureState` (capture thread) | Everything belonging to one `StartW8V2` … `StopW8` |
| **Slot** | `slot::EngineSlot` (`SLOT` in `win::exports`) | Where the one current engine is found by `LockW8`, `UnlockW8` and the cursor calls |
| **Input desktop** | `win::desktop::InputDesktop` | The desktop that currently receives user input: `Default` (normal), `Winlogon` (logon, lock, UAC) or `Screen-saver` |
| **Switch** | `AttachResult::Switched` | The input desktop changed and the capture thread moved to it. The duplications are dropped, the framebuffer is refilled with GDI, and the duplications are recreated ([ADR-0003](adr/0003-follow-input-desktop.md)) |
| **Recreate** | `Duplications::Recreate { at, backoff_ms }`, `create_duplications` | Rebuilding the list of outputs and their duplications. After a failure that may pass, it is retried after 1 → 2 → … → 30 seconds |
| **Fallback** | `fall_back_to_gdi` in `create_duplications` | Continuing with an output as `Capture::Gdi` because its duplication could not be created |
| **Black-frame guard** | `FrameState::AwaitingFirst`, `MAX_BLACK_SKIPS`, `Mapped::looks_black` | Skipping up to 20 all-black first frames of a new duplication ([ADR-0005](adr/0005-black-first-frame-guard.md)) |
| **Cursor overlay** | `win::cursor::CursorOverlay` | Drawing the cursor into the framebuffer when `ShowCursorW8` is in effect, and erasing it by restoring from the clean copy |
| **Restart request** | `post_restart`, `abi::WM_RESTART` (`WM_APP+10`) | Asking winvnc's sink window to restart the engine when the capture area has differed from the virtual screen for 3 seconds |
| **Let go** | `Stopped::Leaked`, `StartError::Leaked` | Giving up waiting for a capture thread that does not stop. Nothing it uses is freed, and the DLL is pinned ([ADR-0007](adr/0007-let-the-thread-go-on-stop-timeout.md)) |
| **Pin** | `pin_self` in `win::exports` | Keeping the DLL loaded until the process exits |

## Coordinate systems

A rectangle carries its coordinate system in its type (`geometry::Rect<S>`).

| Type | Origin | Examples |
|---|---|---|
| `Rect<Desktop>` | The desktop's origin (the top-left of the primary monitor; the virtual screen may start at negative coordinates) | `CaptureOutput::desk`, `FbGeometry::area()` |
| `Rect<Fb>` | Top-left of the framebuffer (0,0) | The rectangle of a change record, `Inside::rect()` |
| `Rect<Local>` | Top-left of one output (0,0) | The move and dirty rectangles DXGI reports |

`Inside` is a non-empty `Rect<Fb>` proven to lie inside its framebuffer. Conversions: `FbGeometry::to_fb`, `to_desktop`, `clip`, `placement_of`, and `clip_to_framebuffer` for output-local rectangles.
