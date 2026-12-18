// Downloads the bundled tunnel tools (ByeDPI, GoodbyeDPI) into vendor/tools so they ship inside the app.
// Every download is pinned to an exact version AND an exact SHA-256: if a file is not byte-for-byte
// what is listed here, the build stops. Already-downloaded tools are reused (works offline after the first run).
const fs = require('fs')
const path = require('path')
const crypto = require('crypto')
const AdmZip = require('adm-zip')

const OUT = path.join(__dirname, '..', 'vendor', 'tools')
const sha = buf => crypto.createHash('sha256').update(buf).digest('hex')

const TOOLS = [
  {
    name: 'byedpi', // ciadpi.exe: local SOCKS5 proxy
    version: '0.17.3',
    url: 'https://github.com/hufrea/byedpi/releases/download/v0.17.3/byedpi-17.3-x86_64-w64.zip',
    sha256: '70d2c94147193cb915f9c6eb5144b8d404dacbcfa90bda2383b6b211afafa456',
    pick: { 'ciadpi.exe': 'ciadpi.exe' },
    extra: [{
      url: 'https://raw.githubusercontent.com/hufrea/byedpi/v0.17.3/LICENSE',
      sha256: '18c854c6c25dffefe4b522cf1bdf5d15278a25ca785948258bddb94393f575eb', as: 'LICENSE-byedpi.txt'
    }]
  },
  {
    name: 'goodbyedpi', // whole-PC packet tool (needs administrator); 64-bit build only
    version: '0.2.2',
    url: 'https://github.com/ValdikSS/GoodbyeDPI/releases/download/0.2.2/goodbyedpi-0.2.2.zip',
    sha256: '00a2f8b99cd817f8c7fc4c449033015f039d18af213de78cb66bf202277c0628',
    pick: { 'goodbyedpi-0.2.2/x86_64/': '', 'goodbyedpi-0.2.2/licenses/': 'licenses/' }
  }
]

async function get(url, want) {
  const res = await fetch(url, { redirect: 'follow' })
  if (!res.ok) throw new Error('Download failed (' + res.status + '): ' + url)
  const buf = Buffer.from(await res.arrayBuffer())
  const got = sha(buf)
  if (got !== want) throw new Error('Checksum mismatch for ' + url + '\n  expected ' + want + '\n  got      ' + got + '\nThe file is not the one this build was written for, so it was NOT used.')
  return buf
}

;(async () => {
  for (const t of TOOLS) {
    const dir = path.join(OUT, t.name)
    const marker = path.join(dir, '.installed')
    const stamp = t.version + ':' + t.sha256 + ':' + (t.extra || []).map(e => e.sha256).join(',')
    if (fs.existsSync(marker) && fs.readFileSync(marker, 'utf8') === stamp) { console.log('[tools] ' + t.name + ' ' + t.version + ' ready'); continue }

    console.log('[tools] downloading ' + t.name + ' ' + t.version + ' ...')
    const zip = new AdmZip(await get(t.url, t.sha256))
    fs.rmSync(dir, { recursive: true, force: true })
    fs.mkdirSync(dir, { recursive: true })
    for (const e of zip.getEntries()) {
      if (e.isDirectory) continue
      for (const [from, to] of Object.entries(t.pick)) {
        if (e.entryName === from || (from.endsWith('/') && e.entryName.startsWith(from))) {
          const rel = from.endsWith('/') ? to + e.entryName.slice(from.length) : to
          const dest = path.join(dir, rel)
          fs.mkdirSync(path.dirname(dest), { recursive: true })
          fs.writeFileSync(dest, e.getData())
        }
      }
    }
    for (const x of t.extra || []) fs.writeFileSync(path.join(dir, x.as), await get(x.url, x.sha256))
    fs.writeFileSync(marker, stamp)
    console.log('[tools] ' + t.name + ' ' + t.version + ' verified and installed')
  }
})().catch(e => { console.error('[tools] ERROR: ' + e.message); process.exit(1) })
