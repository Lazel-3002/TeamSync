//! Remote control (port of renderer.js L11689-12188).
//!
//! Viewer side: `active_control` = host id; the remote modal shows the shared
//! screen, a black preview cursor, and once taken over, input events.
//! Host side: `controlled_by` = viewer id; input is injected natively
//! (`remote_input`). Request flow and "offer control" flow both end in
//! `grant_control_to`.

use crate::i18n::{t, tv};
use crate::{bridge, dom, rtc, state, toast, users, volume};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlImageElement, HtmlVideoElement, MouseEvent};

const REQ_TIMEOUT_MS: i32 = 30_000;

#[derive(Clone, Copy, Default)]
struct Point {
    x: f64,
    y: f64,
    ox: f64,
    oy: f64,
}

#[derive(Default)]
struct Viewer {
    pointer_active: bool,
    owner_confirmed: bool,
    pending_takeover: Option<(f64, f64)>,
    last_point: Option<Point>,
    pressed_buttons: HashSet<i16>,
    pressed_keys: HashSet<String>,
    last_move_sent: f64,
}

thread_local! {
    static V: RefCell<Viewer> = RefCell::new(Viewer::default());
    static REQ_TIMER: dom::Timer = const { dom::Timer::new() };
    static OFFER_TIMER: dom::Timer = const { dom::Timer::new() };
    static OFFER_NOTE_TIMER: dom::Timer = const { dom::Timer::new() };
    static BOUND: Cell<bool> = const { Cell::new(false) };
}

pub fn active_host() -> Option<String> {
    state::with(|s| s.active_control.clone())
}

fn controlled_by() -> Option<String> {
    state::with(|s| s.controlled_by.clone())
}

// ------------------------------------------------------------- requests

pub fn request_control(peer_id: &str) -> bool {
    let sharing = state::peer(peer_id).is_some_and(|p| p.borrow().sharing);
    if !sharing {
        toast::warn(&t("toast.controlOnlyWhileSharing"));
        return false;
    }
    if !crate::video::is_peer_screen_open(peer_id) {
        toast::warn(&t("toast.controlReqNeedsShare"));
        return false;
    }
    if !channel_open(peer_id) {
        return false;
    }
    rtc::broadcast_to(peer_id, json!({ "type": "ctrl-req", "reqId": format!("req-{}", dom::now() as i64) }));
    toast::info(&t("toast.controlReqSent"));
    true
}

/// Denetim paketleri yalnız eşin kendi veri kanalından gider; kanal kapalıyken
/// istek sessizce kaybolurdu.
fn channel_open(peer_id: &str) -> bool {
    let open = rtc::dc_open(peer_id);
    if !open {
        toast::warn(&t("toast.controlNoChannel"));
    }
    open
}

/// Yeni bir denetim oturumunun önündeki engel (`ctrl-res` reddinin nedeni).
fn session_refusal() -> Option<&'static str> {
    let (sharing, controlled) = state::with(|s| (s.is_sharing, s.controlled_by.is_some()));
    if !sharing {
        Some("not-sharing")
    } else if controlled {
        Some("busy")
    } else if !crate::screen::shares_whole_screen() {
        // Fare konumu ekranın tamamına uygulanır: tek pencere paylaşılırken
        // tıklamalar o pencerenin dışına düşerdi.
        Some("window")
    } else {
        None
    }
}

fn reject_request(peer_id: &str, req_id: &Value, reason: &str) {
    rtc::broadcast_to(peer_id, json!({ "type": "ctrl-res", "accepted": false, "reqId": req_id, "reason": reason }));
}

fn restart_bar(id: &str) {
    if let Some(bar) = dom::by_id(id) {
        dom::set_style(&bar, "transition", "none");
        dom::set_style(&bar, "width", "100%");
        let _ = bar.offset_width();
        dom::set_style(&bar, "transition", &format!("width {REQ_TIMEOUT_MS}ms linear"));
        dom::set_style(&bar, "width", "0%");
    }
}

