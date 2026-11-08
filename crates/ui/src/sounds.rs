//! UI sound effects and call ring tones, synthesised with Web Audio
//! (port of playNote / playSound / playRingOnce / start|stopRingLoop).

use crate::dom;
use std::cell::RefCell;
use web_sys::*;

thread_local! {
    static CTX: RefCell<Option<AudioContext>> = const { RefCell::new(None) };
    static RING: dom::Interval = const { dom::Interval::new() };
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
    Some(c)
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

/// 'ring' = incoming call (two-tone), 'ringback' = outgoing (long beep).
fn ring_once(kind: &str) {
    let Some(c) = ctx() else { return };
    let t = c.current_time() + 0.02;
    if kind == "ringback" {
        note(&c, 440.0, t, 0.9);
        note(&c, 480.0, t, 0.9);
    } else {
        for (i, d) in [0.0, 0.25, 0.5, 0.75].iter().enumerate() {
            note(&c, if i % 2 == 1 { 659.0 } else { 784.0 }, t + d, 0.2);
        }
    }
}

pub fn stop_ring_loop() {
    RING.with(|r| r.clear());
}

/// Stops by itself after `max_ms`; calling again replaces the previous loop.
pub fn start_ring_loop(kind: &str, max_ms: f64) {
    stop_ring_loop();
    ring_once(kind);
    let period = if kind == "ringback" { 3000 } else { 2200 };
    let started = dom::now();
    let kind = kind.to_string();
    RING.with(|r| {
        r.set(period, move || {
            if dom::now() - started >= max_ms {
                stop_ring_loop();
                return;
            }
            ring_once(&kind);
        })
    });
}

/// Click-time unlock for the effects context (autoplay policy).
pub fn resume() {
    if let Some(c) = CTX.with(|c| c.borrow().clone()) {
        crate::audio::resume_if_suspended(&c);
    }
}
