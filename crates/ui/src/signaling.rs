//! Room signalling over MQTT (`teamsync/room/<room>/…`): periodic `hello`
//! announcements (with the founder's authority: room name, moderators, bans,
//! server mutes, bitrate, SFW settings, shared TURN), WebRTC signals and
//! room messages relayed for peers whose data channel is not open.

use crate::dom;
use crate::mqtt::{self, Client, PubOpts};
use crate::rtc;
use crate::state;
use crate::util::is_valid_peer_id;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    static CLIENT: RefCell<Option<Rc<Client>>> = const { RefCell::new(None) };
    static SESSION: Cell<u32> = const { Cell::new(0) };
    static ANNOUNCE: dom::Interval = const { dom::Interval::new() };
}

pub fn client() -> Option<Rc<Client>> {
    CLIENT.with(|c| c.borrow().clone())
}

pub fn connected() -> bool {
    client().is_some_and(|c| c.connected())
}

pub fn publish(topic: &str, msg: &Value) {
    if let Some(c) = client() {
        if c.connected() {
            c.publish(topic, &msg.to_string(), PubOpts::default());
        }
    }
}

pub fn publish_bytes(topic: &str, bytes: &[u8]) {
    if let Some(c) = client() {
        if c.connected() {
            c.publish_bytes(topic, bytes, PubOpts::QOS1);
        }
    }
}

pub fn stop() {
    ANNOUNCE.with(|a| a.clear());
    SESSION.with(|s| s.set(s.get() + 1));
    if let Some(c) = CLIENT.with(|c| c.borrow_mut().take()) {
        c.end();
    }
}

/// A founder claim is only accepted when no founder is known, the claimant
/// already is the founder, or the known founder has left the room. A room id
/// alone must not let anyone take the founder's powers.
pub fn accept_founder_claim(id: &str) -> bool {
    if !is_valid_peer_id(id) || id == state::my_id() {
        return false;
    }
    state::with(|s| {
        if s.is_room_founder {
            return false;
        }
        match &s.founder_id {
            None => true,
            Some(f) if f == id => true,
            Some(f) => !s.peers.contains_key(f),
        }
    })
}

pub fn send_internet_signal(target: &str, signal: &Value) {
    let (room, my_id, my_name) = state::with(|s| (s.room.clone(), s.my_id.clone(), s.my_name.clone()));
    publish(&format!("teamsync/room/{room}/{target}"), &json!({ "type": "signal", "id": my_id, "name": my_name, "target": target, "signal": signal }));
}

fn hello_payload() -> Value {
    let s = state::with(|s| {
        json!({
            "type": "hello",
            "id": s.my_id,
            "name": s.my_name,
            "friendId": if s.friend_id.is_empty() { Value::Null } else { json!(s.friend_id) },
            "avatar": s.my_avatar,
            "isRoomFounder": s.is_room_founder,
            "isModerator": s.moderators.contains(&s.my_id),
            "joinedAt": s.joined_at,
            "sfwMode": s.sfw_mode,
        })
    });
    let mut s = s;
    let founder = state::with(|st| st.is_room_founder);
    if founder {
        state::with(|st| {
            s["sfwChatBanEnabled"] = json!(st.sfw_chat_ban_enabled);
            s["sfwChatBanThreshold"] = json!(st.sfw_chat_ban_threshold);
            s["chatBannedIds"] = json!(st.chat_banned_ids.iter().collect::<Vec<_>>());
            s["roomName"] = json!(st.room_name.as_deref().map(teamsync_core::filter::censor));
            s["moderators"] = json!(st.moderators.iter().collect::<Vec<_>>());
            s["bannedIds"] = json!(st.banned_ids.iter().collect::<Vec<_>>());
            s["serverMutedIds"] = json!(st.server_muted_ids.iter().collect::<Vec<_>>());
        });
        s["audioBitrate"] = json!(rtc::audio_bitrate_kbps());
    }
    s["turn"] = json!(crate::ice::shareable_turn());
    if let Some(p) = crate::shell::status::room_presence() {
        s["presence"] = p;
    }
    s
}

