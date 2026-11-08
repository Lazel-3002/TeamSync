//! Extended profiles (bio, banner, frame, accent, animated avatar, typing
//! verb) with revision-based exchange over personal MQTT topics, profile
//! cards, the self panel and the profile editor (port of js/profile.js).

use crate::i18n::{t, tv};
use crate::mqtt::PubOpts;
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::{dom, state, storage, toast};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement};

const CACHE_KEY: &str = "teamsync_profile_cache";
const CACHE_MAX: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub rev: i64,
    pub bio: String,
    pub banner_color: String,
    pub banner_url: String,
    pub avatar_color: String,
    pub avatar_anim_url: String,
    pub frame: String,
    pub accent: String,
    pub typing_verb: String,
}

fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

thread_local! {
    static MINE: RefCell<Profile> = RefCell::new(Profile { frame: "none".into(), ..Default::default() });
    static LOADED_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    static CACHE: RefCell<Map<String, Value>> = RefCell::new(match storage::get_value(CACHE_KEY) { Value::Object(m) => m, _ => Map::new() });
    static PENDING: RefCell<HashMap<String, (u32, i32)>> = RefCell::new(HashMap::new());
    static LAST_ANSWERED: RefCell<HashMap<String, (f64, i64)>> = RefCell::new(HashMap::new());
    static LAST_REV_REQ: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
    static MEDIA_PREFIX: RefCell<Option<String>> = const { RefCell::new(None) };
    static OPEN_CARD: RefCell<Option<(String, Box<dyn Fn()>)>> = const { RefCell::new(None) };
    static DRAFT: RefCell<Option<Profile>> = const { RefCell::new(None) };
}

/// Only our own Supabase "avatars" bucket URLs are accepted for media.
pub fn safe_media(url: &str) -> String {
    let ok = (|| {
        let rest = url.strip_prefix("https://")?;
        let (host, path) = rest.split_once('/')?;
        let sub = host.strip_suffix(".supabase.co")?;
        if !(8..=40).contains(&sub.len()) || !sub.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return None;
        }
        let file = path.strip_prefix("storage/v1/object/public/avatars/")?;
        let (p, q) = match file.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (file, None),
        };
        if p.is_empty() || p.len() > 160 || !p.chars().all(|c| c.is_ascii_alphanumeric() || "/_.-".contains(c)) {
            return None;
        }
        if let Some(q) = q {
            if q.len() > 60 || !q.chars().all(|c| c.is_ascii_alphanumeric() || "=&._-".contains(c)) {
                return None;
            }
        }
        Some(())
    })()
    .is_some();
    if !ok {
        return String::new();
    }
    if let Some(prefix) = MEDIA_PREFIX.with(|m| m.borrow().clone()) {
        if !url.starts_with(&prefix) {
            return String::new();
        }
    }
    url.to_string()
}

pub fn sanitize(raw: &Value) -> Profile {
    let p = if raw.is_object() { raw.clone() } else { json!({}) };
    let banner = if p["banner"].is_object() { p["banner"].clone() } else { json!({}) };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let bc = [s(&banner["c"]), s(&p["bannerColor"])].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    let bu = [s(&banner["u"]), s(&p["bannerUrl"])].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    let anim = [s(&p["anim"]), s(&p["avatarAnimUrl"])].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    let frame = s(&p["frame"]);
    let verb = p["tv"].as_str().or_else(|| p["typingVerb"].as_str()).unwrap_or("");
    // Runs of CR/LF/<> collapse into one space (JS: /[\r\n<>]+/g → ' ').
    let mut collapsed = String::new();
    let mut in_run = false;
    for c in verb.chars() {
        if matches!(c, '\r' | '\n' | '<' | '>') {
            if !in_run {
                collapsed.push(' ');
            }
            in_run = true;
        } else {
            collapsed.push(c);
            in_run = false;
        }
    }
    let verb: String = collapsed.trim().chars().take(24).collect();
    Profile {
        rev: 0,
        bio: s(&p["bio"]).chars().take(190).collect(),
        banner_color: if is_hex(&bc) { bc } else { String::new() },
        banner_url: safe_media(&bu),
        avatar_color: if is_hex(&s(&p["avatarColor"])) { s(&p["avatarColor"]) } else { String::new() },
        avatar_anim_url: safe_media(&anim),
        frame: if ui::FRAMES.contains(&frame.as_str()) { frame } else { "none".into() },
        accent: if is_hex(&s(&p["accent"])) { s(&p["accent"]) } else { String::new() },
        typing_verb: verb,
    }
}

fn ext_key(fid: &str) -> String {
    format!("teamsync_profile_ext::{fid}")
}

fn ensure_loaded() {
    let fid = state::friend_id();
    if fid.is_empty() || LOADED_FOR.with(|l| l.borrow().as_deref() == Some(fid.as_str())) {
        return;
    }
    LOADED_FOR.with(|l| *l.borrow_mut() = Some(fid.clone()));
    let saved = storage::get_value(&ext_key(&fid));
    let mut p = if saved.is_object() { sanitize(&saved) } else { Profile { frame: "none".into(), ..Default::default() } };
    p.rev = saved["rev"].as_i64().unwrap_or(0);
    MINE.with(|m| *m.borrow_mut() = p);
}

pub fn mine() -> Profile {
    ensure_loaded();
    MINE.with(|m| m.borrow().clone())
}

pub fn rev() -> i64 {
    mine().rev
}

fn persist_local() {
    let fid = state::friend_id();
    if !fid.is_empty() {
        storage::set_json(&ext_key(&fid), &mine());
    }
}

/// Newer revision from the account record (another device).
pub fn import_ext(ext: &Value) {
    if !ext.is_object() {
        return;
    }
    ensure_loaded();
    let incoming = ext["rev"].as_i64().unwrap_or(0);
    if incoming <= rev() {
        return;
    }
    let mut p = sanitize(ext);
    p.rev = incoming;
    MINE.with(|m| *m.borrow_mut() = p);
    persist_local();
}

