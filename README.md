# Network Tunnel 3.0.0 — native Windows x64

This workspace replaces the 2.0.1 Electron application with a Rust desktop app.
The original project is one directory above this workspace.

- **Portable:** run `dist/NetworkTunnel/NetworkTunnel.exe`.
- **Installer:** run `dist/NetworkTunnel-Setup.exe` for a per-user installation.
  Installation does not need administrator rights. GoodbyeDPI may request
  elevation when connecting.
- **Settings:** `%APPDATA%\NetworkTunnel`. Setup keeps these by default.
- **Runtime tools:** pinned native binaries are embedded and extracted to
  `%LOCALAPPDATA%\NetworkTunnel\runtime`. The Rust GreenTunnel proxy runs in
  the app process. No Node, Electron, WebView, PowerShell, or .NET is required
  by either executable.

See [BUILD.md](BUILD.md) for build and test commands,
[COMPATIBILITY.md](COMPATIBILITY.md) for coverage and release gaps, and
[VERIFICATION.md](VERIFICATION.md) for the Windows acceptance checklist.
[THIRD-PARTY.md](THIRD-PARTY.md) explains the bundled notices and licenses.

The current build is a **parity candidate**, not a verified replacement for
2.0.1. See [PARITY_AUDIT.md](PARITY_AUDIT.md) for test results, screenshots,
and release blockers.
