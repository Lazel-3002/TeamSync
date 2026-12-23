//! End-to-end encrypted group chats over MQTT (port of js/space/groups.js).
//!
//! Each group has a random AES key (epoch-versioned). Topics are derived
//! with HMAC so the broker learns nothing: `teamsync/s/<T>/{ev,eph,to/<x>}`.
//! History is a signed append-only event log kept in IndexedDB and synced
//! peer-to-peer (heartbeats compare counts; `sreq`/`sres` fill gaps).

use crate::i18n::{t, tv};
use crate::mqtt::{self, Client, PubOpts};
use crate::space::{crypto, store};
use crate::{dom, js, state, toast, util};
use indexmap::IndexSet;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use teamsync_core::group_rules::{self as rules, clean_name, keys_of, member, member_at, valid_members, Rotate, MAX_OLD, SKEW};
pub use teamsync_core::group_rules::MAX_MEMBERS;
use teamsync_core::server_state::valid_fid;
use wasm_bindgen::{JsCast, JsValue};

const HB_EVERY: i32 = 20_000;
const BEACON_EVERY: i32 = 5_000;
const CALL_STALE: f64 = 13_000.0;
/// Ölü aramalar tetik beklemeden en geç 15 sn'de kaybolur.
const CALL_PRUNE_EVERY: i32 = 2_000;
/// "Katıl": bu sürede kimse yoksa yeni arama sessizce başlar.
const JOIN_WAIT: i32 = 12_000;
/// Daha eski aramalar için zil çalmaz (geç gelen / yeniden açan).
const RING_FRESH: f64 = 45_000.0;
const CALLRING_GAP: f64 = 30_000.0;
const INVITE_RETRY_MIN: f64 = 60_000.0;
const INVITE_RETRY_MAX: f64 = 30.0 * 60_000.0;
const INVITE_RETRY_CAP: i64 = 40;
const MAX_TEXT: usize = 4000;
const BATCH: usize = 30;
const SYNC_BYTES: usize = 40_000;
/// Bir eşitleme isteğine en çok bu kadar olay döner (eski sürümler de böyle).
const SYNC_LIMIT: usize = 2000;
const REKEY_T: &str = "ts-rekey-v1";
const GHOST_TTL: f64 = 30.0 * 86_400_000.0;

#[derive(Clone, Debug)]
pub struct Call {
    pub call_id: String,
    pub started_at: f64,
    pub started_by: String,
    pub ring: bool,
    pub participants: HashMap<String, f64>,
}

/// Benim katılımım. `token`: bekleyen işler aynı katılımı görüyor mu.
#[derive(Clone, Debug)]
struct MyCall {
    token: u32,
    call_id: String,
    started_at: f64,
    started_by: String,
    ring: bool,
    room: String,
    /// Oda açılıyor ya da anahtar yenilendiği için yeni odaya geçiliyor.
    moving: bool,
}

impl MyCall {
    fn as_call(&self) -> Call {
        Call { call_id: self.call_id.clone(), started_at: self.started_at, started_by: self.started_by.clone(), ring: self.ring, participants: HashMap::new() }
    }
}

/// Süren eşitleme turu: eksik kaldıkça pencere geriye doğru genişler.
#[derive(Clone, Default)]
struct SyncRound {
    from: String,
    their_n: f64,
    level: usize,
    /// Pencerenin başı ve bu isteğin başladığı yer (uzun geçmiş parça parça).
    base: f64,
    since: f64,
    received: usize,
    cursor: f64,
}

struct Rt {
    rec: Value,
    key: JsValue,
    topic: String,
    to_mine: String,
    call_room_id: String,
    last_ts: f64,
    count: u32,
    online: HashMap<String, f64>,
    call: Option<Call>,
    my_call: Option<MyCall>,
    seen_calls: HashSet<String>,
    seen_rings: IndexSet<String>,
    last_call_ring: f64,
    call_key: String,
    join_timer: i32,
    syncing: f64,
    sync: SyncRound,
    serving: HashSet<String>,
    inbox: VecDeque<(String, Value, JsValue)>,
    pumping: bool,
    removed_handled: bool,
    /// Hesabım aynı aramada başka bir cihazda: (callId, son işaret). Burada çalmaz.
    own_call: Option<(String, f64)>,
}

type RtRef = Rc<RefCell<Rt>>;

/// Üyelikten çıkış olayı, o sırada çevrimdışı olanlara sonradan ulaşsın diye
/// eski dönem anahtarıyla saklanır; hedef kişi o konuda görününce yayınlanır.
struct Ghost {
    id: String,
    gid: String,
    key: JsValue,
    epoch: i64,
    topic: String,
    ev: Value,
    targets: HashSet<String>,
    sent: HashSet<String>,
}

thread_local! {
    static GROUPS: RefCell<HashMap<String, RtRef>> = RefCell::new(HashMap::new());
    static BY_TOPIC: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static GHOSTS: RefCell<Vec<Ghost>> = const { RefCell::new(Vec::new()) };
    static STARTED: Cell<bool> = const { Cell::new(false) };
    static STARTING: Cell<bool> = const { Cell::new(false) };
    static TIMERS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    static CALL_BUSY: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static INVITES_IN_FLIGHT: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
    static LAST_EPOCH_ASK: Cell<f64> = const { Cell::new(0.0) };
    static NEXT_TOKEN: Cell<u32> = const { Cell::new(1) };
}

fn me() -> String {
    state::friend_id()
}

fn client() -> Option<Rc<Client>> {
    state::global_mqtt().filter(|c| c.connected())
}

fn started() -> bool {
    STARTED.with(|s| s.get())
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|n: &f64| n.is_finite()).unwrap_or(0.0)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

fn contains(v: &Value, x: &str) -> bool {
    v.as_array().is_some_and(|a| a.iter().any(|y| y == x))
}

fn epoch_of(rec: &Value) -> i64 {
    rec["epoch"].as_i64().unwrap_or(1)
}

fn emit(name: &str, detail: Value) {
    dom::dispatch_custom(dom::document().as_ref(), name, &js::to_js(&detail));
}

fn get(gid: &str) -> Option<RtRef> {
    GROUPS.with(|g| g.borrow().get(gid).cloned())
}

fn all() -> Vec<RtRef> {
    GROUPS.with(|g| g.borrow().values().cloned().collect())
}

fn gid_of(rt: &RtRef) -> String {
    s(&rt.borrow().rec, "gid").to_string()
}

pub fn exists(gid: &str) -> bool {
    get(gid).is_some()
}

fn members(rec: &Value) -> Vec<Value> {
    rec["members"].as_array().cloned().unwrap_or_default()
}

fn display_name_rec(rec: &Value, fid: &str) -> String {
    if fid == me() {
        let n = state::my_name();
        return if n.is_empty() { fid.into() } else { n };
    }
    state::with(|s| s.friends.get(fid).map(|f| f.name.clone()))
        .filter(|n| !n.is_empty())
        .or_else(|| member_at(rec, fid, None).and_then(|m| m["name"].as_str().map(str::to_string)).filter(|n| !n.is_empty()))
        .unwrap_or_else(|| fid.into())
}

fn title_rec(rec: &Value) -> String {
    if let Some(n) = rec["name"].as_str().filter(|n| !n.is_empty()) {
        return n.into();
    }
    let me = me();
    let others: Vec<String> = members(rec).iter().filter(|m| m["fid"] != me.as_str()).map(|m| display_name_rec(rec, s(m, "fid"))).collect();
    if others.is_empty() {
        t("groups.untitled")
    } else {
        others.join(", ")
    }
}

pub fn group_title(gid: &str) -> String {
    get(gid).map(|r| title_rec(&r.borrow().rec)).unwrap_or_default()
}

pub fn display_name(gid: &str, fid: &str) -> String {
    get(gid).map(|r| display_name_rec(&r.borrow().rec, fid)).unwrap_or_else(|| fid.into())
}

// ------------------------------------------------ hesap kimliği / çoklu anahtar

/// Benim dışımdaki tüm üyeler hesap anahtarlarını tanıyan sürümde mi? (kalp
/// atışında v:2)
fn all_v2(rec: &Value) -> bool {
    let me = me();
    members(rec).iter().all(|m| m["fid"] == me.as_str() || contains(&rec["v2"], s(m, "fid")))
}

fn mark_v2(rt: &RtRef, fid: &str) {
    {
        let mut x = rt.borrow_mut();
        if contains(&x.rec["v2"], fid) {
            return;
        }
        let mut v = strings(&x.rec["v2"]);
        v.push(fid.into());
        let skip = v.len().saturating_sub(MAX_MEMBERS * 2);
        x.rec["v2"] = json!(v[skip..]);
    }
    save_soon(rt);
}

/// Bu grupta hangi anahtarımla imzalarım? Hesap anahtarına geçtiysem ama eski
/// sürüm üye varsa (yalnızca eski cihaz anahtarımı tanır) ve o anahtar bu
/// cihazdaysa onunla; yoksa hesap anahtarıyla.
fn my_key_choice(rec: &Value) -> Option<String> {
    let mine = member(rec, &me())?;
    let ik = s(mine, "ik");
    if let Some(acct) = crypto::account_keys_sync().filter(|a| a["ik"] == ik) {
        if let Some(dev) = crypto::device_keys_sync() {
            if keys_of(mine).iter().any(|k| dev["ik"] == k.as_str()) && !all_v2(rec) {
                return dev["ik"].as_str().map(str::to_string);
            }
        }
        return acct["ik"].as_str().map(str::to_string);
    }
    crypto::holds(ik).then(|| ik.to_string())
}

async fn verify_any(keys: &[String], obj: &Value, sig: &str) -> bool {
    for k in keys {
        if !k.is_empty() && crypto::verify(k, obj, sig).await {
            return true;
        }
    }
    false
}

fn strip(v: &Value, k: &str) -> (Value, String) {
    let mut u = v.clone();
    let sig = u.as_object_mut().and_then(|o| o.remove(k)).and_then(|s| s.as_str().map(str::to_string)).unwrap_or_default();
    (u, sig)
}

/// Kişisel olay imzaları: `sig` (eski sürümler bunu, sig2 dahil tüm alanlar
/// üzerinde doğrular) + isteğe bağlı `sig2` (diğer anahtarımla).
async fn sign_personal(rec: &Value, mut payload: Value, for_old: bool) -> Option<Value> {
    let mine_keys = member(rec, &me()).map(keys_of).unwrap_or_default();
    let ik = |v: Option<Value>| v.and_then(|k| k["ik"].as_str().map(str::to_string));
    let (acct, dev) = (ik(crypto::account_keys_sync()), ik(crypto::device_keys_sync()));
    let primary = match &dev {
        Some(d) if for_old && mine_keys.contains(d) => d.clone(),
        _ => my_key_choice(rec).unwrap_or_default(),
    };
    let other = [acct, dev].into_iter().flatten().find(|k| *k != primary && mine_keys.contains(k) && crypto::holds(k));
    if let Some(other) = other.filter(|_| !for_old) {
        payload["sig2"] = json!(crypto::sign_as(&payload, &other).await?);
    }
    payload["sig"] = json!(crypto::sign_as(&payload, &primary).await?);
    Some(payload)
}

async fn verify_personal(data: &Value, keys: &[String]) -> bool {
    let (with_sig2, sig) = strip(data, "sig");
    if verify_any(keys, &with_sig2, &sig).await {
        return true;
    }
    let (base, sig2) = strip(&with_sig2, "sig2");
    !sig2.is_empty() && verify_any(keys, &base, &sig2).await
}

/// Davet/anahtar yükü için üye listesi. Eski sürüm alıcıya göç etmiş üyeler
/// göç ÖNCESİ anahtarlarıyla gider: o sürüm yalnızca onları doğrulayabilir.
fn wire_members(rec: &Value, for_old: bool) -> Value {
    Value::Array(
        members(rec)
            .iter()
            .map(|m| {
                let mut o = json!({ "fid": m["fid"], "name": m["name"], "ik": m["ik"], "ek": m["ek"], "joinedAt": m["joinedAt"] });
                let prev = &m["old"][0];
                if for_old && s(prev, "ik").len() > 1 && crypto::valid_key(s(prev, "ik")) && crypto::valid_key(s(prev, "ek")) {
                    o["ik"] = prev["ik"].clone();
                    o["ek"] = prev["ek"].clone();
                    return o;
                }
                let old = rules::clean_old(&m["old"]);
                if !old.is_empty() {
                    o["old"] = Value::Array(old);
                }
                o
            })
            .collect(),
    )
}

