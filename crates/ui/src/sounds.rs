//! UI sound effects and call ring tones, synthesised with Web Audio
//! (port of playNote / playSound / playRingOnce / start|stopRingLoop).

use std::cell::{Cell, RefCell};
use web_sys::*;

thread_local! {
    static CTX: RefCell<Option<AudioContext>> = const { RefCell::new(None) };
    static RING_OWNER: Cell<u32> = const { Cell::new(0) };
    /// Çalan zil bir çalma sesi ("ringback") ise başladığı an, değilse 0.
    static RINGBACK_AT: Cell<f64> = const { Cell::new(0.0) };
    static SINK: RefCell<String> = const { RefCell::new(String::new()) };
}

fn ctx() -> Option<AudioContext> {
    let c = CTX.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = AudioContext::new().ok();
        }
        c.clone()
    })?;
    crate::audio::resume_if_suspended(&c);
    apply_speaker(&c);
    Some(c)
}

// Arayüz sesleri de Ayarlar'da seçilen hoparlörden çıkar.
fn apply_speaker(c: &AudioContext) {
    let id = crate::settings::active_speaker_device_id();
    if SINK.with(|s| *s.borrow() == id) || !crate::js::has(c.as_ref(), "setSinkId") {
        return;
    }
    SINK.with(|s| *s.borrow_mut() = id.clone());
    let c = c.clone();
    crate::dom::spawn(async move {
        if crate::js::call_async(c.as_ref(), "setSinkId", &[id.into()]).await.is_err() {
            // Aygıt takılı değil: varsayılandan çalar, sonraki seste yeniden denenir.
            SINK.with(|s| s.borrow_mut().clear());
            let _ = crate::js::call_async(c.as_ref(), "setSinkId", &["".into()]).await;
        }
    });
}

fn note(ctx: &AudioContext, freq: f32, start: f64, dur: f64) {
    let (Ok(osc), Ok(gain)) = (ctx.create_oscillator(), ctx.create_gain()) else { return };
    osc.set_type(OscillatorType::Sine);
    let _ = osc.connect_with_audio_node(&gain);
    let _ = gain.connect_with_audio_node(&ctx.destination());
    let _ = osc.frequency().set_value_at_time(freq, start);
    let g = gain.gain();
    let _ = g.set_value_at_time(0.0, start);
    let _ = g.linear_ramp_to_value_at_time(0.5, start + 0.02);
    let _ = g.exponential_ramp_to_value_at_time(0.001, start + dur);
    let _ = osc.start_with_when(start);
    let _ = osc.stop_with_when(start + dur + 0.1);
}

/// `on`, `off`, `deafOn`, `deafOff`.
pub fn play(kind: &str) {
    let Some(c) = ctx() else { return };
    let t = c.current_time() + 0.02;
    let seq: &[f32] = match kind {
        "on" => &[415.0, 554.0],
        "off" => &[415.0, 311.0],
        "deafOn" => &[185.0, 233.0, 277.0],
        "deafOff" => &[277.0, 233.0, 185.0],
        _ => return,
    };
    for (i, f) in seq.iter().enumerate() {
        note(&c, *f, t + 0.1 * i as f64, 0.08);
    }
}

/// Zil sahibi: `start_ring_loop` bir jeton döndürür; jetonla durdurmak yalnızca
/// o zil hâlâ çalıyorsa etkilidir (gelen arama kartını kapatmak, kendi giden
/// aramanın çalma sesini susturmasın). `None` her zili durdurur.
pub fn stop_ring_loop(token: Option<u32>) {
    if token.is_some_and(|t| t != RING_OWNER.with(|o| o.get())) {
        return;
    }
    RINGBACK_AT.with(|r| r.set(0.0));
    crate::call_sounds::stop();
}

// Yalnızca çalma sesini durdurur, gelen arama ziline
// dokunmaz. `min_age_ms`: bundan daha yeni başlamış olan kalır.
pub fn stop_ringback(min_age_ms: f64) {
    let at = RINGBACK_AT.with(|r| r.get());
    if at > 0.0 && crate::dom::now() - at >= min_age_ms {
        stop_ring_loop(None);
    }
}

/// `max_ms` sonra kendiliğinden durur; yeniden çağrılırsa öncekinin yerini alır.
/// Sesin kendisi `call_sounds` içinde (Ayarlar > Ses > Arama sesleri).
pub fn start_ring_loop(kind: &str, max_ms: f64) -> u32 {
    stop_ring_loop(None);
    let token = RING_OWNER.with(|o| {
        o.set(o.get().wrapping_add(1).max(1));
        o.get()
    });
    RINGBACK_AT.with(|r| r.set(if kind == "ringback" { crate::dom::now() } else { 0.0 }));
    crate::call_sounds::start(kind, max_ms);
    token
}

/// Click-time unlock for the effects context (autoplay policy).
pub fn resume() {
    if let Some(c) = CTX.with(|c| c.borrow().clone()) {
        crate::audio::resume_if_suspended(&c);
    }
}
