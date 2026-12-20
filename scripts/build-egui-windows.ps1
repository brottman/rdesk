<#
.SYNOPSIS
Builds the pure-Rust egui desktop app on Windows with the host service and
session agent packaged into a per-machine NSIS installer.

.DESCRIPTION
This is the Windows release builder for rDesk after the egui migration. It
builds rdesk-egui, rdesk-service and rdesk-agent, installs the egui binary as
rdesk.exe inside the package, and invokes makensis on scripts/egui-installer.nsi.

By default the installer is written to the same bundle path and filename that
Tauri used, so scripts/release.mjs, scripts/release.ps1 and
scripts/publish-update.ps1 can publish it as rdesk-<version>.exe without any
release-specific changes. Pass -OutFile to write somewhere else.

Requires Windows with the Rust toolchain and makensis (Tauri's bundled NSIS at
%LOCALAPPDATA%\tauri\NSIS is used when present). The installer uses the
relaunch helper in scripts/nsis/relaunch-user.ps1 to start the app as the
signed-in user after silent updates or from the finish page.
#>
[CmdletBinding()]
param(
    [string]$OutFile
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$tauriDir = Join-Path $repoRoot 'src-tauri'
$package = Get-Content -Raw (Join-Path $repoRoot 'package.json') | ConvertFrom-Json
$version = ([string]$package.version).Trim().TrimStart('v', 'V')
if (-not $version) {
    throw 'package.json has no version.'
}
if (-not $OutFile) {
    $bundleDir = Join-Path $tauriDir 'target\release\bundle\nsis'
    New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null
    $OutFile = Join-Path $bundleDir "rDesk_${version}_x64-setup.exe"
}
$outDir = Split-Path -Parent $OutFile
if ($outDir) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}

# Tauri's NSIS requires a 4-part VIProductVersion; release versions are x.y.z.
$versionWithBuild = if ($version -match '^\d+\.\d+\.\d+$') { "$version.0" } else { "$version" }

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

    $relaunchScript = Join-Path $PSScriptRoot 'nsis\relaunch-user.ps1'
    if (-not (Test-Path -LiteralPath $relaunchScript -PathType Leaf)) {
        throw "Missing installer relaunch helper: $relaunchScript"
    }

    $script = Join-Path $PSScriptRoot 'egui-installer.nsi'
    $arguments = @(
        '/V2',
        "/DBINARY=$binary",
        "/DSERVICE=$service",
        "/DAGENT=$agent",
        "/DVERSION=$version",
        "/DVERSIONWITHBUILD=$versionWithBuild",
        "/DOUTFILE=$OutFile",
        "/DRELAUNCH_SCRIPT=$relaunchScript",
        $script
    )
    & $makensis @arguments
    if ($LASTEXITCODE -ne 0) {
        throw "makensis failed with exit code $LASTEXITCODE."
    }
    if (-not (Test-Path -LiteralPath $OutFile -PathType Leaf)) {
        throw "makensis did not create $OutFile"
    }
    Write-Host "Built $OutFile"
}
finally {
    Pop-Location
}
