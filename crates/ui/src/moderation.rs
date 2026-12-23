//! Room permissions, persistent bans and the founder seat
//! (port of renderer.js: roles, founder succession, founder_claim, autoHost).
//!
//! The rules live in `teamsync_core::founder`; this module feeds them with the
//! room state and mirrors the result into `state.founder_id` /
//! `state.is_room_founder`, the badges and the founder menu.

use crate::i18n::{t, tv};
use crate::{chat, dom, js, rtc, state, storage, toast, users, util, volume};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use teamsync_core::founder::{AutoHost, Claim, ConnScore, Left, Person, Seat, Verdict};

const TICK_MS: i32 = 5000;
const SCORE_FRESH_MS: f64 = 15_000.0;
/// Klasik (kimlik + parola) odalarda kurucunun bu cihazdaki son tercihi.
const AUTOHOST_CLASSIC_KEY: &str = "teamsync_autohost_classic";
/// Kendi kurduğum grup/arama odaları için varsayılan ('0' = kapalı).
const AUTOHOST_DEFAULT_KEY: &str = "teamsync_autohost_default";

thread_local! {
    static AUTO: RefCell<AutoHost> = RefCell::new(AutoHost::default());
    static LAST_HANDOVER: Cell<f64> = const { Cell::new(0.0) };
    static LAST_EVAL: Cell<f64> = const { Cell::new(0.0) };
}

// ----------------------------------------------------------- permissions

/// Founder always; moderators only with the partial rights (mute/kick).
pub fn can_manage_room() -> bool {
    state::with(|s| s.is_room_founder || s.moderators.contains(&s.my_id))
}

pub fn is_peer_moderator(id: &str) -> bool {
    state::with(|s| s.moderators.contains(id))
}

/// Founder may act on anyone; a moderator only on ordinary members (never the
/// founder or another moderator). Used both for UI and for validating
/// incoming moderation messages.
pub fn can_moderate_target(actor: &str, target: &str) -> bool {
    let (founder, actor_mod, target_mod) =
        state::with(|s| (s.founder_id.clone(), s.moderators.contains(actor), s.moderators.contains(target)));
    let actor_founder = founder.as_deref() == Some(actor);
    if !actor_founder && !actor_mod {
        return false;
    }
    if actor_founder {
        return true;
    }
    founder.as_deref() != Some(target) && !target_mod
}

// ------------------------------------------------------------------ bans
// Oturum kimliği her açılışta değişir; yasak yalnız ona yazılınca kişi
// uygulamayı yeniden açıp girebiliyordu. Kalıcı kimlik (friendId) de aynı
// listeye konur: eski sürümler onu tanımadıkları bir kimlik sayar.

fn bans_key(room: &str) -> String {
    format!("teamsync_bans_{room}")
}

fn ban_names_key(room: &str) -> String {
    format!("teamsync_ban_names_{room}")
}

pub fn load_room_bans(room: &str) -> HashSet<String> {
    storage::get_json::<Vec<String>>(&bans_key(room)).map(|v| v.into_iter().collect()).unwrap_or_default()
}

pub fn save_room_bans(room: &str) {
    if room.is_empty() {
        return;
    }
    let mut list: Vec<String> = state::with(|s| s.banned_ids.iter().cloned().collect());
    list.sort();
    storage::set_json(&bans_key(room), &list);
}

pub fn is_banned(peer_id: &str, friend_id: Option<&str>) -> bool {
    state::with(|s| s.banned_ids.contains(peer_id) || friend_id.is_some_and(|f| s.banned_ids.contains(f)))
}

/// Yasaklı biri yeni bir oturumla göründü: oturum kimliği de listeye girer ki
/// hello her sürümdeki istemciye ulaştırsın.
pub fn extend_ban(peer_id: &str) {
    let (added, room) = state::with_mut(|s| (s.banned_ids.insert(peer_id.to_string()), s.room.clone()));
    if added {
        save_room_bans(&room);
    }
}

