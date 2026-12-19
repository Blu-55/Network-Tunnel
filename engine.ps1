param([switch]$AutoOn)
# Generated from NetworkTunnel.ps1: same tunnelling logic, no window. The Electron UI talks to it.
function Write-Log([string]$m) {
    try {
        $d = Join-Path $env:APPDATA "NetworkTunnel"
        New-Item -ItemType Directory -Path $d -Force | Out-Null
        Add-Content -Path (Join-Path $d "error.log") -Value ("{0}  {1}" -f (Get-Date), $m)
    } catch {}
}
trap { Write-Log ($_ | Out-String); break }


$Cs = @"
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;

// ---------------------------------------------------------------- Windows helpers called from PowerShell
public static class WinInet
{
    [DllImport("wininet.dll", SetLastError = true)]
    public static extern bool InternetSetOption(IntPtr hInternet, int option, IntPtr buffer, int length);

    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr handle);
}

// Starts Microsoft Store (packaged) apps with command line arguments
[ComImport, Guid("2e941141-7f97-4756-ba1d-9decde894a3d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IApplicationActivationManager
{
    [PreserveSig]
    int ActivateApplication([MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
                            [MarshalAs(UnmanagedType.LPWStr)] string arguments,
                            int options, out uint processId);
}

[ComImport, Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C")]
class ApplicationActivationManager { }

public static class AppActivator
{
    public static uint Activate(string aumid, string arguments)
    {
        IApplicationActivationManager m = (IApplicationActivationManager)new ApplicationActivationManager();
        uint pid;
        Marshal.ThrowExceptionForHR(m.ActivateApplication(aumid, arguments, 0, out pid));
        return pid;
    }
}

public static class Bridge
{
    static StreamReader input = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false));
    static StreamWriter output = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false));
    static Task<string> pending;
    public static Queue<string> Waiting = new Queue<string>();
    public static bool Closed;
    public static void Send(string json) { try { output.WriteLine("@@" + json); output.Flush(); } catch { Closed = true; } }
    public static string Read(int ms)
    {
        if (Closed) return null;
        if (pending == null) pending = input.ReadLineAsync();
        if (!pending.Wait(ms)) return null;
        string line = pending.Result; pending = null;
        if (line == null) Closed = true;
        return line;
    }
}
namespace TunnelUi
{
    public class AppRow { public string Path, Label, Name, Aumid; }
    public static class DarkDialog
    {
        static string Esc(string s)
        {
            StringBuilder b = new StringBuilder();
            foreach (char c in s) { if (c == '"' || c == '\\') b.Append('\\').Append(c); else if (c < 32) b.AppendFormat("\\u{0:x4}", (int)c); else b.Append(c); }
            return b.ToString();
        }
        public static string Show(string message, string title, string buttons)
        {
            if (Bridge.Closed) return "No";
            Bridge.Send("{\"type\":\"ask\",\"message\":\"" + Esc(message) + "\",\"buttons\":\"" + buttons + "\"}");
            while (!Bridge.Closed)
            {
                string l = Bridge.Read(100);
                if (l == null) continue;
                if (l.StartsWith("R ")) return l.Substring(2);
                Bridge.Waiting.Enqueue(l);
            }
            return "No";
        }
    }
}
"@
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -TypeDefinition $Cs -Language CSharp

function Send($o) { [Bridge]::Send(($o | ConvertTo-Json -Depth 5 -Compress)) }

$script:Mutex = New-Object System.Threading.Mutex($false, "Local\NetworkTunnelApp")
$got = $false
try { $got = $script:Mutex.WaitOne($(if ($AutoOn) { 5000 } else { 0 })) }
catch [System.Threading.AbandonedMutexException] { $got = $true }
if (-not $got) { Send @{ type = 'fatal'; message = 'The old Network Tunnel is still running. Exit it from its tray icon, then open this one again.' }; exit }

$SelfDir = $PSScriptRoot
$RegPath      = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
$StartupLnk   = Join-Path ([Environment]::GetFolderPath("Startup")) "Network Tunnel.lnk"
$SettingsDir  = Join-Path $env:APPDATA "NetworkTunnel"
$SettingsFile = Join-Path $SettingsDir "settings.json"
$ToolLog      = Join-Path $SettingsDir "tool.log"


$script:TunnelProc = $null
$script:IsOn = $false
$script:Prev = $null
$script:TunnelPort = $null
$script:Mode = 'whole'
$script:ProxyFlag = ''
$script:Busy = $false
$script:Apps = New-Object System.Collections.ArrayList
$script:Running = @()
$script:Restarts = New-Object System.Collections.ArrayList
$script:Ignore = @{}
$script:WaitNote = ''
$script:ToolProxy = ''
$script:ToolDown = 0
$LoopFlagRx    = '--proxy-server=(?:http|socks5)://(?:127\.0\.0\.1|localhost):(\d+)'
$LoopFlagStrip = '\s*--proxy-server=(?:http|socks5)://(?:127\.0\.0\.1|localhost):\d+'

