//! Automatic updates from GitHub Releases (replaces electron-updater).
//!
//! On start (release builds only) and every 4 h the latest release is
//! checked; a newer NSIS installer is downloaded in the background (and
//! verified against `<installer>.sha256` when the release has one). The UI
//! gets `update-status` events: idle | dev | checking | downloading |
//! downloaded | none | error. Installing runs the installer silently and
//! restarts the app; a downloaded update is also installed on quit.

use crate::{state::AppState, wins};
use futures_util::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

const REPO: &str = "Lazel-3002/TeamSync";
static INSTALLER: parking_lot::Mutex<Option<PathBuf>> = parking_lot::Mutex::new(None);
static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn enabled() -> bool {
    !cfg!(debug_assertions) && std::env::var("TEAMSYNC_E2E_OFFLINE").as_deref() != Ok("1")
}

fn set_status(app: &AppHandle, v: Value) {
    *app.state::<AppState>().update_status.lock() = v.clone();
    wins::emit_main(app, "update-status", v);
}

pub fn status(app: &AppHandle) -> Value {
    if !enabled() {
        return json!({ "state": "dev" });
    }
    app.state::<AppState>().update_status.lock().clone()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("TeamSync/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

fn pick_installer(assets: &[Value]) -> Option<&Value> {
    assets.iter().find(|a| {
        let n = a["name"].as_str().unwrap_or("").to_lowercase();
        n.ends_with(".exe") && (n.contains("setup") || n.contains("installer"))
    })
}

pub async fn check(app: AppHandle) -> Value {
    if !enabled() {
        return json!({ "state": "dev" });
    }
    if BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return status(&app);
    }
    let result = check_inner(&app).await;
    BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
    if let Err(e) = result {
        let msg: String = e.chars().take(200).collect();
        set_status(&app, json!({ "state": "error", "message": msg }));
    }
    status(&app)
}

async fn check_inner(app: &AppHandle) -> Result<(), String> {
    if status(app)["state"] == "downloaded" {
        return Ok(());
    }
    set_status(app, json!({ "state": "checking" }));
    let http = client();
    let rel: Value = http
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let tag = rel["tag_name"].as_str().unwrap_or("").trim_start_matches('v');
    let latest = semver::Version::parse(tag).map_err(|e| format!("bad release tag {tag}: {e}"))?;
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version");
    if latest <= current {
        set_status(app, json!({ "state": "none" }));
        return Ok(());
    }
    let assets = rel["assets"].as_array().cloned().unwrap_or_default();
    let asset = pick_installer(&assets).ok_or("release has no installer")?;
    let name = asset["name"].as_str().unwrap_or("TeamSync-Setup.exe").to_string();
    let url = asset["browser_download_url"].as_str().ok_or("installer url missing")?.to_string();
    let total = asset["size"].as_u64().unwrap_or(0);
    let version = latest.to_string();
    set_status(app, json!({ "state": "downloading", "version": version, "percent": 0 }));

    let expected_sha = match assets.iter().find(|a| a["name"].as_str() == Some(&format!("{name}.sha256"))) {
        Some(a) => {
            let u = a["browser_download_url"].as_str().unwrap_or("");
            let text = http.get(u).send().await.map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
            text.split_whitespace().next().map(|s| s.to_lowercase())
        }
        None => None,
    };

    let dir = std::env::temp_dir().join("teamsync-update");
    let _ = tokio::fs::create_dir_all(&dir).await;
    let target = dir.join(&name);
    let resp = http.get(&url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
    let total = resp.content_length().unwrap_or(total);
    let mut stream = resp.bytes_stream();
    let mut hasher = Sha256::new();
    let mut buf: Vec<u8> = Vec::with_capacity(total as usize);
    let mut last_pct = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        hasher.update(&chunk);
        buf.extend_from_slice(&chunk);
        if total > 0 {
            let pct = (buf.len() as u64 * 100 / total) as u32;
            if pct != last_pct {
                last_pct = pct;
                set_status(app, json!({ "state": "downloading", "version": version, "percent": pct }));
            }
        }
    }
    if let Some(expected) = expected_sha {
        let got = hex::encode(hasher.finalize());
        if got != expected {
            return Err("downloaded installer failed verification".into());
        }
    }
    tokio::fs::write(&target, &buf).await.map_err(|e| e.to_string())?;
    *INSTALLER.lock() = Some(target);
    set_status(app, json!({ "state": "downloaded", "version": version }));
    Ok(())
}

pub fn start(app: AppHandle) {
    if !enabled() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            check(app.clone()).await;
            tokio::time::sleep(std::time::Duration::from_secs(4 * 3600)).await;
        }
    });
}

pub fn has_download() -> bool {
    INSTALLER.lock().as_ref().is_some_and(|p| p.exists())
}

/// Runs the downloaded installer silently; with `restart` the app is
/// started again afterwards. Returns false when there is nothing to install.
pub fn run_installer(restart: bool) -> bool {
    let Some(installer) = INSTALLER.lock().clone() else { return false };
    if !installer.exists() {
        return false;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut script = format!("start \"\" /wait \"{}\" /S", installer.display());
    if restart {
        script.push_str(&format!(" & start \"\" \"{}\"", exe.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        return std::process::Command::new("cmd")
            .args(["/C", &script])
            .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
            .spawn()
            .is_ok();
    }
    #[allow(unreachable_code)]
    {
        let _ = script;
        false
    }
}
