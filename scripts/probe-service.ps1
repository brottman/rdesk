<#
.SYNOPSIS
Runs the temporary SYSTEM/session capture probe.

.DESCRIPTION
Installs a throwaway Windows service (rdesk-probe-temp) that launches
rdesk-probe.exe as SYSTEM inside the active console session. The probe captures
the active desktop with Windows Graphics Capture and GDI, optionally injects a
pointer move with SendInput, and writes a log to C:\ProgramData\rDeskProbe.

Must be run from an elevated PowerShell session. The service is deleted at the
end. Captured images are deleted after the run; the log is kept.

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\probe-service.ps1

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\probe-service.ps1 -Inject
#>
param(
    [switch]$Inject,
    [switch]$Secure
)

$ErrorActionPreference = 'Stop'

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this script from an elevated PowerShell session.'
}

$dir = 'C:\ProgramData\rDeskProbe'
$service = 'rdesk-probe-temp'
$exe = Join-Path $dir 'rdesk-probe.exe'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'src-tauri\target\release\rdesk-probe.exe'

if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
    throw "Build the probe first: cargo build --release -p rdesk-probe"
}

New-Item -ItemType Directory -Force -Path $dir | Out-Null
Copy-Item -Force -LiteralPath $source -Destination $exe

Get-ChildItem -LiteralPath $dir -File |
    Where-Object { $_.Name -in @('probe.log', 'result.txt', 'done.txt', 'wgc.jpg', 'gdi.ppm') } |
    Remove-Item -Force -ErrorAction SilentlyContinue

& sc.exe stop $service *> $null
& sc.exe delete $service *> $null

$arguments = "--service --out `"$dir`""
if ($Inject) {
    $arguments += ' --inject'
}
if ($Secure) {
    $arguments += ' --desktop winlogon --watch 30'
}

if ($Secure) {
    Write-Host ''
    Write-Host 'Lock this PC now (Win+L).' -ForegroundColor Yellow
    Write-Host 'The probe is on the Winlogon desktop for 30 seconds and will capture it.' -ForegroundColor Yellow
    Write-Host 'Unlock after a few seconds; the log is printed when the probe finishes.' -ForegroundColor Yellow
    Write-Host ''
}

try {
    New-Service -Name $service -BinaryPathName "`"$exe`" $arguments" -StartupType Manual | Out-Null
    Start-Service -Name $service

    $done = Join-Path $dir 'done.txt'
    $timeout = if ($Secure) { 90 } else { 30 }
    $deadline = (Get-Date).AddSeconds($timeout)
    while (-not (Test-Path -LiteralPath $done) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
    }
    if (-not (Test-Path -LiteralPath $done)) {
        Write-Warning "The probe did not finish within $timeout seconds."
    }
}
finally {
    & sc.exe stop $service *> $null
    Start-Sleep -Milliseconds 800
    & sc.exe delete $service *> $null
}

$log = Join-Path $dir 'probe.log'
if (Test-Path -LiteralPath $log) {
    Get-Content -LiteralPath $log
} else {
    Write-Warning "No probe log at $log"
}

# The images contain the host's screen. The log records what was verified.
Remove-Item -Force -ErrorAction SilentlyContinue `
    (Join-Path $dir 'wgc.jpg'), (Join-Path $dir 'gdi.ppm')