# Cmd   = command that starts the tool (empty = you start it yourself)
# Proxy = local proxy address (empty = tool works at packet level, no proxy needed)
# Admin = needs administrator rights
# ByeDPI does nothing useful without options (and listens on every network card), so by default it is
# started with the options its author recommends, listening on this PC only.
$ByeDpiArgs = '-i 127.0.0.1 -p 1080 --split 1 --disorder 3+s --mod-http=h,d --auto=torst --tlsrec 1+s'
$presets = [ordered]@{
    "GreenTunnel (proxy)"             = @{ Cmd = "green-tunnel";      Proxy = "127.0.0.1:8000";        Admin = $false }
    "ByeDPI (SOCKS proxy)"            = @{ Cmd = "ciadpi.exe $ByeDpiArgs"; Proxy = "socks=127.0.0.1:1080";  Admin = $false }
    "GoodbyeDPI (whole PC, no proxy)" = @{ Cmd = "goodbyedpi.exe -5 --dns-addr 1.1.1.1 --dns-port 53"; Proxy = ""; Admin = $true }
    "GoodbyeDPI mode 2 (whole PC)"    = @{ Cmd = "goodbyedpi.exe -6 --dns-addr 1.1.1.1 --dns-port 53"; Proxy = ""; Admin = $true }
    "Other proxy tool (I start it)"   = @{ Cmd = "";                  Proxy = "127.0.0.1:8085";        Admin = $false }
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return ([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Refresh-Proxy {
    [WinInet]::InternetSetOption([IntPtr]::Zero, 39, [IntPtr]::Zero, 0) | Out-Null
    [WinInet]::InternetSetOption([IntPtr]::Zero, 37, [IntPtr]::Zero, 0) | Out-Null
}

function Wait-Port([int]$port, [int]$seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        try {
            $c = New-Object Net.Sockets.TcpClient
            $c.Connect("127.0.0.1", $port)
            $c.Close()
            return $true
        } catch {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 400
        }
    }
    return $false
}

function Test-Port([int]$port) {
    try {
        $c = New-Object Net.Sockets.TcpClient
        $iar = $c.BeginConnect("127.0.0.1", $port, $null, $null)
        $ok = $iar.AsyncWaitHandle.WaitOne(500) -and $c.Connected
        $c.Close()
        return $ok
    } catch { return $false }
}

# True when the proxy points only at this PC and nothing is listening there (a dead proxy = no internet)
function Test-DeadLoopbackProxy($server) {
    if (-not $server) { return $false }
    $ms = [regex]::Matches([string]$server, '(?:127\.0\.0\.1|localhost):(\d+)')
    if ($ms.Count -eq 0) { return $false }
    foreach ($m in $ms) { if (Test-Port ([int]$m.Groups[1].Value)) { return $false } }
    return $true
}

function Disable-Proxy {
    try {
        Set-ItemProperty -Path $RegPath -Name ProxyEnable -Value 0 -Type DWord
        Remove-ItemProperty -Path $RegPath -Name ProxyServer -ErrorAction SilentlyContinue
    } catch {}
    Refresh-Proxy
}

# Safety net: clean up a leftover dead proxy (e.g. after a crash or the window being killed)
function Repair-StaleProxy {
    try {
        $p = Get-ItemProperty -Path $RegPath
        if ($p.ProxyEnable -eq 1 -and (Test-DeadLoopbackProxy $p.ProxyServer)) { Disable-Proxy }
    } catch {}
}

function Stop-Tunnel {
    if ($script:TunnelProc -and -not $script:TunnelProc.HasExited) {
        & taskkill.exe /PID $script:TunnelProc.Id /T /F 2>&1 | Out-Null
    }
    $script:TunnelProc = $null
    if ($script:TunnelPort) {
        try {
            Get-NetTCPConnection -LocalPort $script:TunnelPort -State Listen -ErrorAction Stop |
                ForEach-Object { & taskkill.exe /PID $_.OwningProcess /T /F 2>&1 | Out-Null }
        } catch {}
    }
    $script:TunnelPort = $null
}

# ---------------- Per-app tunnelling ----------------
# Chromium/Electron apps (Chrome, Edge, Brave, Discord, VS Code, ...) accept --proxy-server.
# While the tunnel is ON, chosen apps are (re)started with that flag and a watcher keeps doing
# it whenever they are opened again. When the tunnel is turned OFF they are restarted without it.

function Get-ProxyFlag([string]$proxy) {
    if ($proxy -match '^socks=(.+)$') { return "--proxy-server=socks5://" + $Matches[1] }
    if ($proxy -match '^\w+://') { return "--proxy-server=" + $proxy }
    return "--proxy-server=http://" + $proxy
}

function Get-ArgsOnly([string]$cl, [string]$exe) {
    $c = $cl.TrimStart()
    if ($c.StartsWith('"')) {
        $end = $c.IndexOf('"', 1)
        if ($end -gt 0) { return $c.Substring($end + 1).Trim() }
    }
    if ($exe -and $c.StartsWith($exe, [StringComparison]::OrdinalIgnoreCase)) { return $c.Substring($exe.Length).Trim() }
    $sp = $c.IndexOf(' ')
    if ($sp -gt 0) { return $c.Substring($sp + 1).Trim() }
    return ''
}

function Test-ChromiumApp([string]$path) {
    try {
        $dir = Split-Path -Parent $path
        $pat = '\.pak$|^icudtl\.dat$|^chrome_elf\.dll$|^msedge_elf\.dll$|^libcef\.dll$|^v8_context_snapshot'
        if (Get-ChildItem -Path $dir -File -ErrorAction Stop | Where-Object { $_.Name -match $pat }) { return $true }
        foreach ($d in (Get-ChildItem -Path $dir -Directory -ErrorAction Stop)) {
            if (Get-ChildItem -Path $d.FullName -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -match $pat }) { return $true }
        }
    } catch {}
    return $false
}

function Get-PackagedAumid([string]$exePath) {
    try {
        $pkg = Get-AppxPackage | Where-Object {
            $_.InstallLocation -and $exePath.StartsWith($_.InstallLocation, [StringComparison]::OrdinalIgnoreCase)
        } | Select-Object -First 1
        if (-not $pkg) { return $null }
        $rel = $exePath.Substring($pkg.InstallLocation.Length).TrimStart('\')
        $apps = @((Get-AppxPackageManifest $pkg).Package.Applications.Application)
        $app = $apps | Where-Object { $_.Executable -ieq $rel } | Select-Object -First 1
        if (-not $app) { $app = $apps | Select-Object -First 1 }
        return ($pkg.PackageFamilyName + '!' + $app.Id)
    } catch { return $null }
}

function Get-RunningApps {
    $skip = @('explorer','ApplicationFrameHost','TextInputHost','SystemSettings','ShellExperienceHost',
              'StartMenuExperienceHost','SearchHost','LockApp','powershell','pwsh','WindowsTerminal',
              'conhost','dwm','taskmgr','NetworkTunnel','electron')
    $self = [System.Diagnostics.Process]::GetCurrentProcess().Id
    $out = @{}
    foreach ($p in (Get-Process -ErrorAction SilentlyContinue)) {
        try {
            if ($p.Id -eq $self) { continue }
            if ($p.MainWindowHandle -eq [IntPtr]::Zero) { continue }
            if ($skip -contains $p.ProcessName) { continue }
            $path = $p.MainModule.FileName
            if (-not $path) { continue }
            $key = $path.ToLowerInvariant()
            if ($out.ContainsKey($key)) { continue }
            $desc = $p.MainModule.FileVersionInfo.FileDescription
            if (-not $desc) { $desc = $p.ProcessName }
            $fn = [System.IO.Path]::GetFileName($path)
            $out[$key] = [pscustomobject]@{ Label = ("{0}  ({1})" -f $desc, $fn); Name = $fn; Path = $path }
        } catch {}
    }
    return @($out.Values | Sort-Object Label)
}

# Main (non-helper) processes of the chosen apps
function Get-AppProcs {
    if ($script:Apps.Count -eq 0) { return @() }
    $flt = (($script:Apps | ForEach-Object { "Name='" + ($_.Name -replace "'", "''") + "'" }) -join ' OR ')
    try { $list = Get-CimInstance -ClassName Win32_Process -Filter $flt -ErrorAction Stop } catch { return @() }
    $res = @()
    foreach ($p in $list) {
        $exe = [string]$p.ExecutablePath
        if (-not $exe) { continue }
        if ([string]$p.CommandLine -match '\s--type=') { continue }
        $known = $false
        foreach ($a in $script:Apps) { if ($a.Path -ieq $exe) { $known = $true; break } }
        if ($known) { $res += $p }
    }
    return $res
}

function Close-AppProcess([int]$id) {
    try {
        $gp = Get-Process -Id $id -ErrorAction Stop
        $gp.Refresh()
        # Still starting up (no window yet): kill it at once, so the window never gets the chance to flash.
        $closed = $false
        if ($gp.MainWindowHandle -ne [IntPtr]::Zero) { $closed = $gp.CloseMainWindow() }
        if ($closed) {
            $end = (Get-Date).AddSeconds(3)
            while ((Get-Date) -lt $end -and -not $gp.HasExited) {
                [System.Windows.Forms.Application]::DoEvents()
                Start-Sleep -Milliseconds 50
            }
        }
        if (-not $gp.HasExited) { & taskkill.exe /PID $id /T /F 2>&1 | Out-Null }
        # Wait for the process to really be gone (profile lock released) instead of sleeping a fixed 600 ms:
        # the next app start begins the moment this returns.
        $end = (Get-Date).AddSeconds(2)
        while ((Get-Date) -lt $end -and -not $gp.HasExited) {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 25
        }
        $gp.Dispose()
    } catch {}
}

function Start-AppProcess([string]$path, [string]$argLine, $aumid) {
    if ($aumid) {
        try { [void][AppActivator]::Activate([string]$aumid, $argLine); return } catch { Write-Log ("Activate failed: " + $_) }
    }
    try {
        if ($argLine) { Start-Process -FilePath $path -ArgumentList $argLine -WorkingDirectory (Split-Path -Parent $path) }
        else { Start-Process -FilePath $path -WorkingDirectory (Split-Path -Parent $path) }
    } catch { Write-Log ("Start failed: " + $_) }
}

function Relaunch-App($p, [bool]$withProxy) {
    $path = [string]$p.ExecutablePath
    if (-not $path) { return }
    $a = Get-ArgsOnly ([string]$p.CommandLine) $path
    $a = ([regex]::Replace($a, $LoopFlagStrip, '')).Trim()
    if ($withProxy -and $script:ProxyFlag) { $a = ($a + ' ' + $script:ProxyFlag).Trim() }
    $aumid = $null
    foreach ($x in $script:Apps) { if ($x.Path -ieq $path) { $aumid = $x.Aumid; break } }
    Close-AppProcess ([int]$p.ProcessId)
    Start-AppProcess $path $a $aumid
}

# Put every running chosen app behind the tunnel (used right after TURN ON)
function Tunnel-Apps {
    foreach ($p in (Get-AppProcs)) {
        if ([string]$p.CommandLine -match '--proxy-server=') { continue }
        Relaunch-App $p $true
    }
}

function Get-AppLabel([string]$path) {
    foreach ($x in $script:Apps) { if ($x.Path -ieq $path) { return $x.Label } }
    return [System.IO.Path]::GetFileName($path)
}

# Put the Windows proxy back to what it was before we started (used on stop and to undo tools that change it)
function Restore-SystemProxy {
    try {
        if ($script:Prev) {
            if ($null -ne $script:Prev.Server) {
                Set-ItemProperty -Path $RegPath -Name ProxyServer -Value $script:Prev.Server
            } else {
                Remove-ItemProperty -Path $RegPath -Name ProxyServer -ErrorAction SilentlyContinue
            }
            $en = 0
            if ($null -ne $script:Prev.Enable) { $en = [int]$script:Prev.Enable }
            Set-ItemProperty -Path $RegPath -Name ProxyEnable -Value $en -Type DWord
        }
    } catch {}
    Refresh-Proxy
}

# In "only chosen apps" mode the Windows proxy must stay untouched. Some tools (GreenTunnel) switch it on
# by themselves, which would tunnel the whole PC, so undo that whenever we see it.
function Undo-ToolSystemProxy {
    if ($script:Mode -ne 'apps' -or -not $script:Prev -or -not $script:ToolProxy) { return }
    try {
        $addr = ($script:ToolProxy -replace '^socks=', '')
        $p = Get-ItemProperty -Path $RegPath
        if ([int]$p.ProxyEnable -eq 1 -and ([string]$p.ProxyServer).Contains($addr)) { Restore-SystemProxy }
    } catch {}
}

# Apps that were already open when you turned the tunnel on are left alone (if you chose that).
# This keeps the "close and reopen" hint on the status card up to date.
function Update-WaitNote {
    foreach ($k in @($script:Ignore.Keys)) {
        if (-not (Get-Process -Id ([int]$k) -ErrorAction SilentlyContinue)) { $script:Ignore.Remove($k) }
    }
    $names = @($script:Ignore.Values | ForEach-Object { ([string]$_ -replace '\s*\(.*\)$', '') } | Select-Object -Unique)
    $new = ''
    if ($names.Count -gt 0) { $new = "Reopen to tunnel: " + ($names -join ', ') }
    if ($new -ne $script:WaitNote) {
        $script:WaitNote = $new
        if ($script:IsOn -and $script:Mode -eq 'apps') {
            if ($new) { $lblSub.Text = $new } else { $lblSub.Text = "Your chosen apps are tunnelled" }
        }
    }
}

# Take chosen apps back out of the tunnel. $onlyDead = only those pointing at a proxy that is no longer there
function Restore-Apps([bool]$canCancel) {
    $todo = @()
    foreach ($p in (Get-AppProcs)) {
        $cl = [string]$p.CommandLine
        if ($cl -notmatch $LoopFlagRx) { continue }
        $todo += $p
    }
    if ($todo.Count -eq 0) { return }
    $names = (@($todo | ForEach-Object { ([string](Get-AppLabel ([string]$_.ExecutablePath)) -replace '\s*\(.*\)$', '') } | Select-Object -Unique)) -join ', '
    $msg = "$names is open through the tunnel. Restart it so it goes back to normal internet?`n`nYes: restart it now`nNo: leave it open (it has no internet until you close and reopen it)"
    $buttons = 'YesNo'
    if ($canCancel) { $msg += "`nCancel: go back and stay connected"; $buttons = 'YesNoCancel' }
    $r = [TunnelUi.DarkDialog]::Show($msg, "Network Tunnel", $buttons)
    if ($canCancel -and $r -eq 'Cancel') { $script:Cancelled = $true; return }
    if ($r -ne 'Yes') { return }
    foreach ($p in $todo) { Relaunch-App $p $false }
}

# Runs on every tick while ON: catches apps that were closed and opened again.
# The cheap check is the PID list of the chosen app names (one system call per name).
# The command line is then read for the ONE new process only, never for every process of the app,
# so a new browser tab no longer costs a full Win32_Process scan of 30-40 processes.
function Watch-Apps {
    if (-not $script:IsOn -or $script:Mode -ne 'apps' -or $script:Busy) { return }
    $new = @()
    foreach ($a in $script:Apps) {
        $nm = [System.IO.Path]::GetFileNameWithoutExtension($a.Path)
        foreach ($pr in [System.Diagnostics.Process]::GetProcessesByName($nm)) {
            $id = $pr.Id
            $pr.Dispose()
            if (-not $script:SeenPids.ContainsKey($id)) { $script:SeenPids[$id] = $true; $new += $id }
        }
    }
    if ($new.Count -eq 0) { return }
    $script:Busy = $true
    try {
        Update-WaitNote
        foreach ($id in $new) {
            $p = $null
            try { $p = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId=$id" -ErrorAction Stop } catch { $p = $null }
            if (-not $p) { continue }
            $exe = [string]$p.ExecutablePath
            if (-not $exe) { continue }
            $known = $false
            foreach ($x in $script:Apps) { if ($x.Path -ieq $exe) { $known = $true; break } }
            if (-not $known) { continue }
            # Renderers, the GPU/network/audio helpers and the like are part of the main app: they cannot be
            # restarted on their own and they go away with it, so they are not a reason to restart anything.
            if ([string]$p.CommandLine -match '\s--type=') { continue }
            if ([string]$p.CommandLine -match '--proxy-server=') { continue }
            if ($script:Ignore.ContainsKey([int]$p.ProcessId)) { continue }
            $now = Get-Date
            for ($i = $script:Restarts.Count - 1; $i -ge 0; $i--) {
                if (($now - $script:Restarts[$i]).TotalSeconds -gt 60) { $script:Restarts.RemoveAt($i) }
            }
            if ($script:Restarts.Count -ge 6) {
                $timer.Stop()
                [TunnelUi.DarkDialog]::Show("An app keeps restarting without the tunnel setting, so automatic tunnelling was paused.`n`nIt probably does not support it. Remove it from the list.", "Network Tunnel", "OK") | Out-Null
                return
            }
            [void]$script:Restarts.Add($now)
            $btn.Enabled = $false
            Relaunch-App $p $true
        }
    } catch { Write-Log ($_ | Out-String) }
    finally { $script:Busy = $false; $btn.Enabled = $true }
}

function Add-AppEntry([string]$path, [string]$label) {
    foreach ($a in $script:Apps) { if ($a.Path -ieq $path) { return } }
    if (-not (Test-ChromiumApp $path)) {
        $r = [TunnelUi.DarkDialog]::Show("This does not look like a Chrome/Edge/Electron-based app, so it probably can't be tunnelled on its own (it may even fail to open).`n`nAdd it anyway?", "Network Tunnel", "YesNo")
        if ($r -ne 'Yes') { return }
    }
    $aumid = $null
    if ($path -match '\\WindowsApps\\') { $aumid = Get-PackagedAumid $path }
    $item = [pscustomobject]@{ Name = [System.IO.Path]::GetFileName($path); Path = $path; Label = $label; Aumid = $aumid }
    [void]$script:Apps.Add($item)
    $row = New-Object TunnelUi.AppRow
    $row.Path = $path; $row.Label = $label; $row.Name = $item.Name; $row.Aumid = $aumid
    [void]$lstApps.Rows.Add($row)
    $lstApps.Refresh2()
    Save-Settings
}

function Refresh-Running {
    $script:Running = @(Get-RunningApps)
    $appPick.Items.Clear()
    foreach ($r in $script:Running) { [void]$appPick.Items.Add($r.Label) }
}

# ---------------- Settings ----------------
function Save-Settings {
    try {
        New-Item -ItemType Directory -Path $SettingsDir -Force | Out-Null
        $modeName = 'whole'
        if ($modeCombo.SelectedIndex -eq 1) { $modeName = 'apps' }
        $appsOut = @()
        foreach ($a in $script:Apps) { $appsOut += @{ Name = $a.Name; Path = $a.Path; Label = $a.Label; Aumid = $a.Aumid } }
        @{ Preset = [string]$combo.SelectedItem; Cmd = $txtCmd.Text; Proxy = $txtProxy.Text; Mode = $modeName; RestartOpen = $chkRestart.Checked; AutoConnect = $chkConnect.Checked; MinTray = $chkMinTray.Checked; ExitTray = $chkExitTray.Checked; Apps = $appsOut } |
            ConvertTo-Json -Depth 4 | Set-Content -Path $SettingsFile -Encoding UTF8
    } catch {}
}

function New-AppIcon([bool]$on) {
    $bmp = New-Object System.Drawing.Bitmap 32, 32
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = "AntiAlias"
    if ($on) { $col = [System.Drawing.Color]::FromArgb(34, 197, 94) } else { $col = [System.Drawing.Color]::FromArgb(110, 115, 130) }
    $br = New-Object System.Drawing.SolidBrush $col
    $g.FillEllipse($br, 1, 1, 30, 30)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), 3
    $pen.StartCap = "Round"; $pen.EndCap = "Round"
    $g.DrawArc($pen, 9, 9, 14, 14, -55, 290)
    $g.DrawLine($pen, 16, 6, 16, 15)
    $g.Dispose()
    $h = $bmp.GetHicon()
    $icon = [System.Drawing.Icon]::FromHandle($h).Clone()
    [WinInet]::DestroyIcon($h) | Out-Null
    $bmp.Dispose()
    return $icon
}

# Keeps the "Proxy: ..." / "Tool: ..." chips on the status card current
function Update-Chips {
    $pv = if ($txtProxy.Text) { $txtProxy.Text } else { "none" }
    $w.SetChips("Proxy: $pv", "Tool: $([string]$combo.SelectedItem)")
}

# Keeps the bottom status bar current
function Update-StatusBar {
    if ($script:IsOn) {
        $w.Bar.StatusDot.State = 2
        $w.Bar.LblLeft.Text = "$([string]$combo.SelectedItem) listening on $($txtProxy.Text)"
    } else {
        $w.Bar.StatusDot.State = 0
        $w.Bar.LblLeft.Text = "Not connected"
    }
    $w.Bar.LblRight.Text = "Bypass blocked apps and sites"
}

function Set-UiState([bool]$on) {
    $script:IsOn = $on
    if ($on) {
        $w.SetPowerState($true)
        $lblStatus.Text = "Connected"
        $lblStatus.ForeColor = [TunnelUi.Theme]::Text
        if ($script:Mode -eq 'apps') {
            if ($script:WaitNote) { $lblSub.Text = $script:WaitNote } else { $lblSub.Text = "Your chosen apps are tunnelled through $([string]$combo.SelectedItem)" }
        } else { $lblSub.Text = "Your PC is tunnelled through $([string]$combo.SelectedItem)" }
        $newIcon = New-AppIcon $true
    } else {
        $w.SetPowerState($false)
        $lblStatus.Text = "Disconnected"
        $lblStatus.ForeColor = [TunnelUi.Theme]::Text
        $lblSub.Text = "Normal internet, no tunnel"
        $newIcon = New-AppIcon $false
    }
    try {
        $trayIcon.Icon = $newIcon
        if ($on) { $miToggle.Text = "Turn OFF"; $trayIcon.Text = "Network Tunnel - ON" }
        else     { $miToggle.Text = "Turn ON";  $trayIcon.Text = "Network Tunnel - OFF" }
    } catch {}
    try { $form.Icon = $newIcon.Clone() } catch {}
    $w.SetLocked($on)
    Update-StatusBar
}

# How to start this app again (works for both the .ps1 and the compiled .exe)
function Get-SelfLaunch([string]$extra) {
    if ($script:IsExe) { return @{ File = $SelfPath; Args = $extra } }
    $a = ('-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "{0}" {1}' -f $SelfPath, $extra).Trim()
    return @{ File = 'powershell.exe'; Args = $a }
}

function Set-Startup([bool]$enable) {
    if ($enable) {
        $la = Get-SelfLaunch '-Tray'
        $ws = New-Object -ComObject WScript.Shell
        $s = $ws.CreateShortcut($StartupLnk)
        $s.TargetPath = $la.File
        $s.Arguments = $la.Args
        $s.WorkingDirectory = $SelfDir
        $s.Save()
    } else {
        Remove-Item $StartupLnk -ErrorAction SilentlyContinue
    }
}

function Get-ToolLogTail {
    try {
        if (Test-Path $ToolLog) {
            $fs = New-Object System.IO.FileStream($ToolLog, 'Open', 'Read', 'ReadWrite')
            $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8)
            $raw = $sr.ReadToEnd()
            $sr.Close(); $fs.Close()
            $raw = [regex]::Replace($raw, '\x1B\[[0-9;?]*[A-Za-z]', '')
            $t = @($raw -split "`r?`n" | Where-Object { $_ -and $_.Trim() } | Select-Object -Last 6)
            if ($t.Count -gt 0) { return ($t -join "`n") }
        }
    } catch {}
    return ''
}

# Starts the tunnel tool hidden. The command goes into a small .cmd file, so no quoting tricks are needed,
# and the usual Node/npm folders are added to PATH (an .exe or startup entry may not have them).
# GreenTunnel, ByeDPI and GoodbyeDPI come with the app. When the start command is one of them, run the
# bundled copy (nothing to install). Any other command is returned unchanged.
# Pre = extra lines for the runner script, Bundled = true when the app's own copy is being used.
function Resolve-BundledCommand([string]$cmd) {
    $r = @{ Cmd = $cmd; Pre = @(); Bundled = $false }
    if ($cmd -match '^\s*(green-tunnel|ciadpi|goodbyedpi)(?:\.exe)?(?:\s+(.*))?$') {
        $name = $Matches[1]
        $rest = ''
        if ($Matches[2]) { $rest = $Matches[2].Trim() }
        if ($name -eq 'green-tunnel') {
            # GreenTunnel 3 is bundled and runs on the app's Node 24 runtime.
            # Keep proxy ownership in Network Tunnel (also required for per-app mode).
            if ($env:NT_NODE -and $env:NT_GT -and (Test-Path -LiteralPath $env:NT_GT)) {
                $r.Pre = @('set "ELECTRON_RUN_AS_NODE=1"')
                $gtArgs = '--no-system-proxy'
                # Honour the Proxy Address setting even when the user changes its port.
                # A custom --port / -p in START COMMAND takes precedence.
                $proxyPort = ''
                if ($script:ToolProxy -match ':(\d+)$') { $proxyPort = $Matches[1] }
                if ($proxyPort -and $rest -notmatch '(?:--port(?:=|\s)|(?:^|\s)-p(?:=|\s))') {
                    $gtArgs += ' --port ' + $proxyPort
                }
                $r.Cmd = ('"' + $env:NT_NODE + '" "' + $env:NT_GT + '" ' + $gtArgs + ' ' + $rest).Trim()
                $r.Bundled = $true
            }
        } elseif ($env:NT_TOOLS) {
            if ($name -eq 'ciadpi') {
                $exe = Join-Path $env:NT_TOOLS 'byedpi\ciadpi.exe'
                if (-not $rest) { $rest = $ByeDpiArgs }
            } else {
                $exe = Join-Path $env:NT_TOOLS 'goodbyedpi\goodbyedpi.exe'
            }
            if (Test-Path -LiteralPath $exe) {
                $r.Cmd = ('"' + $exe + '" ' + $rest).Trim()
                $r.Bundled = $true
            }
        }
    }
    return $r
}

function Start-Tool([string]$cmd) {
    New-Item -ItemType Directory -Path $SettingsDir -Force | Out-Null
    Remove-Item -Path $ToolLog -Force -ErrorAction SilentlyContinue
    $extra = @()
    $cands = @()
    if ($env:APPDATA)      { $cands += (Join-Path $env:APPDATA 'npm') }
    if ($env:ProgramFiles) { $cands += (Join-Path $env:ProgramFiles 'nodejs') }
    if (${env:ProgramFiles(x86)}) { $cands += (Join-Path ${env:ProgramFiles(x86)} 'nodejs') }
    if ($env:LOCALAPPDATA) { $cands += (Join-Path $env:LOCALAPPDATA 'Programs\nodejs') }
    foreach ($d in $cands) { if (Test-Path $d) { $extra += $d } }
    $lines = @('@echo off', 'chcp 65001 >nul')
    $res = Resolve-BundledCommand $cmd
    $lines += $res.Pre
    $cmd = $res.Cmd
    if ($extra.Count -gt 0) { $lines += ('set "PATH=%PATH%;' + ($extra -join ';') + '"') }
    $lines += ('cd /d "' + $SettingsDir + '"')
    $lines += ($cmd + ' > "' + $ToolLog + '" 2>&1')
    $runner = Join-Path $SettingsDir 'run-tool.cmd'
    [System.IO.File]::WriteAllLines($runner, [string[]]$lines, (New-Object System.Text.UTF8Encoding($false)))
    return (Start-Process -FilePath $runner -WindowStyle Hidden -PassThru)
}

# Quick check that the proxy really passes traffic (informational only). $null = cannot test this kind of proxy.
function Test-TunnelWorks([string]$proxy) {
    try {
        if (-not $proxy -or $proxy -match '^socks=') { return $null }
        $addr = ($proxy -replace '^\w+://', '')
        $req = [System.Net.HttpWebRequest]::Create('https://www.cloudflare.com/cdn-cgi/trace')
        $req.Proxy = New-Object System.Net.WebProxy("http://" + $addr)
        $req.Timeout = 8000
        $req.UserAgent = 'NetworkTunnel'
        $res = $req.GetResponse()
        $ok = ([int]$res.StatusCode -eq 200)
        $res.Close()
        return $ok
    } catch { return $false }
}

# Runs while ON: if the tunnel tool dies, turn everything off so the internet never points at a dead proxy
function Watch-Tool {
    if (-not $script:IsOn -or $script:Busy) { return }
    # Some tools switch the Windows proxy on by themselves, which would tunnel the whole PC. This runs
    # once a second here rather than on every app tick: a registry read is not free, a full scan is worse.
    Undo-ToolSystemProxy
    $dead = $false
    $checked = $false
    $port = 0
    if ($script:ToolProxy -match '(\d+)$') { $port = [int]$Matches[1] }
    if ($port -gt 0) {
        # Opening a TCP connection to the proxy is the costly part of this check (the tool has to accept it),
        # so it runs at most once a second instead of on every tick. Three misses in a row still turn the
        # tunnel off, which now takes about 3 seconds instead of 150 ms.
        $now = Get-Date
        if (-not $script:LastProbe -or ($now - $script:LastProbe).TotalSeconds -ge 1) {
            $script:LastProbe = $now
            $checked = $true
            if (-not (Test-Port $port)) { $dead = $true }
        }
    } elseif ($script:TunnelProc) {
        $checked = $true
        if ($script:TunnelProc.HasExited) { $dead = $true }
    }
    # Between two probes nothing was checked, so the miss counter must be left alone (resetting it here
    # would mean three misses in a row could never add up and a dead tool would go unnoticed).
    if (-not $checked) { return }
    if (-not $dead) { $script:ToolDown = 0; return }
    $script:ToolDown++
    if ($script:ToolDown -lt 3) { return }
    $tail = Get-ToolLogTail
    Turn-Off
    $msg = "The tunnel tool stopped, so the tunnel was turned off and your normal internet is back."
    if ($tail) { $msg = $msg + "`n`nWhat the tool said:`n" + $tail }
    [TunnelUi.DarkDialog]::Show($msg, "Network Tunnel", "OK") | Out-Null
}

function Fail-Start([string]$msg) {
    $tail = Get-ToolLogTail
    if ($tail) { $msg = $msg + "`n`nWhat the tool said:`n" + $tail }
    Stop-Tunnel
    Restore-SystemProxy
    $script:Prev = $null
    [TunnelUi.DarkDialog]::Show($msg, "Network Tunnel", "OK") | Out-Null
    Set-UiState $false
    $btn.Enabled = $true
}

function Turn-On([bool]$keepOpen = $false) {
    $cmd   = $txtCmd.Text.Trim()
    $proxy = $txtProxy.Text.Trim()
    $needAdmin = $presets[[string]$combo.SelectedItem].Admin
    $appsMode = ($modeCombo.SelectedIndex -eq 1)

    if (-not $cmd -and -not $proxy) {
        [TunnelUi.DarkDialog]::Show("Enter a command, a proxy address, or both.", "Network Tunnel", "OK") | Out-Null
        return
    }
    if ($proxy -and $proxy -notmatch '(\d+)$') {
        [TunnelUi.DarkDialog]::Show("Proxy address must end with a port, e.g. 127.0.0.1:8000", "Network Tunnel", "OK") | Out-Null
        return
    }
    if ($appsMode -and -not $proxy) {
        [TunnelUi.DarkDialog]::Show("Tunnelling only chosen apps needs a proxy tool (like GreenTunnel). For GoodbyeDPI use 'Whole PC'.", "Network Tunnel", "OK") | Out-Null
        return
    }
    if ($appsMode -and $script:Apps.Count -eq 0) {
        [TunnelUi.DarkDialog]::Show("Add at least one app to the list first.", "Network Tunnel", "OK") | Out-Null
        return
    }

    # Packet-level tools need administrator rights: restart this app elevated
    if ($needAdmin -and -not (Test-Admin)) {
        Save-Settings
        try {
            $la = Get-SelfLaunch '-AutoOn'
            if ($la.Args) { Start-Process -FilePath $la.File -ArgumentList $la.Args -Verb RunAs -ErrorAction Stop }
            else { Start-Process -FilePath $la.File -Verb RunAs -ErrorAction Stop }
            $form.Close()
        } catch {
            [TunnelUi.DarkDialog]::Show("This tool needs administrator rights, and the request was cancelled.", "Network Tunnel", "OK") | Out-Null
        }
        return
    }

    $btn.Enabled = $false
    $lblStatus.Text = "Starting..."
    $lblStatus.ForeColor = [System.Drawing.Color]::DarkOrange
    [System.Windows.Forms.Application]::DoEvents()

    $script:Mode = 'whole'
    if ($appsMode) { $script:Mode = 'apps' }
    $script:ToolProxy = $proxy
    $script:TestOk = $null

    # Remember the ORIGINAL proxy settings before anything is started.
    # A leftover entry pointing at a dead/our own local proxy is never treated as "original".
    if ($proxy) {
        $p = Get-ItemProperty -Path $RegPath
        $en = $p.ProxyEnable; $srv = $p.ProxyServer
        if ($en -eq 1 -and ($srv -eq $proxy -or (Test-DeadLoopbackProxy $srv))) { $en = 0; $srv = $null }
        $script:Prev = @{ Enable = $en; Server = $srv }
    }

    if ($cmd) {
        try {
            $script:TunnelProc = Start-Tool $cmd
        } catch {
            Fail-Start "Could not start: $cmd`n$_"
            return
        }
    }

    if ($proxy) {
        $null = $proxy -match '(\d+)$'
        $port = [int]$Matches[1]
        if ($cmd) { $script:TunnelPort = $port }
        $ready = $false
        $end = (Get-Date).AddSeconds(40)
        while ((Get-Date) -lt $end) {
            if (Test-Port $port) { $ready = $true; break }
            if ($script:TunnelProc -and $script:TunnelProc.HasExited) {
                Start-Sleep -Milliseconds 700
                if (Test-Port $port) { $ready = $true }
                break
            }
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 300
        }
        if (-not $ready) {
            $tl = Get-ToolLogTail
            $hint = "The tunnel tool did not start, so nothing is listening on port $port.`n`nCheck that it is installed and that the command and proxy address are right."
            if ($tl -match 'not recognized|not found|cannot find|No such file') {
                $hint = "Windows cannot find the tool `"$cmd`".`n`nCheck the START COMMAND or enter the tool's full path."
                if ($cmd -match '^\s*(green-tunnel|ciadpi)' -and -not (Resolve-BundledCommand $cmd).Bundled) {
                    $hint = "Network Tunnel's built-in tool files were not found.`n`nAn antivirus may have removed them. Allow Network Tunnel in your antivirus and reinstall it. (Running from source? Run  npm ci  in the project folder first.)"
                }
            }
            Fail-Start $hint
            return
        }
        $script:TestOk = Test-TunnelWorks $proxy
    } elseif ($script:TunnelProc) {
        # Packet-level tool: make sure it stays running
        $end = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $end) {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 200
        }
        if ($script:TunnelProc.HasExited) {
            $msg = "The tool stopped right after starting.`n`nCheck the command (use the full path if it is not in PATH) and that it is allowed to run."
            if ($cmd -match '^\s*goodbyedpi') {
                if (-not (Resolve-BundledCommand $cmd).Bundled) {
                    $msg = "The tool that comes with Network Tunnel was not found.`n`nAn antivirus may have removed it. Allow Network Tunnel in your antivirus and reinstall it."
                } else {
                    $msg = "GoodbyeDPI stopped right after starting.`n`nIts network driver (WinDivert) is often blocked by antivirus or by Windows security settings such as Memory integrity. Allow it, or use another tool."
                }
            }
            Fail-Start $msg
            return
        }
    }

    if ($appsMode) {
        # Some tools switch the Windows proxy on right after they start: wait a moment and undo it
        $end = (Get-Date).AddSeconds(1.5)
        while ((Get-Date) -lt $end) {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 150
        }
        Undo-ToolSystemProxy
    }

    if ($proxy -and -not $appsMode) {
        Set-ItemProperty -Path $RegPath -Name ProxyServer -Value $proxy
        Set-ItemProperty -Path $RegPath -Name ProxyEnable -Value 1 -Type DWord
        Refresh-Proxy
    }

    if ($appsMode) {
        $script:ProxyFlag = Get-ProxyFlag $proxy
        $script:Ignore = @{}
        $script:WaitNote = ''
        $script:SeenPids = @{}
        $script:Busy = $true
        try {
            foreach ($p in (Get-AppProcs)) {
                if ([string]$p.CommandLine -match '--proxy-server=') { continue }
                if ($chkRestart.Checked -and -not $keepOpen) {
                    $lblStatus.Text = "Restarting your apps..."
                    [System.Windows.Forms.Application]::DoEvents()
                    Relaunch-App $p $true
                } else {
                    $script:Ignore[[int]$p.ProcessId] = Get-AppLabel ([string]$p.ExecutablePath)
                }
            }
        } catch { Write-Log ($_ | Out-String) }
        finally { $script:Busy = $false }
        Update-WaitNote
        $script:Restarts.Clear()
        $script:SeenPids = @{}
        foreach ($a in $script:Apps) {
            $nm = [System.IO.Path]::GetFileNameWithoutExtension($a.Path)
            foreach ($pr in [System.Diagnostics.Process]::GetProcessesByName($nm)) { $script:SeenPids[$pr.Id] = $true }
        }
        $timer.Start()
    }

    Save-Settings
    $script:ToolDown = 0
    $script:LastProbe = $null
    $timer.Start()
    Set-UiState $true
    if ($script:TestOk -eq $false) {
        $lblSub.Text = "On, but a test request failed"
        Write-Log "Test request through the tunnel failed (tool is listening on the port)."
    }
    $btn.Enabled = $true
}

function Turn-Off([bool]$canCancel = $false) {
    $timer.Stop()
    $script:Cancelled = $false

    # 0) Take chosen apps out of the tunnel first, so they never point at a dead proxy
    if ($script:Mode -eq 'apps') {
        $script:Busy = $true
        try { Restore-Apps $canCancel } catch { Write-Log ($_ | Out-String) }
        finally { $script:Busy = $false }
    }
    # Cancel: stay connected and leave the apps exactly as they are
    if ($script:Cancelled) { $timer.Start(); return }

    # 1) Restore the Windows proxy settings first, so internet never points at a dead proxy
    Restore-SystemProxy
    $script:Prev = $null

    # 2) Stop the tunnel tool
    Stop-Tunnel

    # 3) Final check: never leave a dead local proxy behind
    Repair-StaleProxy
    $script:Mode = 'whole'
    $script:Ignore = @{}
    $script:WaitNote = ''
    Set-UiState $false
}


# ---------------- Stand-ins for the old window controls ----------------
function Box($h) { New-Object psobject -Property $h }
$timer = Box @{ Enabled = $false }
$timer | Add-Member ScriptMethod Start { $this.Enabled = $true }
$timer | Add-Member ScriptMethod Stop { $this.Enabled = $false }
$combo = Box @{ SelectedItem = @($presets.Keys)[0] }
$txtCmd = Box @{ Text = 'green-tunnel' }
$txtProxy = Box @{ Text = '127.0.0.1:8000' }
$modeCombo = Box @{ SelectedIndex = 0 }
$chkRestart = Box @{ Checked = $false }
$chkAuto = Box @{ Checked = (Test-Path $StartupLnk) }
$chkConnect = Box @{ Checked = $false }
$chkMinTray = Box @{ Checked = $true }
$chkExitTray = Box @{ Checked = $false }
$btn = Box @{ Enabled = $true }
$lblStatus = Box @{ Text = ''; ForeColor = $null }
$lblSub = Box @{ Text = '' }
$lstApps = Box @{ Rows = (New-Object System.Collections.ArrayList) }
$lstApps | Add-Member ScriptMethod Refresh2 { }
$appPick = Box @{ Items = (New-Object System.Collections.ArrayList) }
$form = Box @{ Quit = $false }
$form | Add-Member ScriptMethod Close { $this.Quit = $true }

function Send-State {
    Send @{ type = 'state'; on = $script:IsOn; sub = $lblSub.Text; preset = $combo.SelectedItem; presets = @($presets.Keys)
            cmd = $txtCmd.Text; proxy = $txtProxy.Text; mode = $modeCombo.SelectedIndex; auto = $chkAuto.Checked; restart = $chkRestart.Checked
            autoConnect = $chkConnect.Checked; minTray = $chkMinTray.Checked; exitTray = $chkExitTray.Checked
            apps = @($script:Apps | ForEach-Object { @{ path = $_.Path; label = $_.Label; name = $_.Name } }) }
}
function Set-UiState([bool]$on) {
    $script:IsOn = $on
    if (-not $on) { $lblSub.Text = 'Normal internet, no tunnel' }
    elseif ($script:Mode -eq 'apps') { if ($script:WaitNote) { $lblSub.Text = $script:WaitNote } else { $lblSub.Text = 'Your chosen apps are tunnelled' } }
    else { $lblSub.Text = 'Your PC is tunnelled' }
    Send-State
}
function Get-SelfLaunch([string]$extra) {
    $a = @()
    if ($env:NT_DIR) { $a += ('"' + $env:NT_DIR + '"') }
    if ($extra -match '-AutoOn') { $a += '--auto-on' }
    if ($extra -match '-Tray') { $a += '--tray' }
    return @{ File = $env:NT_EXE; Args = ($a -join ' ') }
}
function Add-Path([string]$path) {
    if ($path -notmatch '\.exe$' -or -not (Test-Path -LiteralPath $path)) { return }
    $d = ''
    try { $d = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($path).FileDescription } catch {}
    if (-not $d) { $d = [System.IO.Path]::GetFileNameWithoutExtension($path) }
    Add-AppEntry $path $d
}

function Invoke-Command2($m) {
    switch ($m.cmd) {
        'toggle'  { if ($script:IsOn) { Turn-Off $true } else { Turn-On } }
        'preset'  { if ($presets.Contains([string]$m.value)) {
                        $v = $presets[[string]$m.value]; $combo.SelectedItem = [string]$m.value
                        $txtCmd.Text = $v.Cmd; $txtProxy.Text = $v.Proxy
                        if (-not $v.Proxy) { $modeCombo.SelectedIndex = 0 }; Save-Settings } }
        'command' { $txtCmd.Text = [string]$m.value; Save-Settings }
        'proxy'   { $txtProxy.Text = [string]$m.value; Save-Settings }
        'mode'    { $modeCombo.SelectedIndex = [int]$m.value; Save-Settings }
        'restart' { $chkRestart.Checked = [bool]$m.value; Save-Settings }
        'autoconnect' { $chkConnect.Checked = [bool]$m.value; Save-Settings }
        'mintray' { $chkMinTray.Checked = [bool]$m.value; Save-Settings }
        'exittray' { $chkExitTray.Checked = [bool]$m.value; Save-Settings }
        'auto'    { $chkAuto.Checked = [bool]$m.value; if ($chkAuto.Checked) { Save-Settings }; Set-Startup $chkAuto.Checked }
        'add'     { foreach ($p in @($m.value)) { Add-Path ([string]$p) } }
        'remove'  { $i = [int]$m.value; if ($i -ge 0 -and $i -lt $script:Apps.Count) { $script:Apps.RemoveAt($i); Save-Settings } }
        'running' { $script:Running = @(Get-RunningApps)
                    Send @{ type = 'running'; list = @($script:Running | ForEach-Object { @{ path = $_.Path; label = $_.Label } }) } }
        'quit'    { $script:Cancelled = $false
                    if ($script:IsOn) { Turn-Off $true }
                    if (-not $script:Cancelled) { $form.Quit = $true } }
    }
}

if (Test-Path $SettingsFile) {
    try {
        $s = Get-Content -Path $SettingsFile -Raw | ConvertFrom-Json
        # a preset that no longer exists (e.g. SpoofDPI from an older version) keeps the defaults instead of its old command
        if ($presets.Contains([string]$s.Preset)) {
            $combo.SelectedItem = [string]$s.Preset
            $txtCmd.Text = [string]$s.Cmd
            $txtProxy.Text = [string]$s.Proxy
        }
        foreach ($a in @($s.Apps)) { if ($a -and $a.Path) { [void]$script:Apps.Add([pscustomobject]@{ Name = [string]$a.Name; Path = [string]$a.Path; Label = [string]$a.Label; Aumid = $a.Aumid }) } }
        if ($null -ne $s.RestartOpen) { $chkRestart.Checked = [bool]$s.RestartOpen }
        # older versions: "start with Windows" also connected, so keep that for those users
        if ($null -ne $s.AutoConnect) { $chkConnect.Checked = [bool]$s.AutoConnect } else { $chkConnect.Checked = $chkAuto.Checked }
        if ($null -ne $s.MinTray) { $chkMinTray.Checked = [bool]$s.MinTray }
        if ($null -ne $s.ExitTray) { $chkExitTray.Checked = [bool]$s.ExitTray }
        if ([string]$s.Mode -eq 'apps' -and $txtProxy.Text) { $modeCombo.SelectedIndex = 1 }
    } catch { Write-Log ($_ | Out-String) }
}
if ($chkAuto.Checked) { try { Set-Startup $true } catch {} }

try {
    Repair-StaleProxy
    Set-UiState $false
    if ($AutoOn -or $chkConnect.Checked) { Turn-On $true; Send-State }
    # The idle wait is 150 ms, but a command from the window is still handled instantly: Read returns the
    # moment a line arrives, the timeout only decides how often the loop wakes when nothing happens.
    # On top of that the two watchers have their own interval, so an idle tunnel costs almost nothing.
    $lastApps = [datetime]::MinValue
    $lastTool = [datetime]::MinValue
    while (-not $form.Quit -and -not [Bridge]::Closed) {
        if ([Bridge]::Waiting.Count) { $line = [Bridge]::Waiting.Dequeue() } else { $line = [Bridge]::Read(150) }
        if ($line) {
            try { Invoke-Command2 ($line | ConvertFrom-Json) } catch { Write-Log ($_ | Out-String) }
            Send-State
        }
        if ($timer.Enabled) {
            $now = Get-Date
            $before = "$($script:IsOn)|$($lblSub.Text)"
            try {
                if (($now - $lastTool).TotalMilliseconds -ge 1000) { $lastTool = $now; Watch-Tool }
                if (($now - $lastApps).TotalMilliseconds -ge 150) { $lastApps = $now; Watch-Apps }
            } catch { Write-Log ($_ | Out-String) }
            if ($before -ne "$($script:IsOn)|$($lblSub.Text)") { Send-State }
        }
    }
}
finally {
    # also runs if the window crashed: never leave the internet pointing at a stopped proxy
    if ($script:IsOn) { Turn-Off }
    try { $script:Mutex.ReleaseMutex() } catch {}
}
