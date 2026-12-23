//! Mikrofon durumu, Bas-Konuş ve sağırlaştırma (renderer.js applyMicState,
//! applyPttMode ve bindUI'ın mic/deaf düğmeleri).
//!
//! `self_mic_on` yalnızca kullanıcının kendi tercihidir; sonucu
//! `teamsync_core::voice::Mic` hesaplar.

use crate::i18n::t;
use crate::{bridge, dom, rtc, shortcuts, sounds, state, toast, users};
use serde_json::json;
use std::cell::Cell;
use teamsync_core::voice::Mic;
use wasm_bindgen::JsCast;
use web_sys::{Event, MediaStreamTrack};

/// Tuş bırakışını göremeyen yedek yolda (globalShortcut) son basıştan bu kadar
/// sonra mikrofon kapanır; basılı tutulurken gelen tekrarlar süreyi yeniler.
const PTT_FALLBACK_MS: i32 = 1100;

thread_local! {
    static PTT_TIMER: Cell<i32> = const { Cell::new(0) };
}

fn set_audio_tracks(s: &web_sys::MediaStream, on: bool) {
    for t in s.get_audio_tracks().iter() {
        if let Ok(t) = t.dyn_into::<MediaStreamTrack>() {
            t.set_enabled(on);
        }
    }
}

fn compute() -> bool {
    state::with_mut(|s| {
        s.mic_enabled = Mic { own: s.self_mic_on, server_muted: s.server_muted, deafened: s.deafened, ptt: s.ptt_mode, ptt_held: s.ptt_active }.open();
        s.mic_enabled
    })
}

/// Sonucu ses parçalarına, düğmeye ve odaya uygular.
pub fn apply_mic_state() {
    let active = compute();
    if let Some(l) = state::with(|s| s.local_stream.clone()) {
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

fn set_own(on: bool) {
    state::with_mut(|s| s.self_mic_on = on);
    apply_mic_state();
}

/// Oda dışında yapılan sustur/sağırlaştır tercihi (kullanıcı paneli). Odaya
/// girişte de çağrılır: önceki aramadan kalan durumun önüne geçer.
pub fn set_preferences(muted: bool, deaf: bool) {
    let was = state::with_mut(|s| {
        s.self_mic_on = !muted;
        std::mem::replace(&mut s.deafened, deaf)
    });
    if crate::room::in_room() {
        if was != deaf {
            apply_deafen(deaf);
        }
        apply_mic_state();
    } else {
        compute();
    }
}

/// Yeni oda: Bas-Konuş tuşu ve kurucu susturması önceki odadan taşınmaz.
pub fn start_room(ptt: bool) {
    state::with_mut(|s| {
        s.ptt_mode = ptt;
        s.ptt_active = false;
        s.server_muted = false;
    });
    dom::class_id("ptt", "active", false);
    if !ptt {
        dom::class_id("ptt", "hidden", true);
    }
    let on = compute();
    dom::class_id("mic", "off", !on);
    dom::class_id("deaf", "off", state::with(|s| s.deafened));
}

/// Odadan çıkış: tuş kaydı kalkar (yedek yolda Space sistem genelinde yutulur).
pub fn end_room() {
    dom::clear_timeout(PTT_TIMER.with(|t| t.replace(0)));
    if state::with(|s| s.ptt_mode) {
        bridge::unregister_ptt();
    }
    start_room(false);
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
    let (ptt, deaf, on) = state::with(|s| (s.ptt_mode, s.deafened, s.mic_enabled));
    if ptt || deaf {
        // Bas-Konuş'tayken / sağırken mikrofon düğmesi "bırak ve konuş" demektir.
        state::with_mut(|s| s.self_mic_on = true);
        if ptt {
            apply_ptt_mode(false);
        }
        if deaf {
            toggle_deafen();
        } else {
            sounds::play("on");
        }
        return;
    }
    set_own(!on);
    sounds::play(if on { "off" } else { "on" });
}

fn apply_deafen(deaf: bool) {
    for (id, _) in state::peers() {
        crate::volume::apply_peer_volume(&id, None);
    }
    dom::class_id("deaf", "off", deaf);
    rtc::broadcast(json!({ "type": "state", "deaf": deaf }));
}

pub fn toggle_deafen() {
    let deaf = state::with_mut(|s| {
        s.deafened = !s.deafened;
        s.deafened
    });
    apply_deafen(deaf);
    apply_mic_state();
    sounds::play(if deaf { "deafOff" } else { "deafOn" });
}

fn set_held(held: bool) {
    if state::with_mut(|s| std::mem::replace(&mut s.ptt_active, held)) == held {
        return;
    }
    dom::class_id("ptt", "active", held);
    apply_mic_state();
}

fn page_has_focus() -> bool {
    dom::document().has_focus().unwrap_or(false)
}

fn ptt_press(info: bridge::PttInfo) {
    if !state::with(|s| s.ptt_mode && !s.deafened && !s.room.is_empty()) {
        return;
    }
    if info.source == "hook" {
        // Yerel dinleyici tuşu yutmaz: uygulamada yazı yazarken basılan tuş
        // (ör. mesajdaki boşluk) mikrofonu açmasın.
        if page_has_focus() && shortcuts::is_typing_target(dom::active_element()) {
            return;
        }
    } else {
        dom::clear_timeout(PTT_TIMER.with(|t| t.replace(dom::set_timeout(PTT_FALLBACK_MS, ptt_release))));
    }
    set_held(true);
}

fn ptt_release() {
    if state::with(|s| s.ptt_mode) {
        set_held(false);
    }
}

fn attach_ptt() {
    if state::with_mut(|s| std::mem::replace(&mut s.ptt_attached, true)) {
        return;
    }
    bridge::on_ptt(ptt_press);
    // Tuş bırakılışını yerel dinleyici pencere odakta değilken de görür;
    // penceredeki keyup odaktaki durumu karşılar.
    bridge::on_ptt_release(|_| ptt_release());
    for ev in ["keydown", "keyup"] {
        dom::on_capture(dom::document().as_ref(), ev, move |e: Event| {
            let Some(k) = dom::as_kb(&e) else { return };
            if !state::with(|s| s.ptt_mode && !s.room.is_empty()) || !shortcuts::matches_ptt_release_key(k) {
                return;
            }
            // Son tıklanan düğme odakta kalır; Space ona "tıklar" (konuşurken
            // paylaşım penceresi açılıyor, mikrofon kapanıyordu).
            if !shortcuts::is_typing_target(dom::event_target_el(&e)) {
                e.prevent_default();
            }
            if ev == "keyup" {
                ptt_release();
            }
        });
    }
}

/// Bas-Konuş kişisel bir ayardır; oda başlarken ya da oda içindeyken uygulanır.
pub fn apply_ptt_mode(enabled: bool) {
    let was = state::with_mut(|s| {
        s.ptt_active = false;
        std::mem::replace(&mut s.ptt_mode, enabled)
    });
    dom::clear_timeout(PTT_TIMER.with(|t| t.replace(0)));
    dom::class_id("ptt", "hidden", !enabled);
    dom::class_id("ptt", "active", false);
    if enabled {
        bridge::register_ptt(&shortcuts::ptt_accelerator(), shortcuts::ptt_hook_binding().as_ref());
        attach_ptt();
    } else if was {
        bridge::unregister_ptt();
    }
    apply_mic_state();
}