pub fn export_ext() -> Value {
    serde_json::to_value(mine()).unwrap_or(Value::Null)
}

fn wire_payload(p: &Profile) -> Value {
    let mut out = json!({ "bio": p.bio, "frame": p.frame });
    if !p.banner_color.is_empty() || !p.banner_url.is_empty() {
        let mut b = json!({});
        if !p.banner_color.is_empty() {
            b["c"] = json!(p.banner_color);
        }
        if !p.banner_url.is_empty() {
            b["u"] = json!(p.banner_url);
        }
        out["banner"] = b;
    }
    for (k, v) in [("avatarColor", &p.avatar_color), ("anim", &p.avatar_anim_url), ("accent", &p.accent), ("tv", &p.typing_verb)] {
        if !v.is_empty() {
            out[k] = json!(v);
        }
    }
    out
}

async fn sync_to_supabase() {
    if state::with(|s| s.account_kind != "cloud") {
        return;
    }
    let Some(uid) = crate::supabase::user_id().await else { return };
    let _ = crate::supabase::from("profiles").eq("id", &uid).update(json!({ "profile_ext": export_ext() })).await;
}

pub fn save_mine(next: &Profile) {
    ensure_loaded();
    let mut p = sanitize(&serde_json::to_value(next).unwrap_or_default());
    p.rev = rev() + 1;
    MINE.with(|m| *m.borrow_mut() = p);
    persist_local();
    crate::accounts::save_profile();
    dom::spawn(sync_to_supabase());
    crate::presence::publish_presence();
    emit_profile(&state::friend_id());
}

fn emit_profile(fid: &str) {
    dom::dispatch_custom(dom::document().as_ref(), "ts:profile", &crate::jsobj! { "fid" => fid });
}

fn save_cache() {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > CACHE_MAX {
            let mut entries: Vec<(String, Value)> = std::mem::take(&mut *c).into_iter().collect();
            entries.sort_by(|a, b| b.1["at"].as_f64().unwrap_or(0.0).total_cmp(&a.1["at"].as_f64().unwrap_or(0.0)));
            entries.truncate(CACHE_MAX);
            *c = entries.into_iter().collect();
        }
        storage::set_json(CACHE_KEY, &*c);
    });
}

fn cached_rev(fid: &str) -> Option<i64> {
    CACHE.with(|c| c.borrow().get(fid).map(|e| e["rev"].as_i64().unwrap_or(0)))
}

pub fn profile_of(fid: &str) -> Option<Profile> {
    if !fid.is_empty() && fid == state::friend_id() {
        return Some(mine());
    }
    CACHE.with(|c| {
        c.borrow().get(fid).map(|e| {
            let mut p = sanitize(&e["profile"]);
            p.rev = e["rev"].as_i64().unwrap_or(0);
            p
        })
    })
}

pub fn typing_verb_of(fid: &str) -> String {
    profile_of(fid).map(|p| p.typing_verb).unwrap_or_default()
}

fn valid_fid(fid: &str) -> bool {
    (3..=128).contains(&fid.len()) && fid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn publish_to(fid: &str, payload: &Value, qos1: bool) -> bool {
    match state::global_mqtt().filter(|c| c.connected()) {
        Some(c) if !fid.is_empty() => {
            c.publish(&format!("teamsync/user/{fid}/events"), &payload.to_string(), if qos1 { PubOpts::QOS1 } else { PubOpts::default() });
            true
        }
        _ => false,
    }
}

/// Asks a friend for their profile (3 tries, 3 s apart).
pub fn request(fid: &str, want_rev: i64, force: bool) {
    if fid.is_empty() || fid == state::friend_id() || !valid_fid(fid) {
        return;
    }
    let have = if force { 0 } else { cached_rev(fid).unwrap_or(0) };
    if want_rev > 0 && have >= want_rev {
        return;
    }
    if PENDING.with(|p| p.borrow().contains_key(fid)) {
        return;
    }
    PENDING.with(|p| p.borrow_mut().insert(fid.to_string(), (0, 0)));
    attempt(fid.to_string(), have);
}

fn attempt(fid: String, have: i64) {
    let tries = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let e = p.get_mut(&fid)?;
        e.0 += 1;
        Some(e.0)
    });
    let Some(tries) = tries else { return };
    if tries > 3 {
        PENDING.with(|p| p.borrow_mut().remove(&fid));
        emit_profile(&fid);
        return;
    }
    publish_to(&fid, &json!({ "type": "req_profile", "fromId": state::friend_id(), "have": have }), false);
    let f2 = fid.clone();
    let timer = dom::set_timeout(3000, move || attempt(f2, have));
    PENDING.with(|p| {
        if let Some(e) = p.borrow_mut().get_mut(&fid) {
            e.1 = timer;
        }
    });
}

/// A presence carried `pr` newer than our cache: fetch (throttled, jittered).
pub fn on_rev_seen(fid: &str, rev: i64) {
    if cached_rev(fid).unwrap_or(0) >= rev {
        return;
    }
    let now = dom::now();
    let recent = LAST_REV_REQ.with(|l| {
        let mut l = l.borrow_mut();
        if now - l.get(fid).copied().unwrap_or(0.0) < 15_000.0 {
            return true;
        }
        l.insert(fid.to_string(), now);
        false
    });
    if recent {
        return;
    }
    let fid = fid.to_string();
    dom::set_timeout((js_sys::Math::random() * 1500.0) as i32, move || request(&fid, rev, false));
}

async fn answer(to: String) {
    if !valid_fid(&to) || crate::shell::status::is_invisible() {
        return;
    }
    let p = mine();
    let now = dom::now();
    let dup = LAST_ANSWERED.with(|l| {
        let mut l = l.borrow_mut();
        if l.get(&to).is_some_and(|(at, r)| now - at < 10_000.0 && *r == p.rev) {
            return true;
        }
        l.insert(to.clone(), (now, p.rev));
        false
    });
    if dup {
        return;
    }
    let mut payload = json!({ "type": "res_profile", "fromId": state::friend_id(), "rev": p.rev, "profile": wire_payload(&p) });
    if let Some(keys) = crate::space::crypto::public_keys().await {
        payload["keys"] = keys;
    }
    publish_to(&to, &payload, true);
}