pub fn ban_peer(peer_id: &str) {
    let (fid, name) = state::peer(peer_id).map(|p| {
        let p = p.borrow();
        (p.friend_id.clone(), p.name.clone())
    }).unwrap_or_default();
    let room = state::with_mut(|s| {
        s.banned_ids.insert(peer_id.to_string());
        if let Some(f) = &fid {
            s.banned_ids.insert(f.clone());
        }
        s.room.clone()
    });
    save_room_bans(&room);
    let mut names: Map<String, Value> = storage::get_json(&ban_names_key(&room)).unwrap_or_default();
    names.insert(fid.unwrap_or_else(|| peer_id.to_string()), json!(name));
    storage::set_json(&ban_names_key(&room), &names);
    rtc::broadcast(json!({ "type": "ban_peer", "targetId": peer_id }));
    rtc::remove_peer(peer_id);
}

/// Kurucu panelindeki "Yasaklananlar" listesi: (kimlik, ad). Adı bilinmeyen
/// eski kayıtlar tek satırda toplanır (kimlik boş).
pub fn banned_list() -> Vec<(String, String)> {
    let (room, ids) = state::with(|s| (s.room.clone(), s.banned_ids.clone()));
    let names: Map<String, Value> = storage::get_json(&ban_names_key(&room)).unwrap_or_default();
    let mut out: Vec<(String, String)> =
        names.iter().filter(|(id, _)| ids.contains(*id)).map(|(id, n)| (id.clone(), n.as_str().unwrap_or("?").to_string())).collect();
    out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    if out.is_empty() && !ids.is_empty() {
        out.push((String::new(), String::new()));
    }
    out
}

/// Yasağı kaldırır; boş kimlik herkesinkini. Eski oturum kimlikleri kişiyle
/// eşleştirilemediği için son yasaklı da kalkınca liste tümüyle temizlenir.
pub fn unban(id: &str) {
    let room = state::with(|s| s.room.clone());
    let mut names: Map<String, Value> = storage::get_json(&ban_names_key(&room)).unwrap_or_default();
    names.remove(id);
    let last = id.is_empty() || names.is_empty();
    state::with_mut(|s| {
        if last {
            s.banned_ids.clear();
        } else {
            s.banned_ids.remove(id);
        }
    });
    if last {
        names.clear();
    }
    save_room_bans(&room);
    storage::set_json(&ban_names_key(&room), &names);
}

// ---------------------------------------------------------- founder seat

/// Telefon istemcisi kurucu duyurusu yapmaz ve devir mesajını anlamaz.
pub fn can_be_founder(peer_id: &str) -> bool {
    state::peer(peer_id).is_some_and(|p| p.borrow().plat.is_none())
}

fn person(id: &str) -> Option<Person> {
    let (p, moderator, banned) = state::with(|s| (s.peers.get(id).cloned(), s.moderators.contains(id), s.banned_ids.contains(id)));
    let p = p?;
    let p = p.borrow();
    let now = dom::now();
    Some(Person {
        id: id.to_string(),
        joined_at: p.joined_at,
        moderator,
        phone: p.plat.is_some(),
        banned,
        score: p.conn_score.filter(|(_, at)| now - at <= SCORE_FRESH_MS).map(|(c, _)| c.bucket()),
        dc_open_at: p.dc_open_at,
    })
}

fn myself() -> Person {
    state::with(|s| Person {
        id: s.my_id.clone(),
        joined_at: s.joined_at,
        moderator: s.moderators.contains(&s.my_id),
        score: s.my_conn_score.map(|c| c.bucket()),
        ..Default::default()
    })
}

