import React, { useState, useEffect } from 'react'
import { createRoot } from 'react-dom/client'
import { Home, LayoutGrid, Settings, Info, Activity, Minus, Square, X, Power, ShieldCheck, ShieldOff, Zap, Filter, Check, Rocket, Minimize2, LogOut, RefreshCw, Wrench, Terminal, Globe, Shield, ChevronDown, Plus, MessageCircle, Gamepad2, CheckCircle2, AppWindow, Monitor, Github, ExternalLink } from 'lucide-react'
import './index.css'

const Swirl = ({ size }) => (
  <svg width={size} height={size} viewBox="0 0 48 48" fill="none" stroke="#2EE886" strokeWidth="6.5" strokeLinecap="round">
    {[0, 120, 240].map(a => <path key={a} d="M24 5C35 5 43 13 43 23C40 16 32 13 25 16" transform={`rotate(${a} 24 24)`} />)}
  </svg>
)

const Backdrop = () => (
  <div className="absolute inset-0 pointer-events-none" style={{ background: 'radial-gradient(circle at 25% 40%,rgba(46,232,134,.13),transparent 45%),radial-gradient(circle at 90% 5%,rgba(46,232,134,.10),transparent 40%)' }}>
    <svg className="absolute top-8 right-0" width="440" height="110" opacity=".3">
      <defs><pattern id="d" width="5" height="5" patternUnits="userSpaceOnUse"><circle cx="1.5" cy="1.5" r="1" fill="#2EE886" /></pattern></defs>
      <path fill="url(#d)" d="M20 25L70 8L130 18L110 45L85 50L75 70L55 45ZM95 70L125 78L115 108L100 100ZM190 20L230 8L250 30L215 42ZM200 48L245 45L255 70L230 105L210 75ZM250 12L340 5L420 25L390 55L350 50L330 75L300 45L260 40ZM370 75L415 72L420 98L380 100Z" />
    </svg>
    <svg className="absolute bottom-0 left-0" width="100%" height="120" viewBox="0 0 675 120" preserveAspectRatio="none" fill="none">
      {[0, 7, 14, 21, 28].map(o => <path key={o} d={`M0 ${50 + o}C140 ${5 + o * 2} 230 ${115 - o} 380 ${75 + o}S580 ${10 + o * 2} 675 ${35 + o}`} stroke="#2EE886" strokeOpacity={.35 - o / 100} />)}
    </svg>
  </div>
)

const InfoBtn = ({ tip }) => <button title={tip} aria-label={tip} className="text-muted hover:text-accent"><Info size={14} /></button>

const Panel = ({ icon: Icon, title, tip, children }) => (
  <section className="card h-full px-3 py-2 flex flex-col justify-center">
    <div className="flex items-center gap-3 mb-2">
      <Icon size={18} className="text-accent" />
      <h2 className="flex-1 text-[12px] font-semibold">{title}</h2>
      <InfoBtn tip={tip} />
    </div>
    {children}
  </section>
)

// a settings box with a themed tick
const Option = ({ icon: Icon, title, sub, checked, onChange }) => (
  <button role="checkbox" aria-checked={checked} onClick={() => onChange(!checked)} className={`card w-full h-full min-h-[46px] flex items-center gap-3 px-3 py-1.5 text-left hover:!border-accent/50 ${checked ? '!border-accent/40' : ''}`}>
    <Icon size={18} className="shrink-0 text-accent" />
    <span className="flex-1 min-w-0"><b className="block text-[11px] font-semibold">{title}</b><span className="block text-[10px] text-muted leading-tight">{sub}</span></span>
    <span className={`shrink-0 w-[18px] h-[18px] rounded-md border grid place-items-center ${checked ? 'bg-accent border-accent shadow-[0_0_8px_rgba(46,232,134,.45)]' : 'bg-black/30 border-white/25'}`}>{checked && <Check size={13} strokeWidth={3.5} className="text-[#07120D]" />}</span>
  </button>
)

// popup in the app theme (replaces the plain Windows message box)
const Dialog = ({ ask, onAnswer }) => {
  const buttons = ask.buttons === 'YesNoCancel' ? ['Yes', 'No', 'Cancel'] : ask.buttons === 'YesNo' ? ['Yes', 'No'] : ['OK']
  return (
    <div className="nodrag fixed inset-0 z-50 grid place-items-center bg-black/60 p-6" onKeyDown={e => e.key === 'Escape' && onAnswer(buttons[buttons.length - 1])}>
      <div role="alertdialog" aria-label="Network Tunnel" className="w-full max-w-[400px] max-h-full flex flex-col rounded-xl border border-accent/30 bg-[#0b1f16] p-4 shadow-[0_0_30px_rgba(46,232,134,.2)]">
        <div className="flex items-center gap-2 mb-3"><Swirl size={20} /><h2 className="text-[13px] font-semibold">Network Tunnel</h2></div>
        <p className="min-h-0 overflow-y-auto whitespace-pre-line break-words text-[12px] leading-relaxed text-white/85">{ask.message}</p>
        <div className="flex justify-end gap-2 mt-4">
          {buttons.map((b, i) => <button key={b} autoFocus={i === 0} onClick={() => onAnswer(b)} className={`min-w-[76px] h-8 px-4 rounded-full border text-[12px] font-semibold ${i === 0 ? 'bg-accent border-accent text-[#07120D] hover:bg-accent/85' : 'border-white/20 hover:border-accent hover:bg-accent/15'}`}>{b}</button>)}
        </div>
      </div>
    </div>
  )
}

