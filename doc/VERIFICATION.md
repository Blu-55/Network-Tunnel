# Windows release verification

The [parity audit](PARITY_AUDIT.md) records the newer audit build and its
reproduced connected-idle CPU issue, retests, and remaining release gates.
The results below are from the first native packaging milestone.

## Executed

- Workspace: 26 GreenTunnel tests, 60 app unit and mock-engine tests, six
  real Windows fake-backend tests, and one single-instance pipe test.
- Windows release smoke: launched the native portable GUI in a test data
  directory, confirmed the second process exited while the first remained,
  observed first-use extraction, and closed the visible window normally.
  These smoke checks did not enable tunneling or install into the user account.
- The setup window opened and closed with exit code 0 in a pre-final smoke
  build. Windows reported version 3.0.0 for both executables. The final
  packaging build, formatting check, and Clippy with warnings denied passed.

## Still to run in a disposable Windows 10/11 account

- [ ] Start the portable executable on a clean x64 machine; confirm first
  and repeated launch, shell icon and Explorer version information.
- [ ] Install with Desktop shortcut selected and cleared on fresh profiles;
  check Start Menu, Apps registration, upgrades, and uninstall with settings
  kept and explicitly removed. Leave a sentinel file in the install folder.
- [ ] Migrate real 2.0.1 settings, shortcuts and saved window bounds. Move a
  portable copy; test startup registration, `--tray`, AutoConnect and logon.
- [ ] Verify minimize/close to tray, double-click, ON/OFF tooltip, tray Exit,
  normal second launch, mixed-DPI displays and disconnected monitors.
- [ ] Test UAC cancellation, success and relaunch for GoodbyeDPI, and actual
  traffic and cleanup in both GoodbyeDPI presets.
- [ ] Test GreenTunnel and ByeDPI in whole-PC and selected-app modes with
  real Chromium/Electron apps. Test Store app activation and a non-Chromium
  executable; verify owned arguments, reopen prompts and restart-loop cap.
- [ ] Compare native and pinned GreenTunnel with HTTP, CONNECT, upgrades,
  IPv4/IPv6, DoH, DoT and plain DNS; include an unreachable origin.
- [ ] With a custom baseline proxy and optional PAC settings, compare raw
  registry values before and after normal disconnect, backend crash, app
  crash and recovery, and unrelated user edits during a session.

## Performance

| Artifact | 2.0.1 (bytes) | Native 3.0.0 (bytes) | Reduction |
|---|---:|---:|---:|
| Portable executable | 110,964,792 | 7,537,664 | 93.2% |
| Setup executable | 122,709,142 | 12,055,040 | 90.2% |

These are exact executable sizes, not installed footprints. Native hashes
are printed by `cargo xtask all`.
Comparable cold/warm startup, idle private working set, idle CPU and
connected idle CPU measurements are pending. Collect both versions on the
same machine and account with the same preset, readiness boundary, and
sampling intervals; include all owned child processes in the comparison.
No tunnel-throughput improvement has been measured.
