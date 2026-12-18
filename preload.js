const { contextBridge, ipcRenderer, webUtils } = require('electron')
contextBridge.exposeInMainWorld('api', {
  win: a => ipcRenderer.send('win', a), send: m => ipcRenderer.send('cmd', m), ready: () => ipcRenderer.send('ready'), answer: a => ipcRenderer.send('answer', a),
  on: f => { const h = (_, m) => f(m); ipcRenderer.on('engine', h); return () => ipcRenderer.removeListener('engine', h) },
  pick: () => ipcRenderer.invoke('pick'), icon: p => ipcRenderer.invoke('icon', p),
  openGithub: () => ipcRenderer.invoke('open-github'), pathOf: f => webUtils.getPathForFile(f)
})
