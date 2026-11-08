//! `settings.json` in the base profile (hardware acceleration, DNS provider,
//! window theme, app language, diagnostics flag). Same file and keys as the
//! Electron build.

use crate::paths;
use serde_json::{Map, Value};
use std::fs;

pub fn read() -> Map<String, Value> {
    fs::read_to_string(paths::get().base_file("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn write(map: &Map<String, Value>) -> bool {
    let text = serde_json::to_string_pretty(&Value::Object(map.clone())).unwrap_or_else(|_| "{}".into());
    fs::write(paths::get().base_file("settings.json"), text).is_ok()
}

pub fn update(f: impl FnOnce(&mut Map<String, Value>)) -> bool {
    let mut m = read();
    f(&mut m);
    write(&m)
}

pub fn hardware_acceleration() -> bool {
    read().get("hardwareAcceleration").and_then(|v| v.as_bool()) != Some(false)
}

pub fn diagnostic_log() -> bool {
    read().get("diagnosticLog").and_then(|v| v.as_bool()) == Some(true)
}

pub const DNS_PROVIDERS: &[(&str, &[&str])] = &[
    ("cloudflare", &["https://1.1.1.1/dns-query", "https://1.0.0.1/dns-query"]),
    ("quad9", &["https://9.9.9.9/dns-query", "https://149.112.112.112/dns-query"]),
    ("google", &["https://8.8.8.8/dns-query", "https://8.8.4.4/dns-query"]),
    ("system", &[]),
];
pub const DEFAULT_DNS_PROVIDER: &str = "cloudflare";

pub fn dns_provider() -> String {
    let v = read().get("dnsProvider").and_then(|v| v.as_str()).map(str::to_string);
    match v {
        Some(p) if DNS_PROVIDERS.iter().any(|(k, _)| *k == p) => p,
        _ => DEFAULT_DNS_PROVIDER.to_string(),
    }
}

pub fn dns_servers(provider: &str) -> &'static [&'static str] {
    DNS_PROVIDERS.iter().find(|(k, _)| *k == provider).map(|(_, v)| *v).unwrap_or(&[])
}

/// Window background per personal theme (matches `--bg-dark` in style.css).
pub fn theme_bg(theme: &str) -> Option<&'static str> {
    match theme {
        "aurora" => Some("#0f172a"),
        "black" => Some("#0a0a0c"),
        "navy" => Some("#081426"),
        "white" => Some("#f3f6fb"),
        "violet" => Some("#f6f4fc"),
        _ => None,
    }
}

pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn window_bg() -> String {
    let s = read();
    let theme = s.get("theme").and_then(|v| v.as_str()).unwrap_or("");
    if theme == "custom" {
        if let Some(c) = s.get("customBg").and_then(|v| v.as_str()).filter(|c| is_hex_color(c)) {
            return c.to_string();
        }
    }
    theme_bg(theme).unwrap_or("#1e1f22").to_string()
}

pub fn parse_hex(c: &str) -> (u8, u8, u8) {
    if !is_hex_color(c) {
        return (0x1e, 0x1f, 0x22);
    }
    let p = |i: usize| u8::from_str_radix(&c[i..i + 2], 16).unwrap_or(0);
    (p(1), p(3), p(5))
}

pub fn app_language() -> &'static str {
    if read().get("appLanguage").and_then(|v| v.as_str()) == Some("tr") {
        "tr"
    } else {
        "en"
    }
}
