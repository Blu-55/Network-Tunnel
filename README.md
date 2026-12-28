[README.md](https://github.com/user-attachments/files/36916123/README.md)

# Network Tunnel 3.0.0 — native Windows x64
<img width="1203" height="976" alt="747861518-8af6a221-fc76-464c-b72e-091b7cd1968a" src="https://github.com/user-attachments/assets/223f5d28-d6f0-4e7c-b3ab-c72870c9cf73" />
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


Network Tunnel is a Windows x64 desktop app for running a local tunnel or proxy and choosing which applications use it. Version 3 is a native Rust rewrite of the Electron and PowerShell app. The app and installer do not require Node.js or Electron.

**Release status:** The Rust build is a release candidate. [Network Tunnel 2.0.1](https://github.com/Blu-55/Network-Tunnel/releases/tag/v2.0.1) remains the stable release. See [3.0.0 release notes](RELEASE_NOTES_V3.0.0.md) for details.

## Download and get started

1. Open [GitHub Releases](https://github.com/Blu-55/Network-Tunnel/releases) and choose the version you want. GitHub lists prereleases separately from the latest stable version.
2. For the Rust build, run `NetworkTunnel-Setup.exe` for a per-user installation, or extract the portable ZIP and run `NetworkTunnel.exe`. Setup does not require administrator rights. The Rust downloads are unsigned.
3. Open **Settings** and choose a tunnel tool. Select **Whole PC** or **Only the apps I choose**, then press **Turn On**. Use **Turn Off** before switching builds.

| Tool | What it does |
| --- | --- |
| GreenTunnel-compatible proxy | Built into Network Tunnel in Rust; local HTTP proxy. |
| [ByeDPI](https://github.com/hufrea/byedpi) 0.17.3 | Bundled local SOCKS proxy. |
| [GoodbyeDPI](https://github.com/ValdikSS/GoodbyeDPI) 0.2.2 | Bundled whole-PC packet filtering; requires administrator permission when connecting. |
| Other proxy tool | Uses the address of a proxy you start yourself. |

For proxy presets, **Whole PC** uses the current user's Windows proxy settings; apps that ignore those settings may be unaffected. **Only the apps I choose** works with apps that accept Chromium-style proxy arguments, such as supported Chromium browsers and Electron apps.

### Upgrading from 2.0.1

Exit 2.0.1 completely, including its tray process, before opening the Rust build. Version 3 reads legacy settings from `%APPDATA%\NetworkTunnel`. Back up that folder before trying the prerelease if you want to return to 2.0.1 with your previous settings. If you use a badged app shortcut, recreate it from the **Apps** tab after switching versions.

## Build from source

Use Windows x64, Rust 1.95 or later (`x86_64-pc-windows-msvc`), MSVC Build Tools, and a Windows SDK with `rc.exe`. Keep `rust-native/` next to `NetworkTunnel.ico`, `THIRD-PARTY-NOTICES.txt`, and `vendor/tools/` in the repository layout.

```powershell
cd rust-native
cargo xtask fetch-tools
cargo xtask test
cargo xtask all
```

`fetch-tools` downloads and verifies pinned tool files when needed. The portable app and setup are staged in `rust-native/dist/`. See the [build guide](rust-native/BUILD.md) and [Windows verification checklist](rust-native/VERIFICATION.md).

- `rust-native/app/` — desktop UI, settings, tunnel engine, and Windows integration
- `rust-native/native-greentunnel/` — built-in GreenTunnel-compatible proxy
- `rust-native/installer/` and `rust-native/xtask/` — per-user setup, build, and packaging

## Support and licensing

Report issues on [GitHub Issues](https://github.com/Blu-55/Network-Tunnel/issues). Include the app version, Windows version, tool, mode, and the error message. Remove personal paths or private network information from logs before posting.

See the repository's [license](https://github.com/Blu-55/Network-Tunnel/blob/main/LICENSE.md) and [third-party notices](THIRD-PARTY-NOTICES.txt). Bundled third-party tools retain their own licenses. The built-in proxy is based on the behavior of [GreenTunnel 3.0.5](https://github.com/SadeghHayeri/GreenTunnel).

Development and documentation used AI assistance from ChatGPT, Claude, Gemini, DeepSeek, and Kimi. The project owner reviews, integrates, and releases the project.

See [BUILD.md](BUILD.md) for build and test commands,
[COMPATIBILITY.md](COMPATIBILITY.md) for coverage and release gaps, and
[VERIFICATION.md](VERIFICATION.md) for the Windows acceptance checklist.
[THIRD-PARTY.md](THIRD-PARTY.md) explains the bundled notices and licenses.

The current build is a **parity candidate**, not a verified replacement for
2.0.1. See [PARITY_AUDIT.md](PARITY_AUDIT.md) for test results, screenshots,
and release blockers.
