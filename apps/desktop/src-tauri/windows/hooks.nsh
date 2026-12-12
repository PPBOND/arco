; Arco is the app formerly called Verre. Installing Arco removes that installation first, the
; way installing a newer version replaces an older one. Verre's data directory stays, so Arco
; keeps its settings on the first start, and a login entry Verre had moves to Arco.
Var FormerLoginEntry

; Asks a running Arco to quit the way its Quit menu item does, so the user is asked first while
; sessions or background work are running, and waits up to a minute for it. If Arco is still
; running then, the install or uninstall stops: the Restart Manager check that follows would
; otherwise close it without asking, in a way that leaves it unresponsive.
; Message 0x8486 is WM_APP + 0x486, QUIT_FOR_INSTALL in apps/windows-cpui/src/activation.rs,
; which replies 1. Older Arco builds and Verre do not know it and are closed by force later on, as
; before. That is only left to happen while they run no program of their own: agents, terminals
; and SSH sessions are their child processes, and ending them could interrupt work. Otherwise the
; user is asked to quit the older app first, and a silent install or uninstall stops.
!macro ArcoQuit
  FindWindow $R8 "io.github.eveningstudy.verre-sic" "io.github.eveningstudy.verre-siw"
  ${If} $R8 <> 0
    SendMessage $R8 0x8486 0 0 $R7 /TIMEOUT=5000
    ${If} $R7 = 1
      StrCpy $R9 0
      ${Do}
        Sleep 100
        IntOp $R9 $R9 + 1
        FindWindow $R8 "io.github.eveningstudy.verre-sic" "io.github.eveningstudy.verre-siw"
        ${IfThen} $R8 = 0 ${|} ${ExitDo} ${|}
      ${LoopUntil} $R9 >= 600
      ${If} $R8 <> 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "Arco is still running. Close Arco, then try again." /SD IDOK
        Abort "Arco is still running."
      ${EndIf}
      Sleep 300
    ${Else}
      ${Do}
        !insertmacro ArcoChildCount $R8 $R9
        ${IfThen} $R9 = 0 ${|} ${ExitDo} ${|}
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "An earlier version of Arco is still running agents or terminals. Quit it from its tray icon, then click Retry." /SD IDCANCEL IDRETRY +2
        Abort "An earlier version of Arco is still running agents or terminals."
        FindWindow $R8 "io.github.eveningstudy.verre-sic" "io.github.eveningstudy.verre-siw"
        ${IfThen} $R8 = 0 ${|} ${ExitDo} ${|}
      ${Loop}
    ${EndIf}
  ${EndIf}
!macroend

; Counts the child processes of the process that owns `window`, leaving out the WebView2
; processes Verre always has. The installer is 32-bit, so PROCESSENTRY32W has no padding.
!macro ArcoChildCount window count
  Push $R1
  Push $R2
  Push $R3
  Push $R4
  Push $R5
  Push $R6
  StrCpy ${count} 0
  StrCpy $R4 0
  System::Call 'user32::GetWindowThreadProcessId(p ${window}, *i .r14)'
  System::Call 'kernel32::CreateToolhelp32Snapshot(i 2, i 0) p .r15'
  ${If} $R5 <> -1
    System::Call '*(&l4, i, i, p, i, i, i, i, i, &w260) p .r16'
    System::Call 'kernel32::Process32FirstW(p r15, p r16) i .r13'
    ${DoWhile} $R3 <> 0
      System::Call '*$R6(i, i, i, p, i, i, i .r12, i, i, &w260 .r11)'
      ${If} $R2 = $R4
      ${AndIf} $R1 != "msedgewebview2.exe"
        IntOp ${count} ${count} + 1
      ${EndIf}
      System::Call 'kernel32::Process32NextW(p r15, p r16) i .r13'
    ${Loop}
    System::Free $R6
    System::Call 'kernel32::CloseHandle(p r15)'
  ${EndIf}
  Pop $R6
  Pop $R5
  Pop $R4
  Pop $R3
  Pop $R2
  Pop $R1
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro ArcoQuit
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro ArcoQuit
  ReadRegStr $FormerLoginEntry HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Verre"
  ReadRegStr $R8 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Verre" "UninstallString"
  ReadRegStr $R9 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Verre" "InstallLocation"
  ${If} $R8 != ""
  ${AndIf} $R9 != ""
    ; The location is written with quotes; `_?=` needs the bare path.
    StrCpy $R7 $R9 1
    ${If} $R7 == '"'
      StrCpy $R9 $R9 -1 1
    ${EndIf}
    ; A running Verre makes its silent uninstaller give up, so it is closed first, as an update
    ; closes the running app. ArcoQuit has already stopped the install if it was running agents
    ; or terminals.
    nsExec::Exec 'taskkill /F /T /IM verre-desktop.exe'
    Pop $R7
    Sleep 500
    ; `_?=` runs the uninstaller in place so this waits for it; it then leaves itself behind.
    ExecWait '$R8 /S _?=$R9' $R7
    ${If} $R7 = 0
      Delete "$R9\uninstall.exe"
      RMDir "$R9"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; The same command line the app writes when the user turns on "Start at login".
  ${If} $FormerLoginEntry != ""
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Arco" '"$INSTDIR\${MAINBINARYNAME}.exe" --autostart'
  ${EndIf}
!macroend