pub fn on_event(data: &Value) {
    match data["type"].as_str() {
        Some("req_profile") => dom::spawn(answer(data["fromId"].as_str().unwrap_or("").to_string())),
        Some("res_profile") => {
            let fid = data["fromId"].as_str().unwrap_or("").to_string();
            if !valid_fid(&fid) || data.to_string().len() > 8192 {
                return;
            }
            let known = PENDING.with(|p| p.borrow().contains_key(&fid)) || state::is_friend(&fid) || cached_rev(&fid).is_some();
            if !known {
                return;
            }
            if data["keys"].is_object() && state::is_friend(&fid) {
                crate::space::crypto::remember_peer(&fid, &data["keys"]);
            }
            let r = data["rev"].as_i64().unwrap_or(0);
            let prof = serde_json::to_value(sanitize(&data["profile"])).unwrap_or_default();
            CACHE.with(|c| c.borrow_mut().insert(fid.clone(), json!({ "rev": r, "profile": prof, "at": dom::now() })));
            save_cache();
            if let Some((_, t)) = PENDING.with(|p| p.borrow_mut().remove(&fid)) {
                dom::clear_timeout(t);
            }
            emit_profile(&fid);
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ models

#[derive(Clone, Default)]
pub struct Model {
    pub kind: &'static str,
    pub fid: String,
    pub room_peer_id: Option<String>,
    pub name: String,
    pub real_name: String,
    pub avatar: Option<String>,
    pub status: String,
    pub custom: Option<(String, String)>,
    pub activity: Option<Value>,
    pub in_voice: bool,
    pub profile: Profile,
    pub is_friend: bool,
    pub muted: bool,
    pub loading: bool,
}

fn custom_of(v: &Value) -> Option<(String, String)> {
    v.is_object().then(|| (v["e"].as_str().unwrap_or("").to_string(), v["t"].as_str().unwrap_or("").to_string()))
}

pub fn friend_model(fid: &str) -> Model {
    let f = state::with(|s| s.friends.get(fid).cloned()).unwrap_or_default();
    let st = crate::shell::status::status_of(fid);
    let pres = crate::shell::status::presence_of(fid);
    let nick = crate::volume::nickname(fid);
    Model {
        kind: "friend",
        fid: fid.into(),
        name: nick.or_else(|| (!f.name.is_empty()).then(|| f.name.clone())).unwrap_or_else(|| fid.into()),
        real_name: f.name.clone(),
        avatar: f.avatar.clone(),
        loading: cached_rev(fid).is_none() && st != "offline" && PENDING.with(|p| p.borrow().contains_key(fid)),
        status: st,
        custom: pres.as_ref().and_then(|p| custom_of(&p["cs"])),
        activity: pres.as_ref().map(|p| p["act"].clone()).filter(|a| a.is_object()),
        in_voice: f.online && f.room.as_deref().is_some_and(|r| !r.is_empty()),
        profile: profile_of(fid).unwrap_or_default(),
        is_friend: !f.name.is_empty() && !f.temporary,
        muted: f.is_muted,
        room_peer_id: None,
    }
}

pub fn self_model(draft: Option<&Profile>) -> Model {
    let act = crate::shell::activity::mine().map(|g| json!({ "n": g.name, "sid": g.steam_app_id, "startLocal": g.started_at, "icon": g.icon }));
    Model {
        kind: "self",
        fid: state::friend_id(),
        name: state::my_name(),
        avatar: state::with(|s| s.my_avatar.clone()),
        status: crate::shell::status::effective(),
        custom: crate::shell::status::custom_active().map(|c| (c.e, c.t)),
        activity: act,
        in_voice: crate::room::in_room(),
        profile: draft.cloned().unwrap_or_else(mine),
        ..Default::default()
    }
}

pub fn room_peer_model(peer_id: &str, name: &str) -> Model {
    let fid = crate::users::resolve_peer_friend_id(peer_id);
    if let Some(f) = fid.as_ref().filter(|f| state::with(|s| s.friends.get(*f).is_some_and(|x| !x.temporary))) {
        let mut m = friend_model(f);
        m.room_peer_id = Some(peer_id.into());
        return m;
    }
    let rp = state::with(|s| s.room_presence_of.get(peer_id).cloned()).unwrap_or(Value::Null);
    let peer = state::peer(peer_id);
    let nick = crate::volume::nickname(peer_id);
    let pname = peer.as_ref().map(|p| p.borrow().name.clone()).filter(|n| !n.is_empty());
    Model {
        kind: "room",
        fid: fid.clone().unwrap_or_default(),
        room_peer_id: Some(peer_id.into()),
        name: nick.or(pname).or_else(|| (!name.is_empty()).then(|| name.to_string())).unwrap_or_else(|| "?".into()),
        avatar: peer.as_ref().and_then(|p| p.borrow().avatar.clone()),
        status: rp["st"].as_str().unwrap_or("online").into(),
        activity: Some(rp["act"].clone()).filter(|a| a.is_object()),
        in_voice: true,
        profile: fid.as_deref().and_then(profile_of).unwrap_or_default(),
        loading: fid.as_deref().is_some_and(|f| cached_rev(f).is_none() && PENDING.with(|p| p.borrow().contains_key(f))),
        ..Default::default()
    }
}

// ------------------------------------------------------------------- cards

fn banner_style(p: &Profile, seed: &str) -> String {
    if !p.banner_url.is_empty() {
        let bg = if p.banner_color.is_empty() { "#1e1f22" } else { &p.banner_color };
        return format!("background-image:url('{}');background-color:{}", esc(&p.banner_url), esc(bg));
    }
    if !p.banner_color.is_empty() {
        return format!("background-color:{}", esc(&p.banner_color));
    }
    if !p.accent.is_empty() {
        return format!("background-color:{}", esc(&p.accent));
    }
    format!("background-color:{}", ui::color_from_string(if seed.is_empty() { "?" } else { seed }))
}

fn activity_html(act: &Option<Value>, compact: bool) -> String {
    let Some(a) = act else { return String::new() };
    format!(
        r#"
      <div class="pc-section pc-activity {}">
        <div class="pc-label">{}</div>
        <div class="pc-act-row">
          {}
          <div class="pc-act-copy">
            <strong>{}</strong>
            <span class="pc-act-time">{}{}</span>
          </div>
        </div>
      </div>"#,
        if compact { "compact" } else { "" },
        esc(&t("profile.playing")),
        ui::game_art_html(a["sid"].as_i64().unwrap_or(0), a["icon"].as_str(), if compact { 48 } else { 64 }),
        esc(a["n"].as_str().unwrap_or("")),
        ui::GAMEPAD_SVG,
        ui::since_html(a["startLocal"].as_f64().unwrap_or(0.0), "")
    )
}

#[derive(Default)]
pub struct CardOpts<'a> {
    pub cls: &'a str,
    pub actions_html: String,
    pub compact: bool,
    pub preview: bool,
}

pub fn card_html(m: &Model, o: &CardOpts) -> String {
    let p = &m.profile;
    let seed = if m.fid.is_empty() { m.name.clone() } else { m.fid.clone() };
    let avatar = ui::avatar_html(&Avatar {
        src: m.avatar.as_deref(),
        name: &m.name,
        seed: Some(&seed),
        size: 80,
        status: Some(&m.status),
        frame: &p.frame,
        anim: Some(&p.avatar_anim_url),
        animate: true,
        color: Some(&p.avatar_color),
        ..Default::default()
    });
    let custom = match &m.custom {
        Some((e, tx)) if !e.is_empty() || !tx.is_empty() => format!(
            r#"<div class="pc-bubble">{}{}</div>"#,
            if e.is_empty() { String::new() } else { format!(r#"<span class="pc-bubble-emoji">{}</span>"#, esc(e)) },
            esc(tx)
        ),
        _ if m.kind == "self" && !o.preview => format!(r#"<button type="button" class="pc-bubble pc-bubble-empty" data-pc-action="custom-status">+ {}</button>"#, esc(&t("status.setCustom"))),
        _ => String::new(),
    };
    let accent = if p.accent.is_empty() { String::new() } else { format!("--pc-accent:{};", esc(&p.accent)) };
    let id_line = if m.fid.is_empty() {
        String::new()
    } else {
        format!(r#"<button type="button" class="pc-id" data-pc-action="copy-id" title="{}">{}</button>"#, esc(&t("status.copyId")), esc(&m.fid))
    };
    let real = if !m.real_name.is_empty() && m.real_name != m.name { format!(r#"<div class="pc-realname">{}</div>"#, esc(&m.real_name)) } else { String::new() };
    let voice = if m.in_voice && m.kind == "friend" {
        format!(
            r#"<div class="pc-voice"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><path d="M15.54 8.46a5 5 0 0 1 0 7.07"></path></svg>{}</div>"#,
            esc(&t("profile.inVoice"))
        )
    } else {
        String::new()
    };
    let bio = if p.bio.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="pc-section"><div class="pc-label">{}</div><div class="pc-bio">{}</div></div>"#, esc(&t("profile.aboutMe")), esc(&p.bio))
    };
    let loading = if m.loading { format!(r#"<div class="pc-loading">{}</div>"#, esc(&t("profile.loading"))) } else { String::new() };
    format!(
        r#"
      <div class="pc {}" style="{accent}" data-i18n-ignore>
        <div class="pc-banner {}" style="{}"></div>
        <div class="pc-head">
          <div class="pc-avatar">{avatar}</div>
          {custom}
        </div>
        <div class="pc-body">
          <div class="pc-name">{}</div>
          {real}
          {id_line}
          {voice}
          {}
          {bio}
          {loading}
          {}
        </div>
      </div>"#,
        o.cls,
        if p.banner_url.is_empty() { "" } else { "has-img" },
        banner_style(p, &seed),
        esc(&m.name),
        activity_html(&m.activity, o.compact),
        o.actions_html
    )
}

fn action_buttons(m: &Model) -> String {
    if m.kind == "self" {
        return String::new();
    }
    let mut b = Vec::new();
    if !m.fid.is_empty() {
        b.push(format!(r#"<button type="button" class="pc-btn pc-btn-pri" data-pc-action="message">{}</button>"#, esc(&t("profile.sendMessage"))));
    }
    if m.kind == "friend" && m.is_friend {
        b.push(format!(r#"<button type="button" class="pc-btn" data-pc-action="mute">{}</button>"#, esc(&t(if m.muted { "profile.unmute" } else { "profile.mute" }))));
        b.push(format!(r#"<button type="button" class="pc-btn pc-btn-danger" data-pc-action="remove">{}</button>"#, esc(&t("profile.removeFriend"))));
    } else if m.kind == "room" && m.room_peer_id.is_some() {
        b.push(format!(r#"<button type="button" class="pc-btn" data-pc-action="add-friend">{}</button>"#, esc(&t("profile.addFriend"))));
    }
    if b.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="pc-actions">{}</div>"#, b.join(""))
    }
}

fn bind_card_actions(root: &HtmlElement, m: Model) {
    dom::on_el(root, "click", move |e| {
        let Some(btn) = dom::closest(&e, "[data-pc-action]") else { return };
        match dom::data(&btn, "pcAction").as_deref() {
            Some("copy-id") => ui::copy_text(&m.fid),
            Some("custom-status") => {
                ui::close_popover();
                crate::shell::status::open_custom_dialog();
            }
            Some("message") => {
                ui::close_popover();
                match &m.room_peer_id {
                    Some(pid) if m.kind == "room" && !state::is_friend(&m.fid) => crate::users::open_server_dm(pid, &m.name),
                    _ => crate::dm::open_dm(&m.fid),
                }
            }
            Some("mute") => {
                ui::close_popover();
                crate::friends::toggle_mute_friend(&m.fid);
            }
            Some("remove") => {
                ui::close_popover();
                let f = m.fid.clone();
                dom::spawn(async move { crate::friends::remove_friend(&f).await });
            }
            Some("add-friend") => {
                ui::close_popover();
                if let Some(pid) = m.room_peer_id.clone() {
                    dom::spawn(async move { crate::users::send_room_friend_request(&pid).await });
                }
            }
            _ => {}
        }
    });
}

fn show_card(model_fn: std::rc::Rc<dyn Fn() -> Model>, anchor: Anchor, placement: &str) -> HtmlElement {
    let mut m = model_fn();
    if !m.fid.is_empty() && m.kind != "self" {
        request(&m.fid, 0, false);
        m = model_fn();
    }
    let html = format!(r#"<div class="pc-wrap">{}</div>"#, card_html(&m, &CardOpts { actions_html: action_buttons(&m), ..Default::default() }));
    let pop = ui::popover(&html, anchor, "ts-profile-pop", placement, Some(Box::new(|| OPEN_CARD.with(|o| *o.borrow_mut() = None))));
    bind_card_actions(&pop, m.clone());
    let (p2, mf) = (pop.clone(), model_fn.clone());
    let key = m.fid.clone();
    OPEN_CARD.with(|o| {
        *o.borrow_mut() = Some((
            key,
            Box::new(move || {
                let next = mf();
                if let Some(w) = dom::qs_in(&p2, ".pc-wrap") {
                    w.set_inner_html(&card_html(&next, &CardOpts { actions_html: action_buttons(&next), ..Default::default() }));
                }
            }),
        ))
    });
    pop
}

pub fn show_friend(fid: &str, anchor: Anchor) {
    let fid = fid.to_string();
    show_card(std::rc::Rc::new(move || friend_model(&fid)), anchor, "right");
}

pub fn show_room_peer(peer_id: &str, name: &str, anchor: Anchor) {
    let (p, n) = (peer_id.to_string(), name.to_string());
    show_card(std::rc::Rc::new(move || room_peer_model(&p, &n)), anchor, "right");
}

const CHECK: &str = r#"<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="3"><polyline points="20 6 9 17 4 12"></polyline></svg>"#;
const CHEVRON: &str = r#"<svg class="ts-menu-chevron" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.5"><polyline points="9 18 15 12 9 6"></polyline></svg>"#;

fn duration_menu(status: &str) -> String {
    let items = [("15m", "status.for15m"), ("1h", "status.for1h"), ("8h", "status.for8h"), ("24h", "status.for24h"), ("3d", "status.for3d"), ("forever", "status.forever")];
    let rows: String = items
        .iter()
        .map(|(k, l)| format!(r#"<button type="button" class="ts-menu-row" data-set-status="{status}" data-duration="{k}">{}</button>"#, esc(&t(l))))
        .collect();
    format!(r#"<div class="ts-submenu">{rows}</div>"#)
}

fn status_row(status: &str, current: &str) -> String {
    let desc = match status {
        "dnd" => format!("<small>{}</small>", esc(&t("status.dndDesc"))),
        "invisible" => format!("<small>{}</small>", esc(&t("status.invisibleDesc"))),
        _ => String::new(),
    };
    let sub = status != "online";
    format!(
        r#"
      <div class="ts-menu-row {} {}" {} role="menuitem" tabindex="0">
        <i class="ts-dot ts-dot-inline s-{status}"></i>
        <span class="ts-menu-text"><span>{}</span>{desc}</span>
        {}
        {}
      </div>"#,
        if sub { "has-sub" } else { "" },
        if current == status { "is-current" } else { "" },
        if sub { "" } else { r#"data-set-status="online" data-duration="forever""# },
        esc(&t(&format!("status.{status}"))),
        if sub { CHEVRON } else if current == status { CHECK } else { "" },
        if sub { duration_menu(status) } else { String::new() }
    )
}

fn self_panel_html() -> String {
    let m = self_model(None);
    let raw = crate::shell::status::raw_status();
    let until = crate::shell::status::until()
        .map(|u| format!("<small>{}</small>", esc(&tv("status.until", &[("time", &crate::i18n::format_time(u, None))]))))
        .unwrap_or_default();
    let menu = format!(
        r#"
        <div class="pc-menu">
          <button type="button" class="ts-menu-row" data-self-action="edit-profile">
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 20h9"></path><path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z"></path></svg>
            <span class="ts-menu-text"><span>{}</span></span>
          </button>
          <div class="ts-menu-sep"></div>
          <div class="ts-menu-row has-sub" role="menuitem" tabindex="0">
            <i class="ts-dot ts-dot-inline s-{raw}"></i>
            <span class="ts-menu-text"><span>{}</span>{until}</span>
            {CHEVRON}
            <div class="ts-submenu ts-submenu-up">
              {}
              <div class="ts-menu-sep"></div>
              {}
              {}
              {}
            </div>
          </div>
          <button type="button" class="ts-menu-row" data-self-action="custom-status">
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"></circle><path d="M8 14s1.5 2 4 2 4-2 4-2"></path><line x1="9" y1="9" x2="9.01" y2="9"></line><line x1="15" y1="9" x2="15.01" y2="9"></line></svg>
            <span class="ts-menu-text"><span>{}</span></span>
          </button>
          <div class="ts-menu-sep"></div>
          <button type="button" class="ts-menu-row" data-self-action="copy-id">
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>
            <span class="ts-menu-text"><span>{}</span></span>
          </button>
          <button type="button" class="ts-menu-row" data-self-action="switch-account">
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"></path><circle cx="12" cy="7" r="4"></circle></svg>
            <span class="ts-menu-text"><span>{}</span></span>
          </button>
        </div>"#,
        esc(&t("status.editProfile")),
        esc(&t(&format!("status.{raw}"))),
        status_row("online", &raw),
        status_row("idle", &raw),
        status_row("dnd", &raw),
        status_row("invisible", &raw),
        esc(&t(if m.custom.is_some() { "status.editCustom" } else { "status.setCustom" })),
        esc(&t("status.copyId")),
        esc(&t("status.switchAccount")),
    );
    card_html(&m, &CardOpts { cls: "pc-self", actions_html: menu, compact: true, preview: false })
}

pub fn show_self_panel(anchor: Element) {
    let html = format!(r#"<div class="pc-wrap">{}</div>"#, self_panel_html());
    let pop = ui::popover(&html, Anchor::El(anchor), "ts-profile-pop ts-self-pop", "top", Some(Box::new(|| OPEN_CARD.with(|o| *o.borrow_mut() = None))));
    dom::on_el(&pop, "click", |e| {
        if let Some(set) = dom::closest(&e, "[data-set-status]") {
            crate::shell::status::set_status(&dom::data(&set, "setStatus").unwrap_or_default(), &dom::data(&set, "duration").unwrap_or_else(|| "forever".into()));
            ui::close_popover();
            return;
        }
        if let Some(sub) = dom::closest(&e, ".ts-menu-row.has-sub") {
            if dom::closest(&e, ".ts-submenu .ts-menu-row:not(.has-sub)").is_none() {
                dom::toggle_class(&sub, "open", !dom::has_class(&sub, "open"));
                return;
            }
        }
        if let Some(a) = dom::closest(&e, "[data-self-action]") {
            ui::close_popover();
            match dom::data(&a, "selfAction").as_deref() {
                Some("edit-profile") => crate::settings::open_user_settings("profile"),
                Some("custom-status") => crate::shell::status::open_custom_dialog(),
                Some("copy-id") => ui::copy_text(&state::friend_id()),
                Some("switch-account") => {
                    if crate::room::in_room() {
                        crate::room::disconnect_app();
                    }
                    dom::click_id("btn-logout");
                }
                _ => {}
            }
            return;
        }
        if let Some(pc) = dom::closest(&e, "[data-pc-action]") {
            match dom::data(&pc, "pcAction").as_deref() {
                Some("copy-id") => ui::copy_text(&state::friend_id()),
                Some("custom-status") => {
                    ui::close_popover();
                    crate::shell::status::open_custom_dialog();
                }
                _ => {}
            }
        }
    });
    let p2 = pop.clone();
    OPEN_CARD.with(|o| {
        *o.borrow_mut() = Some((
            state::friend_id(),
            Box::new(move || {
                if let Some(w) = dom::qs_in(&p2, ".pc-wrap") {
                    w.set_inner_html(&self_panel_html());
                }
            }),
        ))
    });
}

fn refresh_open(fid: Option<String>) {
    let matches = OPEN_CARD.with(|o| o.borrow().as_ref().is_some_and(|(k, _)| fid.as_ref().is_none_or(|f| f == k)));
    if matches {
        // Take the closure out while running it (it may re-enter).
        if let Some((k, f)) = OPEN_CARD.with(|o| o.borrow_mut().take()) {
            f();
            OPEN_CARD.with(|o| {
                if o.borrow().is_none() {
                    *o.borrow_mut() = Some((k, f));
                }
            });
        }
    }
}

fn event_fid(e: &web_sys::Event) -> Option<String> {
    e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_str(&c.detail(), "fid"))
}

// ------------------------------------------------------------------ editor

fn editor_dirty() -> bool {
    DRAFT.with(|d| d.borrow().as_ref().is_some_and(|d| Profile { rev: 0, ..d.clone() } != Profile { rev: 0, ..mine() }))
}

pub fn is_editor_dirty() -> bool {
    editor_dirty()
}

fn frame_title(f: &str) -> String {
    let mut c = f.chars();
    let cap = c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    t(&format!("profile.frame{cap}"))
}

fn editor_preview() {
    let Some(root) = dom::by_id("settings-profile-root") else { return };
    let Some(d) = DRAFT.with(|d| d.borrow().clone()) else { return };
    if let Some(p) = dom::qs_in(&root, "[data-pe-preview]") {
        p.set_inner_html(&card_html(&self_model(Some(&d)), &CardOpts { preview: true, ..Default::default() }));
    }
    let verb = if d.typing_verb.trim().is_empty() { t("profile.typingVerbPlaceholder") } else { d.typing_verb.trim().to_string() };
    let name = state::my_name();
    if let Some(tp) = dom::qs_in(&root, "[data-pe-typing]") {
        dom::set_text(&tp, &tv("profile.typingPreview", &[("name", &if name.is_empty() { "Lazel".to_string() } else { name }), ("verb", &verb)]));
    }
    if let Some(b) = dom::qs_in(&root, "[data-pe-savebar]") {
        dom::toggle_class(&b, "hidden", !editor_dirty());
    }
    for b in dom::qsa_in(&root, ".pe-frame") {
        dom::toggle_class(&b, "active", dom::data(&b, "frame").as_deref() == Some(d.frame.as_str()));
    }
    if let Some(b) = dom::qs_in(&root, "[data-pe=\"remove-gif\"]") {
        dom::toggle_class(&b, "hidden", d.avatar_anim_url.is_empty());
    }
    if let Some(b) = dom::qs_in(&root, "[data-pe=\"remove-banner\"]") {
        dom::toggle_class(&b, "hidden", d.banner_url.is_empty());
    }
}

fn edit_draft(f: impl FnOnce(&mut Profile)) {
    DRAFT.with(|d| {
        if let Some(d) = d.borrow_mut().as_mut() {
            f(d)
        }
    });
    editor_preview();
}

pub fn render_editor() {
    let Some(root) = dom::by_id("settings-profile-root") else { return };
    let d = mine();
    DRAFT.with(|x| *x.borrow_mut() = Some(d.clone()));
    let (my_avatar, my_name) = state::with(|s| (s.my_avatar.clone(), s.my_name.clone()));
    let frames: String = ui::FRAMES
        .iter()
        .map(|f| {
            format!(
                r#"
      <button type="button" class="pe-frame {}" data-frame="{f}" title="{t}">
        {}
        <span>{t}</span>
      </button>"#,
                if d.frame == *f { "active" } else { "" },
                ui::avatar_html(&Avatar { src: my_avatar.as_deref(), name: &my_name, size: 44, frame: f, ..Default::default() }),
                t = esc(&frame_title(f)),
            )
        })
        .collect();
    let e = |k: &str| esc(&t(k));
    let or = |v: &str, d: &str| if v.is_empty() { d.to_string() } else { v.to_string() };
    root.set_inner_html(&format!(
        r##"
      <div class="pe-grid">
        <div class="pe-form">
          <div class="pe-field">
            <label>{}</label>
            <div class="pe-inline">
              <span class="pe-name">{}</span>
              <button type="button" class="btn-sec btn-sm" data-pe="edit-name">{}</button>
            </div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <div class="pe-inline">
              <button type="button" class="btn-pri btn-sm" data-pe="change-avatar">{}</button>
            </div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <p class="pe-help">{}</p>
            <div class="pe-inline">
              <button type="button" class="btn-sec btn-sm" data-pe="upload-gif">{}</button>
              <button type="button" class="btn-sec btn-sm {}" data-pe="remove-gif">{}</button>
              <input type="file" class="hidden" accept="image/gif" data-pe-file="gif" />
            </div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <div class="pe-inline"><input type="color" data-pe-input="avatarColor" value="{}" /></div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <p class="pe-help">{}</p>
            <div class="pe-inline">
              <input type="color" data-pe-input="bannerColor" value="{}" title="{}" />
              <button type="button" class="btn-sec btn-sm" data-pe="upload-banner">{}</button>
              <button type="button" class="btn-sec btn-sm {}" data-pe="remove-banner">{}</button>
              <input type="file" class="hidden" accept="image/png,image/jpeg,image/gif,image/webp" data-pe-file="banner" />
            </div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <div class="pe-frames">{frames}</div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <div class="pe-inline"><input type="color" data-pe-input="accent" value="{}" /></div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <textarea data-pe-input="bio" maxlength="190" rows="4" placeholder="{}">{}</textarea>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <p class="pe-help">{}</p>
            <input type="text" data-pe-input="typingVerb" maxlength="24" value="{}" placeholder="{}" />
            <div class="pe-typing-preview" data-pe-typing></div>
          </div>
        </div>
        <div class="pe-preview">
          <div class="pe-preview-label">{}</div>
          <div data-pe-preview></div>
        </div>
      </div>
      <div class="pe-savebar hidden" data-pe-savebar>
        <span>{}</span>
        <button type="button" class="btn-sec btn-sm" data-pe="reset">{}</button>
        <button type="button" class="btn-pri btn-sm" data-pe="save">{}</button>
      </div>"##,
        e("profile.displayName"),
        esc(&my_name),
        e("profile.editName"),
        e("profile.avatar"),
        e("profile.changeAvatar"),
        e("profile.animatedAvatar"),
        e("profile.animatedAvatarDesc"),
        e("profile.uploadGif"),
        if d.avatar_anim_url.is_empty() { "hidden" } else { "" },
        e("profile.remove"),
        e("profile.avatarColor"),
        esc(&or(&d.avatar_color, "#5865f2")),
        e("profile.banner"),
        e("profile.bannerDesc"),
        esc(&or(&d.banner_color, "#5865f2")),
        e("profile.bannerColor"),
        e("profile.uploadBanner"),
        if d.banner_url.is_empty() { "hidden" } else { "" },
        e("profile.remove"),
        e("profile.frame"),
        e("profile.accent"),
        esc(&or(&d.accent, "#5865f2")),
        e("profile.bio"),
        e("profile.bioPlaceholder"),
        esc(&d.bio),
        e("profile.typingVerb"),
        e("profile.typingVerbDesc"),
        esc(&d.typing_verb),
        e("profile.typingVerbPlaceholder"),
        e("profile.preview"),
        e("profile.unsaved"),
        e("profile.reset"),
        e("profile.saveChanges"),
    ));
    editor_preview();
    for input in dom::qsa_in(&root, "[data-pe-input]") {
        let i2 = input.clone();
        dom::on_el(&input, "input", move |_| {
            let k = dom::data(&i2, "peInput").unwrap_or_default();
            let v = dom::el_value(&i2);
            edit_draft(|d| match k.as_str() {
                "avatarColor" => d.avatar_color = v,
                "bannerColor" => d.banner_color = v,
                "accent" => d.accent = v,
                "bio" => d.bio = v,
                "typingVerb" => d.typing_verb = v,
                _ => {}
            });
        });
    }
    for b in dom::qsa_in(&root, ".pe-frame") {
        let f = dom::data(&b, "frame").unwrap_or_default();
        dom::on_el(&b, "click", move |_| {
            let f = f.clone();
            edit_draft(|d| d.frame = f);
        });
    }
    if let Some(inp) = dom::qs_in(&root, "[data-pe-file=\"gif\"]") {
        let i2: HtmlInputElement = inp.clone().unchecked_into();
        dom::on_el(&inp, "change", move |_| {
            let file = i2.files().and_then(|f| f.get(0));
            i2.set_value("");
            let Some(file) = file else { return };
            if file.type_() != "image/gif" {
                toast::warn(&t("profile.gifOnly"));
                return;
            }
            if file.size() > 2.0 * 1024.0 * 1024.0 {
                toast::warn(&t("profile.fileTooLarge"));
                return;
            }
            dom::spawn(async move {
                if let Some(url) = upload_media(&file, "avatar_anim.gif", "image/gif").await {
                    edit_draft(|d| d.avatar_anim_url = url);
                    first_frame_avatar(file).await;
                }
            });
        });
    }
    if let Some(inp) = dom::qs_in(&root, "[data-pe-file=\"banner\"]") {
        let i2: HtmlInputElement = inp.clone().unchecked_into();
        dom::on_el(&inp, "change", move |_| {
            let file = i2.files().and_then(|f| f.get(0));
            i2.set_value("");
            let Some(file) = file else { return };
            let ext = match file.type_().as_str() {
                "image/gif" => "gif",
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/webp" => "webp",
                _ => {
                    toast::warn(&t("profile.imageOnly"));
                    return;
                }
            };
            if file.size() > 4.0 * 1024.0 * 1024.0 {
                toast::warn(&t("profile.fileTooLarge"));
                return;
            }
            dom::spawn(async move {
                if let Some(url) = upload_media(&file, &format!("banner.{ext}"), &file.type_()).await {
                    edit_draft(|d| d.banner_url = url);
                }
            });
        });
    }
    if dom::data(&root, "peBound").is_some() {
        return;
    }
    dom::set_attr(&root, "data-pe-bound", "1");
    let r2 = root.clone();
    dom::on_el(&root, "click", move |e| {
        let Some(btn) = dom::closest(&e, "[data-pe]") else { return };
        if DRAFT.with(|d| d.borrow().is_none()) {
            return;
        }
        let pick = |kind: &str| {
            if let Some(i) = dom::qs_in(&r2, &format!("[data-pe-file=\"{kind}\"]")) {
                i.click();
            }
        };
        match dom::data(&btn, "pe").as_deref() {
            Some("edit-name") => dom::click_id("btn-edit-name"),
            Some("change-avatar") => dom::click_id("my-avatar-input"),
            Some("upload-gif") => pick("gif"),
            Some("remove-gif") => edit_draft(|d| d.avatar_anim_url.clear()),
            Some("upload-banner") => pick("banner"),
            Some("remove-banner") => edit_draft(|d| d.banner_url.clear()),
            Some("reset") => render_editor(),
            Some("save") => {
                if let Some(d) = DRAFT.with(|d| d.borrow().clone()) {
                    save_mine(&d);
                    toast::ok(&t("profile.saved"));
                    render_editor();
                }
            }
            _ => {}
        }
    });
}

async fn upload_media(blob: &web_sys::Blob, name: &str, content_type: &str) -> Option<String> {
    let r: Result<String, String> = async {
        let uid = crate::supabase::user_id().await.ok_or("no-session")?;
        let path = format!("{uid}/{name}");
        crate::supabase::upload("avatars", &path, blob.clone(), content_type, 604_800).await.map_err(|e| e.message)?;
        let url = format!("{}?v={}", crate::supabase::public_url("avatars", &path), crate::util::to_base36(dom::now() as u64));
        let safe = safe_media(&url);
        if safe.is_empty() { Err("unsafe url".into()) } else { Ok(safe) }
    }
    .await;
    match r {
        Ok(u) => Some(u),
        Err(e) => {
            crate::warn!("profile media upload failed: {e}");
            toast::danger(&t("profile.uploadFailed"));
            None
        }
    }
}

/// The GIF's first frame becomes the still avatar (128 px square crop).
async fn first_frame_avatar(file: web_sys::File) {
    let url = crate::util::object_url(&file);
    let Ok(img) = web_sys::HtmlImageElement::new() else { return };
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    for (ev, ok) in [("load", true), ("error", false)] {
        let tx = tx.clone();
        dom::on_el(&img, ev, move |_| {
            if let Some(f) = tx.borrow_mut().take() {
                f(ok)
            }
        });
    }
    img.set_src(&url);
    let ok = rx.await.unwrap_or(false);
    let result: Option<()> = async {
        if !ok {
            return None;
        }
        let canvas: web_sys::HtmlCanvasElement = dom::create("canvas").unchecked_into();
        canvas.set_width(128);
        canvas.set_height(128);
        let ctx: web_sys::CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
        let (w, h) = (img.natural_width() as f64, img.natural_height() as f64);
        let s = w.min(h);
        ctx.draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(&img, (w - s) / 2.0, (h - s) / 2.0, s, s, 0.0, 0.0, 128.0, 128.0).ok()?;
        let data = canvas.to_data_url_with_type_and_encoder_options("image/jpeg", &wasm_bindgen::JsValue::from_f64(0.85)).ok()?;
        let blob = crate::util::data_url_to_blob(&data)?;
        let public = crate::accounts::upload_avatar_to_storage(blob).await?;
        state::with_mut(|s| s.my_avatar = Some(public));
        crate::accounts::save_profile();
        crate::presence::publish_presence();
        emit_profile(&state::friend_id());
        Some(())
    }
    .await;
    let _ = result;
    crate::util::revoke_url(&url);
}

pub fn init() {
    dom::spawn(async {
        let env = crate::bridge::get_env().await;
        if let Some(url) = env.supabase_url.filter(|u| !u.is_empty()) {
            let prefix = format!("{}/storage/v1/object/public/avatars/", url.trim_end_matches('/'));
            MEDIA_PREFIX.with(|m| *m.borrow_mut() = Some(prefix));
        }
    });
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:profile", |e| refresh_open(event_fid(&e)));
    dom::on_el(doc.as_ref(), "ts:presence", |e| refresh_open(event_fid(&e)));
    for ev in ["ts:status", "ts:activity"] {
        dom::on_el(doc.as_ref(), ev, |_| refresh_open(Some(state::friend_id())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_whitelist() {
        assert_eq!(
            safe_media("https://zperyrjpfumtblossyod.supabase.co/storage/v1/object/public/avatars/u1/banner.png?v=abc"),
            "https://zperyrjpfumtblossyod.supabase.co/storage/v1/object/public/avatars/u1/banner.png?v=abc"
        );
        assert_eq!(safe_media("https://evil.example/storage/v1/object/public/avatars/x.png"), "");
        assert_eq!(safe_media("https://zperyrjpfumtblossyod.supabase.co/storage/v1/object/public/avatars/<x>.png"), "");
        let p = sanitize(&json!({ "bio": "hi", "frame": "gold", "banner": { "c": "#112233" }, "tv": "yazıyor<b>" }));
        assert_eq!(p.frame, "gold");
        assert_eq!(p.banner_color, "#112233");
        assert_eq!(p.typing_verb, "yazıyor b");
    }
}

/// My own card (not the menu panel), e.g. from my call tile.
pub fn show_self_card(anchor: Anchor) {
    show_card(std::rc::Rc::new(|| self_model(None)), anchor, "right");
}