fn peer_is_old(fid: &str) -> bool {
    !crypto::peer_keys(fid).is_some_and(|p| p["acct"].as_bool().unwrap_or(false) || p["acct"] == 1)
}

// ------------------------------------------------------- anahtar göçü (member.rekey)
// Eski cihaz anahtarıyla imzalı "yeni anahtarlarım bunlar" kaydı. Olay
// günlüğüne YAZILMAZ (eski sürümlerde sayaç uyuşmazlığı olmasın): rec.rekeys'te
// tutulur; /ev'de {k:'rk'}, kalp atışında ve eşitleme yanıtında taşınır.

fn rekey_statement(gid: &str, b: &Value) -> Value {
    json!({ "t": REKEY_T, "gid": gid, "fid": b["fid"], "ik": b["ik"], "ek": b["ek"], "prev": b["prev"] })
}

async fn make_rekey(rt: &RtRef) -> Option<Value> {
    let acct = crypto::account_keys_sync()?;
    let rec = rt.borrow().rec.clone();
    let prev = s(member(&rec, &me())?, "ik").to_string();
    if acct["ik"] == prev.as_str() || !crypto::holds(&prev) {
        return None;
    }
    let gid = s(&rec, "gid");
    let mut body = json!({ "fid": me(), "ik": acct["ik"], "ek": acct["ek"], "prev": prev });
    body["nsig"] = json!(crypto::sign_as(&rekey_statement(gid, &body), s(&acct, "ik")).await?);
    let mut ev = json!({ "id": util::uuid(), "gid": gid, "author": me(), "type": "member.rekey", "body": body, "ts": dom::now() as i64 });
    ev["sig"] = json!(crypto::sign_as(&ev, &prev).await?);
    Some(ev)
}

async fn apply_rekey(rt: &RtRef, r: &Value) -> bool {
    let b = &r["body"];
    let author = s(r, "author").to_string();
    let gid = gid_of(rt);
    if !valid_shape(r) || r["type"] != "member.rekey" || r["gid"] != gid.as_str() || b["fid"] != author.as_str() {
        return false;
    }
    let (ik, ek, prev, nsig) = (s(b, "ik"), s(b, "ek"), s(b, "prev"), s(b, "nsig"));
    if ![ik, ek, prev].iter().all(|k| crypto::valid_key(k)) || nsig.is_empty() || ik == prev {
        return false;
    }
    let current = |rec: &Value| member_at(rec, &author, None).map(|m| s(m, "ik").to_string());
    if current(&rt.borrow().rec).as_deref() != Some(prev) {
        return false;
    }
    let (ev, sig) = strip(r, "sig");
    if !crypto::verify(prev, &ev, &sig).await || !crypto::verify(ik, &rekey_statement(&gid, b), nsig).await {
        return false;
    }
    {
        let mut x = rt.borrow_mut();
        // Beklerken aynı kayıt başka yoldan uygulanmış olabilir.
        if current(&x.rec).as_deref() != Some(prev) {
            return false;
        }
        let list = if member(&x.rec, &author).is_some() { "members" } else { "former" };
        if let Some(m) = x.rec[list].as_array_mut().and_then(|l| l.iter_mut().find(|m| m["fid"] == author.as_str())) {
            let mut old = vec![json!({ "ik": m["ik"], "ek": m["ek"] })];
            for o in m["old"].as_array().into_iter().flatten() {
                if o["ik"] != ik && !old.iter().any(|x| x["ik"] == o["ik"]) {
                    old.push(o.clone());
                }
            }
            old.truncate(MAX_OLD);
            m["old"] = Value::Array(old);
            m["ik"] = json!(ik);
            m["ek"] = json!(ek);
        }
        let mut rekeys: Vec<Value> = x.rec["rekeys"].as_array().into_iter().flatten().filter(|k| k["id"] != r["id"]).cloned().collect();
        rekeys.push(r.clone());
        let skip = rekeys.len().saturating_sub(50);
        x.rec["rekeys"] = Value::Array(rekeys.split_off(skip));
    }
    save_rec(rt).await;
    if author != me() {
        crypto::note_peer_migration(&author, prev, &json!({ "ik": ik, "ek": ek }));
    }
    emit("ts:group", json!({ "gid": gid, "rekey": author }));
    true
}

async fn apply_rekeys(rt: &RtRef, list: &Value) {
    let mut sorted: Vec<Value> = list.as_array().into_iter().flatten().filter(|r| valid_shape(r)).take(60).cloned().collect();
    sorted.sort_by(|a, b| num(&a["ts"]).total_cmp(&num(&b["ts"])));
    for r in sorted {
        apply_rekey(rt, &r).await;
    }
}

fn recent_rekeys(rec: &Value) -> Option<Value> {
    let l = rec["rekeys"].as_array().filter(|l| !l.is_empty())?;
    Some(Value::Array(l[l.len().saturating_sub(20)..].to_vec()))
}

fn my_last_rekey(rec: &Value) -> Option<Value> {
    let me = me();
    rec["rekeys"].as_array()?.iter().rev().find(|r| r["author"] == me.as_str()).cloned()
}

/// Bu cihazda hesap kimliği varken grupta hâlâ eski cihaz anahtarımla
/// kayıtlıysam göç kaydını yayınlar.
pub async fn migrate_groups() {
    if crypto::account_keys_sync().is_none() {
        return;
    }
    for rt in all() {
        let Some(r) = make_rekey(&rt).await else { continue };
        if apply_rekey(&rt, &r).await {
            let topic = topics(&rt.borrow()).ev;
            publish(&rt, &topic, &json!({ "k": "rk", "r": r }), true).await;
        }
    }
}

// ----------------------------------------------------------------- aktivasyon

fn derive_topic(key: &str, gid: &str, epoch: i64) -> String {
    crypto::hmac_hex(key, &format!("topic:v1|{gid}|{epoch}"))[..24].to_string()
}

/// Anahtarı/dönemi değişen grubu yeniden bağlar. Nesne yerinde güncellenir:
/// bekleyen işler hep aynı grubu görür.
async fn rebind(rt: &RtRef) -> Result<(), JsValue> {
    unsubscribe(&rt.borrow());
    loop {
        let (gid, k, epoch) = {
            let r = rt.borrow();
            (s(&r.rec, "gid").to_string(), s(&r.rec, "key").to_string(), epoch_of(&r.rec))
        };
        let key = crypto::aes_key(&k).await?;
        if !get(&gid).is_some_and(|g| Rc::ptr_eq(&g, rt)) {
            return Ok(()); // bu arada gruptan çıkıldı
        }
        let mut r = rt.borrow_mut();
        if r.rec["key"] != k.as_str() || epoch_of(&r.rec) != epoch {
            continue; // beklerken daha yeni bir anahtar geldi
        }
        let topic = derive_topic(&k, &gid, epoch);
        BY_TOPIC.with(|b| {
            let mut b = b.borrow_mut();
            b.remove(&r.topic);
            b.insert(topic.clone(), gid.clone());
        });
        r.key = key;
        r.topic = topic;
        r.to_mine = crypto::hmac_hex(&k, &format!("to|{}", me()))[..16].to_string();
        r.call_room_id = call_room_of(&r.rec).0;
        r.syncing = 0.0;
        r.removed_handled = false;
        break;
    }
    subscribe(rt);
    Ok(())
}

async fn activate(rec: Value) -> Result<RtRef, JsValue> {
    let gid = s(&rec, "gid").to_string();
    let (k, epoch) = (s(&rec, "key").to_string(), epoch_of(&rec));
    let key = crypto::aes_key(&k).await?;
    if let Some(rt) = get(&gid) {
        {
            let mut r = rt.borrow_mut();
            r.rec = rec;
            r.sync = SyncRound::default();
        }
        rebind(&rt).await?;
        return Ok(rt);
    }
    let topic = derive_topic(&k, &gid, epoch);
    let to_mine = crypto::hmac_hex(&k, &format!("to|{}", me()))[..16].to_string();
    let call_room_id = call_room_of(&rec).0;
    let rt = Rc::new(RefCell::new(Rt {
        rec,
        key,
        topic: topic.clone(),
        to_mine,
        call_room_id,
        last_ts: 0.0,
        count: 0,
        online: HashMap::new(),
        call: None,
        my_call: None,
        seen_calls: HashSet::new(),
        seen_rings: IndexSet::new(),
        last_call_ring: 0.0,
        call_key: String::new(),
        join_timer: 0,
        syncing: 0.0,
        sync: SyncRound::default(),
        serving: HashSet::new(),
        inbox: VecDeque::new(),
        pumping: false,
        removed_handled: false,
        own_call: None,
    }));
    GROUPS.with(|g| g.borrow_mut().insert(gid.clone(), rt.clone()));
    BY_TOPIC.with(|b| b.borrow_mut().insert(topic, gid.clone()));
    let newest = store::events_of(&gid, f64::NEG_INFINITY, 1, true).await;
    let count = store::count_of(&gid).await;
    {
        let mut r = rt.borrow_mut();
        r.last_ts = r.last_ts.max(newest.first().and_then(|e| e["ts"].as_f64()).unwrap_or(0.0));
        r.count = r.count.max(count);
    }
    subscribe(&rt);
    Ok(rt)
}

/// Grubu bellekten ve depodan kaldırır (çıkarıldım ya da ayrıldım).
async fn forget_group(rt: &RtRef) {
    let gid = gid_of(rt);
    unsubscribe(&rt.borrow());
    let (topic, timer) = {
        let r = rt.borrow();
        (r.topic.clone(), r.join_timer)
    };
    dom::clear_timeout(timer);
    BY_TOPIC.with(|b| b.borrow_mut().remove(&topic));
    GROUPS.with(|g| g.borrow_mut().remove(&gid));
    let _ = store::delete_space(&gid).await;
}

struct Topics {
    ev: String,
    eph: String,
    to: String,
}

fn topics(rt: &Rt) -> Topics {
    Topics { ev: format!("teamsync/s/{}/ev", rt.topic), eph: format!("teamsync/s/{}/eph", rt.topic), to: format!("teamsync/s/{}/to/{}", rt.topic, rt.to_mine) }
}

fn subscribe(rt: &RtRef) {
    let Some(c) = client() else { return };
    let t = topics(&rt.borrow());
    c.subscribe(&t.ev, 1);
    c.subscribe(&t.eph, 0);
    c.subscribe(&t.to, 1);
    let r2 = rt.clone();
    dom::set_timeout((400.0 + js_sys::Math::random() * 600.0) as i32, move || {
        dom::spawn(async move {
            send_eph(&r2, json!({ "k": "probe" })).await;
        })
    });
}

fn unsubscribe(rt: &Rt) {
    let Some(c) = client() else { return };
    let t = topics(rt);
    for x in [t.ev, t.eph, t.to] {
        c.unsubscribe(&x);
    }
}

async fn save_rec(rt: &RtRef) {
    let (rec, here) = {
        let r = rt.borrow();
        (r.rec.clone(), get(s(&r.rec, "gid")).is_some_and(|g| Rc::ptr_eq(&g, rt)))
    };
    // Kaldırılmış grubu geç kalan bir kayıt geri getirmesin.
    if here {
        let _ = store::put_space(&rec).await;
    }
}

fn save_soon(rt: &RtRef) {
    let r2 = rt.clone();
    dom::spawn(async move { save_rec(&r2).await });
}

async fn seal(key: &JsValue, epoch: i64, inner: &Value) -> Option<String> {
    let (iv, ct) = crypto::encrypt(key, &inner.to_string()).await.ok()?;
    Some(json!({ "v": 1, "e": epoch, "iv": iv, "ct": ct }).to_string())
}

async fn open_env(key: &JsValue, env: &Value) -> Option<Value> {
    let text = crypto::decrypt(key, s(env, "iv"), s(env, "ct")).await.ok()?;
    serde_json::from_str::<Value>(&text).ok().filter(Value::is_object)
}

async fn publish(rt: &RtRef, topic: &str, inner: &Value, qos1: bool) -> bool {
    let (key, epoch) = {
        let r = rt.borrow();
        (r.key.clone(), epoch_of(&r.rec))
    };
    publish_sealed(&key, epoch, topic, inner, qos1).await
}