/// Incoming request: a corner card (not a blocking modal); auto-deny in 30 s.
fn show_control_modal(peer_id: &str, name: &str, req_id: &Value) {
    let pending = state::with(|s| s.pending_control_req.is_some());
    if let Some(reason) = session_refusal().or_else(|| pending.then_some("busy")) {
        reject_request(peer_id, req_id, reason);
        if reason == "window" {
            toast::info(&tv("toast.controlReqWhileWindow", &[("name", &name)]));
        }
        return;
    }
    state::with_mut(|s| s.pending_control_req = Some(json!({ "peerId": peer_id, "reqId": req_id })));
    dom::set_text_id("ctrl-text", &tv("control.requestText", &[("name", &name)]));
    dom::class_id("ctrl-modal", "hidden", false);
    restart_bar("ctrl-timer-bar");
    REQ_TIMER.with(|tm| {
        tm.set(REQ_TIMEOUT_MS, || {
            REQ_TIMER.with(|t| t.fired());
            if let Some(r) = state::with(|s| s.pending_control_req.clone()) {
                reject_request(r["peerId"].as_str().unwrap_or(""), &r["reqId"], "timeout");
            }
            close_ctrl_modal();
        })
    });
}

pub fn close_ctrl_modal() {
    REQ_TIMER.with(|t| t.clear());
    dom::class_id("ctrl-modal", "hidden", true);
    state::with_mut(|s| s.pending_control_req = None);
}

/// Eş odadan ayrıldı: bekleyen isteğinin kartı kapanır; açık kalsa "Kabul"
/// olmayan birine denetim verirdi.
pub fn drop_request_of(peer_id: &str) {
    if state::with(|s| s.pending_control_req.as_ref().is_some_and(|r| r["peerId"] == peer_id)) {
        close_ctrl_modal();
    }
}

/// The single place a control session starts on the host side.
fn grant_control_to(peer_id: &str, req_id: &Value) {
    state::with_mut(|s| {
        s.controlled_by = Some(peer_id.to_string());
        s.control_owner = "host".into();
    });
    rtc::broadcast_to(peer_id, json!({ "type": "ctrl-res", "accepted": true, "reqId": req_id }));
    bridge::set_remote_control(true);
    dom::spawn(async {
        bridge::set_control_owner("host").await;
    });
    update_host_control_pill();
    dom::class_id("ctrl-active-pill", "hidden", false);
}

// ---------------------------------------------------------------- offers

pub fn offer_control(peer_id: &str) -> bool {
    let Some(p) = state::peer(peer_id) else { return false };
    let (sharing, controlled, pending) = state::with(|s| (s.is_sharing, s.controlled_by.is_some(), s.pending_control_offer.is_some()));
    if !sharing {
        toast::warn(&t("toast.controlGrantNeedsShare"));
        return false;
    }
    if controlled {
        toast::warn(&t("toast.controlInUse"));
        return false;
    }
    if pending {
        toast::warn(&t("toast.controlOfferPending"));
        return false;
    }
    if !crate::screen::shares_whole_screen() {
        toast::warn(&t("toast.controlNeedsFullScreen"));
        return false;
    }
    if !channel_open(peer_id) {
        return false;
    }
    let req_id = format!("offer-{}", dom::now() as i64);
    state::with_mut(|s| s.pending_control_offer = Some((peer_id.to_string(), req_id.clone())));
    rtc::broadcast_to(peer_id, json!({ "type": "ctrl-offer", "reqId": req_id }));
    let name = volume::display_name(peer_id, &p.borrow().name);
    toast::info(&format!("{name} {}", t("toast.controlOfferedTo")));
    let pid = peer_id.to_string();
    OFFER_TIMER.with(|tm| {
        tm.set(REQ_TIMEOUT_MS, move || {
            OFFER_TIMER.with(|t| t.fired());
            if state::with(|s| s.pending_control_offer.as_ref().is_some_and(|(_, r)| *r == req_id)) {
                rtc::broadcast_to(&pid, json!({ "type": "ctrl-offer-cancel", "reqId": req_id }));
                clear_control_offer();
                toast::warn(&t("toast.controlOfferNoResponse"));
            }
        })
    });
    true
}

pub fn clear_control_offer() {
    OFFER_TIMER.with(|t| t.clear());
    state::with_mut(|s| s.pending_control_offer = None);
}

