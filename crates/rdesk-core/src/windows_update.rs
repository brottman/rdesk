//! Remote Windows Update trigger for the installed Windows host service.
//!
//! The service session agent runs as SYSTEM, so it can invoke the Windows
//! Update Agent COM API without an elevation prompt. The installer runs in a
//! detached PowerShell process and writes progress to
//! `%ProgramData%\rDesk\logs\windows-update.log`.

use base64::Engine as _;
use std::process::{Command, Stdio};

const UPDATE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
try {
  $logDir = Join-Path $env:ProgramData 'rDesk\logs'
  New-Item -ItemType Directory -Force -Path $logDir | Out-Null
  $log = Join-Path $logDir 'windows-update.log'
  function Write-Log([string]$message) {
    $stamp = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss')
    Add-Content -Path $log -Value "$stamp $message"
  }
  Write-Log 'Windows Update scan started'
  $session = New-Object -ComObject Microsoft.Update.Session
  $searcher = $session.CreateUpdateSearcher()
  $result = $searcher.Search("IsInstalled=0 and IsHidden=0 and Type='Software'")
  if ($result.Updates.Count -eq 0) {
    Write-Log 'No applicable Windows updates found'
    exit 0
  }
  $collection = New-Object -ComObject Microsoft.Update.UpdateColl
  foreach ($update in $result.Updates) {
    if (-not $update.EulaAccepted) { [void]$update.AcceptEula() }
    [void]$collection.Add($update)
  }
  Write-Log "Downloading $($collection.Count) updates"
  $downloader = $session.CreateUpdateDownloader()
  $downloader.Updates = $collection
  $download = $downloader.Download()
  if ($download.ResultCode -notin @(2, 3)) {
    throw "Windows Update download failed (result $($download.ResultCode), HRESULT $($download.HResult))"
  }
  Write-Log 'Installing updates'
  $installer = $session.CreateUpdateInstaller()
  $installer.Updates = $collection
  $install = $installer.Install()
  if ($install.ResultCode -notin @(2, 3)) {
    throw "Windows Update install failed (result $($install.ResultCode), HRESULT $($install.HResult))"
  }
  Write-Log "Install finished (reboot required: $($install.RebootRequired))"
  if ($install.RebootRequired) {
    Write-Log 'Scheduling restart in 30 seconds'
    & shutdown.exe /r /t 30 /d p:4:1 /c "rDesk installed Windows updates"
  }
} catch {
  $logDir = Join-Path $env:ProgramData 'rDesk\logs'
  New-Item -ItemType Directory -Force -Path $logDir | Out-Null
  $log = Join-Path $logDir 'windows-update.log'
  Add-Content -Path $log -Value "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') Windows Update failed: $($_.Exception.Message)"
  exit 1
}
"#;

/// Start a detached Windows Update scan/download/install pass.
pub fn start() -> Result<String, String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let mut utf16 = Vec::with_capacity(UPDATE_SCRIPT.len() * 2);
    for unit in UPDATE_SCRIPT.encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            encoded.as_str(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map_err(|err| format!("Could not start Windows Update: {err}"))?;

    Ok("Windows Update started — it may take several minutes and the host may restart".to_string())
}
