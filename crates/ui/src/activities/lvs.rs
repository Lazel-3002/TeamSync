//! Local video: everyone loads the same file; play / pause / seek are synced.

use crate::{dom, rtc};
use serde_json::{json, Value};
use std::cell::Cell;
use wasm_bindgen::JsCast;
use web_sys::{HtmlInputElement, HtmlVideoElement};

/// Karşıdan gelen son film konumu.
#[derive(Clone, Copy)]
struct Last {
    time: f64,
    paused: bool,
    at: f64,
}

thread_local! {
    static SYNCING: Cell<bool> = const { Cell::new(false) };
    static LAST: Cell<Option<Last>> = const { Cell::new(None) };
    /// Bu oturumda dosya yüklendi mi.
    static HAD_FILE: Cell<bool> = const { Cell::new(false) };
}

fn hold_sync() {
    SYNCING.with(|s| s.set(true));
    dom::set_timeout(300, || SYNCING.with(|s| s.set(false)));
}

/// Kart kapanırken duraklatma herkese yayılmasın.
pub fn pause_movie() {
    if let Some(p) = player().filter(|p| !p.paused()) {
        hold_sync();
        let _ = p.pause();
    }
}

pub fn reset() {
    pause_movie();
    LAST.with(|l| l.set(None));
    HAD_FILE.with(|h| h.set(false));
}

fn player() -> Option<HtmlVideoElement> {
    dom::by_id_as("lvs-player")
}

/// `lvs_sync` describing the player now. `only_playing`: late joiners over a
/// fresh data channel only need it while the video runs.
pub fn state_msg(only_playing: bool) -> Option<Value> {
    let p = player()?;
    if only_playing && p.paused() {
        return None;
    }
    Some(json!({ "type": "lvs_sync", "ev": if p.paused() { "pause" } else { "play" }, "time": p.current_time(), "paused": p.paused() }))
}

fn send(ev: &str) {
    if SYNCING.with(|s| s.get()) {
        return;
    }
    let Some(p) = player() else { return };
    rtc::broadcast(json!({ "type": "lvs_sync", "ev": ev, "time": p.current_time(), "paused": p.paused() }));
}

pub fn handle_sync(d: &Value) {
    // NaN into currentTime throws; malformed packets are ignored.
    let (Some(p), Some(time)) = (player(), d["time"].as_f64().filter(|t| t.is_finite())) else { return };
    let ev = d["ev"].as_str();
    LAST.with(|l| l.set(Some(Last { time, paused: d["paused"].as_bool().unwrap_or(ev != Some("play")), at: dom::now() })));
    hold_sync();
    if (p.current_time() - time).abs() > 1.0 {
        p.set_current_time(time);
    }
    // Gizli karttaki film uzaktan arkada çalmaya başlamasın.
    let hidden = dom::by_id("lvs-card").is_some_and(|c| dom::has_class(&c, "hidden"));
    match ev {
        Some("play") if p.paused() && !hidden => {
            if let Ok(pr) = p.play() {
                dom::spawn(async move {
                    let _ = crate::js::await_promise(pr).await;
                });
            }
        }
        Some("pause") if !p.paused() => {
            let _ = p.pause();
        }
        _ => {}
    }
}

pub fn init() {
    dom::on_id("lvs-file", "change", |e| {
        let Some(input) = dom::event_target_el(&e).and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
        let file = input.files().and_then(|f| f.get(0));
        dom::set_text_id("lvs-file-name", &file.as_ref().map(|f| f.name()).unwrap_or_else(|| "Dosya seçilmedi".into()));
        if let (Some(f), Some(p)) = (file, player()) {
            p.set_src(&crate::util::object_url(&f));
            if let Some(empty) = dom::by_id("lvs-empty") {
                dom::set_display(&empty, "none");
            }
            dom::set_display(&p, "block");
        }
    });
    if let Some(p) = player() {
        // Geç katılan ilk dosyasını seçince herkesin olduğu yerden başlasın;
        // 0'dan "oynat" herkesi başa sarıyordu.
        dom::on_el(&p, "loadedmetadata", |_| {
            if let (false, Some(l)) = (HAD_FILE.with(|h| h.replace(true)), LAST.with(|l| l.get())) {
                let passed = if l.paused { 0.0 } else { (dom::now() - l.at) / 1000.0 };
                handle_sync(&json!({ "ev": if l.paused { "pause" } else { "play" }, "time": l.time + passed }));
            }
        });
        dom::on_el(&p, "play", |_| send("play"));
        dom::on_el(&p, "pause", |_| send("pause"));
        dom::on_el(&p, "seeked", |_| send("seeked"));
    }
}
