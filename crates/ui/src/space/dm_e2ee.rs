//! Kişisel olaylar için uçtan uca şifreleme, v2 zarf (js/space/dm-e2ee.js).
//!
//! DM'ler, dosyalar, yazıyor/tepki/onay, arama sinyalleri, grup davetleri ve
//! profil istekleri herkese açık aracılarda `teamsync/user/<fid>/events`
//! konusundan gider. v2: hesap kimlikleri arasında statik-statik ECDH →
//! HKDF-SHA256 (yöne özel) → AES-GCM-256. Konuya giden tek şey:
//! `TS2E:{"v":1,"f":<gönderen>,"t":<alıcı>,"ts":<ms>,"n":<iv>,"sk":<gönderen ek
//! parmak izi>,"rk":<alıcı ek parmak izi>,"c":<şifreli>}`,
//! AAD = `TS2E|1|f|t|ts|n|sk|rk`.
//!
//! Arkadaşın HESAP anahtarı bilinmiyorsa (eski sürüm) olay düz JSON gider ve DM
//! "şifresiz gönderildi" işaretlenir. Bir kez geçerli v2 alındıktan sonra o
//! kişiden gelen şifresiz olaylar REDDEDİLİR (düşürme saldırısı).

use super::crypto;
use crate::i18n::{t, tv};
use crate::{dom, mqtt, net_settings, state, storage, toast};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use wasm_bindgen::JsValue;

const PREFIX: &str = "TS2E:";
const WINDOW: f64 = 30.0 * 60_000.0;
const KEEP: f64 = 61.0 * 60_000.0;
const HOLD_MS: f64 = 3.0 * 60_000.0;
const HOLD_MAX: usize = 200;
/// Bekletme kuyruğu gönderen sayısıyla da sınırlı (sahte gönderenlerle şişmesin).
const HOLD_SENDERS: usize = 40;
const EXEMPT: &[&str] = &["friend_request", "friend_accepted", "acct_dev"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// "e2ee" | "plain" | "changed"
    pub mode: String,
    pub pend: bool,
    pub confirmed: bool,
    pub e2ee: bool,
}

type Deliver = Rc<dyn Fn(Value, String)>;

struct Out {
    client: Rc<mqtt::Client>,
    from: String,
    to: String,
    payload: Value,
    opts: mqtt::PubOpts,
}

struct Held {
    text: String,
    deliver: Deliver,
    at: f64,
}

/// Gönderenin saatiyle ilgili bildiklerimiz (bkz. "saat farkı").
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Skew {
    /// Kabul edilen en yüksek ts.
    hw: f64,
    /// ts − yerel saat (10 dakikadan azsa 0).
    d: f64,
    /// Saati şaşmış gönderenin yakın IV'leri: iv → ts.
    n: HashMap<String, f64>,
}

thread_local! {
    static KEYS: RefCell<IndexMap<String, JsValue>> = RefCell::new(IndexMap::new());
    static TX: RefCell<VecDeque<Out>> = const { RefCell::new(VecDeque::new()) };
    static TX_BUSY: Cell<bool> = const { Cell::new(false) };
    static RX: RefCell<VecDeque<(String, Deliver)>> = const { RefCell::new(VecDeque::new()) };
    static RX_BUSY: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<(String, IndexMap<String, f64>)> = RefCell::new((String::new(), IndexMap::new()));
    static SEEN_SAVE: dom::Timer = const { dom::Timer::new() };
    static SKEW: RefCell<(String, HashMap<String, Skew>)> = RefCell::new((String::new(), HashMap::new()));
    static SKEW_SAVE: dom::Timer = const { dom::Timer::new() };
    static SKEW_TOLD: Cell<bool> = const { Cell::new(false) };
    static HELD: RefCell<IndexMap<String, Vec<Held>>> = RefCell::new(IndexMap::new());
    static LAST_ASK: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
    static LAST_PROFILE_ASK: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
    static LAST_ID_REPLY: Cell<f64> = const { Cell::new(0.0) };
    static ID_BUSY: Cell<bool> = const { Cell::new(false) };
}

fn valid_fid(f: &str) -> bool {
    crate::util::is_valid_friend_event_id(f)
}

fn exempt(data: &Value) -> bool {
    data["type"].as_str().is_some_and(|t| EXEMPT.contains(&t))
}