/// Koltuktaki değişikliği duruma, rozetlere ve kurucu menüsüne yansıtır.
fn commit() {
    let (prev, new, was_me, is_me, room, my_id) = state::with_mut(|s| {
        let prev = s.founder_id.clone();
        let was_me = s.is_room_founder;
        let new = s.seat.founder.clone();
        let is_me = new.as_deref() == Some(s.my_id.as_str());
        s.founder_id = new.clone();
        s.is_room_founder = is_me;
        if let Some(n) = &new {
            s.moderators.remove(n);
        }
        (prev, new, was_me, is_me, s.room.clone(), s.my_id.clone())
    });
    if is_me && !was_me {
        LAST_HANDOVER.with(|l| l.set(dom::now()));
        AUTO.with(|a| a.borrow_mut().reset());
        // Yeni kurucu yetkili hello'sunu yaymaya başlar; yasaklar diskine yazılır.
        save_room_bans(&room);
        // Kurucu olan biri susturulmuş kalmasın.
        let was_muted = state::with_mut(|s| {
            s.server_muted_ids.remove(&my_id);
            std::mem::replace(&mut s.server_muted, false)
        });
        if was_muted {
            crate::mic::apply_mic_state();
        }
    } else if !is_me && was_me {
        AUTO.with(|a| a.borrow_mut().reset());
        if !can_manage_room() {
            dom::hide_id("founder-settings-modal");
        }
    }
    users::update_founder_menu_visibility();
    if let Some(n) = &new {
        users::refresh_user_role_badge(n);
    }
    if prev != new {
        if let Some(p) = &prev {
            users::refresh_user_role_badge(p);
        }
        dom::dispatch_custom(dom::document().as_ref(), "ts:founder", &crate::jsobj! { "founderId" => new.unwrap_or_default() });
    }
}

/// Oda açılışı (start_app): kuran kişi koltuğa oturur.
pub fn begin_room(room: &str, founder: bool) {
    let now = dom::now();
    let auto = default_auto_host(room);
    state::with_mut(|s| {
        let me = s.my_id.clone();
        s.seat = Seat::start(founder.then_some(me.as_str()));
        s.founder_id = s.seat.founder.clone();
        s.is_room_founder = founder;
        s.auto_host = auto;
        s.my_conn_score = None;
    });
    LAST_HANDOVER.with(|l| l.set(now));
    LAST_EVAL.with(|l| l.set(now));
    AUTO.with(|a| a.borrow_mut().reset());
    users::update_founder_menu_visibility();
}

pub fn end_room() {
    state::with_mut(|s| {
        s.seat.clear();
        s.founder_id = None;
        s.is_room_founder = false;
        s.my_conn_score = None;
    });
    AUTO.with(|a| a.borrow_mut().reset());
}

/// Hello'daki kurucu bayrağı kabul edilir mi? Oda kimliğini bilmek tek başına
/// kurucu yetkisi vermemeli.
pub fn accepts_hello(id: &str) -> bool {
    if !util::is_valid_peer_id(id) || id == state::my_id() {
        return false;
    }
    state::with(|s| s.seat.accepts_hello(&s.my_id, id, |f| s.peers.contains_key(f)))
}

pub fn hear_hello(id: &str) {
    let changed = state::with_mut(|s| {
        let before = s.seat.founder.clone();
        s.seat.hear_hello(id, dom::now());
        before != s.seat.founder
    });
    if changed {
        commit();
    }
}

pub fn on_peer_added() {
    state::with_mut(|s| s.seat.on_peer(dom::now()));
}

pub fn on_wake() {
    state::with_mut(|s| s.seat.on_wake(dom::now()));
}

/// Biri düştü; o kişi kurucuysa halef belirlenir.
pub fn on_peer_removed(peer_id: &str) {
    if state::with(|s| s.seat.is(peer_id)) {
        let mut alive: Vec<Person> = state::peers().iter().filter(|(id, _)| id != peer_id).filter_map(|(id, _)| person(id)).collect();
        alive.push(myself());
        let left = state::with_mut(|s| {
            let (me, auto) = (s.my_id.clone(), s.auto_host);
            s.seat.on_left(&me, &alive, auto, dom::now())
        });
        commit();
        if left == Left::Me {
            // Yeni kurucu bir üst dönemle kendini duyurur: herkes onda buluşur.
            toast::ok(&t("toast.founderLeftBecameOwner"));
            broadcast_founder_claim(None);
        }
    }
    if state::with(|s| s.peers.is_empty()) {
        state::with_mut(|s| s.seat.on_alone());
    }
}

fn founder_claim_msg() -> Value {
    state::with(|s| {
        json!({
            "type": "founder_claim",
            "term": s.seat.term,
            "joinedAt": s.joined_at,
            "autoHost": s.auto_host,
            "solo": s.seat.yields(dom::now()),
        })
    })
}

