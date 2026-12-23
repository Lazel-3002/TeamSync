//! Extended profiles (bio, banner, frame, accent, animated avatar, typing
//! verb) with revision-based exchange over personal MQTT topics, profile
//! cards, the self panel and the profile editor (port of js/profile.js).

use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Anchor, Avatar};
use crate::{dom, profile_media, state, storage, toast};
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
    /// P2P avatar tanımlayıcısı (`tsm:…`, bkz. `profile_media`).
    pub avatar_ref: String,
    pub frame: String,
    pub accent: String,
    pub typing_verb: String,
    /// Yalnız kendi profilimde: eski Supabase kova adresleri; ilgili resim
    /// değişene dek eski sürüm arkadaşlara gönderilir.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy: Option<Legacy>,
    /// Yalnız önbellekteki kişilerde: çizilecek avatar.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub avatar_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Legacy {
    pub av: String,
    pub an: String,
    pub bn: String,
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
    /// Düzenleyicide yeni seçilen GIF'in ilk karesi: (kare, ait olduğu GIF).
    static DRAFT_STILL: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

/// Eski Supabase "avatars" kovası adresi (yalnızca okunur), değilse boş.
pub fn legacy_media(url: &str) -> String {
    if !profile_media::is_legacy_url(url) {
        return String::new();
    }
    if MEDIA_PREFIX.with(|m| m.borrow().as_ref().is_some_and(|p| !url.starts_with(p.as_str()))) {
        return String::new();
    }
    url.to_string()
}

/// Saklanabilir görsel değeri: P2P tanımlayıcısı ya da eski kova adresi.
/// Çizim için her zaman `profile_media::src` kullanılır.
pub fn safe_media(url: &str) -> String {
    if profile_media::is_ref(url) {
        url.to_string()
    } else {
        legacy_media(url)
    }
}

