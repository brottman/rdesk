; rDesk NSIS hooks.
;
; The service and agent are installed next to rDesk.exe by Tauri's externalBin
; bundle step. These macros register/remove the Windows service and its
; firewall rules. Failures are reported in the installer log but do not abort
; the installation: the app can still run its portable in-process host.

; StrStr is used by the relay-seed parsing in NSIS_HOOK_PREINSTALL below.
${Using:StrFunc} StrStr

; Parse "<server>_<secret>.exe" (after a "-relay-" marker) out of the
; candidate filename in $R0. Outputs: $R3 = server, $R4 = secret,
; $R5 = secret length (0 = no marker/invalid shape). No logging of $R4.
Function rdesk_ParseRelaySeed
  StrCpy $R3 ""
  StrCpy $R4 ""
  StrCpy $R5 0
  ${StrStr} $R1 $R0 "-relay-"
  ${If} $R1 == ""
    Return
  ${EndIf}
  StrCpy $R1 $R1 "" 7
  StrCpy $R1 $R1 -4
  StrCpy $R2 0
  rdesk_parse_scan:
    StrCpy $R6 $R1 1 $R2
    ${If} $R6 == ""
      Return
    ${EndIf}
    ${If} $R6 == "_"
      Goto rdesk_parse_found
    ${EndIf}
    IntOp $R2 $R2 + 1
    Goto rdesk_parse_scan
  rdesk_parse_found:
  ${If} $R2 == 0
    Return
  ${EndIf}
  StrCpy $R3 $R1 $R2
  ${StrStr} $R4 $R1 "_"
  StrCpy $R4 $R4 "" 1
  StrCpy $R5 0
  rdesk_parse_len:
    StrCpy $R6 $R4 1 $R5
    ${If} $R6 == ""
      Goto rdesk_parse_done
    ${EndIf}
    IntOp $R5 $R5 + 1
    Goto rdesk_parse_len
  rdesk_parse_done:
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  ; An upgrade replaces a running rdesk-service.exe, which Windows locks.
  ; Stop the UI too: the in-app updater can leave it running for a moment,
  ; and Restart Manager sometimes cannot close it from the installer context.
  nsExec::ExecToLog 'taskkill /F /IM rdesk.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 preinstall_service_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  preinstall_service_done:
  ; sc stop is asynchronous. If the process is still alive it holds the exe
  ; and the File copy below fails, which used to abort the whole install.
  nsExec::ExecToLog 'taskkill /F /IM rdesk-service.exe'
  Sleep 900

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

  ; Optional relay seed from the installer filename:
  ;   rdesk-<version>-relay-<server>_<secret>.exe
  ; (server contains no "_", secret contains no "_" and is >= 16 chars).
  ; Writes %ProgramData%\rDesk\relay-seed.txt, which the service consumes
  ; on first start (POSTINSTALL below starts it). No marker, no seed.
  ; The running module's filename is authoritative; $EXEPATH is the fallback.
  ${GetExeName} $R0
  ${GetFileName} $R0 $R0
  Call rdesk_ParseRelaySeed
  ${If} $R5 == 0
    ${GetFileName} $EXEPATH $R0
    Call rdesk_ParseRelaySeed
  ${EndIf}
  ${If} $R5 >= 16
    ReadEnvStr $R6 "ProgramData"
    ${If} $R6 == ""
      StrCpy $R6 "C:\ProgramData"
    ${EndIf}
    CreateDirectory "$R6\rDesk"
    FileOpen $R7 "$R6\rDesk\relay-seed.txt" w
    ${IfNot} ${Errors}
      FileWrite $R7 "$R3$\r$\n"
      FileWrite $R7 "$R4$\r$\n"
      FileClose $R7
      DetailPrint "Relay seed from installer filename: server=$R3 secretChars=$R5"
    ${EndIf}
  ${ElseIf} $R5 > 0
    DetailPrint "Relay seed in installer filename was invalid (secretChars=$R5); ignoring"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 done
    DetailPrint "Clearing old rDesk firewall rules"
    nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
    nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'
    DetailPrint "Installing the rDesk Windows service"
    ExecWait '"$INSTDIR\rdesk-service.exe" --install'
  done:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'taskkill /F /IM rdesk.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 preuninstall_service_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  preuninstall_service_done:
  nsExec::ExecToLog 'taskkill /F /IM rdesk-service.exe'
  Sleep 900
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'
  ; Drop a relay seed that was never consumed (installed but never started).
  ReadEnvStr $R0 "ProgramData"
  ${If} $R0 != ""
    Delete "$R0\rDesk\relay-seed.txt"
  ${EndIf}
!macroend
