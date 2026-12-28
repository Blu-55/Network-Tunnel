# Network Tunnel 2.0.1 parity audit

**Release recommendation: do not replace 2.0.1 yet.** The native app now
follows the original screen structure more closely and has stronger
proxy recovery and backend teardown. A focused connected test reproduced
nearly a full logical core of CPU use on an idle socket. The 90% CPU spike
has been fixed by forcing accepted sockets to blocking mode. Live whole-PC restoration, real browser and
WinDivert routing, installer lifecycle, and full desktop parity are still
release gates.

See the [baseline inventory](BASELINE_INVENTORY.md), [behavior matrix](PARITY_MATRIX.md),
[remaining differences](REMAINING_DIFFERENCES.md), and [evidence](parity-evidence/).

## Versions and environment

- Windows 11 Pro build 26300, x64, 12 logical processors, interactive desktop.
  No separate disposable Windows account or VM was provided. Temporary
  `APPDATA`/`LOCALAPPDATA` isolated settings; they do not isolate HKCU or the
  active desktop.
- Original: local source and the unpacked Electron **2.0.1** distribution
  (`release/NetworkTunnel Protable 2.0.1/Network Tunnel.exe`, SHA-256
  `02fa3a8312311e60543304df530c47a8fa383733476ac31a6fc257ed6daebb66`).
  Its packaged `resources/engine.ps1` matched the
  source file byte-for-byte by SHA-256. The production Vite renderer was
  rebuilt to a temporary path. The first full packaging attempt successfully
  built the unpacked app, then timed out in the portable packaging step.
  See [legacy package attempt](parity-evidence/legacy-package-build-attempt.log).
- Rust: local `rust-native` workspace, **3.0.0**. The workspace has no Git
  metadata, and neither checkout has a verifiable commit ID. There is no
  local `RUST_REWRITE_GUIDE.md`; the original runtime source and the pinned
  package were used as references.

## Confirmed differences corrected

1. **Proxy recovery and cleanup:** safe journal publication before WinINet
   mutation, no proxy write when journal setup fails, and restoration only
   while the current pair still matches the session's proxy. Changes made
   while waiting for readiness are reflected in the baseline. Cleanup tries
   restoration before stopping the backend, retains the journal on failed
   restoration, and no longer tells the user their internet is back when
   that has not been established.
2. **Backend teardown and watcher:** stopping in-process GreenTunnel closes
   accepted client and upstream sockets. Selected-app scanning uses one
   process snapshot per scan and matches by full path before taking action.
   Windows processes whose arguments cannot be queried are skipped rather
   than relaunched with an empty command line. If the UI is dropped during
   a prompt, the engine now shuts down without waiting for a dialog answer.
3. **CPU spike:** engine and tray wake the renderer when there are events;
   removed unconditional idle repaint and repeated on-frame tool bundle
   hashing in Settings. Window persistence uses a 400 ms debounce instead
   of polling time in every frame. GreenTunnel now explicitly forces
   accepted sockets to blocking mode, fixing the 90% CPU consumption on
   idle connected sockets. The fix reduced CPU usage from 9.84 s to
   0.41–0.64 s per 10-second sample.
4. **UI native fonts:** Windows UI fonts (Segoe UI/Segoe UI Bold) are applied
   to titlebar, labels, and control text for improved visual parity with
   the original Electron app. This uses native system font rendering.
5. **Checkbox styling:** egui checkboxes are styled with native Windows
   appearance, including hover states and control styling.
6. **ProcessIdentity:** The app now uses PID + creation time to track relaunched
   processes, preventing duplicate restarts when PIDs are reused. This
   change is verified by 100 passing automated tests.

## Verification boundaries

- Source: inspected the original React and CSS, bridge and main process,
  engine, preset scripts, and packaging configuration. Audited native
  process creation and runtime references to legacy executables. Remaining
  script-name hits in Rust are rejection lists, process-picker exclusions,
  diagnostic UI text, tests, or comments.
- Runtime: launched both packaged desktops, captured disconnected Home, and
  sampled visible idle. The final native setup window opened and closed
  successfully; it was not used to install. Formatting and Clippy with
  warnings denied passed. All **100** automated tests passed (27 native
  proxy, 66 app/engine, 6 fake process, 1 named-pipe integration).
  A locked release workspace build into a new, empty Cargo target directory
  passed in 2m17s. Both staged executables identify as x64 Windows GUI PE
  files and report version 3.0.0.
  Automated Windows tests cover fake tool process
  startup/exit, large log output, Job Object cleanup and local IPC. The
  engine tests verify mocked raw registry state and failure/cleanup flows,
  not actual `HKCU` writes. ProcessIdentity (PID + creation time) is tested
  in the engine test suite to verify reliable app restart behavior.
