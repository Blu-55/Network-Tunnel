const { app, BrowserWindow, ipcMain, dialog, Tray, Menu, screen, shell } = require('electron')
const { spawn } = require('child_process')
const path = require('path')
const readline = require('readline')
const fs = require('fs')

const autoOn = process.argv.includes('--auto-on'), inTray = process.argv.includes('--tray')
let locked = app.requestSingleInstanceLock()
// after an administrator restart the previous copy needs a moment to exit
for (let i = 0; !locked && autoOn && i < 25; i++) { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200); locked = app.requestSingleInstanceLock() }
if (!locked) app.exit()

let win, tray, engine, state, done = false, asking = false
const show = () => { win.show(); if (win.isMinimized()) win.restore(); win.focus() }
const write = line => engine && engine.stdin.writable && engine.stdin.write(line + '\n')
// while a popup is open, just bring it forward instead of queueing another exit or on/off
const send = m => (asking && (m.cmd === 'quit' || m.cmd === 'toggle') ? show() : write(JSON.stringify(m)))
const quit = () => (engine && !done ? send({ cmd: 'quit' }) : app.exit())

function menu() {
  tray.setToolTip('Network Tunnel - ' + (state?.on ? 'ON' : 'OFF'))
  tray.setContextMenu(Menu.buildFromTemplate([
    { label: state?.on ? 'Turn OFF' : 'Turn ON', click: () => send({ cmd: 'toggle' }) },
    { label: 'Open app', click: show }, { type: 'separator' }, { label: 'Exit', click: quit }]))
}

function start() {
  const enginePath = app.isPackaged ? path.join(process.resourcesPath, 'engine.ps1') : path.join(__dirname, 'engine.ps1')
  const args = ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', enginePath]
  if (autoOn) args.push('-AutoOn')
  // GreenTunnel 3 is bundled with the app and runs on the app's built-in Node 24 runtime.
  const gt = app.isPackaged
    ? path.join(process.resourcesPath, 'app.asar.unpacked', 'node_modules', 'green-tunnel', 'dist', 'main.js')
    : path.join(__dirname, 'node_modules', 'green-tunnel', 'dist', 'main.js')
  // ByeDPI and GoodbyeDPI are bundled too (resources/tools)
  const tools = app.isPackaged ? path.join(process.resourcesPath, 'tools') : path.join(__dirname, 'vendor', 'tools')
  engine = spawn('powershell.exe', args, { windowsHide: true, env: { ...process.env, NT_EXE: process.env.PORTABLE_EXECUTABLE_FILE || process.execPath, NT_DIR: app.isPackaged ? '' : __dirname, NT_NODE: process.execPath, NT_GT: fs.existsSync(gt) ? gt : '', NT_TOOLS: fs.existsSync(tools) ? tools : '' } })
  let errors = ''
  engine.stderr.on('data', d => { errors = (errors + d).slice(-1500) })
  engine.on('error', e => { errors = e.message })
  readline.createInterface({ input: engine.stdout }).on('line', line => {
    if (!line.startsWith('@@')) return
    const m = JSON.parse(line.slice(2))
    if (m.type === 'ask') { asking = true; show() } // the window draws the popup in the app theme
    if (m.type === 'fatal') { dialog.showErrorBox('Network Tunnel', m.message); done = true; return app.exit() }
    if (m.type === 'state') { state = m; menu() }
    win.webContents.send('engine', m)
  })
  engine.on('close', code => {
    done = true
    if (code) dialog.showErrorBox('Network Tunnel stopped', errors || 'Exit code ' + code)
    app.exit()
  })
}

const W = 675, H = 550
const sizeFile = () => path.join(app.getPath('userData'), 'window.json')

function savedBounds() {
  try {
    const b = JSON.parse(fs.readFileSync(sizeFile(), 'utf8'))
    // ignore the old position if that screen is no longer there
    const a = screen.getDisplayMatching(b).workArea
    if (b.x + b.width < a.x + 50 || b.x > a.x + a.width - 50 || b.y < a.y - 10 || b.y > a.y + a.height - 50) { delete b.x; delete b.y }
    return b
  } catch { return {} }
}
const saveBounds = () => { try { fs.writeFileSync(sizeFile(), JSON.stringify({ ...win.getNormalBounds(), maximized: win.isMaximized() })) } catch {} }
// grow text and controls together with the window
const rescale = () => { const [w, h] = win.getContentSize(); win.webContents.setZoomFactor(Math.max(1, Math.min(w / W, h / H))) }

app.whenReady().then(() => {
  const { maximized, ...bounds } = savedBounds()
  win = new BrowserWindow({ width: W, height: H, ...bounds, minWidth: W, minHeight: H, frame: false, show: false,
    icon: path.join(__dirname, 'NetworkTunnel.ico'), backgroundColor: '#07120D', webPreferences: { preload: path.join(__dirname, 'preload.js') } })
  win.loadFile('dist/index.html')
  win.once('ready-to-show', () => { if (inTray) return; if (maximized) win.maximize(); win.show() })
  win.webContents.on('did-finish-load', rescale)
  win.on('resize', rescale)
  let timer
  const later = () => { clearTimeout(timer); timer = setTimeout(saveBounds, 400) }
  win.on('resize', later)
  win.on('move', later)
  win.on('close', saveBounds)
  tray = new Tray(path.join(__dirname, 'NetworkTunnel.ico'))
  tray.on('double-click', show); menu()
  win.on('minimize', () => { if (state?.minTray ?? true) win.hide() })
  win.on('close', e => { if (done) return; e.preventDefault(); state?.exitTray ? win.hide() : quit() })
  ipcMain.on('answer', (_, a) => { asking = false; write('R ' + a) })
  app.on('second-instance', show)
  ipcMain.on('ready', () => (engine ? send({ cmd: 'refresh' }) : start()))
  ipcMain.on('cmd', (_, m) => send(m))
  ipcMain.on('win', (_, a) => a === 'min' ? win.minimize() : a === 'max' ? (win.isMaximized() ? win.unmaximize() : win.maximize()) : a === 'close' ? win.close() : null)
  ipcMain.handle('open-github', async () => {
    await shell.openExternal('https://github.com/Blu-55/Network-Tunnel')
  })
  ipcMain.handle('icon', async (_, p) => (await app.getFileIcon(p)).toDataURL())
  ipcMain.handle('pick', async () => {
    const r = await dialog.showOpenDialog(win, { properties: ['openFile'], filters: [{ name: 'Programs', extensions: ['exe'] }] })
    return r.canceled ? null : r.filePaths[0]
  })
})
