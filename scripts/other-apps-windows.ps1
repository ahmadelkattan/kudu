# Does the daemon make other apps heavier? Edge, with a fresh profile on a local page: its own
# accessibility page is read before any daemon runs (the control), then Edge is measured for
# -Minutes with no daemon and -Minutes with one, and the page is read again: did the daemon
# switch Edge's accessibility mode on?
#
#   powershell -ExecutionPolicy Bypass -File scripts\other-apps-windows.ps1 [-Minutes 5]
#
# CPU is Edge's whole process tree (the browser and its helpers: renderers, GPU, utility),
# found by the scratch profile folder on their command lines. The daemon runs on a scratch store
# with a dev key. Edge's DevTools port listens on 127.0.0.1 only, for this test's own profile.
# Everything the script started is closed and its folder removed at the end.
param([int]$Minutes = 5, [int]$Port = 9339)

# Native tools write progress to stderr, which Windows PowerShell 5.1 turns into errors under
# "Stop": exit codes are checked instead.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
cargo build -q --release --locked -p kudu-cli
if ($LASTEXITCODE -ne 0) { throw "the release build failed" }
$names = & "$root\target\release\kudu.exe" brand --json | ConvertFrom-Json
$exe = "$root\target\release\$($names.BIN).exe"

$edge = @("${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $edge) { Write-Host "SKIPPED: Edge is not installed"; exit 0 }

$scratch = Join-Path $env:TEMP ("$($names.BIN)-otherapps-" + $PID)
New-Item -ItemType Directory -Force $scratch | Out-Null
$edgeProfile = Join-Path $scratch "edge"
$page = Join-Path $scratch "page.html"
Set-Content -Path $page -Value "<!doctype html><title>other apps</title><h1>other apps</h1><p>A page left open.</p>"
$db = Join-Path $scratch "data\$($names.DB_FILE)"
$daemonArgs = @("--db", $db, "--dev-key-file", (Join-Path $scratch "dev.key"), "daemon")

function EdgeTree {
    Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" |
        Where-Object { $_.CommandLine -and $_.CommandLine.Contains($edgeProfile) }
}

function TreeCpuSeconds {
    $total = 0.0
    foreach ($p in EdgeTree) {
        $proc = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
        if ($proc) { $total += $proc.TotalProcessorTime.TotalSeconds }
    }
    $total
}

function MeasureEdge($label) {
    # CPU over the window, as % of one core: the tree's CPU time at each 5 s sample, summed
    # over intervals so a helper that exits mid-way doesn't count negative.
    $samples = [Math]::Max(1, $Minutes * 12)
    $used = 0.0
    $prev = @{}
    foreach ($p in EdgeTree) { $q = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue; if ($q) { $prev[$p.ProcessId] = $q.TotalProcessorTime.TotalSeconds } }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    for ($i = 0; $i -lt $samples; $i++) {
        Start-Sleep -Seconds 5
        $now = @{}
        foreach ($p in EdgeTree) { $q = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue; if ($q) { $now[$p.ProcessId] = $q.TotalProcessorTime.TotalSeconds } }
        foreach ($k in $now.Keys) { if ($prev.ContainsKey($k)) { $used += [Math]::Max(0, $now[$k] - $prev[$k]) } else { $used += $now[$k] } }
        $prev = $now
    }
    $wall = $sw.Elapsed.TotalSeconds
    $ws = 0; foreach ($p in EdgeTree) { $q = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue; if ($q) { $ws += $q.WorkingSet64 } }
    "{0}: Edge's tree {1:N2}% of one core over {2:N0} s; {3} processes, working set {4:N0} MB" -f $label, (100 * $used / $wall), $wall, @(EdgeTree).Count, ($ws / 1MB)
}

function A11yFlags {
    # A new tab on edge://accessibility, read through the DevTools protocol.
    try {
        $t = Invoke-RestMethod -Method Put -Uri "http://127.0.0.1:$Port/json/new?edge://accessibility" -TimeoutSec 10
    } catch {
        $t = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/new?edge://accessibility" -TimeoutSec 10
    }
    Start-Sleep -Seconds 3
    $ws = New-Object System.Net.WebSockets.ClientWebSocket
    $ct = [Threading.CancellationToken]::None
    $ws.ConnectAsync([Uri]$t.webSocketDebuggerUrl, $ct).Wait()
    $expr = "JSON.stringify(Array.from(document.querySelectorAll('input[type=checkbox]')).map(c => [c.id || c.name, c.checked]).concat([['text', (document.body.innerText || '').slice(0, 600)]]))"
    $msg = @{ id = 1; method = "Runtime.evaluate"; params = @{ expression = $expr; returnByValue = $true } } | ConvertTo-Json -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($msg)
    $ws.SendAsync((New-Object ArraySegment[byte] -ArgumentList @(,$bytes)), [Net.WebSockets.WebSocketMessageType]::Text, $true, $ct).Wait()
    $buf = New-Object byte[] 262144
    $sb = New-Object Text.StringBuilder
    do {
        $r = $ws.ReceiveAsync((New-Object ArraySegment[byte] -ArgumentList @(,$buf)), $ct).Result
        [void]$sb.Append([Text.Encoding]::UTF8.GetString($buf, 0, $r.Count))
    } while (-not $r.EndOfMessage)
    $ws.Dispose()
    ($sb.ToString() | ConvertFrom-Json).result.result.value
}

$daemon = $null
$edgeProc = $null
try {
    # Edge first, with no daemon at all: its accessibility flags then are the control.
    $edgeProc = Start-Process -FilePath $edge -PassThru -ArgumentList @(
        "--user-data-dir=$edgeProfile", "--no-first-run", "--no-default-browser-check", "--disable-sync",
        "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=$Port", "--new-window", $page)
    Start-Sleep -Seconds 20
    Write-Host "edge://accessibility before any daemon: $(A11yFlags)"
    Write-Host (MeasureEdge "daemon stopped")
    $daemon = Start-Process -FilePath $exe -ArgumentList $daemonArgs -PassThru -WindowStyle Hidden `
        -RedirectStandardError (Join-Path $scratch "daemon.err") -RedirectStandardOutput (Join-Path $scratch "daemon.out")
    Start-Sleep -Seconds 3
    Write-Host (MeasureEdge "daemon running")
    Write-Host "edge://accessibility after the daemon ran: $(A11yFlags)"
    Stop-Process -Id $daemon.Id -Force
    $daemon = $null
}
finally {
    if ($daemon) { Stop-Process -Id $daemon.Id -Force -ErrorAction SilentlyContinue }
    foreach ($p in EdgeTree) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 3
    Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
    Write-Host "cleaned up: $(-not (Test-Path $scratch))"
}
