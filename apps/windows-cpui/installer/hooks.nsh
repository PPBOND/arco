; Match the single-instance identity in shell.rs and activation.rs.
; A hidden window acknowledges a quit request before the app has finished
; saving drafts, shutting down the core and releasing the executable.
Var ArcoGate

LangString ArcoClose ${LANG_ENGLISH} "Arco is running. Close it and continue? If there is active work, confirm the exit in Arco."
LangString ArcoClose ${LANG_SIMPCHINESE} "Arco 正在运行。是否关闭 Arco 并继续？如有进行中的任务，请在 Arco 中确认退出。"
LangString ArcoWaiting ${LANG_ENGLISH} "Waiting for Arco to exit. Check Arco for a confirmation dialog."
LangString ArcoWaiting ${LANG_SIMPCHINESE} "正在等待 Arco 退出。如有退出确认窗口，请在 Arco 中确认。"
LangString ArcoBusy ${LANG_ENGLISH} "Arco has not exited. Confirm the exit in Arco or quit it from the tray, then retry. Cancel to keep the current version."
LangString ArcoBusy ${LANG_SIMPCHINESE} "Arco 尚未退出。请在 Arco 中确认退出，或从托盘退出后重试。取消将保留当前版本。"
LangString ArcoLocked ${LANG_ENGLISH} "Could not replace arco-desktop.exe. Close any other copies in this folder and check write access, then retry."
LangString ArcoLocked ${LANG_SIMPCHINESE} "无法替换 arco-desktop.exe。请退出此目录中其他正在运行的 Arco 实例，检查写入权限后重试。"
LangString ArcoLaunchFailed ${LANG_ENGLISH} "Arco was installed, but Windows could not start it. Retry or open Arco from the Start menu."
LangString ArcoLaunchFailed ${LANG_SIMPCHINESE} "Arco 已安装，但 Windows 无法启动它。请重试，或稍后从开始菜单打开 Arco。"

!macro ArcoRelease
  ${If} $ArcoGate != 0
    System::Call 'kernel32::CloseHandle(p $ArcoGate)'
    StrCpy $ArcoGate 0
  ${EndIf}
!macroend

!macro ArcoShutdown prefix
Function ${prefix}ArcoQuit
  ReadEnvStr $R6 USERNAME
  StrCpy $R6 "io.github.eveningstudy.arco.$R6"
  StrCpy $ArcoGate 0
  StrCpy $R5 0
retry:
  StrCpy $R9 0
lookup:
  FindWindow $R8 "Arco.InstanceActivation" "$R6"
  ${If} $R8 = 0
    ; HWND_MESSAGE was used before the activation window became top-level.
    FindWindow $R8 "Arco.InstanceActivation" "$R6" -3
  ${EndIf}
  ${If} $R8 = 0
    ; The mutex can predate window creation or outlive window destruction.
    ; Never keep a handle to an existing instance's mutex while waiting.
    System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\$R6") p .R4 ?e'
    Pop $R7
    ${IfThen} $R4 = 0 ${|} Goto busy ${|}
    ${If} $R7 != 183
      StrCpy $ArcoGate $R4
      Return
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p R4)'
    Goto pending
  ${EndIf}

  ${If} $R5 = 0
    IfSilent consent
    StrCmp "$Passive" "1" consent
    MessageBox MB_OKCANCEL|MB_ICONQUESTION "$(ArcoClose)" /SD IDOK IDCANCEL cancel
consent:
    StrCpy $R5 1
    DetailPrint "$(ArcoWaiting)"
  ${EndIf}
  ; Open a SYNCHRONIZE-only handle before asking the window to close.
  System::Call 'user32::GetWindowThreadProcessId(p R8, *i .R3) i .R7'
  ${IfThen} $R7 = 0 ${|} Goto pending ${|}
  System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i R3) p .R4'
  ${IfThen} $R4 = 0 ${|} Goto pending ${|}
  System::Call 'user32::AllowSetForegroundWindow(i R3)'
  StrCpy $R7 0
  SendMessage $R8 0x8486 0 0 $R7 /TIMEOUT=5000
  StrCpy $R2 15000
  IfSilent 0 +2
    StrCpy $R2 60000
  ; A build without the handler may already be exiting on its own.
  ${IfThen} $R7 != 1 ${|} StrCpy $R2 1000 ${|}
  System::Call 'kernel32::WaitForSingleObject(p R4, i R2) i .R7'
  System::Call 'kernel32::CloseHandle(p R4)'
  ${IfThen} $R7 != 0 ${|} Goto busy ${|}
pending:
  IntOp $R9 $R9 + 1
  ${If} $R9 < 100
    Sleep 100
    Goto lookup
  ${EndIf}
busy:
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(ArcoBusy)" /SD IDCANCEL IDRETRY retry
cancel:
  SetErrorLevel 2
  Abort "$(ArcoBusy)"
FunctionEnd
!macroend

!insertmacro ArcoShutdown ""
!insertmacro ArcoShutdown "un."

; The Finish checkbox and /R share one launch, after the gate is released.
Function LaunchArco
  StrCpy $Restart 0
  SetOutPath "$INSTDIR"
retry:
  ClearErrors
  Exec '"$INSTDIR\arco-desktop.exe"'
  ${If} ${Errors}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(ArcoLaunchFailed)" /SD IDCANCEL IDRETRY retry
    SetErrorLevel 3
  ${EndIf}
FunctionEnd

!macro ArcoReplaceFile functionName fileName
Function ${functionName}
retry:
  StrCpy $R9 20
  ${Do}
    System::Call 'kernel32::MoveFileExW(w "$TempExe", w "$INSTDIR\${fileName}", i 1) i .r0 ?e'
    Pop $R7
    ${IfThen} $0 != 0 ${|} Return ${|}
    ; Retry transient sharing or access failures after the old process exits.
    ${If} $R7 != 32
    ${AndIf} $R7 != 5
      ${ExitDo}
    ${EndIf}
    Sleep 100
    IntOp $R9 $R9 - 1
  ${LoopUntil} $R9 = 0
  MessageBox MB_RETRYCANCEL|MB_ICONSTOP "$(ArcoLocked)" /SD IDCANCEL IDRETRY retry
  Delete "$TempExe"
  !insertmacro ArcoRelease
  SetErrorLevel 2
  Abort "$(ArcoLocked)"
FunctionEnd
!macroend
!insertmacro ArcoReplaceFile ReplaceArco "arco-desktop.exe"
!ifdef DESKDIVE_ARCHIVE
!insertmacro ArcoReplaceFile ReplaceDeskDive "DeskDive.zip"
!endif
!ifdef WEBVIEW2_LOADER
!insertmacro ArcoReplaceFile ReplaceLoader "WebView2Loader.dll"
!endif
