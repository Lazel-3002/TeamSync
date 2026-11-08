//! Process-wide state of the native shell.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

pub struct AppState {
    pub browser_args: String,
    pub hw_accel_effective: bool,
    pub quitting: AtomicBool,
    pub hide_notified: AtomicBool,
    pub pending_deep_link: Mutex<Option<String>>,
    pub update_status: Mutex<Value>,
    pub language: Mutex<String>,
    pub e2e_offline: bool,
}

impl AppState {
    pub fn new(browser_args: String, hw_accel_effective: bool, deep_link: Option<String>) -> Self {
        AppState {
            browser_args,
            hw_accel_effective,
            quitting: AtomicBool::new(false),
            hide_notified: AtomicBool::new(false),
            pending_deep_link: Mutex::new(deep_link),
            update_status: Mutex::new(json!({ "state": "idle" })),
            language: Mutex::new(crate::settings::app_language().to_string()),
            e2e_offline: std::env::var("TEAMSYNC_E2E_OFFLINE").as_deref() == Ok("1"),
        }
    }
    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }
    pub fn set_quitting(&self) {
        self.quitting.store(true, Ordering::SeqCst);
    }
    pub fn language(&self) -> String {
        self.language.lock().clone()
    }
}
