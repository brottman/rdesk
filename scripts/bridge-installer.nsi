; Self-elevating wrapper for the per-machine rDesk installer.
;
; rDesk 0.1.9 and earlier launched a downloaded update with CreateProcess,
; which Windows refuses for an executable whose manifest requires administrator
; rights (error 740) and no UAC prompt ever appears. This wrapper is asInvoker,
; so those builds can start it; it re-launches itself through ShellExecute
; "runas" to trigger the normal UAC prompt, then the elevated copy extracts the
; real setup from its payload and runs it silently.
;
; Newer builds launch this file with ShellExecute/runas themselves, which also
; works: the already-elevated copy extracts and installs without a second
; prompt.
;
; Build with:
;   makensis /DSETUPFILE=<path to setup.exe> /DOUTFILE=<path to rdesk-x.y.z.exe> \
;     bridge-installer.nsi

Unicode true
RequestExecutionLevel user
SilentInstall silent
SetCompressor /SOLID lzma

!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef SETUPFILE
  !error "SETUPFILE is required (pass /DSETUPFILE=<path>)"
!endif
!ifndef OUTFILE
  !define OUTFILE "rdesk-update-bridge.exe"
!endif

Name "rDesk Update"
OutFile "${OUTFILE}"

Var Elevated
Var Result

Section
  ; The calling build starts us without /ELEVATED. Re-launch with an explicit
  ; marker so the elevated copy does not loop.
  ${GetOptions} $CMDLINE "/ELEVATED" $Elevated
  ${If} ${Errors}
    ExecShell "runas" "$EXEPATH" "/ELEVATED"
    Quit
  ${EndIf}

  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "/oname=rdesk-setup.exe" "${SETUPFILE}"
  ExecWait '"$PLUGINSDIR\rdesk-setup.exe" /S /UPDATE /R' $Result
  ${If} $Result <> 0
    MessageBox MB_ICONSTOP "The rDesk update did not finish (setup exit code $Result)."
  ${EndIf}
SectionEnd
