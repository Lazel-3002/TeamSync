//! Shared shell UI helpers (port of js/ts-ui.js): avatars with frames and
//! status dots, elapsed-time tickers, game art, one-at-a-time popovers.

use crate::i18n::t;
use crate::{dom, toast};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlImageElement};

pub const FRAMES: &[&str] = &["none", "neon", "gold", "rainbow", "flame", "frost"];
const STATUSES: &[&str] = &["online", "idle", "dnd", "offline", "invisible"];
pub const GAMEPAD_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="6" y1="11" x2="10" y2="11"></line><line x1="8" y1="9" x2="8" y2="13"></line><line x1="15" y1="12" x2="15.01" y2="12"></line><line x1="18" y1="10" x2="18.01" y2="10"></line><path d="M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z"></path></svg>"#;

pub fn esc(s: &str) -> String {
    dom::esc(s)
}

/// Same hash as the JS (`(h*31 + code) | 0` over UTF-16 units).
pub fn color_from_string(v: &str) -> String {
    let text = if v.is_empty() { "?" } else { v };
    let mut h: i32 = 0;
    for u in text.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    format!("hsl({} 55% 45%)", (h as i64).abs() % 360)
}

#[derive(Default)]
pub struct Avatar<'a> {
    pub size: u32,
    pub name: &'a str,
    pub src: Option<&'a str>,
    pub anim: Option<&'a str>,
    pub animate: bool,
    pub frame: &'a str,
    pub status: Option<&'a str>,
    pub color: Option<&'a str>,
    pub seed: Option<&'a str>,
    pub cls: &'a str,
}

fn safe_img(src: Option<&str>) -> String {
    src.map(crate::util::safe_avatar_url).unwrap_or_default()
}

