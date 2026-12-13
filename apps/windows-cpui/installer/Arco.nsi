Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "Win\COM.nsh"
!include "hooks.nsh"

!define MAINBINARYNAME "arco-desktop"
!define APPKEY "Software\github\Arco"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Arco"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
Name "Arco"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Arco"
InstallDirRegKey HKCU "${APPKEY}" ""
!define MUI_ICON "..\..\desktop\src-tauri\icons\icon.ico"
!define MUI_UNICON "${MUI_ICON}"
!define SHORTCUT_ICON "Arco-${ICON_ID}.ico"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Arco"
VIAddVersionKey "FileDescription" "Arco Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Arco contributors"
!ifdef SIGNTOOL
  !uninstfinalize '"${SIGNTOOL}" sign /sha1 ${THUMBPRINT} /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 "%1"' = 0
!endif

Var Passive
Var UpdateMode
Var NoShortcuts
Var Restart
Var TempExe

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPassive
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipPassive
!define MUI_FINISHPAGE_RUN "$INSTDIR\arco-desktop.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

!macro ReadFlag FLAG VAR
  ClearErrors
  ${GetOptions} $0 "${FLAG}" $1
  ${IfNot} ${Errors}
    StrCpy ${VAR} 1
  ${EndIf}
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "Arco requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext current
  ${GetParameters} $0
  !insertmacro ReadFlag "/P" $Passive
  !insertmacro ReadFlag "/NS" $NoShortcuts
  !insertmacro ReadFlag "/UPDATE" $UpdateMode
  !insertmacro ReadFlag "/R" $Restart
  ${If} $UpdateMode = 1
    StrCpy $Passive 1
  ${EndIf}
  ClearErrors
FunctionEnd

Function SkipPassive
  ${If} $Passive = 1
    Abort
  ${EndIf}
FunctionEnd

; Explorer caches icons by path even after an in-place EXE replacement.
; Updates change only the icon on existing links to this installation.
Function ArcoShortcut
  Pop $0
  StrCpy $1 "$LOCALAPPDATA\Arco\Icons\${SHORTCUT_ICON}"
  ${If} $UpdateMode != 1
    CreateShortcut "$0" "$INSTDIR\arco-desktop.exe" "" "$1" 0
  ${ElseIf} ${FileExists} "$0"
    !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r2 ""
    ${If} $2 P<> 0
      ${IUnknown::QueryInterface} $2 '("${IID_IPersistFile}",.r3)'
      ${If} $3 P<> 0
        ${IPersistFile::Load} $3 '("$0",${STGM_READWRITE}).r4'
        ${If} $4 = 0
          ${IShellLink::GetPath} $2 '(.r5,${NSIS_MAX_STRLEN},0,0).r4'
          ${If} $4 = 0
          ${AndIf} $5 == "$INSTDIR\arco-desktop.exe"
            ${IShellLink::SetIconLocation} $2 '("$1",0).r4'
            ${If} $4 = 0
              ${IPersistFile::Save} $3 '("$0",1)'
            ${EndIf}
          ${EndIf}
        ${EndIf}
        ${IUnknown::Release} $3 ""
      ${EndIf}
      ${IUnknown::Release} $2 ""
    ${EndIf}
  ${Else}
    Return
  ${EndIf}
  System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x1005, w "$0", p 0)'
FunctionEnd

Section "Arco"
  !insertmacro BeforeInstall
  SetOutPath "$INSTDIR"
  AllowSkipFiles off
  ; Stage on the destination volume. A locked executable leaves the installed copy intact.
  GetTempFileName $TempExe "$INSTDIR"
  File "/oname=$TempExe" "${PROGRAM}"
  System::Call 'kernel32::MoveFileExW(w "$TempExe", w "$INSTDIR\arco-desktop.exe", i 1) i .r0'
  ${If} $0 = 0
    Delete "$TempExe"
    MessageBox MB_OK|MB_ICONSTOP "Close Arco and retry installation." /SD IDOK
    Abort "Could not replace Arco."
  ${EndIf}

  SetOutPath "$INSTDIR\licenses\cpui"
  File "..\..\..\third_party\cpui\LICENSE"
  File "..\..\..\third_party\cpui\NOTICE"
  File "..\..\..\third_party\cpui\README.md"
  SetOutPath "$INSTDIR\licenses\fonts"
  File "..\..\..\third_party\cpui\fonts\Inter-LICENSE.txt"
  File "..\..\..\third_party\cpui\fonts\STIXTwoMath-LICENSE.txt"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${APPKEY}" "" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "MainBinaryName" "arco-desktop.exe"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "Arco"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "github"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" '"$INSTDIR\arco-desktop.exe"'
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" '"$INSTDIR"'
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" ${SIZE_KIB}
  ${If} $NoShortcuts != 1
    SetOutPath "$LOCALAPPDATA\Arco\Icons"
    File "/oname=${SHORTCUT_ICON}" "${MUI_ICON}"
    SetOutPath "$INSTDIR"
    Push "$SMPROGRAMS\Arco.lnk"
    Call ArcoShortcut
    Push "$DESKTOP\Arco.lnk"
    Call ArcoShortcut
  ${EndIf}
  ; Explorer can retain the previous executable icon across in-place updates.
  System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x1005, w "$INSTDIR\arco-desktop.exe", p 0)'
  !insertmacro AfterInstall
  ${If} $Passive = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

Function .onInstSuccess
  ${If} $Restart = 1
    Exec '"$INSTDIR\arco-desktop.exe"'
  ${EndIf}
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext current
  ${GetParameters} $0
  !insertmacro ReadFlag "/P" $Passive
  ${If} $Passive = 1
    SetSilent silent
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro BeforeUninstall
  ClearErrors
  Delete "$INSTDIR\arco-desktop.exe"
  IfErrors 0 +2
    Abort "Arco is still in use."
  Delete "$INSTDIR\licenses\cpui\LICENSE"
  Delete "$INSTDIR\licenses\cpui\NOTICE"
  Delete "$INSTDIR\licenses\cpui\README.md"
  Delete "$INSTDIR\licenses\fonts\Inter-LICENSE.txt"
  Delete "$INSTDIR\licenses\fonts\STIXTwoMath-LICENSE.txt"
  RMDir "$INSTDIR\licenses\cpui"
  RMDir "$INSTDIR\licenses\fonts"
  RMDir "$INSTDIR\licenses"
  ReadRegStr $0 HKCU "${APPKEY}" ""
  ${If} $0 == "$INSTDIR"
    Delete "$SMPROGRAMS\Arco.lnk"
    Delete "$DESKTOP\Arco.lnk"
    Delete "$LOCALAPPDATA\Arco\Icons\${SHORTCUT_ICON}"
    RMDir "$LOCALAPPDATA\Arco\Icons"
    ReadRegStr $1 HKCU "${RUNKEY}" "Arco"
    ${If} $1 == '"$INSTDIR\arco-desktop.exe" --autostart'
      DeleteRegValue HKCU "${RUNKEY}" "Arco"
    ${EndIf}
    DeleteRegKey HKCU "${UNINSTKEY}"
    DeleteRegKey HKCU "${APPKEY}"
  ${EndIf}
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
