//! Room data-message router (port of handleDataMessage, renderer.js
//! L5972-6590). Messages arrive over a data channel or the MQTT relay and
//! are de-duplicated by `_mid`.

use crate::i18n::t;
use crate::moderation::{self, can_moderate_target};
use crate::{chat, dom, rtc, state, toast, users, util, video, volume};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::VecDeque;

thread_local! {
    static PROCESSED: RefCell<(std::collections::HashSet<String>, VecDeque<String>)> = RefCell::new(Default::default());
}

const ACTIVITY_TYPES: &[&str] = &[
    "activity_change", "poll_start", "poll_vote", "poll_end", "poll_reset", "lvs_sync", "wheel_items", "wheel_ready", "wheel_reset", "wheel_spin",
    "wheel_result_close",
];

/// Mesajın geldiği yol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Dc,
    Mqtt,
}

// Yetki taşıyan komutlar yalnızca o eşin kendi veri kanalından kabul edilir:
// MQTT'deki gönderen kimliği gönderenin kendi beyanıdır, oda kimliğini bilen
// biri kurucu kılığında atma/yasaklama/susturma ya da uzaktan klavye-fare
// olayı gönderebiliyordu. Her mesaj iki yoldan da gittiği için işlev kaybı olmaz.
const DC_ONLY_TYPES: &[&str] = &[
    "kick_peer", "ban_peer", "force_mute", "force_unmute", "set_moderator", "transfer_ownership", "founder_settings_update", "set_bitrate", "chat_ban",
    "founder_claim", "conn_score", "peer_leave",
];

fn requires_data_channel(ty: &str) -> bool {
    DC_ONLY_TYPES.contains(&ty) || ty.starts_with("ctrl-")
}

pub fn is_activity_msg(t: &str) -> bool {
    ["wt-", "uno-", "vv-", "sb-", "namecity-"].iter().any(|p| t.starts_with(p)) || ACTIVITY_TYPES.contains(&t)
}

fn seen_before(mid: &str) -> bool {
    PROCESSED.with(|p| {
        let (set, order) = &mut *p.borrow_mut();
        if !set.insert(mid.to_string()) {
            return true;
        }
        order.push_back(mid.to_string());
        if order.len() > 500 {
            if let Some(old) = order.pop_front() {
                set.remove(&old);
            }
        }
        false
    })
}

fn s<'a>(msg: &'a Value, k: &str) -> &'a str {
    msg.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

fn show_error_modal(text: &str) {
    dom::set_text_id("error-text", text);
    dom::class_id("error-modal", "hidden", false);
}

fn ping_class(ms: f64) -> &'static str {
    if ms < 50.0 {
        "uping ping-good"
    } else if ms < 120.0 {
        "uping ping-ok"
    } else {
        "uping ping-bad"
    }
}