/// Yalnızca açık veri kanallarına gönderir (MQTT'ye hiç çıkmaz).
pub fn send_dc_only(msg: &Value, only: Option<&str>) {
    let text = msg.to_string();
    for (id, p) in state::peers() {
        if only.is_some_and(|o| o != id) {
            continue;
        }
        let dc = p.borrow().dc.clone();
        if let Some(dc) = dc.filter(|d| d.ready_state() == web_sys::RtcDataChannelState::Open) {
            let _ = dc.send_with_str(&text);
        }
    }
}

pub fn broadcast_founder_claim(only: Option<&str>) {
    if state::with(|s| s.is_room_founder) {
        send_dc_only(&founder_claim_msg(), only);
    }
}

/// Veri kanalından gelen kurucu duyurusu (bkz. `founder::Seat::on_claim`).
pub fn on_founder_claim(peer_id: &str, msg: &Value) {
    if !crate::room::in_room() || peer_id == state::my_id() {
        return;
    }
    let Some(p) = state::peer(peer_id) else { return };
    let now = dom::now();
    if let Some(j) = msg["joinedAt"].as_f64().filter(|j| *j > 0.0 && *j <= now + 60_000.0) {
        p.borrow_mut().joined_at = j;
    }
    let claim = Claim { term: msg["term"].as_u64().filter(|t| *t < 1_000_000).unwrap_or(0) as u32, solo: msg["solo"].as_bool() };
    let Some(from) = person(peer_id) else { return };
    let current = state::with(|s| s.founder_id.clone()).and_then(|f| person(&f));
    let me = myself();
    let verdict = state::with_mut(|s| s.seat.on_claim(&me, &from, current.as_ref(), &claim, now));
    match verdict {
        Verdict::Accepted { changed, was_me } => {
            if let Some(a) = msg["autoHost"].as_bool() {
                let differs = state::with_mut(|s| std::mem::replace(&mut s.auto_host, a) != a);
                if differs {
                    notify_auto_host_changed();
                }
            }
            if changed {
                commit();
            }
            if was_me {
                // Beni kurucu bilenler yeni kurucuyu öğrensin.
                send_dc_only(&json!({ "type": "transfer_ownership", "targetId": peer_id, "fromId": me.id, "term": claim.term, "auto": true }), None);
            }
        }
        // Kaybeden taraf hemen öğrensin; kişi başına 5 sn'de bir (yoksa iki
        // kurucunun yanıtları birbirini doğurup kanalı dolduruyordu).
        Verdict::Rejected { reply: true } => {
            let due = {
                let mut p = p.borrow_mut();
                let due = now - p.founder_reply_at >= TICK_MS as f64;
                if due {
                    p.founder_reply_at = now;
                }
                due
            };
            if due {
                broadcast_founder_claim(Some(peer_id));
            }
        }
        Verdict::Rejected { .. } => {}
    }
}

/// `transfer_ownership`: yalnızca bildiğim kurucudan kabul edilir.
pub fn on_transfer(peer_id: &str, msg: &Value) {
    let target = util::json_str(msg, "targetId").to_string();
    if !state::with(|s| s.seat.is(peer_id)) || !util::is_valid_peer_id(&target) {
        return;
    }
    // Devir, oda ayarlarını da taşır (yeni kurucu bunları yaymaya devam eder).
    if msg["settings"].is_object() {
        apply_founder_settings_snapshot(&msg["settings"]);
    }
    let me = state::with_mut(|s| {
        let term = msg["term"].as_u64().filter(|t| *t < 1_000_000).map(|t| t as u32).unwrap_or(s.seat.term + 1);
        s.seat.set(&target, term, true, dom::now());
        target == s.my_id
    });
    commit();
    if me {
        LAST_HANDOVER.with(|l| l.set(dom::now()));
        toast::ok(&t(if msg["auto"].as_bool() == Some(true) { "founder.movedToYou" } else { "toast.becameOwner" }));
        broadcast_founder_claim(None);
    }
}

