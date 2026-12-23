//! WebRTC mesh: peer discovery → RTCPeerConnection per peer, signalling
//! (MQTT + LAN UDP, processed strictly in order per peer), SDP tuning, ICE
//! restarts with back-off and relay escalation, the "connected but silent"
//! watchdog, adaptive jitter buffer, data channels and room messaging.
//!
//! m-line order is deterministic: 0 microphone, 1 video (screen share via
//! replaceTrack), 2 screen/system audio (opened by the offerer only, so old
//! clients without it keep working).

use crate::dom;
use crate::i18n::t;
use crate::ice;
use crate::js;
use crate::state::{self, Channel, Peer, PeerRef};
use crate::toast::{self, Kind};
use crate::util::{is_valid_peer_id, safe_avatar_ref};
use crate::volume::{self, display_name};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    HtmlAudioElement, HtmlVideoElement, MediaStream, RtcDataChannel, RtcDataChannelState, RtcIceCandidate,
    RtcIceCandidateInit, RtcIceConnectionState, RtcPeerConnection, RtcRtpSender, RtcRtpTransceiver,
    RtcRtpTransceiverDirection, RtcSdpType, RtcSessionDescriptionInit, RtcSignalingState,
};

pub const CHUNK_SIZE: usize = 64 * 1024;
pub const MAX_CONTROL_MESSAGE_SIZE: usize = 512 * 1024;
const SCREEN_AUDIO_BITRATE_BPS: u32 = 128_000;
const JITTER_MIN_MS: f64 = 60.0;
const JITTER_MAX_MS: f64 = 400.0;
const JITTER_START_MS: f64 = 120.0;
const JITTER_CONCEAL_LIMIT: f64 = 0.02;
/// Ayrıldığını söyleyen kişinin yoldaki son mesajları onu geri getirmesin.
const LEFT_GRACE_MS: f64 = 10_000.0;
const SWEEP_MS: i32 = 5000;

struct LeftPeer {
    at: f64,
    joined_at: f64,
    session: Option<String>,
}

thread_local! {
    static FRIEND_CHECK_TIMERS: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new());
    static LEFT: RefCell<HashMap<String, LeftPeer>> = RefCell::new(HashMap::new());
    static LAST_WAKE: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Iterates an RTCStatsReport.
pub fn for_each_stat(stats: &JsValue, mut f: impl FnMut(&JsValue)) {
    let Ok(values) = js::call(stats, "values", &[]) else { return };
    if let Ok(Some(iter)) = js_sys::try_iter(&values) {
        for v in iter.flatten() {
            f(&v);
        }
    }
}

fn num(v: &JsValue, k: &str) -> f64 {
    js::get_f64(v, k).unwrap_or(0.0)
}

#[derive(Clone, Default)]
pub struct Discovered {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub avatar: Option<String>,
    pub is_founder: bool,
    pub friend_id: Option<String>,
    pub joined_at: f64,
    pub plat: Option<String>,
    /// Kişi bir WebRTC sinyaliyle göründüyse o sinyal.
    pub signal: Option<Value>,
}

fn same_js(a: &impl AsRef<JsValue>, b: &impl AsRef<JsValue>) -> bool {
    a.as_ref() == b.as_ref()
}

/// `pc` bu kişinin güncel bağlantısı mı (yeniden kurulmuş olabilir)?
fn is_current_pc(peer_id: &str, pc: &RtcPeerConnection) -> bool {
    state::peer(peer_id).is_some_and(|p| p.borrow().pc.as_ref().is_some_and(|cur| same_js(cur, pc)))
}

pub fn dc_open(peer_id: &str) -> bool {
    state::peer(peer_id).is_some_and(|p| p.borrow().dc.as_ref().is_some_and(|d| d.ready_state() == RtcDataChannelState::Open))
}

/// SDP'nin `o=` satırındaki oturum kimliği: bir bağlantının ömrü boyunca aynı
/// kalır, değişmesi karşı tarafın bağlantıyı baştan kurduğunu gösterir.
fn sdp_session(sdp: &str) -> Option<String> {
    sdp.lines().find_map(|l| l.strip_prefix("o=")).and_then(|o| o.split_whitespace().nth(1)).map(str::to_string)
}

fn remote_session(pc: &RtcPeerConnection) -> Option<String> {
    pc.remote_description().and_then(|d| sdp_session(&d.sdp()))
}

fn is_new_session(pc: &RtcPeerConnection, signal: &Value) -> bool {
    if !matches!(signal["type"].as_str(), Some("offer" | "answer")) {
        return false;
    }
    match (remote_session(pc), signal["sdp"]["sdp"].as_str().and_then(sdp_session)) {
        (Some(cur), Some(new)) => cur != new,
        _ => false,
    }
}

/// Az önce ayrıldığını söyleyen kişinin geciken mesajı mı? Yeniden girdiyse
/// giriş damgası daha yenidir ya da teklifi başka bir SDP oturumundandır.
fn is_late_message(d: &Discovered) -> bool {
    let now = dom::now();
    LEFT.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|_, v| now - v.at < LEFT_GRACE_MS);
        let Some(left) = l.get(&d.id) else { return false };
        let new_offer = d.signal.as_ref().is_some_and(|s| s["type"] == "offer" && s["sdp"]["sdp"].as_str().and_then(sdp_session) != left.session);
        let again = d.joined_at > left.joined_at || new_offer;
        if again {
            l.remove(&d.id);
        }
        !again
    })
}

/// Veri kanalından gelen "çıkıyorum".
pub fn on_peer_leave(peer_id: &str) {
    let Some(p) = state::peer(peer_id) else { return };
    let left = {
        let p = p.borrow();
        LeftPeer { at: dom::now(), joined_at: p.joined_at, session: p.pc.as_ref().and_then(remote_session) }
    };
    LEFT.with(|l| l.borrow_mut().insert(peer_id.to_string(), left));
    remove_peer(peer_id);
}

/// Odadan çıkışta bu modülün oda belleği de silinir.
pub fn reset_room() {
    LEFT.with(|l| l.borrow_mut().clear());
    for (_, t) in FRIEND_CHECK_TIMERS.with(|m| std::mem::take(&mut *m.borrow_mut())) {
        dom::clear_timeout(t);
    }
}

/// `friend_confirmed` arrived: stop the friends-only kick timer.
pub fn cancel_friend_check(peer_id: &str) -> bool {
    match FRIEND_CHECK_TIMERS.with(|m| m.borrow_mut().remove(peer_id)) {
        Some(t) => {
            dom::clear_timeout(t);
            true
        }
        None => false,
    }
}

pub fn is_real_friend_peer(peer_id: &str, friend_id: Option<&str>) -> bool {
    friend_id.is_some_and(state::is_friend) || state::is_friend(peer_id)
}

