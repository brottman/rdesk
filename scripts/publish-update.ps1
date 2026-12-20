<#
.SYNOPSIS
Builds the NSIS installer and publishes it as a GitHub release.

.DESCRIPTION
Releases live on https://github.com/brottman/rdesk/releases, which every copy of
rDesk reads through the public releases API (the shared rdesk-core updater code).
There is no server to keep running and no folder listing to maintain.

Publishing builds the rDesk desktop installer on Windows through
scripts/build-windows.ps1, creates the release for the version in
package.json (tag `v<version>`), names the setup `rdesk-<version>.exe`, and
uploads it together with a `.sha256` sidecar. Republishing the same version
replaces the existing asset, so a failed upload can simply be retried.

Needs a GitHub token with `contents: write` on the repository, in GITHUB_TOKEN or
GH_TOKEN. A release is published, not drafted, so running copies see it
immediately: bump the version before publishing.

The version comes from package.json (kept in sync with Cargo.toml), which is
also what the app reports at runtime.

.PARAMETER Repo
owner/name of the repository. Defaults to brottman/rdesk.

.PARAMETER Tag
Release tag. Defaults to v<version>.

.PARAMETER NoBuild
Publish the setup.exe already in the bundle folder instead of building.

.PARAMETER Bridge
Publish a small self-elevating wrapper (scripts/bridge-installer.nsi) that
embeds the setup instead of the setup itself. Needed while clients older than
0.1.10 exist: those builds start the download with CreateProcess, which fails
with error 740 for the per-machine installer and never shows UAC. The wrapper
is asInvoker, re-launches itself through the shell, and then runs the embedded
setup. The plain setup is published as a second asset for manual installs.

.PARAMETER Draft
Create the release as a draft. Clients do not see drafts, so this is for a
staged upload you publish by hand on github.com.

.PARAMETER Prerelease
Mark the release as a prerelease. Clients skip prereleases.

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
    [string]$Repo = 'brottman/rdesk',

    [string]$Tag,

    [switch]$NoBuild,

    [switch]$Bridge,

    [switch]$Draft,

    [switch]$Prerelease,

    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# Must match APP_KEY in crates/rdesk-core/src/updates.rs: the client only reads assets
# named "<app>-<version>.exe".
$app = 'rdesk'

$repoRoot = Split-Path -Parent $PSScriptRoot
$apiRoot = "https://api.github.com/repos/$Repo"
$uploadRoot = "https://uploads.github.com/repos/$Repo"

