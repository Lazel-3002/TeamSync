//! Start-up pieces of the old renderer DOMContentLoaded handler
//! (renderer.js L3015-3215): version label, the rail update button, the
//! hardware-acceleration body class, the download-finished toast, the
//! update-log window and the discovery hint.

use crate::i18n::t;
use crate::{bridge, dom, toast};
use serde_json::Value;
use std::cell::RefCell;

thread_local! {
    static UPDATE: RefCell<(Value, i32)> = RefCell::new((serde_json::json!({ "state": "idle" }), 0));
}

const RING_LEN: f64 = 2.0 * std::f64::consts::PI * 13.0;

fn icon(name: &str) -> &'static str {
    match name {
        "download" => r#"<path d="M12 4v11"/><polyline points="7 10 12 15 17 10"/><path d="M5 20h14"/>"#,
        "install" => r#"<path d="M12 20V9"/><polyline points="7 13 12 8 17 13"/><path d="M5 4h14"/>"#,
        "check" => r#"<polyline points="5 12.5 10 17.5 19 7"/>"#,
        "alert" => r#"<circle cx="12" cy="12" r="9"/><line x1="12" y1="7.5" x2="12" y2="12.5"/><line x1="12" y1="16.2" x2="12.01" y2="16.2"/>"#,
        _ => r#"<path d="M21 12a9 9 0 0 1-15.36 6.36L3 16"/><path d="M3 12a9 9 0 0 1 15.36-6.36L21 8"/><polyline points="21 3 21 8 16 8"/><polyline points="3 21 3 16 8 16"/>"#,
    }
}

