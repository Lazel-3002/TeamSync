//! Microphone state, push-to-talk and deafen (port of renderer.js
//! L11456-11507 and the mic/deaf handlers of bindUI).

use crate::i18n::t;
use crate::{bridge, dom, rtc, sounds, state, toast, users};
use serde_json::json;
use std::cell::Cell;
use wasm_bindgen::JsCast;
use web_sys::MediaStreamTrack;

thread_local! {
    static PRE_DEAFEN_MIC: Cell<bool> = const { Cell::new(false) };
}

fn set_audio_tracks(s: &web_sys::MediaStream, on: bool) {
    for t in s.get_audio_tracks().iter() {
        if let Ok(t) = t.dyn_into::<MediaStreamTrack>() {
            t.set_enabled(on);
        }
    }
}

/// The user's own preference (self-mute). A founder mute does not overwrite
/// it, so lifting the mute restores whatever the user had chosen.
pub fn set_mic_enabled(on: bool) {
    state::with_mut(|s| s.self_mic_on = on);
    apply_mic_state();
}

/// effective = self preference && !server mute.
pub fn apply_mic_state() {
    let (active, local) = state::with_mut(|s| {
        s.mic_enabled = s.self_mic_on && !s.server_muted;
        (s.mic_enabled, s.local_stream.clone())
    });
    if let Some(l) = local {
        set_audio_tracks(&l, active);
    }
    if let Some(r) = crate::audio::raw_mic_stream() {
        set_audio_tracks(&r, active);
    }
    if let Some(b) = dom::by_id("mic") {
        dom::toggle_class(&b, "off", !active);
    }
    rtc::broadcast(json!({ "type": "state", "mic": active }));
    users::update_user_ui("self");
}

pub fn on_mic_button() {
    let (server_muted, founder) = state::with(|s| (s.server_muted, s.is_room_founder));
    if server_muted {
        // A founder may lift their own mute (e.g. muted, then made founder).
        if founder {
            let me = state::with_mut(|s| {
                s.server_muted = false;
                let me = s.my_id.clone();
                s.server_muted_ids.remove(&me);
                me
            });
            rtc::broadcast(json!({ "type": "force_unmute", "targetId": me }));
            apply_mic_state();
            sounds::play("on");
            toast::ok(&t("toast.selfUnmuted"));
            return;
        }
        toast::danger(&t("toast.mutedByFounderCannotUnmute"));
        return;
    }
    if state::with(|s| s.ptt_mode) {
        apply_ptt_mode(false);
    }
    if state::with(|s| s.deafened) {
        PRE_DEAFEN_MIC.with(|c| c.set(true));
        dom::click_id("deaf");
        return;
    }
    let on = !state::with(|s| s.mic_enabled);
    set_mic_enabled(on);
    sounds::play(if on { "on" } else { "off" });
}

pub fn toggle_deafen() {
    let (deaf, mic) = state::with_mut(|s| {
        s.deafened = !s.deafened;
        (s.deafened, s.mic_enabled)
    });
    if deaf {
        PRE_DEAFEN_MIC.with(|c| c.set(mic));
        if mic {
            set_mic_enabled(false);
        }
    } else if PRE_DEAFEN_MIC.with(|c| c.get()) {
        set_mic_enabled(true);
    }
    for (id, _) in state::peers() {
        crate::volume::apply_peer_volume(&id, None);
    }
    if let Some(b) = dom::by_id("deaf") {
        dom::toggle_class(&b, "off", deaf);
    }
    rtc::broadcast(json!({ "type": "state", "deaf": deaf }));
    users::update_user_ui("self");
    sounds::play(if deaf { "deafOff" } else { "deafOn" });
}

fn ptt_press() {
    if !state::with(|s| s.ptt_mode) {
        return;
    }
    state::with_mut(|s| s.ptt_active = true);
    dom::class_id("ptt", "active", true);
    set_mic_enabled(true);
}

fn ptt_release() {
    if !state::with(|s| s.ptt_mode && s.ptt_active) {
        return;
    }
    state::with_mut(|s| s.ptt_active = false);
    dom::class_id("ptt", "active", false);
    set_mic_enabled(false);
}

/// Push-to-talk is a personal setting applied on room start or live.
pub fn apply_ptt_mode(enabled: bool) {
    state::with_mut(|s| s.ptt_mode = enabled);
    let btn = dom::by_id("ptt");
    if enabled {
        bridge::register_ptt(&crate::shortcuts::ptt_accelerator());
        if let Some(b) = &btn {
            dom::remove_class(b, "hidden");
        }
        if !state::with(|s| s.ptt_attached) {
            bridge::on_ptt(ptt_press);
            // The native hook observes the key globally (works while a game
            // has focus); the window keyup covers the focused case.
            bridge::listen("ptt-release", |_| ptt_release());
            dom::on_el(dom::document().as_ref(), "keyup", |e| {
                if let Some(k) = dom::as_kb(&e) {
                    if crate::shortcuts::matches_ptt_release_key(k) {
                        ptt_release();
                    }
                }
            });
            state::with_mut(|s| s.ptt_attached = true);
        }
    } else {
        bridge::unregister_ptt();
        if let Some(b) = &btn {
            dom::add_class(b, "hidden");
            dom::remove_class(b, "active");
        }
        let (mic, deaf) = state::with_mut(|s| {
            s.ptt_active = false;
            (s.mic_enabled, s.deafened)
        });
        if !mic && !deaf {
            set_mic_enabled(true);
        }
    }
}
