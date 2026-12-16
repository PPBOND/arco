; Exercise the shipping shutdown and replacement code without registering
; an installation or changing shortcuts in the developer's Windows profile.
Unicode true
RequestExecutionLevel user
SilentInstall silent
OutFile "${OUTPUT}"
!include "MUI2.nsh"
!include "LogicLib.nsh"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
Var Passive
Var Restart
Var TempExe
!include /CHARSET=UTF8 "..\hooks.nsh"

Section
  StrCpy $Passive 1
  ReadEnvStr $0 USERNAME
  StrCmp $0 "${TEST_USER}" +2
  Abort
  StrCpy $INSTDIR "$EXEDIR\app"
  Call ArcoQuit
  SetOutPath "$INSTDIR"
  StrCpy $TempExe "$EXEDIR\staged.exe"
  IfFileExists "$TempExe" 0 +2
    Call ReplaceArco
  WriteUninstaller "$EXEDIR\uninstall.exe"
  !insertmacro ArcoRelease
  IfFileExists "$EXEDIR\check-launch" 0 +3
    StrCpy $INSTDIR "$EXEDIR\no-program"
    Call LaunchArco
SectionEnd

Section "Uninstall"
  ReadEnvStr $0 USERNAME
  StrCmp $0 "${TEST_USER}" +2
  Abort
  StrCpy $Passive 1
  Call un.ArcoQuit
  !insertmacro ArcoRelease
SectionEnd