pub async fn handle_peer_discovered(mut d: Discovered) {
    if !is_valid_peer_id(&d.id) || d.id == state::my_id() {
        return;
    }
    // Odadan çıktıktan sonra kuyrukta kalan ağ mesajı hayalet bağlantı açmasın.
    let room = state::with(|s| s.room.clone());
    if room.is_empty() || (!state::has_peer(&d.id) && is_late_message(&d)) {
        return;
    }
    d.name = d.name.chars().take(120).collect();
    d.avatar = d.avatar.map(|a| safe_avatar_ref(&a)).filter(|a| !a.is_empty());
    if d.friend_id.as_deref().is_some_and(|f| !is_valid_peer_id(f)) {
        d.friend_id = None;
    }
    // Permanently banned: never connect; the founder actively kicks.
    if crate::moderation::is_banned(&d.id, d.friend_id.as_deref()) {
        if state::with(|s| s.is_room_founder) {
            crate::moderation::extend_ban(&d.id);
            broadcast(json!({ "type": "ban_peer", "targetId": d.id }));
        }
        if state::has_peer(&d.id) {
            remove_peer(&d.id);
        }
        return;
    }
    if state::with(|s| s.sfw_mode) {
        if crate::chat::clean_text(&d.name, false) != d.name {
            d.name = "Anonim".into();
        }
        if let Some(a) = d.avatar.take() {
            d.avatar = crate::chat::check_avatar(&a).await;
        }
        if state::with(|s| s.room != room) {
            return;
        }
    }
    if let Some(existing) = state::peer(&d.id) {
        // Çıkıp hemen geri girmiş (daha yeni giriş damgası) ve eski bağlantıdan
        // ses seda yok: karşıda karşılığı kalmayan bağlantı baştan kurulur.
        let gone = {
            let p = existing.borrow();
            p.joined_at > 0.0 && d.joined_at > p.joined_at && dom::now() - p.last_dc_at > 5000.0
        };
        if gone {
            crate::log!("{} came back, rebuilding the connection", d.name);
            rebuild_peer(&d.id, d.joined_at).await;
        }
        let Some(existing) = state::peer(&d.id) else { return };
        let learned = d.friend_id.is_some() && existing.borrow().friend_id != d.friend_id;
        if learned {
            existing.borrow_mut().friend_id = d.friend_id.clone();
            volume::apply_stored_person_prefs(&d.id);
        }
        let renamed = {
            let mut p = existing.borrow_mut();
            p.last_seen = dom::now();
            if d.avatar.is_some() && p.avatar != d.avatar {
                p.avatar = d.avatar.clone();
            }
            if d.joined_at > 0.0 {
                p.joined_at = d.joined_at;
            }
            if d.plat.is_some() {
                p.plat = d.plat.clone();
            }
            if p.name != d.name {
                p.name = d.name.clone();
                true
            } else {
                false
            }
        };
        if renamed {
            if let Some(li) = dom::qs(&format!("[data-uid=\"{}\"]", d.id)) {
                dom::set_attr(&li, "data-real-name", &d.name);
            }
            volume::refresh_user_row_name(&d.id);
            let shown = dom::esc(&display_name(&d.id, &d.name));
            if let Some(l) = dom::qs(&format!("#vc-{}-c .vlbl", d.id)) {
                l.set_inner_html(&format!("<span class=\"live\"></span> {shown} • Kamera"));
            }
            if let Some(l) = dom::qs(&format!("#vc-{}-s .vlbl", d.id)) {
                l.set_inner_html(&format!("<span class=\"live\"></span> {shown} • Ekran"));
            }
        }
        return;
    }
    crate::log!("Peer found: {} {}", d.name, d.ip);

    let (founder, friends_only) = state::with(|s| (s.is_room_founder, s.friends_only_mode));
    if founder && friends_only && !is_real_friend_peer(&d.id, d.friend_id.as_deref()) {
        broadcast(json!({ "type": "check_friend", "targetId": d.id }));
        let id = d.id.clone();
        let name = d.name.clone();
        FRIEND_CHECK_TIMERS.with(|m| {
            if let Some(old) = m.borrow_mut().remove(&id) {
                dom::clear_timeout(old);
            }
        });
        let id2 = id.clone();
        let tid = dom::set_timeout(5000, move || {
            FRIEND_CHECK_TIMERS.with(|m| m.borrow_mut().remove(&id2));
            if !state::with(|s| s.is_room_founder && s.friends_only_mode) {
                return;
            }
            let fid = state::peer(&id2).and_then(|p| p.borrow().friend_id.clone());
            if state::has_peer(&id2) && is_real_friend_peer(&id2, fid.as_deref()) {
                return;
            }
            crate::log!("Peer is nobody's friend, kicking: {name}");
            broadcast(json!({ "type": "kick_peer", "targetId": id2, "reason": "Sadece arkadaşlar katılabilir." }));
            remove_peer(&id2);
        });
        FRIEND_CHECK_TIMERS.with(|m| m.borrow_mut().insert(id, tid));
    }

    // Yetkililik kişinin kendi hello'sundan değil, kurucunun listesinden öğrenilir.
    if d.is_founder && crate::moderation::accepts_hello(&d.id) {
        crate::moderation::hear_hello(&d.id);
    }
    crate::moderation::on_peer_added();
    crate::users::add_user(crate::users::UserRow {
        id: d.id.clone(),
        name: d.name.clone(),
        mic: true,
        deaf: false,
        sharing: false,
        is_self: false,
        ip: d.ip.clone(),
        avatar: d.avatar.clone(),
        is_founder: state::with(|s| s.founder_id.as_deref() == Some(d.id.as_str())),
    });
    crate::users::update_founder_menu_visibility();
    if state::with(|s| !s.lobbies.is_empty()) {
        dom::set_timeout(1500, crate::lobbies::sync_lobbies_list);
    }
    if state::with(|s| s.is_joining) {
        state::with_mut(|s| s.is_joining = false);
        crate::room::finish_active_operation();
        dom::hide_id("login");
        dom::show_id("app");
        if let Some(tb) = dom::qs(".top-bar") {
            dom::set_display(&tb, "flex");
        }
        let jt = state::with_mut(|s| std::mem::take(&mut s.join_timeout));
        dom::clear_timeout(jt);
        if let Some(b) = dom::by_id_as::<web_sys::HtmlButtonElement>("btn-join") {
            b.set_text_content(Some(&t("common.join")));
            b.set_disabled(false);
        }
    }
    create_peer_connection(&d).await;
    if d.friend_id.is_some() {
        volume::apply_stored_person_prefs(&d.id);
    }
    if state::has_peer(&d.id) {
        toast::show(&format!("{} {}", display_name(&d.id, &d.name), t("toast.peerFound")), Kind::Info);
    }
}

/// Uyku/uyanma: bilgisayar uyurken zamanlayıcılar durur, uyanınca her eş "30
/// saniyedir sessiz" görünüp HEPSİ düşürülüyordu. Eşlere toparlanma süresi
/// tanınır, MQTT beklemeden yeniden bağlanır.
pub fn recover_after_wake() {
    let now = dom::now();
    if now - LAST_WAKE.with(|l| l.replace(now)) < 10_000.0 {
        return; // hem 'resume' olayı hem tarama yakalayabilir
    }
    crate::log!("woke up, recovering connections");
    for (_, p) in state::peers() {
        let mut p = p.borrow_mut();
        p.last_seen = now;
        p.last_restart_at = 0.0;
        p.restart_backoff_step = 0;
    }
    if let Some(c) = crate::signaling::client() {
        c.nudge();
    }
    crate::presence::nudge();
    crate::moderation::on_wake();
}

/// Every 5 s: drop peers silent for 12 s (30 s if ICE still looks connected).
pub fn start_peer_timeout_sweep() {
    crate::bridge::listen("power-event", |v| {
        if v.as_string().as_deref() == Some("resume") {
            recover_after_wake();
        }
    });
    let last = std::cell::Cell::new(dom::now());
    dom::set_interval(SWEEP_MS, move || {
        let now = dom::now();
        if now - last.replace(now) > 30_000.0 {
            recover_after_wake();
            return;
        }
        for (id, p) in state::peers() {
            let (last, pc) = {
                let p = p.borrow();
                (p.last_seen, p.pc.clone())
            };
            if last > 0.0 && now - last > 12000.0 {
                let ice = pc.map(|pc| pc.ice_connection_state());
                let silent_too_long = now - last > 30000.0;
                if !silent_too_long && matches!(ice, Some(RtcIceConnectionState::Connected) | Some(RtcIceConnectionState::Completed)) {
                    continue;
                }
                crate::log!("Peer timed out: {id}");
                remove_peer(&id);
            }
        }
    });
}

fn teardown_chain(ch: &mut state::AudioChain) {
    if let Some(n) = ch.src.take() {
        let _ = n.disconnect();
    }
    if let Some(n) = ch.gain.take() {
        let _ = n.disconnect();
    }
    if let Some(n) = ch.lim.take() {
        let _ = n.disconnect();
    }
    if let Some(p) = ch.pump.take() {
        p.set_src_object(None);
        p.remove();
    }
    if let Some(e) = ch.el.take() {
        e.set_src_object(None);
        e.remove();
    }
    ch.dest = None;
    ch.raw = None;
}

/// Bağlantıyı ve ona bağlı her şeyi kapatır (ses/görüntü, kartlar, denetim);
/// kişinin satırı ve odadaki rolü kalır.
fn release_peer(peer_id: &str) -> Option<PeerRef> {
    let pref = state::peer(peer_id)?;
    {
        let mut p = pref.borrow_mut();
        dom::clear_interval(p.conn_watchdog);
        dom::clear_interval(p.ping_interval);
        if let Some(pc) = p.pc.take() {
            pc.close();
        }
        if let Some(dc) = p.dc.take() {
            dc.close();
        }
        if let Some(n) = p.media_stream_source.take() {
            let _ = n.disconnect();
        }
        if let Some(n) = p.analyser.take() {
            let _ = n.disconnect();
        }
        if let Some(n) = p.silent_gain.take() {
            let _ = n.disconnect();
        }
        teardown_chain(&mut p.mic_chain);
        teardown_chain(&mut p.screen_chain);
        if let Some(v) = p.video_el.take() {
            v.set_src_object(None);
            v.remove();
        }
        p.screen_audio_transceiver = None;
        p.mic_transceiver = None;
    }
    crate::speaking::release_node(peer_id);
    state::with_mut(|s| {
        s.peers.shift_remove(peer_id);
        s.speaking_peers.remove(peer_id);
    });
    crate::video::remove_video_card(peer_id, false);
    crate::video::remove_video_card(peer_id, true);
    if state::with(|s| s.active_control.as_deref() == Some(peer_id)) {
        dom::click_id("remote-stop");
    }
    if state::with(|s| s.controlled_by.as_deref() == Some(peer_id)) {
        crate::control::stop_being_controlled(false);
    }
    if state::with(|s| s.pending_control_offer.as_ref().is_some_and(|o| o.0 == peer_id)) {
        crate::control::clear_control_offer();
    }
    if state::with(|s| s.incoming_control_offer.as_ref().is_some_and(|o| o.0 == peer_id)) {
        crate::control::close_ctrl_offer_note();
    }
    // Ayrılan kişinin bekleyen denetim isteği: kart açık kalıp "Kabul" denirse
    // olmayan birine denetim veriliyordu.
    crate::control::drop_request_of(peer_id);
    Some(pref)
}

