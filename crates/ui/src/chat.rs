//! Room text chat, SFW filter and chat bans (port of renderer.js L240-312
//! and L7789-7995).
//!
//! The word filter is `teamsync_core::filter`. The optional ML filters
//! (nsfwjs for avatars, universal-sentence-encoder for text) are third-party
//! TensorFlow.js models loaded at runtime from their CDNs, exactly as before;
//! they are driven from here through `js-sys`.

use crate::i18n::{format_time, t};
use crate::{dom, js, rtc, state, toast, util};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use teamsync_core::filter;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::HtmlElement;

struct LastEntry {
    uid: String,
    text: String,
    censored: bool,
    el: HtmlElement,
    count: u32,
    badge: Option<HtmlElement>,
}

thread_local! {
    static LAST: RefCell<Option<LastEntry>> = const { RefCell::new(None) };
    static IMAGE_MODEL: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static TEXT_MODEL: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static LOADING: RefCell<bool> = const { RefCell::new(false) };
    /// `INAPPROPRIATE` ifadelerinin vektörleri; bir kez hesaplanır.
    static PHRASES: RefCell<Option<Vec<Vec<f64>>>> = const { RefCell::new(None) };
    /// Gönderilecek mesajlar (metin, oda): küfür denetimi beklerken yazılan
    /// sonraki mesaj kaybolmasın, sıra bozulmasın.
    static OUTBOX: RefCell<VecDeque<(String, String)>> = const { RefCell::new(VecDeque::new()) };
    static SENDING: Cell<bool> = const { Cell::new(false) };
}

const SFW_REFUSAL: &str = "Üzgünüm, belirlediğim güvenlik protokolleri gereği bu tür içerikler (küfür, argo veya +18) oluşturamıyorum. Daha nazik veya farklı bir konuda yardımcı olabilirim.";

