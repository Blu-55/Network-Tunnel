# Windows QA harness only. It is not built, bundled or invoked by the app.
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$FakeTool,
    [double]$MaxCpuSeconds = 1.0,
    [int]$StartupSeconds = 12,
    [switch]$MeasureProcessTree
)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $Executable).Path

function Get-ProxyValues {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Internet Settings')
    try {
        $values = [ordered]@{}
        foreach ($name in 'ProxyEnable', 'ProxyServer', 'AutoConfigURL') {
            $present = $name -in $key.GetValueNames()
            $values[$name] = [ordered]@{
                Present = $present
                Kind = if ($present) { $key.GetValueKind($name).ToString() }
                Value = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            }
        }
        $values
    } finally { $key.Dispose() }
}

$initial = Get-ProxyValues
if ($initial.ProxyEnable.Value -ne 0 -or $initial.ProxyServer.Value -or $initial.AutoConfigURL.Value) {
    throw 'Run this smoke test only with a disabled, empty WinINet baseline.'
}
$root = Join-Path ([IO.Path]::GetTempPath()) ("nt-connected-" + [guid]::NewGuid())
$data = Join-Path $root 'roaming\NetworkTunnel'
New-Item -ItemType Directory -Path $data, "$root\local" -Force | Out-Null
$fixture = Join-Path $root 'AuditSelectedFixture.exe'
Copy-Item -LiteralPath $FakeTool -Destination $fixture

$origin = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$origin.Start()
$originPort = $origin.LocalEndpoint.Port
$reservation = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$reservation.Start()
$proxyPort = $reservation.LocalEndpoint.Port
$reservation.Stop()
@{
    Preset = 'GreenTunnel (proxy)'
    Mode = 'apps'
    Cmd = "green-tunnel --port $proxyPort"
    Proxy = "127.0.0.1:$proxyPort"
    AutoConnect = $false
    ExitTray = $false
    RestartOpen = $false
    Apps = @(@{ Name = 'AuditSelectedFixture.exe'; Path = $fixture; Label = 'Audit selected fixture' })
} | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath "$data\settings.json"
$launch = [Diagnostics.ProcessStartInfo]::new($exe)
$launch.UseShellExecute = $false
$launch.ArgumentList.Add('--auto-on')
$launch.Environment['APPDATA'] = "$root\roaming"
$launch.Environment['LOCALAPPDATA'] = "$root\local"
$proc = [Diagnostics.Process]::Start($launch)
$result = [ordered]@{
    Executable = (Get-FileHash -LiteralPath $exe).Hash
    AppMode = 'selected apps; direct protocol fixture, no browser was launched'
    Before = $initial
}
$client = $upstream = $null
try {
    $wait = [Diagnostics.Stopwatch]::StartNew()
    do {
        $client = [Net.Sockets.TcpClient]::new()
        try { $client.Connect('127.0.0.1', $proxyPort); break }
        catch { $client.Dispose(); $client = $null; Start-Sleep -Milliseconds 100 }
    } until ($proc.HasExited -or $wait.Elapsed.TotalSeconds -gt $StartupSeconds)
    if (!$client) { throw "The configured proxy did not listen within $StartupSeconds seconds." }

    $client.ReceiveTimeout = 3500
    $stream = $client.GetStream()
    $ascii = [Text.Encoding]::ASCII
    $stream.Write($ascii.GetBytes("CONNECT 127.0.0.1:$originPort HTTP/1.1`r`n`r`n"))
    $upstream = $origin.AcceptTcpClientAsync().WaitAsync([TimeSpan]::FromSeconds(4)).GetAwaiter().GetResult()
    $upstream.ReceiveTimeout = 3500
    $peer = $upstream.GetStream()
    $head = ''
    while (!$head.EndsWith("`r`n`r`n") -and $head.Length -lt 256) {
        $byte = $stream.ReadByte()
        if ($byte -lt 0) { break }
        $head += [char]$byte
    }
    if (!$head.StartsWith('HTTP/1.1 200')) { throw "CONNECT failed: $head" }
    $bytes = [byte[]]::new(12)
    $stream.Write($ascii.GetBytes('parity-probe'))
    $peer.ReadExactly($bytes)
    if ($ascii.GetString($bytes) -ne 'parity-probe') { throw 'Bad upstream payload' }
    $peer.Write($ascii.GetBytes('parity-reply'))
    $stream.ReadExactly($bytes)
    if ($ascii.GetString($bytes) -ne 'parity-reply') { throw 'Bad downstream payload' }
    $result.Connect = 'HTTP/1.1 200; both payloads exact'
    $result.During = Get-ProxyValues

    $pids = [Collections.Generic.HashSet[int]]::new()
    [void]$pids.Add($proc.Id)
    if ($MeasureProcessTree) {
        $processes = Get-CimInstance Win32_Process
        do {
            $count = $pids.Count
            foreach ($entry in $processes) {
                if ($pids.Contains($entry.ParentProcessId)) {
                    [void]$pids.Add($entry.ProcessId)
                }
            }
        } until ($pids.Count -eq $count)
    }
    $ids = [int[]]@($pids)
    $result.SampledProcessCount = $ids.Count
    $cpu = (Get-Process -Id $ids -ErrorAction SilentlyContinue | Measure-Object CPU -Sum).Sum
    $sample = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds 10
    $result.ConnectedSampleSeconds = $sample.Elapsed.TotalSeconds
    $ending = (Get-Process -Id $ids -ErrorAction SilentlyContinue | Measure-Object CPU -Sum).Sum
    $result.CpuSeconds = $ending - $cpu
    $result.MachineCpuPercent = [math]::Round(100 * $result.CpuSeconds / $result.ConnectedSampleSeconds / [Environment]::ProcessorCount, 3)
    $result.ChildProcesses = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id)" | Select-Object -ExpandProperty Name)
    if (!$proc.CloseMainWindow() -or !$proc.WaitForExit(4000)) { throw 'Clean GUI exit failed' }
    $result.ExitCode = $proc.ExitCode
    $closed = try { $stream.ReadByte() -eq -1 } catch [IO.IOException] {
        if ($_.Exception.InnerException.SocketErrorCode -eq 'ConnectionReset') { $true } else { throw }
    }
    if (!$closed) { throw 'Connected tunnel did not close' }
    $result.ConnectedSocketClosed = $true
} finally {
    if ($client) { $client.Dispose() }
    if ($upstream) { $upstream.Dispose() }
    $origin.Stop()
    if (!$proc.HasExited) {
        if (!$proc.CloseMainWindow() -or !$proc.WaitForExit(4000)) { $proc.Kill($true) }
    }
    $result.After = Get-ProxyValues
    $result | ConvertTo-Json -Depth 7
}
foreach ($state in $result.During, $result.After) {
    if (($state | ConvertTo-Json -Depth 5) -ne ($initial | ConvertTo-Json -Depth 5)) {
        throw 'Selected-apps smoke test changed the watched WinINet values.'
    }
}
if ($result.CpuSeconds -gt $MaxCpuSeconds) {
    throw "Connected idle consumed $($result.CpuSeconds) CPU seconds; expected at most $MaxCpuSeconds."
}
