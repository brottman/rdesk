<#
.SYNOPSIS
Builds the service and session agent and stages them for Tauri's sidecar bundle.

.DESCRIPTION
Tauri's externalBin expects `<name>-<target-triple>.exe` next to the app
configuration. This script builds the workspace crates and copies the release
binaries into `src-tauri/binaries` under those names. The bundled files are
installed as `rdesk-service.exe` and `rdesk-agent.exe` next to `rDesk.exe`.
#>
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$tauriDir = Join-Path $repoRoot 'src-tauri'
$binaries = Join-Path $tauriDir 'binaries'

Push-Location $tauriDir
try {
    & cargo build --release -p rdesk-service -p rdesk-agent
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build for the service and agent failed with exit code $LASTEXITCODE"
    }

    $hostLine = & rustc -vV | Where-Object { $_ -like 'host:*' } | Select-Object -First 1
    if (-not $hostLine) {
        throw 'Could not determine the Rust host target triple.'
    }
    $triple = ($hostLine -split ':', 2)[1].Trim()

    New-Item -ItemType Directory -Force -Path $binaries | Out-Null
    foreach ($name in 'rdesk-service', 'rdesk-agent') {
        $source = Join-Path $tauriDir "target\release\$name.exe"
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
            throw "Missing release binary: $source"
        }
        Copy-Item -Force -LiteralPath $source -Destination (Join-Path $binaries "$name-$triple.exe")
    }

    Write-Host "Staged service/agent sidecars for $triple"
}
finally {
    Pop-Location
}
