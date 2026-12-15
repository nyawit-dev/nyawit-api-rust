; NSIS installer script for Nyawit API.
;
; Invoked by .github/workflows/release.yml with:
;   makensis /DVERSION=<semver> /DARCH=<arch> /DBINARY=<abs path to nyawit.exe> /
;            /DICON=<abs path to icon.ico> /DOUT=<setup.exe> packaging\windows\installer.nsi
;
; Installs per-user (no admin prompt) into
; %LOCALAPPDATA%\Programs\Nyawit API and registers a Start Menu shortcut and
; an entry in Add/Remove Programs. The pre-built .zip artifact is unaffected.

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef ARCH
  !define ARCH ""
!endif
!ifndef OUT
  !define OUT "nyawit-setup.exe"
!endif
!ifndef BINARY
  !error "BINARY must be defined (absolute path to the built nyawit.exe)"
!endif
!ifndef ICON
  !define ICON "..\..\public\icon.ico"
!endif

!include MUI2.nsh

!define APP_NAME "Nyawit API"
!define PUBLISHER "Nyawit Dev"
!define APP_KEY "Software\nyawit-dev\Nyawit API"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nyawit API"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
RequestExecutionLevel user

Icon "${ICON}"
UninstallIcon "${ICON}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "${APP_NAME}"
  SetOutPath "$INSTDIR"
  ; NSIS installs the file under its base name (nyawit.exe).
  File "${BINARY}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\nyawit.exe"

  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME} ${VERSION} (${ARCH})"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\nyawit.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  DeleteRegKey HKCU "${APP_KEY}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