/// The rail update button: an icon plus a short label; the long text is the
/// tooltip. A progress ring turns while downloading.
fn render_update_btn() {
    let Some(btn) = dom::by_id("update-btn") else { return };
    let st = UPDATE.with(|u| u.borrow().0.clone());
    let s = st["state"].as_str().unwrap_or("idle").to_string();
    if s == "dev" {
        dom::add_class(&btn, "hidden");
        return;
    }
    dom::remove_class(&btn, "hidden");
    let _ = btn.toggle_attribute_with_force("disabled", s == "checking" || s == "downloading");
    for c in ["rail-btn", "rail-app", "rail-update"] {
        dom::add_class(&btn, c);
    }
    dom::toggle_class(&btn, "update-ready", s == "downloaded");
    dom::set_attr(&btn, "data-state", &s);
    let ver = st["version"].as_str().map(|v| format!(" v{v}")).unwrap_or_default();
    let pct = st["percent"].as_f64().unwrap_or(0.0).clamp(0.0, 100.0).round();
    let (ic, label, tip) = match s.as_str() {
        "checking" => ("refresh", "Bakılıyor".to_string(), "Yeni sürüm denetleniyor".to_string()),
        "downloading" => ("download", format!("%{pct}"), format!("Yeni sürüm indiriliyor{ver} (%{pct})")),
        "downloaded" => ("install", "Yükle".into(), format!("Yeni sürüm hazır{ver} — tıkla, kurup yeniden başlatsın")),
        "none" => ("check", "Güncel".into(), "En güncel sürümü kullanıyorsun".into()),
        "error" => ("alert", "Tekrar".into(), "Güncelleme denetlenemedi — tekrar denemek için tıkla".into()),
        _ => ("refresh", "Güncelle".into(), "Güncellemeleri denetle".into()),
    };
    let ring = if s == "downloading" {
        format!(
            r#"<svg class="rail-update-ring" viewBox="0 0 32 32" aria-hidden="true"><circle cx="16" cy="16" r="13" class="ring-bg"/><circle cx="16" cy="16" r="13" class="ring-fg" stroke-dasharray="{:.2}" stroke-dashoffset="{:.2}"/></svg>"#,
            RING_LEN,
            RING_LEN * (1.0 - pct / 100.0)
        )
    } else {
        String::new()
    };
    btn.set_inner_html(&format!(
        r#"<span class="rail-icon">{ring}<svg class="rail-update-glyph" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{}</svg>{}</span><span class="rail-label">{label}</span>"#,
        icon(ic),
        if s == "downloaded" { r#"<span class="rail-update-dot"></span>"# } else { "" }
    ));
    btn.set_title(&tip);
    dom::set_attr(&btn, "aria-label", &tip);
    // "Up to date" shows for a few seconds, then the normal label returns.
    let old = UPDATE.with(|u| std::mem::replace(&mut u.borrow_mut().1, 0));
    dom::clear_timeout(old);
    if s == "none" {
        let t = dom::set_timeout(4000, || {
            UPDATE.with(|u| u.borrow_mut().0 = serde_json::json!({ "state": "idle" }));
            render_update_btn();
        });
        UPDATE.with(|u| u.borrow_mut().1 = t);
    }
}

fn apply_status(v: Value) {
    if v["state"].is_string() {
        UPDATE.with(|u| u.borrow_mut().0 = v);
        render_update_btn();
    }
}

fn init_update_button() {
    if dom::by_id("update-btn").is_none() {
        return;
    }
    bridge::listen("update-status", |v| {
        if let Some(v) = crate::js::from_js::<Value>(v) {
            apply_status(v);
        }
    });
    dom::spawn(async { apply_status(bridge::update_get_status().await) });
    dom::on_click("update-btn", |_| {
        let s = UPDATE.with(|u| u.borrow().0["state"].as_str().unwrap_or("idle").to_string());
        match s.as_str() {
            "downloaded" => bridge::update_install(),
            "checking" | "downloading" => {}
            _ => dom::spawn(async { apply_status(bridge::update_check().await) }),
        }
    });
    render_update_btn();
}

/// Download finished: a toast that shows the file in its folder on click.
fn on_download_done(v: Value) {
    if !v["ok"].as_bool().unwrap_or(false) {
        toast::danger(&t("toast.downloadFailed"));
        return;
    }
    let Some(container) = dom::by_id("toast-container") else { return };
    let path = v["path"].as_str().unwrap_or("").to_string();
    let el = dom::create_with("div", "toast toast-ok toast-download", "");
    let _ = el.append_child(&dom::create_with("span", "", "İndirildi"));
    let name = dom::create_with("span", "toast-file", "");
    dom::set_text(&name, v["name"].as_str().unwrap_or(""));
    let _ = el.append_child(&name);
    let _ = el.append_child(&dom::create_with("span", "toast-hint", "Klasörde göster"));
    el.set_title(&path);
    dom::on_el(&el, "click", move |_| bridge::show_in_folder(&path));
    let _ = container.append_child(&el);
    let e2 = el.clone();
    dom::set_timeout(10, move || dom::add_class(&e2, "show"));
    dom::set_timeout(6000, move || {
        dom::remove_class(&el, "show");
        let e3 = el.clone();
        dom::set_timeout(300, move || e3.remove());
    });
}

pub fn init() {
    dom::spawn(async {
        let v = bridge::get_app_version().await;
        if !v.is_empty() {
            dom::set_text_id("app-version", &format!("v{v}"));
        }
    });
    init_update_button();
    // Without GPU acceleration backdrop-filter does nothing: glass buttons
    // fall back to an opaque neutral background (style.css).
    dom::spawn(async {
        let on = bridge::get_effective_hardware_acceleration().await;
        dom::toggle_class(&dom::body(), "no-hw-accel", !on);
    });
    bridge::listen("download-done", |v| {
        if let Some(v) = crate::js::from_js::<Value>(v) {
            on_download_done(v);
        }
    });
    dom::on_click("btn-show-updates", |_| dom::class_id("update-log-modal", "hidden", false));
    dom::on_click("update-log-close", |_| dom::class_id("update-log-modal", "hidden", true));
    dom::spawn(async {
        // The real address is never shown (privacy); only the discovery hint.
        if bridge::get_local_ips().await.as_array().is_some_and(|a| !a.is_empty()) {
            dom::set_html_id("my-ip", &format!("🌐 {}", dom::esc(&t("network.discoveryHint"))));
        }
    });
}
