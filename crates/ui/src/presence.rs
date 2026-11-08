//! The per-account MQTT client: personal events (`teamsync/user/<me>/events`),
//! friends' presence, groups/servers topics, and the persistent friend
//! request mailbox in Supabase (MQTT alone loses requests to offline users).

use crate::dom;
use crate::i18n::t;
use crate::mqtt::{self, Client, PubOpts};
use crate::state::{self, Friend, FriendRequest};
use crate::supabase;
use crate::toast::{self, Kind};
use crate::util::is_valid_friend_event_id;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const MAX_PENDING_FRIEND_REQUESTS: usize = 100;

thread_local! {
    static SESSION: Cell<u32> = const { Cell::new(0) };
    static IDENTITY: RefCell<Option<String>> = const { RefCell::new(None) };
    static PRESENCE_TIMER: dom::Interval = const { dom::Interval::new() };
    static SYNC_TIMER: dom::Interval = const { dom::Interval::new() };
    static SYNC_BUSY: Cell<bool> = const { Cell::new(false) };
    static SWEEP_STARTED: Cell<bool> = const { Cell::new(false) };
}

fn clean_name(name: &Value, fallback: &str) -> String {
    let n: String = name.as_str().unwrap_or("").replace(['\r', '\n', '\t'], " ").trim().chars().take(60).collect();
    if n.is_empty() {
        fallback.to_string()
    } else {
        n
    }
}

/// Mailbox RPC (supabase/friend_requests.sql). None = no server/session.
pub async fn friend_request_rpc(func: &str, args: Value) -> Option<Value> {
    if !supabase::available() || state::with(|s| s.account_kind != "cloud") {
        return None;
    }
    match supabase::rpc(func, args).await {
        Ok(v) => Some(v),
        Err(e) => {
            crate::warn!("friend RPC {func} failed: {e}");
            None
        }
    }
}

/// Sends a friend request. Returns an i18n error key or None on success.
pub async fn deliver_friend_request(target: &str) -> Option<String> {
    if !is_valid_friend_event_id(target) || target == state::friend_id() {
        return Some("friends.errorValidId".into());
    }
    let res = friend_request_rpc("send_friend_request", json!({ "p_to": target, "p_name": state::my_name() })).await;
    match res.as_ref().and_then(|v| v.as_str()) {
        Some("not_found") => return Some("friends.errorNotFound".into()),
        Some("self") => return Some("friends.errorValidId".into()),
        Some("already_friends") => return Some("friends.errorAlreadyFriend".into()),
        Some("rate_limited") => return Some("friends.errorRateLimited".into()),
        _ => {}
    }
    match state::global_mqtt().filter(|c| c.connected()) {
        Some(c) => {
            let msg = state::with(|s| json!({ "type": "friend_request", "id": s.friend_id, "name": s.my_name }));
            c.publish(&format!("teamsync/user/{target}/events"), &msg.to_string(), PubOpts::QOS1);
        }
        None if res.as_ref().and_then(|v| v.as_str()) != Some("ok") => return Some("toast.waitingForConnection".into()),
        None => {}
    }
    crate::shell::friends::on_friend_request_sent(target);
    None
}

fn complete_outgoing_friendship(id: &str, name: &str) {
    state::with_mut(|s| {
        let mut f = s.friends.get(id).cloned().unwrap_or_default();
        f.name = name.to_string();
        f.online = false;
        f.temporary = false;
        s.friends.insert(id.to_string(), f);
        s.friend_requests.retain(|r| r.id != id);
    });
    crate::accounts::save_profile();
    toast::show(&format!("{name} {}", t("toast.friendRequestAccepted")), Kind::Ok);
    toast::notify("İstek Kabul Edildi", &format!("{name} arkadaşlık isteğini kabul etti!"));
    if let Some(c) = state::global_mqtt() {
        c.subscribe(&format!("teamsync/user/{id}/presence"), 0);
    }
    crate::friends::render_friends();
}