pub fn censored_text_html(text: &str) -> String {
    let safe = dom::esc(text);
    let badge = format!(
        r#"<span class="censored-badge" style="color:var(--danger);font-size:11px;font-style:italic;margin-left:6px;display:inline-flex;align-items:center;gap:3px;vertical-align:middle;">{}<span>Sansürlendi</span></span>"#,
        crate::shell::ui::icon("shield", 12)
    );
    if safe.is_empty() {
        badge
    } else {
        format!(r#"<span class="censored-text">{safe}</span>{badge}"#)
    }
}

pub fn clean_text(text: &str, is_username: bool) -> String {
    if !state::with(|s| s.sfw_mode) || text.is_empty() || !filter::is_profane(text) {
        return text.to_string();
    }
    if is_username { "Anonim".into() } else { SFW_REFUSAL.into() }
}

// ---------------------------------------------------------------- ML models

async fn load_script(src: &str) -> bool {
    let s: web_sys::HtmlScriptElement = dom::create("script").unchecked_into();
    s.set_src(src);
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    let (t1, t2) = (tx.clone(), tx);
    dom::on_el(&s, "load", move |_| {
        if let Some(f) = t1.borrow_mut().take() {
            f(true)
        }
    });
    dom::on_el(&s, "error", move |_| {
        if let Some(f) = t2.borrow_mut().take() {
            f(false)
        }
    });
    if let Some(head) = dom::document().head() {
        let _ = head.append_child(&s);
    }
    rx.await.unwrap_or(false)
}

async fn load_global_model(global: &str) -> Option<JsValue> {
    let lib = js::get(&js::global(), global);
    if lib.is_undefined() {
        return None;
    }
    js::call_async(&lib, "load", &[]).await.ok()
}

/// Loads nsfwjs (avatar check) then the sentence encoder (text check).
pub async fn load_ai_filter_async() {
    if IMAGE_MODEL.with(|m| m.borrow().is_some()) || LOADING.with(|l| std::mem::replace(&mut *l.borrow_mut(), true)) {
        return;
    }
    if js::get(&js::global(), "nsfwjs").is_undefined() {
        if !load_script("https://cdn.jsdelivr.net/npm/@tensorflow/tfjs").await || !load_script("https://unpkg.com/nsfwjs").await {
            LOADING.with(|l| *l.borrow_mut() = false);
            return;
        }
    }
    if let Some(m) = load_global_model("nsfwjs").await {
        IMAGE_MODEL.with(|s| *s.borrow_mut() = Some(m));
        if load_script("https://cdn.jsdelivr.net/npm/@tensorflow-models/universal-sentence-encoder").await {
            if let Some(m) = load_global_model("use").await {
                TEXT_MODEL.with(|s| *s.borrow_mut() = Some(m));
            }
        }
    }
    LOADING.with(|l| *l.borrow_mut() = false);
}

pub fn load_ai_filter() {
    dom::spawn(load_ai_filter_async());
}

/// The nsfwjs model once loaded (SFW rooms); also used by the shared
/// browser's thumbnail scan.
pub fn image_model() -> Option<JsValue> {
    IMAGE_MODEL.with(|m| m.borrow().clone())
}

/// Loads an image element; `cors` asks for an untainted image (the model
/// reads its pixels).
pub async fn load_image(src: &str, cors: bool) -> Option<web_sys::HtmlImageElement> {
    let img = web_sys::HtmlImageElement::new().ok()?;
    if cors {
        img.set_cross_origin(Some("anonymous"));
    }
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    let (t1, t2) = (tx.clone(), tx);
    dom::on_el(&img, "load", move |_| {
        if let Some(f) = t1.borrow_mut().take() {
            f(true)
        }
    });
    dom::on_el(&img, "error", move |_| {
        if let Some(f) = t2.borrow_mut().take() {
            f(false)
        }
    });
    img.set_src(src);
    rx.await.unwrap_or(false).then_some(img)
}

/// nsfwjs verdict: Porn / Hentai / Sexy above `threshold`. A failed
/// classification counts as not explicit.
pub async fn is_explicit(model: &JsValue, img: &web_sys::HtmlImageElement, threshold: f64) -> bool {
    let Ok(preds) = js::call_async(model, "classify", &[img.clone().into()]).await else { return false };
    let Ok(preds) = preds.dyn_into::<js_sys::Array>() else { return false };
    preds.iter().any(|p| {
        let class = js::get_str(&p, "className").unwrap_or_default();
        matches!(class.as_str(), "Porn" | "Hentai" | "Sexy") && js::get_f64(&p, "probability").unwrap_or(0.0) > threshold
    })
}

/// Rejects explicit avatars in SFW rooms (None = blocked). Returns the value to
/// store; the picture behind it is resolved when it is drawn.
pub async fn check_avatar(src: &str) -> Option<String> {
    let reference = Some(util::safe_avatar_ref(src)).filter(|r| !r.is_empty())?;
    let url = util::safe_avatar_url(&reference);
    let (Some(model), true) = (image_model(), state::with(|s| s.sfw_mode) && !url.is_empty()) else { return Some(reference) };
    let Some(img) = load_image(&url, false).await else { return Some(reference) };
    (!is_explicit(&model, &img, 0.6).await).then_some(reference)
}

pub struct TextCheck {
    pub ok: bool,
    pub text: String,
}

const INAPPROPRIATE: &[&str] = &[
    "cinsel ilişki", "seks yapmak", "çıplak kadın", "porno izle", "mastürbasyon", "sikişmek", "sevişelim mi", "bana meme at", "kalktı",
    "azdırıcı", "soyun", "bakire misin", "amını yalayım", "götünü sikerim", "sikiş", "göğüslerini aç",
];

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let (mut dot, mut na, mut nb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    dot / (na.sqrt() * nb.sqrt())
}

/// Cümle vektörleri. Dönen tensör hemen bırakılır, yoksa her mesajda bellek sızar.
async fn embed(model: &JsValue, sentences: &[&str]) -> Option<Vec<Vec<f64>>> {
    let list = js::arr(sentences.iter().map(|s| JsValue::from_str(s)));
    let tensor = js::call_async(model, "embed", &[list]).await.ok()?;
    let rows = js::call(&tensor, "arraySync", &[]);
    let _ = js::call(&tensor, "dispose", &[]);
    js::from_js(rows.ok()?)
}

pub async fn check_text_with_ai(text: &str) -> TextCheck {
    if !state::with(|s| s.sfw_mode) || text.is_empty() {
        return TextCheck { ok: true, text: text.into() };
    }
    if filter::is_profane(text) {
        return TextCheck { ok: false, text: filter::censor(text) };
    }
    let model = TEXT_MODEL.with(|m| m.borrow().clone());
    if let Some(model) = model.filter(|_| text.chars().count() > 5) {
        if PHRASES.with(|p| p.borrow().is_none()) {
            let rows = embed(&model, INAPPROPRIATE).await;
            PHRASES.with(|p| *p.borrow_mut() = rows);
        }
        if let Some(mine) = embed(&model, &[text]).await.and_then(|r| r.into_iter().next()) {
            let max = PHRASES.with(|p| p.borrow().iter().flatten().map(|r| cosine(&mine, r)).fold(0.0, f64::max));
            if max > 0.65 {
                return TextCheck { ok: false, text: String::new() };
            }
        }
    }
    TextCheck { ok: true, text: text.into() }
}

// ---------------------------------------------------------------- chat bans

pub fn sfw_chat_ban_threshold() -> u32 {
    state::with(|s| s.sfw_chat_ban_threshold).clamp(1, 100)
}

pub fn is_chat_banned(peer_id: &str) -> bool {
    !peer_id.is_empty() && state::with(|s| s.chat_banned_ids.contains(peer_id))
}

pub fn set_chat_ban(peer_id: &str, banned: bool, announce: bool) -> bool {
    let ok = state::with_mut(|s| {
        if !s.is_room_founder || peer_id.is_empty() || peer_id == s.my_id {
            return false;
        }
        if banned {
            s.chat_banned_ids.insert(peer_id.to_string());
        } else {
            s.chat_banned_ids.remove(peer_id);
            s.chat_violation_counts.remove(peer_id);
        }
        true
    });
    if ok && announce {
        rtc::broadcast(json!({ "type": "chat_ban", "targetId": peer_id, "banned": banned }));
    }
    ok
}

pub fn register_sfw_chat_violation(peer_id: &str) -> bool {
    let eligible = state::with(|s| s.is_room_founder && s.sfw_mode && s.sfw_chat_ban_enabled && !peer_id.is_empty() && peer_id != s.my_id);
    if !eligible {
        return false;
    }
    if is_chat_banned(peer_id) {
        return true;
    }
    let count = state::with_mut(|s| {
        let c = s.chat_violation_counts.entry(peer_id.to_string()).or_insert(0);
        *c += 1;
        *c
    });
    if count < sfw_chat_ban_threshold() {
        return false;
    }
    set_chat_ban(peer_id, true, true);
    let name = state::peer(peer_id).map(|p| p.borrow().name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| t("toast.defaultPlayerName"));
    toast::danger(&format!("{name} {}", t("toast.chatBannedProfanityLimit")));
    true
}

// ---------------------------------------------------------------- sending

fn submit() {
    let Some(input) = dom::input("cinput") else { return };
    let raw = input.value().trim().to_string();
    if raw.is_empty() {
        return;
    }
    input.set_value("");
    if is_chat_banned(&state::my_id()) {
        toast::danger(&t("toast.chatBannedCannotSend"));
        return;
    }
    OUTBOX.with(|o| o.borrow_mut().push_back((raw, state::with(|s| s.room.clone()))));
    if SENDING.with(|s| s.replace(true)) {
        return;
    }
    dom::spawn(async {
        while let Some((text, room)) = OUTBOX.with(|o| o.borrow_mut().pop_front()) {
            send_room_chat(text, &room).await;
        }
        SENDING.with(|s| s.set(false));
    });
}

async fn send_room_chat(raw: String, room: &str) {
    let res = check_text_with_ai(&raw).await;
    // Beklerken odadan çıkıldıysa mesaj başka odaya gitmesin.
    if !state::with(|s| s.room == room) {
        return;
    }
    let text = if res.ok { raw } else { res.text };
    let censored = !res.ok;
    if !res.ok {
        toast::danger(&t("toast.aiContentBlocked"));
    }
    match state::with(|s| s.crypto_key) {
        Some(key) => {
            let enc = crate::crypto::encrypt_msg(&text, &key);
            rtc::broadcast(json!({ "type": "chat-enc", "data": enc, "isCensored": censored, "sfwViolation": !res.ok }));
        }
        None => rtc::broadcast(json!({ "type": "chat", "text": text, "isCensored": censored, "sfwViolation": !res.ok })),
    }
    append_chat("self", &state::my_name(), &text, censored);
}

pub fn bind() {
    if let Some(form) = dom::by_id("cform") {
        dom::on_el(&form, "submit", |e| {
            e.prevent_default();
            submit();
        });
    }
}

/// Identical consecutive messages from the same person collapse into one
/// bubble with a "×N" badge.
pub fn append_chat(uid: &str, name: &str, text: &str, censored: bool) {
    let mut name = if !uid.is_empty() && uid != "self" { crate::volume::display_name(uid, name) } else { name.to_string() };
    let mut text = text.to_string();
    if state::with(|s| s.sfw_mode) {
        if clean_text(&name, true) != name {
            name = "Anonim".into();
        }
        if !censored {
            text = clean_text(&text, false);
        }
    }
    let Some(wrap) = dom::by_id("msgs") else { return };
    let time = format_time(dom::now(), None);
    let notify_text = if censored { "[Yapay Zeka Tarafından Sansürlendi]".to_string() } else { text.clone() };

    let repeated = LAST.with(|l| {
        let mut l = l.borrow_mut();
        let Some(e) = l.as_mut() else { return false };
        if e.uid != uid || e.text != text || e.censored != censored || !wrap.contains(Some(&e.el)) {
            return false;
        }
        e.count += 1;
        let t_el = dom::qs_in(&e.el, ".t");
        if e.badge.is_none() {
            let b = dom::create_with("span", "msg-repeat-badge", "");
            if let Some(t_el) = &t_el {
                let _ = t_el.insert_adjacent_element("afterend", &b);
            }
            e.badge = Some(b);
        }
        if let Some(b) = &e.badge {
            dom::set_text(b, &format!("×{}", e.count));
        }
        if let Some(t_el) = &t_el {
            dom::set_text(t_el, &time);
        }
        true
    });
    if !repeated {
        let div = dom::create_with("div", "msg", "");
        let body = if censored { censored_text_html(&text) } else { dom::esc(&text) };
        div.set_inner_html(&format!(r#"<span class="n">{}</span><span class="t">{time}</span><div>{body}</div>"#, dom::esc(&name)));
        let _ = wrap.append_child(&div);
        LAST.with(|l| *l.borrow_mut() = Some(LastEntry { uid: uid.into(), text: text.clone(), censored, el: div, count: 1, badge: None }));
    }
    dom::scroll_to_bottom(&wrap);
    if uid != "self" {
        toast::notify(&name, &notify_text);
        crate::shell::core::on_room_chat();
    }
}

/// Leaving the room: forget the repeat target and free shared-file memory.
pub fn reset_after_leave() {
    LAST.with(|l| *l.borrow_mut() = None);
    crate::files::release_chat_blob_urls();
    crate::files::clear_buffers();
    crate::video::clear_screen_shares();
}
