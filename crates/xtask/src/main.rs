//! `cargo xtask <command>` — build tooling for TeamSync (replaces the npm scripts).
//!
//! * `build [--release]`  compile the RNNoise worklet + WASM UI, assemble
//!   `target/web` and build the native shell.
//! * `run [--release] [-- args]` build and start the app.
//! * `dist`               release build + NSIS installer (needs `cargo tauri`).
//! * `web [--release]`    only assemble the frontend bundle.
//! * `i18n-audit`         check every locale catalog for missing keys.
//! * `net-diagnose [...]` run the connectivity diagnosis (see `teamsync --diagnose-net`).

mod e2e;
mod i18n;
mod installer_hooks;

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf()
}

/// Where cargo puts its output (`target/web` always stays in the workspace:
/// tauri.conf.json points to it).
fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").filter(|d| !d.is_empty()) {
        Some(d) => root().join(d),
        None => root().join("target"),
    }
}

fn cargo() -> Command {
    Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
}

fn run(mut cmd: Command) -> Result<()> {
    eprintln!("› {:?}", cmd);
    let status = cmd.status().with_context(|| format!("failed to start {:?}", cmd))?;
    if !status.success() {
        bail!("command failed with {status}: {:?}", cmd);
    }
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src).with_context(|| format!("read {}", src.display()))? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            // Only rewrite changed files so the native build's asset embedding
            // (which tracks mtimes) does not rebuild needlessly.
            let same = std::fs::read(&to).ok().is_some_and(|old| old == std::fs::read(&from).unwrap_or_default());
            if !same {
                std::fs::copy(&from, &to).with_context(|| format!("copy {}", from.display()))?;
            }
        }
    }
    Ok(())
}

fn build_rnnoise(out: &Path) -> Result<()> {
    let root = root();
    let mut cmd = cargo();
    cmd.current_dir(&root).args([
        "build", "-p", "teamsync-rnnoise", "--target", "wasm32-unknown-unknown", "--release",
    ]);
    run(cmd)?;
    let wasm = target_dir().join("wasm32-unknown-unknown/release/teamsync_rnnoise.wasm");
    let dir = out.join("rnnoise");
    std::fs::create_dir_all(&dir)?;
    std::fs::copy(&wasm, dir.join("teamsync_rnnoise.wasm"))?;
    Ok(())
}

fn build_ui(out: &Path, release: bool) -> Result<()> {
    let root = root();
    let mut cmd = cargo();
    cmd.current_dir(&root)
        .args(["build", "-p", "teamsync-ui", "--target", "wasm32-unknown-unknown"]);
    if release {
        cmd.arg("--release");
    }
    run(cmd)?;
    let profile = if release { "release" } else { "debug" };
    let wasm = target_dir().join(format!("wasm32-unknown-unknown/{profile}/teamsync_ui.wasm"));
    let pkg = out.join("pkg");
    std::fs::create_dir_all(&pkg)?;
    eprintln!("› wasm-bindgen {}", wasm.display());
    let mut bg = wasm_bindgen_cli_support::Bindgen::new();
    bg.input_path(&wasm)
        .web(true)?
        .omit_default_module_path(false)
        .debug(!release)
        .keep_debug(!release)
        .typescript(false);
    bg.generate(&pkg).context("wasm-bindgen")?;
    Ok(())
}

/// Assembles `target/web`, the folder Tauri embeds as the app's frontend.
fn build_web(release: bool) -> Result<PathBuf> {
    let root = root();
    let out = root.join("target/web");
    std::fs::create_dir_all(&out)?;
    copy_dir(&root.join("web"), &out)?;
    build_rnnoise(&out)?;
    build_ui(&out, release)?;
    Ok(out)
}

fn build_native(release: bool) -> Result<()> {
    let mut cmd = cargo();
    cmd.current_dir(root()).args(["build", "-p", "teamsync"]);
    if release {
        cmd.arg("--release");
    }
    run(cmd)
}

fn exe_path(release: bool) -> PathBuf {
    target_dir().join(format!(
        "{}/teamsync{}",
        if release { "release" } else { "debug" },
        std::env::consts::EXE_SUFFIX
    ))
}

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        args.push("build".into());
    }
    let cmd = args.remove(0);
    let passthrough: Vec<String> = match args.iter().position(|a| a == "--") {
        Some(i) => args.split_off(i).into_iter().skip(1).collect(),
        None => Vec::new(),
    };
    let release = args.iter().any(|a| a == "--release" || a == "-r");
    match cmd.as_str() {
        "web" => {
            build_web(release)?;
        }
        "build" => {
            build_web(release)?;
            build_native(release)?;
        }
        "run" => {
            build_web(release)?;
            build_native(release)?;
            let mut c = Command::new(exe_path(release));
            c.args(&passthrough);
            run(c)?;
        }
        "dist" => {
            build_web(true)?;
            let mut c = cargo();
            c.current_dir(root().join("crates/app"))
                .args(["tauri", "build", "--bundles", "nsis"]);
            run(c)?;
            eprintln!(
                "installer: {}",
                target_dir().join("release/bundle/nsis").display()
            );
        }
        "i18n-audit" => i18n::audit(&root(), &args)?,
        "installer-hooks" => installer_hooks::run(&root())?,
        "e2e" => {
            if !args.iter().any(|a| a == "--no-build" || a == "--list") {
                build_web(false)?;
                build_native(false)?;
            }
            e2e::run(&root(), &exe_path(false), &args)?;
        }
        "net-diagnose" => {
            build_native(false)?;
            let mut c = Command::new(exe_path(false));
            c.arg("--diagnose-net").args(&args).args(&passthrough);
            run(c)?;
        }
        other => bail!("unknown xtask command `{other}` (build | run | dist | web | e2e | i18n-audit | installer-hooks | net-diagnose)"),
    }
    Ok(())
}
