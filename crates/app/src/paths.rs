//! Profile folders and the multi-instance lock.
//!
//! The app deliberately allows several instances (multiple accounts side by
//! side, E2E peers): the first one owns `%APPDATA%\TeamSync`; every further
//! instance runs in a throw-away `%APPDATA%\TeamSync-<pid>` that is deleted on
//! exit. This is the same layout the Electron build used, so a user's device
//! identity, accounts and settings are picked up unchanged.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Paths {
    /// `%APPDATA%\TeamSync` — always the primary profile.
    pub base: PathBuf,
    /// The profile this instance uses (base, or `TeamSync-<pid>`).
    pub user_data: PathBuf,
    pub second_instance: bool,
    /// `TEAMSYNC_USER_DATA_DIR`: a self-contained test profile (identity,
    /// accounts and settings included) that is never deleted and never
    /// registers the protocol handler.
    pub isolated: bool,
    lock_file: PathBuf,
}

static PATHS: OnceLock<Paths> = OnceLock::new();

pub fn get() -> &'static Paths {
    PATHS.get().expect("paths::init not called")
}

fn pid_running(pid: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => {
                let mut code = 0u32;
                let alive = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
                let _ = CloseHandle(h);
                alive
            }
            // Access denied still means the process exists.
            Err(e) => e.code() == windows::Win32::Foundation::E_ACCESSDENIED,
        }
    }
    #[cfg(not(windows))]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
}

pub fn init() -> &'static Paths {
    // E2E runs (the old harness passed Electron's --user-data-dir).
    if let Some(dir) = std::env::var_os("TEAMSYNC_USER_DATA_DIR").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()) {
        let _ = fs::create_dir_all(&dir);
        let lock_file = dir.join("teamsync.lock");
        let _ = fs::write(&lock_file, std::process::id().to_string());
        return PATHS.get_or_init(|| Paths { base: dir.clone(), user_data: dir, second_instance: true, isolated: true, lock_file });
    }
    let appdata = dirs::config_dir().unwrap_or_else(std::env::temp_dir);
    let base = appdata.join("TeamSync");
    let _ = fs::create_dir_all(&base);
    let lock_file = base.join("teamsync.lock");
    let me = std::process::id();

    let mut second = false;
    if let Ok(text) = fs::read_to_string(&lock_file) {
        match text.trim().parse::<u32>() {
            Ok(pid) if pid != me && pid_running(pid) => second = true,
            Ok(_) => {}
            Err(_) => second = !text.trim().is_empty(),
        }
    }
    if std::env::var("TEAMSYNC_FORCE_SECOND_INSTANCE").as_deref() == Ok("1") {
        second = true;
    }
    let user_data = if second {
        let p = appdata.join(format!("TeamSync-{me}"));
        let _ = fs::create_dir_all(&p);
        p
    } else {
        if fs::write(&lock_file, me.to_string()).is_err() {
            second = true;
        }
        if second {
            let p = appdata.join(format!("TeamSync-{me}"));
            let _ = fs::create_dir_all(&p);
            p
        } else {
            base.clone()
        }
    };
    PATHS.get_or_init(|| Paths { base, user_data, second_instance: second, isolated: false, lock_file })
}

impl Paths {
    pub fn file(&self, name: &str) -> PathBuf {
        self.user_data.join(name)
    }
    /// Files that the first build kept in the base profile even for second
    /// instances (accounts.json, device identity, settings).
    pub fn base_file(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }
    pub fn webview_data(&self) -> PathBuf {
        self.user_data.join("WebView2")
    }

    /// Releases the lock (primary) or deletes the throw-away profile (secondary).
    pub fn cleanup(&self) {
        if self.isolated {
            let _ = fs::remove_file(&self.lock_file);
        } else if self.second_instance {
            // WebView2 may still hold files for a moment; best effort.
            for _ in 0..5 {
                if fs::remove_dir_all(&self.user_data).is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        } else if fs::read_to_string(&self.lock_file).ok().and_then(|t| t.trim().parse::<u32>().ok()) == Some(std::process::id()) {
            let _ = fs::remove_file(&self.lock_file);
        }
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