async fn publish_sealed(key: &JsValue, epoch: i64, topic: &str, inner: &Value, qos1: bool) -> bool {
    if client().is_none() {
        return false;
    }
    let Some(body) = seal(key, epoch, inner).await else { return false };
    let Some(c) = client().filter(|_| body.len() <= 60_000) else { return false };
    c.publish(topic, &body, if qos1 { PubOpts::QOS1 } else { PubOpts::default() });
    true
}

async fn send_eph(rt: &RtRef, mut inner: Value) -> bool {
    inner["fid"] = json!(me());
    let topic = topics(&rt.borrow()).eph;
    publish(rt, &topic, &inner, false).await
}

fn send_eph_soon(rt: &RtRef, inner: Value) {
    let r2 = rt.clone();
    dom::spawn(async move {
        send_eph(&r2, inner).await;
    });
}

// -------------------------------------------------------------------- olaylar

async fn make_event(rt: &RtRef, ty: &str, body: Value) -> Option<Value> {
    let (gid, ik) = {
        let r = rt.borrow();
        (s(&r.rec, "gid").to_string(), my_key_choice(&r.rec).unwrap_or_default())
    };
    let mut ev = json!({ "id": util::uuid(), "gid": gid, "author": me(), "type": ty, "body": body, "ts": dom::now() as i64 });
    ev["sig"] = json!(crypto::sign_as(&ev, &ik).await?);
    Some(ev)
}

pub async fn publish_event(gid: &str, ty: &str, body: Value) -> Option<Value> {
    let rt = get(gid)?;
    let rec = make_event(&rt, ty, body).await?;
    ingest(&rt, vec![rec.clone()], "local").await;
    let topic = topics(&rt.borrow()).ev;
    publish(&rt, &topic, &json!({ "k": "ev", "ev": rec }), true).await;
    Some(rec)
}

fn valid_shape(r: &Value) -> bool {
    r["id"].as_str().is_some_and(|i| i.len() <= 64)
        && r["gid"].is_string()
        && r["author"].as_str().is_some_and(valid_fid)
        && r["type"].as_str().is_some_and(|t| t.len() <= 32)
        && r["ts"].as_f64().is_some_and(f64::is_finite)
        && r["sig"].is_string()
        && r["body"].is_object()
}

fn check_permission(rec: &Value, r: &Value) -> bool {
    let b = &r["body"];
    match s(r, "type") {
        "msg" => b["text"].as_str().is_some_and(|t| !t.is_empty() && t.encode_utf16().count() <= MAX_TEXT),
        "react" => b["target"].is_string() && b["e"].as_str().is_some_and(|e| e.encode_utf16().count() <= 16),
        "msg.del" => b["target"].is_string(),
        "rename" => b["name"].is_string(),
        "member.add" => b["fid"].as_str().is_some_and(valid_fid) && b["ik"].as_str().is_some_and(crypto::valid_key) && b["ek"].as_str().is_some_and(crypto::valid_key),
        "member.remove" => r["author"] == rec["owner"] && b["fid"].as_str().is_some_and(valid_fid),
        "member.leave" => r["author"] == b["fid"],
        "call.start" => b["callId"].is_string(),
        _ => false,
    }
}

fn apply_effects(rt: &RtRef, r: &Value, source: &str) {
    let (rotate, gid, epoch) = {
        let mut x = rt.borrow_mut();
        let rotate = rules::apply_event(&mut x.rec, r, &me(), source != "sync");
        (rotate, s(&x.rec, "gid").to_string(), epoch_of(&x.rec))
    };
    // Aynı hesap iki bilgisayarda açıksa ikisi de buraya gelir: biri yenileyip
    // dağıttıysa dönem ilerlemiştir, diğeri dokunmaz (bkz. rotate_key).
    let wait = match rotate {
        Rotate::No => return,
        Rotate::Now => 2500.0 + js_sys::Math::random() * 1500.0,
        // Çıkaran bilgisayar anahtarı kendisi yeniler; kapanırsa bu yedek.
        Rotate::Fallback if source == "local" => return,
        Rotate::Fallback => 8000.0,
    };
    dom::set_timeout(wait as i32, move || dom::spawn(async move { rotate_key(&gid, Some(epoch)).await }));
}

async fn ingest(rt: &RtRef, records: Vec<Value>, source: &str) -> Vec<Value> {
    let gid = gid_of(rt);
    let now = dom::now();
    let mut list: Vec<Value> = records.into_iter().filter(valid_shape).filter(|r| r["gid"] == gid.as_str() && num(&r["ts"]) <= now + SKEW).collect();
    list.sort_by(|a, b| num(&a["ts"]).total_cmp(&num(&b["ts"])).then_with(|| a["id"].as_str().cmp(&b["id"].as_str())));
    let mut accepted = Vec::new();
    for r in list {
        if store::has_event(s(&r, "id")).await {
            continue;
        }
        // Üyenin güncel ya da göçle geride kalmış anahtarlarından biri.
        let keys = member_at(&rt.borrow().rec, s(&r, "author"), r["ts"].as_f64()).map(keys_of).unwrap_or_default();
        if keys.is_empty() {
            continue;
        }
        if source != "local" {
            let (unsigned, sig) = strip(&r, "sig");
            if !verify_any(&keys, &unsigned, &sig).await {
                continue;
            }
        }
        if !check_permission(&rt.borrow().rec, &r) {
            continue;
        }
        apply_effects(rt, &r, source);
        accepted.push(r);
    }
    if accepted.is_empty() {
        return Vec::new();
    }
    let added = store::add_events(accepted).await;
    if added.is_empty() {
        return Vec::new();
    }
    {
        let mut x = rt.borrow_mut();
        for r in &added {
            x.last_ts = x.last_ts.max(num(&r["ts"]));
            x.count += 1;
        }
    }
    let my = me();
    let incoming: Vec<&Value> = added.iter().filter(|r| r["type"] == "msg" && r["author"] != my.as_str()).collect();
    if let Some(last) = incoming.last() {
        if !crate::space::group_view::is_viewing(&gid) {
            let rec_title = title_rec(&rt.borrow().rec);
            {
                let mut x = rt.borrow_mut();
                let unread = x.rec["unread"].as_u64().unwrap_or(0) + incoming.len() as u64;
                x.rec["unread"] = json!(unread);
            }
            if source != "sync" && !crate::shell::status::is_dnd() {
                let name = display_name_rec(&rt.borrow().rec, s(last, "author"));
                let text: String = last["body"]["text"].as_str().unwrap_or("").chars().take(80).collect();
                toast::info(&format!("{name} → {rec_title}: {text}"));
            }
        }
        for r in &incoming {
            crate::shell::typing::remote_stopped(&format!("grp:{gid}"), s(r, "author"));
        }
    }
    save_rec(rt).await;
    let (g2, r2) = (gid.clone(), rt.clone());
    dom::spawn(async move {
        let k = store::prune(&g2, store::MAX_EVENTS_PER_SPACE).await;
        if k > 0 {
            let mut x = r2.borrow_mut();
            x.count = x.count.saturating_sub(k);
        }
    });
    let removed = {
        let mut x = rt.borrow_mut();
        x.rec["removed"].as_bool().unwrap_or(false) && !std::mem::replace(&mut x.removed_handled, true)
    };
    if removed {
        // Kurucu beni çıkardı: grubu bu bilgisayardan kaldır.
        if rt.borrow().my_call.is_some() {
            leave_call(&gid);
        }
        let title = title_rec(&rt.borrow().rec);
        forget_group(rt).await;
        toast::warn(&tv("groups.removedToast", &[("group", &title)]));
        emit("ts:group", json!({ "gid": gid, "removed": true }));
        return added;
    }
    emit("ts:group", json!({ "gid": gid, "added": added }));
    added
}

// ---------------------------------------------------------------- gelen MQTT

pub fn on_mqtt(topic: &str, payload: &mqtt::Payload) {
    let parts: Vec<&str> = topic.split('/').collect();
    if parts.len() < 4 {
        return;
    }
    let Some(env) = mqtt::payload_json(payload).filter(|e| e["v"] == 1) else { return };
    let Some(rt) = BY_TOPIC.with(|b| b.borrow().get(parts[2]).cloned()).and_then(|gid| get(&gid)) else {
        if parts[3] == "eph" {
            ghost_message(parts[2], env);
        }
        return;
    };
    let (key, epoch) = {
        let r = rt.borrow();
        (r.key.clone(), epoch_of(&r.rec))
    };
    if env["e"].as_i64() != Some(epoch) {
        return;
    }
    if parts[3] == "eph" {
        dom::spawn(async move {
            if let Some(inner) = open_env(&key, &env).await {
                on_ephemeral(&rt, &inner);
            }
        });
        return;
    }
    // Olaylar geldiği sırayla işlenir: bir partide eklenen üyenin sonraki
    // partideki olayları reddedilmesin.
    let idle = {
        let mut x = rt.borrow_mut();
        x.inbox.push_back((parts[3].to_string(), env, key));
        !std::mem::replace(&mut x.pumping, true)
    };
    if idle {
        dom::spawn(async move {
            loop {
                let next = {
                    let mut x = rt.borrow_mut();
                    let n = x.inbox.pop_front();
                    if n.is_none() {
                        x.pumping = false;
                    }
                    n
                };
                let Some((kind, env, key)) = next else { break };
                if let Some(inner) = open_env(&key, &env).await {
                    on_record(&rt, &kind, &inner).await;
                }
            }
        });
    }
}

async fn on_record(rt: &RtRef, kind: &str, inner: &Value) {
    match (kind, s(inner, "k")) {
        ("ev", "rk") => {
            apply_rekey(rt, &inner["r"]).await;
        }
        ("ev", "ev") => {
            // Güncel anahtarla imzalı olay yayınlayan davetli grubu almış demektir.
            if !ingest(rt, vec![inner["ev"].clone()], "live").await.is_empty() {
                confirm_member(rt, s(&inner["ev"], "author"));
            }
        }
        ("to", "sres") => {
            let Some(evs) = inner["events"].as_array() else { return };
            // Önce anahtar göçleri: aynı partideki yeni anahtarla imzalı olaylar doğrulansın.
            if inner["rk"].is_array() {
                apply_rekeys(rt, &inner["rk"]).await;
            }
            let evs: Vec<Value> = evs.iter().take(BATCH * 2).cloned().collect();
            {
                let mut x = rt.borrow_mut();
                x.sync.received += evs.len();
                x.sync.cursor = evs.iter().map(|e| num(&e["ts"])).fold(x.sync.cursor, f64::max);
                if x.syncing > 0.0 {
                    x.syncing = dom::now();
                }
            }
            ingest(rt, evs, "sync").await;
            if inner["done"].as_bool().unwrap_or(false) {
                rt.borrow_mut().syncing = 0.0;
                continue_sync(rt);
            }
        }
        _ => {}
    }
}

/// Kendi hesabımın öbür cihazından gelen arama işareti.
fn note_own_call(rt: &RtRef, m: &Value) {
    match s(m, "k") {
        "call" if rt.borrow().my_call.is_none() => {
            let Some(id) = m["callId"].as_str().filter(|c| c.len() <= 64) else { return };
            rt.borrow_mut().own_call = Some((id.to_string(), dom::now()));
            crate::space::group_view::dismiss_ring(&gid_of(rt));
        }
        "callleave" => rt.borrow_mut().own_call = None,
        _ => {}
    }
}

fn own_live(own: &Option<(String, f64)>, call_id: &str) -> bool {
    own.as_ref().is_some_and(|(id, at)| id == call_id && dom::now() - at < CALL_STALE)
}

