<#
.SYNOPSIS
Bumps the app version when asked, builds the bundle, and publishes the update.

.DESCRIPTION
With -NoBump, builds and publishes the version already in the tree. This is
what `npm run publish` uses, because the agent bumps the version with each code
change instead of the release script bumping it again.

Without -NoBump, bumps every version field in the checkout keeps in sync:

  package.json
  Cargo.toml
  Cargo.lock

It builds the pure-Rust Windows installer through scripts/build-windows.ps1.
With -NoPublish it stops after the build; otherwise it runs
scripts/publish-update.ps1 to publish the installer as a GitHub release. All recent rDesktop/rPDF/rTerminal/rText style
checkouts use that publisher, so this script works in any of them.

.PARAMETER Bump
patch, minor, major, or an explicit version such as 0.2.0. Defaults to patch.

.PARAMETER NoBump
Publish the version already in the tree. Do not change any version field.

.PARAMETER RepoRoot
Checkout to release. Defaults to the parent of this script, so the script can
be copied into each project's scripts folder.

.PARAMETER NoBuild
Publish the installer already in the bundle folder.

.PARAMETER NoPublish
Build, but do not upload anything.

.PARAMETER BumpOnly
Only update the version files. Do not build or publish.

.PARAMETER DryRun
Show the version bump and the publish command without changing any files.

.PARAMETER Repo
Passed through to publish-update.ps1: owner/name of the GitHub repository.

.PARAMETER Tag
Passed through to publish-update.ps1. Defaults to v<version>.

.PARAMETER Draft
Passed through to publish-update.ps1 (clients skip drafts).

.PARAMETER Prerelease
Passed through to publish-update.ps1 (clients skip prereleases).

.PARAMETER Bridge
Passed through to publish-update.ps1 for apps that support the update bridge.

.EXAMPLE
npm run publish

.EXAMPLE
powershell -File scripts/release.ps1 -Bump minor

.EXAMPLE
powershell -File scripts/release.ps1 -NoBump -DryRun
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Bump = 'patch',

    [switch]$NoBump,

    [string]$RepoRoot,

    [switch]$NoBuild,

    [switch]$NoPublish,

    [switch]$BumpOnly,

    [switch]$DryRun,

    [string]$Repo,

    [string]$Tag,

    [switch]$Draft,

    [switch]$Prerelease,

    [switch]$Bridge
)

$ErrorActionPreference = 'Stop'

function Write-Step {
    param([string]$Message)
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Write-Detail {
    param([string]$Message)
    Write-Host "    $Message" -ForegroundColor DarkGray
}

function Get-FileVersion {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Pattern
    )

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $null
    }
    $text = [System.IO.File]::ReadAllText($Path)
    $match = [regex]::Match($text, $Pattern)
    if (-not $match.Success) {
        return $null
    }
    # Every pattern ends with the version in a quoted string.
    $value = [regex]::Match($match.Value, '"([^"]+)"\s*$')
    if (-not $value.Success) {
        return $null
    }
    return $value.Groups[1].Value.Trim()
}

function Set-FileVersion {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Pattern,
        [Parameter(Mandatory = $true)][string]$Version
    )

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }
    $text = [System.IO.File]::ReadAllText($Path)
    $regex = [regex]$Pattern
    $match = $regex.Match($text)
    if (-not $match.Success) {
        throw "Could not find the version field in $Path."
    }

    $replacement = '${1}' + $Version + '${2}'
    $updated = $regex.Replace($text, $replacement, 1)
    if ($updated -eq $text) {
        return $false
    }
    [System.IO.File]::WriteAllText($Path, $updated)
    return $true
}

function Get-NextVersion {
    param(
        [Parameter(Mandatory = $true)][string]$Current,
        [Parameter(Mandatory = $true)][string]$Bump
    )

    $currentMatch = [regex]::Match($Current, '^(\d+)\.(\d+)\.(\d+)')
    if (-not $currentMatch.Success) {
        throw "The current version '$Current' is not a semantic version."
    }

    $requested = $Bump.Trim().TrimStart('v', 'V')
    if ($requested -match '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') {
        return $requested
    }

    $major = [int]$currentMatch.Groups[1].Value
    $minor = [int]$currentMatch.Groups[2].Value
    $patch = [int]$currentMatch.Groups[3].Value
    switch ($requested.ToLowerInvariant()) {
        'patch' { return "$major.$minor.$($patch + 1)" }
        'minor' { return "$major.$($minor + 1).0" }
        'major' { return "$($major + 1).0.0" }
        default {
            throw "Bump must be patch, minor, major, or an explicit version such as 0.2.0."
        }
    }
}

