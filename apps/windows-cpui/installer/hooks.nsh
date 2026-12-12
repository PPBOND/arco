; Arco is the app formerly called Verre. Installing Arco removes that installation first, the
; way installing a newer version replaces an older one. Verre's data directory stays, so Arco
; keeps its settings on the first start, and a login entry Verre had moves to Arco.
Var FormerLoginEntry

; Asks a running Arco to quit the way its Quit menu item does, so the user is asked first while
; sessions or background work are running, and waits up to a minute for it. If Arco is still
; running then, stop without terminating its agents or background processes.
; Older versions without the quit handler must be closed manually.
!macro ArcoQuit
  FindWindow $R8 "io.github.eveningstudy.verre-sic" "io.github.eveningstudy.verre-siw"
  ${If} $R8 <> 0
    StrCpy $R7 0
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
      MessageBox MB_OK|MB_ICONEXCLAMATION "Please quit the older version from its tray icon and try again." /SD IDOK
      Abort "An older version is running."
    ${EndIf}
  ${EndIf}
!macroend

!macro BeforeUninstall
  !insertmacro ArcoQuit
!macroend

!macro BeforeInstall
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
    ; `_?=` runs the uninstaller in place so this waits for it; it then leaves itself behind.
    ClearErrors
    ExecWait '$R8 /S _?=$R9' $R7
    ${If} ${Errors}
    ${OrIf} $R7 <> 0
      Abort "Could not uninstall Verre."
    ${EndIf}
    Delete "$R9\uninstall.exe"
    RMDir "$R9"
  ${EndIf}
!macroend

!macro AfterInstall
  ; The same command line the app writes when the user turns on "Start at login".
  ${If} $FormerLoginEntry != ""
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Arco" '"$INSTDIR\${MAINBINARYNAME}.exe" --autostart'
  ${EndIf}
!macroend