/// "Devret" düğmesi ve otomatik devir. Mesaj yalnızca veri kanalından kabul
/// edildiği için kanal kapalıysa devredilmez (yoksa oda kurucusuz kalırdı).
pub fn transfer_founder_to(peer_id: &str, auto: bool) -> bool {
    if !state::with(|s| s.is_room_founder) || !can_be_founder(peer_id) {
        return false;
    }
    if !rtc::dc_open(peer_id) {
        if !auto {
            toast::warn(&t("toast.connectionNotReady"));
        }
        return false;
    }
    let settings = founder_settings_snapshot();
    let (term, from) = state::with_mut(|s| {
        let term = s.seat.term + 1;
        s.seat.set(peer_id, term, true, dom::now());
        (term, s.my_id.clone())
    });
    LAST_HANDOVER.with(|l| l.set(dom::now()));
    commit();
    rtc::broadcast(json!({ "type": "transfer_ownership", "targetId": peer_id, "fromId": from, "term": term, "auto": auto, "settings": settings }));
    if auto {
        let name = state::peer(peer_id).map(|p| p.borrow().name.clone()).unwrap_or_default();
        toast::info(&tv("founder.movedTo", &[("name", &volume::display_name(peer_id, &name))]));
    }
    true
}

/// Kimsenin olmadığı bir odaya "katılındı": atılmak yerine yeni aramanın ilk
/// (ve kurucu) kişisi olunur (space/groups.rs).
pub fn claim_sole_founder() -> bool {
    if !crate::room::in_room() {
        return false;
    }
    crate::room::clear_join_wait();
    let (room, alone) = state::with(|s| (s.room.clone(), s.peers.is_empty()));
    if !alone {
        return false;
    }
    let bans = load_room_bans(&room);
    state::with_mut(|s| {
        s.banned_ids = bans;
        let (me, term) = (s.my_id.clone(), s.seat.term);
        s.seat.set(&me, term, true, dom::now());
    });
    commit();
    true
}

// -------------------------------------------------------- room settings

fn founder_settings_snapshot() -> Value {
    let threshold = chat::sfw_chat_ban_threshold();
    let bitrate = rtc::audio_bitrate_kbps();
    state::with(|s| {
        let list = |h: &HashSet<String>| h.iter().cloned().collect::<Vec<_>>();
        json!({
            "friendsOnlyMode": s.friends_only_mode,
            "gameMode": s.game_mode,
            "sfwMode": s.sfw_mode,
            "sfwChatBanEnabled": s.sfw_chat_ban_enabled,
            "sfwChatBanThreshold": threshold,
            "audioBitrate": bitrate,
            "autoHost": s.auto_host,
            "moderators": list(&s.moderators),
            "bannedIds": list(&s.banned_ids),
            "serverMutedIds": list(&s.server_muted_ids),
            "chatBannedIds": list(&s.chat_banned_ids),
        })
    })
}

/// Kurucunun geç katılana veri kanalından yolladığı ayarlar.
pub fn settings_update_msg() -> Value {
    let threshold = chat::sfw_chat_ban_threshold();
    state::with(|s| {
        json!({
            "type": "founder_settings_update",
            "friendsOnlyMode": s.friends_only_mode,
            "gameMode": s.game_mode,
            "sfwChatBanEnabled": s.sfw_chat_ban_enabled,
            "sfwChatBanThreshold": threshold,
            "autoHost": s.auto_host,
        })
    })
}

pub fn id_set(v: &Value) -> HashSet<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| util::is_valid_peer_id(x)).take(200).map(str::to_string).collect())
        .unwrap_or_default()
}

