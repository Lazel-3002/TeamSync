//! `cargo xtask installer-hooks` — runs the installer's NSIS hooks
//! (crates/app/windows/hooks.nsh) against a fake Electron 1.x install.
//!
//! Everything lives in `target/hooks-test/`; nothing else on the machine is
//! touched (no real install, no registry writes). Built with the NSIS that the
//! Tauri bundler downloads (`cargo xtask dist` once).
//!
//! - a stand-in "Uninstall SkyBuddi.exe" (1.0.20) / "Uninstall TeamSync.exe" (up
//!   to 1.0.19) logs its command line and deletes the fake app files, like
//!   electron-builder's uninstaller run with `_?=`
//! - a stand-in `TeamSync.exe` writes `launched.txt` when started
//! - a harness runs NSIS_HOOK_PREINSTALL + NSIS_HOOK_POSTINSTALL

use anyhow::{bail, ensure, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn nsis_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).context("LOCALAPPDATA is not set")?;
    let dir = base.join("tauri").join("NSIS");
    ensure!(
        dir.join("makensis.exe").exists(),
        "makensis not found in {} — run `cargo xtask dist` once (the Tauri bundler downloads NSIS)",
        dir.display()
    );
    Ok(dir)
}

fn win(p: &Path) -> String {
    p.display().to_string().replace('/', "\\")
}

fn compile(nsis: &Path, script: &Path, body: &str) -> Result<()> {
    fs::write(script, body)?;
    let out = Command::new(nsis.join("makensis.exe")).arg("/V2").arg(script).output()?;
    if !out.status.success() {
        bail!("makensis {}:\n{}{}", script.display(), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

fn wait_for(p: &Path, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if p.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    p.exists()
}

pub fn run(root: &Path) -> Result<()> {
    let nsis = nsis_dir()?;
    let dir = root.join("target").join("hooks-test");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let electron = dir.join("Programs").join("teamsync");
    let fresh = dir.join("Kankord");
    let log = dir.join("Programs").join("uninstall.log");
    let launched = fresh.join("launched.txt");

    let uninstaller = dir.join("fake-uninstaller.exe");
    compile(
        &nsis,
        &dir.join("fake-uninstaller.nsi"),
        &format!(
            r#"Unicode true
OutFile "{}"
SilentInstall silent
RequestExecutionLevel user
Section
  FileOpen $0 "$EXEDIR\..\uninstall.log" w
  FileWrite $0 $CMDLINE
  FileClose $0
  IfFileExists "$EXEDIR\busy" done
  Delete "$EXEDIR\TeamSync.exe"
  RMDir /r "$EXEDIR\resources"
  done:
SectionEnd
"#,
            win(&uninstaller)
        ),
    )?;
    let app = dir.join("fake-app.exe");
    compile(
        &nsis,
        &dir.join("fake-app.nsi"),
        &format!(
            r#"Unicode true
OutFile "{}"
SilentInstall silent
RequestExecutionLevel user
Section
  FileOpen $0 "$EXEDIR\launched.txt" w
  FileWrite $0 $CMDLINE
  FileClose $0
SectionEnd
"#,
            win(&app)
        ),
    )?;
    let harness = dir.join("harness.exe");
    compile(
        &nsis,
        &dir.join("harness.nsi"),
        &format!(
            r#"Unicode true
!addplugindir /x86-unicode "{plugins}"
!include LogicLib.nsh
!include FileFunc.nsh
!define MAINBINARYNAME "TeamSync"
!define TS_ELECTRON_DIR "{electron}"
!define TS_ELECTRON_KEY "Software\TeamSync-installer-hooks-test\absent"
!define TS_ELECTRON_INSTALL_KEY "Software\TeamSync-installer-hooks-test\absent2"
!include "{hooks}"
OutFile "{out}"
InstallDir "{fresh}"
SilentInstall silent
RequestExecutionLevel user
Section
  !insertmacro NSIS_HOOK_PREINSTALL
  !insertmacro NSIS_HOOK_POSTINSTALL
SectionEnd
"#,
            plugins = win(&nsis.join("Plugins").join("x86-unicode").join("additional")),
            electron = win(&electron),
            hooks = win(&root.join("crates").join("app").join("windows").join("hooks.nsh")),
            out = win(&harness),
            fresh = win(&fresh),
        ),
    )?;

    let fake_electron_install = |name: &str| -> Result<()> {
        fs::create_dir_all(electron.join("resources"))?;
        fs::write(electron.join("TeamSync.exe"), b"electron")?;
        fs::write(electron.join("resources").join("app.asar"), b"asar")?;
        fs::copy(&uninstaller, electron.join(format!("Uninstall {name}.exe")))?;
        Ok(())
    };
    let reset = || {
        let _ = fs::remove_dir_all(&electron);
        let _ = fs::remove_file(&log);
        let _ = fs::remove_dir_all(&fresh);
        let _ = fs::create_dir_all(&fresh);
        let _ = fs::copy(&app, fresh.join("TeamSync.exe"));
    };
    let run_harness = |args: &[String]| -> Result<()> {
        let st = Command::new(&harness).args(args).status()?;
        ensure!(st.success(), "harness exited with {st}");
        Ok(())
    };

    // 1) electron-updater's update of a 1.x install: "--updated /S --force-run".
    let want = format!("/S /currentuser _?={}", win(&electron));
    for name in ["SkyBuddi", "TeamSync"] {
        reset();
        fake_electron_install(name)?;
        run_harness(&["--updated".into(), "/S".into(), "--force-run".into(), format!("/D={}", win(&fresh))])?;
        let cmdline = fs::read_to_string(&log).with_context(|| format!("\"Uninstall {name}.exe\" was not run"))?;
        ensure!(cmdline.contains(&want), "uninstaller command line {cmdline:?} lacks {want:?}");
        ensure!(!electron.exists(), "the old install folder is still there");
        ensure!(wait_for(&launched, 10), "the app was not started after --force-run");
        eprintln!("  ok  1.x install removed (Uninstall {name}.exe {want}), app started");
    }

    // 2) Fresh install: nothing to remove, no --force-run → app not started.
    reset();
    run_harness(&["/S".into(), format!("/D={}", win(&fresh))])?;
    ensure!(!log.exists(), "an uninstaller ran although there was no 1.x install");
    std::thread::sleep(Duration::from_secs(2));
    ensure!(!launched.exists(), "the app was started without --force-run");
    eprintln!("  ok  fresh install: nothing removed, app not started");

    // 3) Guard: never run the uninstaller of the folder being installed to.
    reset();
    fake_electron_install("SkyBuddi")?;
    run_harness(&["/S".into(), format!("/D={}", win(&electron))])?;
    ensure!(!log.exists(), "the uninstaller ran on the target folder itself");
    ensure!(electron.join("Uninstall SkyBuddi.exe").exists(), "the target folder was emptied");
    eprintln!("  ok  same folder: left alone");

    // 4) Files in use: the old uninstaller stays, so it can be removed later.
    reset();
    fake_electron_install("SkyBuddi")?;
    fs::write(electron.join("busy"), b"")?;
    run_harness(&["/S".into(), format!("/D={}", win(&fresh))])?;
    ensure!(log.exists(), "the uninstaller was not run");
    ensure!(electron.join("Uninstall SkyBuddi.exe").exists(), "the uninstaller of a remaining install was deleted");
    eprintln!("  ok  failed removal: the old uninstaller is kept");

    let _ = fs::remove_dir_all(&dir);
    eprintln!("installer hooks: 5/5 scenarios passed");
    Ok(())
}
