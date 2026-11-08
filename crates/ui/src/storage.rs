//! `localStorage` access (same keys as the old client, so a profile's
//! settings carry over when its WebView2 data folder is migrated).

use serde::de::DeserializeOwned;
use serde::Serialize;

fn ls() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn get(key: &str) -> Option<String> {
    ls()?.get_item(key).ok().flatten()
}

pub fn get_or(key: &str, default: &str) -> String {
    get(key).unwrap_or_else(|| default.to_string())
}

pub fn set(key: &str, val: &str) {
    if let Some(s) = ls() {
        let _ = s.set_item(key, val);
    }
}

pub fn remove(key: &str) {
    if let Some(s) = ls() {
        let _ = s.remove_item(key);
    }
}

pub fn get_json<T: DeserializeOwned>(key: &str) -> Option<T> {
    serde_json::from_str(&get(key)?).ok()
}

pub fn get_value(key: &str) -> serde_json::Value {
    get(key)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::Value::Null)
}

pub fn set_json<T: Serialize + ?Sized>(key: &str, v: &T) {
    if let Ok(s) = serde_json::to_string(v) {
        set(key, &s);
    }
}

pub fn keys() -> Vec<String> {
    let Some(s) = ls() else { return Vec::new() };
    let n = s.length().unwrap_or(0);
    (0..n).filter_map(|i| s.key(i).ok().flatten()).collect()
}

pub fn get_bool(key: &str, default: bool) -> bool {
    match get(key).as_deref() {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") => false,
        _ => default,
    }
}

/// `setItem` that reports quota failures (callers prune and retry).
pub fn try_set(key: &str, val: &str) -> bool {
    ls().is_some_and(|s| s.set_item(key, val).is_ok())
}
