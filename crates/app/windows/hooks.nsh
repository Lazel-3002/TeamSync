; NSIS hooks for the Tauri installer (bundle.windows.nsis.installerHooks).
;
; Migration from the Electron build (1.x): electron-builder installed it
; per-user, one-click, into %LOCALAPPDATA%\Programs\<package name "teamsync">
; with "Uninstall TeamSync.exe"; this installer uses %LOCALAPPDATA%\TeamSync.
; Without this hook both would stay installed (two shortcuts, two entries in
; "Installed apps"). Profile data in %APPDATA%\TeamSync is not touched by
; either uninstaller and is picked up by the new app.

; Both locations are overridable so `cargo xtask installer-hooks` can run these
; macros against a fake install under target/hooks-test.
; Uninstall key of the Electron build: electron-builder's uuid5(appId).
!ifndef TS_ELECTRON_KEY
  !define TS_ELECTRON_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\e21c3ad0-9dfb-59e2-afa9-96a7a85491a8"
!endif
!ifndef TS_ELECTRON_DIR
  !define TS_ELECTRON_DIR "$LOCALAPPDATA\Programs\teamsync"
!endif

!macro NSIS_HOOK_PREINSTALL
  Push $R7
  Push $R8
  Push $R9
  StrCpy $R9 "${TS_ELECTRON_DIR}"
  ReadRegStr $R8 HKCU "${TS_ELECTRON_KEY}" "InstallLocation"
  ${If} $R8 != ""
    StrCpy $R9 $R8
  ${EndIf}
  ; Only an Electron install has this uninstaller name (ours is uninstall.exe).
  ${If} ${FileExists} "$R9\Uninstall TeamSync.exe"
  ${AndIf} $R9 != $INSTDIR
    DetailPrint "Removing the previous TeamSync (Electron) from $R9"
    ; _?= runs it in place and waits (otherwise it copies itself to %TEMP%
    ; and returns at once, racing this installer).
    ExecWait '"$R9\Uninstall TeamSync.exe" /S /currentuser _?=$R9' $R7
    Delete "$R9\Uninstall TeamSync.exe"
    RMDir "$R9"
    DeleteRegKey HKCU "${TS_ELECTRON_KEY}"
  ${EndIf}
  Pop $R9
  Pop $R8
  Pop $R7
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; The Electron app's updater (electron-updater, quitAndInstall(true, true))
  ; starts the installer with "--updated /S --force-run" and expects it to
  ; start the app again; Tauri's own flag for that is /R.
  Push $R0
  ClearErrors
  ${GetOptions} $CMDLINE "--force-run" $R0
  ${IfNot} ${Errors}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
  ${EndIf}
  Pop $R0
!macroend
