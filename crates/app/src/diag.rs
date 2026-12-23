//! Opt-in diagnostics log (port of diagnostics.js): enabled with `DIAG=1` or
//! `"diagnosticLog": true` in settings.json. Writes app/environment details
//! and whatever the UI captures to `<profile>/diagnostics/diag-<time>.log`.

use parking_lot::Mutex;
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;

static LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn enabled() -> bool {
    LOG.lock().is_some()
}

fn append(text: &str) {
    if let Some(p) = LOG.lock().as_ref() {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{text}");
        }
    }
}

fn section(title: &str) {
    append(&format!("\n{}\n  {title}\n{}", "=".repeat(78), "=".repeat(78)));
}

pub fn init(hw_accel: bool, browser_args: &str) {
    let on = std::env::var("DIAG").as_deref() == Ok("1") || crate::settings::diagnostic_log();
    if !on {
        return;
    }
    let dir = crate::paths::get().user_data.join("diagnostics");
    let _ = std::fs::create_dir_all(&dir);
    let stamp = crate::identity::iso8601(std::time::SystemTime::now()).replace([':', '.'], "-");
    let path = dir.join(format!("diag-{stamp}.log"));
    *LOG.lock() = Some(path.clone());
    eprintln!("[DIAG] log: {}", path.display());
    append("Kankord TEŞHİS GÜNLÜĞÜ");
    section("APP");
    append(&format!("  version: {}", env!("CARGO_PKG_VERSION")));
    append(&format!("  exe: {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
    append(&format!("  profile: {}", crate::paths::get().user_data.display()));
    append(&format!("  second instance: {}", crate::paths::get().second_instance));
    append(&format!("  hardware acceleration: {hw_accel}"));
    append(&format!("  webview args: {browser_args}"));
    section("SETTINGS");
    append(&format!("  {}", Value::Object(crate::settings::read())));
}

pub fn capture(info: &Value) {
    if !enabled() {
        return;
    }
    section(&format!("UI CAPTURE @ {}", crate::identity::iso8601(std::time::SystemTime::now())));
    append(&serde_json::to_string_pretty(info).unwrap_or_default());
}
