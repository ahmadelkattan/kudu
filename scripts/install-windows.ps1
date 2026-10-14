# Installs the dev build of the daemon for this user: no admin rights, no dialog.
#
#   powershell -ExecutionPolicy Bypass -File install-windows.ps1
#
# Run from the repository it builds the release binary first; run from the unzipped CI dev build
# it uses the binary beside it. Every name comes from the binary itself (`brand --json`). The
# binary's `install` copies it to the user's programs folder, creates the database key in
# Credential Manager, adds the login item (HKCU's Run key) and starts the daemon under its
# supervisor. To remove it: the installed binary's `uninstall`, then `wipe --yes`.
#
# Unsigned: on a PC with Smart App Control on, Windows refuses to run it at all.

# Native tools write progress to stderr, which Windows PowerShell 5.1 turns into errors under
# "Stop": exit codes are checked instead.
$ErrorActionPreference = "Continue"
$here = $PSScriptRoot
$root = Split-Path -Parent $here

$bin = Get-ChildItem -Path $here -Filter "*.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($bin) {
    $exe = $bin.FullName
} else {
    Set-Location $root
    cargo build -q --release --locked -p kudu-cli
    if ($LASTEXITCODE -ne 0) { throw "the release build failed" }
    $exe = "$root\target\release\kudu.exe"
}
$names = & $exe brand --json | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or -not $names) { throw "$exe did not run (Smart App Control blocks unsigned builds)" }

& $exe install
if ($LASTEXITCODE -ne 0) { throw "install failed" }
$installed = Join-Path $env:LOCALAPPDATA ("Programs\" + $names.DISPLAY_NAME + "\" + $names.BIN + ".exe")
Write-Host ""
Write-Host "$($names.DISPLAY_NAME) is installed and recording. Use it as:"
Write-Host "  & '$installed' status"
Write-Host "  & '$installed' probe"
Write-Host "  & '$installed' uninstall; & '$installed' wipe --yes"