# The JSON patterns match one key/value pair. The Cargo.toml pattern is limited
# to the [package] section so dependency versions are never touched.
$jsonVersionPattern = '("version"\s*:\s*")[^"]+(")'


if (-not $RepoRoot) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}
if (-not (Test-Path -LiteralPath $RepoRoot -PathType Container)) {
    throw "Repository folder not found: $RepoRoot"
}
$RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).Path

$packagePath = Join-Path $RepoRoot 'package.json'
$cargoPath = Join-Path $RepoRoot 'Cargo.toml'
$cargoLockPath = Join-Path $RepoRoot 'Cargo.lock'

if (-not (Test-Path -LiteralPath $cargoPath -PathType Leaf)) {
    throw "Not an rDesk checkout: $cargoPath is missing."
}

$cargoText = if (Test-Path -LiteralPath $cargoPath -PathType Leaf) {
    [System.IO.File]::ReadAllText($cargoPath)
}
else {
    ''
}
$crateMatch = [regex]::Match($cargoText, '(?ms)\[package\][\s\S]*?^name\s*=\s*"([^"]+)"')
$crateName = if ($crateMatch.Success) { $crateMatch.Groups[1].Value } else { $null }
# Most apps keep the version in [package]. A workspace app can inherit it from
# [workspace.package] instead (rDesk does), so both locations are candidates.
$cargoVersionPatterns = @(
    [pscustomobject]@{
        Pattern = '(?ms)(\[package\][\s\S]*?^version\s*=\s*")[^"]+(")'
        Label = 'Cargo.toml'
    }
    [pscustomobject]@{
        Pattern = '(?ms)(\[workspace\.package\][\s\S]*?^version\s*=\s*")[^"]+(")'
        Label = 'Cargo.toml [workspace.package]'
    }
)
# Collect the package names whose versions Cargo.lock mirrors. A single-package
# crate has one [package] entry; a Cargo workspace lists member manifests whose
# packages inherit the workspace version.
$crateNames = @()
if ($crateName) {
    $crateNames += $crateName
}
else {
    $workspaceMembers = [regex]::Match($cargoText, '(?ms)\[workspace\][\s\S]*?\bmembers\s*=\s*\[([^\]]*)\]')
    if ($workspaceMembers.Success) {
        foreach ($memberMatch in [regex]::Matches($workspaceMembers.Groups[1].Value, '"([^"]+)"')) {
            $memberManifest = Join-Path (Join-Path $RepoRoot $memberMatch.Groups[1].Value) 'Cargo.toml'
            if (Test-Path -LiteralPath $memberManifest -PathType Leaf) {
                $memberText = [System.IO.File]::ReadAllText($memberManifest)
                $memberName = [regex]::Match($memberText, '(?ms)\[package\][\s\S]*?^name\s*=\s*"([^"]+)"')
                if ($memberName.Success) {
                    $crateNames += $memberName.Groups[1].Value
                }
            }
        }
    }
}
$cargoLockUpdates = @()
foreach ($name in ($crateNames | Select-Object -Unique)) {
    $cargoLockUpdates += [pscustomobject]@{
        Path    = $cargoLockPath
        Pattern = '(\[\[package\]\]\r?\nname = "' + [regex]::Escape($name) + '"\r?\nversion = ")[^"]+(")'
        Label   = "Cargo.lock ($name)"
    }
}

$sources = [ordered]@{}
$packageVersion = Get-FileVersion -Path $packagePath -Pattern $jsonVersionPattern
if ($packageVersion) { $sources['package.json'] = $packageVersion }
$cargoUpdates = @()
if ($cargoText) {
    foreach ($candidate in $cargoVersionPatterns) {
        $cargoVersion = Get-FileVersion -Path $cargoPath -Pattern $candidate.Pattern
        if ($cargoVersion) {
            $sources[$candidate.Label] = $cargoVersion
            $cargoUpdates += [pscustomobject]@{
                Path = $cargoPath
                Pattern = $candidate.Pattern
                Label = $candidate.Label
            }
        }
    }
}

if ($sources.Count -eq 0) {
    throw 'Could not find a version in package.json or Cargo.toml.'
}

