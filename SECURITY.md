# Security and recovery

- Release builds use the embedded bundle, not a sibling executable or
  `NT_TOOLS`. Build-time checks pin each executable, driver, and license.
  Extraction validates the archive and checks individual files before
  publishing or reusing the per-user cache. This is integrity checking,
  not a signature or an isolation boundary against code running as the user.
- Custom commands run directly as executables with Windows arguments. Only
  configure tools you trust. The native proxy defaults to loopback and is
  unauthenticated; changing its bind address can expose it to other hosts.
- Single-instance IPC accepts a fixed `SHOW` message and rejects remote
  clients. It carries no executable, path, or proxy configuration.
- The engine normally restores WinINet on disconnect, exit, or backend
  failure. If the app is forcibly terminated, reopening it allows journal
  recovery. Keep `session.json` until the recovery finishes. Recovery does
  not replace different current settings with an old saved baseline.
- Diagnostic files stay under `%APPDATA%\NetworkTunnel`. They can contain
  local executable paths and information printed by a backend. The app
  does not send telemetry.
