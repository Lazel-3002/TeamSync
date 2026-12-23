//! Watch Together: a shared YouTube player (IFrame API loaded on demand).

use crate::{dom, focus, js, rtc, toast};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

const PLAYING: i32 = 1;
const PAUSED: i32 = 2;

thread_local! {
    static PLAYER: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static JOINED: Cell<bool> = const { Cell::new(false) };
    static IGNORE_NEXT: Cell<bool> = const { Cell::new(false) };
    static LAST_ACTION: Cell<f64> = const { Cell::new(0.0) };
    static API_LOADING: Cell<bool> = const { Cell::new(false) };
    /// Karşıdan yüklenen video kendiliğinden başlayınca herkesi 0:00'a sarmasın:
    /// bu ana kadarki ilk "oynuyor" olayı kullanıcıdan değildir.
    static AUTO_UNTIL: Cell<f64> = const { Cell::new(0.0) };
    /// Oynatıcı hazır değilken gelen son konum: (saniye, oynuyor mu, geliş anı).
    static PENDING: Cell<Option<(f64, bool, f64)>> = const { Cell::new(None) };
}

fn set_auto(until: f64) {
    AUTO_UNTIL.with(|a| a.set(until));
}

/// Karşıdan gelen videoyu yükler.
fn load_remote(vid: String) {
    set_auto(dom::now() + 15_000.0);
    load_video(vid);
}

/// YouTube IDs are always 11 characters; accepts bare IDs and
/// watch / youtu.be / shorts / embed / live links (ignores `?si=` etc.).
pub fn parse_youtube_id(input: &str) -> Option<String> {
    let valid = |s: &str| s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    let text = input.trim();
    if valid(text) {
        return Some(text.to_string());
    }
    for marker in ["?v=", "&v=", "youtu.be/", "/shorts/", "/embed/", "/live/"] {
        let mut from = 0;
        while let Some(i) = text[from..].find(marker) {
            let start = from + i + marker.len();
            let rest = &text[start..];
            let id: String = rest.chars().take(11).collect();
            let next = rest.chars().nth(11);
            if valid(&id) && !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                return Some(id);
            }
            from = start;
        }
    }
    None
}

pub fn set_joined(v: bool) {
    JOINED.with(|j| j.set(v));
}

fn player() -> Option<JsValue> {
    PLAYER.with(|p| p.borrow().clone())
}

fn call(method: &str, args: &[JsValue]) -> Option<JsValue> {
    let p = player()?;
    js::call(&p, method, args).ok()
}

pub fn on_close_all() {
    call("stopVideo", &[]);
    set_joined(false);
}

/// The loaded video (for late joiners).
pub fn current_vid() -> Option<String> {
    parse_youtube_id(&dom::value("wt-url"))
}

pub fn sync_to(peer_id: &str) {
    let Some(vid) = current_vid() else { return };
    rtc::broadcast_to(peer_id, json!({ "type": "wt-load", "vid": vid }));
    if let Some(time) = call("getCurrentTime", &[]).and_then(|v| v.as_f64()) {
        let playing = call("getPlayerState", &[]).and_then(|v| v.as_f64()) == Some(PLAYING as f64);
        rtc::broadcast_to(peer_id, json!({ "type": if playing { "wt-play" } else { "wt-pause" }, "time": time }));
    }
}

async fn ensure_api() -> bool {
    let ready = || js::get_path(&js::global(), &["YT", "Player"]).is_function();
    if ready() {
        return true;
    }
    if !API_LOADING.with(|l| l.replace(true)) {
        let s = dom::create("script");
        dom::set_attr(&s, "src", "https://www.youtube.com/iframe_api");
        if let Some(head) = dom::document().head() {
            let _ = head.append_child(&s);
        }
    }
    for _ in 0..100 {
        if ready() {
            return true;
        }
        dom::sleep(100).await;
    }
    false
}

fn on_state_change(ev: JsValue) {
    let now = dom::now();
    let data = js::get_f64(&ev, "data").unwrap_or(-1.0) as i32;
    let auto = AUTO_UNTIL.with(|a| a.get());
    if auto > 0.0 && (data == PLAYING || data == PAUSED) {
        set_auto(0.0);
        let pending = PENDING.with(|p| p.take());
        // Duraklatma ya da geç gelen oynatma kullanıcınındır: normal yoldan gider.
        if data == PLAYING && now < auto {
            IGNORE_NEXT.with(|i| i.set(false));
            if let Some((time, playing, at)) = pending {
                LAST_ACTION.with(|l| l.set(now));
                call("seekTo", &[(time + if playing { (now - at) / 1000.0 } else { 0.0 }).into()]);
                if !playing {
                    call("pauseVideo", &[]);
                }
            }
            return;
        }
    }
    if IGNORE_NEXT.with(|i| i.replace(false)) {
        return;
    }
    if now - LAST_ACTION.with(|l| l.get()) < 500.0 {
        return;
    }
    let time = call("getCurrentTime", &[]).and_then(|v| v.as_f64()).unwrap_or(0.0);
    match data {
        PLAYING => rtc::broadcast(json!({ "type": "wt-play", "time": time })),
        PAUSED => rtc::broadcast(json!({ "type": "wt-pause", "time": time })),
        _ => return,
    }
    LAST_ACTION.with(|l| l.set(now));
}

