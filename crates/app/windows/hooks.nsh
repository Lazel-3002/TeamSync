; NSIS hooks for the Tauri installer (bundle.windows.nsis.installerHooks).
;
; Migration from the Electron build (1.x): electron-builder installed it
; per-user, one-click, into %LOCALAPPDATA%\Programs\<package name "teamsync">.
; Its uninstaller is named after the product: "Uninstall TeamSync.exe" up to
; 1.0.19, "Uninstall SkyBuddi.exe" since 1.0.20. This installer uses
; %LOCALAPPDATA%\Kankord, so without this hook both would stay installed (two
; shortcuts, two entries in "Installed apps"). Profile data in
; %APPDATA%\TeamSync is not touched by either uninstaller and is picked up by
; the new app.

; All locations are overridable so `cargo xtask installer-hooks` can run these
; macros against a fake install under target/hooks-test.
; electron-builder's keys are named uuid5(appId): the install folder is in
; Software\<guid>, the entry in "Installed apps" in ...\Uninstall\<guid>.
!ifndef TS_ELECTRON_INSTALL_KEY
  !define TS_ELECTRON_INSTALL_KEY "Software\e21c3ad0-9dfb-59e2-afa9-96a7a85491a8"
!endif
!ifndef TS_ELECTRON_KEY
  !define TS_ELECTRON_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\e21c3ad0-9dfb-59e2-afa9-96a7a85491a8"
!endif
!ifndef TS_ELECTRON_DIR
  !define TS_ELECTRON_DIR "$LOCALAPPDATA\Programs\teamsync"
!endif

; Only an Electron install has an uninstaller of this name (ours is
; uninstall.exe). $R9 = its folder.
!macro TS_REMOVE_ELECTRON NAME
  ${If} ${FileExists} "$R9\Uninstall ${NAME}.exe"
  ${AndIf} $R9 != $INSTDIR
    DetailPrint "Removing the previous ${NAME} (Electron) from $R9"
    ; _?= runs it in place and waits (otherwise it copies itself to %TEMP%
    ; and returns at once, racing this installer).
    ExecWait '"$R9\Uninstall ${NAME}.exe" /S /currentuser _?=$R9' $R7
    ; Failed (files in use): keep its entry so that it can still be removed.
    ${IfNot} ${FileExists} "$R9\TeamSync.exe"
      Delete "$R9\Uninstall ${NAME}.exe"
      RMDir "$R9"
      DeleteRegKey HKCU "${TS_ELECTRON_KEY}"
      DeleteRegKey HKCU "${TS_ELECTRON_INSTALL_KEY}"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $R7
  Push $R8
  Push $R9
  StrCpy $R9 "${TS_ELECTRON_DIR}"
  ReadRegStr $R8 HKCU "${TS_ELECTRON_INSTALL_KEY}" "InstallLocation"
  ${If} $R8 != ""
    StrCpy $R9 $R8
  ${EndIf}
  !insertmacro TS_REMOVE_ELECTRON "SkyBuddi"
  !insertmacro TS_REMOVE_ELECTRON "TeamSync"
  Pop $R9
  Pop $R8
  Pop $R7
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; "--force-run": start the app after a silent installation. Used by our own
  ; updater and by the Electron app's one (electron-updater runs the installer
  ; with "--updated /S --force-run"). Tauri's own flag for that is /R.
  Push $R0
  ClearErrors
  ${GetOptions} $CMDLINE "--force-run" $R0
  ${IfNot} ${Errors}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
  ${EndIf}
  Pop $R0
!macroend
