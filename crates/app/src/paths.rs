//! Profile folders.
//!
//! The first instance owns `%APPDATA%\TeamSync` (the same folder as 1.x, so
//! identity, accounts and settings carry over). A second start hands over to
//! it, see instance.rs. Only `--new-instance` opens a separate copy: it runs
//! in a throw-away `TeamSync-<pid>` that is deleted on exit, shares the account
//! list, and never writes the shared device identity.

use crate::instance::{self, Claim};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub struct Paths {
    /// `%APPDATA%\TeamSync` — always the primary profile.
    pub base: PathBuf,
    /// The profile this instance uses (base, or `TeamSync-<pid>`).
    pub user_data: PathBuf,
    /// A separate copy next to the primary one (`--new-instance`).
    pub second_instance: bool,
    /// `TEAMSYNC_USER_DATA_DIR`: a self-contained test profile (identity,
    /// accounts and settings included) that is never deleted and never
    /// registers the protocol handler.
    pub isolated: bool,
}

static PATHS: OnceLock<Paths> = OnceLock::new();

pub fn get() -> &'static Paths {
    PATHS.get().expect("paths::init not called")
}

/// Picks the profile. `None`: this process has nothing to do, a running
/// instance was brought to the front (or does not respond).
pub fn init(args: &[String], link: Option<&str>) -> Option<&'static Paths> {
    let test_dir = std::env::var_os("TEAMSYNC_USER_DATA_DIR").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty());
    let isolated = test_dir.is_some();
    let base = test_dir.unwrap_or_else(|| dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("TeamSync"));
    let _ = fs::create_dir_all(&base);

    let forced = !isolated && std::env::var("TEAMSYNC_FORCE_SECOND_INSTANCE").as_deref() == Ok("1");
    let paths = if forced || args.iter().any(|a| a == "--new-instance") {
        let mut name = base.file_name().unwrap_or_default().to_os_string();
        name.push(format!("-{}", std::process::id()));
        let user_data = base.with_file_name(name);
        let _ = fs::create_dir_all(&user_data);
        Paths { base, user_data, second_instance: true, isolated }
    } else {
        match instance::claim(&base, &crate::deeplink::pipe_name(&base, isolated), link, Duration::from_secs(15)) {
            Claim::Primary => {}
            Claim::HandedOver => return None,
            Claim::Stuck => {
                if isolated {
                    eprintln!("another instance holds {} and does not respond", base.display());
                } else {
                    instance::report_stuck(crate::settings::is_turkish(&base));
                }
                return None;
            }
        }
        // 1.x (and the installer's old copy) looks for a running instance here.
        if let Err(e) = fs::write(base.join("teamsync.lock"), std::process::id().to_string()) {
            eprintln!("teamsync.lock could not be written: {e}");
        }
        Paths { user_data: base.clone(), base, second_instance: false, isolated }
    };
    Some(PATHS.get_or_init(|| paths))
}

impl Paths {
    /// False for `--new-instance` copies: they must not write the identity.
    pub fn owns_base(&self) -> bool {
        self.user_data == self.base
    }
    pub fn file(&self, name: &str) -> PathBuf {
        self.user_data.join(name)
    }
    /// Files that stay in the base profile even for separate copies
    /// (accounts.json, device identity, settings).
    pub fn base_file(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }
    pub fn webview_data(&self) -> PathBuf {
        self.user_data.join("WebView2")
    }

    /// Releases the lock (primary) or deletes the throw-away profile (copy).
    pub fn cleanup(&self) {
        if !self.owns_base() {
            // WebView2 may still hold files for a moment; best effort.
            for _ in 0..5 {
                if fs::remove_dir_all(&self.user_data).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        } else if instance::read_lock(&self.base) == Some(std::process::id()) {
            let _ = fs::remove_file(self.base.join("teamsync.lock"));
        }
    }

    #[cfg(test)]
    pub fn for_test(base: &Path, user_data: &Path) -> Paths {
        Paths { base: base.into(), user_data: user_data.into(), second_instance: base != user_data, isolated: true }
    }
}

pub fn resource_dir(app: &tauri::AppHandle) -> PathBuf {
    use tauri::Manager;
    app.path()
        .resource_dir()
        .ok()
        .filter(|p| p.join("resources").exists())
        .unwrap_or_else(|| {
            // Development: the repository root.
            Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
        })
}