/// Anahtarın kısa parmak izi (zarfta hangi anahtarın kullanıldığını söyler).
fn kid(ek: &str) -> String {
    use sha2::Digest;
    hex::encode(&sha2::Sha256::digest(format!("ts-kid|{ek}"))[..8])
}

/// Yöne özel anahtar: gönderen→alıcı.
async fn dir_key(from: &str, to: &str, ek_from: &str, ek_to: &str, my_ek: &str, peer_ek: &str) -> Result<JsValue, JsValue> {
    let ck = format!("{from}|{to}|{ek_from}|{ek_to}");
    if let Some(k) = KEYS.with(|k| k.borrow().get(&ck).cloned()) {
        return Ok(k);
    }
    let k = crypto::pair_key_as(my_ek, peer_ek, "teamsync-dm-v2", &format!("ts-dm-v2|{ck}")).await?;
    KEYS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 400 {
            c.shift_remove_index(0);
        }
        c.insert(ck, k.clone());
    });
    Ok(k)
}

fn aad(f: &str, t: &str, ts: i64, n: &str, sk: &str, rk: &str) -> String {
    format!("TS2E|1|{f}|{t}|{ts}|{n}|{sk}|{rk}")
}

// ---------------------------------------------------------------- durum

fn account_ek() -> Option<String> {
    crypto::account_keys_sync().and_then(|k| k["ek"].as_str().map(str::to_string))
}

/// Arkadaşın sabitlenmiş HESAP anahtarı (ek).
fn peer_account_ek(fid: &str) -> Option<String> {
    crypto::peer_keys(fid).filter(|p| p["acct"] == true).and_then(|p| p["ek"].as_str().map(str::to_string))
}

pub fn can_encrypt_to(fid: &str) -> bool {
    valid_fid(fid) && fid != state::friend_id() && account_ek().is_some() && peer_account_ek(fid).is_some()
}

pub fn status(fid: &str) -> Status {
    let p = crypto::peer_keys(fid).unwrap_or(Value::Null);
    let e2ee = can_encrypt_to(fid);
    let confirmed = p["rx"].as_f64().unwrap_or(0.0) != 0.0;
    if p["pend"].is_object() {
        return Status { mode: "changed".into(), pend: true, confirmed, e2ee };
    }
    Status { mode: if e2ee { "e2ee" } else { "plain" }.into(), pend: false, confirmed, e2ee }
}

// ------------------------------------------------------------- gönderme

async fn seal(from: &str, to: &str, json_text: &str) -> Result<String, String> {
    let (Some(my_ek), Some(peer_ek)) = (account_ek(), peer_account_ek(to)) else { return Err("seal-failed".into()) };
    let key = dir_key(from, to, &my_ek, &peer_ek, &my_ek, &peer_ek).await.map_err(crate::js::js_err)?;
    let iv = crate::util::random_bytes(12);
    let (n, sk, rk) = (crypto::b64(&iv), kid(&my_ek), kid(&peer_ek));
    let ts = (dom::now() + send_offset(to)) as i64;
    let c = crypto::encrypt_aad(&key, &iv, &aad(from, to, ts, &n, &sk, &rk), json_text).await.map_err(crate::js::js_err)?;
    let env = json!({ "v": 1, "f": from, "t": to, "ts": ts, "n": n, "sk": sk, "rk": rk, "c": c });
    Ok(format!("{PREFIX}{env}"))
}

/// Şifresiz mi gidecek? `Err`: hiç gönderilmemeli.
fn plain_allowed(to: &str, payload: &Value, force: bool) -> Result<bool, String> {
    if force || exempt(payload) {
        return Ok(true);
    }
    // Kodla eklenmiş cihaz, hesap kimliği gelmeden hesap anahtarı bilinen
    // arkadaşa şifresiz yazmaz (o arkadaş zaten reddederdi): DM kuyrukta kalır,
    // kimlik gelince yeniden gönderilir.
    if needs_identity() && peer_account_ek(to).is_some() {
        return Err("identity-pending".into());
    }
    Ok(!can_encrypt_to(to))
}

