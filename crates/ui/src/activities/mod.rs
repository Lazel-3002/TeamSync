//! Room activities: cards in the call grid, lobby hooks, late-joiner sync and
//! the data-channel message router (renderer.js getActiveActivity /
//! closeAllCards / initActivitiesUI, lobby glue, js/*.js activity modules).

pub mod lvs;
pub mod name_city;
pub mod poll;
pub mod shared_browser;
pub mod uno;
pub mod vampire;
pub mod watch_together;
pub mod wheel;
pub mod whiteboard;

use crate::{dom, rtc, state};
use serde_json::{json, Value};
use web_sys::RtcDataChannel;

const CARDS: [(&str, &str); 8] = [
    ("wt", "wt-card"),
    ("uno", "uno-card"),
    ("sb", "sb-card"),
    ("poll", "poll-card"),
    ("lvs", "lvs-card"),
    ("wheel", "wheel-card"),
    ("namecity", "namecity-card"),
    ("wb", "wb-card"),
];

fn visible(id: &str) -> bool {
    dom::by_id(id).is_some_and(|c| !dom::has_class(&c, "hidden"))
}

/// The activity whose card is open right now.
pub fn active() -> Option<&'static str> {
    CARDS.iter().find(|(_, id)| visible(id)).map(|(k, _)| *k)
}

/// Hides every activity card (except `except`) and resets their sessions.
pub fn close_all_cards(leave_lobby: bool, except: Option<&str>) {
    if leave_lobby {
        crate::lobbies::leave_active_lobby();
    }
    if let Some(a) = dom::active_element().and_then(|a| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(a).ok()) {
        let _ = a.blur();
    }
    // Vampir kartı `active()` sırasında yok ama o da kapanmalı.
    for id in CARDS.iter().map(|(_, id)| *id).chain(["vampire-card"]) {
        if Some(id) == except {
            continue;
        }
        dom::class_id(id, "hidden", true);
        if crate::focus::focused().is_some_and(|f| f.id() == id) {
            crate::focus::exit_focus();
        }
    }
    if except.is_none() && crate::focus::focused().is_some() {
        crate::focus::exit_focus();
    }
    if except != Some("wt-card") {
        watch_together::on_close_all();
    }
    if except != Some("sb-card") {
        shared_browser::reset_state();
    }
    if except != Some("uno-card") {
        uno::on_close_all();
    }
    if except != Some("wb-card") {
        whiteboard::set_joined(false);
    }
    if except != Some("lvs-card") {
        lvs::pause_movie();
    }
    dom::class_id("empty-state", "hidden", true);
}

/// Lobiye ait anket/çark/film/İsim-Şehir durumu sonraki lobiye ya da odaya
/// taşınmasın.
pub fn reset_lobby_activities() {
    lvs::reset();
    poll::reset(true);
    wheel::reset();
    name_city::reset();
}

/// Odadan çıkış: bütün kartlar ve etkinlik oturumları kapanır. Hiçbir şey
/// yayınlamaz, lobi durumuna dokunmaz.
pub fn reset_room() {
    close_all_cards(false, None);
    uno::close_local();
    vampire::leave();
    whiteboard::reset();
    reset_lobby_activities();
}

/// Kapanan lobinin kendi ekranı da kapanır.
pub fn on_dead_lobby(act: &str) {
    match act {
        "vampire" => vampire::leave(),
        "uno" => uno::close_local(),
        _ => {}
    }
}

/// Lobi kuruculuğu bize geçti.
pub fn take_host(act: &str) {
    match act {
        "poll" => poll::take_over(),
        "vampire" => vampire::take_host(),
        "namecity" => name_city::take_host(),
        _ => {}
    }
}

/// Opens an activity programmatically: the per-activity launch button
/// (`#act-<id>`) runs the activity's own start-up logic.
pub fn launch(act: &str) {
    dom::click_id(&format!("act-{act}"));
}

/// Lobby join/create: set per-activity host/joined state before launching.
pub fn on_join_lobby(act: &str, host_id: &str, creating: bool) {
    match act {
        "uno" => uno::set_host(host_id, true),
        "wt" => watch_together::set_joined(true),
        "sb" => shared_browser::on_join_lobby(host_id, creating),
        _ => {}
    }
}

/// The host's lobby roster changed (join / leave request).
pub fn on_lobby_roster(act: &str) {
    if act == "vampire" {
        vampire::refresh_lobby_roster();
    }
}

/// Lobby host changed (list sync or promotion).
pub fn on_lobby_host(act: &str, host_id: &str) {
    match act {
        "uno" => uno::set_host(host_id, false),
        "sb" => shared_browser::set_host(host_id),
        _ => {}
    }
}

pub fn on_leave_lobby(act: &str) {
    match act {
        "uno" => {
            rtc::broadcast(json!({ "type": "uno-leave" }));
            uno::close_local();
        }
        "wt" => rtc::broadcast(json!({ "type": "wt-leave" })),
        "sb" => rtc::broadcast(json!({ "type": "sb-leave" })),
        "vampire" => vampire::leave(),
        _ => {}
    }
}

