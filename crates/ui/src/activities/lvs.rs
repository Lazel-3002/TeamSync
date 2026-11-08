//! Local video: everyone loads the same file; play / pause / seek are synced.

use crate::{dom, rtc};
use serde_json::{json, Value};
use std::cell::Cell;
use wasm_bindgen::JsCast;
use web_sys::{HtmlInputElement, HtmlVideoElement};

thread_local! {
    static SYNCING: Cell<bool> = const { Cell::new(false) };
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
    SYNCING.with(|s| s.set(true));
    if (p.current_time() - time).abs() > 1.0 {
        p.set_current_time(time);
    }
    match d["ev"].as_str() {
        Some("play") if p.paused() => {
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
    dom::set_timeout(300, || SYNCING.with(|s| s.set(false)));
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
        dom::on_el(&p, "play", |_| send("play"));
        dom::on_el(&p, "pause", |_| send("pause"));
        dom::on_el(&p, "seeked", |_| send("seeked"));
    }
}