fn apply_founder_settings_snapshot(v: &Value) {
    let mut load_filter = false;
    let mut badges: HashSet<String> = HashSet::new();
    let bitrate_changed = state::with_mut(|s| {
        if let Some(b) = v["friendsOnlyMode"].as_bool() {
            s.friends_only_mode = b;
        }
        if let Some(b) = v["gameMode"].as_bool() {
            s.game_mode = b;
        }
        if let Some(b) = v["sfwChatBanEnabled"].as_bool() {
            s.sfw_chat_ban_enabled = b;
        }
        if let Some(n) = v["sfwChatBanThreshold"].as_i64() {
            s.sfw_chat_ban_threshold = n.clamp(1, 100) as u32;
        }
        if let Some(b) = v["autoHost"].as_bool() {
            s.auto_host = b;
        }
        if v["sfwMode"].as_bool() == Some(true) && !s.sfw_mode {
            s.sfw_mode = true;
            load_filter = true;
        }
        if v["moderators"].is_array() {
            badges.extend(s.moderators.iter().cloned());
            s.moderators = id_set(&v["moderators"]);
            badges.extend(s.moderators.iter().cloned());
        }
        if v["bannedIds"].is_array() {
            s.banned_ids = id_set(&v["bannedIds"]);
        }
        if v["serverMutedIds"].is_array() {
            s.server_muted_ids = id_set(&v["serverMutedIds"]);
        }
        if v["chatBannedIds"].is_array() {
            s.chat_banned_ids = id_set(&v["chatBannedIds"]);
        }
        let kbps = v["audioBitrate"].as_u64().filter(|k| (8..=512).contains(k)).map(|k| k as u32);
        match kbps {
            Some(k) if k != s.audio_bitrate => {
                s.audio_bitrate = k;
                true
            }
            _ => false,
        }
    });
    for id in badges {
        users::refresh_user_role_badge(&id);
    }
    if load_filter {
        chat::load_ai_filter();
    }
    if bitrate_changed {
        dom::spawn(rtc::apply_audio_bitrate_to_peers());
    }
    notify_auto_host_changed();
}

// ------------------------------------------- "best connected is founder"

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Klasik oda: grup (gc-), birebir (dc-), ses kanalı (sv-) ya da "Hemen
/// toplantı" (ts-xxxxxxxx-xxxx-xxxx) olmayan her oda.
fn is_classic_room_id(id: &str) -> bool {
    if ["gc-", "dc-", "sv-"].iter().any(|p| id.starts_with(p)) {
        return false;
    }
    let quick = id.strip_prefix("ts-").map(|r| r.split('-').collect::<Vec<_>>()).is_some_and(|p| p.len() == 3 && is_hex(p[0], 8) && is_hex(p[1], 4) && is_hex(p[2], 4));
    !quick
}

/// Ses kanallarında kapalı; klasik odada son tercih (varsayılan kapalı);
/// diğerlerinde Ayarlar'daki varsayılan (açık).
fn default_auto_host(room: &str) -> bool {
    if room.starts_with("sv-") {
        return false;
    }
    if is_classic_room_id(room) {
        return storage::get(AUTOHOST_CLASSIC_KEY).as_deref() == Some("1");
    }
    auto_host_default()
}

pub fn auto_host_default() -> bool {
    storage::get(AUTOHOST_DEFAULT_KEY).as_deref() != Some("0")
}

pub fn set_auto_host_default(on: bool) {
    let v = if on { "1" } else { "0" };
    storage::set(AUTOHOST_DEFAULT_KEY, v);
    storage::set(AUTOHOST_CLASSIC_KEY, v);
}

pub fn room_auto_host() -> bool {
    state::with(|s| s.auto_host)
}

/// Canlı oda ayarı: kurucu paneli ve Ayarlar > Bağlantılar aynı yoldan geçer.
pub fn set_room_auto_host(on: bool) -> bool {
    let Some(room) = state::with(|s| (s.is_room_founder && !s.room.is_empty()).then(|| s.room.clone())) else { return false };
    state::with_mut(|s| s.auto_host = on);
    AUTO.with(|a| a.borrow_mut().reset());
    if is_classic_room_id(&room) {
        storage::set(AUTOHOST_CLASSIC_KEY, if on { "1" } else { "0" });
    }
    rtc::broadcast(json!({ "type": "founder_settings_update", "autoHost": on }));
    toast::info(&t(if on { "founder.autoHostOn" } else { "founder.autoHostOff" }));
    notify_auto_host_changed();
    true
}