fn show_control_offer_note(peer_id: &str, name: &str, req_id: &str) -> bool {
    if dom::by_id("ctrl-offer-modal").is_none() {
        return false;
    }
    state::with_mut(|s| s.incoming_control_offer = Some((peer_id.to_string(), req_id.to_string())));
    dom::set_text_id("ctrl-offer-text", &tv("control.offerText", &[("name", &name)]));
    dom::class_id("ctrl-offer-modal", "hidden", false);
    restart_bar("ctrl-offer-timer-bar");
    OFFER_NOTE_TIMER.with(|tm| {
        tm.set(REQ_TIMEOUT_MS, || {
            OFFER_NOTE_TIMER.with(|t| t.fired());
            if let Some((p, r)) = state::with(|s| s.incoming_control_offer.clone()) {
                rtc::broadcast_to(&p, json!({ "type": "ctrl-offer-res", "accepted": false, "reqId": r, "reason": "timeout" }));
            }
            close_ctrl_offer_note();
        })
    });
    true
}

pub fn close_ctrl_offer_note() {
    OFFER_NOTE_TIMER.with(|t| t.clear());
    dom::class_id("ctrl-offer-modal", "hidden", true);
    state::with_mut(|s| s.incoming_control_offer = None);
}

fn update_host_control_pill() {
    let Some(by) = controlled_by() else { return };
    let name = state::peer(&by).map(|p| volume::display_name(&by, &p.borrow().name)).unwrap_or_else(|| t("control.otherUser"));
    let remote = state::with(|s| s.control_owner == "remote");
    dom::set_text_id("ctrl-pill-text", &tv(if remote { "control.pillRemote" } else { "control.pillHost" }, &[("name", &name)]));
}

async fn set_host_control_owner(owner: &str, peer_id: &str, notify: bool) {
    if controlled_by().as_deref() != Some(peer_id) {
        return;
    }
    let req = if owner == "remote" { "remote" } else { "host" };
    let result = bridge::set_control_owner(req).await;
    let now = if result["owner"] == "remote" { "remote" } else { "host" };
    state::with_mut(|s| s.control_owner = now.into());
    update_host_control_pill();
    if notify {
        rtc::broadcast_to(peer_id, json!({ "type": "ctrl-owner", "owner": now, "hostPoint": result.get("hostPoint").cloned().unwrap_or(Value::Null) }));
    }
}

/// Host side: end the permission (pill "Stop", or the viewer's revoke).
pub fn stop_being_controlled(notify: bool) {
    if let Some(by) = controlled_by().filter(|_| notify) {
        rtc::broadcast_to(&by, json!({ "type": "ctrl-revoke" }));
    }
    state::with_mut(|s| {
        s.controlled_by = None;
        s.control_owner = "host".into();
    });
    bridge::set_remote_control(false);
    dom::class_id("ctrl-active-pill", "hidden", true);
}

/// Onaylanan istek ya da teklif: engel yoksa oturum başlar.
fn answer_with_session(peer_id: &str, req_id: &Value) {
    match session_refusal() {
        Some(reason) => {
            reject_request(peer_id, req_id, reason);
            if reason == "window" {
                toast::warn(&t("toast.controlNeedsFullScreen"));
            }
        }
        None => grant_control_to(peer_id, req_id),
    }
}

/// Screen share ended: pending requests/offers and the session drop too.
pub fn on_share_stopped() {
    if let Some(r) = state::with(|s| s.pending_control_req.clone()) {
        reject_request(r["peerId"].as_str().unwrap_or(""), &r["reqId"], "not-sharing");
        close_ctrl_modal();
    }
    if let Some((p, r)) = state::with(|s| s.pending_control_offer.clone()) {
        rtc::broadcast_to(&p, json!({ "type": "ctrl-offer-cancel", "reqId": r }));
        clear_control_offer();
    }
    if controlled_by().is_some() {
        stop_being_controlled(true);
    }
}

