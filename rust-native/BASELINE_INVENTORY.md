# Network Tunnel 2.0.1 packaged baseline

`package.json` selects `main.js` and packages the Vite renderer (`src/App.jsx`,
`src/index.css`), `preload.js`, `resources/engine.ps1`, the ICO, notices, and
the tool resources. `main.js:27–53` starts `engine.ps1`; `preload.js:2–6`
exposes only the renderer bridge. The old in-script WinForms UI is not the
renderer under comparison. The packaged Electron build was launched from
`release/NetworkTunnel Protable 2.0.1/Network Tunnel.exe`. The Vite production
renderer was rebuilt to a temporary output directory.

## Surface and controls

- Frameless `675×550` window, also its minimum size. Title bar: 17px swirl,
  app title, minimize, maximize/restore, close (red hover). Sidebar: 68px,
  Home, Apps, Settings, About; activity mark at bottom. Main hero: 56px
  swirl, title, tagline, status dot and About shortcut. Footer is a ready/off
  indicator. Fixed dark green theme, translucent bordered cards, dotted
  map and waves, Segoe UI, hover/focus/disabled styles, and reduced-motion
  setting (`src/App.jsx:6–72,144–231`, `src/index.css`).
- Home: left power card with circular toggle and separate pill toggle, busy
  lockout, connected glow, status, shield glyph and clipped status detail with
  tooltip. Right cards: Whole PC explanation or Add Apps, What to Tunnel,
  Tool, and Start Command. Control edits are disabled while connected.
- Settings: two columns, including the same scope/tool/command controls plus
  Proxy Address on the left; right side has five clickable checkbox cards.
  Start Command and Proxy Address are single-line, committed on blur; Enter
  blurs. Labels, helper text, and tooltip strings are in `App.jsx:119–129,194–206`.
- Apps: shared Add Apps card with horizontal executable-icon strip, plus
  button and `.exe` drop target; picker allows one `.exe`. Clicking an icon
  selects Apps; running-app selector refreshes on focus. List scrolls with
  truncated labels, path tooltip, remove icon, empty-state hint, and a
  restart-open-apps checkbox. Invalid paths and duplicate apps are rejected
  by the engine. Non-Chromium apps use a confirmation (`App.jsx:90–142`;
  `main.js:97–101`; `engine.ps1:490–510,999–1006`).
- About: app version, bundled versions, GitHub link opened by the system
  browser, explanation and attribution (`App.jsx:209–225`; `main.js:94–96`).
- Dialog: modal dim layer, swirl/title, scrollable body, OK or Yes/No[/Cancel]
  left-to-right; first action focused, Escape selects the last action.
  Tray toggle/quit during a prompt brings it forward (`App.jsx:46–58`;
  `main.js:14–18,44–45,89`). Before state arrives the renderer displays
  “Starting…” with a close control.
- Window and desktop: hidden until ready, resize scales UI by the smaller
  axis ratio (minimum 1); save normal bounds/maximized state on close or
  after ~400 ms without movement. Reject unreachable coordinates. Tray
  double-click restores/focuses; no single-click action is registered.
  Context menu: Turn ON/OFF, Open app, Exit; tooltip “Network Tunnel -
  ON/OFF.” Close and minimize can hide window; Exit asks engine to clean up.
  Second launch focuses existing window; elevated `--auto-on` retries lock
  for ~5 seconds. `--tray` suppresses initial show (`main.js:7–25,56–102`).

## Presets, persisted state, and engine

| Preset | Command | Proxy |
|---|---|---|
| GreenTunnel (proxy) | `green-tunnel` | `127.0.0.1:8000` |
| ByeDPI (SOCKS proxy) | `ciadpi.exe -i 127.0.0.1 -p 1080 --split 1 --disorder 3+s --mod-http=h,d --auto=torst --tlsrec 1+s` | `socks=127.0.0.1:1080` |
| GoodbyeDPI (whole PC, no proxy) | `goodbyedpi.exe -5 --dns-addr 1.1.1.1 --dns-port 53` | empty |
| GoodbyeDPI mode 2 (whole PC) | `goodbyedpi.exe -6 --dns-addr 1.1.1.1 --dns-port 53` | empty |
| Other proxy tool (I start it) | empty | `127.0.0.1:8085` |

`engine.ps1:111–148,514–524,755–925,1007–end` are the source for defaults,
validation and persistence. Settings are `Preset`, `Cmd`, `Proxy`, `Mode`,
`RestartOpen`, `AutoConnect`, `MinTray`, `ExitTray`, `Apps` (name/path/label/
AUMID). Default: first preset, `whole`, restart false, minimize true, exit
false; auto-connect derives from the Startup shortcut when missing. Start
with Windows is the shortcut, not a separate connectivity preference.

- Tool resolution: bundled alias resolution, pinned tools, inherited
  application/profile context, backend stdout/stderr tail, loopback port
  readiness wait up to 40 seconds and early-exit handling, packet-backend
  liveness, periodic health checks with miss threshold, and an informational
  connectivity probe. External tools are user-managed. The packaged original
  invokes GreenTunnel via embedded Electron Node and configures local host,
  port, and no-system-proxy (`engine.ps1:611–752,755–925`; `main.js:27–37`).
- Whole PC: baseline proxy snapshot, set/refresh WinINet only after readiness,
  restore on stop/crash handling and repair stale local proxy at startup.
  Legacy logic is less conservative than the rewrite in several failure
  cases; its shell implementation is not the target for parity
  (`engine.ps1:155–229,377–405,744–955`).
- Selected apps: require proxy and app list, no GoodbyeDPI; filter by executable
  identity, ignore Chromium helpers, inject HTTP/SOCKS5 switch, watch/restart
  new apps; optionally restart existing apps. On disconnect prompt Yes/No/
  Cancel; warn if left open. Graceful close precedes forced close. Packaged
  apps use AUMID activation when identified. Unsupported/non-Chromium app
  warnings, log tails, reopen hints and restart cap are in `engine.ps1:
  230–512,708–955,999–end`.
- Elevation: GoodbyeDPI triggers `runas`, re-launches with auto-on and shuts
  down old instance; cancellation/failure returns to Off. Startup shortcut
  targets the portable outer executable where applicable (`engine.ps1:
  591–609,755–925,992–998`; `main.js:7–11,37`).
- Release: Electron builder x64 portable and one-click per-user NSIS, Start
  Menu/Desktop shortcuts by default. Resources: GreenTunnel 3.0.5, ByeDPI
  0.17.3, GoodbyeDPI 0.2.2 with WinDivert DLL/driver, tool licenses and notices.
  `scripts/fetch-tools.js` sets downloads/extraction/pins; `scripts/verify-build.js`
  checks packaged artifacts and the legacy proxy (`package.json:12–82`).