/// Lobby host: bring a peer that just joined our lobby up to date.
pub fn sync_lobby_joiner(act: &str, peer_id: &str) {
    match act {
        "uno" => uno::sync_new_peer(peer_id),
        "wt" => watch_together::sync_to(peer_id),
        "sb" => shared_browser::sync_to(peer_id),
        "poll" => {
            if let Some(p) = poll::sync_payload() {
                rtc::broadcast_to(peer_id, p);
            }
        }
        "wheel" => {
            let items = wheel::items();
            if !items.is_empty() {
                rtc::broadcast_to(peer_id, json!({ "type": "wheel_items", "items": items }));
                rtc::broadcast_to(peer_id, json!({ "type": "wheel_ready" }));
            }
        }
        "vampire" => vampire::sync_peer(peer_id),
        "namecity" => name_city::sync_peer(peer_id),
        "lvs" => {
            if let Some(m) = lvs::state_msg(false) {
                rtc::broadcast_to(peer_id, m);
            }
        }
        _ => {}
    }
}

/// A data channel just opened: late joiners get the activity open right now.
pub fn sync_new_peer(peer_id: &str, dc: &RtcDataChannel) {
    let send = |m: Value| {
        rtc::dc_send(dc, &m);
    };
    let act = active();
    // Lobideki etkinlik yalnız lobidekilere gider; yeni gelen katılınca alır.
    if state::with(|s| s.active_lobby_id.is_some()) && !matches!(act, Some("uno" | "wb")) {
        return;
    }
    match act {
        Some("wt") => {
            if let Some(vid) = watch_together::current_vid() {
                send(json!({ "type": "wt-load", "vid": vid }));
            }
        }
        Some("sb") => {
            for m in shared_browser::late_join_msgs() {
                send(m);
            }
        }
        Some("uno") => uno::sync_new_peer(peer_id),
        Some("poll") => {
            if let Some(p) = poll::sync_payload() {
                send(p);
            }
        }
        Some("wheel") => {
            let items = wheel::items();
            if !items.is_empty() {
                send(json!({ "type": "wheel_items", "items": items }));
                send(json!({ "type": "wheel_ready" }));
            }
        }
        Some("lvs") => {
            if let Some(m) = lvs::state_msg(true) {
                send(m);
            }
        }
        Some("wb") if state::my_id().as_str() < peer_id => whiteboard::sync_to(peer_id),
        _ => {}
    }
}

pub fn on_peer_left(peer_id: &str) {
    shared_browser::on_peer_left(peer_id);
    uno::on_peer_left(peer_id);
    vampire::on_peer_left(peer_id);
}

/// Routes activity data-channel messages (wt-/uno-/vv-/sb-/namecity-, poll,
/// lvs, wheel, activity_change).
pub fn handle_message(peer_id: &str, ty: &str, msg: &Value) {
    if ty.starts_with("wt-") {
        watch_together::handle_message(ty, msg);
    } else if ty.starts_with("uno-") {
        uno::handle_message(peer_id, msg);
    } else if ty.starts_with("vv-") {
        vampire::handle_message(msg, peer_id);
    } else if ty.starts_with("sb-") {
        shared_browser::handle_message(peer_id, msg);
    } else if ty.starts_with("namecity-") {
        name_city::handle_message(msg);
    } else {
        match ty {
            "activity_change" => {
                let act = msg["activity"].as_str().unwrap_or("none");
                close_all_cards(act == "none", None);
                open_simple(act);
            }
            "poll_start" | "poll_vote" | "poll_end" | "poll_reset" => poll::handle_message(ty, msg),
            "lvs_sync" => lvs::handle_sync(msg),
            t if t.starts_with("wheel_") => wheel::handle_message(t, msg),
            _ => {}
        }
    }
}

/// Opens one of the simple shared activities (poll / local video / wheel /
/// name-city) without broadcasting.
fn open_simple(act: &str) {
    match act {
        "poll" => crate::focus::open_card_focused("poll-card"),
        "lvs" => crate::focus::open_card_focused("lvs-card"),
        "wheel" => crate::focus::open_card_focused("wheel-card"),
        "namecity" => name_city::open(false),
        _ => {}
    }
}

/// Launch-button behaviour shared by poll / lvs / wheel: lobby guests only
/// open the card, everyone else announces the activity.
fn simple_launch(act: &str) {
    let guest = state::with(|s| s.active_lobby_id.is_some() && !s.is_lobby_host);
    close_all_cards(false, None);
    dom::class_id("activities-modal", "hidden", true);
    if !guest {
        rtc::broadcast(json!({ "type": "activity_change", "activity": act }));
    }
    open_simple(act);
}

/// Yayın yok: lobiden çıktıktan sonra gidiyor, yalnız lobi dışındakilerin
/// kartlarını kapatıyordu.
fn close_simple() {
    close_all_cards(true, None);
}

pub fn refresh_locale() {
    name_city::refresh_locale();
}

pub fn name_city_text(key: &str, vars: &[(&str, &dyn std::fmt::Display)]) -> String {
    name_city::text(key, vars)
}

pub fn init_ui() {
    whiteboard::init();
    watch_together::init();
    shared_browser::init();
    uno::init();
    vampire::init();
    for act in ["poll", "lvs", "wheel"] {
        dom::on_click(&format!("act-{act}"), move |_| simple_launch(act));
        dom::on_click(&format!("{act}-close"), |_| close_simple());
    }
    poll::init();
    lvs::init();
    wheel::init();
    name_city::init();
}