fn on_ephemeral(rt: &RtRef, m: &Value) {
    let Some(fid) = m["fid"].as_str().filter(|f| valid_fid(f)).map(str::to_string) else { return };
    if fid == me() {
        note_own_call(rt, m);
        return;
    }
    if member_at(&rt.borrow().rec, &fid, None).is_none() {
        return;
    }
    rt.borrow_mut().online.insert(fid.clone(), dom::now());
    // Zarf güncel dönem anahtarıyla açıldı: gönderen grubu almış demektir.
    confirm_member(rt, &fid);
    let gid = gid_of(rt);
    match s(m, "k") {
        "probe" => {
            let r2 = rt.clone();
            dom::set_timeout((100.0 + js_sys::Math::random() * 900.0) as i32, move || dom::spawn(async move { send_heartbeat(&r2).await }));
        }
        "hb" => {
            if m["v"] == 2 {
                mark_v2(rt, &fid);
            }
            if m["rk"]["author"] == fid.as_str() {
                let (r2, rk) = (rt.clone(), m["rk"].clone());
                dom::spawn(async move {
                    apply_rekey(&r2, &rk).await;
                });
            }
            let pending_changed = {
                let mut x = rt.borrow_mut();
                let hit = m["epoch"].as_i64() == Some(epoch_of(&x.rec)) && contains(&x.rec["pendingKeys"], &fid);
                if hit {
                    let left: Vec<String> = strings(&x.rec["pendingKeys"]).into_iter().filter(|p| *p != fid).collect();
                    x.rec["pendingKeys"] = json!(left);
                }
                hit
            };
            if pending_changed {
                save_soon(rt);
            }
            compare_counts(rt, &fid, num(&m["last"]), num(&m["n"]));
            emit("ts:group-presence", json!({ "gid": gid }));
        }
        "sreq" if m["to"] == me().as_str() => {
            let (r2, since) = (rt.clone(), num(&m["since"]));
            dom::spawn(async move { serve_sync(&r2, &fid, since).await });
        }
        "typing" => {
            let name = display_name_rec(&rt.borrow().rec, &fid);
            crate::shell::typing::remote_typing(&format!("grp:{gid}"), &fid, &name, s(m, "tv"));
        }
        "call" => on_call_beacon(rt, &fid, m),
        "callleave" => {
            let changed = {
                let mut x = rt.borrow_mut();
                match x.call.as_mut().filter(|c| m["callId"] == c.call_id.as_str()) {
                    Some(c) => {
                        c.participants.remove(&fid);
                        true
                    }
                    None => false,
                }
            };
            if changed {
                refresh_call(rt);
            }
        }
        "callring" => on_call_ring(rt, &fid, m),
        _ => {}
    }
}

// ----------------------------------------------------------- davet teslim onayı
// Çevrimdışı arkadaşa gönderilen davet hiç ulaşmayabilir (temiz oturum, aracı
// saklamaz). Davetli, gruptan imzalı olay ya da /eph mesajı gelene kadar
// rec.unconfirmed içinde tutulur ve yeniden gönderilir.

fn mark_unconfirmed(rt: &RtRef, fid: &str) {
    let mut x = rt.borrow_mut();
    let mut list = strings(&x.rec["unconfirmed"]);
    if !list.iter().any(|f| f == fid) {
        list.push(fid.into());
        x.rec["unconfirmed"] = json!(list);
    }
    if !x.rec["inviteTries"].is_object() {
        x.rec["inviteTries"] = json!({});
    }
    let n = x.rec["inviteTries"][fid]["n"].as_i64().unwrap_or(0) + 1;
    x.rec["inviteTries"][fid] = json!({ "n": n, "at": dom::now() });
}

fn drop_unconfirmed(rt: &RtRef, fid: &str) -> bool {
    let mut x = rt.borrow_mut();
    if !contains(&x.rec["unconfirmed"], fid) {
        return false;
    }
    let left: Vec<String> = strings(&x.rec["unconfirmed"]).into_iter().filter(|f| f != fid).collect();
    x.rec["unconfirmed"] = json!(left);
    if let Some(t) = x.rec["inviteTries"].as_object_mut() {
        t.remove(fid);
    }
    true
}

fn confirm_member(rt: &RtRef, fid: &str) {
    if valid_fid(fid) && drop_unconfirmed(rt, fid) {
        save_soon(rt);
        emit("ts:group-presence", json!({ "gid": gid_of(rt) }));
    }
}

/// Arkadaş çevrimiçiyken, artan aralıkla (1 dk → 30 dk), en çok 40 kez.
async fn resend_invites(rt: &RtRef, only: Option<&str>, came_online: bool) {
    let list = strings(&rt.borrow().rec["unconfirmed"]);
    let mut changed = false;
    for fid in list.into_iter().filter(|f| only.is_none_or(|o| o == f)) {
        let (keys, tries, at) = {
            let x = rt.borrow();
            let t = &x.rec["inviteTries"][&fid];
            (member(&x.rec, &fid).filter(|m| !s(m, "ek").is_empty()).map(|m| json!({ "ik": m["ik"], "ek": m["ek"] })), t["n"].as_i64().unwrap_or(0), num(&t["at"]))
        };
        let Some(keys) = keys else {
            changed |= drop_unconfirmed(rt, &fid);
            continue;
        };
        if !state::with(|s| s.friends.get(&fid).is_some_and(|f| f.online)) || tries >= INVITE_RETRY_CAP {
            continue;
        }
        let gap = (INVITE_RETRY_MIN * 2f64.powi((tries - 1).clamp(0, 10) as i32)).min(INVITE_RETRY_MAX);
        // Arkadaş yeni çevrimiçi olduysa aralık 20 sn'ye iner.
        if dom::now() - at < if came_online { 20_000.0 } else { gap } {
            continue;
        }
        if send_invite(rt, &fid, &keys).await {
            mark_unconfirmed(rt, &fid);
            changed = true;
        }
        dom::sleep(40).await;
    }
    if changed {
        save_rec(rt).await;
    }
}

// ------------------------------------------------------------------ eşitleme

async fn send_heartbeat(rt: &RtRef) {
    // v:2 → hesap anahtarlarını tanır; rk → kendi son anahtar göçüm.
    let hb = {
        let r = rt.borrow();
        let mut hb = json!({ "k": "hb", "epoch": r.rec["epoch"], "last": r.last_ts, "n": r.count, "v": 2 });
        if let Some(rk) = my_last_rekey(&r.rec) {
            hb["rk"] = rk;
        }
        hb
    };
    send_eph(rt, hb).await;
}

fn heartbeat_in(rt: &RtRef, ms: f64) {
    let r2 = rt.clone();
    dom::set_timeout(ms as i32, move || dom::spawn(async move { send_heartbeat(&r2).await }));
}

/// Kalp atışındaki son olay zamanı ve sayısı bendekiyle karşılaştırılır.
fn compare_counts(rt: &RtRef, fid: &str, their_last: f64, their_n: f64) {
    let (since, level) = {
        let mut x = rt.borrow_mut();
        let diff = (their_n - x.count as f64).max(0.0);
        let mut known = num(&x.rec["syncGap"][fid]);
        if diff < known {
            known = diff;
            x.rec["syncGap"][fid] = json!(diff);
        }
        let gap = diff > known;
        if !(their_last > x.last_ts + 1000.0 || gap && their_last >= x.last_ts) {
            return;
        }
        if gap {
            let level = if x.sync.from == fid { x.sync.level } else { 0 };
            (rules::sync_since(x.last_ts, level), level)
        } else {
            ((x.last_ts - 120_000.0).max(0.0), 0)
        }
    };
    request_sync(rt, SyncRound { from: fid.into(), their_n, level, base: since, since, ..Default::default() });
}

fn request_sync(rt: &RtRef, round: SyncRound) {
    let now = dom::now();
    let (to, since) = (round.from.clone(), round.since);
    {
        let mut x = rt.borrow_mut();
        if x.syncing > 0.0 && now - x.syncing < 10_000.0 {
            return;
        }
        x.syncing = now;
        x.sync = round;
    }
    send_eph_soon(rt, json!({ "k": "sreq", "to": to, "since": since }));
}

/// Tur bitti ama hâlâ eksik varsa: sınıra takıldıysa kaldığı yerden, değilse
/// daha geniş pencereyle sürer (yetişmeden mesaj yazan eskileri kaybetmesin).
/// Tüm geçmişe bakıldığı hâlde kapanmayan fark (ör. ben katılmadan ayrılmış
/// üyelerin mesajları) not edilir; yalnızca büyürse yeniden sorulur.
fn continue_sync(rt: &RtRef) {
    let mut settled = false;
    let next = {
        let mut x = rt.borrow_mut();
        let r = x.sync.clone();
        let missing = r.their_n - x.count as f64;
        if r.from.is_empty() || missing <= num(&x.rec["syncGap"][&r.from]).max(0.0) {
            x.sync.level = 0;
            None
        } else if r.received + BATCH > SYNC_LIMIT && r.cursor > r.since {
            Some(SyncRound { since: r.cursor, received: 0, cursor: 0.0, ..r })
        } else if r.base > 0.0 && r.level + 1 < rules::SYNC_LEVELS {
            let since = rules::sync_since(x.last_ts, r.level + 1).min(r.base);
            Some(SyncRound { level: r.level + 1, base: since, since, received: 0, cursor: 0.0, ..r })
        } else {
            if !x.rec["syncGap"].is_object() {
                x.rec["syncGap"] = json!({});
            }
            x.rec["syncGap"][&r.from] = json!(missing);
            x.sync.level = 0;
            settled = true;
            None
        }
    };
    if settled {
        save_soon(rt);
    }
    if let Some(round) = next {
        let r2 = rt.clone();
        dom::set_timeout(400, move || request_sync(&r2, round));
    }
}

async fn serve_sync(rt: &RtRef, to: &str, since: f64) {
    {
        let mut x = rt.borrow_mut();
        if member_at(&x.rec, to, None).is_none() || !x.serving.insert(to.to_string()) {
            return;
        }
    }
    serve_events(rt, to, since).await;
    rt.borrow_mut().serving.remove(to);
}

async fn serve_events(rt: &RtRef, to: &str, since: f64) {
    let (gid, topic, to_topic, rk) = {
        let r = rt.borrow();
        let to_topic = format!("teamsync/s/{}/to/{}", r.topic, &crypto::hmac_hex(s(&r.rec, "key"), &format!("to|{to}"))[..16]);
        (s(&r.rec, "gid").to_string(), r.topic.clone(), to_topic, recent_rekeys(&r.rec))
    };
    let events = store::events_of(&gid, since, SYNC_LIMIT, false).await;
    if events.is_empty() || rk.is_some() {
        let mut m = json!({ "k": "sres", "events": [], "done": events.is_empty() });
        if let Some(rk) = rk {
            m["rk"] = rk;
        }
        publish(rt, &to_topic, &m, true).await;
    }
    let mut i = 0;
    while i < events.len() {
        let mut n = BATCH.min(events.len() - i);
        // Boyut BAYT olarak ölçülür (Latin olmayan metin harf başına 2-4 bayt);
        // yine de sığmayan parça bölünür, tek başına sığmayan olay atlanır.
        let mut slice = Value::Array(events[i..i + n].to_vec());
        while n > 1 && slice.to_string().len() > SYNC_BYTES {
            n = n.div_ceil(2);
            slice = Value::Array(events[i..i + n].to_vec());
        }
        let mut sent = publish(rt, &to_topic, &json!({ "k": "sres", "events": slice, "done": i + n >= events.len() }), true).await;
        if !sent {
            // Bağlantı koptu ya da anahtar yenilendi: isteyen yeniden sorar.
            if client().is_none() || rt.borrow().topic != topic {
                return;
            }
            n = 1;
            sent = publish(rt, &to_topic, &json!({ "k": "sres", "events": [events[i]], "done": i + 1 >= events.len() }), true).await;
            if !sent && i + 1 >= events.len() {
                publish(rt, &to_topic, &json!({ "k": "sres", "events": [], "done": true }), true).await;
            }
        }
        i += n;
        dom::sleep(70).await;
    }
}

// ------------------------------------------------------------------ aramalar

fn call_room_of(rec: &Value) -> (String, String) {
    let (key, gid, epoch) = (s(rec, "key"), s(rec, "gid"), epoch_of(rec));
    (format!("gc-{}", &crypto::hmac_hex(key, &format!("call|{gid}|{epoch}"))[..24]), crypto::hmac_hex(key, &format!("callpw|{gid}|{epoch}"))[..24].to_string())
}

/// Deterministic room id/password for the group call of this epoch.
pub fn call_room(gid: &str) -> Option<(String, String)> {
    get(gid).map(|rt| call_room_of(&rt.borrow().rec))
}

fn room_now() -> String {
    state::with(|s| s.room.clone())
}

/// Aramanın odası katılınca `my_call.room`a yazılır: anahtar yenilenince
/// `call_room_id` değişir ama içeridekiler hâlâ eski odadadır (bkz. hop_call).
fn in_my_call_rt(r: &Rt) -> bool {
    if r.my_call.as_ref().is_some_and(|m| m.moving) {
        return true;
    }
    let room = r.my_call.as_ref().map(|m| m.room.clone()).filter(|x| !x.is_empty()).unwrap_or_else(|| r.call_room_id.clone());
    !room.is_empty() && room_now() == room
}

