<#
.SYNOPSIS
Builds the NSIS installer and publishes it to the update folder on superheavy.

.DESCRIPTION
Publishing is just a file copy. On launch every copy of rDesk reads the folder
listing at http://superheavy:8099/rdesk/ and offers the highest
rdesk-<version>.exe it finds there, so no manifest or catalog is written.

This script builds the bundle, renames the NSIS setup to that convention,
writes the .sha256 sidecar the app checks before installing, and copies both
to ~/updates/rdesk on the update host over your OpenSSH alias. The sidecar is
uploaded first and both files replace their destination in one rename, so a
client never sees a newer installer without its checksum.

The version comes from src-tauri/tauri.conf.json, which is also what the app
reports at runtime; bump it before publishing.

.PARAMETER SshHost
OpenSSH host or alias of the update host. Defaults to superheavy.

.PARAMETER RemoteRoot
Directory on the host, relative to the SSH user's home. Defaults to "updates",
so builds land in ~/updates/rdesk/.

.PARAMETER NoBuild
Publish the setup.exe already in the bundle folder instead of building.

.PARAMETER Bridge
Publish a small self-elevating wrapper (scripts/bridge-installer.nsi) that
embeds the setup instead of the setup itself. Needed while clients older than
0.1.10 exist: those builds start the download with CreateProcess, which fails
with error 740 for the per-machine installer and never shows UAC. The wrapper
is asInvoker, re-launches itself through the shell, and then runs the embedded
setup. The plain setup is uploaded alongside for manual installs.

.PARAMETER DryRun
Build and hash locally, print what would be uploaded, upload nothing.

.EXAMPLE
npm run publish:update

.EXAMPLE
.\scripts\publish-update.ps1 -DryRun