pub fn remove_peer(peer_id: &str) {
    // Lakap kalıcı kimlikle bulunur: ad, kişi listeden silinmeden okunur.
    let Some(shown) = state::peer(peer_id).map(|p| p.borrow().name.clone()).map(|n| display_name(peer_id, &n)) else { return };
    release_peer(peer_id);
    state::with_mut(|s| s.room_presence_of.remove(peer_id));
    if let Some(el) = dom::qs(&format!("[data-uid=\"{peer_id}\"]")) {
        el.remove();
    }
    crate::shell::tiles::remove(peer_id);
    // Kendimiz çıkıyoruz: "ayrıldı" bildirimleri ve halef seçimi yok.
    if state::with(|s| s.leaving_room) {
        return;
    }
    toast::show(&format!("{shown} {}", t("toast.peerLeft")), Kind::Warn);
    crate::files::drop_files_of(peer_id); // gönderen gitti, yarım dosya tamamlanamaz
    crate::users::update_empty_grid();
    crate::lobbies::on_peer_left(peer_id);
    crate::activities::on_peer_left(peer_id);
    crate::moderation::on_peer_removed(peer_id);
}

/// Karşı taraf bağlantıyı baştan kurdu (kısa kopma, çıkıp geri girme): bizdeki
/// eski bağlantı sessizce atılır, kişi aynı bilgilerle yeniden bağlanır.
/// `joined_at` 0 ise bir sonraki hello'dan öğrenilir.
async fn rebuild_peer(peer_id: &str, joined_at: f64) {
    let Some(pref) = release_peer(peer_id) else { return };
    let (d, score) = {
        let p = pref.borrow();
        let d = Discovered {
            id: peer_id.to_string(),
            name: p.name.clone(),
            ip: p.ip.clone(),
            avatar: p.avatar.clone(),
            friend_id: p.friend_id.clone(),
            joined_at,
            plat: p.plat.clone(),
            ..Default::default()
        };
        (d, p.conn_score)
    };
    create_peer_connection(&d).await;
    if let Some(p) = state::peer(peer_id) {
        p.borrow_mut().conn_score = score;
    }
    crate::users::update_user_ui(peer_id);
}

// --- bitrate / SDP --------------------------------------------------------

pub fn audio_bitrate_kbps() -> u32 {
    let v = state::with(|s| s.audio_bitrate);
    if (8..=512).contains(&v) {
        v
    } else {
        128
    }
}

const OPUS_DROP: &[&str] = &["maxaveragebitrate", "maxplaybackrate", "sprop-maxcapturerate", "stereo", "sprop-stereo", "useinbandfec", "usedtx", "cbr"];

/// Rewrites (or adds) the Opus fmtp line of one SDP section.
fn set_opus_fmtp(section: &str, params: &str) -> String {
    // Find the opus payload type.
    let pt = section.lines().find_map(|l| {
        let rest = l.strip_prefix("a=rtpmap:")?;
        let (pt, codec) = rest.split_once(char::is_whitespace)?;
        codec.trim_start().to_lowercase().starts_with("opus").then(|| pt.to_string())
    });
    let Some(pt) = pt else { return section.to_string() };
    let fmtp_prefix = format!("a=fmtp:{pt} ");
    let nl = if section.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(section.len() + params.len() + 32);
    let mut found = false;
    for line in section.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        if !found && bare.starts_with(&fmtp_prefix) {
            found = true;
            let existing = &bare[fmtp_prefix.len()..];
            let cleaned: Vec<&str> = existing
                .split(';')
                .filter(|p| !p.is_empty() && !OPUS_DROP.iter().any(|d| p.trim().to_lowercase().starts_with(&format!("{d}="))))
                .collect();
            let joined = cleaned.join(";");
            out.push_str(&format!("{fmtp_prefix}{}{params}", if joined.is_empty() { String::new() } else { format!("{joined};") }));
            out.push_str(&line[bare.len()..]);
        } else {
            out.push_str(line);
        }
    }
    if found {
        return out;
    }
    // No fmtp line: insert right after the opus rtpmap line.
    let mut out = String::with_capacity(section.len() + params.len() + 32);
    let mut inserted = false;
    for line in section.split_inclusive('\n') {
        out.push_str(line);
        let bare = line.trim_end_matches(['\r', '\n']);
        if !inserted && bare.starts_with(&format!("a=rtpmap:{pt} ")) {
            if !line.ends_with('\n') {
                out.push_str(nl);
            }
            out.push_str(&format!("{fmtp_prefix}{params}"));
            if line.ends_with('\n') {
                out.push_str(nl);
            }
            inserted = true;
        }
    }
    out
}

fn split_sections(sdp: &str) -> Vec<&str> {
    let mut idx: Vec<usize> = vec![0];
    let bytes = sdp.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i - 1] == b'\n' && sdp[i..].starts_with("m=") {
            idx.push(i);
        }
    }
    idx.push(sdp.len());
    idx.windows(2).map(|w| &sdp[w[0]..w[1]]).filter(|s| !s.is_empty()).collect()
}

/// Microphone: mono Opus at the room bitrate, in-band FEC, no DTX.
pub fn set_media_bitrates(sdp: &str) -> String {
    let bps = audio_bitrate_kbps() * 1000;
    let params = format!("maxaveragebitrate={bps};maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=0;sprop-stereo=0;useinbandfec=1;usedtx=0");
    // The JS version patched the first opus fmtp anywhere in the SDP.
    let sections = split_sections(sdp);
    let mut done = false;
    sections
        .into_iter()
        .map(|sec| {
            if !done && sec.lines().any(|l| l.starts_with("a=rtpmap:") && l.to_lowercase().contains(" opus")) {
                done = true;
                set_opus_fmtp(sec, &params)
            } else {
                sec.to_string()
            }
        })
        .collect()
}

/// Screen audio (2nd audio section and later): stereo music quality.
pub fn set_screen_audio_sdp_params(sdp: &str) -> String {
    let params = format!("maxaveragebitrate={SCREEN_AUDIO_BITRATE_BPS};maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=1;sprop-stereo=1;useinbandfec=1;usedtx=0");
    let mut audio_seen = 0;
    split_sections(sdp)
        .into_iter()
        .map(|sec| {
            if !sec.starts_with("m=audio") {
                return sec.to_string();
            }
            audio_seen += 1;
            if audio_seen < 2 {
                sec.to_string()
            } else {
                set_opus_fmtp(sec, &params)
            }
        })
        .collect()
}

pub fn apply_audio_sdp_params(sdp: &str) -> String {
    set_screen_audio_sdp_params(&set_media_bitrates(sdp))
}

async fn set_sender_max_bitrate(sender: &RtcRtpSender, bps: u32, high_priority: bool) {
    let params = js::call(sender.as_ref(), "getParameters", &[]).unwrap_or_else(|_| js::obj());
    let enc = js::get(&params, "encodings");
    let arr: js_sys::Array = if enc.is_instance_of::<js_sys::Array>() && js_sys::Array::from(&enc).length() > 0 {
        enc.unchecked_into()
    } else {
        let a = js_sys::Array::of1(&js::obj());
        js::set(&params, "encodings", a.clone());
        a
    };
    let first = arr.get(0);
    js::set(&first, "maxBitrate", bps);
    if high_priority {
        js::set(&first, "networkPriority", "high");
    }
    if let Err(e) = js::call_async(sender.as_ref(), "setParameters", &[params]).await {
        crate::warn!("sender bitrate could not be applied: {}", js::js_err(e));
    }
}

pub async fn apply_audio_bitrate_to_peers() {
    let bps = audio_bitrate_kbps() * 1000;
    for (_, p) in state::peers() {
        let Some(pc) = p.borrow().pc.clone() else { continue };
        let sender = pc.get_senders().iter().map(|s| s.unchecked_into::<RtcRtpSender>()).find(|s| s.track().is_some_and(|t| t.kind() == "audio"));
        if let Some(s) = sender {
            set_sender_max_bitrate(&s, bps, false).await;
        }
    }
}

pub fn video_sender(pc: &RtcPeerConnection) -> Option<RtcRtpSender> {
    if let Some(s) = pc.get_senders().iter().map(|s| s.unchecked_into::<RtcRtpSender>()).find(|s| s.track().is_some_and(|t| t.kind() == "video")) {
        return Some(s);
    }
    pc.get_transceivers()
        .iter()
        .map(|t| t.unchecked_into::<RtcRtpTransceiver>())
        .find(|t| t.receiver().track().kind() == "video")
        .map(|t| t.sender())
}

// --- screen audio transceiver -----------------------------------------------

fn is_audio_transceiver(t: &RtcRtpTransceiver) -> bool {
    t.sender().track().is_some_and(|tr| tr.kind() == "audio") || t.receiver().track().kind() == "audio"
}

fn find_screen_audio_transceiver(p: &Peer) -> Option<RtcRtpTransceiver> {
    let pc = p.pc.as_ref()?;
    let list: Vec<RtcRtpTransceiver> = pc
        .get_transceivers()
        .iter()
        .map(|t| t.unchecked_into::<RtcRtpTransceiver>())
        .filter(|t| !js::get_bool(t, "stopped").unwrap_or(false) && is_audio_transceiver(t))
        .collect();
    if list.len() < 2 {
        return None; // old client or not negotiated yet
    }
    let last = list.last().cloned()?;
    if p.mic_transceiver.as_ref().is_some_and(|m| JsValue::from(m.clone()) == JsValue::from(last.clone())) {
        return None;
    }
    Some(last)
}

