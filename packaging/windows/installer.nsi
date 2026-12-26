; NSIS installer script for Nyawit API.
;
; Invoked by .github/workflows/release.yml with:
;   makensis /DVERSION=<semver> /DVERSION4=<x.y.z.0> /DARCH=<arch> /
;            /DBINARY=<abs path to nyawit.exe> /DICON=<abs path to icon.ico> /
;            /DLICENSE_DIR=<abs path to repo root> /DOUT=<setup.exe> /
;            packaging\windows\installer.nsi
;
; VERSION may carry a suffix (0.8.0-nyawit.1); VERSION4 is the numeric
; four-part form Windows version resources require. LICENSE_DIR holds
; LICENSE, LICENSE-MIT and LICENSE-GPL-3.0-or-later.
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
!ifndef VERSION4
  !define VERSION4 "0.0.0.0"
!endif
!ifndef LICENSE_DIR
  !define LICENSE_DIR "..\.."
!endif

Unicode True
SetCompressor /SOLID lzma

!include MUI2.nsh

!define APP_NAME "Nyawit API"
!define PUBLISHER "Nyawit Dev"
!define APP_KEY "Software\nyawit-dev\Nyawit API"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nyawit API"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"

; Version resource shown by Explorer for the setup executable itself.
VIProductVersion "${VERSION4}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "GPL-3.0-or-later (Nyawit Dev) and MIT (Rustman by Animesh Chaudhri)"
VIAddVersionKey "FileDescription" "${APP_NAME} setup"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
RequestExecutionLevel user

Icon "${ICON}"
UninstallIcon "${ICON}"

!insertmacro MUI_PAGE_WELCOME
; The licence summary (GPL-3.0-or-later contributions, MIT upstream) is
; shown before installing and installed beside the binary.
!insertmacro MUI_PAGE_LICENSE "${LICENSE_DIR}\LICENSE"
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
  File "${LICENSE_DIR}\LICENSE"
  File "${LICENSE_DIR}\LICENSE-MIT"
  File "${LICENSE_DIR}\LICENSE-GPL-3.0-or-later"
  File "${LICENSE_DIR}\THIRD_PARTY_NOTICES.md"
  File "/oname=FONT-LICENSES" "${LICENSE_DIR}\assets\fonts\LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\nyawit.exe"

  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME} ${VERSION} (${ARCH})"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\nyawit.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/nyawit-dev/nyawit-api-rust"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "HelpLink" "https://github.com/nyawit-dev/nyawit-api-rust/issues"
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\nyawit.exe"
  ; The updater's rollback copy and temp files go with the app.
  Delete "$INSTDIR\nyawit-previous.exe"
  Delete "$INSTDIR\.nyawit-update-*.tmp"
  Delete "$INSTDIR\.nyawit-rollback-*.tmp"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\LICENSE-MIT"
  Delete "$INSTDIR\LICENSE-GPL-3.0-or-later"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\FONT-LICENSES"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  DeleteRegKey HKCU "${APP_KEY}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