pub async fn sync_friend_requests() {
    let me = state::friend_id();
    if me.is_empty() || SYNC_BUSY.with(|b| b.replace(true)) {
        return;
    }
    let _guard = scopeguard(|| SYNC_BUSY.with(|b| b.set(false)));
    let Some(Value::Array(rows)) = friend_request_rpc("list_friend_requests", json!({})).await else { return };
    let mut added = false;
    for r in &rows {
        let from = r["from_id"].as_str().unwrap_or("");
        let to = r["to_id"].as_str().unwrap_or("");
        if to == me && r["status"] == "pending" {
            if state::is_friend(from) {
                let f = from.to_string();
                dom::spawn(async move {
                    friend_request_rpc("respond_friend_request", json!({ "p_from": f, "p_accept": true })).await;
                });
                continue;
            }
            if !is_valid_friend_event_id(from) || state::with(|s| s.friend_requests.iter().any(|q| q.id == from) || s.friend_requests.len() >= MAX_PENDING_FRIEND_REQUESTS) {
                continue;
            }
            let name = clean_name(&r["from_name"], from);
            state::with_mut(|s| s.friend_requests.push(FriendRequest { id: from.to_string(), name: name.clone() }));
            toast::show(&format!("{name} {}", t("toast.friendRequestReceived")), Kind::Info);
            added = true;
        } else if from == me && is_valid_friend_event_id(to) {
            let is_friend = state::is_friend(to);
            if r["status"] == "accepted" {
                if !is_friend {
                    complete_outgoing_friendship(to, &clean_name(&r["to_name"], to));
                }
                let t2 = to.to_string();
                dom::spawn(async move {
                    friend_request_rpc("clear_friend_request", json!({ "p_to": t2 })).await;
                });
            } else if !is_friend {
                let at = r["created_at"].as_str().and_then(|s| js_sys::Date::parse(s).is_finite().then(|| js_sys::Date::parse(s))).unwrap_or_else(dom::now);
                crate::shell::friends::remember_outgoing(to, at, r["to_name"].as_str());
            }
        }
    }
    // Requests sent only over MQTT (old build / server unreachable) move to the mailbox.
    let on_server: Vec<String> = rows.iter().filter(|r| r["from_id"].as_str() == Some(me.as_str())).filter_map(|r| r["to_id"].as_str().map(str::to_string)).collect();
    for id in crate::shell::friends::outgoing_ids() {
        if on_server.contains(&id) {
            continue;
        }
        let res = friend_request_rpc("send_friend_request", json!({ "p_to": id, "p_name": state::my_name() })).await;
        if state::friend_id() != me {
            return;
        }
        if matches!(res.as_ref().and_then(|v| v.as_str()), Some("not_found" | "self" | "already_friends")) {
            crate::shell::friends::drop_outgoing(&id);
        }
    }
    if added {
        crate::accounts::save_profile();
        toast::notify("Arkadaşlık İsteği", &t("toast.friendRequestReceived"));
    }
}

struct Guard<F: FnMut()>(F);
impl<F: FnMut()> Drop for Guard<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}
fn scopeguard<F: FnMut()>(f: F) -> Guard<F> {
    Guard(f)
}

fn start_friend_request_sync() {
    dom::spawn(sync_friend_requests());
    if SYNC_TIMER.with(|s| s.active()) {
        return;
    }
    SYNC_TIMER.with(|s| s.set(60000, || dom::spawn(sync_friend_requests())));
    dom::on_el(&dom::window(), "focus", |_| dom::spawn(sync_friend_requests()));
}

pub fn mark_friend_offline(f: &mut Friend) {
    f.online = false;
    f.room = None;
    f.last_seen = 0.0;
}

/// Publishes my presence (name, room, avatar URL, status/activity).
pub fn publish_presence() {
    let Some(c) = state::global_mqtt().filter(|c| c.connected()) else { return };
    let base = state::with(|s| {
        json!({
            "online": true,
            "id": s.friend_id,
            "name": s.my_name,
            "room": if s.room.is_empty() { Value::Null } else { json!(s.room) },
            "avatarHash": s.my_avatar_hash,
            "avatar": s.my_avatar.as_deref().filter(|a| a.starts_with("http")),
        })
    });
    // Invisible → nothing is published, friends see me offline.
    let Some(payload) = crate::shell::status::build_presence(base) else { return };
    c.publish(&format!("teamsync/user/{}/presence", state::friend_id()), &payload.to_string(), PubOpts::default());
}