/// Yalnızca aynı katılımı (`token`) günceller.
fn with_my_call(rt: &RtRef, token: u32, f: impl FnOnce(&mut MyCall)) -> bool {
    match rt.borrow_mut().my_call.as_mut().filter(|m| m.token == token) {
        Some(m) => {
            f(m);
            true
        }
        None => false,
    }
}

fn new_token() -> u32 {
    NEXT_TOKEN.with(|n| {
        let v = n.get();
        n.set(v.wrapping_add(1));
        v
    })
}

fn start_options(rt: &RtRef, id: &str, pw: &str, joining: bool) -> crate::room::StartOptions {
    crate::room::StartOptions {
        room_id: id.to_string(),
        password: pw.to_string(),
        ptt: crate::storage::get("teamsync_ptt_enabled").as_deref() == Some("1"),
        server_name: title_rec(&rt.borrow().rec),
        joining,
        sfw: false,
        game_mode: false,
        relay: false,
    }
}

/// Üye ayrılınca/çıkarılınca anahtar ve aramanın oda kimliği değişir. İçerideki
/// herkes aynı aramayla yeni odaya geçer; yoksa grup ikiye bölünürdü.
async fn hop_call(rt: RtRef) {
    let token = {
        let mut x = rt.borrow_mut();
        let Some(m) = x.my_call.as_mut().filter(|m| !m.moving) else { return };
        m.moving = true;
        m.token
    };
    state::with_mut(|s| s.room_hopping = true);
    let (id, pw) = call_room_of(&rt.borrow().rec);
    let mut failed = false;
    if room_now() == id {
        with_my_call(&rt, token, |m| m.room = id.clone());
    } else {
        crate::room::disconnect_app();
        dom::sleep(400).await;
        if with_my_call(&rt, token, |m| m.room = id.clone()) {
            state::with_mut(|s| s.is_joining = false);
            let ok = crate::room::start_app(start_options(&rt, &id, &pw, false), None).await;
            failed = !ok || room_now() != id;
            if !failed {
                show_call_screen_now();
            }
        }
    }
    if with_my_call(&rt, token, |m| m.moving = false) && failed {
        end_my_call(&rt);
    }
    dom::set_timeout(0, || state::with_mut(|s| s.room_hopping = false));
}

/// Arama yalnızca en az bir CANLI katılımcı varken vardır; ben ise yalnızca
/// gerçekten o odadaysam ve aramam buysa katılımcıyım.
fn active_call_rt(rt: &RtRef) -> Option<Call> {
    let mut x = rt.borrow_mut();
    let mine_live = match (&x.call, &x.my_call) {
        (Some(c), Some(m)) => c.call_id == m.call_id && in_my_call_rt(&x),
        _ => false,
    };
    let (now, me) = (dom::now(), me());
    let c = x.call.as_mut()?;
    c.participants.retain(|fid, seen| if *fid == me { mine_live } else { now - *seen <= CALL_STALE });
    if c.participants.is_empty() {
        x.call = None;
    }
    x.call.clone()
}

pub fn active_call(gid: &str) -> Option<Call> {
    get(gid).and_then(|r| active_call_rt(&r))
}

/// Eşzamanlı iki aramadan eski olan kalır; aynı anda başladıysa küçük kimlik.
fn call_before(at: f64, id: &str, other_at: f64, other_id: &str) -> bool {
    at < other_at || (at == other_at && id < other_id)
}

fn on_call_beacon(rt: &RtRef, fid: &str, m: &Value) {
    let (Some(call_id), Some(started_at), Some(by)) =
        (m["callId"].as_str().filter(|c| c.len() <= 64), m["startedAt"].as_f64(), m["startedBy"].as_str().filter(|b| valid_fid(b)))
    else {
        return;
    };
    let now = dom::now();
    let gid = gid_of(rt);
    let rings = m["ring"] != json!(false);
    let in_room = crate::room::in_room();
    let my = me();
    let mut ring = false;
    {
        let mut guard = rt.borrow_mut();
        let x = &mut *guard;
        match x.call.as_mut().filter(|c| c.call_id != call_id && !c.participants.is_empty() && !call_before(started_at, call_id, c.started_at, &c.call_id)) {
            // Daha eski arama sürüyor: gönderen de aynı kuralla ona geçer.
            Some(older) => {
                older.participants.insert(fid.into(), now);
                x.seen_calls.insert(call_id.into());
            }
            None => {
                if x.call.as_ref().is_none_or(|c| c.call_id != call_id) {
                    x.call = Some(Call { call_id: call_id.into(), started_at: started_at.min(now), started_by: by.into(), ring: rings, participants: HashMap::new() });
                }
                if let Some(c) = x.call.as_mut() {
                    c.participants.insert(fid.into(), now);
                    if let Some(mine) = x.my_call.as_mut().filter(|mc| mc.call_id != c.call_id && call_before(c.started_at, &c.call_id, mc.started_at, &mc.call_id)) {
                        // Yerinde güncelle: oda bilgisi korunmalı.
                        mine.call_id = c.call_id.clone();
                        mine.started_at = c.started_at;
                        mine.started_by = c.started_by.clone();
                        mine.ring = c.ring;
                    }
                    // Zil yalnızca arayan "Herkesi ara" dediyse ve arama yeniyse.
                    ring = x.seen_calls.insert(call_id.into())
                        && rings
                        && now - c.started_at < RING_FRESH
                        && x.my_call.is_none()
                        && !in_room
                        && c.started_by != my
                        && !own_live(&x.own_call, call_id);
                }
            }
        }
    }
    if ring {
        crate::space::group_view::ring(&gid, None);
    }
    refresh_call(rt);
}

/// "Herkesi çağır": aramadaki biri, aramada olmayan üyeleri çaldırır.
fn on_call_ring(rt: &RtRef, fid: &str, m: &Value) {
    let Some(rid) = m["rid"].as_str().filter(|r| r.len() <= 64) else { return };
    {
        let mut x = rt.borrow_mut();
        if !x.seen_rings.insert(rid.to_string()) {
            return;
        }
        if x.seen_rings.len() > 200 {
            x.seen_rings.shift_remove_index(0);
        }
    }
    on_call_beacon(rt, fid, &json!({ "callId": m["callId"], "startedAt": m["startedAt"], "startedBy": m["startedBy"], "ring": false }));
    let elsewhere = own_live(&rt.borrow().own_call, s(m, "callId"));
    if elsewhere || rt.borrow().my_call.is_some() || crate::room::in_room() {
        return;
    }
    crate::space::group_view::ring(&gid_of(rt), Some(fid));
}

fn call_key_of(c: Option<&Call>) -> String {
    let Some(c) = c else { return String::new() };
    let mut p: Vec<&str> = c.participants.keys().map(String::as_str).collect();
    p.sort_unstable();
    format!("{}|{}", c.call_id, p.join(","))
}

fn refresh_call(rt: &RtRef) {
    let key = call_key_of(active_call_rt(rt).as_ref());
    rt.borrow_mut().call_key = key;
    emit("ts:group-call", json!({ "gid": gid_of(rt) }));
}

/// Ölü aramayı yeniden çizim tetiği beklemeden düşürür.
fn prune_calls() {
    for rt in all() {
        if call_key_of(active_call_rt(&rt).as_ref()) != rt.borrow().call_key {
            refresh_call(&rt);
        }
    }
}

pub fn in_my_call(gid: &str) -> bool {
    get(gid).is_some_and(|rt| in_my_call_rt(&rt.borrow()))
}

/// Şu an içinde olduğum arama.
pub fn my_call(gid: &str) -> Option<Call> {
    let rt = get(gid)?;
    let r = rt.borrow();
    r.my_call.as_ref().filter(|_| in_my_call_rt(&r)).map(MyCall::as_call)
}

fn beacon_of(m: &MyCall) -> Value {
    json!({ "k": "call", "callId": m.call_id, "startedAt": m.started_at, "startedBy": m.started_by, "ring": m.ring, "name": state::my_name() })
}

/// Benim katılımımı bitiren tek yol.
fn end_my_call(rt: &RtRef) {
    let (call_id, timer) = {
        let mut x = rt.borrow_mut();
        let Some(m) = x.my_call.take() else { return };
        if let Some(c) = x.call.as_mut().filter(|c| c.call_id == m.call_id) {
            c.participants.remove(&me());
        }
        (m.call_id, std::mem::take(&mut x.join_timer))
    };
    dom::clear_timeout(timer);
    send_eph_soon(rt, json!({ "k": "callleave", "callId": call_id }));
    refresh_call(rt);
}

/// Aramayı kendi kaydımla günceller ve gönderilecek işareti döndürür.
fn join_call_record(rt: &RtRef) -> Option<Value> {
    let mut x = rt.borrow_mut();
    let m = x.my_call.clone()?;
    if x.call.as_ref().is_none_or(|c| c.call_id != m.call_id) {
        x.call = Some(m.as_call());
    }
    if let Some(c) = x.call.as_mut() {
        c.participants.insert(me(), dom::now());
    }
    Some(beacon_of(&m))
}

fn announce_my_call(rt: &RtRef) {
    if let Some(b) = join_call_record(rt) {
        send_eph_soon(rt, b);
        refresh_call(rt);
    }
}

async fn beacon_loop() {
    for rt in all() {
        let (mine, moved) = {
            let x = rt.borrow();
            let Some(m) = x.my_call.clone().filter(|m| !m.moving) else { continue };
            let moved = !m.room.is_empty() && room_now() == m.room && x.call_room_id != m.room;
            (in_my_call_rt(&x), moved)
        };
        if moved {
            dom::spawn(hop_call(rt.clone()));
            continue;
        }
        if !mine {
            end_my_call(&rt); // aramadan çıkıldı / başka odaya geçildi
            continue;
        }
        // Bağlanırken katılımcı ilan edilmez: yoksa ölü bir aramaya "Katıl"
        // diyen herkes hayalet katılımcı olurdu.
        if state::with(|s| s.is_joining && s.peers.is_empty()) {
            continue;
        }
        if let Some(b) = join_call_record(&rt) {
            send_eph(&rt, b).await;
        }
    }
    prune_calls();
}

/// Katılan taraf ilk eş bağlanana kadar arama ekranını göremiyordu.
fn show_call_screen_now() {
    dom::show_id("app");
    if let Some(tb) = dom::qs(".top-bar") {
        dom::set_display(&tb, "flex");
    }
}

/// "Katıl" dendi ama odada kimse yok (bayat başlık): kullanıcıyı atmak yerine
/// aynı odada yeni bir aramanın ilk katılımcısı yapar (zil yok).
fn join_fallback(rt: &RtRef, room_id: &str, call_id: &str) {
    {
        let mut x = rt.borrow_mut();
        x.join_timer = 0;
        if x.my_call.as_ref().is_none_or(|m| m.call_id != call_id) || room_now() != room_id || !state::with(|s| s.is_joining && s.peers.is_empty()) {
            return;
        }
        if x.call.as_ref().is_some_and(|c| c.call_id == call_id) {
            x.call = None;
        }
    }
    let mine = MyCall { token: new_token(), call_id: util::uuid(), started_at: dom::now(), started_by: me(), ring: false, room: room_id.into(), moving: false };
    let body = json!({ "callId": mine.call_id, "ring": false });
    rt.borrow_mut().my_call = Some(mine);
    crate::room::claim_sole_founder();
    state::with_mut(|s| s.is_joining = false);
    let gid = gid_of(rt);
    dom::spawn(async move {
        publish_event(&gid, "call.start", body).await;
    });
    announce_my_call(rt);
}

/// `ring`: true = "Herkesi ara" (üyelerde zil çalar), false = "Toplantı başlat"
/// (sessiz). Etkin bir arama varsa her iki durumda da ona katılınır.
pub async fn start_or_join_call(gid: &str, ring: bool) -> bool {
    if get(gid).is_none() || !CALL_BUSY.with(|b| b.borrow_mut().insert(gid.to_string())) {
        return false;
    }
    let ok = start_or_join_inner(gid, ring).await;
    CALL_BUSY.with(|b| b.borrow_mut().remove(gid));
    ok
}