/// Viewer side: close the remote window.
pub fn close_active_control_session(notify_host: bool) {
    let former = active_host();
    if let Some(h) = former.as_ref().filter(|_| notify_host) {
        rtc::broadcast_to(h, json!({ "type": "ctrl-revoke" }));
    }
    V.with(|v| v.borrow_mut().owner_confirmed = false);
    set_remote_pointer_active(false);
    set_host_passive_pointer(None, false);
    dom::class_id("remote-modal", "hidden", true);
    state::with_mut(|s| s.active_control = None);
    bridge::set_remote_control(false);
    if let Some(h) = former {
        users::update_control_request_button(&h);
    }
}

// ------------------------------------------------------------- viewer UI

fn remote_vid() -> Option<HtmlVideoElement> {
    dom::by_id_as("remote-vid")
}
fn remote_wrap() -> Option<HtmlElement> {
    remote_vid().and_then(|v| dom::closest_el(&v, ".rwrap"))
}

fn safe_cursor_avatar(v: &str) -> Option<String> {
    if v.len() > 2_000_000 {
        return None;
    }
    // Kendi resmim P2P tanımlayıcısıysa çizilebilir adresine çözülür.
    if crate::profile_media::is_ref(v) {
        return Some(crate::util::safe_avatar_url(v)).filter(|u| !u.is_empty());
    }
    let head = v.chars().take(11).collect::<String>().to_ascii_lowercase();
    (head.starts_with("http://") || head.starts_with("https://") || head.starts_with("data:image/")).then(|| v.to_string())
}

fn set_authorized_cursor_profile(name: &str, avatar: Option<&str>) {
    let initial = name.trim().chars().next().map(|c| crate::util::tr_upper(c)).unwrap_or_else(|| "K".into());
    dom::set_text_id("remote-pointer-avatar-fallback", &initial);
    if let Some(img) = dom::by_id_as::<HtmlImageElement>("remote-pointer-avatar") {
        match avatar.and_then(safe_cursor_avatar) {
            Some(a) => img.set_src(&a),
            None => {
                let _ = img.remove_attribute("src");
            }
        }
    }
}

fn send_ctrl_event(ev: Value) {
    if let Some(h) = active_host() {
        rtc::broadcast_to(&h, json!({ "type": "ctrl-event", "event": ev }));
    }
}

/// Uzakta basılı kalan düğme ve tuşları bırakır.
fn release_remote_pressed_input() {
    let (active, last, buttons, keys) = V.with(|v| {
        let mut v = v.borrow_mut();
        (v.pointer_active, v.last_point, std::mem::take(&mut v.pressed_buttons), std::mem::take(&mut v.pressed_keys))
    });
    if active && active_host().is_some() {
        if let Some(p) = last {
            for b in buttons {
                send_ctrl_event(json!({ "type": "mouseup", "x": p.x, "y": p.y, "button": b }));
            }
        }
        for k in keys {
            send_ctrl_event(json!({ "type": "keyup", "key": k }));
        }
    }
}

fn set_remote_pointer_active(active: bool) {
    let next = active && active_host().is_some();
    if !next {
        release_remote_pressed_input();
    }
    V.with(|v| {
        let mut v = v.borrow_mut();
        v.pointer_active = next;
        v.pressed_buttons.clear();
        v.pressed_keys.clear();
    });
    dom::class_id("remote-pointer", "active", next);
    dom::class_id("remote-control-state", "active", next);
    // İzleme metinlerinin çevirisi tüm dillerde sözlükte (legacy) var.
    dom::set_text_id("remote-control-state-text", &if next { t("control.stateActive") } else { "İzleme modu — kontrol için tıklayın".into() });
    dom::set_text_id(
        "remote-control-help",
        &if next { t("control.helpActive") } else { "Siyah imleci hareket ettirin. Kontrolü almak için ekrana tıklayın; bırakmak için ESC.".into() },
    );
}

/// The rendered picture inside the element (object-fit: contain letterboxes).
fn picture_rect(v: &HtmlVideoElement) -> (f64, f64, f64, f64) {
    let r = dom::rect(v);
    let sw = if v.video_width() > 0 { v.video_width() as f64 } else { r.width() };
    let sh = if v.video_height() > 0 { v.video_height() as f64 } else { r.height() };
    let scale = (r.width() / sw).min(r.height() / sh);
    let (pw, ph) = (sw * scale, sh * scale);
    (r.left() + (r.width() - pw) / 2.0, r.top() + (r.height() - ph) / 2.0, pw, ph)
}