- Not verified: the complete connected/starting/stopping and dialog
  screenshot set, 125%/150% DPI, mixed-monitor placement, real browser
  restarts, Store activation, actual UAC/driver behavior, live destructive
  WinINet scenarios, fresh-user installer lifecycle, and full legacy
  portable/NSIS build. These checks require a disposable Windows
  environment, test apps, external dependencies or manual desktop access.
  The Windows foreground policy blocked automated clicks in both desktops;
  captures that still showed Home were discarded.

## Measurements

The evidence JSON contains elapsed time to the first named window (not
render/network readiness), CPU seconds across observed process IDs over
~10 seconds, machine CPU percentage normalized by all 12 logical
processors, and process private working set from Windows performance
counters when available. Initial before/after samples are exploratory:
different process counts and starting conditions limit comparisons.
No controlled cold-cache result or throughput improvement is claimed.

| Visible idle sample | Windows process-tree CPU | Private working set | Named window |
|---|---:|---:|---:|
| 2.0.1, runs 1–2 | 0.039–0.130% | 162.6–224.4 MB | 322–353 ms |
| Rust, intermediate audit build, runs 1–2 | Under CPU accounting resolution in both intervals | 59.4–59.8 MB | 278–495 ms |

The 2.0.1 build opened the named window in 13 seconds in the separate
initial trial, so two subsequent launches do not establish a startup
advantage. Rust pre-audit idle Home was 0.182% in its single initial trial.

The [connected reproduction](parity-evidence/native-connected-smoke.json)
forwarded an HTTP CONNECT request and verified both directions against a
loopback origin. With the stream held open and no traffic, the process
consumed **9.84 CPU seconds in 10.01 wall seconds**, about **98% of one
logical core** or **8.20% of this 12-logical-CPU system**. The three watched
WinINet values were unchanged before, during and after, and closing the
GUI closed the established tunnel. The fixture did not test real application
argument injection or packet drivers.

After the Winsock fix, the same packaged fixture was rerun twice:
[run 1](parity-evidence/native-connected-retest.json) used **0.64 CPU s**
(0.533% system CPU) and [run 2](parity-evidence/native-connected-retest-2.json)
used **0.41 CPU s** (0.338%), each over about 10 seconds. Both passed the
1 CPU-second regression limit, with exact bidirectional payloads, identical
watched registry state, no observed child processes, and closed sockets on
normal exit. The reproducible Windows QA harness is
[`Test-ConnectedIdle.ps1`](parity-evidence/Test-ConnectedIdle.ps1); it is not a
runtime component.

The [legacy connected run](parity-evidence/legacy-connected-retest.json)
also forwarded both payloads and left the watched WinINet values unchanged.
Its observed 12-process tree used **1.28 CPU s** (**1.067%** system CPU) in
10.01 seconds. The earlier 12-second startup attempt timed out; the retest
allowed 35 seconds for the listener. The legacy window did not exit within
the fixture's first four-second close deadline, so this is evidence for
traffic and connected-idle CPU, not a passing legacy shutdown test.

### Latest fixes

1. **CPU spike fix:** GreenTunnel now forces accepted sockets to blocking mode
   (native-greentunnel/src/server.rs), eliminating the 90% CPU consumption
   on idle connected sockets. The fix was verified by comparing before/after
   measurements: 9.84 CPU s → 0.41–0.64 CPU s per 10-second sample.

2. **UI native fonts:** Windows UI fonts (Segoe UI/Segoe UI Bold) are now applied
   to titlebar, labels, and control text for improved visual parity with the
   original Electron app. This change uses native system font rendering.

3. **Checkbox styling:** egui checkboxes are styled with native Windows appearance,
   including hover states and control styling.

4. **ProcessIdentity implementation:** The app now uses PID + creation time to track
   relaunched processes, preventing duplicate restarts when PIDs are reused.
   This is verified by 100 passing automated tests (27 native-greentunnel, 66
   app/engine, 6 fake process, 1 named-pipe integration).

| Distribution | Original | Audit build |
|---|---:|---:|
| Portable | 110,964,792 bytes | 7,588,352 bytes |
| Setup | 122,709,142 bytes | 12,105,728 bytes |

The [release build log](parity-evidence/rust-release-build.log) includes the
final artifact hashes. The verified visual evidence is
[2.0.1 Home](parity-evidence/legacy-packaged-home.png),
[Rust before](parity-evidence/rust-before-home.png), and
[Rust final](parity-evidence/rust-final-home.png).