async fn send_one(o: Out) {
    let mut payload = o.payload;
    let force = payload["__plain"] == 1;
    if let (true, Some(m)) = (force, payload.as_object_mut()) {
        m.remove("__plain");
    }
    let text = payload.to_string();
    let out = match plain_allowed(&o.to, &payload, force) {
        Ok(true) => Ok(text),
        // Anahtar biliniyorken asla düz metne düşülmez.
        Ok(false) if state::friend_id() == o.from => seal(&o.from, &o.to, &text).await,
        Ok(false) => Err("account changed".into()),
        Err(e) => Err(e),
    };
    match out {
        Ok(text) => o.client.publish(&format!("teamsync/user/{}/events", o.to), &text, o.opts),
        Err(e) => crate::warn!("TS2E: event not sent (could not encrypt): {e}"),
    }
}

/// Kişisel konuya giden yükü gerekiyorsa şifreleyip yayınlar; olaylar sırayla
/// gider (dosya parçaları karışmasın). `false`: bağlantı istemcisi yok.
pub fn publish(target_fid: &str, payload: &Value, qos1: bool) -> bool {
    let Some(client) = state::global_mqtt() else { return false };
    let me = state::friend_id();
    let opts = if qos1 { mqtt::PubOpts::QOS1 } else { mqtt::PubOpts::default() };
    let idle = !TX_BUSY.with(|b| b.get());
    // Şifre gerekmiyorsa ve sırada bekleyen yoksa hemen gider (çıkışta son
    // olaylar istemci kapanmadan yetişsin).
    if idle && !payload["__plain"].is_number() && (target_fid == me || plain_allowed(target_fid, payload, false) == Ok(true)) {
        client.publish(&format!("teamsync/user/{target_fid}/events"), &payload.to_string(), opts);
        return true;
    }
    TX.with(|q| q.borrow_mut().push_back(Out { client, from: me, to: target_fid.to_string(), payload: payload.clone(), opts }));
    if idle {
        TX_BUSY.with(|b| b.set(true));
        dom::spawn(async {
            while let Some(o) = TX.with(|q| q.borrow_mut().pop_front()) {
                send_one(o).await;
            }
            TX_BUSY.with(|b| b.set(false));
        });
    }
    true
}

// ------------------------------------------------------ yeniden oynatma

fn seen_key(fid: &str) -> String {
    format!("teamsync_e2e_seen_{fid}")
}

fn with_seen<R>(f: impl FnOnce(&mut IndexMap<String, f64>) -> R) -> R {
    let me = state::friend_id();
    SEEN.with(|s| {
        let mut s = s.borrow_mut();
        if s.0 != me {
            *s = (me.clone(), storage::get_json(&seen_key(&me)).unwrap_or_default());
        }
        f(&mut s.1)
    })
}

fn remember_nonce(k: &str) {
    let now = dom::now();
    with_seen(|m| {
        m.insert(k.to_string(), now);
        if m.len() > 4000 {
            m.retain(|_, at| now - *at <= KEEP);
        }
        if m.len() > 20000 {
            let drop = m.len() - 15000;
            m.drain(..drop);
        }
    });
    SEEN_SAVE.with(|t| {
        if t.active() {
            return;
        }
        let fid = state::friend_id();
        t.set(2000, move || {
            SEEN_SAVE.with(|t| t.fired());
            if SEEN.with(|s| s.borrow().0 != fid) {
                return;
            }
            let cut = dom::now() - KEEP;
            let live: HashMap<String, f64> = with_seen(|m| m.iter().filter(|(_, at)| **at > cut).map(|(k, v)| (k.clone(), *v)).collect());
            if let Ok(s) = serde_json::to_string(&live) {
                storage::try_set(&seen_key(&fid), &s);
            }
        });
    });
}

// --------------------------------------------------- saat farkı (D1)
//
// İki bilgisayarın saati 30 dakikadan fazla şaşmışsa JS sürümü bütün olayları
// sessizce düşürüyordu. Zarf doğrulanıyorsa (yalnızca o arkadaş üretebilir)
// kabul edilir; tekrar koruması saate değil gönderenin kendi sırasına dayanır:
// o kişiden görülen en yüksek ts'ten (hw) `REORDER` kadar gerisi eskidir.

const REORDER: f64 = 5.0 * 60_000.0;
const SKEW_NOTE: f64 = 10.0 * 60_000.0;
const SKEW_NONCES: usize = 4000;