pub fn sanitize(raw: &Value) -> Profile {
    let p = if raw.is_object() { raw.clone() } else { json!({}) };
    let banner = if p["banner"].is_object() { p["banner"].clone() } else { json!({}) };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let bc = [s(&banner["c"]), s(&p["bannerColor"])].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    // Yeni istemcilerde `pm` (P2P tanımlayıcıları) önce gelir; eski alanlar
    // eski sürümler içindir.
    let media_ref = |v: &Value| Some(s(v)).filter(|r| profile_media::is_ref(r));
    let first = |list: [Option<String>; 3]| list.into_iter().flatten().find(|v| !v.is_empty()).unwrap_or_default();
    let banner_url = first([media_ref(&p["pm"]["bn"]), Some(safe_media(&s(&p["bannerUrl"]))), Some(legacy_media(&s(&banner["u"])))]);
    let avatar_anim_url = first([media_ref(&p["pm"]["an"]), Some(safe_media(&s(&p["avatarAnimUrl"]))), Some(legacy_media(&s(&p["anim"])))]);
    let avatar_ref = first([media_ref(&p["pm"]["av"]), media_ref(&p["avatarRef"]), None]);
    let legacy = p["legacy"].is_object().then(|| {
        let l = |k: &str| legacy_media(&s(&p["legacy"][k]));
        Legacy { av: l("av"), an: l("an"), bn: l("bn") }
    });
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
        banner_url,
        avatar_color: if is_hex(&s(&p["avatarColor"])) { s(&p["avatarColor"]) } else { String::new() },
        avatar_anim_url,
        avatar_ref,
        frame: if ui::FRAMES.contains(&frame.as_str()) { frame } else { "none".into() },
        accent: if is_hex(&s(&p["accent"])) { s(&p["accent"]) } else { String::new() },
        typing_verb: verb,
        legacy,
        avatar_url: String::new(),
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

/// Eski sürüm arkadaşlar yalnızca banner.u / anim / av alanlarını (kova
/// adresleri) tanır; yeni istemciler `pm` içindeki tanımlayıcıları kullanır.
fn wire_payload(p: &Profile) -> Value {
    let mut out = json!({ "bio": p.bio, "frame": p.frame });
    let lg = p.legacy.clone().unwrap_or_default();
    let old = |cur: &str, saved: &str| Some(legacy_media(cur)).filter(|u| !u.is_empty()).unwrap_or_else(|| legacy_media(saved));
    let (old_banner, old_anim) = (old(&p.banner_url, &lg.bn), old(&p.avatar_anim_url, &lg.an));
    if !p.banner_color.is_empty() || !old_banner.is_empty() {
        let mut b = json!({});
        if !p.banner_color.is_empty() {
            b["c"] = json!(p.banner_color);
        }
        if !old_banner.is_empty() {
            b["u"] = json!(old_banner);
        }
        out["banner"] = b;
    }
    for (k, v) in [("avatarColor", &p.avatar_color), ("anim", &old_anim), ("accent", &p.accent), ("tv", &p.typing_verb)] {
        if !v.is_empty() {
            out[k] = json!(v);
        }
    }
    let avatar = state::with(|s| s.my_avatar.clone()).unwrap_or_default();
    let mut pm = Map::new();
    for (k, v) in [("bn", &p.banner_url), ("an", &p.avatar_anim_url), ("av", &avatar)] {
        if profile_media::is_ref(v) {
            pm.insert(k.into(), json!(v));
        }
    }
    if !pm.is_empty() {
        out["pm"] = Value::Object(pm);
    }
    out
}

async fn sync_to_supabase() {
    if state::with(|s| s.account_kind != "cloud") {
        return;
    }
    let Some(uid) = crate::supabase::user_id().await else { return };
    // Yalnızca metin: resim verisi (data:/blob:) server_safe ile atılır.
    let ext = profile_media::server_safe(&export_ext(), "profile_ext");
    let _ = crate::supabase::from("profiles").eq("id", &uid).update(json!({ "profile_ext": ext })).await;
}

/// Düzenleyiciden kayıt: değişen resmin eski kova adresi silinir (eski sürüm
/// arkadaşlar o resim için baş harfe / renge düşer).
pub fn save_mine(next: &Profile) {
    let prev = mine();
    let mut p = next.clone();
    let mut lg = prev.legacy.unwrap_or_default();
    if p.banner_url != prev.banner_url {
        lg.bn.clear();
    }
    if p.avatar_anim_url != prev.avatar_anim_url {
        lg.an.clear();
    }
    if p.avatar_ref != prev.avatar_ref {
        lg.av.clear();
    }
    p.legacy = Some(lg);
    store_mine(&p);
}

/// Mevcut profile küçük bir yama (avatar tanımlayıcısı, eski adreslerin
/// taşınması); `legacy` olduğu gibi yazılır.
pub fn update_mine(f: impl FnOnce(&mut Profile)) {
    let mut p = mine();
    f(&mut p);
    p.legacy.get_or_insert_with(Default::default);
    store_mine(&p);
}

fn store_mine(next: &Profile) {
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
            p.avatar_url = safe_media(e["profile"]["avatarUrl"].as_str().unwrap_or(""));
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

fn publish_to(fid: &str, payload: &Value, qos1: bool) {
    if !fid.is_empty() && state::global_mqtt().is_some_and(|c| c.connected()) {
        state::publish_user_event(fid, payload, qos1);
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

/// `via_e2e`: istek v2 zarfla mı geldi? Gelmediyse istek sahibi hesap
/// anahtarımı bilmiyor olabilir; yanıt (anahtarlarımı taşıdığı için) eski
/// sarmalla gider, yoksa açamaz ve beni hiç öğrenemezdi.
async fn answer(to: String, via_e2e: bool) {
    if !valid_fid(&to) || crate::shell::status::is_invisible() || crate::shell::friends::is_blocked(&to) {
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
        // akv:1 → bunlar HESAP kimliği (v2 DM); mk → eski cihaz anahtarının
        // yeni hesap anahtarlarını onayladığı göç imzası.
        if crate::space::crypto::account_keys_sync().is_some_and(|a| a["ik"].is_string() && a["ik"] == keys["ik"]) {
            payload["akv"] = json!(1);
            if let Some(mk) = crate::space::crypto::migration_proof_sync() {
                payload["mk"] = mk;
            }
        }
        payload["keys"] = keys;
    }
    if !via_e2e {
        payload["__plain"] = json!(1);
    }
    // Arkadaş olmayan grup üyeleri presence görmez: avatar burada. `av` yalnızca
    // eski sürümler içindir; yeni istemciler profile.pm.av'yi kullanır.
    if let Some(av) = profile_media::legacy_avatar() {
        payload["av"] = json!(av);
    }
    publish_to(&to, &payload, true);
}

fn shares_group(fid: &str) -> bool {
    crate::space::groups::list().iter().any(|g| g.members.iter().any(|m| m["fid"].as_str() == Some(fid)))
}

pub fn on_event(data: &Value) {
    match data["type"].as_str() {
        Some("req_profile") => {
            let via_e2e = !matches!(data["__e2e"], Value::Null | Value::Bool(false));
            dom::spawn(answer(data["fromId"].as_str().unwrap_or("").to_string(), via_e2e))
        }
        Some("res_profile") => {
            let fid = data["fromId"].as_str().unwrap_or("").to_string();
            if !valid_fid(&fid) || data.to_string().len() > 8192 {
                return;
            }
            // Ortak bir grubun üyesi (arkadaş olmasa da) kabul edilir: üye
            // panelinde ad/avatar.
            let listed = state::with(|s| s.friends.contains_key(&fid));
            let known = listed || PENDING.with(|p| p.borrow().contains_key(&fid)) || cached_rev(&fid).is_some() || shares_group(&fid);
            if !known {
                return;
            }
            if data["keys"].is_object() && listed {
                let mk = &data["mk"];
                let proof = (mk["ik"].is_string() && mk["sig"].is_string()).then(|| json!({ "ik": mk["ik"], "sig": mk["sig"] }));
                crate::space::crypto::remember_peer_opts(&fid, &data["keys"], data["akv"] == json!(1), proof.as_ref());
            }
            let r = data["rev"].as_i64().unwrap_or(0);
            let mut prof = sanitize(&data["profile"]);
            prof.legacy = None;
            // Tanımlayıcı yalnız sahibinin kendi kimliğiyle geçerlidir.
            let foreign = |v: &str| profile_media::parse(v).is_some_and(|m| m.fid != fid);
            for v in [&mut prof.banner_url, &mut prof.avatar_anim_url, &mut prof.avatar_ref] {
                if foreign(v) {
                    v.clear();
                }
            }
            let reference = prof.avatar_ref.clone();
            prof.avatar_url = if reference.is_empty() { legacy_media(data["av"].as_str().unwrap_or("")) } else { reference.clone() };
            let prof = serde_json::to_value(prof).unwrap_or_default();
            CACHE.with(|c| c.borrow_mut().insert(fid.clone(), json!({ "rev": r, "profile": prof, "at": dom::now() })));
            // Listedeki avatar da yenilensin (baytlar gelene dek eskisi kalır).
            if listed && !reference.is_empty() {
                profile_media::adopt_friend_avatar(&fid, &reference);
            }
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
    pub blocked: bool,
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
        avatar: f.avatar.clone().filter(|a| !a.is_empty()).or_else(|| profile_of(fid).map(|p| p.avatar_url).filter(|a| !a.is_empty())),
        blocked: crate::shell::friends::is_blocked(fid),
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

/// Arkadaş olmayan grup üyesi: adı ve durumu grup bilgisinden gelir.
fn member_model(fid: &str, name: &str, status: &str) -> Model {
    let mut m = friend_model(fid);
    if m.name == fid && !name.is_empty() {
        m.name = name.into();
    }
    if m.status == "offline" && !status.is_empty() {
        m.status = status.into();
        m.loading = cached_rev(fid).is_none() && status != "offline" && PENDING.with(|p| p.borrow().contains_key(fid));
    }
    m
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

fn banner_style(p: &Profile, img: &str, seed: &str) -> String {
    if !img.is_empty() {
        let bg = if p.banner_color.is_empty() { "var(--bg-dark)" } else { &p.banner_color };
        return format!("background-image:url('{}');background-color:{}", esc(img), esc(bg));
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

/// Güvenlik kodu: iki hesabın açık anahtarlarından 12 hane (`space::dm_e2ee`).
fn safety_html(m: &Model) -> String {
    if m.kind != "friend" || !m.is_friend || m.fid.is_empty() || m.fid == state::friend_id() {
        return String::new();
    }
    let st = crate::space::dm_e2ee::status(&m.fid);
    let title = esc(&t("e2e.safetyTitle"));
    let hint = |key: &str| esc(&tv(key, &[("name", &m.name)]));
    let (cls, icon, hint) = match st.mode.as_str() {
        "changed" => ("is-changed", "alert", hint("e2e.keyChanged")),
        "e2ee" => ("is-on", "lock", hint("e2e.safetyHint")),
        _ => {
            return format!(
                r#"<div class="pc-section pc-safety is-off"><div class="pc-label">{}<span>{title}</span></div><p class="pc-safety-hint">{}</p></div>"#,
                ui::icon("unlock", 12),
                hint("e2e.off")
            )
        }
    };
    let code = crate::space::dm_e2ee::safety_code_sync(&m.fid).unwrap_or_else(|| "···· ···· ····".into());
    format!(
        r#"<div class="pc-section pc-safety {cls}" data-safety-fid="{}"><div class="pc-label">{}<span>{title}</span></div><div class="pc-safety-code">{}</div><p class="pc-safety-hint">{hint}</p></div>"#,
        esc(&m.fid),
        ui::icon(icon, 12),
        esc(&code)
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
    let safety = safety_html(m);
    let banner_img = profile_media::src(&p.banner_url);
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
          {safety}
          {loading}
          {}
        </div>
      </div>"#,
        o.cls,
        if banner_img.is_empty() { "" } else { "has-img" },
        banner_style(p, &banner_img, &seed),
        esc(&m.name),
        activity_html(&m.activity, o.compact),
        o.actions_html
    )
}

/// Düzen: birincil eylem tam genişlik en üstte, ikincil eylemler eşit bir
/// satırda, yıkıcı eylemler (çıkar / engelle) en altta daha sakin bir satırda.
fn action_buttons(m: &Model) -> String {
    let b = |action: &str, key: &str, cls: &str| format!(r#"<button type="button" class="pc-btn {cls}" data-pc-action="{action}">{}</button>"#, esc(&t(key)));
    let (mut pri, mut sec, mut danger) = (String::new(), Vec::new(), Vec::new());
    if m.kind == "self" {
        sec.push(b("edit-profile", "profile.editProfile", ""));
    } else if m.kind == "friend" && m.blocked {
        sec.push(b("unblock", "friends.unblock", ""));
    } else {
        // Ortak gruptaki, arkadaş olmayan üye.
        let group_only = m.kind == "friend" && !m.is_friend;
        if !m.fid.is_empty() && !group_only {
            pri = b("message", "profile.sendMessage", "pc-btn-pri");
        }
        if m.kind == "friend" && m.is_friend {
            sec.push(b("mute", if m.muted { "profile.unmute" } else { "profile.mute" }, ""));
            danger.push(b("remove", "profile.removeFriend", "pc-btn-danger"));
            danger.push(b("block", "friends.block", "pc-btn-danger"));
        } else if group_only && !m.fid.is_empty() {
            pri = b("request", "profile.addFriend", "pc-btn-pri");
            danger.push(b("block", "friends.block", "pc-btn-danger"));
        } else if m.kind == "room" && m.room_peer_id.is_some() {
            sec.push(b("add-friend", "profile.addFriend", ""));
        }
    }
    let row = |items: String, cls: &str| if items.is_empty() { String::new() } else { format!(r#"<div class="pc-actions-row {cls}">{items}</div>"#) };
    let html = format!("{}{}{}", row(pri, "is-pri"), row(sec.concat(), "is-sec"), row(danger.concat(), "is-danger"));
    if html.is_empty() {
        html
    } else {
        format!(r#"<div class="pc-actions">{html}</div>"#)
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
            Some("request") => {
                ui::close_popover();
                let f = m.fid.clone();
                dom::spawn(async move { crate::presence::send_friend_request_to(&f, false).await });
            }
            Some("block") => {
                ui::close_popover();
                let (f, n) = (m.fid.clone(), m.name.clone());
                dom::spawn(async move {
                    crate::shell::friends::confirm_block(&f, &n).await;
                });
            }
            Some("unblock") => {
                ui::close_popover();
                crate::shell::friends::unblock_user(&m.fid, false);
            }
            Some("edit-profile") => {
                ui::close_popover();
                crate::settings::open_user_settings("profile");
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
    if !ui::popover_is(&pop) {
        return pop; // aynı düğmeye ikinci tıklama: kart kapandı
    }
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
                    ui::reposition_popover(&p2);
                }
            }),
        ))
    });
    pop
}

pub fn show_friend(fid: &str, anchor: Anchor) {
    show_member(fid, "", "", anchor);
}

/// Arkadaş olmayabilecek kişi (grup üyesi): `name` / `status` ipucu olarak
/// kullanılır. Kendi kimliğim verilirse "ben" kartı açılır.
pub fn show_member(fid: &str, name: &str, status: &str, anchor: Anchor) {
    if fid == state::friend_id() {
        return show_self_card(anchor);
    }
    let (fid, name, status) = (fid.to_string(), name.to_string(), status.to_string());
    show_card(std::rc::Rc::new(move || member_model(&fid, &name, &status)), anchor, "right");
}

pub fn show_room_peer(peer_id: &str, name: &str, anchor: Anchor) {
    if peer_id == "self" || peer_id == state::my_id() {
        return show_self_card(anchor);
    }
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
    if !ui::popover_is(&pop) {
        return;
    }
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
                    ui::reposition_popover(&p2);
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
    // avatar_ref / legacy ayrı kaydedilir, "kaydedilmemiş" sayılmaz.
    let plain = |p: Profile| Profile { rev: 0, legacy: None, avatar_ref: String::new(), ..p };
    DRAFT.with(|d| d.borrow().clone()).is_some_and(|d| plain(d) != plain(mine()))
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

/// Görsel seçiminin sonucu ilgili alanın altında satır içi gösterilir.
fn show_media_msg(root: &HtmlElement, kind: &str, text: &str, error: bool) {
    for el in dom::qsa_in(root, "[data-pe-msg]") {
        let on = !text.is_empty() && dom::data(&el, "peMsg").as_deref() == Some(kind);
        dom::toggle_class(&el, "hidden", !on);
        dom::toggle_class(&el, "is-error", on && error);
        el.set_inner_html(&if on { format!("{}<span>{}</span>", ui::icon(if error { "alert" } else { "info" }, 14), esc(text)) } else { String::new() });
    }
}

/// Resimler bu cihazda işlenir ve saklanır; hiçbir bayt sunucuya gitmez.
async fn pick_media(root: HtmlElement, kind: &'static str, file: web_sys::File) {
    show_media_msg(&root, kind, &t("profile.mediaProcessing"), false);
    let r = match kind {
        "avatar" => profile_media::set_own_avatar_from_file(file).await.map(|_| {
            let av = state::with(|s| s.my_avatar.clone()).unwrap_or_default();
            // Kaydet'te önceki GIF'in ilk karesi yeni avatarın üstüne yazılmasın.
            DRAFT_STILL.with(|s| *s.borrow_mut() = None);
            edit_draft(|d| d.avatar_ref = av);
            toast::ok(&t("profile.avatarSaved"));
        }),
        "gif" => profile_media::process_anim_avatar(file).await.map(|(gif, still)| {
            // İlk kare sabit avatar olur (listeler); Kaydet'te uygulanır.
            DRAFT_STILL.with(|s| *s.borrow_mut() = Some((still, gif.clone())));
            edit_draft(|d| d.avatar_anim_url = gif);
        }),
        _ => profile_media::process_banner(file).await.map(|b| edit_draft(|d| d.banner_url = b)),
    };
    match r {
        Ok(()) => show_media_msg(&root, kind, "", false),
        Err(e) => show_media_msg(&root, kind, &profile_media::error_text(&e), true),
    }
}

pub fn render_editor() {
    let Some(root) = dom::by_id("settings-profile-root") else { return };
    let d = mine();
    DRAFT.with(|x| *x.borrow_mut() = Some(d.clone()));
    DRAFT_STILL.with(|s| *s.borrow_mut() = None);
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
            <p class="pe-help pe-local-note" data-pe-local-note>{}<span>{}</span></p>
            <div class="pe-inline">
              <button type="button" class="btn-pri btn-sm" data-pe="change-avatar">{}</button>
              <input type="file" class="hidden" accept="image/png,image/jpeg,image/webp,image/gif" data-pe-file="avatar" />
            </div>
            <div class="pe-media-msg hidden" data-pe-msg="avatar" role="alert"></div>
          </div>
          <div class="pe-field">
            <label>{}</label>
            <p class="pe-help">{}</p>
            <div class="pe-inline">
              <button type="button" class="btn-sec btn-sm" data-pe="upload-gif">{}</button>
              <button type="button" class="btn-sec btn-sm {}" data-pe="remove-gif">{}</button>
              <input type="file" class="hidden" accept="image/gif" data-pe-file="gif" />
            </div>
            <div class="pe-media-msg hidden" data-pe-msg="gif" role="alert"></div>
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
            <div class="pe-media-msg hidden" data-pe-msg="banner" role="alert"></div>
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
        ui::icon("lock", 14),
        e("profile.mediaLocalNote"),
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
    for kind in ["avatar", "gif", "banner"] {
        let Some(inp) = dom::qs_in(&root, &format!("[data-pe-file=\"{kind}\"]")) else { continue };
        let i2: HtmlInputElement = inp.clone().unchecked_into();
        let r2 = root.clone();
        dom::on_el(&inp, "change", move |_| {
            let file = i2.files().and_then(|f| f.get(0));
            i2.set_value("");
            if let Some(file) = file {
                dom::spawn(pick_media(r2.clone(), kind, file));
            }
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
            Some("change-avatar") => pick("avatar"),
            Some("upload-gif") => pick("gif"),
            Some("remove-gif") => edit_draft(|d| d.avatar_anim_url.clear()),
            Some("upload-banner") => pick("banner"),
            Some("remove-banner") => edit_draft(|d| d.banner_url.clear()),
            Some("reset") => render_editor(),
            Some("save") => {
                if let Some(mut d) = DRAFT.with(|d| d.borrow().clone()) {
                    if let Some((still, _)) = DRAFT_STILL.with(|s| s.borrow().clone()).filter(|(_, gif)| *gif == d.avatar_anim_url) {
                        profile_media::set_state_avatar(&still);
                        d.avatar_ref = still;
                    }
                    save_mine(&d);
                    profile_media::render_own_avatar_img();
                    toast::ok(&t("profile.saved"));
                    render_editor();
                }
            }
            _ => {}
        }
    });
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
