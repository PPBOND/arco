Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "hooks.nsh"

!define MAINBINARYNAME "arco-desktop"
!define APPKEY "Software\github\Arco"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Arco"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
Name "Arco"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Arco"
InstallDirRegKey HKCU "${APPKEY}" ""
Icon "..\..\desktop\src-tauri\icons\icon.ico"
UninstallIcon "..\..\desktop\src-tauri\icons\icon.ico"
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
  ${AndIf} $UpdateMode != 1
    CreateShortcut "$SMPROGRAMS\Arco.lnk" "$INSTDIR\arco-desktop.exe"
    CreateShortcut "$DESKTOP\Arco.lnk" "$INSTDIR\arco-desktop.exe"
  ${EndIf}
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