fn skew_key(fid: &str) -> String {
    format!("teamsync_e2e_skew_{fid}")
}

fn with_skew<R>(f: impl FnOnce(&mut HashMap<String, Skew>) -> R) -> R {
    let me = state::friend_id();
    SKEW.with(|s| {
        let mut s = s.borrow_mut();
        if s.0 != me {
            let mut by: HashMap<String, Skew> = storage::get_json(&skew_key(&me)).unwrap_or_default();
            if by.is_empty() {
                // JS sürümünden geçiş: son bir saatte konuşulanların alınma zamanı.
                with_seen(|m| {
                    for (k, at) in m.iter() {
                        if let Some((f, _)) = k.split_once('|') {
                            let e = by.entry(f.to_string()).or_default();
                            e.hw = e.hw.max(*at);
                        }
                    }
                });
            }
            *s = (me, by);
        }
        f(&mut s.1)
    })
}

/// Kabul edilen her olay göndericinin en yüksek ts'ini ilerletir; IV listesi
/// yalnızca saati şaşmış gönderenler için tutulur (`SEEN` alınma zamanına göre
/// budandığı için onlara yetmez).
fn note_time(from: &str, nonce: &str, ts: f64) {
    let now = dom::now();
    let diff = ts - now;
    let skewed = diff.abs() > SKEW_NOTE;
    let learned = with_skew(|by| {
        let e = by.entry(from.to_string()).or_default();
        let learned = skewed && e.d == 0.0;
        e.hw = e.hw.max(ts);
        e.d = if skewed { diff } else { 0.0 };
        if skewed {
            e.n.insert(nonce.to_string(), ts);
        }
        if !e.n.is_empty() {
            let hw = e.hw;
            e.n.retain(|_, at| *at > hw - REORDER || *at > now - KEEP);
            if e.n.len() > SKEW_NONCES {
                let mut all: Vec<f64> = e.n.values().copied().collect();
                all.sort_by(f64::total_cmp);
                let cut = all[all.len() - SKEW_NONCES];
                e.n.retain(|_, at| *at >= cut);
            }
        }
        learned
    });
    SKEW_SAVE.with(|t| {
        if t.active() {
            return;
        }
        let fid = state::friend_id();
        t.set(2000, move || {
            SKEW_SAVE.with(|t| t.fired());
            let text = SKEW.with(|s| {
                let s = s.borrow();
                (s.0 == fid).then(|| serde_json::to_string(&s.1).ok()).flatten()
            });
            if let Some(text) = text {
                storage::try_set(&skew_key(&fid), &text);
            }
        });
    });
    if learned {
        // Yanlış saatle gönderilip düşürülmüş DM'ler doğru saatle yeniden gitsin.
        crate::shell::dm_extras::on_friend_online(from);
    }
}

/// Pencere dışındaki (doğrulanmış) olay daha önce görüldü mü?
fn skew_replay(from: &str, nonce: &str, ts: f64) -> bool {
    with_skew(|by| by.get(from).is_some_and(|e| ts <= e.hw - REORDER || e.n.contains_key(nonce)))
}

/// Karşı tarafın saati bizimkinden çok farklıysa zarfın saati ona göre yazılır:
/// eski sürümler kendi saatine 30 dakikadan uzak zarfı düşürüyor.
fn send_offset(to: &str) -> f64 {
    with_skew(|by| by.get(to).map_or(0.0, |e| e.d))
}

fn tell_skew(from: &str, diff: f64) {
    if SKEW_TOLD.with(|s| s.replace(true)) {
        return;
    }
    let name = state::with(|s| s.friends.get(from).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| from.to_string());
    let min = (diff.abs() / 60_000.0).round() as i64;
    let span = if min >= 120 { tv("e2e.clockHours", &[("n", &(min / 60))]) } else { tv("e2e.clockMinutes", &[("n", &min)]) };
    toast::warn(&tv("e2e.clockSkew", &[("name", &name), ("span", &span)]));
}

// ----------------------------------------------------------------- alma

pub fn is_envelope(text: &str) -> bool {
    text.starts_with(PREFIX)
}

