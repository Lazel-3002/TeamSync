//! Local nicknames and per-person volume (mic and shared screen audio).
//! Both live only in this device's localStorage, keyed by the persistent
//! user id, and are never sent over the network.
//!
//! Stored values are linear gains 0.0–2.0; sliders show a perceptual
//! percentage (0–100 % follows gain = (p/100)^1.66, 100–200 % is linear
//! boost protected by a limiter). Boosting needs a WebAudio chain:
//! raw stream → source → gain → limiter → destination → <audio>; a silent
//! "pump" element keeps Chromium feeding the remote stream into WebAudio.

use crate::dom;
use crate::state::{self, Channel, Peer};
use crate::storage;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use wasm_bindgen::JsCast;
use web_sys::{AudioContext, HtmlAudioElement};

pub const NICKNAMES_KEY: &str = "teamsync_nicknames";
pub const USER_VOLUMES_KEY: &str = "teamsync_user_volumes";
pub const SCREEN_AUDIO_VOLUMES_KEY: &str = "teamsync_screen_audio_volumes";
const PERCEPTUAL_EXP: f64 = 1.66;
const PEER_GAIN_RAMP: f64 = 0.02;

fn key_of(c: Channel) -> &'static str {
    match c {
        Channel::Mic => USER_VOLUMES_KEY,
        Channel::Screen => SCREEN_AUDIO_VOLUMES_KEY,
    }
}

fn label_of(c: Channel) -> &'static str {
    match c {
        Channel::Mic => "Ses",
        Channel::Screen => "Ekran sesi",
    }
}

thread_local! {
    static SHIFT_HELD: Cell<bool> = const { Cell::new(false) };
    static BEFORE_MUTE: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
}

fn load_f64_map(key: &str) -> HashMap<String, f64> {
    storage::get_value(key)
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).map(|f| (k.clone(), f)))
                .collect()
        })
        .unwrap_or_default()
}

pub fn init() {
    let nick: HashMap<String, String> = storage::get_value(NICKNAMES_KEY)
        .as_object()
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default();
    let mic = load_f64_map(USER_VOLUMES_KEY);
    let scr = load_f64_map(SCREEN_AUDIO_VOLUMES_KEY);
    state::with_mut(|s| {
        s.nicknames = nick;
        s.user_volumes = mic;
        s.screen_audio_volumes = scr;
    });
    let w = dom::window();
    dom::on_el(&w, "keydown", |e| {
        if dom::key_of(&e) == "Shift" {
            SHIFT_HELD.with(|s| s.set(true));
        }
    });
    dom::on_el(&w, "keyup", |e| {
        if dom::key_of(&e) == "Shift" {
            SHIFT_HELD.with(|s| s.set(false));
        }
    });
    dom::on_el(&w, "blur", |_| SHIFT_HELD.with(|s| s.set(false)));
}

/// Oda eşleri her açılışta yeni bir oturum kimliğiyle gelir; lakap ve kişi sesi
/// kalıcı kimlikle (hello'daki friendId) saklanır. Eski kayıtlar da okunur.
fn person_key(id: &str) -> String {
    state::peer(id).and_then(|p| p.try_borrow().ok().and_then(|p| p.friend_id.clone())).unwrap_or_else(|| id.to_string())
}

pub fn nickname(id: &str) -> Option<String> {
    let key = person_key(id);
    state::with(|s| [key.as_str(), id].iter().find_map(|k| s.nicknames.get(*k).map(|n| n.trim().to_string()).filter(|n| !n.is_empty())))
}

/// Kalıcı kimlik odaya girişten sonra öğrenilir; kayıtlı lakap ve ses o an uygulanır.
pub fn apply_stored_person_prefs(id: &str) {
    apply_peer_volume(id, None);
    sync_peer_volume_controls(id, None);
    refresh_user_row_name(id);
}

/// The name to show: the local nickname if set, else the real name.
pub fn display_name(id: &str, real: &str) -> String {
    nickname(id).unwrap_or_else(|| real.to_string())
}

pub fn set_nickname(id: &str, nick: &str) {
    let clean: String = nick.trim().chars().take(32).collect();
    let key = person_key(id);
    let map = state::with_mut(|s| {
        s.nicknames.remove(id);
        s.nicknames.remove(&key);
        if !clean.is_empty() {
            s.nicknames.insert(key.clone(), clean.clone());
        }
        s.nicknames.clone()
    });
    storage::set_json(NICKNAMES_KEY, &map);
    refresh_user_row_name(id);
    if key != id {
        crate::friends::render_friends(); // DM listesi de lakabı gösterir
    }
}

pub fn refresh_user_row_name(id: &str) {
    crate::shell::tiles::update(id);
    let Some(li) = dom::qs(&format!("[data-uid=\"{id}\"]")) else { return };
    if let Some(t) = dom::qs_in(&li, ".uname-text") {
        let real = li.get_attribute("data-real-name").unwrap_or_else(|| "?".into());
        dom::set_text(&t, &display_name(id, &real));
    }
}

