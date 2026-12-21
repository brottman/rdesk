; Per-machine NSIS installer for rDesk.
;
; Built by scripts/build-windows.ps1 and released by scripts/release.mjs,
; scripts/release.ps1 and scripts/publish-update.ps1. The Windows service and
; session agent are installed alongside rdesk.exe.

Unicode true
RequestExecutionLevel admin
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef BINARY
  !error "BINARY is required (path to rdesk.exe)"
!endif
!ifndef SERVICE
  !error "SERVICE is required (path to rdesk-service.exe)"
!endif
!ifndef AGENT
  !error "AGENT is required (path to rdesk-agent.exe)"
!endif
!ifndef OUTFILE
  !error "OUTFILE is required (path to the setup executable)"
!endif
!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef VERSIONWITHBUILD
  !define VERSIONWITHBUILD "${VERSION}.0"
!endif
!ifndef RELAUNCH_SCRIPT
  !error "RELAUNCH_SCRIPT is required (path to relaunch-user.ps1)"
!endif
!ifndef ICON
  !error "ICON is required (path to icon.ico)"
!endif

!define PRODUCTNAME "rDesk"
!define MANUFACTURER "rdesk"
!define BUNDLEID "com.rdesk.desktop"
!define MAINBINARYNAME "rdesk"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define MANUKEY "Software\${MANUFACTURER}"
!define MANUPRODUCTKEY "${MANUKEY}\${PRODUCTNAME}"

Name "${PRODUCTNAME}"
BrandingText "rDesk"
Icon "${ICON}"
UninstallIcon "${ICON}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\rDesk"
InstallDirRegKey HKLM "${MANUPRODUCTKEY}" ""

VIProductVersion "${VERSIONWITHBUILD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" ""
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

Var PassiveMode
Var UpdateMode
Var NoShortcutMode

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunMainBinary
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function RunMainBinary
  nsExec::Exec 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\relaunch-user.ps1" "$INSTDIR\${MAINBINARYNAME}.exe" ""'
  Pop $0
FunctionEnd

Function .onInit
  SetShellVarContext all
  SetRegView 64

  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}
  ${GetOptions} $CMDLINE "/NS" $NoShortcutMode
  ${IfNot} ${Errors}
    StrCpy $NoShortcutMode 1
  ${EndIf}
  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}

  ReadRegStr $0 HKLM "${MANUPRODUCTKEY}" ""
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
FunctionEnd

Section "Install rDesk" SecInstall
  SetOutPath "$INSTDIR"
  SetShellVarContext all
  SetRegView 64

  ; Upgrading replaces running executables and the service exe, which Windows
  ; locks. Stop the GUI and agent, then let the old service uninstall itself.
  nsExec::ExecToLog 'taskkill /F /IM rdesk.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 preinstall_service_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  preinstall_service_done:
  nsExec::ExecToLog 'taskkill /F /IM rdesk-service.exe'
  Sleep 900

  ; Remove a pre-per-machine per-user install. Its AppData config stays in
  ; place.
  ReadRegStr $0 HKCU "Software\rDesk\Desk" ""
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

  RMDir "$SMPROGRAMS\rDesk"

  ; Refresh the manufacturer/product key so stale values do not linger.
  DeleteRegKey HKLM "${MANUKEY}"
  DeleteRegKey HKCU "${MANUKEY}"

  ; Keep the relaunch helper available only for the interactive finish page.
  ; Update mode never relaunches the GUI.
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "/oname=relaunch-user.ps1" "${RELAUNCH_SCRIPT}"
  SetOutPath "$INSTDIR"

  ; Copy the UI as rdesk.exe so shortcuts, the updater and registry identity
  ; match the installed package name.
  File "/oname=rdesk.exe" "${BINARY}"
  File "/oname=rdesk-service.exe" "${SERVICE}"
  File "/oname=rdesk-agent.exe" "${AGENT}"
  File "/oname=rdesk.ico" "${ICON}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKLM "${MANUPRODUCTKEY}" "" $INSTDIR
  WriteRegStr HKLM "${UNINSTKEY}" "MainBinaryName" "rdesk.exe"
  WriteRegStr HKLM "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr HKLM "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\rdesk.ico$\""
  WriteRegStr HKLM "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr HKLM "${UNINSTKEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr HKLM "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD HKLM "${UNINSTKEY}" "NoModify" "1"
  WriteRegDWORD HKLM "${UNINSTKEY}" "NoRepair" "1"
  ${GetSize} "$INSTDIR" "/M=uninstall.exe /S=0K /G=0" $0 $1 $2
  WriteRegDWORD HKLM "${UNINSTKEY}" "EstimatedSize" "$0"

  ${If} $UpdateMode = 0
  ${AndIf} $NoShortcutMode <> 1
    CreateShortcut "$SMPROGRAMS\rDesk.lnk" "$INSTDIR\rdesk.exe" "" "$INSTDIR\rdesk.ico" 0
    CreateShortcut "$DESKTOP\rDesk.lnk" "$INSTDIR\rdesk.exe" "" "$INSTDIR\rdesk.ico" 0
  ${Else}
    ; Refresh the icon file on existing shortcuts without recreating deleted ones.
    IfFileExists "$SMPROGRAMS\rDesk.lnk" 0 +2
      CreateShortcut "$SMPROGRAMS\rDesk.lnk" "$INSTDIR\rdesk.exe" "" "$INSTDIR\rdesk.ico" 0
    IfFileExists "$DESKTOP\rDesk.lnk" 0 +2
      CreateShortcut "$DESKTOP\rDesk.lnk" "$INSTDIR\rdesk.exe" "" "$INSTDIR\rdesk.ico" 0
  ${EndIf}

  DetailPrint "Configuring rDesk Windows service"
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 service_install_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --install'
  service_install_done:
SectionEnd

Function .onInstSuccess
  ; Never reopen the GUI from an update. Older services passed /R with
  ; /S /UPDATE; ignore it so an update can never pop rDesk open on the host
  ; desktop. Only the interactive finish page (handled above) starts the app.
  IfSilent restart_check
  ${If} $PassiveMode = 1
    Goto restart_check
  ${EndIf}
  Return

  restart_check:
  ${If} $UpdateMode = 1
    Return
  ${EndIf}
  ${GetOptions} $CMDLINE "/R" $0
  ${IfNot} ${Errors}
    StrCpy $1 ""
    ${GetOptions} $CMDLINE "/ARGS" $1
    ClearErrors
    nsExec::Exec 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\relaunch-user.ps1" "$INSTDIR\${MAINBINARYNAME}.exe" "$1"'
    Pop $0
  ${EndIf}
FunctionEnd

Function un.onInit
  SetShellVarContext all
  SetRegView 64
  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}
  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}
FunctionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64

  nsExec::ExecToLog 'taskkill /F /IM rdesk.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 uninstall_service_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  uninstall_service_done:
  nsExec::ExecToLog 'taskkill /F /IM rdesk-service.exe'
  Sleep 900
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'

  Delete "$INSTDIR\rdesk.exe"
  Delete "$INSTDIR\rdesk-service.exe"
  Delete "$INSTDIR\rdesk-agent.exe"
  Delete "$INSTDIR\rdesk.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  ${If} $UpdateMode <> 1
    Delete "$SMPROGRAMS\rDesk.lnk"
    Delete "$DESKTOP\rDesk.lnk"
    RMDir "$SMPROGRAMS\rDesk"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"

    DeleteRegKey HKLM "${UNINSTKEY}"
    DeleteRegKey HKLM "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKLM "${MANUKEY}"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
  ${EndIf}
SectionEnd