pub fn setup_global_mqtt() {
    let fid = state::friend_id();
    if fid.is_empty() {
        return;
    }
    if state::global_mqtt().is_some() {
        if IDENTITY.with(|i| i.borrow().as_deref() == Some(fid.as_str())) {
            return;
        }
        crate::warn!("friend identity changed, reconnecting the broker client");
        shutdown(false);
    }
    IDENTITY.with(|i| *i.borrow_mut() = Some(fid));
    let session = SESSION.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    connect(session);
    start_friend_request_sync();
    start_sweep();
}

/// Ends the client (logout / account switch); `say_offline` announces it.
pub fn shutdown(say_offline: bool) {
    PRESENCE_TIMER.with(|p| p.clear());
    SESSION.with(|s| s.set(s.get() + 1));
    IDENTITY.with(|i| *i.borrow_mut() = None);
    if let Some(c) = state::with_mut(|s| s.global_mqtt.take()) {
        if say_offline {
            let fid = state::friend_id();
            c.publish(&format!("teamsync/user/{fid}/presence"), &json!({ "online": false, "id": fid }).to_string(), PubOpts::default());
        }
        c.end();
    }
}

fn connect(session: u32) {
    let client = Client::new("arkadaşlık", || format!("glob-{}-{}", state::friend_id(), state::my_id()));
    state::with_mut(|s| s.global_mqtt = Some(client.clone()));
    let weak = Rc::downgrade(&client);
    client.on_connect(move || {
        let Some(c) = weak.upgrade() else { return };
        if !is_current(&c) || SESSION.with(|s| s.get()) != session {
            c.end();
            return;
        }
        crate::log!("Global MQTT (friends) connected");
        c.subscribe(&format!("teamsync/user/{}/events", state::friend_id()), 1);
        let ids: Vec<String> = state::with_mut(|s| {
            for f in s.friends.values_mut() {
                mark_friend_offline(f);
            }
            s.friends.keys().cloned().collect()
        });
        for id in ids {
            c.subscribe(&format!("teamsync/user/{id}/presence"), 0);
        }
        crate::friends::render_friends();
        publish_presence();
        dom::spawn(sync_friend_requests());
        PRESENCE_TIMER.with(|p| p.set(5000, publish_presence));
        crate::space::groups::on_connect(&c);
        crate::space::servers::on_connect(&c);
    });
    let weak = Rc::downgrade(&client);
    client.on_message(move |topic, payload| {
        let Some(c) = weak.upgrade() else { return };
        if !is_current(&c) {
            return;
        }
        on_message(topic, payload);
    });
}

fn is_current(c: &Rc<Client>) -> bool {
    state::global_mqtt().is_some_and(|cur| Client::ptr_eq(&cur, c))
}

fn on_message(topic: &str, payload: &mqtt::Payload) {
    if topic.starts_with("teamsync/s/") {
        crate::space::groups::on_mqtt(topic, payload);
        crate::space::servers::on_mqtt(topic, payload);
        return;
    }
    if topic.starts_with("teamsync/inv/") || topic.starts_with("teamsync/dir/") {
        crate::space::servers::on_mqtt(topic, payload);
        return;
    }
    let Some(data) = mqtt::payload_json(payload) else { return };
    if topic.ends_with("/presence") {
        on_presence(&data);
    } else if topic.ends_with("/events") {
        on_event(data);
    }
}

fn on_presence(data: &Value) {
    let Some(id) = data["id"].as_str().map(str::to_string) else { return };
    let Some(before) = state::with(|s| s.friends.get(&id).cloned()) else { return };
    if data["online"] == false {
        state::with_mut(|s| {
            if let Some(f) = s.friends.get_mut(&id) {
                mark_friend_offline(f);
            }
        });
        crate::shell::status::clear_presence(&id);
        if before.online || before.room.is_some() {
            crate::friends::render_friends();
        }
        return;
    }
    let room = data["room"].as_str().map(str::to_string);
    let hash = data["avatarHash"].as_str().map(str::to_string);
    let mut avatar_changed = false;
    let mut want_avatar = false;
    state::with_mut(|s| {
        if let Some(f) = s.friends.get_mut(&id) {
            f.online = true;
            f.last_seen = dom::now();
            f.room = room.clone();
            f.avatar_hash = hash.clone();
            match data["avatar"].as_str() {
                Some(a) if a.starts_with("http") && Some(a) != before.avatar.as_deref() => {
                    f.avatar = Some(a.to_string());
                    avatar_changed = true;
                }
                _ => {
                    if hash.is_some() && before.avatar_hash != hash {
                        want_avatar = true;
                    }
                }
            }
        }
    });
    if want_avatar {
        state::publish_user_event(&id, &json!({ "type": "req_avatar", "fromId": state::friend_id() }), false);
    }
    let rich_changed = crate::shell::status::ingest_presence(&id, data);
    if !before.online {
        crate::shell::dm_extras::on_friend_online(&id);
        crate::space::groups::on_friend_online(&id);
    }
    if !before.online || before.room != room || before.avatar_hash != hash || avatar_changed || rich_changed {
        crate::friends::render_friends();
    } else if let Some(dot) = dom::by_id(&crate::util::safe_dom_id("status-", &id)) {
        dom::add_class(&dot, "online");
    }
}

