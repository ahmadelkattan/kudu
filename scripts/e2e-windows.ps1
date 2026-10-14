# Runs the planted end-to-end tests on this Windows PC, one at a time.
#
#   powershell -ExecutionPolicy Bypass -File scripts\e2e-windows.ps1            # every test
#   powershell -ExecutionPolicy Bypass -File scripts\e2e-windows.ps1 e2e_4      # those matching (several: e2e_1,e2e_4)
#
# The UI tests start only after 10 minutes without input on this PC and stop as soon as someone
# uses it (-IdleS, or the product's E2E_IDLE_S variable, changes the 10 minutes).
# They close only what they opened. Every name comes from the binary (`brand --json`).
param([string]$Only = "", [int]$IdleS = 0)
$patterns = $Only -split ","

# Native tools write progress to stderr, which Windows PowerShell 5.1 turns into errors under
# "Stop": exit codes are checked instead.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "building..."
cargo build -q --workspace --all-targets
if ($LASTEXITCODE -ne 0) { throw "the build failed" }
$names = & "$root\target\debug\kudu.exe" brand --json | ConvertFrom-Json
Set-Item -Path ("env:" + $names.ENV_PREFIX + "E2E_BIN") -Value "$root\target\debug\$($names.BIN).exe"
if ($IdleS -gt 0) { Set-Item -Path ("env:" + $names.ENV_PREFIX + "E2E_IDLE_S") -Value $IdleS }

$tests = @(
    "e2e_1_app_switches_land_within_two_seconds",
    "e2e_2_document_state",
    "e2e_2b_office_signals_without_focus",
    "e2e_3_excluded_app",
    "e2e_4_browsers_fail_closed",
    "e2e_5_redaction_live",
    "e2e_6_nothing_recorded_while_locked_or_asleep",
    "e2e_7_taskkill_under_the_supervisor",
    "e2e_7b_install_and_uninstall_the_login_item",
    "e2e_8_pipe_acl_second_daemon_and_pause"
) | Where-Object { $t = $_; @($patterns | Where-Object { $t -like "*$_*" }).Count -gt 0 }

$results = @()
foreach ($t in $tests) {
    Write-Host "`n=== $t"
    $out = cargo test -q -p kudu-e2e --test windows -- --ignored --exact $t --nocapture --test-threads=1 2>&1 | Out-String
    $code = $LASTEXITCODE
    Write-Host $out
    $verdict = if ($code -ne 0) { "FAIL" } elseif ($out -match "SKIPPED: ([^\r\n]*)") { "SKIPPED ($($Matches[1]))" } else { "pass" }
    $results += [pscustomobject]@{ test = $t; result = $verdict }
}
# The tests' record of their own input (ui::ledger), kept between tests, not after.
Remove-Item -Force (Join-Path $env:TEMP "$($names.BIN)-e2e-input.txt") -ErrorAction SilentlyContinue
Write-Host "`n=== results"
$results | Format-Table -AutoSize | Out-String | Write-Host
if ($results | Where-Object { $_.result -eq "FAIL" }) { exit 1 }
