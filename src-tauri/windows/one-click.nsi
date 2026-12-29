Unicode true
RequestExecutionLevel user
SilentInstall silent
AutoCloseWindow true
Name "Interview Monk"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Interview Monk"
VIAddVersionKey "FileDescription" "Interview Monk"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Interview Monk contributors"
Icon "..\icons\icon.ico"
OutFile "${OUTPUT}"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

Section
  ${IfNot} ${AtLeastWin10}
    Goto unsupported
  ${EndIf}
  ${IfNot} ${IsNativeAMD64}
    Goto unsupported
  ${EndIf}

  ; Refresh the embedded binary on launch, including incomplete extractions.
  ; A second invocation may find the same build already running and locked.
  ClearErrors
  SetOutPath "$LOCALAPPDATA\Interview Monk\OneClick\${BUILDID}"
  IfErrors launchFailed
  StrCpy $2 "$OUTDIR"
  SetOverwrite try
  File /oname=interview_monk.exe "${APP}"
  SetOverwrite on
  ClearErrors
  ExecWait '"$2\interview_monk.exe" --check-webview2' $0
  IfErrors launchFailed
  ${If} $0 == 10
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    SetCompress off
    File /oname=WebView2Setup.exe "${WEBVIEW}"
    IfErrors runtimeFailed
    ExecWait '"$PLUGINSDIR\WebView2Setup.exe" /silent /install' $1
    IfErrors runtimeFailed
    SetOutPath "$2"
    ExecWait '"$2\interview_monk.exe" --check-webview2' $0
    IfErrors launchFailed
    StrCmp $0 "0" 0 runtimeFailed
  ${ElseIf} $0 != 0
    Goto launchFailed
  ${EndIf}

  Exec '"$2\interview_monk.exe"'
  IfErrors launchFailed
  SetErrorLevel 0
  Quit

  unsupported:
    MessageBox MB_ICONSTOP "This version of Interview Monk requires Windows 10 or 11 on an x64 computer."
    SetErrorLevel 1
    Quit
  runtimeFailed:
    MessageBox MB_ICONSTOP "Windows could not install the included Microsoft WebView2 Runtime. Check free disk space and Windows software installation permissions, then try again."
    SetErrorLevel 2
    Quit
  launchFailed:
    MessageBox MB_ICONSTOP "Interview Monk could not start. Check disk space and permission to run applications from your local app folder."
    SetErrorLevel 3
SectionEnd