fn on_event(data: Value) {
    let ty = data["type"].as_str().unwrap_or("").to_string();
    let sender = data["id"].as_str().or_else(|| data["fromId"].as_str()).unwrap_or("").to_string();
    let muted = state::with(|s| s.friends.get(&sender).is_some_and(|f| f.is_muted));
    if muted && matches!(ty.as_str(), "dm_msg" | "dm_file_start" | "dm_file_chunk" | "room_join_request" | "server_invite_received") {
        return;
    }
    let me = state::friend_id();
    match ty.as_str() {
        "friend_request" | "friend_accepted" => {
            let id = data["id"].as_str().unwrap_or("");
            if !is_valid_friend_event_id(id) || id == me || state::is_friend(id) {
                return;
            }
            let name = clean_name(&data["name"], id);
            let requested = crate::shell::friends::was_requested(id);
            if ty == "friend_accepted" && requested {
                complete_outgoing_friendship(id, &name);
                let i = id.to_string();
                dom::spawn(async move {
                    friend_request_rpc("clear_friend_request", json!({ "p_to": i })).await;
                });
            } else if state::with(|s| !s.friend_requests.iter().any(|r| r.id == id) && s.friend_requests.len() < MAX_PENDING_FRIEND_REQUESTS) {
                state::with_mut(|s| s.friend_requests.push(FriendRequest { id: id.to_string(), name: name.clone() }));
                crate::accounts::save_profile();
                toast::show(&format!("{name} {}", t("toast.friendRequestReceived")), Kind::Info);
                toast::notify("Arkadaşlık İsteği", &format!("{name} sana arkadaşlık isteği gönderdi!"));
                crate::friends::render_friends();
            }
        }
        "room_join_request" => {
            let name = data["name"].as_str().unwrap_or("").to_string();
            if state::with(|s| !s.room.is_empty()) {
                crate::friends::show_join_request_note(&sender, &name);
                if !crate::shell::status::is_dnd() {
                    crate::sounds::play("on");
                }
                toast::notify("Katılma İsteği", &format!("{name} odanıza katılmak istiyor."));
            } else {
                let msg = state::with(|s| json!({ "type": "room_join_declined", "id": s.friend_id, "name": s.my_name }));
                state::publish_user_event(&sender, &msg, true);
            }
        }
        "room_join_accepted" => {
            let Some((pending, at)) = state::with(|s| s.pending_join_target.clone()) else { return };
            if pending != sender || dom::now() - at > 60000.0 {
                return;
            }
            let Some(room) = data["roomId"].as_str().map(str::trim).filter(|r| !r.is_empty() && r.len() <= 128).map(str::to_string) else { return };
            if state::with(|s| s.join_acceptance_room.as_deref() == Some(room.as_str())) {
                return;
            }
            state::with_mut(|s| {
                s.pending_join_target = None;
                s.join_acceptance_room = Some(room.clone());
            });
            crate::friends::stop_join_request_timers();
            toast::show(&format!("{} {}", data["name"].as_str().unwrap_or(""), t("toast.requestAcceptedConnecting")), Kind::Ok);
            dom::hide_id("step-action");
            if let Some(c) = dom::qs(".login-card") {
                dom::remove_class(&c, "expanded");
            }
            // Same visible path as a manual join.
            dom::show_id("step-join");
            dom::set_value("join-id", &room);
            dom::set_value("join-password", data["password"].as_str().unwrap_or(""));
            dom::set_timeout(0, || dom::click_id("btn-join"));
        }
        "room_join_declined" => {
            let Some((pending, _)) = state::with(|s| s.pending_join_target.clone()) else { return };
            if pending != sender {
                return;
            }
            state::with_mut(|s| s.pending_join_target = None);
            crate::friends::stop_join_request_timers();
            toast::show(&format!("{} {}", data["name"].as_str().unwrap_or(""), t("toast.joinRequestDeclined")), Kind::Warn);
        }
        "server_invite_received" => {
            if !data["call"].is_null() && crate::teams::direct_call::on_incoming(&data) {
                return;
            }
            let now = dom::now();
            let last = state::with(|s| s.last_invite_received_at.get(&sender).copied().unwrap_or(0.0));
            if now - last >= 5000.0 {
                state::with_mut(|s| s.last_invite_received_at.insert(sender.clone(), now));
                crate::invites::show_server_invite_notification(crate::invites::Invite {
                    id: sender,
                    name: data["name"].as_str().unwrap_or("").to_string(),
                    room_id: data["roomId"].as_str().unwrap_or("").to_string(),
                    password: data["password"].as_str().unwrap_or("").to_string(),
                });
            }
        }
        "call_decline" | "call_cancel" => crate::teams::direct_call::on_event(&data),
        "req_profile" | "res_profile" => crate::shell::profile::on_event(&data),
        "req_avatar" => {
            let avatar = state::with(|s| s.my_avatar.clone()).filter(|a| !a.is_empty());
            if let (Some(a), false) = (avatar, crate::shell::status::is_invisible()) {
                let from = data["fromId"].as_str().unwrap_or("");
                state::publish_user_event(from, &json!({ "type": "res_avatar", "fromId": me, "avatar": a }), false);
            }
        }
        "res_avatar" => {
            let from = data["fromId"].as_str().unwrap_or("").to_string();
            let changed = state::with_mut(|s| match s.friends.get_mut(&from) {
                Some(f) => {
                    f.avatar = data["avatar"].as_str().map(str::to_string);
                    true
                }
                None => false,
            });
            if changed {
                crate::accounts::save_profile();
                crate::friends::render_friends();
            }
        }
        "dm_msg" | "dm_file_start" | "dm_file_chunk" => {
            let from = data["fromId"].as_str().unwrap_or("").to_string();
            crate::dm::receive_dm(&from, data);
        }
        "dm_typing" => crate::shell::typing::on_dm_typing_event(&data),
        "dm_react" => crate::shell::dm_extras::on_react(&data),
        "dm_ack" => crate::shell::dm_extras::on_ack(&data),
        "grp_invite" | "grp_key" => crate::space::groups::on_personal_event(&data),
        "srv_kreq" | "srv_key" | "srv_gone" => crate::space::servers::on_personal_event(&data),
        _ => {}
    }
}