function Write-Step {
    param([string]$Message)
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Write-Detail {
    param([string]$Message)
    Write-Host "    $Message" -ForegroundColor DarkGray
}

function Get-Token {
    foreach ($name in 'GITHUB_TOKEN', 'GH_TOKEN') {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { return $value.Trim() }
    }
    if ($DryRun) { return $null }
    throw 'Set GITHUB_TOKEN (or GH_TOKEN) to a token with contents:write on the repository.'
}

function Invoke-GitHub {
    param(
        [Parameter(Mandatory = $true)][string]$Method,
        [Parameter(Mandatory = $true)][string]$Uri,
        [string]$Body,
        [switch]$AllowMissing
    )

    $headers = @{
        Authorization          = "Bearer $script:token"
        Accept                 = 'application/vnd.github+json'
        'X-GitHub-Api-Version' = '2022-11-28'
        'User-Agent'           = 'rdesk-publisher'
    }

    try {
        if ($Body) {
            return Invoke-RestMethod -Method $Method -Uri $Uri -Headers $headers -Body $Body `
                -ContentType 'application/json; charset=utf-8'
        }
        return Invoke-RestMethod -Method $Method -Uri $Uri -Headers $headers
    }
    catch {
        $status = $null
        if ($_.Exception.PSObject.Properties['Response'] -and $_.Exception.Response) {
            $status = [int]$_.Exception.Response.StatusCode
        }
        if ($AllowMissing -and $status -eq 404) { return $null }
        throw
    }
}

function Find-Makensis {
    $candidates = @()
    if ($env:LOCALAPPDATA) {
        $candidates += Join-Path $env:LOCALAPPDATA 'Programs/NSIS/makensis.exe'
        $candidates += @(Get-ChildItem -LiteralPath $env:LOCALAPPDATA -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName 'NSIS/makensis.exe' })
    }
    foreach ($root in @($env:ProgramFiles, [Environment]::GetEnvironmentVariable('ProgramFiles(x86)'))) {
        if ($root) {
            $candidates += Join-Path $root 'NSIS/makensis.exe'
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

$packagePath = Join-Path $repoRoot 'package.json'
if (-not (Test-Path -LiteralPath $packagePath -PathType Leaf)) {
    throw "Not an rDesk checkout: $packagePath is missing."
}
$buildScript = Join-Path $repoRoot 'scripts/build-windows.ps1'
if (-not (Test-Path -LiteralPath $buildScript -PathType Leaf)) {
    throw "Missing Windows builder: $buildScript"
}

$config = Get-Content -LiteralPath $packagePath -Raw | ConvertFrom-Json
$version = ([string]$config.version).Trim()
if ($version.StartsWith('v') -or $version.StartsWith('V')) {
    $version = $version.Substring(1)
}
if (-not $version) {
    throw 'package.json has no version.'
}
if (-not $Tag) {
    $Tag = "v$version"
}
$productName = 'rDesk'

$releaseName = "$app-$version.exe"
$sidecarName = "$releaseName.sha256"
$bundleDir = Join-Path $repoRoot 'target/release/bundle/nsis'

$script:token = Get-Token

Push-Location -LiteralPath $repoRoot
$tempDir = $null
try {
    if ($NoBuild) {
        Write-Step 'Skipping the build (-NoBuild)'
    }
    else {
        Write-Step "Building $app $version"
        & powershell -NoProfile -ExecutionPolicy Bypass -File $buildScript
        if ($LASTEXITCODE -ne 0) {
            throw "scripts/build-windows.ps1 failed with exit code $LASTEXITCODE."
        }
    }

    if (-not (Test-Path -LiteralPath $bundleDir -PathType Container)) {
        throw "No bundle folder at $bundleDir. Build first, or drop -NoBuild."
    }

    # The installer is named <productName>_<version>_<arch>-setup.exe. Matching
    # both keeps a stale bundle from being published under this version.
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
    $uploads = @()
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
        # The plain setup goes alongside it, for installs done by hand.
        $uploads += [pscustomobject]@{
            Path = $setup.FullName
            Name = "${app}_setup-$version.exe"
        }
    }
    else {
        Copy-Item -LiteralPath $setup.FullName -Destination $localExe
    }
    $uploads = @([pscustomobject]@{ Path = $localExe; Name = $releaseName }) + $uploads

    if ($env:RDESK_SIGN_PFX -or $env:RDESK_SIGN_THUMBPRINT) {
        $signScript = Join-Path $repoRoot 'scripts/sign-windows.ps1'
        if (-not (Test-Path -LiteralPath $signScript -PathType Leaf)) {
            throw "Missing signing helper: $signScript"
        }
        & $signScript $localExe
    }
    elseif (-not $DryRun) {
        throw 'Set RDESK_SIGN_PFX and RDESK_SIGN_PASSWORD (or RDESK_SIGN_THUMBPRINT) to sign the installer.'
    }
    else {
        Write-Warning 'No signing certificate configured; the dry-run installer is unsigned.'
    }

    $hash = (Get-FileHash -LiteralPath $localExe -Algorithm SHA256).Hash.ToLowerInvariant()
    $size = (Get-Item -LiteralPath $localExe).Length
    $localSidecar = "$localExe.sha256"
    Set-Content -LiteralPath $localSidecar -Value "$hash  $releaseName" -NoNewline -Encoding ascii
    $uploads += [pscustomobject]@{ Path = $localSidecar; Name = $sidecarName }

    Write-Step "Hashed $releaseName"
    Write-Detail "SHA-256 $hash"
    Write-Detail ("{0:N1} MB" -f ($size / 1MB))

    if ($DryRun) {
        Write-Step 'Dry run: nothing was published'
        Write-Detail "would create release $Tag on $Repo"
        foreach ($upload in $uploads) {
            Write-Detail "would upload $($upload.Name)"
        }
        return
    }

    $body = @"
rDesk $version

Copies of rDesk older than this version offer it on their next launch.
"@

    Write-Step "Creating release $Tag on $Repo"
    $payload = @{
        tag_name   = $Tag
        name       = "rDesk $version"
        body       = $body
        draft      = [bool]$Draft
        prerelease = [bool]$Prerelease
    } | ConvertTo-Json -Compress

    $release = $null
    try {
        $release = Invoke-GitHub -Method Post -Uri "$apiRoot/releases" -Body $payload
    }
    catch {
        # A republish of the same version reuses the existing release.
        $existing = Invoke-GitHub -Method Get -Uri "$apiRoot/releases/tags/$Tag" -AllowMissing
        if (-not $existing) { throw }
        $release = $existing
        Write-Detail "reusing the existing release (id $($release.id))"
    }
    if (-not $release.id) {
        throw 'GitHub did not return a release id.'
    }

    # Same-name assets are replaced so a retry never leaves two installers.
    $assets = Invoke-GitHub -Method Get -Uri "$apiRoot/releases/$($release.id)/assets"
    foreach ($upload in $uploads) {
        $stale = $assets | Where-Object { $_.name -eq $upload.Name }
        foreach ($asset in $stale) {
            Write-Detail "removing the previous $($asset.name)"
            Invoke-GitHub -Method Delete -Uri "$apiRoot/releases/$($release.id)/assets/$($asset.id)" | Out-Null
        }
    }

    foreach ($upload in $uploads) {
        Write-Step "Uploading $($upload.Name)"
        # curl.exe (shipped with Windows) streams the file; Invoke-RestMethod would
        # buffer 100+ MB of installer into a string first.
        & curl.exe -sS -f -X POST `
            -H "Authorization: Bearer $script:token" `
            -H 'Content-Type: application/octet-stream' `
            -H 'User-Agent: rdesk-publisher' `
            --data-binary "@$($upload.Path)" `
            "$uploadRoot/releases/$($release.id)/assets?name=$([uri]::EscapeDataString($upload.Name))"
        if ($LASTEXITCODE -ne 0) {
            throw "Uploading $($upload.Name) failed with exit code $LASTEXITCODE."
        }
        Write-Host ''
    }

    $url = "https://github.com/$Repo/releases/tag/$Tag"
    Write-Host ''
    Write-Host "Published $app $version" -ForegroundColor Green
    Write-Detail "Release:   $url"
    Write-Detail "Installer: https://github.com/$Repo/releases/download/$Tag/$releaseName"
    Write-Detail 'Running copies offer it on their next launch (Settings > Updates > Check for updates tests it now).'
}
finally {
    Pop-Location
    if ($tempDir -and (Test-Path -LiteralPath $tempDir)) {
        Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