const field = 'w-full h-[26px] rounded-md bg-black/30 border border-white/15 text-[11px] hover:border-accent/50'

const Select = ({ icon: Icon, value, onChange, options, disabled }) => (
  <label className="relative block">
    <Icon size={13} className="absolute left-3 top-1.5 text-muted pointer-events-none" />
    <select disabled={disabled} value={value} onChange={e => onChange(e.target.value)} className={field + ' appearance-none pl-10 disabled:opacity-50'}>
      {options.map(o => <option key={o} className="bg-[#0b1f16]">{o}</option>)}
    </select>
    <ChevronDown size={13} className="absolute right-3 top-1.5 text-muted pointer-events-none" />
  </label>
)

function App() {
  const [st, setSt] = useState(null)
  const [busy, setBusy] = useState(false)
  const [running, setRunning] = useState([])
  const [icons, setIcons] = useState({})
  const [tab, setTab] = useState('Home')
  const [ask, setAsk] = useState(null)
  useEffect(() => {
    const off = window.api.on(m => {
      if (m.type === 'state') { setSt(m); setBusy(false) }
      if (m.type === 'running') setRunning(m.list)
      if (m.type === 'ask') setAsk(m)
    })
    window.api.ready()
    return off
  }, [])
  useEffect(() => {
    st?.apps.forEach(a => window.api.icon(a.path).then(i => setIcons(o => ({ ...o, [a.path]: i }))))
  }, [st?.apps.map(a => a.path).join('|')])
  const dialog = ask && <Dialog ask={ask} onAnswer={a => { setAsk(null); window.api.answer(a) }} />
  if (!st) return <div className="drag h-screen grid place-items-center text-muted text-sm">Starting…<button onClick={() => window.api.win('close')} className="nodrag absolute top-2 right-3"><X size={16} /></button>{dialog}</div>
  const { on, apps } = st
  const send = (cmd, value) => window.api.send({ cmd, value })
  const toggle = () => { if (!busy) { setBusy(true); send('toggle') } }
  const add = async () => { const p = await window.api.pick(); if (p) send('add', [p]) }
  const drop = e => { e.preventDefault(); send('add', [...e.dataTransfer.files].map(window.api.pathOf)) }
  const glow = on ? '0 0 22px rgba(46,232,134,.55), inset 0 0 18px rgba(46,232,134,.3)' : 'none'
  const ring = on ? 'border-accent text-white' : 'border-gray-500 text-gray-400'
  const show = (...t) => t.includes(tab)

  const addApps = (
    <div onDragOver={e => e.preventDefault()} onDrop={drop}>
      <Panel icon={LayoutGrid} title="Add Apps" tip="Pick which programs use the tunnel. You can also drop .exe files here.">
        {tab === 'Apps' && <p className="text-[10px] text-muted -mt-2 mb-2 pl-[30px]">Choose the apps that should use the tunnel</p>}
        <div className="flex gap-3 overflow-x-auto pl-1 py-0.5">
          {apps.map(a => (
            <button key={a.path} title={a.label} onClick={() => setTab('Apps')} className="card shrink-0 w-11 h-10 grid place-items-center hover:border-accent">
              {icons[a.path] ? <img src={icons[a.path]} alt={a.label} className="w-6 h-6" /> : <AppWindow size={21} />}
            </button>
          ))}
          <button title="Add an app" aria-label="Add an app" onClick={add} className="shrink-0 w-11 h-10 rounded-xl border border-dashed border-white/25 grid place-items-center text-muted hover:border-accent hover:text-accent"><Plus size={18} /></button>
        </div>
      </Panel>
    </div>
  )
  const text = (name, value, label) => <input key={value} defaultValue={value} disabled={on} onBlur={e => e.target.value !== value && send(name, e.target.value)} onKeyDown={e => e.key === 'Enter' && e.target.blur()} spellCheck={false} aria-label={label} className={field + ' px-3 disabled:opacity-50'} />
  const scopes = ['Whole PC', 'Only the apps I choose']
  const settings = <>
    <Panel icon={Filter} title="What to Tunnel" tip="The whole PC, or only your chosen apps">
      <Select icon={Globe} disabled={on} value={scopes[st.mode]} onChange={v => send('mode', scopes.indexOf(v))} options={scopes} />
    </Panel>
    <Panel icon={Wrench} title="Tool" tip="The program that creates the tunnel">
      <Select icon={Shield} disabled={on} value={st.preset} onChange={v => send('preset', v)} options={st.presets} />
    </Panel>
    <Panel icon={Terminal} title="Start Command" tip="Command that starts the tool">{text('command', st.cmd, 'Start command')}</Panel>
  </>
  const restartOption = <Option icon={RefreshCw} title="Restart apps on connect" sub="Also restart chosen apps that are already open" checked={st.restart} onChange={v => send('restart', v)} />
  const appsPage = <div className="flex flex-col gap-2 flex-1 min-h-0 mb-1">
    {addApps}
    <select value="" onFocus={() => send('running')} onChange={e => send('add', [e.target.value])} aria-label="Add a running app" className={field + ' px-3'}>
      <option value="" className="bg-[#0b1f16]">Add an app that is open now…</option>
      {running.map(r => <option key={r.path} value={r.path} className="bg-[#0b1f16]">{r.label}</option>)}
    </select>
    <ul className="card flex-1 min-h-[90px] overflow-y-auto p-2 text-[12px]">
      {apps.length === 0 && <li className="text-muted p-2">No apps yet. Press + or drop an .exe file above.</li>}
      {apps.map((a, i) => <li key={a.path} className="flex items-center gap-2 p-1.5"><span className="flex-1 truncate" title={a.path}>{a.label}</span><button onClick={() => send('remove', i)} aria-label={'Remove ' + a.label} className="text-muted hover:text-red-400"><X size={14} /></button></li>)}
    </ul>
    <div className="shrink-0">{restartOption}</div>
  </div>

  return (
    <div className="relative h-screen flex flex-col">
      <Backdrop />
      {dialog}
      <header className="drag relative h-9 shrink-0 flex items-center gap-2 pl-4 border-b border-white/10 text-[11px]">
        <Swirl size={17} /><span className="flex-1">Network Tunnel</span>
        {[['min', Minus, 'Minimize'], ['max', Square, 'Maximize'], ['close', X, 'Close']].map(([a, I, l]) => (
          <button key={a} aria-label={l} onClick={() => window.api.win(a)} className={`nodrag h-9 w-10 grid place-items-center ${a === 'close' ? 'hover:bg-red-600' : 'hover:bg-white/10'}`}><I size={a === 'max' ? 11 : 14} /></button>
        ))}
      </header>
      <div className="relative flex flex-1 min-h-0">
        <nav className="w-[68px] shrink-0 flex flex-col items-center gap-2 pt-3 pb-4 border-r border-white/10 bg-black/20">
          {[['Home', Home], ['Apps', LayoutGrid], ['Settings', Settings], ['About', Info]].map(([n, I]) => (
            <button key={n} onClick={() => setTab(n)} className={`w-[56px] py-2.5 rounded-xl flex flex-col items-center gap-1.5 text-[10px] ${tab === n ? 'text-accent bg-accent/15' : 'text-muted hover:text-white hover:bg-white/5'}`}><I size={19} />{n}</button>
          ))}
          <Activity size={22} className={`mt-auto ${on ? 'text-accent' : 'text-gray-500'}`} />
        </nav>
        <main className="flex-1 min-w-0 px-5 pt-3 pb-2 flex flex-col overflow-y-auto">
          <div className="flex items-center gap-4 mb-3 pl-1">
            <Swirl size={56} />
            <div className="flex-1"><h1 className="text-2xl font-bold leading-tight">Network Tunnel</h1><p className="text-[12px] text-muted">Bypass blocked apps and sites</p></div>
            <span role="status" className={`card !rounded-full flex items-center gap-2 px-3 py-1 text-[11px] ${on ? '!border-accent/50' : ''}`}><i className={`w-2 h-2 rounded-full ${on ? 'bg-accent' : 'bg-gray-500'}`} />{on ? 'Connected' : 'Disconnected'}</span>
            <button aria-label="About" onClick={() => setTab('About')} className="card !rounded-full w-7 h-7 grid place-items-center hover:!border-accent"><Info size={14} /></button>
          </div>

          {show('Home') && (
            <div className="grid grid-cols-[minmax(248px,2fr)_3fr] gap-3 flex-1 min-h-[360px] mb-1">
              <div className="flex flex-col">
                <section className="card flex-1 flex flex-col items-center justify-center py-3" style={{ boxShadow: on ? 'inset 0 0 40px rgba(46,232,134,.08)' : 'none' }}>
                  <button aria-label={on ? 'Turn off' : 'Turn on'} aria-pressed={on} disabled={busy} onClick={toggle} className={`w-[118px] h-[118px] rounded-full border p-2 hover:scale-105 transition-transform ${on ? 'border-accent/40' : 'border-gray-600'}`} style={{ boxShadow: glow }}>
                    <span className={`w-full h-full rounded-full border-[3px] grid place-items-center ${ring}`} style={{ boxShadow: glow }}><Power size={40} /></span>
                  </button>
                  <strong className="mt-3 text-[16px]">{busy ? 'Working…' : on ? 'Connected' : 'Disconnected'}</strong>
                  <p className="flex items-center gap-1.5 text-[11px] text-muted mt-1">{on ? <ShieldCheck size={15} className="text-accent" /> : <ShieldOff size={15} />}<span className="max-w-[200px] truncate" title={st.sub}>{st.sub}</span></p>
                  <button disabled={busy} onClick={toggle} className={`mt-3 w-[190px] h-9 rounded-full border-2 flex items-center justify-center gap-3 text-[12px] font-semibold hover:bg-accent/15 ${ring}`} style={{ boxShadow: on ? '0 0 14px rgba(46,232,134,.45)' : 'none' }}>
                    {on ? <Square size={11} className="fill-accent text-accent" /> : <Power size={13} />}{on ? 'Turn Off' : 'Turn On'}
                  </button>
                </section>
              </div>
              <div className="grid grid-rows-4 gap-2.5 min-w-0">
                {st.mode === 1 ? addApps : (
                  <Panel icon={Monitor} title="Whole PC" tip="All apps that follow Windows network settings">
                    <p className="text-[11px] text-muted h-10 flex items-center pl-[30px]">Everything on this PC uses the tunnel. No apps to pick.</p>
                  </Panel>
                )}
                {settings}
              </div>
            </div>
          )}
          {show('Apps') && appsPage}
          {show('Settings') && (
            <div className="grid grid-cols-2 gap-3 flex-1 min-h-[360px] mb-1">
              <div className="grid grid-rows-4 gap-2 min-w-0">
                {settings}
                <Panel icon={Globe} title="Proxy Address" tip="Where the tool listens">{text('proxy', st.proxy, 'Proxy address')}</Panel>
              </div>
              <div className="grid grid-rows-5 gap-2 min-w-0">
                <Option icon={Zap} title="Start with Windows" sub="Open in the tray when I sign in" checked={st.auto} onChange={v => send('auto', v)} />
                <Option icon={Rocket} title="Auto connect on startup" sub="Turn the tunnel on when the app opens" checked={st.autoConnect} onChange={v => send('autoconnect', v)} />
                <Option icon={Minimize2} title="Minimize to tray" sub="Hide from the taskbar when minimized" checked={st.minTray} onChange={v => send('mintray', v)} />
                <Option icon={LogOut} title="Exit to tray" sub="The close button keeps the app running" checked={st.exitTray} onChange={v => send('exittray', v)} />
                {restartOption}
              </div>
            </div>
          )}
          {show('About') && (
            <section className="card p-4 text-[12px] text-muted leading-relaxed space-y-3">
              <h2 className="text-[13px] font-semibold text-white">Network Tunnel <span className="text-accent">version {__APP_VERSION__}</span></h2>
              <p className="text-[11px]">Built-in tools: GreenTunnel {__GT_VERSION__}, ByeDPI 0.17.3, GoodbyeDPI 0.2.2.</p>
              <a
                href="https://github.com/Blu-55/Network-Tunnel"
                onClick={e => { e.preventDefault(); window.api.openGithub() }}
                className="flex items-center gap-2 text-accent hover:text-white"
                style={{ textDecoration: 'underline', textUnderlineOffset: '4px' }}
                aria-label="Open Network Tunnel GitHub repository in the default browser"
              >
                <Github size={14} /> View source on GitHub <ExternalLink size={12} />
              </a>
              <h2 className="text-[13px] font-semibold text-white">How it works</h2>
              <p>Network Tunnel runs a tunnel tool that helps you reach blocked apps and sites. GreenTunnel, ByeDPI and GoodbyeDPI are built in, so there is nothing else to install.</p>
              <p>Choose the whole PC or only certain apps, then press Turn On. Press Turn Off to go back to your normal internet.</p>
              <p className="text-accent">Made for the owner’s needs with AI assistance.</p>
            </section>
          )}
          <div className="mt-auto self-end flex items-center gap-2 text-[11px] text-accent">
            <CheckCircle2 size={14} />{on ? 'Ready to tunnel!' : <span className="text-muted">Tunnel is off</span>}
          </div>
        </main>
      </div>
    </div>
  )
}
createRoot(document.getElementById('root')).render(<App />)