fn set_host_passive_pointer(point: Option<&Value>, visible: bool) {
    let Some(el) = dom::by_id("host-passive-pointer") else { return };
    let overlay = (|| {
        let p = point?;
        let v = remote_vid()?;
        if v.video_width() == 0 || v.video_height() == 0 {
            return None;
        }
        let (l, tp, w, h) = picture_rect(&v);
        let wrap = remote_wrap()?;
        let wr = dom::rect(&wrap);
        let x = p["x"].as_f64()?.clamp(0.0, 1.0);
        let y = p["y"].as_f64()?.clamp(0.0, 1.0);
        Some((l - wr.left() + x * w, tp - wr.top() + y * h))
    })();
    match overlay.filter(|_| visible) {
        Some((x, y)) => {
            dom::set_style(&el, "transform", &format!("translate3d({}px, {}px, 0)", x - 3.0, y - 3.0));
            dom::add_class(&el, "visible");
        }
        None => dom::remove_class(&el, "visible"),
    }
}

fn video_point(e: &MouseEvent) -> Option<Point> {
    let v = remote_vid()?;
    let (l, tp, w, h) = picture_rect(&v);
    let lx = e.client_x() as f64 - l;
    let ly = e.client_y() as f64 - tp;
    if lx < 0.0 || ly < 0.0 || lx > w || ly > h {
        return None;
    }
    let wrap = remote_wrap()?;
        let wr = dom::rect(&wrap);
    Some(Point { x: (lx / w).clamp(0.0, 1.0), y: (ly / h).clamp(0.0, 1.0), ox: e.client_x() as f64 - wr.left(), oy: e.client_y() as f64 - wr.top() })
}

fn position_pointer(p: Point) {
    V.with(|v| v.borrow_mut().last_point = Some(p));
    if let Some(el) = dom::by_id("remote-pointer") {
        dom::set_style(&el, "transform", &format!("translate3d({}px, {}px, 0)", p.ox - 3.0, p.oy - 3.0));
        dom::add_class(&el, "visible");
    }
}

/// Throttled to one move per 16 ms.
fn send_remote_move(p: Point) {
    let Some(host) = active_host() else { return };
    let now = dom::now();
    let (active, confirmed) = V.with(|v| {
        let mut v = v.borrow_mut();
        if now - v.last_move_sent < 16.0 {
            return (None, false);
        }
        v.last_move_sent = now;
        (Some(v.pointer_active), v.owner_confirmed)
    });
    let Some(active) = active else { return };
    rtc::broadcast_to(&host, json!({ "type": "ctrl-pointer", "point": { "x": p.x, "y": p.y } }));
    if active && confirmed {
        send_ctrl_event(json!({ "type": "mousemove", "x": p.x, "y": p.y }));
    } else if active {
        V.with(|v| v.borrow_mut().pending_takeover = Some((p.x, p.y)));
    }
}

fn input_live() -> bool {
    active_host().is_some() && V.with(|v| {
        let v = v.borrow();
        v.pointer_active && v.owner_confirmed
    })
}

fn webview_focused() -> bool {
    dom::active_element().is_some_and(|a| a.tag_name() == "WEBVIEW")
}

