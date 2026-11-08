//! `cargo xtask i18n-audit [--json]` — port of tools/i18n/audit-locales.js
//! plus a key check for the Rust UI.
//!
//! 1. Catalog completeness: every catalog in resources/localization/catalogs
//!    must give a non-empty value for every structured key (the English base
//!    strings) and every legacy term (legacy-en.json). Locales listed in
//!    meta.json `supported` without a catalog are reported as missing.
//! 2. Key resolution: every literal `t("…")` / `tv("…")` key in crates/ui and
//!    every `data-i18n*` attribute in crates/ui and web/index.html must exist
//!    in English (base ∪ en catalog ∪ extra strings) — a missing key renders
//!    as the raw key in the UI.
//!
//! Exit code 2 when anything is incomplete (same as the old tool).

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn read_json(p: &Path) -> Result<Value> {
    let s = fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
    serde_json::from_str(&s).with_context(|| format!("parse {}", p.display()))
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

fn missing(required: &BTreeSet<String>, actual: &Value) -> Vec<String> {
    required
        .iter()
        .filter(|k| !actual.get(k.as_str()).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()))
        .cloned()
        .collect()
}

/// A key as it can appear in code: dotted identifiers only (no format
/// placeholders, no spaces).
fn plausible_key(k: &str) -> bool {
    !k.is_empty() && k.contains('.') && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Literal keys of `t("…")`, `tv("…")` and `data-i18n*="…"` in `src`.
fn scan_keys(src: &str, rust: bool, out: &mut BTreeMap<String, String>, origin: &str) {
    let b = src.as_bytes();
    if rust {
        for pat in ["t(\"", "tv(\""] {
            let mut from = 0;
            while let Some(i) = src[from..].find(pat).map(|i| i + from) {
                from = i + pat.len();
                // `get("…")`, `set("…")`, `split("…")`… are not translations.
                if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
                    continue;
                }
                if let Some(end) = src[from..].find('"') {
                    let k = &src[from..from + end];
                    if plausible_key(k) {
                        out.entry(k.to_string()).or_insert_with(|| origin.to_string());
                    }
                }
            }
        }
    }
    let mut from = 0;
    while let Some(i) = src[from..].find("data-i18n").map(|i| i + from) {
        from = i + "data-i18n".len();
        let rest = &src[from..];
        let name_end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(rest.len());
        let name = &rest[..name_end];
        if name == "-ignore" {
            continue;
        }
        let after = &rest[name_end..];
        let Some(v) = after.strip_prefix("=\"").or_else(|| after.strip_prefix("=\\\"")) else { continue };
        let end = v.find(['"', '\\']).unwrap_or(v.len());
        let k = &v[..end];
        if plausible_key(k) {
            out.entry(k.to_string()).or_insert_with(|| origin.to_string());
        }
    }
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

pub fn audit(root: &Path, args: &[String]) -> Result<()> {
    let as_json = args.iter().any(|a| a == "--json");
    let loc = root.join("resources/localization");
    let base = read_json(&loc.join("base-strings.json"))?;
    let extra = read_json(&loc.join("extra-strings.json"))?;
    let legacy_en = read_json(&loc.join("legacy-en.json"))?;
    let meta = read_json(&loc.join("meta.json"))?;
    let expected: Vec<String> = serde_json::from_value(meta["supported"].clone()).unwrap_or_default();

    let required_structured = keys(&base["en"]);
    let required_legacy = keys(&legacy_en);

    // ---- 1. catalogs
    let dir = loc.join("catalogs");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .with_context(|| format!("read {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut report: Vec<Value> = Vec::new();
    let mut en_catalog = Value::Object(Map::new());
    for f in &files {
        let cat = read_json(f)?;
        let locale = cat["locale"].as_str().map(str::to_string).unwrap_or_else(|| f.file_stem().unwrap().to_string_lossy().into_owned());
        if locale == "en" {
            en_catalog = cat["structured"].clone();
        }
        let sm = missing(&required_structured, &cat["structured"]);
        let lm = missing(&required_legacy, &cat["legacy"]);
        report.push(json!({
            "locale": locale,
            "status": cat["status"].as_str().unwrap_or("draft"),
            "structured": { "total": required_structured.len(), "translated": required_structured.len() - sm.len(), "missing": sm },
            "legacy": { "total": required_legacy.len(), "translated": required_legacy.len() - lm.len(), "missing": lm },
            "complete": sm.is_empty() && lm.is_empty(),
        }));
    }
    for l in &expected {
        if !report.iter().any(|r| r["locale"] == l.as_str()) {
            report.push(json!({
                "locale": l, "status": "missing-catalog",
                "structured": { "total": required_structured.len(), "translated": 0, "missing": required_structured },
                "legacy": { "total": required_legacy.len(), "translated": 0, "missing": required_legacy },
                "complete": false,
            }));
        }
    }

    // ---- 2. keys used by the UI
    let mut known = required_structured.clone();
    known.extend(keys(&en_catalog));
    known.extend(keys(&extra["en"]));
    let mut used: BTreeMap<String, String> = BTreeMap::new();
    let mut srcs = Vec::new();
    rust_files(&root.join("crates/ui/src"), &mut srcs);
    srcs.sort();
    for p in &srcs {
        let s = fs::read_to_string(p)?;
        let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        scan_keys(&s, true, &mut used, &rel);
    }
    for page in ["index.html", "tray-menu.html", "notification.html", "cursor-overlay.html"] {
        let p = root.join("web").join(page);
        if let Ok(s) = fs::read_to_string(&p) {
            scan_keys(&s, false, &mut used, &format!("web/{page}"));
        }
    }
    let unknown: BTreeMap<&String, &String> = used.iter().filter(|(k, _)| !known.contains(*k)).collect();

    let complete = report.iter().all(|r| r["complete"] == true) && unknown.is_empty();
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "required": { "structured": required_structured.len(), "legacy": required_legacy.len() },
                "locales": report,
                "usedKeys": used.len(),
                "unknownKeys": unknown,
            }))?
        );
    } else {
        println!("required: {} structured keys, {} legacy terms", required_structured.len(), required_legacy.len());
        for r in &report {
            let (s, l) = (&r["structured"], &r["legacy"]);
            println!(
                "  {:<6} {:<16} structured {:>4}/{:<4} legacy {:>4}/{:<4} {}",
                r["locale"].as_str().unwrap_or("?"),
                r["status"].as_str().unwrap_or("?"),
                s["translated"],
                s["total"],
                l["translated"],
                l["total"],
                if r["complete"] == true { "ok" } else { "INCOMPLETE" }
            );
            for k in s["missing"].as_array().into_iter().flatten().chain(l["missing"].as_array().into_iter().flatten()).take(8) {
                println!("           missing: {}", k.as_str().unwrap_or("?"));
            }
        }
        println!("ui keys: {} used, {} unknown", used.len(), unknown.len());
        for (k, origin) in &unknown {
            println!("  unknown key `{k}` ({origin})");
        }
    }
    if !complete {
        std::process::exit(2);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_rust_and_html_keys() {
        let mut out = BTreeMap::new();
        let src = r##"let a = t("menu.add"); js::get("x.y"); tv("srv.n", &[]); format!(r#"<b data-i18n-title="a.b">{}</b><i data-i18n="{}"></i>"#);"##;
        scan_keys(src, true, &mut out, "f");
        assert_eq!(out.keys().cloned().collect::<Vec<_>>(), vec!["a.b", "menu.add", "srv.n"]);
    }
}
