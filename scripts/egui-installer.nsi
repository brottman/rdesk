; Standalone per-machine NSIS installer for the pure-Rust egui build.
;
; Built by scripts/build-egui-windows.ps1. Installs rDesk-egui.exe next to the
; existing rDesk Windows service and session agent sidecars, registers the
; service (rDeskHost) with firewall rules, and creates shortcuts. The service
; binary speaks the same UI named pipe the egui app connects to, so the egui
; UI gets the same SYSTEM host parity as the Tauri UI.

Unicode true
RequestExecutionLevel admin
ManifestDPIAware true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef BINARY
  !error "BINARY is required (path to rdesk-egui.exe)"
!endif
!ifndef SERVICE
  !error "SERVICE is required (path to rdesk-service.exe)"
!endif
!ifndef AGENT
  !error "AGENT is required (path to rdesk-agent.exe)"
!endif
!ifndef OUTFILE
  !define OUTFILE "rdesk-egui-setup.exe"
!endif
!ifndef VERSION
  !define VERSION "0.0.0"
!endif

Name "rDesk (egui)"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\rDesk"
InstallDirRegKey HKLM "Software\rDesk" "InstallDir"
BrandingText "rDesk (egui)"

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install rDesk (egui)" SecInstall
  ; Stop old interactive copies and the service before replacing binaries.
  nsExec::ExecToLog 'taskkill /F /IM rdesk-egui.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 preinstall_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  preinstall_done:
  nsExec::ExecToLog 'taskkill /F /IM rdesk-service.exe'
  Sleep 900

  SetOutPath "$INSTDIR"
  File "${BINARY}"
  File "${SERVICE}"
  File "${AGENT}"
  WriteUninstaller "$INSTDIR\uninstall-egui.exe"

  WriteRegStr HKLM "Software\rDesk" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui" "DisplayName" "rDesk (egui)"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui" "Publisher" "rDesk"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui" "DisplayIcon" "$INSTDIR\rdesk-egui.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui" "UninstallString" '"$INSTDIR\uninstall-egui.exe"'

  CreateDirectory "$SMPROGRAMS\rDesk"
  CreateShortcut "$SMPROGRAMS\rDesk\rDesk (egui).lnk" "$INSTDIR\rdesk-egui.exe" "" "$INSTDIR\rdesk-egui.exe" 0
  CreateShortcut "$DESKTOP\rDesk (egui).lnk" "$INSTDIR\rdesk-egui.exe" "" "$INSTDIR\rdesk-egui.exe" 0

  DetailPrint "Configuring rDesk Windows service"
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'
  ExecWait '"$INSTDIR\rdesk-service.exe" --install'
SectionEnd

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /F /IM rdesk-egui.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk.exe'
  nsExec::ExecToLog 'taskkill /F /IM rdesk-agent.exe'
  IfFileExists "$INSTDIR\rdesk-service.exe" 0 uninstall_service_done
    ExecWait '"$INSTDIR\rdesk-service.exe" --uninstall'
  uninstall_service_done:
  nsExec::ExecToLog 'taskkill /F /IM rdesk-service.exe'
  Sleep 900
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (TCP)"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="rDesk Host (UDP)"'

  Delete "$SMPROGRAMS\rDesk\rDesk (egui).lnk"
  RMDir "$SMPROGRAMS\rDesk"
  Delete "$DESKTOP\rDesk (egui).lnk"
  Delete "$INSTDIR\rdesk-egui.exe"
  Delete "$INSTDIR\rdesk-service.exe"
  Delete "$INSTDIR\rdesk-agent.exe"
  Delete "$INSTDIR\uninstall-egui.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\rDeskEgui"
  DeleteRegKey HKLM "Software\rDesk"
SectionEnd
