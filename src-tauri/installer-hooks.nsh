; rDesk NSIS hooks.
;
; The service and agent are installed next to rDesk.exe by Tauri's externalBin
; bundle step. These macros register/remove the Windows service and its
; firewall rules. Failures are reported in the installer log but do not abort
; the installation: the app can still run its portable in-process host.

!macro NSIS_HOOK_PREINSTALL
  ; An upgrade replaces a running rdesk-service.exe, which Windows locks.
  ; Stop the agent, remove the old service, and give the files a moment to
  ; unlock. A fresh install has no service binary yet.
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 +2
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  Sleep 1200

  ; Builds before the per-machine installer lived in %LOCALAPPDATA%\rDesk and
  ; registered under HKCU. Remove that copy so an upgrade leaves one install,
  ; one uninstall entry, and one shortcut set. Its config stays in AppData:
  ; the service imports the per-user host settings on first start.
  ;
  ; `SetShellVarContext all` (per-machine) points $LOCALAPPDATA at ProgramData,
  ; so take the old location from HKCU and fall back to the per-user profile.
  ReadRegStr $0 HKCU "Software\rDesk\rDesk" ""
  StrCmp $0 "" 0 +2
    StrCpy $0 "$PROFILE\AppData\Local\rDesk"
  IfFileExists "$0\uninstall.exe" 0 preinstall_user_done
    DetailPrint "Removing the previous per-user rDesk install at $0"
    ExecWait '"$0\uninstall.exe" /S _?=$0'
    Sleep 1000
    RMDir /r "$0"
  preinstall_user_done:
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDesk"
  DeleteRegKey HKCU "Software\rDesk"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 done
    DetailPrint "Installing the rDesk Windows service"
    ExecWait '"$INSTDIR\rdesk-service.exe" --install'
    DetailPrint "Adding rDesk firewall rules"
    nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
    nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'
    nsExec::ExecToLog 'netsh advfirewall firewall add rule name="rDesk Host (TCP)" dir=in action=allow protocol=TCP localport=47100 profile=private,domain'
    nsExec::ExecToLog 'netsh advfirewall firewall add rule name="rDesk Host (UDP)" dir=in action=allow protocol=UDP localport=47101 profile=private,domain'
  done:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 +2
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  Sleep 1200
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'
!macroend