pub fn percent_to_gain(pct: f64) -> f64 {
    let p = pct.clamp(0.0, 200.0);
    if p <= 100.0 {
        (p / 100.0).powf(PERCEPTUAL_EXP)
    } else {
        1.0 + (p - 100.0) / 100.0
    }
}

pub fn gain_to_percent(gain: f64) -> f64 {
    let g = gain.clamp(0.0, 2.0);
    if g <= 1.0 {
        (g.powf(1.0 / PERCEPTUAL_EXP) * 100.0).round()
    } else {
        (100.0 + (g - 1.0) * 100.0).round()
    }
}

pub fn user_volume(id: &str, c: Channel) -> f64 {
    let key = person_key(id);
    state::with(|s| {
        let map = match c {
            Channel::Mic => &s.user_volumes,
            Channel::Screen => &s.screen_audio_volumes,
        };
        map.get(&key).or_else(|| map.get(id)).copied().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 2.0)).unwrap_or(1.0)
    })
}

pub fn user_volume_percent(id: &str, c: Channel) -> f64 {
    gain_to_percent(user_volume(id, c))
}

pub fn set_user_volume_percent(id: &str, pct: f64, c: Channel) {
    set_user_volume(id, percent_to_gain(pct), c);
}

pub fn set_user_volume(id: &str, vol: f64, c: Channel) {
    let v = vol.clamp(0.0, 2.0);
    let key = person_key(id);
    let map = state::with_mut(|s| {
        let map = match c {
            Channel::Mic => &mut s.user_volumes,
            Channel::Screen => &mut s.screen_audio_volumes,
        };
        map.remove(id);
        map.remove(&key);
        if v != 1.0 {
            map.insert(key, v);
        }
        map.clone()
    });
    storage::set_json(key_of(c), &map);
    apply_peer_volume(id, Some(c));
    sync_peer_volume_controls(id, Some(c));
}

/// Keeps every slider/label for this person in sync (context menu, cards).
pub fn sync_peer_volume_controls(id: &str, channel: Option<Channel>) {
    for el in dom::qsa(&format!("[data-volfor=\"{id}\"]")) {
        let chan = Channel::parse(&el.get_attribute("data-volchan").unwrap_or_default());
        if channel.is_some_and(|c| c != chan) {
            continue;
        }
        let pct = user_volume_percent(id, chan);
        let label = label_of(chan);
        let role = el.get_attribute("data-volrole").unwrap_or_else(|| if el.tag_name() == "INPUT" { "slider".into() } else { "value".into() });
        match role.as_str() {
            "slider" => {
                if let Some(i) = el.dyn_ref::<web_sys::HtmlInputElement>() {
                    i.set_value(&pct.to_string());
                }
                el.set_title(&if pct == 0.0 { "Sessiz".to_string() } else { format!("{label}: %{pct}") });
            }
            "icon" => {
                el.set_inner_html(&crate::shell::ui::icon(if pct == 0.0 { "volumeMute" } else { "volume" }, 16));
                el.set_title(if pct == 0.0 { "Sesi aç" } else { "Sessize al" });
            }
            "wrap" => {
                dom::toggle_class(&el, "muted", pct == 0.0);
                continue;
            }
            _ => dom::set_text(&el, &if pct == 0.0 { "Sessiz".to_string() } else { format!("%{pct}") }),
        }
        dom::toggle_class(&el, "is-muted", pct == 0.0);
        dom::toggle_class(&el, "is-boosted", pct > 100.0);
    }
}

/// 5 % steps, 1 % while Shift is held.
pub fn quantize_percent(pct: f64) -> f64 {
    let p = pct.clamp(0.0, 200.0);
    if SHIFT_HELD.with(|s| s.get()) {
        p.round()
    } else {
        (p / 5.0).round() * 5.0
    }
}

/// Mute = volume 0; pressing again restores the previous level.
pub fn toggle_peer_mute(id: &str, c: Channel) -> bool {
    let memo = format!("{}:{id}", c.name());
    let pct = user_volume_percent(id, c);
    if pct == 0.0 {
        let prev = BEFORE_MUTE.with(|m| m.borrow().get(&memo).copied()).filter(|p| *p > 0.0).unwrap_or(100.0);
        set_user_volume_percent(id, prev, c);
    } else {
        BEFORE_MUTE.with(|m| m.borrow_mut().insert(memo, pct));
        set_user_volume_percent(id, 0.0, c);
    }
    user_volume_percent(id, c) == 0.0
}

pub fn remote_ctx() -> Option<AudioContext> {
    if let Some(c) = state::with(|s| s.remote_audio_ctx.clone()) {
        if c.state() != web_sys::AudioContextState::Closed {
            return Some(c);
        }
    }
    let ctx = AudioContext::new().ok()?;
    state::with_mut(|s| s.remote_audio_ctx = Some(ctx.clone()));
    Some(ctx)
}

