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
; As they are, so that an antivirus sees the programs without having to take them out.
SetCompress off
ManifestDPIAware true
BrandingText "Fiu ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Fiu"
VIAddVersionKey "OriginalFilename" "Instalar-Fiu-${VERSION}.exe"
VIAddVersionKey "FileDescription" "Instalador de Fiu"
VIAddVersionKey "CompanyName" "Reiterstahl"
VIAddVersionKey "LegalCopyright" "Copyright © 2026 Rolando QR. Licencia GNU GPL 3.0."
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Fiu"
!define PATHS "Software\Microsoft\Windows\CurrentVersion\App Paths\fiuw.exe"

; The library that the Explorer loads, which it never lets go of until it ends. With another name and
; another number in each version, it takes the new one without having to start again. The beginning of
; the number is the same as in crates/shell/src/lib.rs.
!searchparse "${VERSION}" "" MAJOR "." MINOR "." PATCH
!define /intfmt A "%02X" "${MAJOR}"
!define /intfmt B "%02X" "${MINOR}"
!define /intfmt C "%04X" "${PATCH}"
!define FAMILY "{6F1B9D52-3C0E-4D7A-9A5E-"
!define CLASS "${FAMILY}F10C${A}${B}${C}}"
!define LIBRARY "fiu_shell-${VERSION}.dll"
!define CLASSES "Software\Classes"
!define LIST "Fiu.Sums"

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
; It is not a readme: it is the only other box that this page can have.
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(EXPLORER)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION UseInExplorer
; Changing what Explorer does is for the person to ask for.
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
; For the next page only.
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowFinish
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE LeaveFinish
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
${PHRASE} FINISH "Copy and paste as always, or drag files onto its window and choose where the copy goes." \
  "Copiá y pegá como siempre, o arrastrá archivos a su ventana y elegí dónde dejar la copia."
${PHRASE} EXPLORER "Use Fiu to copy and move in Explorer" "Usar Fiu al copiar y mover en el Explorador"
${PHRASE} LIST_OF_SUMS "List of checksums" "Lista de sumas"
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

; Forgets the library of whatever version was here. The Explorer may have it loaded: then it cannot
; be deleted, but it can be moved away.
!macro PUT_LIBRARIES_AWAY
  ReadRegStr $0 HKCU "${CLASSES}\Directory\shellex\DragDropHandlers\Fiu" ""
  StrLen $1 "${FAMILY}"
  StrCpy $1 $0 $1
  ${If} $1 == "${FAMILY}"
    DeleteRegKey HKCU "${CLASSES}\CLSID\$0"
  ${EndIf}
  Delete "$INSTDIR\fiu_shell.*.old"
  Delete "$INSTDIR\fiu_shell*.dll"
  FindFirst $2 $3 "$INSTDIR\fiu_shell*.dll"
  ${DoWhile} $3 != ""
    GetTempFileName $0
    Delete "$0"
    ClearErrors
    Rename "$INSTDIR\$3" "$0"
    ${If} ${Errors}
      ; The folder for temporary files is in another drive.
      System::Call 'kernel32::GetTickCount() i.r0'
      Rename "$INSTDIR\$3" "$INSTDIR\fiu_shell.$0.old"
    ${EndIf}
    FindNext $2 $3
  ${Loop}
  FindClose $2
!macroend

; So that the Explorer notices without starting again.
!macro TELL_EXPLORER
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section "Fiu"
  ; This installer is a 32-bit program, and Windows would keep the library where only those look.
  SetRegView 64
  !insertmacro CLOSE_FIU
  SetOutPath "$INSTDIR"
  File "${FROM}\fiuw.exe"
  File "${FROM}\fiu.exe"
  File "..\LICENSE"
  !insertmacro PUT_LIBRARIES_AWAY
  File "/oname=${LIBRARY}" "${FROM}\fiu_shell.dll"
  WriteRegStr HKCU "${CLASSES}\CLSID\${CLASS}" "" "Fiu"
  WriteRegStr HKCU "${CLASSES}\CLSID\${CLASS}\InprocServer32" "" "$INSTDIR\${LIBRARY}"
  WriteRegStr HKCU "${CLASSES}\CLSID\${CLASS}\InprocServer32" "ThreadingModel" "Apartment"
  WriteRegStr HKCU "${CLASSES}\Directory\shellex\DragDropHandlers\Fiu" "" "${CLASS}"
  WriteRegStr HKCU "${CLASSES}\Drive\shellex\DragDropHandlers\Fiu" "" "${CLASS}"
  ; It is offered for the lists of sums. Whatever opens them now goes on doing it.
  WriteRegStr HKCU "${CLASSES}\${LIST}" "" "$(LIST_OF_SUMS)"
  WriteRegStr HKCU "${CLASSES}\${LIST}\DefaultIcon" "" "$INSTDIR\fiuw.exe,0"
  WriteRegStr HKCU "${CLASSES}\${LIST}\shell\open\command" "" '"$INSTDIR\fiuw.exe" "%1"'
  WriteRegStr HKCU "${CLASSES}\.sha256\OpenWithProgids" "${LIST}" ""
  !insertmacro TELL_EXPLORER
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

; Nobody becomes the copier of the Explorer without asking: a silent installation leaves it as it was.
Function UseInExplorer
  WriteRegDWORD HKCU "Software\Fiu" "Explorer" 1
FunctionEnd

; Whoever said yes before does not have to say it again.
Function ShowFinish
  ClearErrors
  ReadRegDWORD $0 HKCU "Software\Fiu" "Explorer"
  ${IfNot} ${Errors}
  ${AndIf} $0 = 1
    ${NSD_Check} $mui.FinishPage.ShowReadme
  ${EndIf}
FunctionEnd

Function LeaveFinish
  ${NSD_GetState} $mui.FinishPage.ShowReadme $0
  ${If} $0 <> ${BST_CHECKED}
    WriteRegDWORD HKCU "Software\Fiu" "Explorer" 0
  ${EndIf}
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "$(NEEDS)" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; What is left of unfinished copies stays: they are the person's, and another version can go on.
Section "Uninstall"
  SetRegView 64
  !insertmacro CLOSE_FIU
  !insertmacro PUT_LIBRARIES_AWAY
  DeleteRegKey HKCU "${CLASSES}\Directory\shellex\DragDropHandlers\Fiu"
  DeleteRegKey HKCU "${CLASSES}\Drive\shellex\DragDropHandlers\Fiu"
  DeleteRegKey HKCU "${CLASSES}\${LIST}"
  DeleteRegValue HKCU "${CLASSES}\.sha256\OpenWithProgids" "${LIST}"
  ; Only if there is nothing of anybody else in them.
  DeleteRegKey /ifempty HKCU "${CLASSES}\.sha256\OpenWithProgids"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.sha256"
  !insertmacro TELL_EXPLORER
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