pub fn handle_data_message(peer_id: &str, msg: Value, via: Via) {
    if !util::is_valid_peer_id(peer_id) || !msg.is_object() {
        return;
    }
    let ty = s(&msg, "type").to_string();
    if ty.is_empty() || ty.len() > 64 {
        return;
    }
    if via == Via::Dc {
        if let Some(p) = state::peer(peer_id) {
            p.borrow_mut().last_dc_at = dom::now();
        }
    } else if requires_data_channel(&ty) {
        // `_mid` ayıklamasından ÖNCE: yoksa önce gelen MQTT kopyası düşürülüp
        // gerçek kanal kopyası "tekrar" sayılırdı.
        return;
    }
    if let Some(mid) = msg.get("_mid") {
        let Some(mid) = mid.as_str().filter(|m| m.len() <= 128) else { return };
        if seen_before(mid) {
            return;
        }
    }
    // The whiteboard handles its own packets (wb2-*, legacy draw/wb-clear/wb-sync).
    if crate::activities::whiteboard::handle_message(peer_id, &msg) {
        return;
    }
    if handle_room_control(peer_id, &ty, &msg) {
        return;
    }
    if crate::lobbies::handle_message(peer_id, &ty, &msg) {
        return;
    }

    let Some(peer) = state::peer(peer_id) else { return };
    // Any data (pings included) proves the link is alive even if MQTT stalls.
    peer.borrow_mut().last_seen = dom::now();

    if is_activity_msg(&ty) {
        // Lobby-less activities: undefined vs null must compare equal.
        let lobby = msg.get("lobbyId").and_then(|v| v.as_str()).map(str::to_string);
        if lobby != state::with(|s| s.active_lobby_id.clone()) {
            return;
        }
    }

    let peer_name = peer.borrow().name.clone();
    match ty.as_str() {
        "ping-req" => {
            if let Some(dc) = peer.borrow().dc.clone() {
                rtc::dc_send(&dc, &json!({ "type": "ping-res", "ts": msg["ts"] }));
            }
        }
        "ping-res" => {
            let Some(ts) = msg["ts"].as_f64() else { return };
            let latency = dom::now() - ts;
            let smoothed = {
                let mut p = peer.borrow_mut();
                let v = match p.latency_ms {
                    None => latency,
                    Some(prev) => (0.3 * latency + 0.7 * prev).round(),
                };
                p.latency_ms = Some(v);
                v
            };
            if let Some(el) = dom::by_id(&format!("ping-{peer_id}")) {
                dom::set_text(&el, &format!("{}ms", smoothed.round()));
                el.set_class_name(ping_class(smoothed));
            }
            // Serverless: "my ping" is the average over peers.
            let pings: Vec<f64> = state::peers().iter().filter_map(|(_, p)| p.borrow().latency_ms).collect();
            if let Some(el) = dom::by_id("ping-self") {
                if pings.is_empty() {
                    dom::set_text(&el, "--ms");
                    el.set_class_name("uping ping-ok");
                } else {
                    let avg = (pings.iter().sum::<f64>() / pings.len() as f64).round();
                    dom::set_text(&el, &format!("{avg}ms"));
                    el.set_class_name(ping_class(avg));
                }
            }
        }
        "state" => {
            {
                let mut p = peer.borrow_mut();
                if let Some(v) = msg["mic"].as_bool() {
                    p.mic = v;
                }
                if let Some(v) = msg["deaf"].as_bool() {
                    p.deaf = v;
                }
            }
            users::update_user_ui(peer_id);
        }
        "sharing" => {
            let sharing = msg["sharing"].as_bool().unwrap_or(false);
            let video_el = {
                let mut p = peer.borrow_mut();
                p.sharing = sharing;
                // Old clients omit `audio` → no screen-audio slider.
                p.screen_audio = sharing && msg["audio"].as_bool().unwrap_or(false);
                p.video_el.clone()
            };
            if sharing {
                if let Some(v) = video_el {
                    video::add_video_card(peer_id, &volume::display_name(peer_id, &peer_name), &v, true);
                }
            } else {
                video::remove_video_card(peer_id, true);
                if crate::control::active_host().as_deref() == Some(peer_id) {
                    crate::control::close_active_control_session(false);
                    toast::info(&t("toast.controlRevokedShareEnded"));
                }
            }
            users::update_user_ui(peer_id);
        }
        "chat" | "chat-enc" => {
            let id = peer_id.to_string();
            dom::spawn(async move { on_chat(&id, &peer_name, &msg).await });
        }
        "file-meta" | "file-done" => crate::files::handle_message(peer_id, &ty, &msg),
        t if t.starts_with("ctrl-") => crate::control::handle_message(peer_id, &peer_name, t, &msg),
        _ => crate::activities::handle_message(peer_id, &ty, &msg),
    }
}

async fn on_chat(peer_id: &str, name: &str, msg: &Value) {
    if chat::is_chat_banned(peer_id) {
        return;
    }
    let mut censored = msg["isCensored"].as_bool().unwrap_or(false);
    let mut violation = msg["sfwViolation"].as_bool().unwrap_or(false);
    let text = if msg["type"] == "chat-enc" {
        let Some(key) = state::with(|s| s.crypto_key) else {
            chat::append_chat(peer_id, name, "[Kilitli Mesaj]", false);
            return;
        };
        match crate::crypto::decrypt_msg(&msg["data"], &key) {
            Some(d) => d,
            None => {
                chat::append_chat(peer_id, name, "[Şifre Çözülemedi]", false);
                return;
            }
        }
    } else {
        s(msg, "text").to_string()
    };
    let mut safe = text.clone();
    if !censored && !text.is_empty() {
        let res = chat::check_text_with_ai(&text).await;
        if !res.ok {
            censored = true;
            violation = true;
            safe = res.text;
        }
    }
    if violation && chat::register_sfw_chat_violation(peer_id) {
        return;
    }
    chat::append_chat(peer_id, name, &safe, censored);
}

