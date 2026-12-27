!define PROFILE_SETUP_SCRIPT "${__FILEDIR__}\..\..\scripts\provision-profiles-windows.ps1"

!macro NSIS_HOOK_PREINSTALL
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=provision-profiles-windows.ps1 "${PROFILE_SETUP_SCRIPT}"
  ; Tauri's next File instruction installs the main executable into $OUTDIR.
  SetOutPath "$INSTDIR"
  Push $0
  ClearErrors
  ExecWait '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\provision-profiles-windows.ps1"' $0
  IfErrors profile_setup_failed
  StrCmp $0 "0" profile_setup_done profile_setup_failed
  profile_setup_failed:
    Pop $0
    MessageBox MB_OK|MB_ICONSTOP "Interview Monk could not prepare the shared profile folder. Run the installer as administrator and try again."
    Abort
  profile_setup_done:
    Pop $0
!macroend
