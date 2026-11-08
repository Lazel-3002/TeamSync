//! Remote speaking detection: ONE shared ~16 Hz setInterval scans every peer
//! (the old per-peer rAF chains burned CPU and were throttled when the window
//! was in the background, which also froze AudioContext resumption and the
//! echo-shield input). Port of renderer.js L6591-6683.

use crate::{dom, state};
use std::cell::RefCell;
use std::collections::HashMap;
use web_sys::*;

const POLL_MS: i32 = 60;

struct Node {
    source: MediaStreamAudioSourceNode,
    analyser: AnalyserNode,
    silent: GainNode,
    data: Vec<u8>,
}

thread_local! {
    static NODES: RefCell<HashMap<String, Node>> = RefCell::new(HashMap::new());
    static LOOP: dom::Interval = const { dom::Interval::new() };
}

pub fn release_node(peer_id: &str) {
    if let Some(n) = NODES.with(|m| m.borrow_mut().remove(peer_id)) {
        let _ = n.source.disconnect();
        let _ = n.analyser.disconnect();
        let _ = n.silent.disconnect();
    }
}

fn tick() {
    // Keep contexts alive: Windows/EcoQoS can suspend them in the background,
    // and the remote context also carries boosted (>100%) incoming audio.
    if let Some(c) = state::with(|s| s.remote_audio_ctx.clone()) {
        crate::audio::resume_if_suspended(&c);
    }
    if let Some(c) = crate::audio::gate_ctx() {
        crate::audio::resume_if_suspended(&c);
    }
    let ids: Vec<String> = NODES.with(|m| m.borrow().keys().cloned().collect());
    let mut changed = Vec::new();
    for id in ids {
        if !state::has_peer(&id) {
            release_node(&id);
            continue;
        }
        let speaking = NODES.with(|m| {
            let mut m = m.borrow_mut();
            let n = m.get_mut(&id)?;
            n.analyser.get_byte_frequency_data(&mut n.data);
            let sum: u32 = n.data.iter().map(|&v| v as u32).sum();
            Some(sum as f64 / n.data.len().max(1) as f64 > 15.0)
        });
        let Some(speaking) = speaking else { continue };
        let flip = state::with_mut(|s| {
            if speaking {
                s.speaking_peers.insert(id.clone(), true).is_none()
            } else {
                s.speaking_peers.remove(&id).is_some()
            }
        });
        if flip {
            changed.push(id);
        }
    }
    for id in changed {
        crate::users::update_user_ui(&id);
    }
    // Nobody left: stop entirely (zero idle CPU).
    if NODES.with(|m| m.borrow().is_empty()) {
        LOOP.with(|l| l.clear());
    }
}

pub fn setup(peer_id: &str, stream: &MediaStream) {
    let Some(ctx) = crate::volume::remote_ctx() else { return };
    crate::audio::resume_if_suspended(&ctx);
    release_node(peer_id);
    let (Ok(source), Ok(analyser), Ok(silent)) = (ctx.create_media_stream_source(stream), ctx.create_analyser(), ctx.create_gain()) else {
        return;
    };
    analyser.set_fft_size(512);
    let _ = source.connect_with_audio_node(&analyser);
    silent.gain().set_value(0.0);
    let _ = analyser.connect_with_audio_node(&silent);
    let _ = silent.connect_with_audio_node(&ctx.destination());
    if let Some(p) = state::peer(peer_id) {
        let mut p = p.borrow_mut();
        p.media_stream_source = Some(source.clone());
        p.analyser = Some(analyser.clone());
        p.silent_gain = Some(silent.clone());
    }
    let data = vec![0u8; analyser.frequency_bin_count() as usize];
    NODES.with(|m| m.borrow_mut().insert(peer_id.to_string(), Node { source, analyser, silent, data }));
    if !LOOP.with(|l| l.active()) {
        LOOP.with(|l| l.set(POLL_MS, tick));
    }
}
