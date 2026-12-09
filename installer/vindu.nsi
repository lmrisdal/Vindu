; Vindu setup wizard. Build with scripts/build-installer.sh.
;
; Installs for the current user only (no admin prompt) into
; %LOCALAPPDATA%\Programs\vindu, adds that folder to the user PATH, and
; registers an uninstaller under Settings > Apps.

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinMessages.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "pass -DVERSION=x.y.z"
!endif
!ifndef EXE
  !error "pass -DEXE=/absolute/path/to/vindu.exe"
!endif
!ifndef OUTFILE
  !define OUTFILE "vindu-setup-${VERSION}.exe"
!endif

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\vindu"

Name "Vindu"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\vindu"
InstallDirRegKey HKCU "Software\vindu" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Vindu"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "Vindu Setup"
VIAddVersionKey "LegalCopyright" ""

!define MUI_ABORTWARNING
!define MUI_ICON "..\assets\vindu.ico"
!define MUI_UNICON "..\assets\vindu.ico"
!define MUI_WELCOMEPAGE_TEXT "This will install Vindu ${VERSION}, a tool that sets up Windows from a config file.$\r$\n$\r$\nVindu is installed for your user only and added to your PATH. No administrator rights are needed."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "Vindu is installed"
!define MUI_FINISHPAGE_TEXT "Vindu has been added to your PATH.$\r$\n$\r$\nOpen a new terminal and run:$\r$\n$\r$\n    vindu --help"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; NSIS strings are limited to 1024 characters, too short to edit a long PATH
; safely, so a small PowerShell helper does that part.
!macro UpdatePath FLAGS
  nsExec::ExecToLog 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\path.ps1" -Dir "$INSTDIR" ${FLAGS}'
  Pop $0
  ${If} $0 != 0
    DetailPrint "Could not update PATH (exit code $0)"
    MessageBox MB_ICONEXCLAMATION|MB_OK "Could not update your PATH. Add $INSTDIR to it manually." /SD IDOK
  ${EndIf}
  ; Tell running programs (Explorer, new terminals) that the environment changed.
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
!macroend

Section "Install"
  SetOutPath "$INSTDIR"
  File "/oname=vindu.exe" "${EXE}"
  File "path.ps1"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  !insertmacro UpdatePath ""

  WriteRegStr HKCU "Software\vindu" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "Vindu"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\vindu.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  !insertmacro UpdatePath "-Remove"

  Delete "$INSTDIR\vindu.exe"
  Delete "$INSTDIR\path.ps1"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\vindu"
SectionEnd