/// One-time listeners for the control UI (pill, request/offer cards, remote modal).
pub fn bind() {
    if BOUND.with(|b| b.replace(true)) {
        return;
    }
    dom::on_click("ctrl-accept", |_| {
        if let Some(r) = state::with(|s| s.pending_control_req.clone()) {
            let pid = r["peerId"].as_str().unwrap_or("").to_string();
            // İsteyen bu arada ayrıldıysa hayalet bir kimliğe denetim verilmez.
            if state::peer(&pid).is_some() {
                answer_with_session(&pid, &r["reqId"]);
            }
        }
        close_ctrl_modal();
    });
    dom::on_click("ctrl-deny", |_| {
        if let Some(r) = state::with(|s| s.pending_control_req.clone()) {
            reject_request(r["peerId"].as_str().unwrap_or(""), &r["reqId"], "denied");
        }
        close_ctrl_modal();
    });
    dom::on_click("ctrl-offer-accept", |_| {
        let offer = state::with(|s| s.incoming_control_offer.clone());
        close_ctrl_offer_note();
        if let Some((p, r)) = offer {
            rtc::broadcast_to(&p, json!({ "type": "ctrl-offer-res", "accepted": true, "reqId": r }));
        }
    });
    dom::on_click("ctrl-offer-deny", |_| {
        let offer = state::with(|s| s.incoming_control_offer.clone());
        close_ctrl_offer_note();
        if let Some((p, r)) = offer {
            rtc::broadcast_to(&p, json!({ "type": "ctrl-offer-res", "accepted": false, "reqId": r, "reason": "denied" }));
        }
    });
    dom::on_click("ctrl-pill-stop", |_| stop_being_controlled(true));
    dom::on_click("remote-stop", |_| close_active_control_session(true));

    // Safety kill switch (Ctrl+X twice, handled natively even unfocused).
    bridge::listen("remote-control-killed", |_| {
        if controlled_by().is_some() {
            stop_being_controlled(true);
            toast::info(&t("toast.controlEndedShortcut"));
        }
    });
    bridge::listen_json::<Value, _>("local-control-takeover", |data| {
        let Some(by) = controlled_by() else { return };
        state::with_mut(|s| s.control_owner = "host".into());
        update_host_control_pill();
        rtc::broadcast_to(&by, json!({ "type": "ctrl-owner", "owner": "host", "hostPoint": data.get("hostPoint").cloned().unwrap_or(Value::Null) }));
    });

    // Odak kaybolunca (Alt+Tab, bildirim) bırakma olayı buraya hiç gelmez;
    // uzaktaki bilgisayarda Alt / Ctrl / fare düğmesi basılı kalırdı.
    dom::on_el(dom::window().as_ref(), "blur", |_| release_remote_pressed_input());

    if let Some(img) = dom::by_id("remote-pointer-avatar") {
        let i2 = img.clone();
        dom::on_el(&img, "error", move |_| {
            let _ = i2.remove_attribute("src");
        });
    }
    let Some(vid) = remote_vid() else { return };
    let me = |e: &web_sys::Event| e.dyn_ref::<MouseEvent>().cloned();
    dom::on_el(&vid, "mouseenter", move |e| {
        if let Some(p) = me(&e).and_then(|m| video_point(&m)) {
            position_pointer(p);
        }
    });
    dom::on_el(&vid, "mouseleave", |_| dom::class_id("remote-pointer", "visible", false));
    dom::on_el(&vid, "mousemove", move |e| match me(&e).and_then(|m| video_point(&m)) {
        Some(p) => {
            position_pointer(p);
            send_remote_move(p);
        }
        None => dom::class_id("remote-pointer", "visible", false),
    });
    dom::on_el(&vid, "mousedown", move |e| {
        let Some(m) = me(&e) else { return };
        let Some(p) = video_point(&m) else { return };
        if !input_live() {
            return;
        }
        e.prevent_default();
        V.with(|v| v.borrow_mut().pressed_buttons.insert(m.button()));
        send_ctrl_event(json!({ "type": "mousedown", "x": p.x, "y": p.y, "button": m.button() }));
    });
    dom::on_el(&vid, "mouseup", move |e| {
        let Some(m) = me(&e) else { return };
        let Some(p) = video_point(&m) else { return };
        if !input_live() || !V.with(|v| v.borrow_mut().pressed_buttons.remove(&m.button())) {
            return;
        }
        e.prevent_default();
        send_ctrl_event(json!({ "type": "mouseup", "x": p.x, "y": p.y, "button": m.button() }));
    });
    dom::on_el(dom::document().as_ref(), "mouseup", move |e| {
        let Some(m) = me(&e) else { return };
        let last = V.with(|v| {
            let mut v = v.borrow_mut();
            if !v.pointer_active || !v.pressed_buttons.remove(&m.button()) {
                return None;
            }
            v.last_point
        });
        if let Some(p) = last {
            send_ctrl_event(json!({ "type": "mouseup", "x": p.x, "y": p.y, "button": m.button() }));
        }
    });
    dom::on_el(&vid, "click", move |e| {
        let Some(m) = me(&e) else { return };
        if V.with(|v| v.borrow().pointer_active) || m.button() != 0 {
            return;
        }
        let Some(p) = video_point(&m) else { return };
        let Some(host) = active_host() else { return };
        e.prevent_default();
        // Activation only takes control; it must not click remotely. Moving
        // aligns the real cursor with the black preview cursor.
        V.with(|v| {
            let mut v = v.borrow_mut();
            v.pending_takeover = Some((p.x, p.y));
            v.owner_confirmed = false;
        });
        set_remote_pointer_active(true);
        rtc::broadcast_to(&host, json!({ "type": "ctrl-takeover", "point": { "x": p.x, "y": p.y } }));
    });
    dom::on_passive(vid.as_ref(), "wheel", false, |e: web_sys::Event| {
        e.prevent_default();
        if input_live() {
            if let Some(w) = e.dyn_ref::<web_sys::WheelEvent>() {
                send_ctrl_event(json!({ "type": "scroll", "deltaX": w.delta_x(), "deltaY": w.delta_y() }));
            }
        }
    });
    dom::on_el(&vid, "contextmenu", |e| e.prevent_default());

    dom::on_el(dom::document().as_ref(), "keydown", |e| {
        if webview_focused() {
            return;
        }
        let Some(k) = dom::as_kb(&e) else { return };
        let active = V.with(|v| v.borrow().pointer_active);
        if k.key() == "Escape" && active {
            if let Some(h) = active_host() {
                e.prevent_default();
                rtc::broadcast_to(&h, json!({ "type": "ctrl-release" }));
                V.with(|v| v.borrow_mut().owner_confirmed = false);
                set_remote_pointer_active(false);
                set_host_passive_pointer(None, false);
                return;
            }
        }
        if input_live() && !k.repeat() {
            e.prevent_default();
            V.with(|v| v.borrow_mut().pressed_keys.insert(k.key()));
            send_ctrl_event(json!({ "type": "keydown", "key": k.key() }));
        }
    });
    dom::on_el(dom::document().as_ref(), "keyup", |e| {
        if webview_focused() {
            return;
        }
        let Some(k) = dom::as_kb(&e) else { return };
        if input_live() {
            e.prevent_default();
            V.with(|v| v.borrow_mut().pressed_keys.remove(&k.key()));
            send_ctrl_event(json!({ "type": "keyup", "key": k.key() }));
        }
    });
}