async fn start_or_join_inner(gid: &str, ring: bool) -> bool {
    let Some((id, _)) = call_room(gid) else { return false };
    if room_now() == id {
        crate::shell::core::set_view("call", None);
        return true;
    }
    if crate::room::in_room() {
        if !crate::modals::confirm(&t("groups.leaveCurrentTitle"), &t("groups.leaveCurrentBody")).await {
            return false;
        }
        crate::room::disconnect_app();
        dom::sleep(400).await;
    }
    // Onay beklenirken anahtar yenilenmiş ya da grup gitmiş olabilir.
    let Some(rt) = get(gid) else { return false };
    let (id, pw) = call_room_of(&rt.borrow().rec);
    let my = me();
    let current = active_call_rt(&rt).filter(|c| c.participants.keys().any(|f| *f != my));
    let joining = current.is_some();
    let token = new_token();
    let mine = match current {
        Some(c) => MyCall { token, call_id: c.call_id, started_at: c.started_at, started_by: c.started_by, ring: c.ring, room: id.clone(), moving: true },
        None => MyCall { token, call_id: util::uuid(), started_at: dom::now(), started_by: my, ring, room: id.clone(), moving: true },
    };
    let call_id = mine.call_id.clone();
    rt.borrow_mut().my_call = Some(mine);
    state::with_mut(|s| s.is_joining = joining);
    let ok = crate::room::start_app(start_options(&rt, &id, &pw, joining), None).await && room_now() == id;
    with_my_call(&rt, token, |m| m.moving = false);
    if !ok {
        {
            let mut x = rt.borrow_mut();
            if x.my_call.as_ref().is_some_and(|m| m.token == token) {
                x.my_call = None;
            }
        }
        if !crate::room::in_room() {
            state::with_mut(|s| s.is_joining = false);
        }
        refresh_call(&rt);
        return false;
    }
    if joining {
        show_call_screen_now();
        let r2 = rt.clone();
        let timer = dom::set_timeout(JOIN_WAIT, move || join_fallback(&r2, &id, &call_id));
        dom::clear_timeout(std::mem::replace(&mut rt.borrow_mut().join_timer, timer));
        return true;
    }
    // Sessiz başlatmada da sohbete "arama başlattı" satırı düşer.
    let g2 = gid.to_string();
    dom::spawn(async move {
        publish_event(&g2, "call.start", json!({ "callId": call_id, "ring": ring })).await;
    });
    announce_my_call(&rt);
    true
}

pub fn leave_call(gid: &str) {
    if let Some(rt) = get(gid) {
        end_my_call(&rt);
    }
    if crate::room::in_room() {
        crate::room::disconnect_app();
    }
}

/// Aramadayken henüz katılmamış üyeleri çaldırır: 'nocall' | 'wait' | 'sent'.
pub fn ring_missing(gid: &str) -> &'static str {
    let Some(rt) = get(gid) else { return "nocall" };
    let m = {
        let mut x = rt.borrow_mut();
        let Some(m) = x.my_call.clone().filter(|_| in_my_call_rt(&x)) else { return "nocall" };
        let now = dom::now();
        if now - x.last_call_ring < CALLRING_GAP {
            return "wait";
        }
        x.last_call_ring = now;
        m
    };
    send_eph_soon(&rt, json!({ "k": "callring", "rid": util::uuid(), "callId": m.call_id, "startedAt": m.started_at, "startedBy": m.started_by }));
    "sent"
}

// ---------------------------------------------------------- oluşturma / davet

fn member_entry_for_me() -> Option<Value> {
    let keys = crypto::public_keys_sync()?;
    let name = state::my_name();
    Some(json!({ "fid": me(), "name": if name.is_empty() { me() } else { name }, "ik": keys["ik"], "ek": keys["ek"], "joinedAt": dom::now() as i64 }))
}

fn friend_name(fid: &str) -> String {
    clean_name(&state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.into()))
}

pub async fn create_group(friend_ids: Vec<String>, name: &str) -> Option<(String, Vec<String>)> {
    crypto::public_keys().await?;
    let gid = util::uuid();
    let rec = json!({
        "gid": gid, "name": clean_name(name), "owner": me(), "epoch": 1, "key": crypto::new_group_key(),
        "members": [member_entry_for_me()?], "former": [], "createdAt": dom::now() as i64,
        "unread": 0, "pendingInvites": [], "pendingKeys": []
    });
    store::put_space(&rec).await.ok()?;
    let rt = activate(rec).await.ok()?;
    let mut pending = Vec::new();
    let mut ready = Vec::new();
    // Önce herkesi günlüğe ekle, sonra davetleri tam üye listesiyle gönder.
    for fid in friend_ids.into_iter().take(MAX_MEMBERS - 1) {
        let keys = if valid_fid(&fid) && fid != me() { crypto::peer_keys(&fid) } else { None };
        let Some(keys) = keys else {
            pending.push(fid);
            continue;
        };
        publish_event(&gid, "member.add", json!({ "fid": fid, "name": friend_name(&fid), "ik": keys["ik"], "ek": keys["ek"] })).await;
        ready.push((fid, keys));
    }
    for (fid, keys) in &ready {
        send_invite(&rt, fid, keys).await;
        mark_unconfirmed(&rt, fid); // bağlı değilsek de: çevrimiçi olunca yeniden gider
    }
    rt.borrow_mut().rec["pendingInvites"] = json!(pending);
    save_rec(&rt).await;
    for fid in &pending {
        crate::shell::profile::request(fid, 0, true);
    }
    emit("ts:group", json!({ "gid": gid }));
    Some((gid, pending))
}

async fn wrap_key_for(rec: &Value, ek: &str, purpose: &str) -> Option<Value> {
    let secret = json!({ "key": rec["key"], "epoch": rec["epoch"] }).to_string();
    crypto::wrap_for(ek, &secret, s(rec, "gid"), purpose).await.ok()
}

/// Dolu koltuk: üyeler + anahtarı beklenen davetliler + onaylanmamışlar.
fn seats(rec: &Value, except: &str) -> usize {
    let mut ids: HashSet<String> = members(rec).iter().map(|m| s(m, "fid").to_string()).collect();
    ids.extend(strings(&rec["pendingInvites"]).into_iter().chain(strings(&rec["unconfirmed"])).filter(|f| f != except));
    ids.len()
}

pub fn seats_used(gid: &str) -> usize {
    get(gid).map_or(0, |rt| seats(&rt.borrow().rec, ""))
}

/// 'invalid' | 'already' | 'full' | 'pending' | 'sent'
pub async fn invite(gid: &str, fid: &str) -> &'static str {
    let Some(rt) = get(gid).filter(|_| valid_fid(fid) && fid != me()) else { return "invalid" };
    {
        let r = rt.borrow();
        if member(&r.rec, fid).is_some() {
            return "already";
        }
        if seats(&r.rec, fid) >= MAX_MEMBERS {
            return "full";
        }
    }
    let Some(keys) = crypto::peer_keys(fid) else {
        {
            let mut x = rt.borrow_mut();
            let mut p = strings(&x.rec["pendingInvites"]);
            if !p.iter().any(|v| v == fid) {
                p.push(fid.into());
            }
            x.rec["pendingInvites"] = json!(p);
        }
        save_rec(&rt).await;
        crate::shell::profile::request(fid, 0, true);
        return "pending";
    };
    // Yeniden eklenen kişiye eski çıkarılma kaydı ulaşmasın.
    drop_ghosts(gid, Some(fid)).await;
    // Önce günlüğe ekle (herkes yeni üyeyi ve anahtarlarını öğrensin)
    publish_event(gid, "member.add", json!({ "fid": fid, "name": friend_name(fid), "ik": keys["ik"], "ek": keys["ek"] })).await;
    send_invite(&rt, fid, &keys).await;
    mark_unconfirmed(&rt, fid);
    {
        let mut x = rt.borrow_mut();
        let p: Vec<String> = strings(&x.rec["pendingInvites"]).into_iter().filter(|v| v != fid).collect();
        x.rec["pendingInvites"] = json!(p);
    }
    save_rec(&rt).await;
    "sent"
}

async fn send_invite(rt: &RtRef, fid: &str, keys: &Value) -> bool {
    if client().is_none() {
        return false;
    }
    let rec = rt.borrow().rec.clone();
    let Some(wrapped) = wrap_key_for(&rec, s(keys, "ek"), "grp-invite").await else { return false };
    let for_old = peer_is_old(fid);
    let mut payload = json!({
        "type": "grp_invite", "fromId": me(), "fromName": state::my_name(), "gid": rec["gid"], "epoch": rec["epoch"],
        "name": rec["name"], "owner": rec["owner"], "createdAt": rec["createdAt"],
        "members": wire_members(&rec, for_old), "wrapped": wrapped, "ts": dom::now() as i64
    });
    if let Some(rk) = recent_rekeys(&rec).filter(|_| !for_old) {
        payload["rk"] = rk;
    }
    let Some(payload) = sign_personal(&rec, payload, for_old).await else { return false };
    state::publish_user_event(fid, &payload, true);
    true
}

// ----------------------------------------------------------- anahtar yenileme

fn grp_key_payload(rec: &Value, wrapped: Value, for_old: bool) -> Value {
    let mut p = json!({
        "type": "grp_key", "fromId": me(), "gid": rec["gid"], "epoch": rec["epoch"], "name": rec["name"], "owner": rec["owner"],
        "members": wire_members(rec, for_old), "wrapped": wrapped, "ts": dom::now() as i64
    });
    if let Some(rk) = recent_rekeys(rec).filter(|_| !for_old) {
        p["rk"] = rk;
    }
    p
}

/// Grup anahtarını KENDİ diğer cihazlarıma, hesap ek'ime sarılı iletir;
/// alıcı cihaz kendi üye kaydımın anahtarlarıyla doğrular.
async fn deliver_to_own_devices(rt: &RtRef) -> bool {
    let rec = rt.borrow().rec.clone();
    let Some(acct) = crypto::account_keys_sync() else { return false };
    let ik = s(&acct, "ik");
    if client().is_none() || !member(&rec, &me()).is_some_and(|m| keys_of(m).iter().any(|k| k == ik)) {
        return false;
    }
    let Some(wrapped) = wrap_key_for(&rec, s(&acct, "ek"), "grp-key").await else { return false };
    let mut payload = grp_key_payload(&rec, wrapped, false);
    payload["own"] = json!(1);
    let Some(sig) = crypto::sign_as(&payload, ik).await else { return false };
    payload["sig"] = json!(sig);
    state::publish_user_event(&me(), &payload, true);
    true
}

/// Kendi diğer cihazım hangi dönemleri bildiğini sordu (acct_dev 'gkreq'):
/// daha yeni dönemde olduğum grupların anahtarını yeniden iletir.
pub fn on_own_device_epochs(list: &Value) {
    if !started() || !list.is_array() {
        return;
    }
    let theirs: HashMap<String, f64> = list.as_array().into_iter().flatten().filter_map(|x| Some((x[0].as_str()?.to_string(), num(&x[1])))).collect();
    dom::spawn(async move {
        for rt in all() {
            let behind = {
                let r = rt.borrow();
                theirs.get(s(&r.rec, "gid")).copied().unwrap_or(0.0) < epoch_of(&r.rec) as f64
            };
            if behind {
                deliver_to_own_devices(&rt).await;
                dom::sleep(40).await;
            }
        }
    });
}

/// Kendi diğer cihazlarım daha yeni bir anahtar dönemindeyse bana iletsin.
pub fn ask_own_epochs() {
    let now = dom::now();
    if !started() || now - LAST_EPOCH_ASK.with(|l| l.get()) < 20_000.0 || crypto::account_keys_sync().is_none() || !state::with(|s| s.account_kind == "cloud") {
        return;
    }
    LAST_EPOCH_ASK.with(|l| l.set(now));
    let g: Vec<Value> = all().iter().take(40).map(|rt| json!([rt.borrow().rec["gid"], rt.borrow().rec["epoch"]])).collect();
    crate::net_settings::send_own(&json!({ "k": "gkreq", "g": g }));
}

fn ask_own_epochs_in(ms: i32, force: bool) {
    dom::set_timeout(ms, move || {
        if force {
            LAST_EPOCH_ASK.with(|l| l.set(0.0));
        }
        ask_own_epochs();
    });
}

