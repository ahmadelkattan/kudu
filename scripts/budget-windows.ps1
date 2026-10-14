# The daemon's budget on this Windows PC, measured from outside.
#
#   powershell -ExecutionPolicy Bypass -File scripts\budget-windows.ps1 [-Minutes 60] [-QuietMinutes 15] [-IdleS 600]
#
# Installs the release build as a login item under a test label, on a scratch store with its
# key in Credential Manager (a test account), so it runs exactly as installed: under its
# supervisor, with no window. Then for -Minutes it samples the daemon once a second with the
# budget harness, while the workload test switches apps for all but the last -QuietMinutes
# (only if nobody has used the PC for -IdleS seconds and no screen saver has the screen; otherwise
# the hour is idle).
# At the end it uninstalls, wipes the store and the key, and removes the scratch folder.
param([int]$Minutes = 60, [int]$QuietMinutes = 15, [int]$IdleS = 0)

# Native tools write progress to stderr, which Windows PowerShell 5.1 turns into errors under
# "Stop": exit codes are checked instead.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

cargo build -q --release --locked -p kudu-cli -p kudu-budget
if ($LASTEXITCODE -ne 0) { throw "the release build failed" }
cargo build -q --locked -p kudu-e2e --tests
if ($LASTEXITCODE -ne 0) { throw "the test build failed" }
$names = & "$root\target\release\kudu.exe" brand --json | ConvertFrom-Json
$exe = "$root\target\release\$($names.BIN).exe"
$harness = "$root\target\release\$($names.BIN)-budget.exe"

$scratch = Join-Path $env:TEMP ("$($names.BIN)-budget-" + $PID)
New-Item -ItemType Directory -Force $scratch | Out-Null
$db = Join-Path $scratch "data\$($names.DB_FILE)"
$label = "$($names.BUNDLE_ID).budget"
$account = "budget-$PID"
$common = @("--db", $db, "--keychain-account", $account)

function Cleanup {
    & $exe @common uninstall --label $label | Out-Host
    & $exe @common wipe --yes | Out-Host
    Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
    Remove-Item -Force (Join-Path $env:TEMP "$($names.BIN)-e2e-input.txt") -ErrorAction SilentlyContinue
}

try {
    & $exe @common install --label $label | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "install failed" }
    $st = & $exe @common status --json | ConvertFrom-Json
    $daemonPid = $st.pid
    $pipe = $st.socket
    $sup = (Get-CimInstance Win32_Process -Filter "ProcessId=$daemonPid").ParentProcessId
    Write-Host "daemon pid $daemonPid, supervisor pid $sup"

    $switchS = [Math]::Max(0, ($Minutes - $QuietMinutes) * 60)
    Set-Item -Path ("env:" + $names.ENV_PREFIX + "BUDGET_SWITCH_S") -Value $switchS
    Set-Item -Path ("env:" + $names.ENV_PREFIX + "E2E_BIN") -Value $exe
    if ($IdleS -gt 0) { Set-Item -Path ("env:" + $names.ENV_PREFIX + "E2E_IDLE_S") -Value $IdleS }
    $workload = Start-Process -FilePath cargo -ArgumentList @(
        "test", "-q", "--locked", "-p", "kudu-e2e", "--test", "windows", "--",
        "--ignored", "--exact", "budget_workload", "--nocapture"
    ) -PassThru -NoNewWindow -RedirectStandardOutput "$scratch\workload.out" -RedirectStandardError "$scratch\workload.err"

    $json = Join-Path $scratch "budget.json"
    & $harness --pid $daemonPid --duration ($Minutes * 60) --interval 1 --socket $pipe `
        --json $json --label "daemon, $Minutes min (workload for $($Minutes - $QuietMinutes) min, then quiet)"
    $verdict = $LASTEXITCODE
    $workload.WaitForExit(120000) | Out-Null
    Get-Content "$scratch\workload.err" -ErrorAction SilentlyContinue | Select-String "workload:" | Out-Host

    # The supervisor's own share, briefly.
    & $harness --pid $sup --duration 60 --interval 1 --label "supervisor, 60 s" | Out-Host

    $after = & $exe @common status --json | ConvertFrom-Json
    $w = $after.watcher
    Write-Host ("watcher: {0} ticks, longest gap {1} ms, {2} late; {3} app switches, {4} window reads, {5} not read; office calls {6}, timeouts {7}; idle {8}" -f `
        $w.ticks, $w.max_tick_gap_ms, $w.late_ticks, $w.activations, $w.window_reads, $w.windows_not_read, $w.office_calls, $w.office_timeouts, $after.idle)
    Write-Host ("events stored {0}; flushes {1}; pages {2}" -f $after.events_stored, $after.flushes, $after.pages_written)
    Copy-Item $json (Join-Path $root "target\budget-windows.json") -Force
    exit $verdict
}
finally {
    Cleanup
}
