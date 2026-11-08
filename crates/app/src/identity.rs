//! Device identity and device accounts.
//!
//! On first start a 256-bit random secret is created and stored encrypted
//! (`device-identity.bin`, hidden). The raw secret never leaves this process:
//! the UI only receives the one-way derived Supabase credentials.

use crate::{paths, secure};
use serde_json::{json, Map, Value};
use std::sync::Mutex;
use teamsync_core::account::{self, Credentials, IMPORTED_SLOT_BASE};

static SECRET: Mutex<Option<String>> = Mutex::new(None);

fn identity_file() -> std::path::PathBuf {
    paths::get().base_file("device-identity.bin")
}

pub fn device_secret() -> String {
    let mut guard = SECRET.lock().unwrap();
    if let Some(s) = guard.as_ref() {
        return s.clone();
    }
    let p = paths::get();
    let file = identity_file();
    if file.exists() {
        if let Some(s) = secure::read_secret_file(&file, &p.base) {
            let s = s.trim().to_string();
            if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
                *guard = Some(s.clone());
                return s;
            }
        }
        eprintln!("device identity could not be decrypted, a new one is created");
    }
    let secret = hex::encode(secure::random_bytes::<32>());
    if let Err(e) = secure::write_secret_file(&file, &secret, true) {
        eprintln!("could not store device identity: {e}");
    }
    *guard = Some(secret.clone());
    secret
}

pub fn device_id() -> String {
    account::derive_device_id(&device_secret())
}

fn imported_file() -> std::path::PathBuf {
    paths::get().base_file("imported-accounts.bin")
}

fn load_imported() -> Map<String, Value> {
    let file = imported_file();
    if !file.exists() {
        return Map::new();
    }
    secure::read_secret_file(&file, &paths::get().base)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn save_imported(map: &Map<String, Value>) -> std::io::Result<()> {
    secure::write_secret_file(&imported_file(), &Value::Object(map.clone()).to_string(), false)
}

fn normalize_slot(slot: Option<i64>) -> u32 {
    match slot {
        Some(s) if s > 0 && s < u32::MAX as i64 => s as u32,
        _ => 0,
    }
}

pub fn credentials(slot: Option<i64>) -> Option<Credentials> {
    let s = normalize_slot(slot);
    if s >= IMPORTED_SLOT_BASE {
        let code = load_imported().get(&s.to_string())?.as_str()?.to_string();
        let parsed = account::parse_account_code(&code)?;
        let mut c = account::credentials_for(&parsed.device_id, parsed.slot, &parsed.password);
        c.slot = s;
        c.imported = true;
        return Some(c);
    }
    Some(account::local_credentials(&device_secret(), s))
}

pub fn account_code(slot: Option<i64>) -> Option<String> {
    let s = normalize_slot(slot);
    if s >= IMPORTED_SLOT_BASE {
        let code = load_imported().get(&s.to_string())?.as_str()?.to_string();
        return account::parse_account_code(&code).map(|p| p.code);
    }
    account::format_account_code(&account::local_credentials(&device_secret(), s))
}

pub fn import_account_code(code: &str) -> Value {
    let Some(parsed) = account::parse_account_code(code) else {
        return json!({ "ok": false, "error": "invalid" });
    };
    if parsed.device_id == device_id() {
        return json!({ "ok": true, "slot": parsed.slot, "local": true });
    }
    let mut map = load_imported();
    if let Some((k, _)) = map.iter().find(|(_, v)| v.as_str() == Some(parsed.code.as_str())) {
        return json!({ "ok": true, "slot": k.parse::<u32>().unwrap_or(IMPORTED_SLOT_BASE), "local": false });
    }
    let mut slot = IMPORTED_SLOT_BASE;
    while map.contains_key(&slot.to_string()) {
        slot += 1;
    }
    map.insert(slot.to_string(), Value::String(parsed.code));
    if save_imported(&map).is_err() {
        return json!({ "ok": false, "error": "storage" });
    }
    json!({ "ok": true, "slot": slot, "local": false })
}

pub fn forget_imported(slot: i64) -> bool {
    if slot < IMPORTED_SLOT_BASE as i64 {
        return false;
    }
    let mut map = load_imported();
    if map.remove(&slot.to_string()).is_none() {
        return false;
    }
    save_imported(&map).is_ok()
}

pub fn device_info(app_version: &str) -> Value {
    use sysinfo::System;
    let id = device_id();
    let mut sys = System::new().ok();
    if let Some(s) = sys.as_mut() {
        s.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        s.refresh_memory();
    }
    let cpus = sys.as_ref().map(|s| s.cpus()).unwrap_or(&[]);
    let first_seen = std::fs::metadata(identity_file())
        .ok()
        .and_then(|m| m.created().or_else(|_| m.modified()).ok())
        .map(iso8601);
    json!({
        "deviceId": id,
        "deviceName": System::host_name().unwrap_or_default(),
        "osName": System::long_os_version().or_else(|_| System::name()).unwrap_or_else(|_| "Windows".into()),
        "osRelease": System::kernel_version().unwrap_or_default(),
        "arch": std::env::consts::ARCH,
        "cpu": cpus.first().map(|c| c.brand().split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default(),
        "cpuCores": cpus.len(),
        "ramGb": ((sys.as_ref().map(|s| s.total_memory()).unwrap_or(0) as f64 / 1024f64.powi(3)) * 10.0).round() / 10.0,
        "appVersion": app_version,
        "runtime": "rust",
        "firstSeen": first_seen,
    })
}

/// RFC 3339 UTC timestamp without pulling in a date crate.
pub fn iso8601(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let ms = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_millis()).unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}
