//! `settings.json` in the base profile (hardware acceleration, DNS provider,
//! window theme, app language, diagnostics flag). Same file and keys as the
//! Electron build.

use crate::{paths, store};
use serde_json::{Map, Value};

const FILE: &str = "settings.json";

pub fn read() -> Map<String, Value> {
    read_in(&paths::get().base)
}

fn read_in(base: &std::path::Path) -> Map<String, Value> {
    store::load_json(&base.join(FILE), Value::is_object).good().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

pub fn update(f: impl FnOnce(&mut Map<String, Value>)) -> bool {
    let base = &paths::get().base;
    let file = base.join(FILE);
    store::exclusive(base, || {
        let mut map = match store::load_json(&file, Value::is_object) {
            store::Loaded::Good(v) => v.as_object().cloned().unwrap_or_default(),
            store::Loaded::Busy => return false,
            _ => Map::new(),
        };
        f(&mut map);
        let text = serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| "{}".into());
        store::save_json(&file, &text, Value::is_object).is_ok()
    })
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
        "aurora" => Some("#20162b"),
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

/// Usable before `paths::init` has finished.
pub fn is_turkish(base: &std::path::Path) -> bool {
    read_in(base).get("appLanguage").and_then(|v| v.as_str()) == Some("tr")
}

pub fn app_language() -> &'static str {
    if is_turkish(&paths::get().base) {
        "tr"
    } else {
        "en"
    }
}