/// Every 10 s: friends silent for 15 s go offline; stale DM / room file
/// transfers are dropped after 2 min.
fn start_sweep() {
    if SWEEP_STARTED.with(|s| s.replace(true)) {
        return;
    }
    dom::set_interval(10000, || {
        let now = dom::now();
        let changed = state::with_mut(|s| {
            let mut changed = false;
            for f in s.friends.values_mut() {
                if f.online && now - f.last_seen > 15000.0 {
                    mark_friend_offline(f);
                    changed = true;
                }
            }
            changed
        });
        if changed {
            crate::friends::render_friends();
        }
        let stale: Vec<(String, String)> = state::with(|s| {
            s.incoming_dm_files.iter().filter(|(_, f)| now - f.last_chunk_at > 120000.0).map(|(k, f)| (k.clone(), f.from_id.clone())).collect()
        });
        for (id, from) in stale {
            let name = state::with(|s| s.friends.get(&from).map(|f| f.name.clone())).unwrap_or_else(|| "Biri".into());
            toast::show(&format!("{name} {}", t("toast.transferFailed")), Kind::Warn);
            state::with_mut(|s| {
                s.incoming_dm_files.remove(&id);
            });
        }
        state::with_mut(|s| s.room_files.retain(|_, f| now - f.last_chunk_at <= 120000.0));
    });
}
