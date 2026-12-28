# Compatibility with Network Tunnel 2.0.1

| Feature | Native implementation and verification status |
|---|---|
| Presets and custom commands | GreenTunnel, ByeDPI 0.17.3, GoodbyeDPI 0.2.2, and direct custom executables. Shell syntax and scripts are rejected. A blank command uses an externally managed proxy. |
| Whole PC | Uses current-user WinINet settings for proxy presets; apps that ignore WinINet are outside this routing mode. GoodbyeDPI uses packet filtering and requires elevation. Proxy snapshots, journal recovery, and failure cleanup are tested with a mock platform. |
| Only chosen apps | Executable picker, drag/drop, running-app discovery and Chromium argument handling. Repeat relaunches are capped. AUMID activation is implemented; Store apps are not guaranteed to accept Chromium proxy flags. Live application-specific behavior remains to be verified. |
| Settings migration | Reads the existing settings path and keys case-insensitively, backs up older/malformed input, preserves unknown top-level keys, and derives missing AutoConnect from startup state. |
| Window and tray | Frameless resizable window, custom title bar, persisted bounds and monitor validation, native tray menu and double-click action. Reads `window.json` at the current data path; historical files elsewhere are not searched. |
| Startup and elevation | HKCU Run entry with `--tray`; changing the setting removes the legacy Startup shortcut. If a portable copy moves, toggle startup off and back on from the new location to update the registered path. UAC handoff uses `--auto-on` with a bounded mutex retry. |
| Single instance | Local session mutex and bounded `SHOW` request over a named pipe. Transport tested; showing and focusing from a hidden window across elevation levels still needs desktop coverage. |
| Packaging | Standalone portable executable and native Rust per-user graphical setup. The per-user extraction cache is shared with portable copies and is retained on uninstall. |

## GreenTunnel 3.0.5 migration manifest

The comparison baseline is the pinned `green-tunnel` package shipped with
2.0.1, including `dist/options.js` and its proxy core. The native proxy is
embedded under the existing `green-tunnel` command token. No npm runtime or
upstream executable is launched.

| Surface | Coverage and differences |
|---|---|
| Listener | Default `127.0.0.1:8000`; supports `--host`, `--port`/`-p`. The app requires the HTTP proxy endpoint to agree with an explicit port and disallows port 0 when an endpoint is configured. |
| HTTP | Absolute-form forwarding, Host handling, request bodies with Content-Length or chunked framing, and upgrade handling. `--https-only` rejects ordinary HTTP. |
| CONNECT | Bidirectional tunnel with ClientHello handling. Supports `--fragment`, `--no-fragment`, `--fragment-size`, `--fragment-delay`, and `--tls-records`. Loopback protocol tests check fragmentation and preservation of payload bytes; wire timing and exact error messages are not asserted against upstream. |
| DNS | `--dns` (`doh`, `dot`, `plain`), `--doh-url`, `--dot-host`, `--dot-port`, repeatable `--dns-server`, and four `--family` choices. The native resolver uses Rust TLS and keeps one selected address per hostname in its bounded cache. Live resolver parity and origin failover have not been validated. |
| System proxy | `--system-proxy` and `--no-system-proxy` are accepted without changing Windows settings from the backend. Network Tunnel owns proxy settings and restoration. |
| CLI and logging | Recognizes `--quiet`/`-q`, `--help`/`-h`, `--version`/`-V` and validates `--log-level`. Native diagnostics do not reproduce upstream logging levels or stdout exactly. There is no standalone `gt` CLI or JavaScript API. Numeric parsing is strict and short flags are parsed separately. |

**Migration status: incomplete for release acceptance.** The Rust proxy is
implemented and tested locally. A live comparison against the pinned package,
including DNS transports, origin failover and practical browser parity, has
not been completed.