pub fn avatar_html(o: &Avatar) -> String {
    let size = if o.size == 0 { 32 } else { o.size };
    let name = if o.name.is_empty() { "?" } else { o.name };
    let src = safe_img(o.src);
    let anim = if o.animate { safe_img(o.anim) } else { String::new() };
    let frame = if FRAMES.contains(&o.frame) { o.frame } else { "none" };
    let valid_color = o.color.filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()));
    let bg = valid_color.map(str::to_string).unwrap_or_else(|| color_from_string(o.seed.unwrap_or(name)));
    let shown = if !anim.is_empty() { &anim } else { &src };
    let inner = if !shown.is_empty() {
        format!(r#"<img class="ts-av-img" src="{}" alt="" draggable="false" loading="lazy" />"#, esc(shown))
    } else {
        let initial = name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        format!(r#"<span class="ts-av-initial" style="background:{bg}">{}</span>"#, esc(&initial))
    };
    let dot = o.status.filter(|s| STATUSES.contains(s)).map(|s| format!(r#"<i class="ts-dot s-{s}" aria-hidden="true"></i>"#)).unwrap_or_default();
    let mut cls = vec!["ts-av".to_string()];
    if frame != "none" {
        cls.push(format!("ts-frame ts-frame-{frame}"));
    }
    if !o.cls.is_empty() {
        cls.push(o.cls.to_string());
    }
    // P2P profil resmi henüz bu cihazda değilse baş harf gösterilir; baytlar
    // gelince profile_media [data-tsm] işaretli avatarı yerinde günceller.
    let pending = if shown.is_empty() { o.src.and_then(crate::profile_media::parse) } else { None };
    let mark = pending.map(|r| format!(r#" data-tsm="{}""#, r.hash)).unwrap_or_default();
    format!(r#"<span class="{}" style="--av:{size}px"{mark}>{inner}{dot}</span>"#, cls.join(" "))
}

pub fn status_label(status: &str) -> String {
    let s = if status == "invisible" {
        "invisible"
    } else if STATUSES.contains(&status) {
        status
    } else {
        "offline"
    };
    t(&format!("status.{s}"))
}

pub fn format_elapsed(ms: f64) -> String {
    let total = (ms / 1000.0).floor().max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn since_html(since: f64, cls: &str) -> String {
    if since <= 0.0 {
        return String::new();
    }
    format!(r#"<span class="ts-since {cls}" data-ts-since="{}">{}</span>"#, since as i64, format_elapsed(dom::now() - since))
}

fn tick() {
    if dom::document().hidden() {
        return;
    }
    let now = dom::now();
    for el in dom::qsa("[data-ts-since]") {
        let Some(since) = dom::data(&el, "tsSince").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0) else { continue };
        let txt = format_elapsed(now - since);
        if dom::text_of(&el) != txt {
            dom::set_text(&el, &txt);
        }
    }
}

pub fn steam_art(app_id: i64, header: bool) -> String {
    if app_id <= 0 || app_id > 99_999_999 {
        return String::new();
    }
    if header {
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/header.jpg")
    } else {
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_600x900.jpg")
    }
}

/// Game art with a header-image fallback and a gamepad icon last
/// (handled by the delegated `error` listener, no inline handlers).
pub fn game_art_html(sid: i64, icon: Option<&str>, size: u32) -> String {
    let first = steam_art(sid, false);
    let second = steam_art(sid, true);
    let local = icon.filter(|i| i.starts_with("data:image/png;base64,")).unwrap_or("");
    let fallback = format!(r#"<span class="ts-game-fallback">{GAMEPAD_SVG}</span>"#);
    if first.is_empty() && local.is_empty() {
        return format!(r#"<span class="ts-game-art" style="--gs:{size}px">{fallback}</span>"#);
    }
    let src = if first.is_empty() { local } else { &first };
    format!(
        r#"<span class="ts-game-art" style="--gs:{size}px"><img src="{}" alt="" loading="lazy" referrerpolicy="no-referrer" data-art-fallback="{}" /></span>"#,
        esc(src),
        esc(&second)
    )
}

fn on_art_error(e: web_sys::Event) {
    let Some(img) = e.target().and_then(|t| t.dyn_into::<HtmlImageElement>().ok()) else { return };
    let Some(next) = dom::attr(&img, "data-art-fallback") else { return };
    if !next.is_empty() && dom::attr(&img, "data-f").is_none() {
        dom::set_attr(&img, "data-f", "1");
        img.set_src(&next);
        return;
    }
    let span = dom::create_with("span", "ts-game-fallback", GAMEPAD_SVG);
    let _ = img.replace_with_with_node_1(&span);
}

// ---------------------------------------------------------------- icons

/// Ortak ikon seti (Lucide/Feather tarzı, 24x24): `ICONS` (js/ts-ui.js).
const ICONS: &[(&str, &str)] = &[
    ("phone", r#"<path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7A2 2 0 0 1 22 16.92z"/>"#),
    ("phoneOff", r#"<path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7 2 2 0 0 1 1.72 2v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.42 19.42 0 0 1-3.33-2.67m-2.67-3.34a19.79 19.79 0 0 1-3.07-8.63A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91"/><line x1="23" y1="1" x2="1" y2="23"/>"#),
    ("video", r#"<polygon points="23 7 16 12 23 17 23 7"/><rect x="1" y="5" width="15" height="14" rx="2" ry="2"/>"#),
    ("search", r#"<circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>"#),
    ("edit", r#"<path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z"/>"#),
    ("pencil", r#"<path d="M17 3a2.828 2.828 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5L17 3z"/>"#),
    ("users", r#"<path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M23 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>"#),
    ("user", r#"<path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>"#),
    ("userPlus", r#"<path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="8.5" cy="7" r="4"/><line x1="20" y1="8" x2="20" y2="14"/><line x1="23" y1="11" x2="17" y2="11"/>"#),
    ("userMinus", r#"<path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="8.5" cy="7" r="4"/><line x1="23" y1="11" x2="17" y2="11"/>"#),
    ("gear", r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#),
    ("lock", r#"<rect x="3" y="11" width="18" height="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#),
    ("unlock", r#"<rect x="3" y="11" width="18" height="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 9.9-1"/>"#),
    ("crown", r#"<path d="M2 18h20"/><path d="M3 18 2 7l5.5 4L12 4l4.5 7L22 7l-1 11"/>"#),
    ("volume", r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14M15.54 8.46a5 5 0 0 1 0 7.07"/>"#),
    ("volumeMute", r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><line x1="23" y1="9" x2="17" y2="15"/><line x1="17" y1="9" x2="23" y2="15"/>"#),
    ("mic", r#"<path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="23"/><line x1="8" y1="23" x2="16" y2="23"/>"#),
    ("micOff", r#"<line x1="1" y1="1" x2="23" y2="23"/><path d="M9 9v3a3 3 0 0 0 5.12 2.12M15 9.34V4a3 3 0 0 0-5.94-.6"/><path d="M17 16.95A7 7 0 0 1 5 12v-2m14 0v2a7 7 0 0 1-.11 1.23"/><line x1="12" y1="19" x2="12" y2="23"/><line x1="8" y1="23" x2="16" y2="23"/>"#),
    ("headphones", r#"<path d="M3 18v-6a9 9 0 0 1 18 0v6"/><path d="M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3zM3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3z"/>"#),
    ("monitor", r#"<rect x="2" y="3" width="20" height="14" rx="2" ry="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/>"#),
    ("x", r#"<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>"#),
    ("check", r#"<polyline points="20 6 9 17 4 12"/>"#),
    ("chevronDown", r#"<polyline points="6 9 12 15 18 9"/>"#),
    ("chevronUp", r#"<polyline points="18 15 12 9 6 15"/>"#),
    ("chevronRight", r#"<polyline points="9 18 15 12 9 6"/>"#),
    ("chevronLeft", r#"<polyline points="15 18 9 12 15 6"/>"#),
    ("plus", r#"<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>"#),
    ("minus", r#"<line x1="5" y1="12" x2="19" y2="12"/>"#),
    ("clock", r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#),
    ("trash", r#"<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#),
    ("eye", r#"<path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/>"#),
    ("eyeOff", r#"<path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19m-6.72-1.07a3 3 0 1 1-4.24-4.24"/><line x1="1" y1="1" x2="23" y2="23"/>"#),
    ("keyboard", r#"<rect x="2" y="4" width="20" height="16" rx="2" ry="2"/><path d="M6 8h.01M10 8h.01M14 8h.01M18 8h.01M6 12h.01M10 12h.01M14 12h.01M18 12h.01M7 16h10"/>"#),
    ("gamepad", r#"<line x1="6" y1="11" x2="10" y2="11"/><line x1="8" y1="9" x2="8" y2="13"/><line x1="15" y1="12" x2="15.01" y2="12"/><line x1="18" y1="10" x2="18.01" y2="10"/><path d="M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z"/>"#),
    ("shield", r#"<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>"#),
    ("ban", r#"<circle cx="12" cy="12" r="10"/><line x1="4.93" y1="4.93" x2="19.07" y2="19.07"/>"#),
    ("bell", r#"<path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/>"#),
    ("bellOff", r#"<path d="M13.73 21a2 2 0 0 1-3.46 0"/><path d="M18.63 13A17.89 17.89 0 0 1 18 8"/><path d="M6.26 6.26A5.86 5.86 0 0 0 6 8c0 7-3 9-3 9h14"/><path d="M18 8a6 6 0 0 0-9.33-5"/><line x1="1" y1="1" x2="23" y2="23"/>"#),
    ("pin", r#"<line x1="12" y1="17" x2="12" y2="22"/><path d="M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24z"/>"#),
    ("link", r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#),
    ("copy", r#"<rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#),
    ("globe", r#"<circle cx="12" cy="12" r="10"/><line x1="2" y1="12" x2="22" y2="12"/><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"/>"#),
    ("music", r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#),
    ("image", r#"<rect x="3" y="3" width="18" height="18" rx="2" ry="2"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/>"#),
    ("smile", r#"<circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" y1="9" x2="9.01" y2="9"/><line x1="15" y1="9" x2="15.01" y2="9"/>"#),
    ("star", r#"<polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#),
    ("starFilled", r#"<polygon fill="currentColor" points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#),
    ("alert", r#"<path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>"#),
    ("info", r#"<circle cx="12" cy="12" r="10"/><line x1="12" y1="16" x2="12" y2="12"/><line x1="12" y1="8" x2="12.01" y2="8"/>"#),
    ("refresh", r#"<polyline points="23 4 23 10 17 10"/><polyline points="1 20 1 14 7 14"/><path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15"/>"#),
    ("send", r#"<line x1="22" y1="2" x2="11" y2="13"/><polygon points="22 2 15 22 11 13 2 9 22 2"/>"#),
    ("more", r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#),
    ("hash", r#"<line x1="4" y1="9" x2="20" y2="9"/><line x1="4" y1="15" x2="20" y2="15"/><line x1="10" y1="3" x2="8" y2="21"/><line x1="16" y1="3" x2="14" y2="21"/>"#),
    ("messageCircle", r#"<path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/>"#),
    ("logOut", r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/>"#),
    ("server", r#"<rect x="2" y="2" width="20" height="8" rx="2" ry="2"/><rect x="2" y="14" width="20" height="8" rx="2" ry="2"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/>"#),
    ("sliders", r#"<line x1="21" y1="4" x2="14" y2="4"/><line x1="10" y1="4" x2="3" y2="4"/><line x1="21" y1="12" x2="12" y2="12"/><line x1="8" y1="12" x2="3" y2="12"/><line x1="21" y1="20" x2="16" y2="20"/><line x1="12" y1="20" x2="3" y2="20"/><line x1="14" y1="2" x2="14" y2="6"/><line x1="8" y1="10" x2="8" y2="14"/><line x1="16" y1="18" x2="16" y2="22"/>"#),
    ("devices", r#"<path d="M18 8V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h8"/><path d="M10 15v4"/><path d="M7 19h5"/><rect x="16" y="11" width="6" height="10" rx="2"/>"#),
    ("screenShare", r#"<path d="M13 3H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-3"/><path d="M8 21h8"/><path d="M12 17v4"/><path d="m17 8 5-5"/><path d="M17 3h5v5"/>"#),
    ("wifi", r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#),
    ("languages", r#"<path d="m5 8 6 6"/><path d="m4 14 6-6 2-3"/><path d="M2 5h12"/><path d="M7 2h1"/><path d="m22 22-5-10-5 10"/><path d="M14 18h6"/>"#),
    ("play", r#"<polygon points="6 4 20 12 6 20 6 4"/>"#),
    ("stop", r#"<rect x="5" y="5" width="14" height="14" rx="2" ry="2"/>"#),
    ("upload", r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/>"#),
    ("power", r#"<path d="M12 3v9"/><path d="M6 5.8a9 9 0 1 0 12 0"/>"#),
    ("trophy", r#"<path d="M6 9H4.5a2.5 2.5 0 0 1 0-5H6"/><path d="M18 9h1.5a2.5 2.5 0 0 0 0-5H18"/><path d="M4 22h16"/><path d="M10 14.66V17c0 .55-.47.98-.97 1.21C7.85 18.75 7 20.24 7 22"/><path d="M14 14.66V17c0 .55.47.98.97 1.21C16.15 18.75 17 20.24 17 22"/><path d="M18 2H6v7a6 6 0 0 0 12 0V2z"/>"#),
    ("bot", r#"<rect x="3" y="8" width="18" height="12" rx="2"/><path d="M12 8V4"/><circle cx="12" cy="3" r="1"/><line x1="8" y1="13" x2="8" y2="15"/><line x1="16" y1="13" x2="16" y2="15"/>"#),
    ("mousePointer", r#"<path d="M3 3l7.07 16.97 2.51-7.39 7.39-2.51L3 3z"/><path d="M13 13l6 6"/>"#),
    ("hourglass", r#"<path d="M5 22h14"/><path d="M5 2h14"/><path d="M17 22v-4.17a2 2 0 0 0-.59-1.42L12 12l-4.41 4.41A2 2 0 0 0 7 17.83V22"/><path d="M7 2v4.17a2 2 0 0 0 .59 1.42L12 12l4.41-4.41A2 2 0 0 0 17 6.17V2"/>"#),
    ("zap", r#"<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>"#),
    ("shuffle", r#"<polyline points="16 3 21 3 21 8"/><line x1="4" y1="20" x2="21" y2="3"/><polyline points="21 16 21 21 16 21"/><line x1="15" y1="15" x2="21" y2="21"/><line x1="4" y1="4" x2="9" y2="9"/>"#),
    ("key", r#"<path d="M21 2l-2 2m-7.61 7.61a5.5 5.5 0 1 1-7.778 7.778 5.5 5.5 0 0 1 7.777-7.777zm0 0L15.5 7.5m0 0l3 3L22 7l-3-3m-3.5 3.5L19 4"/>"#),
    ("helpCircle", r#"<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><line x1="12" y1="17" x2="12.01" y2="17"/>"#),
    ("arrowLeft", r#"<line x1="19" y1="12" x2="5" y2="12"/><polyline points="12 19 5 12 12 5"/>"#),
    ("arrowUp", r#"<line x1="12" y1="19" x2="12" y2="5"/><polyline points="5 12 12 5 19 12"/>"#),
    ("arrowDown", r#"<line x1="12" y1="5" x2="12" y2="19"/><polyline points="19 12 12 19 5 12"/>"#),
];

/// Satır içi `<svg>`; bilinmeyen ad boş metin döndürür.
pub fn icon(name: &str, size: u32) -> String {
    icon_stroke(name, size, 2.0)
}

pub fn icon_stroke(name: &str, size: u32, stroke: f64) -> String {
    let Some((_, inner)) = ICONS.iter().find(|(n, _)| *n == name) else { return String::new() };
    let size = if size == 0 { 18 } else { size };
    let stroke = if stroke.is_finite() && stroke > 0.0 { stroke } else { 2.0 };
    format!(
        r#"<svg class="ts-ico" viewBox="0 0 24 24" width="{size}" height="{size}" fill="none" stroke="currentColor" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">{inner}</svg>"#
    )
}

// ---------------------------------------------------------------- popover

struct Open {
    el: HtmlElement,
    anchor: Anchor,
    placement: String,
    on_close: Option<Box<dyn FnOnce()>>,
    listeners: Vec<dom::Listener>,
    down_timer: i32,
}

thread_local! {
    static POPOVER: RefCell<Option<Open>> = const { RefCell::new(None) };
}

#[derive(Clone)]
pub enum Anchor {
    El(Element),
    Point(f64, f64),
    Center,
}

pub fn close_popover() {
    let Some(o) = POPOVER.with(|p| p.borrow_mut().take()) else { return };
    dom::clear_timeout(o.down_timer);
    for l in o.listeners {
        l.remove();
    }
    o.el.remove();
    if let Anchor::El(a) = &o.anchor {
        if a.has_attribute("aria-expanded") {
            dom::set_attr(a, "aria-expanded", "false");
        }
    }
    if let Some(f) = o.on_close {
        f();
    }
}

pub fn popover_is(el: &HtmlElement) -> bool {
    POPOVER.with(|p| p.borrow().as_ref().is_some_and(|o| &o.el == el))
}

/// Bu öğeye bağlı bir popover şu an açık mı?
pub fn is_popover_open_for(anchor: &Element) -> bool {
    POPOVER.with(|p| p.borrow().as_ref().is_some_and(|o| matches!(&o.anchor, Anchor::El(a) if a == anchor)))
}

/// Açık popover'ı yeniden konumlar (içeriği değişip boyu büyüdüyse).
pub fn reposition_popover(el: &HtmlElement) {
    let open = POPOVER.with(|p| p.borrow().as_ref().filter(|o| &o.el == el).map(|o| (o.anchor.clone(), o.placement.clone())));
    if let Some((anchor, placement)) = open {
        place(el, &anchor, &placement);
    }
}

/// Opens a popover (closing any other). `placement`: right/left/top/bottom.
/// Aynı düğmeye ikinci tıklama açık popover'ı KAPATIR: o durumda belgeye
/// eklenmemiş bir öğe döner, çağıranın bağladığı dinleyiciler zararsız kalır.
pub fn popover(html: &str, anchor: Anchor, cls: &str, placement: &str, on_close: Option<Box<dyn FnOnce()>>) -> HtmlElement {
    if let Anchor::El(a) = &anchor {
        if is_popover_open_for(a) {
            close_popover();
            return dom::create_with("div", "", html);
        }
    }
    close_popover();
    let el = dom::create("div");
    el.set_class_name(&format!("ts-popover {cls}"));
    dom::set_attr(&el, "role", "dialog");
    dom::set_attr(&el, "data-i18n-ignore", "");
    el.set_inner_html(html);
    dom::set_style(&el, "visibility", "hidden");
    let _ = dom::body().append_child(&el);
    place(&el, &anchor, placement);

    let anchor_el = match &anchor {
        Anchor::El(a) => Some(a.clone()),
        _ => None,
    };
    let e2 = el.clone();
    let down_timer = dom::set_timeout(0, move || {
        let e3 = e2.clone();
        let l = dom::Listener::new(dom::document().as_ref(), "mousedown", true, move |ev| {
            let Some(t) = dom::event_target_el(&ev) else { return };
            if e3.contains(Some(&t)) || anchor_el.as_ref().is_some_and(|a| a.contains(Some(&t))) || t.closest(".ts-popover-keep").ok().flatten().is_some() {
                return;
            }
            close_popover();
        });
        POPOVER.with(|p| {
            if let Some(o) = p.borrow_mut().as_mut().filter(|o| o.el == e2) {
                o.listeners.push(l);
            } else {
                l.remove();
            }
        });
    });
    let key = dom::Listener::new(dom::document().as_ref(), "keydown", true, |ev| {
        if dom::key_of(&ev) == "Escape" {
            ev.stop_propagation();
            close_popover();
        }
    });
    let resize = dom::Listener::new(dom::window().as_ref(), "resize", false, |_| close_popover());
    if let Anchor::El(a) = &anchor {
        dom::set_attr(a, "aria-expanded", "true");
    }
    POPOVER.with(|p| {
        *p.borrow_mut() = Some(Open { el: el.clone(), anchor, placement: placement.to_string(), on_close, listeners: vec![key, resize], down_timer })
    });
    el
}

pub fn place(el: &HtmlElement, anchor: &Anchor, placement: &str) {
    let de = dom::document().document_element().expect("html");
    let (vw, vh) = (de.client_width() as f64, de.client_height() as f64);
    let r = dom::rect(el);
    let gap = 8.0;
    let (mut x, mut y) = match anchor {
        Anchor::El(a) => {
            let a = dom::rect(a);
            let (mut x, mut y) = match placement {
                "top" => (a.left(), a.top() - r.height() - gap),
                "bottom" => (a.left(), a.bottom() + gap),
                "left" => (a.left() - r.width() - gap, a.top()),
                _ => (a.right() + gap, a.top()),
            };
            if placement == "right" && x + r.width() > vw - 8.0 {
                x = a.left() - r.width() - gap;
            }
            if placement == "top" && y < 43.0 {
                y = a.bottom() + gap;
            }
            (x, y)
        }
        Anchor::Point(x, y) => (*x, *y),
        Anchor::Center => ((vw - r.width()) / 2.0, ((vh - r.height()) / 2.0).max(43.0)),
    };
    x = x.min(vw - r.width() - 8.0).max(8.0);
    y = y.min(vh - r.height() - 8.0).max(43.0);
    dom::set_style(el, "left", &format!("{}px", x.round()));
    dom::set_style(el, "top", &format!("{}px", y.round()));
    dom::set_style(el, "visibility", "");
}

pub fn copy_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let p = dom::copy_to_clipboard(text);
    dom::spawn(async move {
        if wasm_bindgen_futures::JsFuture::from(p).await.is_ok() {
            toast::ok(&t("toast.idCopied"));
        }
    });
}

pub fn init() {
    dom::set_interval(1000, tick);
    dom::on_el(dom::document().as_ref(), "visibilitychange", |_| tick());
    // Image errors don't bubble: listen in the capture phase.
    dom::on_capture(dom::document().as_ref(), "error", |e: web_sys::Event| on_art_error(e));
}

#[cfg(test)]
mod tests {
    #[test]
    fn hash_colour_matches_js() {
        // JS: colorFromString('KNK-ABC') → hue from (h*31+c)|0
        assert_eq!(super::color_from_string("a"), "hsl(97 55% 45%)");
        assert_eq!(super::format_elapsed(3_725_000.0), "1:02:05");
        assert_eq!(super::format_elapsed(65_000.0), "1:05");
    }
}