.EXAMPLE
.\scripts\publish-update.ps1 -NoBuild -Bridge
#>
[CmdletBinding()]
param(
    [string]$SshHost = 'superheavy',

    [string]$RemoteRoot = 'updates',

    [switch]$NoBuild,

    [switch]$Bridge,

    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# Must match APP_KEY in src-tauri/src/updates.rs: the client only reads names
# that start with "<app>-<version>".
$app = 'rdesk'

$repoRoot = Split-Path -Parent $PSScriptRoot

function Write-Step {
    param([string]$Message)
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Write-Detail {
    param([string]$Message)
    Write-Host "    $Message" -ForegroundColor DarkGray
}

# Quote a value for the POSIX shell used by ssh. Ported from the usual
# single-quote trick so paths with spaces or apostrophes survive.
function Quote-Posix {
    param([string]$Value)
    return "'" + $Value.Replace("'", "'\''") + "'"
}

function Invoke-Remote {
    param([Parameter(Mandatory = $true)][string]$Command)

    & ssh $SshHost $Command
    if ($LASTEXITCODE -ne 0) {
        throw "ssh failed on ${SshHost}: $Command"
    }
}

function Send-File {
    param(
        [Parameter(Mandatory = $true)][string]$LocalPath,
        [Parameter(Mandatory = $true)][string]$RemotePath
    )

    & scp $LocalPath "${SshHost}:${RemotePath}"
    if ($LASTEXITCODE -ne 0) {
        throw "scp failed while uploading to ${SshHost}:${RemotePath}"
    }
}

function Find-Makensis {
    $bundled = Join-Path $env:LOCALAPPDATA 'tauri/NSIS/makensis.exe'
    if (Test-Path -LiteralPath $bundled -PathType Leaf) {
        return $bundled
    }
    $command = Get-Command makensis -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }
    throw 'makensis was not found (looked in %LOCALAPPDATA%\tauri\NSIS and on PATH).'
}

$configPath = Join-Path $repoRoot 'src-tauri/tauri.conf.json'
if (-not (Test-Path -LiteralPath $configPath -PathType Leaf)) {
    throw "Not an rDesk checkout: $configPath is missing."
}

$config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
$version = ([string]$config.version).Trim()
if ($version.StartsWith('v') -or $version.StartsWith('V')) {
    $version = $version.Substring(1)
}
if (-not $version) {
    throw 'src-tauri/tauri.conf.json has no version.'
}
# Tauri names the NSIS output after productName ("rDesk"), so the bundle is
# matched on that name plus the version below.
$productName = [string]$config.productName
if (-not $productName) {
    throw 'src-tauri/tauri.conf.json has no productName.'
}

$releaseName = "$app-$version.exe"
$remoteDir = "$RemoteRoot/$app"
$remoteExe = "$remoteDir/$releaseName"
$remoteSidecar = "$remoteExe.sha256"
$bundleDir = Join-Path $repoRoot 'src-tauri/target/release/bundle/nsis'

Push-Location -LiteralPath $repoRoot
$tempDir = $null
try {
    if (-not $DryRun) {
        foreach ($tool in 'ssh', 'scp') {
            if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
                throw "$tool was not found on PATH. Install the OpenSSH client or use -DryRun."
            }
        }
    }

    if ($NoBuild) {
        Write-Step 'Skipping the build (-NoBuild)'
    }
    else {
        Write-Step "Building $app $version"
        & npm run tauri build
        if ($LASTEXITCODE -ne 0) {
            throw "npm run tauri build failed with exit code $LASTEXITCODE."
        }
    }

    if (-not (Test-Path -LiteralPath $bundleDir -PathType Container)) {
        throw "No bundle folder at $bundleDir. Build first, or drop -NoBuild."
    }

    # Tauri names the NSIS output <productName>_<version>_<arch>-setup.exe.
    # Matching both keeps a stale bundle, or another app's bundle, from being
    # published under this version number.
    $pattern = "${productName}_${version}_*-setup.exe"
    $setup = Get-ChildItem -LiteralPath $bundleDir -Filter '*setup.exe' |
        Where-Object { $_.Name -like $pattern } |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1
    if (-not $setup) {
        throw "No installer matching '$pattern' in $bundleDir. Bump the version or rebuild."
    }
    Write-Detail $setup.Name

    $tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("rdesk-publish-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tempDir -Force | Out-Null

    $localExe = Join-Path $tempDir $releaseName
    if ($Bridge) {
        Write-Step 'Wrapping the setup in the self-elevating update bridge'
        $makensis = Find-Makensis
        $bridgeScript = Join-Path $repoRoot 'scripts/bridge-installer.nsi'
        if (-not (Test-Path -LiteralPath $bridgeScript -PathType Leaf)) {
            throw "Missing bridge script: $bridgeScript"
        }
        & $makensis /V2 "/DSETUPFILE=$($setup.FullName)" "/DOUTFILE=$localExe" $bridgeScript
        if ($LASTEXITCODE -ne 0) {
            throw "makensis failed with exit code $LASTEXITCODE."
        }
        if (-not (Test-Path -LiteralPath $localExe -PathType Leaf)) {
            throw "The bridge was not created at $localExe."
        }
        Write-Detail ("bridge {0:N1} MB" -f ((Get-Item -LiteralPath $localExe).Length / 1MB))
    }
    else {
        Copy-Item -LiteralPath $setup.FullName -Destination $localExe
    }

    $hash = (Get-FileHash -LiteralPath $localExe -Algorithm SHA256).Hash.ToLowerInvariant()
    $size = (Get-Item -LiteralPath $localExe).Length
    $localSidecar = "$localExe.sha256"
    Set-Content -LiteralPath $localSidecar -Value "$hash  $releaseName" -NoNewline -Encoding ascii

    Write-Step "Hashed $releaseName"
    Write-Detail "SHA-256 $hash"
    Write-Detail ("{0:N1} MB" -f ($size / 1MB))

    if ($DryRun) {
        Write-Step 'Dry run: nothing was uploaded'
        Write-Detail "would upload ${SshHost}:$remoteExe"
        Write-Detail "would upload ${SshHost}:$remoteSidecar"
        return
    }

    Write-Step "Creating $remoteDir"
    Invoke-Remote -Command "mkdir -p $(Quote-Posix $remoteDir)"

    # Upload next to the destination, then rename into place: the sidecar first
    # so a checksum is always available, the installer second so a listing that
    # shows the new file already has its hash.
    $stamp = [Guid]::NewGuid().ToString('N')
    Write-Step 'Uploading the checksum'
    Send-File -LocalPath $localSidecar -RemotePath "$remoteSidecar.$stamp.tmp"
    Write-Step "Uploading $releaseName"
    Send-File -LocalPath $localExe -RemotePath "$remoteExe.$stamp.tmp"
    Invoke-Remote -Command (
        "mv -f $(Quote-Posix "$remoteSidecar.$stamp.tmp") $(Quote-Posix $remoteSidecar) && " +
        "mv -f $(Quote-Posix "$remoteExe.$stamp.tmp") $(Quote-Posix $remoteExe)"
    )

    if ($Bridge) {
        Write-Step 'Uploading the plain setup for manual installs'
        Send-File -LocalPath $setup.FullName -RemotePath "$remoteDir/rdesk_setup-$version.exe"
    }

    $url = "http://superheavy:8099/$app/$releaseName"
    Write-Host ''
    Write-Host "Published $app $version" -ForegroundColor Green
    Write-Detail "Installer: $url"
    Write-Detail "Checksum:  $url.sha256"
    Write-Detail 'Running copies offer it on their next launch (Settings > Updates > Check for updates tests it now).'
}
finally {
    Pop-Location
    if ($tempDir -and (Test-Path -LiteralPath $tempDir)) {
        Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