fn ask_keys(fid: &str) {
    let now = dom::now();
    let recent = LAST_ASK.with(|l| {
        let mut l = l.borrow_mut();
        if now - l.get(fid).copied().unwrap_or(0.0) < 20_000.0 {
            return true;
        }
        l.insert(fid.to_string(), now);
        false
    });
    if !recent {
        crate::shell::profile::request(fid, 0, true);
    }
}

/// Göndereni (ya da yeni anahtarını) henüz tanımıyoruz: kısa süre bekletilir,
/// profil (anahtarlar) istenir.
fn hold(fid: &str, text: &str, deliver: Deliver) {
    let now = dom::now();
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        if !h.contains_key(fid) && h.len() >= HOLD_SENDERS {
            h.retain(|_, list| {
                list.retain(|e| now - e.at < HOLD_MS);
                !list.is_empty()
            });
            LAST_ASK.with(|l| l.borrow_mut().retain(|_, at| now - *at <= 60_000.0));
            if h.len() >= HOLD_SENDERS {
                h.shift_remove_index(0);
            }
        }
        let list = h.entry(fid.to_string()).or_default();
        list.retain(|e| now - e.at < HOLD_MS);
        if list.len() >= HOLD_MAX {
            list.remove(0);
        }
        list.push(Held { text: text.to_string(), deliver, at: now });
    });
    ask_keys(fid);
}

