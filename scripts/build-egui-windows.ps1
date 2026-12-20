<#
.SYNOPSIS
Builds the pure-Rust egui desktop app on Windows with the host service and
session agent packaged into a per-machine NSIS installer.

.DESCRIPTION
This is the egui counterpart of the Tauri installer. It builds rdesk-egui,
rdesk-service and rdesk-agent, then invokes makensis on
scripts/egui-installer.nsi. The installer places rDesk-egui.exe next to the
sidecars, registers the rDeskHost service, and creates firewall rules. It is a
separate output from the Tauri release asset (`rdesk-<version>.exe`).

Requires Windows with the Rust toolchain and makensis (Tauri's bundled NSIS at
%LOCALAPPDATA%\tauri\NSIS is used when present).
#>
[CmdletBinding()]
param(
    [string]$OutFile
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$tauriDir = Join-Path $repoRoot 'src-tauri'
$version = (Get-Content -Raw (Join-Path $repoRoot 'package.json') | ConvertFrom-Json).version
if (-not $OutFile) {
    $artifacts = Join-Path $repoRoot 'artifacts'
    New-Item -ItemType Directory -Force -Path $artifacts | Out-Null
    $OutFile = Join-Path $artifacts "rdesk-egui-$version-setup.exe"
}

Push-Location $tauriDir
try {
    & cargo build --release -p rdesk-egui -p rdesk-service -p rdesk-agent
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $release = Join-Path $tauriDir 'target\release'
    $binary = Join-Path $release 'rdesk-egui.exe'
    $service = Join-Path $release 'rdesk-service.exe'
    $agent = Join-Path $release 'rdesk-agent.exe'
    foreach ($path in @($binary, $service, $agent)) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Missing release binary: $path"
        }
    }

    $makensis = Join-Path $env:LOCALAPPDATA 'tauri\NSIS\makensis.exe'
    if (-not (Test-Path -LiteralPath $makensis -PathType Leaf)) {
        $command = Get-Command makensis -ErrorAction SilentlyContinue
        if (-not $command) {
            throw 'makensis was not found (looked in %LOCALAPPDATA%\tauri\NSIS and on PATH).'
        }
        $makensis = $command.Source
    }

    $script = Join-Path $PSScriptRoot 'egui-installer.nsi'
    & $makensis /V2 "/DBINARY=$binary" "/DSERVICE=$service" "/DAGENT=$agent" "/DVERSION=$version" "/DOUTFILE=$OutFile" $script
    if ($LASTEXITCODE -ne 0) {
        throw "makensis failed with exit code $LASTEXITCODE"
    }
    Write-Host "Built $OutFile"
}
finally {
    Pop-Location
}