/// Kurucudan gelen `autoHost` değeri.
pub fn apply_auto_host(on: bool) {
    state::with_mut(|s| s.auto_host = on);
    AUTO.with(|a| a.borrow_mut().reset());
    notify_auto_host_changed();
}

fn notify_auto_host_changed() {
    let on = state::with(|s| s.auto_host);
    dom::set_checked("founder-auto-host", on);
    dom::dispatch_custom(dom::document().as_ref(), "ts:autohost", &crate::jsobj! { "autoHost" => on });
}

/// `conn_score`: herkesin diğerlerine ortalama gecikmesi.
pub fn on_conn_score(peer_id: &str, msg: &Value) {
    let Some(p) = state::peer(peer_id) else { return };
    if let Some(rtt) = msg["rtt"].as_f64().filter(|r| (0.0..60_000.0).contains(r)) {
        p.borrow_mut().conn_score = Some((ConnScore { rtt: rtt.round(), relay: msg["relay"].as_bool() == Some(true) }, dom::now()));
    }
}

fn my_conn_score_now() -> Option<(ConnScore, usize)> {
    let (mut relay, bias) = state::with(|s| (s.use_relay, s.debug_rtt_bias));
    let (mut total, mut n) = (0.0, 0usize);
    for (_, p) in state::peers() {
        let p = p.borrow();
        if let Some(ms) = p.latency_ms {
            total += ms;
            n += 1;
        }
        if let Some(pc) = &p.pc {
            if js::call(pc.as_ref(), "getConfiguration", &[]).ok().and_then(|c| js::get_str(&c, "iceTransportPolicy")).as_deref() == Some("relay") {
                relay = true;
            }
        }
    }
    (n > 0).then(|| (ConnScore { rtt: ((total / n as f64).round() + bias).max(0.0), relay }, n))
}

fn evaluate_auto_host() {
    let others: Vec<(String, f64)> = state::peers()
        .iter()
        .filter_map(|(id, p)| {
            let p = p.borrow();
            let (score, at) = p.conn_score?;
            let open = p.dc.as_ref().is_some_and(|d| d.ready_state() == web_sys::RtcDataChannelState::Open);
            let banned = state::with(|s| s.banned_ids.contains(id));
            (open && !banned && p.plat.is_none() && dom::now() - at <= SCORE_FRESH_MS).then(|| (id.clone(), score.effective()))
        })
        .collect();
    let mine = state::with(|s| s.my_conn_score).map(|c| c.effective());
    let since = dom::now() - LAST_HANDOVER.with(|l| l.get());
    let best = AUTO.with(|a| a.borrow_mut().evaluate(mine, &others, since));
    if let Some(id) = best {
        transfer_founder_to(&id, true);
    }
}

fn tick() {
    if !crate::room::in_room() {
        return;
    }
    let score = my_conn_score_now();
    state::with_mut(|s| s.my_conn_score = score.map(|(c, _)| c));
    if let Some((c, n)) = score {
        send_dc_only(&json!({ "type": "conn_score", "rtt": c.rtt, "relay": c.relay, "n": n }), None);
    }
    broadcast_founder_claim(None);
    let moved = state::with_mut(|s| {
        let me = s.my_id.clone();
        let ids: HashSet<String> = s.peers.keys().cloned().collect();
        s.seat.on_tick(&me, |i| ids.contains(i), dom::now())
    });
    if moved.is_some() {
        commit();
    }
    let now = dom::now();
    let active = state::with(|s| s.is_room_founder && s.auto_host);
    if active && now - LAST_EVAL.with(|l| l.get()) >= AutoHost::EVAL_MS {
        LAST_EVAL.with(|l| l.set(now));
        evaluate_auto_host();
    }
}

/// Uygulama açılışında bir kez.
pub fn init() {
    dom::set_interval(TICK_MS, tick);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classic_rooms() {
        assert!(!is_classic_room_id("gc-1"));
        assert!(!is_classic_room_id("ts-0123abcd-01ab-9f00"));
        assert!(is_classic_room_id("ts-e389d1b4-9cd7-43bd-af38-30379fc18935"));
        assert!(is_classic_room_id("oda1"));
    }
}