fn release(fid: &str) {
    let Some(list) = HELD.with(|h| h.borrow_mut().shift_remove(fid)) else { return };
    let now = dom::now();
    for e in list.into_iter().filter(|e| now - e.at < HOLD_MS) {
        enqueue(e.text, e.deliver);
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// Doğrulanan olay ve göndereni; None: düşürüldü ya da bekletildi.
async fn open(text: &str, deliver: &Deliver) -> Option<(Value, String)> {
    let env: Value = serde_json::from_str(text.strip_prefix(PREFIX)?).ok()?;
    let me = state::friend_id();
    let s = |k: &str| env[k].as_str();
    let (from, n, c, sk, rk) = (s("f")?.to_string(), s("n")?, s("c")?, s("sk")?, s("rk")?);
    let ts = env["ts"].as_f64().filter(|t| t.is_finite())?;
    if env["v"] != 1 || s("t") != Some(me.as_str()) || !valid_fid(&from) || from == me {
        return None;
    }
    let nk = format!("{from}|{n}");
    if with_seen(|m| m.contains_key(&nk)) {
        return None;
    }
    if account_ek().is_none() {
        crypto::ensure_identity().await;
    }
    let my_ek = account_ek()?;
    if rk != kid(&my_ek) {
        return None;
    }
    let peer_ek = crypto::peer_keys(&from).and_then(|p| p["ek"].as_str().map(str::to_string));
    let Some(peer_ek) = peer_ek.filter(|k| sk == kid(k)) else {
        // Bekleyen anahtar değişikliği kabul edilene kadar da bekler.
        hold(&from, text, deliver.clone());
        return None;
    };
    let key = dir_key(&from, &me, &peer_ek, &my_ek, &my_ek, &peer_ek).await.ok()?;
    let plain = crypto::decrypt_aad(&key, &crypto::unb64(n), &aad(&from, &me, ts as i64, n, sk, rk), c).await.ok()?;
    if with_seen(|m| m.contains_key(&nk)) {
        return None;
    }
    let diff = ts - dom::now();
    let known_skewed = with_skew(|by| by.get(&from).is_some_and(|e| e.n.contains_key(n)));
    if known_skewed || (diff.abs() > WINDOW && skew_replay(&from, n, ts)) {
        return None;
    }
    if diff.abs() > WINDOW {
        tell_skew(&from, diff);
    }
    remember_nonce(&nk);
    note_time(&from, n, ts);
    let data: Value = serde_json::from_str(&plain).ok()?;
    if !data.is_object() {
        return None;
    }
    let claimed = if truthy(&data["fromId"]) { &data["fromId"] } else { &data["id"] };
    if truthy(claimed) && claimed != from.as_str() {
        return None;
    }
    crypto::mark_rx(&from);
    Some((data, from))
}

/// Şifresiz olay: düşürme kuralı.
fn legacy_allowed(data: &Value) -> bool {
    if !data.is_object() {
        return false;
    }
    if exempt(data) {
        return true;
    }
    let sender = if truthy(&data["fromId"]) { &data["fromId"] } else { &data["id"] };
    let Some(sender) = sender.as_str().filter(|s| valid_fid(s) && *s != state::friend_id()) else { return true };
    let p = crypto::peer_keys(sender).unwrap_or(Value::Null);
    if p["acct"] == true && p["rx"].as_f64().unwrap_or(0.0) != 0.0 && account_ek().is_some() {
        crate::warn!("TS2E: plain event from an encrypted contact rejected (type: {})", crate::util::trunc(data["type"].as_str().unwrap_or(""), 24));
        return false;
    }
    true
}

fn enqueue(text: String, deliver: Deliver) {
    RX.with(|q| q.borrow_mut().push_back((text, deliver)));
    if RX_BUSY.with(|b| b.replace(true)) {
        return;
    }
    dom::spawn(async {
        while let Some((text, deliver)) = RX.with(|q| q.borrow_mut().pop_front()) {
            if is_envelope(&text) {
                if let Some((data, from)) = open(&text, &deliver).await {
                    deliver(data, from);
                }
            } else if let Some(data) = serde_json::from_str::<Value>(&text).ok().filter(legacy_allowed) {
                deliver(data, String::new());
            }
        }
        RX_BUSY.with(|b| b.set(false));
    });
}

/// Kendi kişisel konuma gelen her şey buradan, SIRAYLA geçer.
/// `deliver(açık yük, gönderen fid)`; gönderen boşsa olay şifresiz gelmiştir.
pub fn receive(text: &str, deliver: impl Fn(Value, String) + 'static) {
    enqueue(text.to_string(), Rc::new(deliver));
}

// ----------------------------------------------------- anahtar dağıtımı

/// Presence'a eklenen alan: `{ ak: { i, e } }` (yalnızca hesap kimliği varken).
pub fn presence_fields() -> Map<String, Value> {
    let mut out = Map::new();
    match crypto::account_keys_sync() {
        Some(a) => {
            out.insert("ak".into(), json!({ "i": a["ik"], "e": a["ek"] }));
        }
        // Kaynak cihaz: kimlik üretimi / yeniden deneme.
        None => dom::spawn(async {
            crypto::ensure_identity().await;
        }),
    }
    out
}

pub fn on_advert(fid: &str, ak: &Value) {
    let (Some(i), Some(e)) = (ak["i"].as_str(), ak["e"].as_str()) else { return };
    if !valid_fid(fid) || fid == state::friend_id() || !crypto::valid_key(i) || !crypto::valid_key(e) {
        return;
    }
    let keys = json!({ "ik": i, "ek": e });
    let Some(p) = crypto::peer_keys(fid) else {
        crypto::remember_peer_opts(fid, &keys, true, None);
        return;
    };
    let acct = p["acct"] == true;
    if p["ik"] == i && p["ek"] == e {
        if !acct {
            crypto::remember_peer_opts(fid, &keys, true, None);
        }
        return;
    }
    if p["old"].as_array().is_some_and(|o| o.iter().any(|k| k == i)) || p["pend"]["ik"] == i {
        return;
    }
    // Sabitlenmiş HESAP anahtarı değişti: kullanıcı kabul edene kadar bekler.
    if acct {
        crypto::remember_peer_opts(fid, &keys, true, None);
        return;
    }
    // Eski cihaz anahtarı sabit: göç kanıtı (mk) profil yanıtıyla gelir.
    let now = dom::now();
    let recent = LAST_PROFILE_ASK.with(|l| {
        let mut l = l.borrow_mut();
        if now - l.get(fid).copied().unwrap_or(0.0) < 60_000.0 {
            return true;
        }
        l.insert(fid.to_string(), now);
        false
    });
    if !recent {
        crate::shell::profile::request(fid, 0, true);
    }
}

// ------------------------------------------------------- kendi cihazlarım

/// Kodla eklenmiş cihazda hesap kimliği henüz yok mu? (Açık bir kendi
/// cihazından acct_dev kanalıyla istenir ya da mesaj yedeğinden gelir.)
pub fn needs_identity() -> bool {
    crypto::account_keys_sync().is_none()
        && state::with(|s| s.account_kind == "cloud")
        && crate::accounts::is_imported_slot(crate::accounts::current_slot())
}

pub fn on_own_device(body: &Value, my_device_id: &str) {
    match body["k"].as_str() {
        Some("idreq") => {
            if dom::now() - LAST_ID_REPLY.with(|l| l.get()) < 3000.0 || crypto::account_keys_sync().is_none() {
                return;
            }
            LAST_ID_REPLY.with(|l| l.set(dom::now()));
            let to = body["dv"].clone();
            dom::spawn(async move {
                if let Some(id) = crypto::export_account_identity().await {
                    net_settings::send_own(&json!({ "k": "idkey", "to": to, "id": id }));
                }
            });
        }
        Some("idkey") => {
            if body["to"].as_str() != Some(my_device_id) || !body["id"].is_object() || crypto::account_keys_sync().is_some() || ID_BUSY.with(|b| b.replace(true)) {
                return;
            }
            let id = body["id"].clone();
            dom::spawn(async move {
                match crypto::install_account_identity(&id).await {
                    "ok" => toast::ok(&t("e2e.identityReceived")),
                    "conflict" => crate::warn!("TS2E: identity from my other device conflicts with the local one; ignored"),
                    _ => {}
                }
                ID_BUSY.with(|b| b.set(false));
            });
        }
        _ => {}
    }
}

/// Kullanıcı bekleyen yeni anahtarı kabul etti.
pub fn accept(fid: &str) -> bool {
    if !crypto::accept_peer_key(fid) {
        return false;
    }
    // Bekleyen DM'ler yeniden gönderilsin, bekletilen gelenler açılsın.
    crate::shell::dm_extras::on_friend_online(fid);
    true
}

/// Güvenlik kodu: iki tarafın hesap anahtarlarından 12 hane (yüz yüze
/// karşılaştırılır).
pub fn safety_code_sync(fid: &str) -> Option<String> {
    use sha2::Digest;
    let mine = crypto::account_keys_sync()?;
    let p = crypto::peer_keys(fid).filter(|p| p["acct"] == true)?;
    let me = state::friend_id();
    let part = |f: &str, k: &Value| Some(format!("{f}|{}.{}", k["ik"].as_str()?, k["ek"].as_str()?));
    let (a, b) = (part(&me, &mine)?, part(fid, &p)?);
    // JS `<` UTF-16 birimlerine göre karşılaştırır; kimlikler ASCII.
    let ck = if me.as_str() < fid { format!("{a}|{b}") } else { format!("{b}|{a}") };
    let h = sha2::Sha256::digest(format!("ts-safety-v1|{ck}"));
    let n = h[..8].iter().fold(0u64, |n, b| (n << 8) | u64::from(*b)) % 1_000_000_000_000;
    let d = format!("{n:012}");
    Some(format!("{} {} {}", &d[..4], &d[4..8], &d[8..]))
}

/// Olay dinleyicileri ve kimlik isteği zamanlayıcısı (space::groups::init çağırır).
pub fn init() {
    dom::on_el(dom::document().as_ref(), "ts:peerkeys", |e| {
        let detail = crate::js::get(e.as_ref(), "detail");
        if let Some(fid) = crate::js::get_str(&detail, "fid").filter(|f| !f.is_empty()) {
            release(&fid);
        }
        // Kişiler listesindeki "anahtar değişti" rozeti
        if ["changed", "accepted"].iter().any(|k| crate::js::get_bool(&detail, k) == Some(true)) {
            crate::friends::render_friends();
        }
    });
    dom::on_el(dom::document().as_ref(), "ts:identity", |_| {
        KEYS.with(|k| k.borrow_mut().clear());
        let waiting: Vec<String> = HELD.with(|h| h.borrow().keys().cloned().collect());
        for fid in waiting {
            release(&fid);
        }
        // Kimlik beklerken gönderilemeyen DM'ler şimdi (şifreli) gitsin.
        let online: Vec<String> = state::with(|s| s.friends.iter().filter(|(_, f)| f.online).map(|(k, _)| k.clone()).collect());
        for fid in online {
            crate::shell::dm_extras::on_friend_online(&fid);
        }
    });
    dom::set_interval(20_000, || {
        if needs_identity() {
            net_settings::send_own(&json!({ "k": "idreq" }));
        }
    });
}
