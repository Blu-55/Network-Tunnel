# Network Tunnel
<img width="1203" height="976" alt="Screenshot_8" src="https://github.com/user-attachments/assets/d7f1f3a0-fc7c-4122-8942-791a872b13f1" />

Network Tunnel is a Windows desktop application for managing network-tunnel and proxy tools, with controls for routing traffic through the whole PC or through selected applications.

The app combines an Electron desktop interface with a PowerShell engine. It lets you choose a tool preset or enter a custom command and proxy address, manage the applications that should use the proxy, and control the connection from the app or its system-tray menu.

## Features

- **Whole PC or selected apps:** choose whether to use the configured tunnel for Windows traffic or only for applications you select (when using a compatible proxy tool).
- **Tool presets:** includes presets for GreenTunnel, SpoofDPI, ByeDPI, GoodbyeDPI, and a custom externally managed proxy.
- **Custom configuration:** edit the tool's start command and local proxy address.
- **App management:** add executable files using the file picker or drag-and-drop, add currently running apps, and remove apps from the list.
- **Optional app restart:** choose whether already-open selected apps should be restarted when enabling the tunnel.
- **Windows startup:** optionally start Network Tunnel when you sign in to Windows.
- **System tray:** keep the app available from the tray and control the tunnel from its tray menu.
- **Windows builds:** produces an installer and a portable executable.

## Important notes

Network Tunnel is a controller/manager for tunnel and proxy tools; it is not itself a VPN service and does not provide proxy servers. The selected third-party tool must be installed and available to the command configured in the app. Third-party tools are not bundled with this source project unless you add them yourself.

Selected-app mode relies on applications supporting the proxy launch option used by the app. Not every Windows application supports this method.

Use network tools in accordance with applicable laws, service terms, and the policies of the networks you connect to.

## Requirements

- 64-bit Windows.
- PowerShell, included with Windows.
- [Node.js LTS](https://nodejs.org/) and npm to run or build from source.
- Any third-party tunnel/proxy utility you choose to configure (installed separately).

## Run from source

Open a terminal in the project folder and run:

```bash
npm ci
npm start
```

## Build for Windows

### Using the included build script

1. Install Node.js LTS.
2. Extract or clone this repository to a local folder.
3. Double-click `Build-EXE.bat`.
4. When the build completes, open the generated `release` folder.

### Using commands

```bash
npm ci
npm run dist
```

The build configuration creates these x64 Windows outputs in `release/`:

- `NetworkTunnel-Setup.exe` — Windows installer.
- `NetworkTunnel.exe` — portable executable.

The generated `release/` and `dist/` folders are build outputs and are intentionally excluded from version control.

## Project structure

```text
Network-Tunnel/
├── src/                  # React interface and styles
├── main.js               # Electron main process
├── preload.js            # Secure bridge between UI and Electron
├── engine.ps1            # PowerShell tunnel/proxy engine
├── NetworkTunnel.ps1     # PowerShell application implementation
├── Build-EXE.bat         # Windows build helper
├── Run.bat               # Development launch helper
├── package.json          # Project metadata, scripts, and build config
├── package-lock.json     # Locked npm dependency versions
└── ...                   # Vite, Tailwind, icons, and other configuration/assets
```

## Disclaimer

Network Tunnel is provided as-is, without warranties of any kind. You are responsible for the tools you configure and how you use the application.

## Project credit

AI vibe-coded for the owner's needs.

## Contributors

**Project Owner**
- **ME** – Project owner, vision, ideas and final decisions.

**AI Contributors**
- **ChatGPT (OpenAI)**
- **Claude (Anthropic)**
- **Gemini (Google)**
- **Kimi (Moonshot AI)**

All AI contributors helped with the development, coding, ideas, improvements and troubleshooting of Network Tunnel.

**Built by Blu-55, with the help of AI.**