fn ensure_boost_chain(peer: &mut Peer, c: Channel) {
    let ch = peer.chain(c);
    if ch.gain.is_some() || ch.raw.is_none() || ch.el.is_none() {
        return;
    }
    let Some(ctx) = remote_ctx() else { return };
    if ctx.state() == web_sys::AudioContextState::Suspended {
        let _ = ctx.resume();
    }
    let raw = ch.raw.clone().unwrap();
    let el = ch.el.clone().unwrap();
    let built = (|| -> Result<(), wasm_bindgen::JsValue> {
        let src = ctx.create_media_stream_source(&raw)?;
        let gain = ctx.create_gain()?;
        let lim = ctx.create_dynamics_compressor()?;
        let dest = ctx.create_media_stream_destination()?;
        src.connect_with_audio_node(&gain)?;
        gain.connect_with_audio_node(&lim)?;
        lim.connect_with_audio_node(&dest)?;
        let pump = HtmlAudioElement::new()?;
        pump.set_src_object(Some(&raw));
        pump.set_muted(true);
        pump.set_volume(0.0);
        dom::play(&pump);
        let chain = peer.chain_mut(c);
        chain.lim = Some(lim);
        chain.pump = Some(pump);
        chain.src = Some(src);
        chain.gain = Some(gain);
        el.set_src_object(Some(&dest.stream()));
        chain.dest = Some(dest);
        dom::play(&el);
        Ok(())
    })();
    match built {
        Ok(()) => apply_limiter(peer, 1.0, c),
        Err(e) => {
            crate::warn!("volume boost chain could not be built, capped at 100%: {}", crate::js::js_err(e));
            let chain = peer.chain_mut(c);
            chain.gain = None;
            chain.lim = None;
        }
    }
}

fn ramp_gain(peer: &Peer, value: f64, c: Channel) {
    let Some(node) = peer.chain(c).gain.clone() else { return };
    match state::with(|s| s.remote_audio_ctx.clone()) {
        None => node.gain().set_value(value as f32),
        Some(ctx) => {
            let now = ctx.current_time();
            let p = node.gain();
            let _ = p.cancel_scheduled_values(now);
            if p.set_target_at_time(value as f32, now, PEER_GAIN_RAMP).is_err() {
                p.set_value(value as f32);
            }
        }
    }
}

fn apply_limiter(peer: &Peer, user_vol: f64, c: Channel) {
    let Some(lim) = peer.chain(c).lim.clone() else { return };
    let now = state::with(|s| s.remote_audio_ctx.as_ref().map(|c| c.current_time())).unwrap_or(0.0);
    let boosting = user_vol > 1.0;
    let set = |p: web_sys::AudioParam, v: f32| {
        if p.set_value_at_time(v, now).is_err() {
            p.set_value(v);
        }
    };
    set(lim.threshold(), if boosting { -3.0 } else { 0.0 });
    set(lim.knee(), if boosting { 3.0 } else { 0.0 });
    set(lim.ratio(), if boosting { 20.0 } else { 1.0 });
    set(lim.attack(), 0.003);
    set(lim.release(), 0.25);
}

/// The single authority for a peer's playback level: person volume ×
/// master volume × deafen. `None` applies both channels.
pub fn apply_peer_volume(peer_id: &str, channel: Option<Channel>) {
    let Some(c) = channel else {
        apply_peer_volume(peer_id, Some(Channel::Mic));
        apply_peer_volume(peer_id, Some(Channel::Screen));
        return;
    };
    let Some(pref) = state::peer(peer_id) else { return };
    let Some(el) = pref.borrow().chain(c).el.clone() else { return };
    let user_vol = user_volume(peer_id, c);
    let (deafened, master) = state::with(|s| (s.deafened, s.volume.clamp(0.0, 1.0)));
    if deafened {
        el.set_muted(true);
        el.set_volume(0.0);
        let p = pref.borrow();
        if p.chain(c).gain.is_some() {
            ramp_gain(&p, 0.0, c);
        }
        return;
    }
    el.set_muted(false);
    if user_vol != 1.0 {
        ensure_boost_chain(&mut pref.borrow_mut(), c);
    }
    let p = pref.borrow();
    if p.chain(c).gain.is_some() {
        apply_limiter(&p, user_vol, c);
        ramp_gain(&p, user_vol, c);
        el.set_volume(master);
    } else {
        el.set_volume((master * user_vol.min(1.0)).min(1.0));
    }
}

/// The voice-path watchdog must not "repair" a person muted on purpose.
pub fn intended_volume_is_zero(peer_id: &str) -> bool {
    let (deafened, master) = state::with(|s| (s.deafened, s.volume.clamp(0.0, 1.0)));
    deafened || master == 0.0 || user_volume(peer_id, Channel::Mic) == 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curve() {
        assert_eq!(gain_to_percent(percent_to_gain(50.0)), 50.0);
        assert_eq!(percent_to_gain(100.0), 1.0);
        assert_eq!(percent_to_gain(200.0), 2.0);
        assert_eq!(gain_to_percent(1.5), 150.0);
    }
}