$distinct = @($sources.Values | Select-Object -Unique)
if ($distinct.Count -gt 1) {
    $details = ($sources.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ', '
    throw "Version fields disagree ($details). Fix them before releasing."
}
$currentVersion = $distinct[0]
if ($NoBump -and $BumpOnly) {
    throw '-BumpOnly cannot be used with -NoBump.'
}
$newVersion = if ($NoBump) {
    $currentVersion
}
else {
    Get-NextVersion -Current $currentVersion -Bump $Bump
}

if (-not $NoBump -and $currentVersion -eq $newVersion) {
    throw "The version is already $newVersion."
}

$appName = if (Test-Path -LiteralPath $packagePath -PathType Leaf) {
    $package = Get-Content -LiteralPath $packagePath -Raw | ConvertFrom-Json
    ([string]$package.name).Trim()
}
elseif ($crateNames.Count -gt 0) {
    $crateNames[0]
}
else {
    $crateName
}

if ($NoBump) {
    Write-Step "Publishing $appName $currentVersion (version unchanged)"
}
else {
    Write-Step "Releasing $appName $currentVersion -> $newVersion"
}

$updates = @()
if ($packageVersion) {
    $updates += [pscustomobject]@{ Path = $packagePath; Pattern = $jsonVersionPattern; Label = 'package.json' }
}
$updates += $cargoUpdates
$updates += $cargoLockUpdates
if (-not $NoBump -and $updates.Count -eq 0) {
    throw 'No version fields were found to update.'
}

if ($DryRun) {
    if (-not $NoBump) {
        foreach ($update in $updates) {
            if (Test-Path -LiteralPath $update.Path -PathType Leaf) {
                Write-Detail "would set $($update.Label)"
            }
        }
    }
    if ($BumpOnly) {
        Write-Step 'Dry run: no files were changed'
        return
    }
    if ($NoPublish) {
        Write-Detail 'would run: scripts/build-windows.ps1'
    }
    else {
        $publishScript = Join-Path $RepoRoot 'scripts/publish-update.ps1'
        Write-Detail "would run: $publishScript"
    }
    Write-Step 'Dry run: no files were changed'
    return
}

if (-not $NoBump) {
    # Validate every pattern before writing, so a missing lockfile field cannot
    # leave half of the version bump behind.
    foreach ($update in $updates) {
        if (-not (Test-Path -LiteralPath $update.Path -PathType Leaf)) {
            continue
        }
        $text = [System.IO.File]::ReadAllText($update.Path)
        if (-not [regex]::IsMatch($text, $update.Pattern)) {
            throw "Could not find the version field for $($update.Label)."
        }
    }

    $changed = @()
    foreach ($update in $updates) {
        if (Set-FileVersion -Path $update.Path -Pattern $update.Pattern -Version $newVersion) {
            $changed += $update.Label
        }
    }
    if ($changed.Count -eq 0) {
        throw "No version files were updated. Nothing was built or published."
    }
    foreach ($label in $changed) {
        Write-Detail "updated $label"
    }

    if ($BumpOnly) {
        Write-Step "Bumped $appName to $newVersion (build and publish skipped)"
        return
    }
}

Push-Location -LiteralPath $RepoRoot
try {
    if ($NoPublish) {
        $buildScript = Join-Path $RepoRoot 'scripts/build-windows.ps1'
        if (-not (Test-Path -LiteralPath $buildScript -PathType Leaf)) {
            throw "No Windows builder at $buildScript."
        }
        Write-Step "Building $appName $newVersion"
        & powershell -NoProfile -ExecutionPolicy Bypass -File $buildScript
        if ($LASTEXITCODE -ne 0) {
            throw "scripts/build-windows.ps1 failed with exit code $LASTEXITCODE."
        }
        Write-Host ''
        Write-Host "Built $appName $newVersion (not published)" -ForegroundColor Green
        return
    }

    $publishScript = Join-Path $RepoRoot 'scripts/publish-update.ps1'
    if (-not (Test-Path -LiteralPath $publishScript -PathType Leaf)) {
        throw "No publisher at $publishScript. Run with -NoPublish to build only."
    }

    $publishArguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $publishScript)
    if ($NoBuild) { $publishArguments += '-NoBuild' }
    if ($Repo) { $publishArguments += @('-Repo', $Repo) }
    if ($Tag) { $publishArguments += @('-Tag', $Tag) }
    if ($Draft) { $publishArguments += '-Draft' }
    if ($Prerelease) { $publishArguments += '-Prerelease' }
    if ($Bridge) { $publishArguments += '-Bridge' }

    Write-Step "Building and publishing $appName $newVersion"
    & powershell @publishArguments
    if ($LASTEXITCODE -ne 0) {
        throw "publish-update.ps1 failed with exit code $LASTEXITCODE."
    }
}
finally {
    Pop-Location
}