/// Founder/moderator protocol; returns true when handled.
fn handle_room_control(peer_id: &str, ty: &str, msg: &Value) -> bool {
    let from_founder = state::with(|s| s.founder_id.as_deref() == Some(peer_id));
    let my_id = state::my_id();
    let target = s(msg, "targetId").to_string();
    match ty {
        // Birebir aramada karşı taraf kapattı.
        "call_end" => {
            let fid = state::peer(peer_id).and_then(|p| p.borrow().friend_id.clone());
            crate::teams::direct_call::on_remote_end(msg["roomId"].as_str(), peer_id, fid.as_deref());
            true
        }
        // Karşı taraf odadan çıktığını söyledi: zaman aşımı beklenmez.
        "peer_leave" => {
            rtc::on_peer_leave(peer_id);
            true
        }
        "founder_claim" => {
            moderation::on_founder_claim(peer_id, msg);
            true
        }
        "conn_score" => {
            moderation::on_conn_score(peer_id, msg);
            true
        }
        "transfer_ownership" => {
            moderation::on_transfer(peer_id, msg);
            true
        }
        "founder_settings_update" => {
            // Server-wide settings are accepted only from the real founder.
            if !from_founder {
                return true;
            }
            let sfw_on = state::with_mut(|st| {
                if let Some(v) = msg["friendsOnlyMode"].as_bool() {
                    st.friends_only_mode = v;
                }
                if let Some(v) = msg["gameMode"].as_bool() {
                    st.game_mode = v;
                }
                if let Some(v) = msg.get("sfwChatBanEnabled").filter(|v| !v.is_null()) {
                    st.sfw_chat_ban_enabled = v.as_bool().unwrap_or(false);
                }
                if let Some(v) = msg.get("sfwChatBanThreshold").filter(|v| !v.is_null()) {
                    let n = v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(3);
                    st.sfw_chat_ban_threshold = n.clamp(1, 100) as u32;
                }
                let sfw = msg["sfwMode"].as_bool();
                if let Some(v) = sfw {
                    st.sfw_mode = v;
                }
                sfw
            });
            if let Some(on) = msg["autoHost"].as_bool() {
                moderation::apply_auto_host(on);
            }
            if sfw_on == Some(true) {
                crate::room::censor_room_title();
                chat::load_ai_filter();
            }
            true
        }
        "chat_ban" => {
            if !from_founder || target.is_empty() || target == my_id {
                return true;
            }
            let banned = msg["banned"].as_bool().unwrap_or(false);
            state::with_mut(|s| {
                if banned {
                    s.chat_banned_ids.insert(target.clone());
                } else {
                    s.chat_banned_ids.remove(&target);
                    s.chat_violation_counts.remove(&target);
                }
            });
            if let Some(p) = state::peer(&target) {
                let n = p.borrow().name.clone();
                let n = if n.is_empty() { t("toast.defaultPlayerName") } else { n };
                if banned {
                    toast::danger(&format!("{n} {}", t("toast.chatBannedSuffix")));
                } else {
                    toast::ok(&format!("{n} {}", t("toast.chatBanRemovedSuffix")));
                }
            }
            true
        }
        "check_friend" => {
            if util::is_valid_peer_id(&target) {
                let fid = state::peer(&target).and_then(|p| p.borrow().friend_id.clone());
                if rtc::is_real_friend_peer(&target, fid.as_deref()) {
                    rtc::broadcast(json!({ "type": "friend_confirmed", "targetId": target, "byId": my_id }));
                }
            }
            true
        }
        "friend_confirmed" => {
            if state::with(|s| s.is_room_founder) && util::is_valid_peer_id(&target) && rtc::cancel_friend_check(&target) {
                crate::log!("peer {target} confirmed as friend by {}", s(msg, "byId"));
            }
            true
        }
        "kick_peer" => {
            if !can_moderate_target(peer_id, &target) {
                return true;
            }
            if target == my_id {
                crate::room::disconnect_app();
                let reason = msg["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or("Bilinmeyen sebep.");
                show_error_modal(&format!("Sunucudan atıldınız: {reason}"));
            } else {
                rtc::remove_peer(&target);
            }
            true
        }
        "force_mute" | "force_unmute" => {
            if !can_moderate_target(peer_id, &target) {
                return true;
            }
            let mute = ty == "force_mute";
            state::with_mut(|s| {
                if mute {
                    s.server_muted_ids.insert(target.clone());
                } else {
                    s.server_muted_ids.remove(&target);
                }
            });
            if target == my_id {
                // Keep the user's own preference (self_mic_on); restore it on unmute.
                state::with_mut(|s| s.server_muted = mute);
                crate::mic::apply_mic_state();
                if mute {
                    toast::danger(&t("toast.mutedByFounder"));
                } else {
                    toast::ok(&t("toast.unmuted"));
                }
            }
            true
        }
        "ban_peer" => {
            if !from_founder {
                return true;
            }
            state::with_mut(|s| {
                s.banned_ids.insert(target.clone());
            });
            if target == my_id {
                crate::room::disconnect_app();
                show_error_modal("Bu sunucudan kalıcı olarak yasaklandınız.");
            } else {
                rtc::remove_peer(&target);
            }
            true
        }
        "set_bitrate" => {
            if from_founder {
                let v = msg["value"].as_i64().or_else(|| msg["value"].as_str().and_then(|s| s.trim().parse().ok()));
                if let Some(kbps) = v.filter(|k| *k > 0) {
                    state::with_mut(|s| s.audio_bitrate = kbps as u32);
                    dom::spawn(rtc::apply_audio_bitrate_to_peers());
                }
            }
            true
        }
        "set_moderator" => {
            if !from_founder {
                return true;
            }
            let on = msg["value"].as_bool().unwrap_or(false);
            state::with_mut(|s| {
                if on {
                    s.moderators.insert(target.clone());
                } else {
                    s.moderators.remove(&target);
                }
            });
            users::refresh_user_role_badge(&target);
            if target == my_id {
                users::update_founder_menu_visibility();
                if on {
                    toast::ok(&t("toast.moderatorGranted"));
                } else {
                    toast::info(&t("toast.moderatorRevoked"));
                }
            }
            true
        }
        _ => false,
    }
}
