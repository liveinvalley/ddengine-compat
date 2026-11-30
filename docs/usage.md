# Usage: installing into winvnc

For a Windows 10 or later PC that runs the UltraVNC server (winvnc.exe) as a service.
What has been tested, and on what, is in [verification.md](verification.md): try the DLL on one machine before rolling it out.

---

## 1. Requirements

- Windows 10 or later, 64-bit recommended. winvnc also selects ddengine on Windows 8 and 8.1, but this DLL is untested there and may fail to load ([L-3](known-issues.md))
- An up-to-date GPU driver (the UltraVNC forum states that DDengine needs a recent video card and driver)
- The UltraVNC server, winvnc.exe, **running as a service** (when started as a user, UAC prompts and the logon screen are not shown)

### winvnc settings that matter

These keys were confirmed in the winvnc source.

| Purpose | Setting | Where in winvnc |
|---|---|---|
| Use the video driver (ddengine) | Tick "Video driver" in the settings dialog. In the ini: `[poll] EnableDriver=1` | `SettingsManager.cpp`, `PropertiesDialog.cpp` |
| Use the hook | `[poll] EnableHook=1` | `SettingsManager.cpp` |
| Choose ddengine | Not configurable in the ini. Chosen automatically on Windows 8 or later | `SettingsManager.cpp` |
| winvnc logging | `[admin] DebugMode` (2 = file), `[admin] DebugLevel` (9 or more includes internal information) | `vnclog.cpp`, `SettingsManager.cpp` |

There is no `ddengine=1` key. To compare against the hook path, untick "Video driver".

## 2. 64-bit and 32-bit

| winvnc.exe | DLL to replace |
|---|---|
| 64-bit | `ddengine64.dll` |
| 32-bit | `ddengine.dll` |

If you are not sure which one you have, look at the path of the service executable.

```powershell
sc.exe qc uvnc_service
```

## 3. Installing

Run these in an **administrator PowerShell**.

```powershell
# 1. Stop the service
net stop uvnc_service

# 2. Keep the original DLL (if a .orig already exists, leave it alone)
cd "C:\Program Files\uvnc bvba\UltraVNC"
if (-not (Test-Path ddengine64.dll.orig)) { ren ddengine64.dll ddengine64.dll.orig }

# 3. Put the new DLL in place
copy "<download folder>\ddengine64.dll" .

# 4. Enable logging (optional; delete the file once you are done checking)
ni ddengine.debug -ItemType File

# 5. Start the service
net start uvnc_service
```

## 4. Checking that it is used

1. `ddengine.log` exists and contains `StartW8V2 -> 1`: the DLL is in use.
2. `StartW8V2 -> 0`: the DLL was loaded but failed to start. winvnc switches to the hook by itself (the screen is shown, but without ddengine).
3. No `ddengine.log`: the DLL was not loaded. "Video driver" is off, or the OS is Windows 7 or earlier.

The winvnc log (`WinVNC.log`) shows it too. These lines mean the driver path was chosen:

- `Try DDEngine`
- `Driver Used` / `Shared memory mapped`

On failure you get `Start Mirror Driver/DDengine Failed` and `Using non driver mode`.

## 5. Rolling back

```powershell
net stop uvnc_service
cd "C:\Program Files\uvnc bvba\UltraVNC"
del ddengine64.dll
ren ddengine64.dll.orig ddengine64.dll
net start uvnc_service
```

## 6. Troubleshooting

| Symptom | What to check |
|---|---|
| Stays black | Are there `input desktop:` lines in `ddengine.log`? If not, `OpenInputDesktop` is failing (check that winvnc runs as a service) |
| `DuplicateOutput … failed` keeps appearing | Update the GPU driver. Check whether a Remote Desktop session is connected |
| The screen is stale | Look for `leaking engine` or `duplication lost` lines |
| Nothing is shown after a resolution change | Is there a `requesting restart from winvnc` line? |
| Slow | Are `GDI` lines (BitBlt, using GDI) repeating? Rotated and non-BGRA outputs are captured with GDI |
| The service does not start | Does the bitness of the DLL match winvnc? Start without `ddengine.debug` and check the Windows event log |

## 7. Notes

- The SC (Single Click) edition embeds ddengine in the exe, so this DLL cannot replace it.
- `rdpmode` (`[admin]`) selects whether an RDP session is shown. It is unrelated to how ddengine works.
- This DLL has been checked on very few machines. Go through [testing.md](testing.md) on one machine before using it more widely.
