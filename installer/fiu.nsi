; Installer of Fiu, a sibling of Pidi's and Zas's. It installs for one person, without
; administrator permissions. tools/installer.sh or the workflow run it:
;   makensis -DVERSION=x.y.z -DFROM=folder-with-the-programs installer/fiu.nsi
;
; Silent: Instalar-Fiu.exe /S

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

Name "Fiu"
OutFile "..\dist\Instalar-Fiu-${VERSION}.exe"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Fiu"
InstallDirRegKey HKCU "Software\Fiu" "Folder"
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "Fiu ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Fiu"
VIAddVersionKey "FileDescription" "Instalador de Fiu"
VIAddVersionKey "LegalCopyright" "GPL-3.0"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Fiu"
!define PATHS "Software\Microsoft\Windows\CurrentVersion\App Paths\fiuw.exe"

!define MUI_ICON "..\arte\fiu.ico"
!define MUI_UNICON "..\arte\fiu.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "..\arte\instalador.bmp"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "$(TITLE)"
!define MUI_WELCOMEPAGE_TEXT "$(WELCOME)"
!define MUI_FINISHPAGE_TITLE "$(READY)"
!define MUI_FINISHPAGE_TEXT "$(FINISH)"
!define MUI_FINISHPAGE_TEXT_LARGE
!define MUI_FINISHPAGE_RUN "$INSTDIR\fiuw.exe"
!define MUI_FINISHPAGE_RUN_TEXT "$(OPEN)"
!define MUI_FINISHPAGE_NOREBOOTSUPPORT

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; The one Windows uses. With any other, the first of the list.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"
!insertmacro MUI_LANGUAGE "SpanishInternational"

!macro PHRASE NAME ENGLISH SPANISH
  LangString ${NAME} ${LANG_ENGLISH} "${ENGLISH}"
  LangString ${NAME} ${LANG_SPANISH} "${SPANISH}"
  LangString ${NAME} ${LANG_SPANISHINTERNATIONAL} "${SPANISH}"
!macroend
!define PHRASE "!insertmacro PHRASE"

${PHRASE} TITLE "Install Fiu" "Instalar Fiu"
${PHRASE} WELCOME "A file copier that cares about your files arriving whole.$\r$\n$\r$\nIt installs for your user only, without administrator permissions." \
  "Un copiador al que le importa que tus archivos lleguen enteros.$\r$\n$\r$\nSe instala solo para tu usuario, sin permisos de administrador."
${PHRASE} READY "Fiu is ready" "Fiu está listo"
${PHRASE} FINISH "Drag files or folders onto its window and choose where the copy goes.$\r$\n$\r$\nYou can also right-click them, Send to, Fiu." \
  "Arrastrá archivos o carpetas a su ventana y elegí dónde dejar la copia.$\r$\n$\r$\nTambién podés hacer clic derecho sobre ellos, Enviar a, Fiu."
${PHRASE} OPEN "Open Fiu" "Abrir Fiu"
${PHRASE} STILL_OPEN "Fiu is copying, or it is still open. Close it to continue." "Fiu está copiando o sigue abierto. Cerralo para continuar."
${PHRASE} NEEDS "Fiu needs 64-bit Windows 10 or later." "Fiu necesita Windows 10 o posterior, de 64 bits."

; It never ends a copy: it asks the window to close, and if there is a copy the person decides.
!macro CLOSE_FIU
  ${Do}
    FindWindow $0 "FiuWindow"
    ${If} $0 P= 0
      ${ExitDo}
    ${EndIf}
    System::Call 'user32::PostMessage(p r0, i ${WM_CLOSE}, p 0, p 0)'
    ${For} $1 1 20
      Sleep 50
      FindWindow $0 "FiuWindow"
      ${If} $0 P= 0
        ${Break}
      ${EndIf}
    ${Next}
    ${If} $0 P<> 0
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(STILL_OPEN)" /SD IDCANCEL IDRETRY +2
      Abort
    ${EndIf}
  ${Loop}
  ; The program ends right after its window.
  Sleep 200
!macroend

Section "Fiu"
  !insertmacro CLOSE_FIU
  SetOutPath "$INSTDIR"
  File "${FROM}\fiuw.exe"
  File "${FROM}\fiu.exe"
  File "..\LICENSE"
  WriteUninstaller "$INSTDIR\Desinstalar.exe"
  CreateShortcut "$SMPROGRAMS\Fiu.lnk" "$INSTDIR\fiuw.exe"
  CreateShortcut "$SENDTO\Fiu.lnk" "$INSTDIR\fiuw.exe"
  WriteRegStr HKCU "Software\Fiu" "Folder" "$INSTDIR"
  WriteRegStr HKCU "${PATHS}" "" "$INSTDIR\fiuw.exe"

  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Fiu"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\fiuw.exe,0"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Desinstalar.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Desinstalar.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0
SectionEnd

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "$(NEEDS)" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; What is left of unfinished copies stays: they are the person's, and another version can go on.
Section "Uninstall"
  !insertmacro CLOSE_FIU
  DeleteRegKey HKCU "Software\Fiu"
  DeleteRegKey HKCU "${PATHS}"
  DeleteRegKey HKCU "${UNINSTALL}"
  Delete "$SMPROGRAMS\Fiu.lnk"
  Delete "$SENDTO\Fiu.lnk"
  ; One by one: a folder is never deleted with somebody else's things inside.
  Delete "$INSTDIR\fiuw.exe"
  Delete "$INSTDIR\fiu.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Desinstalar.exe"
  RMDir "$INSTDIR"
SectionEnd
