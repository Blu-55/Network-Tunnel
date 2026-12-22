# Network Tunnel
<img width="1203" height="976" alt="746696439-d7f1f3a0-fc7c-4122-8942-791a872b13f1" src="https://github.com/user-attachments/assets/8af6a221-fc76-464c-b72e-091b7cd1968a" />

pls try both v2 and 2.0.1 you might find one better than the other on performance

**Network Tunnel 2.0.1** is a Windows desktop app for choosing how network traffic is routed through a tunnel tool. You can apply the tunnel to the whole PC or select individual applications.

- **App version:** 2.0.1
- **Platform:** Windows x64
- **Project:** [Blu-55/Network-Tunnel](https://github.com/Blu-55/Network-Tunnel)

## What it does

Network Tunnel provides one interface for three bundled tunnelling tools:

| Tool | Bundled version | Typical mode |
| --- | ---: | --- |
| [GreenTunnel](https://github.com/SadeghHayeri/GreenTunnel) | 3.0.5 | Local HTTP proxy |
| [ByeDPI](https://github.com/hufrea/byedpi) | 0.17.3 | Local SOCKS proxy |
| [GoodbyeDPI](https://github.com/ValdikSS/GoodbyeDPI) | 0.2.2 | Whole-PC traffic handling; administrator permission is required |

The tools are included with the application. **End users do not need to install Node.js, npm, or separate copies of GreenTunnel, ByeDPI, or GoodbyeDPI.** The app uses Electron's bundled Node runtime to run GreenTunnel. ByeDPI and GoodbyeDPI are stored with the app's resources.

## Features

- Switch between **Whole PC** and **Only the apps I choose** modes.
- Add applications by browsing for an `.exe`, dragging and dropping it, or selecting a running app.
- Choose the tunnel tool and edit its start command and proxy address.
- Configure startup, auto-connect, tray, and app-restart preferences.
- Open the project's GitHub page from **About**; the link opens in the system default browser.

## Getting started

1. Download the Windows x64 installer or portable build from the project's GitHub Releases page.
2. For the installer, run `NetworkTunnel-Setup.exe`. For the portable build, run `NetworkTunnel.exe`.
3. Open **Tool** in Settings and choose the tunnel method that suits your setup.
4. Choose **Whole PC** or **Only the apps I choose**.
5. Press **Turn On**. Press **Turn Off** to stop the tunnel and restore normal routing.

Some modes/tools require elevated privileges. In particular, GoodbyeDPI needs administrator permission. If a tool does not work on your network, try a different built-in tool or adjust its command settings.

## Build from source (Windows)

### Requirements

- Windows x64
- [Node.js 24 or later](https://nodejs.org/) (required by the bundled GreenTunnel 3 build/runtime workflow)
- Internet access for dependency installation and first-time tool downloads

### Build

1. Download or clone this repository and extract it to a local folder.
2. Run `Build-EXE.bat`.
3. The script runs `npm ci`, downloads/verifies the pinned tunnel tool archives when needed, builds the renderer, and packages the Windows x64 apps.
4. Find the output in `release/`.

The build produces:

- `NetworkTunnel.exe` — portable build
- `NetworkTunnel-Setup.exe` — Windows installer

`npm run dist` also runs `scripts/verify-build.js`, which checks the bundled tool files and performs a local GreenTunnel proxy test. Build-time downloads for ByeDPI and GoodbyeDPI are pinned to exact versions and SHA-256 hashes in `scripts/fetch-tools.js`.

### Useful commands

```bash
npm ci
npm run build
npm run start
npm run dist
```

`npm run start` launches the app from source. `npm run dist` packages the Windows releases and runs the verification script.

## Repository layout

- `src/` — React user interface
- `main.js`, `preload.js` — Electron main process and restricted renderer bridge
- `engine.ps1`, `NetworkTunnel.ps1` — tunnel orchestration and Windows integration
- `vendor/tools/` — bundled ByeDPI and GoodbyeDPI files and their license documents
- `scripts/fetch-tools.js` — pinned tool download and checksum verification
- `scripts/verify-build.js` — packaged-build checks
- `THIRD-PARTY-NOTICES.txt` — third-party software and license information
- `RELEASE_NOTES_V2.0.0.md` — V2.0.0 release notes

## Privacy and network behavior

Network Tunnel configures local proxy/tunnel components and Windows networking settings according to the selected tool and mode. The source in this repository is provided so users can review how the app starts and manages those components. The build scripts contact the package registry and the upstream release locations listed in `scripts/fetch-tools.js` when dependencies or tool files are not already available locally.

## Third-party software

Network Tunnel includes or uses third-party projects under their own licenses. Their origins and license locations are documented in [`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt). The bundled tool license files are retained under `vendor/tools/` and are copied into the packaged application's resources.

## Credits

Development and documentation used AI assistance from **ChatGPT, Claude, Gemini, Deepseek and Kimi**. The project owner is responsible for reviewing, integrating, and releasing the project.

## Support

For bugs, questions, or feature requests, use the [GitHub Issues page](https://github.com/Blu-55/Network-Tunnel/issues). Include your Windows version, selected tunnel tool, mode, and any relevant error message. Do not post private network information or personal data in an issue.

## License

No separate license for the Network Tunnel application source is declared in this repository at this time. Third-party components remain governed by their own licenses; see `THIRD-PARTY-NOTICES.txt` and the included license files. Do not assume that a third-party license grants rights to the rest of this project.