/// Yeni dönem anahtarı. `expect`: zamanlandığı dönem; bu arada (aynı hesabın
/// başka bilgisayarı ya da yeni kurucu) yenilediyse bir şey yapmaz. Hesap
/// kimliği varsa anahtar türetilir: iki bilgisayar aynı anda yenilese de aynı
/// anahtar çıkar, grup ikiye bölünmez.
async fn rotate_key(gid: &str, expect: Option<i64>) {
    let Some(rt) = get(gid) else { return };
    let (epoch, old_key, mine) = {
        let r = rt.borrow();
        (epoch_of(&r.rec), s(&r.rec, "key").to_string(), r.rec["owner"] == me().as_str())
    };
    if !mine || expect.is_some_and(|e| e != epoch) {
        return;
    }
    let label = format!("ts-group-key-v1|{gid}|{}|{}", epoch + 1, crypto::hmac_hex(&old_key, "rotate"));
    let next = crypto::self_secret(&label).await.unwrap_or_else(crypto::new_group_key);
    {
        let mut x = rt.borrow_mut();
        if epoch_of(&x.rec) != epoch {
            return;
        }
        x.rec["key"] = json!(next);
        x.rec["epoch"] = json!(epoch + 1);
        let me = me();
        let pk: Vec<Value> = members(&x.rec).iter().filter(|m| m["fid"] != me.as_str()).map(|m| m["fid"].clone()).collect();
        x.rec["pendingKeys"] = Value::Array(pk);
    }
    save_rec(&rt).await;
    if rebind(&rt).await.is_ok() {
        deliver_keys(&rt, None).await;
        deliver_to_own_devices(&rt).await;
    }
    emit("ts:group", json!({ "gid": gid }));
}

async fn deliver_keys(rt: &RtRef, only: Option<&str>) {
    let rec = rt.borrow().rec.clone();
    let pending = strings(&rec["pendingKeys"]);
    for m in members(&rec) {
        let (fid, ek) = (s(&m, "fid"), s(&m, "ek"));
        if fid == me() || ek.is_empty() || only.is_some_and(|o| o != fid) || !pending.iter().any(|p| p == fid) {
            continue;
        }
        if client().is_none() || epoch_of(&rt.borrow().rec) != epoch_of(&rec) {
            return;
        }
        let Some(wrapped) = wrap_key_for(&rec, ek, "grp-key").await else { continue };
        let for_old = !contains(&rec["v2"], fid) && peer_is_old(fid);
        let Some(payload) = sign_personal(&rec, grp_key_payload(&rec, wrapped, for_old), for_old).await else { continue };
        state::publish_user_event(fid, &payload, true);
        dom::sleep(40).await;
    }
}

// ------------------------------------------------------------- kişisel olaylar

pub fn on_personal_event(data: &Value) {
    let mut data = data.clone();
    // Alımda eklenen yerel işaret imzanın parçası değildir.
    if let Some(o) = data.as_object_mut() {
        o.remove("__e2e");
    }
    dom::spawn(async move { personal_event(data).await });
}

async fn personal_event(data: Value) {
    ensure_started().await;
    let from = s(&data, "fromId").to_string();
    let Some(gid) = data["gid"].as_str().filter(|g| g.len() <= 64).map(str::to_string) else { return };
    if !valid_fid(&from) {
        return;
    }
    let me = me();
    let lists_me = data["members"].as_array().is_some_and(|l| l.iter().any(|m| m["fid"] == me.as_str()));
    if !valid_members(&data["members"]) || !lists_me {
        return;
    }
    match data["type"].as_str() {
        Some("grp_invite") => on_invite(data, &from, &gid).await,
        Some("grp_key") => on_group_key(data, &from, &gid).await,
        _ => {}
    }
}

async fn on_invite(data: Value, from: &str, gid: &str) {
    // Yalnızca (engellenmemiş) arkadaşlardan; sessize alınmış arkadaşın daveti
    // kabul edilir (sessiz = yalnızca bildirim yok).
    let Some(friend) = state::with(|s| s.friends.get(from).cloned()).filter(|f| !f.temporary) else { return };
    if crate::shell::friends::is_blocked(from) {
        return;
    }
    let epoch = data["epoch"].as_i64().unwrap_or(0);
    let has_it = || get(gid).filter(|h| epoch_of(&h.borrow().rec) >= epoch);
    let now = dom::now();
    let in_flight = INVITES_IN_FLIGHT.with(|i| i.borrow().get(gid).is_some_and(|at| now - at < 10_000.0));
    if has_it().is_some() || in_flight {
        if let Some(h) = get(gid) {
            heartbeat_in(&h, 200.0 + js_sys::Math::random() * 600.0); // davet edene "aldım" sinyali
        }
        return;
    }
    INVITES_IN_FLIGHT.with(|i| i.borrow_mut().insert(gid.into(), now));
    let Some(sender) = data["members"].as_array().and_then(|l| l.iter().find(|m| m["fid"] == from).cloned()) else { return };
    // İmza, arkadaş için SABİTLENMİŞ anahtarlardan biriyle atılmış olmalı;
    // sabit yoksa (ilk görüş) davetteki kendi kaydı kabul edilir.
    let known = crypto::peer_keys(from).is_some();
    let trusted = if known { crypto::trusted_iks(from) } else { keys_of(&rules::member_from_wire(&sender, now)) };
    if !verify_personal(&data, &trusted).await {
        return;
    }
    if !known {
        crypto::remember_peer(from, &json!({ "ik": sender["ik"], "ek": sender["ek"] }));
    }
    let Ok(text) = crypto::unwrap(&data["wrapped"], gid, "grp-invite").await else { return };
    let Ok(info) = serde_json::from_str::<Value>(&text) else { return };
    if info["epoch"].as_i64() != Some(epoch) || crypto::aes_key(s(&info, "key")).await.is_err() || has_it().is_some() {
        return;
    }
    let old = get(gid).map(|e| e.borrow().rec.clone()).unwrap_or(Value::Null);
    let list: Vec<Value> = data["members"].as_array().into_iter().flatten().map(|m| rules::member_from_wire(m, now)).collect();
    let mut rec = json!({
        "gid": gid, "name": clean_name(s(&data, "name")),
        "owner": data["owner"].as_str().filter(|o| valid_fid(o)).unwrap_or(from),
        "epoch": epoch, "key": info["key"], "members": list,
        "former": old["former"].as_array().cloned().unwrap_or_default(),
        "createdAt": data["createdAt"].as_f64().filter(|v| *v > 0.0).unwrap_or(now),
        "unread": old["unread"].as_u64().unwrap_or(0), "pendingInvites": [], "pendingKeys": []
    });
    // İmzalı göç kayıtları başkalarına eşitleme yanıtında iletilmek üzere saklanır.
    if let Some(rk) = data["rk"].as_array() {
        let rk: Vec<Value> = rk.iter().filter(|r| valid_shape(r)).cloned().collect();
        rec["rekeys"] = json!(rk[rk.len().saturating_sub(20)..]);
    }
    // Daha önce ayrıldıysam eski "ayrıldı" kaydım artık yayılmasın.
    drop_ghosts(gid, None).await;
    if store::put_space(&rec).await.is_err() {
        return;
    }
    let Ok(rt) = activate(rec).await else { return };
    let who = [friend.name.as_str(), s(&data, "fromName"), from].into_iter().find(|n| !n.is_empty()).unwrap_or(from).to_string();
    toast::ok(&tv("groups.invitedToast", &[("name", &who), ("group", &title_rec(&rt.borrow().rec))]));
    emit("ts:group", json!({ "gid": gid }));
}

async fn on_group_key(data: Value, from: &str, gid: &str) {
    let Some(rt) = get(gid) else { return };
    let epoch = data["epoch"].as_i64().unwrap_or(0);
    let rec = rt.borrow().rec.clone();
    // Kurucudan, (aynı hesabın) kendi diğer cihazımdan ya da ben çevrimdışıyken
    // ayrılan kurucunun yerine geçmesi gereken üyeden. Eski kurucu bu dönemde
    // hâlâ konuşuyorsa ayrılmamıştır.
    let successor = || {
        let owner_here = rt.borrow().online.get(s(&rec, "owner")).is_some_and(|at| dom::now() - at < 60_000.0);
        !owner_here && rules::rightful_successor(&rec, &data, from)
    };
    if epoch <= epoch_of(&rec) || !data["owner"].as_str().is_some_and(valid_fid) || !(rec["owner"] == from || from == me() || successor()) {
        return;
    }
    let Some(keys) = member_at(&rec, from, None).map(keys_of) else { return };
    if !verify_personal(&data, &keys).await {
        return;
    }
    if data["rk"].is_array() {
        apply_rekeys(&rt, &data["rk"]).await;
    }
    let Ok(text) = crypto::unwrap(&data["wrapped"], gid, "grp-key").await else { return };
    let Ok(info) = serde_json::from_str::<Value>(&text) else { return };
    if info["epoch"].as_i64() != Some(epoch) || crypto::aes_key(s(&info, "key")).await.is_err() {
        return;
    }
    {
        let mut x = rt.borrow_mut();
        if epoch <= epoch_of(&x.rec) {
            return;
        }
        x.rec["key"] = info["key"].clone();
        x.rec["epoch"] = json!(epoch);
        rules::replace_members(&mut x.rec, &data["members"], &me(), dom::now());
        x.rec["owner"] = data["owner"].clone();
    }
    save_rec(&rt).await;
    if rebind(&rt).await.is_ok() {
        heartbeat_in(&rt, 300.0);
    }
    emit("ts:group", json!({ "gid": gid }));
}

/// Arkadaş çevrimiçi olunca: anahtarı yoksa profil istenir, bekleyen davet /
/// anahtar teslimleri yapılır.
pub fn on_friend_online(fid: &str) {
    if !started() {
        return;
    }
    if crypto::peer_keys(fid).is_none() {
        let f = fid.to_string();
        dom::set_timeout((800.0 + js_sys::Math::random() * 1500.0) as i32, move || crate::shell::profile::request(&f, 0, true));
    }
    let f = fid.to_string();
    dom::set_timeout(2500, move || dom::spawn(async move { retry_pending(Some(&f), true).await }));
}

async fn retry_pending(only: Option<&str>, came_online: bool) {
    for rt in all() {
        let gid = gid_of(&rt);
        let pending = strings(&rt.borrow().rec["pendingInvites"]);
        for fid in pending.iter().filter(|f| only.is_none_or(|o| o == f.as_str())) {
            if crypto::peer_keys(fid).is_some() {
                invite(&gid, fid).await;
            }
        }
        resend_invites(&rt, only, came_online).await;
        let deliver = {
            let r = rt.borrow();
            r.rec["owner"] == me().as_str() && r.rec["pendingKeys"].as_array().is_some_and(|a| !a.is_empty())
        };
        if deliver {
            deliver_keys(&rt, only).await;
        }
    }
}

// ------------------------------------------------- ayrılma/çıkarılma teslimi

fn ghost_topics() -> Vec<String> {
    GHOSTS.with(|g| g.borrow().iter().map(|g| format!("teamsync/s/{}/eph", g.topic)).collect())
}

/// Eski dönem konusunda görünenlere olayı iletmek üzere saklar.
async fn keep_ghost(gid: &str, key: &str, epoch: i64, ev: Value, targets: Vec<String>) {
    if targets.is_empty() {
        return;
    }
    // `removed`: bu kaydı bilmeyen kodlar (yedek, eski sürüm) onu grup sanmasın.
    let rec = json!({
        "gid": format!("ghost-{}", util::uuid()), "kind": "ghost", "removed": true, "of": gid,
        "key": key, "epoch": epoch, "ev": ev, "targets": targets, "at": dom::now()
    });
    let _ = store::put_space(&rec).await;
    open_ghost(&rec).await;
}

async fn open_ghost(rec: &Value) {
    let (gid, k, epoch) = (s(rec, "of"), s(rec, "key"), epoch_of(rec));
    let Ok(key) = crypto::aes_key(k).await else { return };
    let topic = derive_topic(k, gid, epoch);
    let ghost = Ghost {
        id: s(rec, "gid").into(),
        gid: gid.into(),
        key: key.clone(),
        epoch,
        topic: topic.clone(),
        ev: rec["ev"].clone(),
        targets: strings(&rec["targets"]).into_iter().collect(),
        sent: HashSet::new(),
    };
    GHOSTS.with(|g| g.borrow_mut().push(ghost));
    let eph = format!("teamsync/s/{topic}/eph");
    if let Some(c) = client() {
        c.subscribe(&eph, 0);
        // Beni hâlâ üye sayanlar yanıt verir; olay onlara gider.
        publish_sealed(&key, epoch, &eph, &json!({ "k": "probe", "fid": me() }), false).await;
    }
}

