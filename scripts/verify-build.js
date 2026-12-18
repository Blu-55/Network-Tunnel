// Runs automatically after "npm run dist". Confirms the bundled GreenTunnel really made it into the
// build and that it starts on the app's own built-in Node (the same way Network Tunnel launches it).
const fs = require('fs')
const path = require('path')
const net = require('net')
const { spawnSync, spawn } = require('child_process')

const release = path.join(__dirname, '..', 'release')
const dirs = fs.existsSync(release)
  ? fs.readdirSync(release).filter(d => d.endsWith('-unpacked')).map(d => path.join(release, d))
  : []
if (!dirs.length) { console.error('[verify] No *-unpacked build folder found in release/.'); process.exit(1) }

const want = require('../package.json').dependencies['green-tunnel']
let bad = false
const runnable = []
for (const dir of dirs) {
  const gt = path.join(dir, 'resources', 'app.asar.unpacked', 'node_modules', 'green-tunnel', 'dist', 'main.js')
  if (!fs.existsSync(gt)) { console.error('[verify] FAIL: bundled GreenTunnel missing in ' + dir); bad = true; continue }
  console.log('[verify] OK: GreenTunnel is bundled (' + path.relative(release, gt) + ')')
  const gtPkg = JSON.parse(fs.readFileSync(path.join(path.dirname(gt), '..', 'package.json'), 'utf8'))
  if (gtPkg.version !== want) { console.error('[verify] FAIL: expected GreenTunnel ' + want + ', found ' + gtPkg.version); bad = true; continue }
  console.log('[verify] OK: GreenTunnel ' + want + ' package is complete')

  // ByeDPI and GoodbyeDPI must be inside the build too (GoodbyeDPI needs its WinDivert driver files next to it)
  const tools = path.join(dir, 'resources', 'tools')
  const need = ['byedpi/ciadpi.exe', 'goodbyedpi/goodbyedpi.exe', 'goodbyedpi/WinDivert.dll', 'goodbyedpi/WinDivert64.sys']
  const missing = need.filter(f => !fs.existsSync(path.join(tools, f)))
  if (missing.length) { console.error('[verify] FAIL: missing bundled tool files: ' + missing.join(', ')); bad = true }
  else console.log('[verify] OK: ByeDPI and GoodbyeDPI are bundled')
  if (process.platform === 'win32' && !missing.length) {
    const b = spawnSync(path.join(tools, 'byedpi', 'ciadpi.exe'), ['--version'], { encoding: 'utf8', timeout: 15000 })
    if (b.status === 0 && /\d/.test(b.stdout || '')) console.log('[verify] OK: ByeDPI ' + b.stdout.trim() + ' starts')
    else { console.error('[verify] FAIL: ciadpi.exe did not start (antivirus may have removed it)'); bad = true }
  }

  const exe = path.join(dir, process.platform === 'win32' ? 'Network Tunnel.exe' : 'network-tunnel')
  if (!fs.existsSync(exe)) { console.log('[verify] (skipping the run test: built for another OS)'); continue }
  const r = spawnSync(exe, [gt, '--version'], { env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' }, encoding: 'utf8', timeout: 30000 })
  const out = ((r.stdout || '') + (r.stderr || '')).trim()
  if (r.status === 0 && out.includes(want)) console.log('[verify] OK: bundled GreenTunnel ' + out + ' runs on the built-in Node')
  else { console.error('[verify] FAIL: bundled GreenTunnel did not start.\n' + out + (r.error ? '\n' + r.error.message : '')); bad = true; continue }
  runnable.push({ exe, gt })
}

// Real traffic test: start the bundled GreenTunnel and pass bytes through it to a local echo server.
function proxyTest({ exe, gt }) {
  return new Promise(resolve => {
    const PORT = 18000 + Math.floor(Math.random() * 1000)
    const echo = net.createServer(c => c.pipe(c)).listen(0, '127.0.0.1')
    const child = spawn(exe, [gt, '--no-system-proxy', '--port', String(PORT)], { env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' }, stdio: 'ignore' })
    const finish = (ok, msg) => { try { child.kill() } catch {} ; if (echo.listening) echo.close(); console[ok ? 'log' : 'error']('[verify] ' + (ok ? 'OK' : 'FAIL') + ': ' + msg); resolve(ok) }
    const connect = (host, port, onReply) => {
      const s = net.connect(PORT, '127.0.0.1', () => s.write('CONNECT ' + host + ':' + port + ' HTTP/1.1\r\nHost: ' + host + ':' + port + '\r\n\r\n'))
      s.once('data', d => onReply(s, d.toString().split('\r\n')[0]))
      s.on('error', () => {})
      return s
    }
    // wait (up to 20 s) until GreenTunnel is listening; a first start can be slow while antivirus scans it
    const ready = n => new Promise(res => {
      const s = net.connect(PORT, '127.0.0.1')
      s.on('connect', () => { s.destroy(); res(true) })
      s.on('error', () => (n > 0 ? setTimeout(() => ready(n - 1).then(res), 500) : res(false)))
    })
    echo.once('listening', () => ready(40).then(up => {
      if (!up) return finish(false, 'bundled GreenTunnel did not start listening within 20 s')
      const t = setTimeout(() => finish(false, 'bundled GreenTunnel did not answer within 12 s'), 12000)
      connect('127.0.0.1', echo.address().port, (s, line) => {
        if (!line.includes('200')) { clearTimeout(t); return finish(false, 'GreenTunnel refused a local connection: ' + line) }
        const want = Buffer.alloc(600, 9); let got = Buffer.alloc(0)
        s.on('data', d => { got = Buffer.concat([got, d]); if (got.length >= want.length) {
          s.destroy()
          if (!got.equals(want)) { clearTimeout(t); return finish(false, 'data passed through GreenTunnel was changed') }
          clearTimeout(t)
          finish(true, 'GreenTunnel forwards proxied traffic correctly')
        } })
        s.write(want)
      })
    }))
  })
}

;(async () => {
  for (const r of runnable) if (!(await proxyTest(r))) bad = true
  process.exit(bad ? 1 : 0)
})()
