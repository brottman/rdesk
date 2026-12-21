<#
.SYNOPSIS
Builds the pure-Rust rDesk desktop app on Windows with the host service and
session agent packaged into a per-machine NSIS installer.

.DESCRIPTION
This is the Windows release builder for rDesk. It builds rdesk, rdesk-service
and rdesk-agent, installs the UI binary as rdesk.exe inside the package, and
invokes makensis on scripts/installer.nsi.

By default the installer is written to the standard release bundle path so
scripts/release.mjs, scripts/release.ps1 and scripts/publish-update.ps1 can
publish it as rdesk-<version>.exe. Pass -OutFile to write somewhere else.

Requires Windows with the Rust toolchain and makensis (found on PATH, in a
standard NSIS installation, or in a bundled NSIS tool folder under
%LOCALAPPDATA%). The installer uses the relaunch helper in
scripts/nsis/relaunch-user.ps1 only from the interactive finish page; silent
updates never reopen the GUI on the host or viewer.
#>
[CmdletBinding()]
param(
    [string]$OutFile
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$rootDir = $repoRoot
$package = Get-Content -Raw (Join-Path $repoRoot 'package.json') | ConvertFrom-Json
$version = ([string]$package.version).Trim().TrimStart('v', 'V')
if (-not $version) {
    throw 'package.json has no version.'
}
if (-not $OutFile) {
    $bundleDir = Join-Path $rootDir 'target\release\bundle\nsis'
    New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null
    $OutFile = Join-Path $bundleDir "rDesk_${version}_x64-setup.exe"
}
$outDir = Split-Path -Parent $OutFile
if ($outDir) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}

# NSIS requires a 4-part VIProductVersion; release versions are x.y.z.
$versionWithBuild = if ($version -match '^\d+\.\d+\.\d+$') { "$version.0" } else { "$version" }

function Find-Makensis {
    $candidates = @()
    if ($env:LOCALAPPDATA) {
        $candidates += Join-Path $env:LOCALAPPDATA 'Programs\NSIS\makensis.exe'
        $candidates += @(Get-ChildItem -LiteralPath $env:LOCALAPPDATA -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName 'NSIS\makensis.exe' })
    }
    foreach ($root in @($env:ProgramFiles, [Environment]::GetEnvironmentVariable('ProgramFiles(x86)'))) {
        if ($root) {
            $candidates += Join-Path $root 'NSIS\makensis.exe'
        }
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $candidate
        }
    }
    $command = Get-Command makensis -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }
    throw 'makensis was not found (looked in standard NSIS locations, LocalAppData tool folders, and PATH).'
}

Push-Location $rootDir
try {
    & cargo build --release -p rdesk -p rdesk-service -p rdesk-agent
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $release = Join-Path $rootDir 'target\release'
    $binary = Join-Path $release 'rdesk.exe'
    $service = Join-Path $release 'rdesk-service.exe'
    $agent = Join-Path $release 'rdesk-agent.exe'
    foreach ($path in @($binary, $service, $agent)) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Missing release binary: $path"
        }
    }

    $makensis = Find-Makensis

    $relaunchScript = Join-Path $PSScriptRoot 'nsis\relaunch-user.ps1'
    if (-not (Test-Path -LiteralPath $relaunchScript -PathType Leaf)) {
        throw "Missing installer relaunch helper: $relaunchScript"
    }
    $icon = Join-Path $rootDir 'icons\icon.ico'
    if (-not (Test-Path -LiteralPath $icon -PathType Leaf)) {
        throw "Missing application icon: $icon"
    }

    $script = Join-Path $PSScriptRoot 'installer.nsi'
    $arguments = @(
        '/V2',
        "/DBINARY=$binary",
        "/DSERVICE=$service",
        "/DAGENT=$agent",
        "/DVERSION=$version",
        "/DVERSIONWITHBUILD=$versionWithBuild",
        "/DOUTFILE=$OutFile",
        "/DRELAUNCH_SCRIPT=$relaunchScript",
        "/DICON=$icon",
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