fn ghost_message(topic: &str, env: Value) {
    let Some((id, key)) = GHOSTS.with(|g| g.borrow().iter().find(|g| g.topic == topic && env["e"].as_i64() == Some(g.epoch)).map(|g| (g.id.clone(), g.key.clone()))) else { return };
    dom::spawn(async move {
        let Some(inner) = open_env(&key, &env).await else { return };
        let fid = s(&inner, "fid");
        let hit = GHOSTS.with(|g| g.borrow_mut().iter_mut().find(|g| g.id == id).is_some_and(|g| g.targets.contains(fid) && g.sent.insert(fid.to_string())));
        if !hit {
            return;
        }
        dom::sleep((300.0 + js_sys::Math::random() * 900.0) as i32).await;
        let Some((topic, epoch, ev, done)) = GHOSTS.with(|g| g.borrow().iter().find(|g| g.id == id).map(|g| (g.topic.clone(), g.epoch, g.ev.clone(), g.sent.len() >= g.targets.len()))) else { return };
        publish_sealed(&key, epoch, &format!("teamsync/s/{topic}/ev"), &json!({ "k": "ev", "ev": ev }), true).await;
        if done {
            dom::sleep(3000).await;
            remove_ghosts(|g| g.id == id).await;
        }
    });
}

async fn remove_ghosts(hit: impl Fn(&Ghost) -> bool) {
    let gone: Vec<(String, String)> = GHOSTS.with(|g| {
        let mut g = g.borrow_mut();
        let out = g.iter().filter(|x| hit(x)).map(|x| (x.id.clone(), x.topic.clone())).collect();
        g.retain(|x| !hit(x));
        out
    });
    for (id, topic) in gone {
        let live = BY_TOPIC.with(|b| b.borrow().contains_key(&topic));
        if let Some(c) = client().filter(|_| !live) {
            c.unsubscribe(&format!("teamsync/s/{topic}/eph"));
        }
        let _ = store::delete_space(&id).await;
    }
}

/// `fid` verilirse yalnızca o kişiye gidecek kayıtlar düşer.
async fn drop_ghosts(gid: &str, fid: Option<&str>) {
    remove_ghosts(|g| g.gid == gid && fid.is_none_or(|f| g.targets.len() == 1 && g.targets.contains(f))).await;
}

// ---------------------------------------------------------- kullanıcı eylemleri

pub async fn send_message(gid: &str, text: &str) -> Option<Value> {
    let mut t = crate::shell::emoji::replace_shortcodes(text.trim());
    if t.is_empty() {
        return None;
    }
    let res = crate::chat::check_text_with_ai(&t).await;
    if !res.ok {
        toast::danger(&crate::i18n::t("toast.aiContentBlocked"));
        t = res.text;
        if t.is_empty() {
            return None;
        }
    }
    let units: Vec<u16> = t.encode_utf16().take(MAX_TEXT).collect();
    publish_event(gid, "msg", json!({ "text": String::from_utf16_lossy(&units) })).await
}

pub async fn react(gid: &str, target: &str, e: &str, remove: bool) {
    publish_event(gid, "react", json!({ "target": target, "e": e, "op": if remove { "remove" } else { "add" } })).await;
}

pub async fn delete_message(gid: &str, target: &str) {
    publish_event(gid, "msg.del", json!({ "target": target })).await;
}

pub async fn rename(gid: &str, name: &str) {
    publish_event(gid, "rename", json!({ "name": clean_name(name) })).await;
}

pub async fn kick(gid: &str, fid: &str) {
    let Some(rt) = get(gid) else { return };
    let (key, epoch) = {
        let r = rt.borrow();
        if r.rec["owner"] != me().as_str() || fid == me() {
            return;
        }
        (s(&r.rec, "key").to_string(), epoch_of(&r.rec))
    };
    drop_unconfirmed(&rt, fid);
    let Some(ev) = publish_event(gid, "member.remove", json!({ "fid": fid })).await else { return };
    rotate_key(gid, None).await;
    keep_ghost(gid, &key, epoch, ev, vec![fid.to_string()]).await;
}

pub async fn leave(gid: &str) {
    let Some(rt) = get(gid) else { return };
    if rt.borrow().my_call.is_some() {
        leave_call(gid);
    }
    let my = me();
    let ev = make_event(&rt, "member.leave", json!({ "fid": my })).await;
    let rec = rt.borrow().rec.clone();
    if let Some(ev) = &ev {
        let topic = topics(&rt.borrow()).ev;
        publish(&rt, &topic, &json!({ "k": "ev", "ev": ev }), true).await;
    }
    dom::sleep(300).await;
    forget_group(&rt).await;
    emit("ts:group", json!({ "gid": gid, "removed": true }));
    if let Some(ev) = ev {
        let others = members(&rec).iter().map(|m| s(m, "fid").to_string()).filter(|f| *f != my).collect();
        keep_ghost(gid, s(&rec, "key"), epoch_of(&rec), ev, others).await;
    }
}

pub fn send_typing(gid: &str) {
    let Some(rt) = get(gid) else { return };
    crate::shell::typing::local_activity(&format!("grp:{gid}"), move |verb| send_eph_soon(&rt, json!({ "k": "typing", "tv": verb })));
}

pub async fn load_events(gid: &str, limit: usize) -> Vec<Value> {
    if get(gid).is_none() {
        return Vec::new();
    }
    store::events_of(gid, f64::NEG_INFINITY, limit, true).await
}

pub fn mark_read(gid: &str) {
    let Some(rt) = get(gid) else { return };
    if rt.borrow().rec["unread"].as_u64().unwrap_or(0) == 0 {
        return;
    }
    rt.borrow_mut().rec["unread"] = json!(0);
    save_soon(&rt);
    emit("ts:group", json!({ "gid": gid }));
}

// ---------------------------------------------------------------- yaşam döngüsü

/// Başlatma sürüyorsa bitmesini bekler: yoksa var olan bir grubun daveti yeni
/// grup sanılırdı.
async fn ensure_started() {
    start().await;
    for _ in 0..200 {
        if started() || !STARTING.with(|s| s.get()) {
            break;
        }
        dom::sleep(50).await;
    }
}

pub async fn start() {
    if started() || STARTING.with(|s| s.replace(true)) {
        return;
    }
    if me().is_empty() || crypto::public_keys().await.is_none() {
        STARTING.with(|s| s.set(false));
        return;
    }
    let mut ghosts = Vec::new();
    for rec in store::all_spaces().await {
        if rec["kind"] == "ghost" {
            ghosts.push(rec);
            continue;
        }
        if rec["removed"].as_bool().unwrap_or(false) || rec["kind"] == "server" {
            continue;
        }
        if let Err(e) = activate(rec.clone()).await {
            crate::warn!("group could not be opened: {} {}", rec["gid"], js::js_err(e));
        }
    }
    STARTED.with(|s| s.set(true));
    STARTING.with(|s| s.set(false));
    let ids = vec![
        dom::set_interval(HB_EVERY, || {
            for rt in all() {
                dom::spawn(async move { send_heartbeat(&rt).await });
            }
        }),
        dom::set_interval(BEACON_EVERY, || dom::spawn(beacon_loop())),
        dom::set_interval(60_000, || dom::spawn(async { retry_pending(None, false).await })),
        dom::set_interval(CALL_PRUNE_EVERY, prune_calls),
    ];
    TIMERS.with(|t| t.borrow_mut().extend(ids));
    emit("ts:group", json!({}));
    for g in ghosts {
        if dom::now() - num(&g["at"]) > GHOST_TTL {
            let _ = store::delete_space(s(&g, "gid")).await;
        } else {
            open_ghost(&g).await;
        }
    }
    // Hesap kimliğine geçiş ve kendi diğer cihazlarımdan kaçırdığım dönemler.
    dom::set_timeout(500, || dom::spawn(migrate_groups()));
    ask_own_epochs_in(3000, false);
}

pub fn stop() {
    for id in TIMERS.with(|t| std::mem::take(&mut *t.borrow_mut())) {
        dom::clear_interval(id);
    }
    for rt in GROUPS.with(|g| std::mem::take(&mut *g.borrow_mut())).into_values() {
        unsubscribe(&rt.borrow());
        dom::clear_timeout(rt.borrow().join_timer);
    }
    if let Some(c) = client() {
        for t in ghost_topics() {
            c.unsubscribe(&t);
        }
    }
    GHOSTS.with(|g| g.borrow_mut().clear());
    BY_TOPIC.with(|b| b.borrow_mut().clear());
    INVITES_IN_FLIGHT.with(|i| i.borrow_mut().clear());
    STARTED.with(|s| s.set(false));
    STARTING.with(|s| s.set(false));
    store::reset();
}

pub fn on_connect(c: &Rc<Client>) {
    for rt in all() {
        subscribe(&rt);
    }
    for t in ghost_topics() {
        c.subscribe(&t, 0);
    }
    if started() {
        ask_own_epochs_in(3000, false);
    }
}

/// Mesaj yedeğinden depoya yazılmış bir grup kaydını açar; başlamadıysak
/// `start()` zaten depodan okur.
pub async fn adopt(rec: &Value) -> bool {
    if !started() || !rec.is_object() || rec["removed"].as_bool().unwrap_or(false) || !rec["kind"].is_null() || exists(s(rec, "gid")) {
        return false;
    }
    if activate(rec.clone()).await.is_err() {
        return false;
    }
    emit("ts:group", json!({ "gid": rec["gid"] }));
    ask_own_epochs_in(1500, true);
    true
}

// ---------------------------------------------------------- görünüm yardımcıları

#[derive(Clone)]
pub struct ListEntry {
    pub gid: String,
    pub title: String,
    pub members: Vec<Value>,
    pub owner: String,
    pub unread: u64,
    pub last_ts: f64,
    /// Start time of the call running in the group, if any.
    pub call: Option<f64>,
    /// Daveti gönderilmiş ama grubu aldığı henüz doğrulanmamış üyeler.
    pub unconfirmed: Vec<String>,
    pub in_my_call: bool,
}

pub fn list() -> Vec<ListEntry> {
    all()
        .into_iter()
        .filter(|rt| !rt.borrow().rec["removed"].as_bool().unwrap_or(false))
        .map(|rt| {
            let call = active_call_rt(&rt).map(|c| c.started_at);
            let r = rt.borrow();
            ListEntry {
                gid: s(&r.rec, "gid").into(),
                title: title_rec(&r.rec),
                members: members(&r.rec),
                owner: s(&r.rec, "owner").into(),
                unread: r.rec["unread"].as_u64().unwrap_or(0),
                last_ts: if r.last_ts > 0.0 { r.last_ts } else { num(&r.rec["createdAt"]) },
                call,
                unconfirmed: strings(&r.rec["unconfirmed"]),
                in_my_call: r.my_call.is_some() && in_my_call_rt(&r),
            }
        })
        .collect()
}

pub fn get_entry(gid: &str) -> Option<ListEntry> {
    list().into_iter().find(|e| e.gid == gid)
}

pub fn online_of(gid: &str) -> HashMap<String, f64> {
    get(gid).map(|r| r.borrow().online.clone()).unwrap_or_default()
}

pub fn total_unread() -> usize {
    all().iter().map(|r| r.borrow().rec["unread"].as_u64().unwrap_or(0) as usize).sum()
}

pub fn pending_invites(gid: &str) -> Vec<String> {
    get(gid).map(|r| strings(&r.borrow().rec["pendingInvites"])).unwrap_or_default()
}

pub fn init() {
    crate::space::dm_e2ee::init();
    let detail = |e: &web_sys::Event| e.dyn_ref::<web_sys::CustomEvent>().map(|c| c.detail()).unwrap_or(JsValue::NULL);
    dom::on_el(dom::document().as_ref(), "ts:peerkeys", move |e| {
        if let Some(fid) = js::get_str(&detail(&e), "fid").filter(|_| started()) {
            dom::spawn(async move { retry_pending(Some(&fid), false).await });
        }
    });
    dom::on_el(dom::document().as_ref(), "ts:identity", |_| {
        if started() {
            dom::spawn(migrate_groups());
            ask_own_epochs_in(1500, true);
        }
    });
    // Arama ekranının "Ayrıl"ı (ya da başka bir yoldan çıkış) beni hemen düşürür.
    dom::on_el(dom::document().as_ref(), "ts:call", move |e| {
        if js::get_bool(&detail(&e), "active").unwrap_or(false) {
            return;
        }
        for rt in all() {
            let gone = {
                let r = rt.borrow();
                r.my_call.is_some() && !in_my_call_rt(&r)
            };
            if gone {
                end_my_call(&rt);
            }
        }
    });
}