pub fn adopt_screen_audio_transceiver(pref: &PeerRef) -> Option<RtcRtpTransceiver> {
    {
        let p = pref.borrow();
        if let Some(t) = &p.screen_audio_transceiver {
            if !js::get_bool(t, "stopped").unwrap_or(false) {
                return Some(t.clone());
            }
        }
    }
    let tr = find_screen_audio_transceiver(&pref.borrow())?;
    if tr.direction() != RtcRtpTransceiverDirection::Sendrecv {
        tr.set_direction(RtcRtpTransceiverDirection::Sendrecv);
    }
    pref.borrow_mut().screen_audio_transceiver = Some(tr.clone());
    Some(tr)
}

pub fn send_screen_audio_to_peer(pref: &PeerRef, track: Option<web_sys::MediaStreamTrack>) -> bool {
    let Some(tr) = adopt_screen_audio_transceiver(pref) else { return false };
    let sender = tr.sender();
    let has = track.is_some();
    dom::spawn(async move {
        match js::await_promise(sender.replace_track(track.as_ref())).await {
            Ok(_) if has => set_sender_max_bitrate(&sender, SCREEN_AUDIO_BITRATE_BPS, true).await,
            Ok(_) => {}
            Err(e) => crate::warn!("screen audio track swap failed: {}", js::js_err(e)),
        }
    });
    true
}

pub fn push_screen_audio_if_sharing(pref: &PeerRef) {
    let (sharing, stream) = state::with(|s| (s.is_sharing, s.screen_stream.clone()));
    if !sharing {
        return;
    }
    if let Some(track) = stream.and_then(|s| s.get_audio_tracks().get(0).dyn_into::<web_sys::MediaStreamTrack>().ok()) {
        send_screen_audio_to_peer(pref, Some(track));
    }
}

fn new_audio_el() -> HtmlAudioElement {
    let a = HtmlAudioElement::new().expect("audio element");
    a.set_autoplay(true);
    dom::set_display(&a, "none");
    crate::audio::apply_speaker_to(&a);
    let _ = dom::body().append_child(&a);
    a
}

fn attach_peer_screen_audio(peer_id: &str, pref: &PeerRef, track: &web_sys::MediaStreamTrack) {
    let stream = MediaStream::new_with_tracks(&js_sys::Array::of1(track)).expect("stream");
    let el = {
        let mut p = pref.borrow_mut();
        if p.screen_chain.el.is_none() {
            p.screen_chain.el = Some(new_audio_el());
        }
        p.screen_chain.raw = Some(Clone::clone(&stream));
        p.screen_chain.el.clone().unwrap()
    };
    let ctx = state::with(|s| s.remote_audio_ctx.clone());
    let rebuilt = {
        let mut p = pref.borrow_mut();
        match (&p.screen_chain.gain, &ctx) {
            (Some(gain), Some(ctx)) if p.screen_chain.src.is_some() => {
                let gain = gain.clone();
                if let Some(old) = p.screen_chain.src.take() {
                    let _ = old.disconnect();
                }
                if let Ok(src) = ctx.create_media_stream_source(&stream) {
                    let _ = src.connect_with_audio_node(&gain);
                    p.screen_chain.src = Some(src);
                }
                if let Some(pump) = &p.screen_chain.pump {
                    pump.set_src_object(Some(&stream));
                }
                true
            }
            _ => false,
        }
    };
    if !rebuilt {
        el.set_src_object(Some(&stream));
    }
    volume::apply_peer_volume(peer_id, Some(Channel::Screen));
    dom::play(&el);
    crate::log!("Screen audio track received from {peer_id}");
}

// --- signalling ---------------------------------------------------------

pub fn send_signal_to_peer(peer_id: &str, signal: Value) {
    if crate::signaling::connected() {
        crate::signaling::send_internet_signal(peer_id, &signal);
    }
    if let Some(ip) = state::peer(peer_id).map(|p| p.borrow().ip.clone()) {
        if !ip.is_empty() && ip != "internet" {
            crate::bridge::send_udp_signal(&ip, &signal);
        }
    }
}

fn desc_json(pc: &RtcPeerConnection, local: bool) -> Option<Value> {
    let d = if local { pc.local_description() } else { pc.remote_description() }?;
    Some(json!({ "type": js::get_str(&d, "type"), "sdp": d.sdp() }))
}

fn sdp_init(kind: RtcSdpType, sdp: &str) -> RtcSessionDescriptionInit {
    let init = RtcSessionDescriptionInit::new(kind);
    init.set_sdp(sdp);
    init
}

/// Signals of one peer are processed strictly in order: the same signal can
/// arrive over UDP and MQTT almost simultaneously, and overlapping handlers
/// corrupt the signalling state.
pub fn handle_signal(id: &str, ip: &str, signal: Value) {
    if id.is_empty() || id == state::my_id() {
        return;
    }
    let id = id.to_string();
    let ip = ip.to_string();
    dom::spawn(async move {
        if !state::has_peer(&id) {
            crate::log!("signal from unknown peer {id}, creating the connection");
            handle_peer_discovered(Discovered {
                id: id.clone(),
                name: "Bilinmeyen Arkadaş".into(),
                ip: ip.clone(),
                signal: Some(signal.clone()),
                ..Default::default()
            })
            .await;
        }
        let Some(pref) = state::peer(&id) else { return };
        let start = {
            let mut p = pref.borrow_mut();
            p.signal_queue.push_back((ip, signal));
            !std::mem::replace(&mut p.signal_busy, true)
        };
        if !start {
            return;
        }
        loop {
            let next = pref.borrow_mut().signal_queue.pop_front();
            let Some((ip, sig)) = next else {
                pref.borrow_mut().signal_busy = false;
                break;
            };
            let pc = pref.borrow().pc.clone();
            if pc.is_some_and(|pc| is_current_pc(&id, &pc) && is_new_session(&pc, &sig)) {
                crate::log!("{id} started a new connection, rebuilding ours");
                let rest: Vec<_> = pref.borrow_mut().signal_queue.drain(..).collect();
                rebuild_peer(&id, 0.0).await;
                // Yeni teklif (ve adayları) yeni bağlantıda işlenir. Yanıt ise eski
                // teklifimizeydi: atılır, rebuild_peer yeni teklif gönderdi.
                if sig["type"] == "offer" {
                    handle_signal(&id, &ip, sig);
                    for (ip, s) in rest {
                        handle_signal(&id, &ip, s);
                    }
                }
                return;
            }
            process_signal(&id, &ip, sig).await;
        }
    });
}

