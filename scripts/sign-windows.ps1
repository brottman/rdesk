param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Path
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
    throw "Cannot sign missing file: $Path"
}

$pfx = if ($env:RDESK_SIGN_PFX) { $env:RDESK_SIGN_PFX.Trim() } else { '' }
$password = $env:RDESK_SIGN_PASSWORD
$thumbprint = if ($env:RDESK_SIGN_THUMBPRINT) { $env:RDESK_SIGN_THUMBPRINT.Trim() } else { '' }

# Local development builds may omit signing; release builds always provide it
# and publish-update.ps1 refuses to upload an unsigned installer.
if (-not $pfx -and -not $thumbprint) {
    Write-Warning "RDESK_SIGN_PFX / RDESK_SIGN_THUMBPRINT not set; skipping signature for $Path"
    exit 0
}
if ($pfx -and -not $password) {
    throw 'RDESK_SIGN_PASSWORD must be set when RDESK_SIGN_PFX is used.'
}
if ($pfx -and -not (Test-Path -LiteralPath $pfx -PathType Leaf)) {
    throw "Signing certificate not found: $pfx"
}

function Find-SignTool {
    $fromKits = Get-ChildItem -Path 'C:\Program Files (x86)\Windows Kits\10\bin' `
        -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\signtool\.exe$' } |
        Sort-Object FullName -Descending |
        Select-Object -First 1
    if ($fromKits) { return $fromKits.FullName }
    $fromPath = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($fromPath) { return $fromPath.Source }
    throw 'signtool.exe was not found (install the Windows SDK signing tools).'
}

$signtool = Find-SignTool
$timestamp = if ($env:RDESK_SIGN_TIMESTAMP_URL) {
    $env:RDESK_SIGN_TIMESTAMP_URL.Trim()
}
else {
    'http://timestamp.digicert.com'
}

$baseArgs = @('sign', '/fd', 'sha256')
if ($thumbprint) {
    $baseArgs += @('/sha1', $thumbprint)
}
else {
    $baseArgs += @('/f', $pfx, '/p', $password)
}

function Invoke-Sign {
    param([string[]]$Extra)
    $arguments = @($baseArgs) + @($Extra) + @($Path)
    & $signtool @arguments
    return $LASTEXITCODE
}

$extra = @()
if ($timestamp) {
    $extra += @('/tr', $timestamp, '/td', 'sha256')
}
$exit = Invoke-Sign -Extra $extra
if ($exit -ne 0 -and $timestamp) {
    Write-Warning "Timestamping with $timestamp failed; retrying without a timestamp."
    $exit = Invoke-Sign -Extra @()
}
if ($exit -ne 0) {
    throw "signtool failed to sign $Path (exit code $exit)."
}

$signature = Get-AuthenticodeSignature -LiteralPath $Path
if (-not $signature.SignerCertificate) {
    throw "Signature verification failed for ${Path}: no signer certificate."
}
Write-Host "    Signed $(Split-Path -Leaf $Path) with $($signature.SignerCertificate.Subject) [$($signature.SignerCertificate.Thumbprint)]"
