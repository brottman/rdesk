param(
    [Parameter(Mandatory = $true)][string]$ExePath,
    [string]$Arguments = ''
)

# Installed updates may run in the SYSTEM service session, where starting the
# GUI directly would either fail to show a desktop or launch elevated. Start it
# once through Task Scheduler with the signed-in console user's token instead.
$ErrorActionPreference = 'Stop'
$user = $null
try {
    $user = (Get-CimInstance Win32_ComputerSystem -ErrorAction Stop).UserName
} catch {
    $user = $null
}
if (-not $user) {
    $user = [System.Environment]::UserName
}
if (-not $user -or $user -match '(^|\\)SYSTEM$') {
    exit 0
}

$taskName = 'rDeskRelaunch-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$workDir = Split-Path -Parent $ExePath
if ($Arguments) {
    $action = New-ScheduledTaskAction -Execute $ExePath -Argument $Arguments -WorkingDirectory $workDir
} else {
    $action = New-ScheduledTaskAction -Execute $ExePath -WorkingDirectory $workDir
}
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName $taskName -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName $taskName
Start-Sleep -Milliseconds 1200
Unregister-ScheduledTask -TaskName $taskName -Confirm:$false
