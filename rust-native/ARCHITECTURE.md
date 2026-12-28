# Architecture

- `app`: eframe/egui window, native tray, single-instance mutex and local
  named pipe, and a single engine owner thread. The GUI and engine exchange
  typed commands, snapshots, and dialog events. `app/src/win` wraps Win32 and
  COM for registry, process management, application discovery and activation,
  file selection, windowing, startup, and elevation.
- `native-greentunnel`: in-process HTTP and CONNECT proxy, TLS first-message
  handling, DNS transports, and bounded in-memory diagnostic history.
- `installer`: per-user GUI setup and uninstall, COM shortcuts, and HKCU
  uninstall registration. The installer embeds the staged app.
- `xtask`: verification, fetch, build, and staging. `test-tools` provides a
  controllable process for Windows integration tests.

The engine transitions through Off, Starting, On, Stopping, WaitingForUser,
ElevationPending, and ShuttingDown. Whole-PC proxy mode records the original
WinINet values and the intended target in `session.json` before applying a
proxy. Registry snapshots distinguish absent values from present typed raw
values. Recovery restores the snapshot only when Windows still has the
session's target. Selected-app mode injects proxy flags into supported
applications and tracks which flags it owns. The app watches for tool exit,
and Job Objects own the process tree of an app-started native tool.