async fn process_signal(id: &str, ip: &str, signal: Value) {
    let kind = signal["type"].as_str().unwrap_or("");
    if !is_valid_peer_id(id) || !matches!(kind, "offer" | "answer" | "ice" | "restart-req") {
        return;
    }
    if let Some(sdp) = signal.get("sdp").filter(|v| !v.is_null()) {
        if !sdp.is_object() || !sdp["sdp"].is_string() || sdp["sdp"].as_str().unwrap().len() > 1_000_000 {
            return;
        }
    }
    if signal.get("candidate").is_some_and(|c| c.to_string().len() > 100_000) {
        return;
    }
    let Some(pref) = state::peer(id) else { return };
    let Some(pc) = pref.borrow().pc.clone() else { return };
    {
        let mut p = pref.borrow_mut();
        p.last_seen = dom::now();
        if p.ip.is_empty() {
            p.ip = ip.to_string();
        }
    }
    let result: Result<(), JsValue> = async {
        match kind {
            "offer" => {
                let remote_sdp = signal["sdp"]["sdp"].as_str().unwrap_or("");
                // Duplicate offer: re-send our answer + candidates instead of
                // re-applying (the other side may have missed them).
                if pc.signaling_state() == RtcSignalingState::Stable && pc.remote_description().is_some_and(|d| d.sdp() == remote_sdp) {
                    if let Some(local) = pc.local_description().filter(|d| js::get_str(d, "type").as_deref() == Some("answer")) {
                        send_signal_to_peer(id, json!({ "type": "answer", "sdp": { "type": "answer", "sdp": local.sdp() } }));
                        let cands = pref.borrow().local_candidates.clone();
                        for c in cands {
                            send_signal_to_peer(id, json!({ "type": "ice", "candidate": c }));
                        }
                    }
                    return Ok(());
                }
                pref.borrow_mut().ip = ip.to_string();
                if pc.signaling_state() != RtcSignalingState::Stable {
                    crate::warn!("offer while signalling state is {:?}, rolling back", pc.signaling_state());
                    js::await_promise(pc.set_local_description(&RtcSessionDescriptionInit::new(RtcSdpType::Rollback))).await?;
                }
                js::await_promise(pc.set_remote_description(&sdp_init(RtcSdpType::Offer, remote_sdp))).await?;
                adopt_screen_audio_transceiver(&pref);
                let answer = js::await_promise(pc.create_answer()).await?;
                let sdp = apply_audio_sdp_params(&js::get_str(&answer, "sdp").unwrap_or_default());
                js::await_promise(pc.set_local_description(&sdp_init(RtcSdpType::Answer, &sdp))).await?;
                send_signal_to_peer(id, json!({ "type": "answer", "sdp": { "type": "answer", "sdp": sdp } }));
                push_screen_audio_if_sharing(&pref);
                drain_ice_queue(&pref, &pc).await;
            }
            "restart-req" => {
                if pref.borrow().is_initiator {
                    attempt_ice_restart(id);
                }
            }
            "answer" => {
                if pc.signaling_state() == RtcSignalingState::HaveLocalOffer {
                    let sdp = signal["sdp"]["sdp"].as_str().unwrap_or("");
                    js::await_promise(pc.set_remote_description(&sdp_init(RtcSdpType::Answer, sdp))).await?;
                    drain_ice_queue(&pref, &pc).await;
                } else {
                    crate::warn!("answer while signalling state is {:?} (duplicate copy, skipped)", pc.signaling_state());
                }
            }
            "ice" => {
                let c = &signal["candidate"];
                if c.is_null() || !c.is_object() {
                    return Ok(());
                }
                if c["sdpMid"].is_null() && c["sdpMLineIndex"].is_null() && c["candidate"].as_str().unwrap_or("").is_empty() {
                    return Ok(());
                }
                if ice::is_junk_candidate(c["candidate"].as_str().unwrap_or("")) {
                    return Ok(());
                }
                let init = RtcIceCandidateInit::new(c["candidate"].as_str().unwrap_or(""));
                if let Some(m) = c["sdpMid"].as_str() {
                    init.set_sdp_mid(Some(m));
                }
                if let Some(i) = c["sdpMLineIndex"].as_u64() {
                    init.set_sdp_m_line_index(Some(i as u16));
                }
                match RtcIceCandidate::new(&init) {
                    Ok(cand) => {
                        if pc.remote_description().is_some_and(|d| js::get_str(&d, "type").is_some_and(|t| !t.is_empty())) {
                            js::await_promise(pc.add_ice_candidate_with_opt_rtc_ice_candidate(Some(&cand))).await?;
                        } else {
                            pref.borrow_mut().ice_queue.push(cand);
                        }
                    }
                    Err(e) => crate::warn!("bad ICE candidate: {}", js::js_err(e)),
                }
            }
            _ => {}
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        crate::error!("signal error: {} (signal {kind}, state {:?})", js::js_err(e), pc.signaling_state());
    }
}

async fn drain_ice_queue(pref: &PeerRef, pc: &RtcPeerConnection) {
    loop {
        let next = {
            let mut p = pref.borrow_mut();
            if p.ice_queue.is_empty() {
                None
            } else {
                Some(p.ice_queue.remove(0))
            }
        };
        let Some(c) = next else { break };
        let _ = js::await_promise(pc.add_ice_candidate_with_opt_rtc_ice_candidate(Some(&c))).await;
    }
}

/// Escalation: after 2+ failed attempts (or when the audio watchdog asks)
/// and with TURN available, our own candidates are restricted to relay;
/// after two relay attempts we fall back to "all" (cycle all,all,relay,relay).
fn apply_ice_escalation_policy(pref: &PeerRef) {
    let (count, force) = {
        let mut p = pref.borrow_mut();
        p.restart_count += 1;
        (p.restart_count, std::mem::replace(&mut p.force_relay_next, false))
    };
    if state::with(|s| s.use_relay) {
        return;
    }
    let turn = ice::has_turn();
    let warp_window = state::with(|s| s.warp_detected || s.symmetric_nat_detected) && count <= 3;
    let want_relay = turn && (force || warp_window || count % 4 >= 2);
    let (pc, name) = {
        let p = pref.borrow();
        (p.pc.clone(), p.name.clone())
    };
    if let Some(pc) = pc {
        if pc.set_configuration_with_configuration(&ice::rtc_configuration(if want_relay { "relay" } else { "all" })).is_ok() && want_relay {
            crate::log!("{name}: local candidates restricted to relay (attempt {count})");
        }
    }
}

/// One-line snapshot of the voice path; also restarts a stalled player.
pub async fn log_voice_path_report(peer_id: &str, tag: &str) {
    let Some(pref) = state::peer(peer_id) else { return };
    let (pc, name, el) = {
        let p = pref.borrow();
        (p.pc.clone(), p.name.clone(), p.mic_chain.el.clone())
    };
    let Some(pc) = pc else { return };
    let Ok(stats) = js::await_promise(pc.get_stats()).await else { return };
    let mut by_id: HashMap<String, JsValue> = HashMap::new();
    let mut pair_id: Option<String> = None;
    let mut in_audio: Option<JsValue> = None;
    let mut out_audio: Option<JsValue> = None;
    for_each_stat(&stats, |r| {
        let ty = js::get_str(r, "type").unwrap_or_default();
        if let Some(id) = js::get_str(r, "id") {
            by_id.insert(id, r.clone());
        }
        if ty == "transport" {
            if let Some(s) = js::get_str(r, "selectedCandidatePairId") {
                pair_id = Some(s);
            }
        }
        if ty == "inbound-rtp" && js::get_str(r, "kind").as_deref() == Some("audio") {
            in_audio = Some(r.clone());
        }
        if ty == "outbound-rtp" && js::get_str(r, "kind").as_deref() == Some("audio") {
            out_audio = Some(r.clone());
        }
    });
    if pair_id.is_none() {
        for r in by_id.values() {
            if js::get_str(r, "type").as_deref() == Some("candidate-pair") && js::get_bool(r, "nominated") == Some(true) && js::get_str(r, "state").as_deref() == Some("succeeded") {
                pair_id = js::get_str(r, "id");
            }
        }
    }
    let pair = pair_id
        .and_then(|id| by_id.get(&id).cloned())
        .map(|cp| {
            let l = js::get_str(&cp, "localCandidateId").and_then(|i| by_id.get(&i).cloned()).unwrap_or(JsValue::UNDEFINED);
            let r = js::get_str(&cp, "remoteCandidateId").and_then(|i| by_id.get(&i).cloned()).unwrap_or(JsValue::UNDEFINED);
            let g = |v: &JsValue, k: &str| js::get_str(v, k).unwrap_or_else(|| "?".into());
            format!("{}/{}<->{}/{}", g(&l, "candidateType"), g(&l, "protocol"), g(&r, "candidateType"), g(&r, "protocol"))
        })
        .unwrap_or_else(|| "yok".into());
    let track = pc.get_receivers().iter().map(|r| r.unchecked_into::<web_sys::RtcRtpReceiver>().track()).find(|t| t.kind() == "audio");
    let deaf = state::with(|s| s.deafened);
    crate::log!(
        "VOICE PATH [{name}] ({tag}): pair={pair} | in={} | out={} | track={} | player={} | deafen={deaf}",
        in_audio.as_ref().map(|r| format!("{}pkt/{}B", num(r, "packetsReceived"), num(r, "bytesReceived"))).unwrap_or_else(|| "NONE".into()),
        out_audio.as_ref().map(|r| format!("{}pkt", num(r, "packetsSent"))).unwrap_or_else(|| "NONE".into()),
        track.as_ref().map(|t| format!("{:?}{}", t.ready_state(), if t.muted() { "/muted" } else { "" })).unwrap_or_else(|| "NONE".into()),
        el.as_ref().map(|e| format!("paused={} vol={} muted={} src={}", e.paused(), e.volume(), e.muted(), e.src_object().is_some())).unwrap_or_else(|| "NONE".into()),
    );
    // Self-repair: data flows but the player is silent (unless muted on purpose).
    if let (Some(inr), Some(el)) = (in_audio, el) {
        if num(&inr, "bytesReceived") > 0.0 && !deaf && !volume::intended_volume_is_zero(peer_id) && (el.paused() || el.muted() || el.volume() == 0.0 || el.src_object().is_none()) {
            crate::warn!("[{name}] audio arrives but the player was silent, restarting playback");
            toast::show(&format!("{} {}", display_name(peer_id, &name), t("toast.peerAudioRestarted")), Kind::Warn);
            if el.src_object().is_none() {
                if let Some(t) = track {
                    if let Ok(s) = MediaStream::new_with_tracks(&js_sys::Array::of1(&t)) {
                        el.set_src_object(Some(&s));
                    }
                }
            }
            volume::apply_peer_volume(peer_id, Some(Channel::Mic));
            let _ = js::await_promise(el.play().unwrap_or_else(|_| js_sys::Promise::resolve(&JsValue::UNDEFINED))).await;
        }
    }
}

/// Real ICE restart: the initiator creates and sends an iceRestart offer;
/// the other side asks for one. Exponential back-off 5→10→20→40 s.
pub fn attempt_ice_restart(peer_id: &str) {
    let Some(pref) = state::peer(peer_id) else { return };
    let now = dom::now();
    {
        let mut p = pref.borrow_mut();
        if p.pc.is_none() {
            return;
        }
        let backoff = (5000.0 * 2f64.powi(p.restart_backoff_step as i32)).min(40000.0);
        if p.last_restart_at > 0.0 && now - p.last_restart_at < backoff {
            return;
        }
        p.last_restart_at = now;
        p.restart_backoff_step += 1;
    }
    let initiator = pref.borrow().is_initiator;
    if !initiator {
        apply_ice_escalation_policy(&pref);
        send_signal_to_peer(peer_id, json!({ "type": "restart-req" }));
        return;
    }
    let id = peer_id.to_string();
    dom::spawn(async move {
        let Some(pc) = pref.borrow().pc.clone() else { return };
        let r: Result<(), JsValue> = async {
            if pc.signaling_state() == RtcSignalingState::HaveLocalOffer {
                if let Some(d) = desc_json(&pc, true) {
                    crate::log!("still waiting for an answer, re-sending offer + candidates -> {id}");
                    send_signal_to_peer(&id, json!({ "type": "offer", "sdp": d }));
                    let cands = pref.borrow().local_candidates.clone();
                    for c in cands {
                        send_signal_to_peer(&id, json!({ "type": "ice", "candidate": c }));
                    }
                    return Ok(());
                }
            }
            if pc.signaling_state() != RtcSignalingState::Stable {
                let _ = js::await_promise(pc.set_local_description(&RtcSessionDescriptionInit::new(RtcSdpType::Rollback))).await;
            }
            apply_ice_escalation_policy(&pref);
            let opts = crate::jsobj! { "iceRestart" => true };
            let offer = js::call_async(pc.as_ref(), "createOffer", &[opts]).await?;
            let sdp = apply_audio_sdp_params(&js::get_str(&offer, "sdp").unwrap_or_default());
            pref.borrow_mut().local_candidates.clear();
            js::await_promise(pc.set_local_description(&sdp_init(RtcSdpType::Offer, &sdp))).await?;
            crate::log!("ICE restart offer -> {id}");
            send_signal_to_peer(&id, json!({ "type": "offer", "sdp": { "type": "offer", "sdp": sdp } }));
            Ok(())
        }
        .await;
        if let Err(e) = r {
            crate::warn!("ICE restart failed: {}", js::js_err(e));
        }
    });
}

fn set_receiver_jitter_target(receiver: &JsValue, ms: f64) -> bool {
    if js::has(receiver, "jitterBufferTarget") {
        js::set(receiver, "jitterBufferTarget", ms);
        return true;
    }
    if js::has(receiver, "playoutDelayHint") {
        js::set(receiver, "playoutDelayHint", ms / 1000.0);
        return true;
    }
    false
}

/// Closed-loop jitter buffer: lower the target while concealment is low,
/// open it quickly when concealed samples exceed 2 %.
fn tune_jitter_buffer(pref: &PeerRef, pc: &RtcPeerConnection, concealed: f64, silent: f64, total: f64) {
    let next = {
        let mut p = pref.borrow_mut();
        if p.jitter_unsupported {
            return;
        }
        let d_concealed = ((concealed - silent) - p.last_concealed).max(0.0);
        let d_total = (total - p.last_total_samples).max(0.0);
        p.last_concealed = concealed - silent;
        p.last_total_samples = total;
        if d_total <= 0.0 {
            return;
        }
        let ratio = d_concealed / d_total;
        let cur = if p.jitter_target_ms > 0.0 { p.jitter_target_ms } else { JITTER_START_MS };
        let next = if ratio > JITTER_CONCEAL_LIMIT { (cur + 40.0).min(JITTER_MAX_MS) } else { (cur - 10.0).max(JITTER_MIN_MS) };
        if next == cur {
            return;
        }
        next
    };
    let receivers: Vec<JsValue> = pc.get_receivers().iter().filter(|r| r.unchecked_ref::<web_sys::RtcRtpReceiver>().track().kind() == "audio").collect();
    if receivers.is_empty() {
        return;
    }
    let mut applied = false;
    for r in &receivers {
        if set_receiver_jitter_target(r, next) {
            applied = true;
        }
    }
    let mut p = pref.borrow_mut();
    if applied {
        p.jitter_target_ms = next;
    } else {
        p.jitter_unsupported = true;
    }
}

/// Every 10 s until connected: re-offer/restart. Once connected: periodic
/// voice-path report, the "connected but no audio bytes" watchdog and the
/// jitter-buffer tuning (from the same getStats round).
fn watchdog_tick(peer_id: &str, pc: &RtcPeerConnection, wid: &Rc<std::cell::Cell<i32>>) {
    let Some(pref) = state::peer(peer_id) else {
        dom::clear_interval(wid.get());
        return;
    };
    let same = pref.borrow().pc.as_ref().is_some_and(|p| JsValue::from(p.clone()) == JsValue::from(pc.clone()));
    if !same {
        dom::clear_interval(wid.get());
        return;
    }
    let st = pc.ice_connection_state();
    if matches!(st, RtcIceConnectionState::Connected | RtcIceConnectionState::Completed) {
        let tick = {
            let mut p = pref.borrow_mut();
            p.checking_since = None;
            p.restart_backoff_step = 0;
            p.voice_report_tick += 1;
            p.voice_report_tick
        };
        let id = peer_id.to_string();
        if tick % 3 == 0 {
            let id2 = id.clone();
            dom::spawn(async move { log_voice_path_report(&id2, "periyodik").await });
        }
        let pc = pc.clone();
        dom::spawn(async move {
            let Ok(stats) = js::await_promise(pc.get_stats()).await else { return };
            let (mut bytes, mut concealed, mut silent, mut total) = (0.0, 0.0, 0.0, 0.0);
            for_each_stat(&stats, |r| {
                if js::get_str(r, "type").as_deref() != Some("inbound-rtp") || js::get_str(r, "kind").as_deref() != Some("audio") {
                    return;
                }
                bytes += num(r, "bytesReceived");
                concealed += num(r, "concealedSamples");
                silent += num(r, "silentConcealedSamples");
                total += num(r, "totalSamplesReceived");
            });
            let Some(pp) = state::peer(&id) else { return };
            if !pp.borrow().pc.as_ref().is_some_and(|p| JsValue::from(p.clone()) == JsValue::from(pc.clone())) {
                return;
            }
            tune_jitter_buffer(&pp, &pc, concealed, silent, total);
            let name = pp.borrow().name.clone();
            let last = pp.borrow().last_audio_bytes;
            if last.is_some_and(|l| bytes <= l) {
                let restart = {
                    let mut p = pp.borrow_mut();
                    p.audio_stall_ticks += 1;
                    if p.audio_stall_ticks >= 2 && p.audio_stall_restarts < 3 {
                        p.audio_stall_ticks = 0;
                        p.audio_stall_restarts += 1;
                        p.force_relay_next = true;
                        p.last_restart_at = 0.0;
                        Some(p.audio_stall_restarts)
                    } else {
                        None
                    }
                };
                if let Some(n) = restart {
                    crate::warn!("{name} looks connected but no audio flows ({bytes} bytes), relay ICE restart");
                    if n == 1 {
                        toast::show(&format!("{name} {}", t("toast.peerAudioRepairing")), Kind::Warn);
                    }
                    let id2 = id.clone();
                    dom::spawn(async move { log_voice_path_report(&id2, &format!("ses-kesintisi-{n}")).await });
                    attempt_ice_restart(&id);
                }
            } else {
                let mut p = pp.borrow_mut();
                p.audio_stall_ticks = 0;
                if bytes > p.last_audio_bytes.unwrap_or(0.0) {
                    if p.audio_stall_restarts > 0 {
                        drop(p);
                        toast::show(&format!("{name} {}", t("toast.peerAudioRepaired")), Kind::Info);
                        p = pp.borrow_mut();
                    }
                    p.audio_stall_restarts = 0;
                    p.force_relay_next = false;
                }
            }
            pp.borrow_mut().last_audio_bytes = Some(bytes);
        });
        return;
    }
    if js::get_str(pc, "connectionState").as_deref() == Some("closed") {
        dom::clear_interval(wid.get());
        return;
    }
    if st == RtcIceConnectionState::Checking {
        let since = {
            let mut p = pref.borrow_mut();
            *p.checking_since.get_or_insert(dom::now())
        };
        if dom::now() - since < 30000.0 {
            return;
        }
    } else {
        pref.borrow_mut().checking_since = None;
    }
    crate::log!("still no connection with {peer_id} ({st:?}), retrying");
    attempt_ice_restart(peer_id);
}

/// Teklifi kimliği büyük olan taraf yollar.
async fn create_peer_connection(d: &Discovered) {
    let peer_id = d.id.as_str();
    if state::has_peer(peer_id) {
        return;
    }
    let is_initiator = state::my_id().as_str() > peer_id;
    let Ok(pc) = RtcPeerConnection::new_with_configuration(&ice::rtc_configuration(ice::preferred_policy())) else {
        crate::error!("RTCPeerConnection could not be created");
        return;
    };
    if let Some(local) = state::with(|s| s.local_stream.clone()) {
        for t in local.get_tracks().iter() {
            let t: web_sys::MediaStreamTrack = t.unchecked_into();
            pc.add_track_0(&t, &local);
        }
    }
    let mic_transceiver = pc.get_transceivers().iter().map(|t| t.unchecked_into::<RtcRtpTransceiver>()).find(|t| t.sender().track().is_some_and(|tr| tr.kind() == "audio"));
    let screen_audio_transceiver = if is_initiator {
        let init = web_sys::RtcRtpTransceiverInit::new();
        init.set_direction(RtcRtpTransceiverDirection::Sendrecv);
        Some(pc.add_transceiver_with_str_and_init("audio", &init))
    } else {
        None
    };
    let (sharing, screen) = state::with(|s| (s.is_sharing, s.screen_stream.clone()));
    if let Some(sender) = video_sender(&pc) {
        if let (true, Some(screen)) = (sharing, &screen) {
            if let Ok(track) = screen.get_video_tracks().get(0).dyn_into::<web_sys::MediaStreamTrack>() {
                let s2 = sender.clone();
                dom::spawn(async move {
                    if js::await_promise(s2.replace_track(Some(&track))).await.is_ok() {
                        crate::screen::limit_video_bitrate(&s2);
                    }
                });
            }
        }
    }
    if let (Some(tr), true, Some(screen)) = (&screen_audio_transceiver, sharing, &screen) {
        if let Ok(track) = screen.get_audio_tracks().get(0).dyn_into::<web_sys::MediaStreamTrack>() {
            let sender = tr.sender();
            dom::spawn(async move {
                if js::await_promise(sender.replace_track(Some(&track))).await.is_ok() {
                    set_sender_max_bitrate(&sender, SCREEN_AUDIO_BITRATE_BPS, true).await;
                }
            });
        }
    }

    // ICE candidates.
    {
        let id = peer_id.to_string();
        let cb = Closure::<dyn FnMut(web_sys::RtcPeerConnectionIceEvent)>::new(move |e: web_sys::RtcPeerConnectionIceEvent| {
            let Some(c) = e.candidate() else { return };
            let line = c.candidate();
            if ice::is_junk_candidate(&line) {
                return;
            }
            ice::note_nat_from_candidate(&line);
            let j = json!({ "candidate": line, "sdpMid": c.sdp_mid(), "sdpMLineIndex": c.sdp_m_line_index(), "usernameFragment": js::get_str(&c, "usernameFragment") });
            if let Some(p) = state::peer(&id) {
                p.borrow_mut().local_candidates.push(j.clone());
            }
            send_signal_to_peer(&id, json!({ "type": "ice", "candidate": j }));
        });
        pc.set_onicecandidate(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    // ICE state.
    {
        let id = peer_id.to_string();
        let name = d.name.clone();
        let pc2 = pc.clone();
        let cb = Closure::<dyn FnMut()>::new(move || {
            if !is_current_pc(&id, &pc2) {
                return; // yeniden kurulan bağlantının eskisi
            }
            let st = pc2.ice_connection_state();
            crate::log!("ICE state [{name}]: {st:?}");
            match st {
                RtcIceConnectionState::Closed => remove_peer(&id),
                RtcIceConnectionState::Failed => {
                    crate::warn!("WebRTC connection to {name} failed, trying an ICE restart");
                    toast::show(&format!("{name} {}", t("toast.peerConnectionFailedRetrying")), Kind::Warn);
                    let id2 = id.clone();
                    dom::spawn(async move { ice::diagnose_failure(&id2).await });
                    attempt_ice_restart(&id);
                }
                RtcIceConnectionState::Disconnected => {
                    let (id2, pc3) = (id.clone(), pc2.clone());
                    dom::set_timeout(3000, move || {
                        let same = state::peer(&id2).and_then(|p| p.borrow().pc.clone()).is_some_and(|p| JsValue::from(p) == JsValue::from(pc3.clone()));
                        if same && pc3.ice_connection_state() == RtcIceConnectionState::Disconnected {
                            attempt_ice_restart(&id2);
                        }
                    });
                }
                RtcIceConnectionState::Connected | RtcIceConnectionState::Completed => {
                    if let Some(p) = state::peer(&id) {
                        p.borrow_mut().restart_count = 0;
                    }
                    crate::log!("WebRTC connected to {name}");
                    let id2 = id.clone();
                    dom::set_timeout(15000, move || dom::spawn(async move { log_voice_path_report(&id2, "bağlantı+15sn").await }));
                }
                _ => {}
            }
        });
        pc.set_oniceconnectionstatechange(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    // Tracks.
    {
        let id = peer_id.to_string();
        let cb = Closure::<dyn FnMut(web_sys::RtcTrackEvent)>::new(move |e: web_sys::RtcTrackEvent| on_track(&id, &e));
        pc.set_ontrack(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    // Data channel (the initiator creates it).
    let dc = if is_initiator {
        let init = web_sys::RtcDataChannelInit::new();
        init.set_ordered(true);
        let dc = pc.create_data_channel_with_data_channel_dict("app", &init);
        setup_data_channel(peer_id, &dc);
        Some(dc)
    } else {
        None
    };
    {
        let id = peer_id.to_string();
        let pc2 = pc.clone();
        let cb = Closure::<dyn FnMut(web_sys::RtcDataChannelEvent)>::new(move |e: web_sys::RtcDataChannelEvent| {
            let ch = e.channel();
            if ch.label() == "app" && is_current_pc(&id, &pc2) {
                if let Some(p) = state::peer(&id) {
                    p.borrow_mut().dc = Some(ch.clone());
                }
                setup_data_channel(&id, &ch);
            }
        });
        pc.set_ondatachannel(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }

    let video_el = dom::create("video").dyn_into::<HtmlVideoElement>().ok();
    if let Some(v) = &video_el {
        v.set_autoplay(true);
        js::set(v, "playsInline", true);
        v.set_muted(true);
    }
    let peer = Peer {
        id: peer_id.to_string(),
        name: d.name.clone(),
        avatar: d.avatar.clone(),
        ip: d.ip.clone(),
        friend_id: d.friend_id.clone(),
        joined_at: d.joined_at,
        plat: d.plat.clone(),
        is_initiator,
        last_seen: dom::now(),
        mic: true,
        pc: Some(pc.clone()),
        dc,
        video_el,
        mic_transceiver,
        screen_audio_transceiver,
        mic_chain: state::AudioChain { el: Some(new_audio_el()), ..Default::default() },
        ..Default::default()
    };
    let pref = Rc::new(RefCell::new(peer));
    state::with_mut(|s| {
        s.peers.insert(peer_id.to_string(), pref.clone());
    });

    if is_initiator {
        let r: Result<(), JsValue> = async {
            let offer = js::await_promise(pc.create_offer()).await?;
            let sdp = apply_audio_sdp_params(&js::get_str(&offer, "sdp").unwrap_or_default());
            js::await_promise(pc.set_local_description(&sdp_init(RtcSdpType::Offer, &sdp))).await?;
            send_signal_to_peer(peer_id, json!({ "type": "offer", "sdp": { "type": "offer", "sdp": sdp } }));
            Ok(())
        }
        .await;
        if let Err(e) = r {
            crate::error!("initial offer failed: {}", js::js_err(e));
        }
    }

    let wid = Rc::new(std::cell::Cell::new(0));
    let (id, pc2, w2) = (peer_id.to_string(), pc.clone(), wid.clone());
    wid.set(dom::set_interval(10000, move || watchdog_tick(&id, &pc2, &w2)));
    pref.borrow_mut().conn_watchdog = wid.get();
}

fn on_track(peer_id: &str, e: &web_sys::RtcTrackEvent) {
    let Some(pref) = state::peer(peer_id) else { return };
    let track = e.track();
    crate::log!("track from {peer_id}: {}", track.kind());
    if track.kind() == "audio" {
        adopt_screen_audio_transceiver(&pref);
        let is_screen = pref.borrow().screen_audio_transceiver.as_ref().is_some_and(|t| JsValue::from(t.clone()) == JsValue::from(e.transceiver()));
        if is_screen {
            attach_peer_screen_audio(peer_id, &pref, &track);
            return;
        }
        let stream = MediaStream::new_with_tracks(&js_sys::Array::of1(&track)).expect("stream");
        let ctx = state::with(|s| s.remote_audio_ctx.clone());
        let el = {
            let mut p = pref.borrow_mut();
            p.mic_chain.raw = Some(Clone::clone(&stream));
            match (p.mic_chain.gain.clone(), ctx) {
                (Some(gain), Some(ctx)) if p.mic_chain.src.is_some() => {
                    if let Some(old) = p.mic_chain.src.take() {
                        let _ = old.disconnect();
                    }
                    if let Ok(src) = ctx.create_media_stream_source(&stream) {
                        let _ = src.connect_with_audio_node(&gain);
                        p.mic_chain.src = Some(src);
                    }
                    if let Some(pump) = &p.mic_chain.pump {
                        pump.set_src_object(Some(&stream));
                    }
                }
                _ => {
                    if let Some(el) = &p.mic_chain.el {
                        el.set_src_object(Some(&stream));
                    }
                }
            }
            p.mic_chain.el.clone()
        };
        volume::apply_peer_volume(peer_id, Some(Channel::Mic));
        if let Some(el) = el {
            dom::play(&el);
        }
        crate::screen::recording_add_track(&track); // sonradan katılan da kayda girsin
        crate::speaking::setup(peer_id, &stream);
    } else if track.kind() == "video" {
        let stream = MediaStream::new_with_tracks(&js_sys::Array::of1(&track)).expect("stream");
        if let Some(v) = pref.borrow().video_el.clone() {
            v.set_src_object(Some(&stream));
            dom::play(&v);
        }
        if state::with(|s| s.active_control.as_deref() == Some(peer_id)) {
            if let Some(rv) = dom::by_id_as::<HtmlVideoElement>("remote-vid") {
                rv.set_src_object(Some(&stream));
                dom::play(&rv);
            }
        }
    }
}

pub fn dc_send(dc: &RtcDataChannel, msg: &Value) -> bool {
    dc.ready_state() == RtcDataChannelState::Open && dc.send_with_str(&msg.to_string()).is_ok()
}

pub fn setup_data_channel(peer_id: &str, dc: &RtcDataChannel) {
    dc.set_binary_type(web_sys::RtcDataChannelType::Arraybuffer);
    {
        let id = peer_id.to_string();
        let dc2 = dc.clone();
        let cb = Closure::<dyn FnMut()>::new(move || on_dc_open(&id, &dc2));
        dc.set_onopen(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    {
        let id = peer_id.to_string();
        let dc2 = dc.clone();
        let cb = Closure::<dyn FnMut()>::new(move || on_dc_close(&id, &dc2));
        dc.set_onclose(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    {
        let id = peer_id.to_string();
        let cb = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
            let data = e.data();
            if let Some(s) = data.as_string() {
                if s.len() > MAX_CONTROL_MESSAGE_SIZE {
                    return;
                }
                if let Ok(msg) = serde_json::from_str::<Value>(&s) {
                    crate::messages::handle_data_message(&id, msg, crate::messages::Via::Dc);
                }
            } else if let Ok(buf) = data.dyn_into::<js_sys::ArrayBuffer>() {
                if buf.byte_length() as usize > CHUNK_SIZE + 160 {
                    return;
                }
                let bytes = js_sys::Uint8Array::new(&buf);
                crate::files::on_room_chunk(&id, &bytes, true);
            }
        });
        dc.set_onmessage(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
}

async fn inbound_audio_packets(pc: &RtcPeerConnection) -> f64 {
    let Ok(stats) = js::await_promise(pc.get_stats()).await else { return 0.0 };
    let mut n = 0.0;
    for_each_stat(&stats, |r| {
        if js::get_str(r, "type").as_deref() == Some("inbound-rtp") && js::get_str(r, "kind").as_deref() == Some("audio") {
            n += num(r, "packetsReceived");
        }
    });
    n
}

/// Karşı taraf bağlantıyı kapattığında (çıkış, çökme, eski sürüm) veri kanalı
/// hemen kapanır. Ses de gelmiyorsa kişi 12-30 sn'lik zaman aşımı beklenmeden
/// düşürülür; odadaysa bir sonraki hello onu geri getirir.
fn on_dc_close(peer_id: &str, dc: &RtcDataChannel) {
    crate::log!("data channel closed: {peer_id}");
    let Some(p) = state::peer(peer_id) else { return };
    let pc = {
        let mut p = p.borrow_mut();
        // Eş bu arada yeniden bağlandıysa eski kanalın geç kalan kapanışı yeni
        // bağlantının gecikme ölçümünü durdurmasın.
        if p.dc.as_ref().is_some_and(|cur| !same_js(cur, dc)) {
            return;
        }
        dom::clear_interval(std::mem::take(&mut p.ping_interval));
        p.dc_open_at = 0.0;
        p.pc.clone()
    };
    let Some(pc) = pc else { return };
    let id = peer_id.to_string();
    dom::spawn(async move {
        dom::sleep(1500).await;
        let before = inbound_audio_packets(&pc).await;
        dom::sleep(500).await;
        if is_current_pc(&id, &pc) && !dc_open(&id) && inbound_audio_packets(&pc).await <= before {
            crate::log!("{id} closed the connection");
            remove_peer(&id);
        }
    });
}

fn on_dc_open(peer_id: &str, dc: &RtcDataChannel) {
    crate::log!("data channel open: {peer_id}");
    let Some(pref) = state::peer(peer_id) else { return };
    {
        let mut p = pref.borrow_mut();
        p.dc = Some(dc.clone());
        p.dc_open_at = dom::now();
        p.last_dc_at = dom::now();
    }
    let dc2 = dc.clone();
    let old = std::mem::take(&mut pref.borrow_mut().ping_interval);
    dom::clear_interval(old);
    let iv = dom::set_interval(2000, move || {
        dc_send(&dc2, &json!({ "type": "ping-req", "ts": dom::now() }));
    });
    pref.borrow_mut().ping_interval = iv;
    let (mic, deaf, founder, sharing, screen, lobbies) =
        state::with(|s| (s.mic_enabled, s.deafened, s.is_room_founder, s.is_sharing, s.screen_stream.clone(), s.lobbies.clone()));
    dc_send(dc, &json!({ "type": "state", "mic": mic, "deaf": deaf }));
    if founder {
        // Önce iddia (alıcı kurucusunu buna göre kurar), sonra ayarların tamamı:
        // geç katılan ileride kurucu olursa oda ayarları kaybolmasın.
        crate::moderation::broadcast_founder_claim(Some(peer_id));
        dc_send(dc, &crate::moderation::settings_update_msg());
    }
    if sharing {
        let audio = screen.is_some_and(|s| s.get_audio_tracks().length() > 0);
        dc_send(dc, &json!({ "type": "sharing", "sharing": true, "audio": audio }));
    }
    if !lobbies.is_empty() {
        dc_send(dc, &json!({ "type": "lobby-list-sync", "lobbies": lobbies }));
    }
    // Late joiners: bring them into the activity that is open right now.
    crate::activities::sync_new_peer(peer_id, dc);
}

fn finalize_outgoing(msg: &mut Value) {
    if let Some(lobby) = state::with(|s| s.active_lobby_id.clone()) {
        msg["lobbyId"] = json!(lobby);
    }
    if msg.get("_mid").and_then(|v| v.as_str()).is_none() {
        msg["_mid"] = json!(crate::util::uuid());
    }
}

/// Sends to everyone in the room: over MQTT (relay for peers whose data
/// channel is down) and every open data channel. Receivers de-duplicate by `_mid`.
pub fn broadcast(mut msg: Value) {
    if state::with(|s| s.active_lobby_id.is_some() && s.is_lobby_host) {
        let t = msg["type"].as_str().unwrap_or("");
        if matches!(t, "wt-load" | "uno-state" | "poll_start" | "wheel_ready") {
            crate::lobbies::mark_playing();
        }
    }
    finalize_outgoing(&mut msg);
    let (room, my_id) = state::with(|s| (s.room.clone(), s.my_id.clone()));
    if !room.is_empty() {
        crate::signaling::publish(&format!("teamsync/room/{room}/broadcast"), &json!({ "type": "room-broadcast", "id": my_id, "payload": msg }));
    }
    let text = msg.to_string();
    for (_, p) in state::peers() {
        if let Some(dc) = p.borrow().dc.clone() {
            if dc.ready_state() == RtcDataChannelState::Open {
                let _ = dc.send_with_str(&text);
            }
        }
    }
}

/// Sends to one peer (MQTT private topic + data channel).
pub fn broadcast_to(peer_id: &str, mut msg: Value) {
    finalize_outgoing(&mut msg);
    let (room, my_id) = state::with(|s| (s.room.clone(), s.my_id.clone()));
    // Uzaktan kontrol paketleri (basılan tuşlar, fare) yalnızca eşin kendi
    // şifreli kanalından gider; herkese açık sunuculara hiç yazılmaz.
    let control = msg["type"].as_str().is_some_and(|t| t.starts_with("ctrl-"));
    if !room.is_empty() && !control {
        crate::signaling::publish(
            &format!("teamsync/room/{room}/private/{peer_id}"),
            &json!({ "type": "room-private", "id": my_id, "target": peer_id, "payload": msg }),
        );
    }
    if let Some(dc) = state::peer(peer_id).and_then(|p| p.borrow().dc.clone()) {
        dc_send(&dc, &msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SDP: &str = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;useinbandfec=1\r\nm=video 9 UDP 96\r\na=rtpmap:96 VP8/90000\r\nm=audio 9 UDP 111\r\na=rtpmap:111 opus/48000/2\r\n";

    #[test]
    fn session_id() {
        assert_eq!(sdp_session("v=0\r\no=- 46117317 2 IN IP4 127.0.0.1\r\ns=-\r\n").as_deref(), Some("46117317"));
        assert_eq!(sdp_session("v=0\r\n"), None);
    }

    #[test]
    fn sdp_params() {
        let out = apply_audio_sdp_params(SDP);
        assert!(out.contains("a=fmtp:111 minptime=10;maxaveragebitrate=128000;maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=0;sprop-stereo=0;useinbandfec=1;usedtx=0\r\n"), "{out}");
        assert!(out.contains("a=rtpmap:111 opus/48000/2\r\na=fmtp:111 maxaveragebitrate=128000;maxplaybackrate=48000;sprop-maxcapturerate=48000;stereo=1;sprop-stereo=1;useinbandfec=1;usedtx=0\r\n"), "{out}");
        assert_eq!(out.matches("m=").count(), 3);
    }
}