fn load_video(vid: String) {
    if player().is_some() {
        call("loadVideoById", &[vid.into()]);
        return;
    }
    dom::spawn(async move {
        if !ensure_api().await {
            toast::warn("YouTube yüklenemedi");
            return;
        }
        if player().is_some() {
            call("loadVideoById", &[vid.into()]);
            return;
        }
        let cb = Closure::<dyn FnMut(JsValue)>::new(on_state_change);
        let opts = crate::jsobj! {
            "height" => "100%",
            "width" => "100%",
            "videoId" => vid.as_str(),
            "playerVars" => crate::jsobj! { "autoplay" => 1, "controls" => 1, "origin" => "https://www.youtube.com" },
            "events" => crate::jsobj! { "onStateChange" => cb.as_ref().clone() }
        };
        cb.forget();
        let ctor = js::get_path(&js::global(), &["YT", "Player"]);
        let args = js_sys::Array::of2(&"wt-player".into(), &opts);
        if let Ok(p) = js_sys::Reflect::construct(ctor.unchecked_ref::<js_sys::Function>(), &args) {
            PLAYER.with(|x| *x.borrow_mut() = Some(p));
        }
    });
}

pub fn handle_message(ty: &str, msg: &Value) {
    let time = msg["time"].as_f64().filter(|t| t.is_finite());
    if ty == "wt-play" || ty == "wt-pause" {
        let Some(time) = time else { return };
        // Gizli karttaki video uzaktan arkada çalmaya başlamasın.
        if dom::by_id("wt-card").is_none_or(|c| dom::has_class(&c, "hidden")) {
            return;
        }
        let now = dom::now();
        if now < AUTO_UNTIL.with(|a| a.get()) || player().is_none() {
            PENDING.with(|p| p.set(Some((time, ty == "wt-play", now))));
            return;
        }
    }
    match ty {
        "wt-load" => {
            // A peer-sent id never reaches the player unvalidated.
            let Some(vid) = msg["vid"].as_str().filter(|v| parse_youtube_id(v).as_deref() == Some(*v)).map(str::to_string) else { return };
            set_auto(0.0);
            PENDING.with(|p| p.set(None));
            dom::class_id("activities-modal", "hidden", true);
            super::close_all_cards(false, Some("wt-card"));
            let Some(card) = dom::by_id("wt-card") else { return };
            dom::remove_class(&card, "hidden");
            focus::make_card_focusable(&card);
            if JOINED.with(|j| j.get()) {
                load_remote(vid);
            } else {
                focus::show_inactive_overlay("wt-card", "YouTube", move || {
                    set_joined(true);
                    focus::remove_inactive_overlay("wt-card");
                    if focus::focused().is_none() {
                        if let Some(c) = dom::by_id("wt-card") {
                            focus::toggle_focus(&c);
                        }
                    }
                    load_remote(vid.clone());
                });
            }
        }
        "wt-play" => {
            if player().is_none() {
                return;
            }
            let t = time.unwrap_or(0.0);
            IGNORE_NEXT.with(|i| i.set(true));
            let cur = call("getCurrentTime", &[]).and_then(|v| v.as_f64()).unwrap_or(0.0);
            if (cur - t).abs() > 2.0 {
                call("seekTo", &[t.into()]);
            }
            call("playVideo", &[]);
        }
        "wt-pause" => {
            if player().is_none() {
                return;
            }
            IGNORE_NEXT.with(|i| i.set(true));
            call("seekTo", &[time.unwrap_or(0.0).into()]);
            call("pauseVideo", &[]);
        }
        "wt-close" => super::close_all_cards(true, None),
        _ => {}
    }
}

pub fn init() {
    dom::on_click("act-wt", |_| {
        dom::class_id("activities-modal", "hidden", true);
        let Some(card) = dom::by_id("wt-card") else { return };
        if !dom::has_class(&card, "hidden") && !JOINED.with(|j| j.get()) {
            if let Some(b) = dom::qs_in(&card, ".inactive-overlay button") {
                b.click();
            } else if focus::focused().is_none() {
                focus::toggle_focus(&card);
            }
            return;
        }
        super::close_all_cards(false, Some("wt-card"));
        set_joined(true);
        dom::remove_class(&card, "hidden");
        focus::make_card_focusable(&card);
        if focus::focused().is_none() {
            focus::toggle_focus(&card);
        }
    });
    dom::on_click("wt-close", |e| {
        e.stop_propagation();
        // Yayın yok: lobiden çıktıktan sonra yalnız dışarıdakilere gidiyordu.
        super::close_all_cards(true, None);
    });
    dom::on_click("wt-load", |e| {
        e.stop_propagation();
        match current_vid() {
            Some(vid) => {
                set_auto(0.0);
                PENDING.with(|p| p.set(None));
                rtc::broadcast(json!({ "type": "wt-load", "vid": vid }));
                load_video(vid);
            }
            None => toast::warn("Geçerli bir YouTube linki girin"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::parse_youtube_id as p;

    #[test]
    fn youtube_ids() {
        assert_eq!(p("dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(p("https://youtu.be/dQw4w9WgXcQ?si=abc").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(p("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(p("https://youtube.com/shorts/dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(p("https://youtube.com/watch?v=dQw4w9WgXcQX"), None);
        assert_eq!(p("nope"), None);
    }
}