// ------------------------------------------------------------- messages

pub fn handle_message(peer_id: &str, peer_name: &str, ty: &str, msg: &Value) {
    let shown = volume::display_name(peer_id, peer_name);
    let req_id = msg.get("reqId").cloned().unwrap_or(Value::Null);
    match ty {
        "ctrl-req" => show_control_modal(peer_id, &shown, &req_id),
        "ctrl-res" => {
            if msg["accepted"].as_bool().unwrap_or(false) {
                let Some(p) = state::peer(peer_id) else { return };
                if !p.borrow().sharing {
                    toast::warn(&t("toast.controlStartFailedNoShare"));
                    return;
                }
                state::with_mut(|s| {
                    s.active_control = Some(peer_id.to_string());
                    s.control_owner = "host".into();
                });
                V.with(|v| v.borrow_mut().owner_confirmed = false);
                set_remote_pointer_active(false);
                set_host_passive_pointer(None, false);
                let (name, avatar) = state::with(|s| (s.my_name.clone(), s.my_avatar.clone()));
                set_authorized_cursor_profile(&name, avatar.as_deref());
                dom::set_text_id("remote-name", &tv("control.desktopOf", &[("name", &shown)]));
                dom::class_id("remote-modal", "hidden", false);
                let src = p.borrow().video_el.as_ref().and_then(|v| v.src_object());
                if let (Some(src), Some(rv)) = (src, remote_vid()) {
                    rv.set_src_object(Some(&src));
                }
                users::update_control_request_button(peer_id);
            } else {
                let key = match msg["reason"].as_str() {
                    Some("not-sharing") => "toast.controlReqFailedNoShare",
                    Some("busy") => "toast.controlReqFailedBusy",
                    Some("window") => "toast.controlReqFailedWindow",
                    _ => "toast.controlReqRejected",
                };
                toast::warn(&t(key));
            }
        }
        "ctrl-revoke" => {
            // Both directions: the controller gave up, or the host stopped.
            if controlled_by().as_deref() == Some(peer_id) {
                stop_being_controlled(false);
                toast::info(&t("toast.remoteControlEnded"));
            }
            if active_host().as_deref() == Some(peer_id) {
                close_active_control_session(false);
                toast::info(&t("toast.remoteControlPermissionRemoved"));
            }
        }
        "ctrl-pointer" => {
            if controlled_by().as_deref() == Some(peer_id) && msg["point"].is_object() {
                let avatar = state::peer(peer_id).and_then(|p| p.borrow().avatar.clone());
                bridge::update_control_pointer(&json!({
                    "x": msg["point"]["x"], "y": msg["point"]["y"], "label": shown, "avatar": avatar
                }));
            }
        }
        "ctrl-takeover" | "ctrl-release" => {
            if controlled_by().as_deref() == Some(peer_id) {
                let owner = if ty == "ctrl-takeover" { "remote" } else { "host" };
                let pid = peer_id.to_string();
                dom::spawn(async move { set_host_control_owner(owner, &pid, true).await });
            }
        }
        "ctrl-owner" => {
            if active_host().as_deref() == Some(peer_id) {
                let remote = msg["owner"] == "remote";
                state::with_mut(|s| s.control_owner = if remote { "remote" } else { "host" }.into());
                V.with(|v| v.borrow_mut().owner_confirmed = remote);
                set_remote_pointer_active(remote);
                set_host_passive_pointer(msg.get("hostPoint"), remote);
                let pending = V.with(|v| v.borrow_mut().pending_takeover.take());
                if let Some((x, y)) = pending.filter(|_| remote) {
                    send_ctrl_event(json!({ "type": "mousemove", "x": x, "y": y }));
                }
            }
        }
        "ctrl-offer" => {
            // The sharer offers control unasked; the viewer must accept.
            let sharing = state::peer(peer_id).is_some_and(|p| p.borrow().sharing);
            let busy = state::with(|s| s.active_control.is_some() || s.incoming_control_offer.is_some());
            if !sharing {
                rtc::broadcast_to(peer_id, json!({ "type": "ctrl-offer-res", "accepted": false, "reqId": req_id, "reason": "not-sharing" }));
            } else if busy {
                rtc::broadcast_to(peer_id, json!({ "type": "ctrl-offer-res", "accepted": false, "reqId": req_id, "reason": "busy" }));
            } else {
                show_control_offer_note(peer_id, &shown, req_id.as_str().unwrap_or(""));
            }
        }
        "ctrl-offer-cancel" => {
            if state::with(|s| s.incoming_control_offer.as_ref().is_some_and(|(p, _)| p == peer_id)) {
                close_ctrl_offer_note();
                toast::info(&t("toast.controlOfferWithdrawn"));
            }
        }
        "ctrl-offer-res" => {
            if !state::with(|s| s.pending_control_offer.as_ref().is_some_and(|(p, _)| p == peer_id)) {
                return;
            }
            clear_control_offer();
            if !msg["accepted"].as_bool().unwrap_or(false) {
                toast::warn(&t(if msg["reason"] == "busy" { "toast.controlOfferBusy" } else { "toast.controlOfferRejected" }));
                return;
            }
            // Same ctrl-res path as the request flow: no parallel system.
            answer_with_session(peer_id, &req_id);
        }
        "ctrl-event" => {
            // The host validates against controlled_by (not active_control).
            if controlled_by().as_deref() == Some(peer_id) && state::with(|s| s.control_owner == "remote") {
                bridge::send_remote_input(&msg["event"]);
            }
        }
        _ => {}
    }
}