pub fn setup_internet_signaling(room_id: &str, my_id: &str) {
    stop();
    let session = SESSION.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let id = my_id.to_string();
    let client = Client::new("oda", move || format!("sig-{id}-{}", crate::util::rand_hex(6)));
    CLIENT.with(|c| *c.borrow_mut() = Some(client.clone()));

    let room = room_id.to_string();
    let weak = Rc::downgrade(&client);
    client.on_connect(move || {
        let Some(c) = weak.upgrade() else { return };
        if SESSION.with(|s| s.get()) != session {
            return;
        }
        crate::log!("Connected to the internet signalling broker (MQTT)");
        // qos 1, or the broker downgrades QoS-1 file chunks to 0 on delivery.
        c.subscribe(&format!("teamsync/room/{room}/#"), 1);
        let (room2, weak2) = (room.clone(), Rc::downgrade(&c));
        ANNOUNCE.with(|a| {
            a.set(3000, move || {
                let Some(c) = weak2.upgrade() else { return };
                if c.connected() {
                    let me = state::my_id();
                    c.publish(&format!("teamsync/room/{room2}/{me}"), &hello_payload().to_string(), PubOpts::default());
                }
            })
        });
        dom::set_timeout(1000, || rtc::broadcast(json!({ "type": "lobby-sync-request" })));
    });

    let weak = Rc::downgrade(&client);
    client.on_message(move |topic, payload| {
        let Some(c) = weak.upgrade() else { return };
        if !self::client().is_some_and(|cur| Client::ptr_eq(&cur, &c)) {
            return;
        }
        on_message(topic, payload);
    });
}

fn on_message(topic: &str, payload: &mqtt::Payload) {
    if payload.len() > rtc::MAX_CONTROL_MESSAGE_SIZE + rtc::CHUNK_SIZE {
        return;
    }
    if topic.ends_with("/file") {
        let bytes = js_sys::Uint8Array::from(payload.as_slice());
        crate::files::on_room_chunk("", &bytes, false);
        return;
    }
    let Some(data) = mqtt::payload_json(payload) else { return };
    let Some(ty) = data["type"].as_str().filter(|t| t.len() <= 64) else { return };
    let Some(id) = data["id"].as_str().filter(|i| is_valid_peer_id(i)) else { return };
    if id == state::my_id() {
        return;
    }
    let id = id.to_string();
    match ty {
        "hello" => on_hello(&id, &data),
        "signal" if data["target"].as_str() == Some(state::my_id().as_str()) => {
            let signal = data["signal"].clone();
            let name = data["name"].as_str().unwrap_or("Bilinmeyen").to_string();
            let avatar = data["avatar"].as_str().map(str::to_string);
            let founder = data["isRoomFounder"].as_bool().unwrap_or(false);
            dom::spawn(async move {
                if !state::has_peer(&id) {
                    rtc::handle_peer_discovered(rtc::Discovered {
                        id: id.clone(),
                        name,
                        ip: "internet".into(),
                        avatar,
                        is_founder: founder,
                        is_moderator: false,
                        friend_id: None,
                        joined_at: 0.0,
                    })
                    .await;
                }
                if let Some(p) = state::peer(&id) {
                    {
                        let mut p = p.borrow_mut();
                        p.ip = "internet".into();
                        p.last_seen = dom::now();
                    }
                    rtc::handle_signal(&id, "internet", signal);
                }
            });
        }
        "room-broadcast" | "room-private" => {
            let payload = &data["payload"];
            if !payload.is_object() {
                return;
            }
            if ty == "room-private" && data["target"].as_str() != Some(state::my_id().as_str()) {
                return;
            }
            if let Some(p) = state::peer(&id) {
                p.borrow_mut().last_seen = dom::now();
            }
            crate::messages::handle_data_message(&id, payload.clone());
        }
        _ => {}
    }
}

fn id_set(v: &Value) -> std::collections::HashSet<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| is_valid_peer_id(x)).take(200).map(str::to_string).collect())
        .unwrap_or_default()
}

