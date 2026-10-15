# The real-day check on this Windows PC: what the owner shares after a day of normal use, and
# nothing more. The daemon's status (without the frontmost app), its budget measured from
# outside for -Minutes, and one day's metric totals: hours, switches and counts. Never an
# app's, a document's or a site's name, and never a window title.
#
#   powershell -ExecutionPolicy Bypass -File scripts\realday-windows.ps1 [-Day yyyy-MM-dd] [-Minutes 10]
#
# -Day defaults to today. Run it from the repository (it uses the release build's budget
# harness, built if missing); the daemon is the installed one.
param([string]$Day = "", [int]$Minutes = 10)

# Native tools write progress to stderr, which Windows PowerShell 5.1 turns into errors under
# "Stop": exit codes are checked instead.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
if (-not $Day) { $Day = Get-Date -Format yyyy-MM-dd }

$built = "$root\target\release\kudu.exe"
if (-not (Test-Path $built)) {
    cargo build -q --release --locked -p kudu-cli
    if ($LASTEXITCODE -ne 0) { throw "the release build failed" }
}
$names = & $built brand --json | ConvertFrom-Json
$exe = Join-Path $env:LOCALAPPDATA ("Programs\" + $names.DISPLAY_NAME + "\" + $names.BIN + ".exe")
if (-not (Test-Path $exe)) { throw "$($names.DISPLAY_NAME) is not installed ($exe)" }
$harness = "$root\target\release\$($names.BIN)-budget.exe"
if (-not (Test-Path $harness)) {
    cargo build -q --release --locked -p kudu-budget
    if ($LASTEXITCODE -ne 0) { throw "the budget harness didn't build" }
}

Write-Host "=== status"
& $exe status | Where-Object { $_ -notmatch "^frontmost:" } | Out-Host
$st = & $exe status --json | ConvertFrom-Json
if (-not $st.pid) { throw "the daemon isn't running" }

Write-Host "=== budget"
& $harness --pid $st.pid --duration ($Minutes * 60) --interval 1 --socket $st.socket --label "the installed daemon, $Minutes min, after a real day" | Out-Host

Write-Host "=== metrics totals, $Day"
$m = & $exe metrics --day $Day --json | ConvertFrom-Json
if (-not $m) { throw "no metrics for $Day" }
function Hours($ms) { "{0:N2} h" -f ($ms / 3600000) }
[ordered]@{
    active          = Hours $m.active_ms
    idle            = Hours $m.idle_ms
    locked          = Hours $m.locked_ms
    asleep          = Hours $m.asleep_ms
    excluded        = Hours $m.excluded_ms
    "after hours"   = Hours $m.after_hours_ms
    switches        = $m.switches
    "focus blocks"  = @($m.focus_blocks).Count
    apps            = @($m.per_app_ms.PSObject.Properties).Count
    documents       = @($m.per_doc_ms.PSObject.Properties).Count
    domains         = @($m.per_domain_ms.PSObject.Properties).Count
} | Format-Table -HideTableHeaders | Out-String | Write-Host
