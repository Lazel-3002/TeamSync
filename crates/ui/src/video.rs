//! Camera / screen video cards in the grid (port of renderer.js L7632-7787).

use crate::state::{self, Channel};
use crate::{dom, focus, volume};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement, HtmlVideoElement};

thread_local! {
    /// peerId → joined (the viewer clicked "join" on the screen card).
    static SCREEN_SHARES: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}

fn card_id(peer_id: &str, screen: bool) -> String {
    format!("vc-{peer_id}-{}", if screen { 's' } else { 'c' })
}

pub fn is_screen_joined(peer_id: &str) -> bool {
    SCREEN_SHARES.with(|m| m.borrow().get(peer_id).copied().unwrap_or(false))
}

pub fn clear_screen_shares() {
    SCREEN_SHARES.with(|m| m.borrow_mut().clear());
}

pub fn is_peer_screen_open(peer_id: &str) -> bool {
    let sharing = state::peer(peer_id).is_some_and(|p| p.borrow().sharing);
    sharing && is_screen_joined(peer_id) && dom::by_id(&card_id(peer_id, true)).is_some()
}

/// Card volume box; same structure for both channels, only `data-volchan`
/// and the label differ.
fn build_card_volume_box(peer_id: &str, chan: Channel) -> HtmlElement {
    let c = chan.name();
    let screen = chan == Channel::Screen;
    let vb = dom::create("div");
    vb.set_class_name(if screen { "vcard-vol vcard-vol-screen" } else { "vcard-vol" });
    if screen {
        vb.set_title("Ekran (sistem) sesi — mikrofondan bağımsız");
        let tag = dom::create_with("span", "vcard-vol-tag", &crate::shell::ui::icon("monitor", 14));
        let _ = vb.append_child(&tag);
    }
    let tag = |el: &HtmlElement, role: &str| {
        dom::set_attr(el, "data-volfor", peer_id);
        dom::set_attr(el, "data-volrole", role);
        dom::set_attr(el, "data-volchan", c);
    };
    let mute = dom::create_with("button", "vcard-vol-btn", "");
    tag(&mute, "icon");
    dom::set_attr(&mute, "type", "button");
    let slider: HtmlInputElement = dom::create("input").unchecked_into();
    slider.set_type("range");
    slider.set_class_name("vol-slider");
    slider.set_min("0");
    slider.set_max("200");
    slider.set_step("1");
    tag(&slider, "slider");
    let val = dom::create_with("span", "vcard-vol-val", "");
    tag(&val, "value");
    {
        let (p, s) = (peer_id.to_string(), slider.clone());
        dom::on_el(&slider, "input", move |_| {
            let v = s.value().parse::<f64>().unwrap_or(0.0);
            volume::set_user_volume_percent(&p, volume::quantize_percent(v), chan);
        });
    }
    {
        let p = peer_id.to_string();
        dom::on_el(&slider, "dblclick", move |e| {
            e.stop_propagation();
            volume::set_user_volume_percent(&p, 100.0, chan);
        });
    }
    {
        let p = peer_id.to_string();
        dom::on_el(&mute, "click", move |e| {
            e.stop_propagation();
            volume::toggle_peer_mute(&p, chan);
        });
    }
    dom::on_el(&slider, "click", |e| e.stop_propagation());
    dom::on_el(&vb, "click", |e| e.stop_propagation());
    let _ = vb.append_child(&mute);
    let _ = vb.append_child(&slider);
    let _ = vb.append_child(&val);
    vb
}

pub fn add_video_card(peer_id: &str, peer_name: &str, video: &HtmlVideoElement, is_screen: bool) {
    let id = card_id(peer_id, is_screen);
    if dom::by_id(&id).is_some() {
        return;
    }
    let card = dom::create("div");
    card.set_id(&id);
    card.set_class_name(if is_screen { "vcard screen" } else { "vcard" });
    let _ = card.append_child(video);
    video.set_autoplay(true);
    crate::js::set(video.as_ref(), "playsInline", true);
    // The person's audio comes ONLY from the peer's audio element; an
    // unmuted video would play them twice.
    video.set_muted(true);
    play(video);

    let lbl = dom::create_with("div", "vlbl", "");
    lbl.set_inner_html(&format!(r#"<span class="live"></span> {} {}"#, dom::esc(peer_name), if is_screen { "• Ekran" } else { "" }));
    let _ = card.append_child(&lbl);

    let remote = peer_id != "self";
    if remote {
        let actions = dom::create_with("div", "card-actions", "");
        let _ = actions.append_child(&build_card_volume_box(peer_id, Channel::Mic));
        if is_screen && state::peer(peer_id).is_some_and(|p| p.borrow().screen_audio) {
            let _ = actions.append_child(&build_card_volume_box(peer_id, Channel::Screen));
        }
        // "watching → one click to control": the button sits on the screen.
        if is_screen {
            let b = dom::create_with("button", "vcard-ctrl-btn", &format!("{} <span>Denetle</span>", crate::shell::ui::icon("mousePointer", 14)));
            dom::set_attr(&b, "type", "button");
            dom::set_attr(&b, "data-ctrl", peer_id);
            let p = peer_id.to_string();
            dom::on_el(&b, "click", move |e| {
                e.stop_propagation();
                if crate::control::active_host().as_deref() == Some(p.as_str()) {
                    dom::class_id("remote-modal", "hidden", false);
                    return;
                }
                crate::control::request_control(&p);
            });
            let _ = actions.append_child(&b);
        }
        let _ = card.append_child(&actions);
    }

    focus::make_card_focusable(&card);
    if let Some(g) = dom::by_id("grid") {
        let _ = g.append_child(&card);
    }
    crate::users::update_empty_grid();
    if remote {
        volume::sync_peer_volume_controls(peer_id, None);
        crate::users::update_control_request_button(peer_id);
    }

    if is_screen && remote {
        let joined = SCREEN_SHARES.with(|m| *m.borrow_mut().entry(peer_id.to_string()).or_insert(false));
        if !joined {
            video.set_muted(true);
            let (p, c, v, cid) = (peer_id.to_string(), card.clone(), video.clone(), id.clone());
            focus::show_inactive_overlay(&id, "Ekran Paylaşımı", move || {
                SCREEN_SHARES.with(|m| m.borrow_mut().insert(p.clone(), true));
                focus::remove_inactive_overlay(&cid);
                crate::users::update_control_request_button(&p);
                if focus::focused().is_none() {
                    focus::toggle_focus(&c);
                }
                play(&v);
            });
        } else {
            crate::users::update_control_request_button(peer_id);
            if focus::focused().is_none() {
                focus::toggle_focus(&card);
            }
        }
    }
}

fn play(v: &HtmlVideoElement) {
    if let Ok(p) = v.play() {
        dom::spawn(async move {
            if let Err(e) = wasm_bindgen_futures::JsFuture::from(p).await {
                crate::warn!("video play failed: {}", crate::js::js_err(e));
            }
        });
    }
}

pub fn remove_video_card(peer_id: &str, is_screen: bool) {
    if let Some(el) = dom::by_id(&card_id(peer_id, is_screen)) {
        if focus::focused().as_ref() == Some(&el) {
            focus::exit_focus();
        }
        el.remove();
    }
    if is_screen && peer_id != "self" {
        SCREEN_SHARES.with(|m| m.borrow_mut().remove(peer_id));
        crate::users::update_control_request_button(peer_id);
    }
    crate::users::update_empty_grid();
}