fn on_hello(id: &str, data: &Value) {
    let founder_claim = data["isRoomFounder"].as_bool().unwrap_or(false) && accept_founder_claim(id);
    if founder_claim && data["sfwMode"].as_bool() == Some(true) && !state::with(|s| s.sfw_mode) {
        state::with_mut(|s| s.sfw_mode = true);
        crate::chat::load_ai_filter();
    }
    if founder_claim {
        state::with_mut(|s| s.founder_id = Some(id.to_string()));
        crate::users::refresh_user_role_badge(id);
        if let Some(b) = data["sfwChatBanEnabled"].as_bool() {
            state::with_mut(|s| s.sfw_chat_ban_enabled = b);
        }
        if let Some(n) = data["sfwChatBanThreshold"].as_f64() {
            state::with_mut(|s| s.sfw_chat_ban_threshold = n.floor().clamp(1.0, 100.0) as u32);
        }
        if data["chatBannedIds"].is_array() {
            let set = id_set(&data["chatBannedIds"]);
            state::with_mut(|s| s.chat_banned_ids = set);
        }
        if let Some(name) = data["roomName"].as_str().filter(|n| !n.is_empty()) {
            let (founder, cur, sfw, locked) = state::with(|s| (s.is_room_founder, s.room_name.clone(), s.sfw_mode, s.crypto_key.is_some()));
            if !founder && cur.as_deref() != Some(name) {
                let shown = if sfw { teamsync_core::filter::censor(name) } else { name.to_string() };
                state::with_mut(|s| s.room_name = Some(shown.clone()));
                dom::set_text_id("room-title", &format!("# {shown}{}", if locked { " 🔒" } else { "" }));
            }
        }
        if data["moderators"].is_array() {
            let incoming = id_set(&data["moderators"]);
            let (changed, affected, me) = state::with(|s| {
                let changed = incoming.len() != s.moderators.len() || incoming.iter().any(|i| !s.moderators.contains(i));
                let affected: Vec<String> = incoming.union(&s.moderators).cloned().collect();
                (changed, affected, s.my_id.clone())
            });
            if changed {
                state::with_mut(|s| s.moderators = incoming);
                for a in &affected {
                    crate::users::refresh_user_role_badge(a);
                }
                if affected.contains(&me) {
                    crate::users::update_founder_menu_visibility();
                }
            }
        }
        if data["bannedIds"].is_array() {
            let set = id_set(&data["bannedIds"]);
            let me_banned = set.contains(&state::my_id());
            state::with_mut(|s| s.banned_ids = set);
            if me_banned {
                crate::room::disconnect_app();
                dom::set_text_id("error-text", "Bu sunucudan kalıcı olarak yasaklandınız.");
                dom::show_id("error-modal");
            }
        }
        if data["serverMutedIds"].is_array() {
            let set = id_set(&data["serverMutedIds"]);
            let me_muted = set.contains(&state::my_id());
            let changed = state::with_mut(|s| {
                s.server_muted_ids = set;
                let changed = me_muted != s.server_muted;
                s.server_muted = me_muted;
                changed
            });
            if changed {
                crate::mic::apply_mic_state();
            }
        }
        if let Some(b) = data["audioBitrate"].as_u64() {
            if b as u32 != state::with(|s| s.audio_bitrate) {
                state::with_mut(|s| s.audio_bitrate = b as u32);
                dom::spawn(rtc::apply_audio_bitrate_to_peers());
            }
        }
    }
    crate::ice::apply_shared_turn(&data["turn"]);
    let d = rtc::Discovered {
        id: id.to_string(),
        name: data["name"].as_str().unwrap_or("").to_string(),
        ip: "internet".into(),
        avatar: data["avatar"].as_str().map(str::to_string),
        is_founder: data["isRoomFounder"].as_bool().unwrap_or(false),
        is_moderator: data["isModerator"].as_bool().unwrap_or(false),
        friend_id: data["friendId"].as_str().map(str::to_string),
        joined_at: data["joinedAt"].as_f64().unwrap_or(0.0),
    };
    let presence = data.get("presence").cloned();
    let id2 = id.to_string();
    dom::spawn(async move {
        rtc::handle_peer_discovered(d).await;
        if let Some(p) = presence.filter(|p| !p.is_null()) {
            crate::shell::status::ingest_room_presence(&id2, &p);
        }
    });
}
