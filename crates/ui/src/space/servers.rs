//! PC-hosted servers (port of js/space/servers.js).
//!
//! Members submit signed events; an online host checks them against the
//! derived state (`teamsync_core::server_state`), countersigns (`acc`) and
//! publishes. Everyone replays the same control log to the same state.
//! Restricted channels travel in pairwise ECDH boxes; invites rendezvous on
//! PBKDF2-derived topics; public servers announce in a retained directory.

use crate::i18n::{t, tv};
use crate::mqtt::{self, Client, PubOpts};
use crate::space::{crypto, store};
use crate::{dom, js, state, storage, toast, util};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use teamsync_core::group_rules::{sync_since, SYNC_LEVELS};
use teamsync_core::invite;
use teamsync_core::server_state::{self as ss, p as P, Event as SsEvent, ServerState};
use teamsync_core::server_sync::{chunk_events, control_ts, CHUNK_BYTES};
use wasm_bindgen::JsValue;

const HOST_HB: i32 = 10_000;
const MEMBER_HB: i32 = 30_000;
const HOST_STALE: f64 = 26_000.0;
const MEMBER_STALE: f64 = 75_000.0;
const VOICE_EVERY: i32 = 5_000;
const VOICE_STALE: f64 = 14_000.0;
const SUB_TIMEOUT: i32 = 4_500;
const SUB_TRIES: u32 = 3;
const HOST_CAP: u32 = 100_000;
const MEMBER_CAP: u32 = 20_000;
const SKEW: f64 = 5.0 * 60.0 * 1000.0;
const DAY: f64 = 86_400_000.0;
/// Barındırıcı yokken ayrıldığım sunucu en çok bu kadar bekletilir.
const LEAVE_TTL: f64 = 30.0 * DAY;
/// Kaçırılan mesajlar için kanal başına en çok istek (200'er olay).
const HIST_PAGES: u32 = 25;

#[derive(Clone, Debug)]
pub struct SubmitError {
    pub reason: String,
    pub wait: f64,
}

impl SubmitError {
    fn new(reason: &str) -> SubmitError {
        SubmitError { reason: reason.into(), wait: 0.0 }
    }
}

type Done = Box<dyn FnOnce(Result<Value, SubmitError>)>;

struct Pending {
    r: Value,
    tries: u32,
    done: Option<Done>,
    ch: Option<String>,
    timer: i32,
}

#[derive(Clone, Default)]
struct HostSeen {
    at: f64,
}

#[derive(Clone, Default)]
pub struct MemberSeen {
    pub at: f64,
    pub hid: bool,
    pub st: String,
    pub av: String,
}

#[derive(Clone, Debug)]
pub struct VoiceEntry {
    pub fid: String,
    pub since: f64,
    pub seen: f64,
    pub mute: bool,
    pub deaf: bool,
    pub live: bool,
}

#[derive(Clone)]
struct MyVoice {
    /// Bekleyen işler aynı katılımı görüyor mu.
    token: u32,
    /// Anahtar yenilendi, kanalın yeni odasına geçiliyor.
    hopping: bool,
    ch: String,
    since: f64,
    room: Option<String>,
    last_state: String,
}

struct HistPage {
    more: bool,
    /// Gelen en eski olayın zamanı (sonraki sayfa buradan öncesini ister).
    min: f64,
}

struct HistWait {
    min: f64,
    done: Box<dyn FnOnce(Option<HistPage>)>,
}

/// Süren barındırıcı eşitlemesi: fark kapanmadıkça pencere genişler.
#[derive(Clone, Default)]
struct HostSync {
    from: String,
    their_n: f64,
    level: usize,
}

#[derive(Default)]
struct Rt {
    rec: Value,
    key: Option<JsValue>,
    topic: String,
    to_mine: String,
    st: Option<ServerState>,
    ctl: Vec<Value>,
    ctl_ids: HashSet<String>,
    orphans: Vec<(Value, f64)>,
    msg_orphans: Vec<Value>,
    dir_at: f64,
    hosts_seen: HashMap<String, HostSeen>,
    members_seen: HashMap<String, MemberSeen>,
    voice: HashMap<String, HashMap<String, VoiceEntry>>,
    my_voice: Option<MyVoice>,
    pending: HashMap<String, Pending>,
    last_msg_at: HashMap<String, f64>,
    to_cache: HashMap<String, String>,
    hist_loaded: HashMap<String, (f64, bool)>,
    hist_waiters: HashMap<String, HistWait>,
    /// Bu bağlantıda eksiği tamamlanmış kanallar (canlı akış artık yeterli).
    caught: HashSet<String>,
    catching: HashSet<String>,
    /// Her yeniden aboneliğin numarası.
    sub_gen: u32,
    live_from: f64,
    host_sync: HostSync,
    met_hosts: HashSet<String>,
    leave_busy: bool,
    count: u32,
    last: f64,
    ctl_sync_at: f64,
    ctl_sync_fail: u32,
    host_sync_at: f64,
    key_req_at: f64,
    presence_timer: i32,
    subscribed_host: bool,
    inv_subs: HashSet<String>,
    boot_keys: HashMap<String, String>,
    removed: bool,
    rotate_timer: i32,
    dir_timer: i32,
    pending_online: Option<bool>,
}

type RtRef = Rc<RefCell<Rt>>;

struct InvTopic {
    sid: String,
    code: String,
    key: JsValue,
}

thread_local! {
    static SERVERS: RefCell<IndexMap<String, RtRef>> = RefCell::new(IndexMap::new());
    static BY_TOPIC: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static INV_TOPICS: RefCell<HashMap<String, Rc<InvTopic>>> = RefCell::new(HashMap::new());
    static REPLY_WAITERS: RefCell<HashMap<String, Rc<dyn Fn(String)>>> = RefCell::new(HashMap::new());
    static DIR: RefCell<Option<IndexMap<String, Value>>> = const { RefCell::new(None) };
    static INVITE_CACHE: RefCell<HashMap<String, (String, [u8; 32])>> = RefCell::new(HashMap::new());
    static PAIR_CACHE: RefCell<HashMap<String, JsValue>> = RefCell::new(HashMap::new());
    static PEEK_CACHE: RefCell<HashMap<String, (f64, Value)>> = RefCell::new(HashMap::new());
    static KREQ_SEEN: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
    /// Aynı hesabın başka bilgisayarından gelen işareti kendiminkinden ayırır.
    static DEVICE: String = rand_hex(4);
    static NEXT_TOKEN: Cell<u32> = const { Cell::new(1) };
    static STARTED: Cell<bool> = const { Cell::new(false) };
    static STARTING: Cell<bool> = const { Cell::new(false) };
    static TIMERS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

fn me() -> String {
    state::friend_id()
}
fn client() -> Option<Rc<Client>> {
    state::global_mqtt().filter(|c| c.connected())
}
fn valid_fid(f: &str) -> bool {
    ss::valid_fid(f)
}
fn emit(name: &str, detail: Value) {
    dom::dispatch_custom(dom::document().as_ref(), name, &js::to_js(&detail));
}
fn rand_hex(n: usize) -> String {
    hex::encode(util::random_bytes(n))
}
fn get(sid: &str) -> Option<RtRef> {
    SERVERS.with(|s| s.borrow().get(sid).cloned())
}
fn all() -> Vec<RtRef> {
    SERVERS.with(|s| s.borrow().values().cloned().collect())
}
fn sid_of(rt: &RtRef) -> String {
    rt.borrow().rec["gid"].as_str().unwrap_or("").to_string()
}

pub fn exists(sid: &str) -> bool {
    get(sid).is_some_and(|r| !leaving(&r.borrow()))
}

/// Barındırıcı yokken ayrıldım: gizli tutulur, biri görününce olay gönderilir.
fn leaving(rt: &Rt) -> bool {
    rt.rec["leaving"].as_f64().unwrap_or(0.0) > 0.0
}

/// Read access to the derived state of a server.
pub fn with_state<R>(sid: &str, f: impl FnOnce(&ServerState) -> R) -> Option<R> {
    let rt = get(sid)?;
    let r = rt.borrow();
    r.st.as_ref().map(f)
}

pub fn rec_of(sid: &str) -> Option<Value> {
    get(sid).map(|r| r.borrow().rec.clone())
}

fn invite_material(code: &str) -> (String, [u8; 32]) {
    if let Some(m) = INVITE_CACHE.with(|c| c.borrow().get(code).cloned()) {
        return m;
    }
    let m = invite::material(code);
    INVITE_CACHE.with(|c| c.borrow_mut().insert(code.to_string(), m.clone()));
    m
}

pub fn parse_invite(text: &str) -> Option<String> {
    invite::parse(text)
}
pub fn invite_link(code: &str) -> String {
    invite::link(code)
}

struct Topics {
    ev: String,
    sub: String,
    eph: String,
    to: String,
}

fn topics(rt: &Rt) -> Topics {
    Topics {
        ev: format!("teamsync/s/{}/ev", rt.topic),
        sub: format!("teamsync/s/{}/sub", rt.topic),
        eph: format!("teamsync/s/{}/eph", rt.topic),
        to: format!("teamsync/s/{}/to/{}", rt.topic, rt.to_mine),
    }
}

fn to_topic_of(rt: &RtRef, fid: &str) -> String {
    let mut r = rt.borrow_mut();
    let k = format!("{}|{fid}", r.rec["epoch"]);
    if let Some(t) = r.to_cache.get(&k) {
        return t.clone();
    }
    let key = r.rec["key"].as_str().unwrap_or("").to_string();
    let t = format!("teamsync/s/{}/to/{}", r.topic, &crypto::hmac_hex(&key, &format!("to|{fid}"))[..16]);
    r.to_cache.insert(k, t.clone());
    t
}

fn peer_ek(rt: &Rt, fid: &str) -> Option<String> {
    rt.st
        .as_ref()
        .and_then(|st| st.members.get(fid).map(|m| m.ek.clone()).or_else(|| st.former.get(fid).map(|f| f.ek.clone())))
        .filter(|e| !e.is_empty())
        .or_else(|| rt.boot_keys.get(fid).cloned())
        // Yedekten gelen kayıtta kontrol günlüğü yok: arkadaşsa anahtarı bellidir.
        .or_else(|| rt.st.is_none().then(|| crypto::peer_keys(fid)).flatten().and_then(|k| k["ek"].as_str().map(str::to_string)))
}

/// Durum bilinmezken (yeni katılım, yedekten dönüş) barındırıcı sayılanlar.
fn known_hosts(rt: &Rt) -> Vec<String> {
    if let Some(st) = &rt.st {
        return st.hosts.clone();
    }
    let mut v: Vec<String> = rt.rec["hostKeys"].as_object().into_iter().flatten().map(|(k, _)| k.clone()).collect();
    for k in ["owner", "keyFrom"] {
        if let Some(f) = rt.rec[k].as_str().filter(|f| valid_fid(f) && !v.iter().any(|x| x == f)) {
            v.push(f.to_string());
        }
    }
    v
}

fn host_iks(rt: &Rt, fid: &str) -> Vec<String> {
    match &rt.st {
        Some(st) => st.keys.get(fid).cloned().unwrap_or_default(),
        None => rt.rec["hostKeys"][fid]["ik"].as_str().map(str::to_string).into_iter().chain(crypto::trusted_iks(fid)).collect(),
    }
}

// Bu sunucunun durumunda kayıtlı olduğum anahtarlar (eski cihaz anahtarı ya da
// hesap anahtarı): hangisi kayıtlıysa ve bu cihazdaysa o kullanılır; diğer
// üyeler yalnızca onu tanır.
fn my_ik(rt: &Rt) -> Option<String> {
    rt.st.as_ref()?.members.get(&me()).map(|m| m.ik.clone()).filter(|k| crypto::holds(k))
}
fn my_ek(rt: &Rt) -> Option<String> {
    rt.st.as_ref()?.members.get(&me()).map(|m| m.ek.clone()).filter(|k| crypto::holds(k))
}

async fn sign_rt(rt: &RtRef, obj: &Value) -> Option<String> {
    let ik = my_ik(&rt.borrow());
    match ik {
        Some(ik) => crypto::sign_as(obj, &ik).await,
        None => crypto::sign(obj).await,
    }
}

async fn pair_key(rt: &RtRef, fid: &str) -> Result<JsValue, JsValue> {
    crypto::public_keys().await;
    let (ek, mine, sid) = {
        let r = rt.borrow();
        (peer_ek(&r, fid).ok_or("no-peer-key")?, my_ek(&r).or_else(crypto::identity_ek).ok_or("no-identity")?, r.rec["gid"].as_str().unwrap_or("").to_string())
    };
    let ck = format!("{sid}|{fid}|{ek}|{mine}");
    if let Some(k) = PAIR_CACHE.with(|c| c.borrow().get(&ck).cloned()) {
        return Ok(k);
    }
    let mut pair = [me(), fid.to_string()];
    pair.sort();
    let k = crypto::pair_key_as(&mine, &ek, &format!("srv-pair|{sid}"), &pair.join("|")).await?;
    PAIR_CACHE.with(|c| c.borrow_mut().insert(ck, k.clone()));
    Ok(k)
}

async fn box_for(rt: &RtRef, fid: &str, inner: &Value) -> Result<Value, JsValue> {
    let (iv, ct) = crypto::encrypt(&pair_key(rt, fid).await?, &inner.to_string()).await?;
    Ok(json!({ "from": me(), "iv": iv, "ct": ct }))
}

async fn unbox(rt: &RtRef, m: &Value) -> Option<Value> {
    let from = m["from"].as_str().filter(|f| valid_fid(f))?;
    let (iv, ct) = (m["iv"].as_str()?, m["ct"].as_str()?);
    let text = crypto::decrypt(&pair_key(rt, from).await.ok()?, iv, ct).await.ok()?;
    serde_json::from_str(&text).ok()
}

async fn send_to(rt: &RtRef, fid: &str, inner: &Value) -> bool {
    let Ok(mut b) = box_for(rt, fid, inner).await else { return false };
    b["k"] = json!("box");
    let topic = to_topic_of(rt, fid);
    publish(rt, &topic, &b, true).await
}

fn can_view(st: &ServerState, fid: &str, ch: &str) -> bool {
    ss::has(ss::channel_perms(st, fid, ch), P::VIEW_CHANNEL)
}

fn restricted(st: Option<&ServerState>, ch: &str) -> bool {
    let Some(st) = st else { return false };
    st.channels.contains_key(ch) && st.members.keys().any(|fid| !can_view(st, fid, ch))
}

fn is_host_rt(rt: &Rt) -> bool {
    rt.st.as_ref().is_some_and(|st| st.hosts.contains(&me()))
}
fn is_member_rt(rt: &Rt) -> bool {
    rt.st.as_ref().is_some_and(|st| st.members.contains_key(&me()))
}

fn online_hosts(rt: &Rt) -> Vec<String> {
    let Some(st) = &rt.st else { return Vec::new() };
    let now = dom::now();
    let me = me();
    let mut list: Vec<String> = st
        .hosts
        .iter()
        .filter(|h| if **h == me { is_host_rt(rt) } else { rt.hosts_seen.get(*h).is_some_and(|s| now - s.at < HOST_STALE) })
        .cloned()
        .collect();
    let owner = st.owner.clone();
    list.sort_by(|a, b| {
        if *a == owner {
            std::cmp::Ordering::Less
        } else if *b == owner {
            std::cmp::Ordering::Greater
        } else {
            a.cmp(b)
        }
    });
    list
}

fn is_online_rt(rt: &Rt) -> bool {
    !online_hosts(rt).is_empty()
}
fn host_rank(rt: &Rt) -> usize {
    online_hosts(rt).iter().position(|h| *h == me()).unwrap_or(99)
}
fn pick_host(rt: &Rt) -> Option<String> {
    let me = me();
    online_hosts(rt).into_iter().find(|h| *h != me)
}

pub fn is_online(sid: &str) -> bool {
    get(sid).is_some_and(|r| is_online_rt(&r.borrow()))
}
pub fn is_host(sid: &str) -> bool {
    get(sid).is_some_and(|r| is_host_rt(&r.borrow()))
}
pub fn online_hosts_of(sid: &str) -> Vec<String> {
    get(sid).map(|r| online_hosts(&r.borrow())).unwrap_or_default()
}

fn events_of(values: &[Value]) -> Vec<SsEvent> {
    values.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()
}

fn derive_rt(rt: &Rt, extra: &[Value]) -> Option<ServerState> {
    let mut evs = events_of(&rt.ctl);
    evs.extend(events_of(extra));
    ss::derive(&evs, rt.rec["genesis"].as_str())
}

async fn activate(rec: Value) -> Result<RtRef, JsValue> {
    let sid = rec["gid"].as_str().unwrap_or("").to_string();
    let old = get(&sid);
    if let Some(o) = &old {
        unsubscribe(o);
        let t = o.borrow().topic.clone();
        BY_TOPIC.with(|b| b.borrow_mut().remove(&t));
    }
    let k = rec["key"].as_str().unwrap_or("").to_string();
    let epoch = rec["epoch"].as_i64().unwrap_or(1);
    let key = crypto::aes_key(&k).await?;
    let topic = crypto::hmac_hex(&k, &format!("srv:v1|{sid}|{epoch}"))[..24].to_string();
    let to_mine = crypto::hmac_hex(&k, &format!("to|{}", me()))[..16].to_string();
    let rt = match old {
        Some(o) => {
            {
                let mut r = o.borrow_mut();
                r.rec = rec;
                r.key = Some(key);
                r.topic = topic.clone();
                r.to_mine = to_mine;
                r.subscribed_host = false;
            }
            o
        }
        None => {
            let boot_keys = rec["hostKeys"].as_object().into_iter().flatten().filter_map(|(f, k)| Some((f.clone(), k["ek"].as_str().filter(|k| ss::valid_key(k))?.to_string()))).collect();
            let rt = Rc::new(RefCell::new(Rt { rec, key: Some(key), topic: topic.clone(), to_mine, boot_keys, live_from: dom::now(), ..Default::default() }));
            SERVERS.with(|s| s.borrow_mut().insert(sid.clone(), rt.clone()));
            let ctl = store::control_of(&sid, f64::NEG_INFINITY).await;
            let newest = store::events_of(&sid, f64::NEG_INFINITY, 1, true).await;
            let count = store::count_of(&sid).await;
            {
                let mut r = rt.borrow_mut();
                r.ctl_ids = ctl.iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
                r.ctl = ctl;
                r.last = newest.first().and_then(|e| e["ts"].as_f64()).unwrap_or(0.0);
                r.count = count;
            }
            rederive(&rt, &[], "load");
            rt
        }
    };
    BY_TOPIC.with(|b| b.borrow_mut().insert(topic, sid));
    subscribe(&rt);
    Ok(rt)
}

fn subscribe(rt: &RtRef) {
    let Some(c) = client() else { return };
    let t = topics(&rt.borrow());
    c.subscribe(&t.ev, 1);
    c.subscribe(&t.eph, 0);
    c.subscribe(&t.to, 1);
    {
        let mut r = rt.borrow_mut();
        r.subscribed_host = false;
        // Bağlantı yokken kaçan mesajlar için kanallar yeniden taranır.
        r.caught.clear();
        r.sub_gen += 1;
    }
    sync_host_role(rt);
    let r2 = rt.clone();
    dom::set_timeout((300.0 + js_sys::Math::random() * 700.0) as i32, move || {
        dom::spawn(async move {
            send_eph(&r2, json!({ "k": "probe" })).await;
        })
    });
}

fn unsubscribe(rt: &RtRef) {
    let Some(c) = client() else { return };
    let (t, subs) = {
        let mut r = rt.borrow_mut();
        r.subscribed_host = false;
        (topics(&r), std::mem::take(&mut r.inv_subs))
    };
    for x in [t.ev, t.eph, t.to, t.sub] {
        c.unsubscribe(&x);
    }
    for topic in subs {
        c.unsubscribe(&topic);
        INV_TOPICS.with(|i| i.borrow_mut().remove(&topic));
    }
}

fn sync_host_role(rt: &RtRef) {
    let Some(c) = client() else { return };
    let (host, subscribed, sub) = {
        let r = rt.borrow();
        (is_host_rt(&r), r.subscribed_host, topics(&r).sub)
    };
    if host && !subscribed {
        c.subscribe(&sub, 1);
        rt.borrow_mut().subscribed_host = true;
        let r2 = rt.clone();
        dom::set_timeout(200, move || dom::spawn(async move { send_host_hb(&r2).await }));
    } else if !host && subscribed {
        c.unsubscribe(&sub);
        rt.borrow_mut().subscribed_host = false;
    }
    let r2 = rt.clone();
    dom::spawn(async move { refresh_invite_subs(&r2).await });
}

async fn refresh_invite_subs(rt: &RtRef) {
    let Some(c) = client() else { return };
    let mut want = HashSet::new();
    let (host, sid, invites) = {
        let r = rt.borrow();
        let inv: Vec<String> = r.st.as_ref().map(|st| ss::live_invites(st, dom::now()).iter().map(|i| i.code.clone()).collect()).unwrap_or_default();
        (is_host_rt(&r), r.rec["gid"].as_str().unwrap_or("").to_string(), inv)
    };
    if host {
        for code in invites {
            let (topic, key) = invite_material(&code);
            want.insert(topic.clone());
            if let Ok(k) = crypto::aes_key_bytes(&key).await {
                INV_TOPICS.with(|i| i.borrow_mut().insert(topic.clone(), Rc::new(InvTopic { sid: sid.clone(), code: code.clone(), key: k })));
            }
            if rt.borrow_mut().inv_subs.insert(topic.clone()) {
                let (tx, rx) = crate::modals::futures_oneshot::<()>();
                let tx = Rc::new(RefCell::new(Some(tx)));
                let t2 = tx.clone();
                c.subscribe_cb(&topic, 1, Some(move |_| {
                    if let Some(f) = t2.borrow_mut().take() {
                        f(())
                    }
                }));
                dom::set_timeout(5000, move || {
                    if let Some(f) = tx.borrow_mut().take() {
                        f(())
                    }
                });
                rx.await;
            }
        }
    }
    let stale: Vec<String> = rt.borrow().inv_subs.iter().filter(|t| !want.contains(*t)).cloned().collect();
    for topic in stale {
        c.unsubscribe(&topic);
        rt.borrow_mut().inv_subs.remove(&topic);
        INV_TOPICS.with(|i| i.borrow_mut().remove(&topic));
    }
}

async fn save_rec(rt: &RtRef) {
    let rec = rt.borrow().rec.clone();
    let _ = store::put_space(&rec).await;
}

async fn publish(rt: &RtRef, topic: &str, inner: &Value, qos1: bool) -> bool {
    let Some(c) = client() else { return false };
    let (key, epoch) = {
        let r = rt.borrow();
        (r.key.clone(), r.rec["epoch"].as_i64().unwrap_or(1))
    };
    let Some(key) = key else { return false };
    let Ok((iv, ct)) = crypto::encrypt(&key, &inner.to_string()).await else { return false };
    let body = json!({ "v": 1, "e": epoch, "iv": iv, "ct": ct }).to_string();
    if body.len() > 62_000 {
        return false;
    }
    c.publish(topic, &body, if qos1 { PubOpts::QOS1 } else { PubOpts::default() });
    true
}

async fn send_eph(rt: &RtRef, mut inner: Value) -> bool {
    inner["fid"] = json!(me());
    // Barındırıcılar birbirinin (aynı hesap da olsa) işaretini ayırt etsin.
    if matches!(inner["k"].as_str(), Some("hhb" | "probe" | "creq" | "hsreq")) && is_host_rt(&rt.borrow()) {
        inner["dev"] = json!(DEVICE.with(|d| d.clone()));
    }
    let t = topics(&rt.borrow()).eph;
    publish(rt, &t, &inner, false).await
}

async fn send_chunks(rt: &RtRef, fid: &str, k: &str, events: Vec<Value>, extra: Value) {
    let msg = |events: &[Value], done: bool| {
        let mut m = json!({ "k": k, "events": events, "done": done });
        for (a, b) in extra.as_object().into_iter().flatten() {
            m[a] = b.clone();
        }
        m
    };
    let mut parts = chunk_events(events, CHUNK_BYTES);
    if parts.is_empty() {
        send_to(rt, fid, &msg(&[], true)).await;
        return;
    }
    while let Some(mut part) = parts.pop_front() {
        let last = parts.is_empty();
        if !send_to(rt, fid, &msg(&part, last)).await {
            if client().is_none() {
                return;
            }
            if part.len() > 1 {
                let tail = part.split_off(part.len() / 2);
                parts.push_front(tail);
                parts.push_front(part);
                continue;
            }
            // Kutuya sığmayan tek olay (ör. büyük simge) herkesin zaten
            // görebildiği türdense tek kat şifreli ana konudan gider.
            let open = part[0]["ch"].as_str().is_none_or(|c| !restricted(rt.borrow().st.as_ref(), c));
            if open {
                let t = topics(&rt.borrow()).ev;
                publish(rt, &t, &json!({ "k": "ev", "r": part[0] }), true).await;
            }
            if last {
                send_to(rt, fid, &msg(&[], true)).await;
            }
        }
        if !last {
            dom::sleep(60).await;
        }
    }
}

fn valid_shape(r: &Value) -> bool {
    r["id"].as_str().is_some_and(|i| i.len() <= 64)
        && r["gid"].is_string()
        && r["author"].as_str().is_some_and(valid_fid)
        && r["type"].as_str().is_some_and(|t| t.len() <= 32)
        && r["ts"].as_f64().is_some_and(f64::is_finite)
        && r["sig"].as_str().is_some_and(|s| s.len() < 200)
        && r["body"].is_object()
        && (r.get("ch").is_none() || r["ch"].as_str().is_some_and(|c| c.len() <= 40))
}

async fn verify_any(keys: &[String], obj: &Value, sig: &str) -> bool {
    for k in keys {
        if !k.is_empty() && crypto::verify(k, obj, sig).await {
            return true;
        }
    }
    false
}

enum Verdict {
    Ok,
    Bad,
    Later,
}

/// Author signature + host countersignature (`acc`).
async fn verify_record(rt: &RtRef, r: &Value, st: Option<&ServerState>) -> Verdict {
    let acc = &r["acc"];
    let (Some(h), Some(hs), Some(at)) = (acc["h"].as_str().filter(|h| valid_fid(h)), acc["hs"].as_str(), acc["at"].as_f64()) else { return Verdict::Bad };
    let ty = r["type"].as_str().unwrap_or("");
    let author = r["author"].as_str().unwrap_or("");
    let author_keys: Vec<String> = match ty {
        "srv.create" => {
            if r["id"] != rt.borrow().rec["genesis"] {
                return Verdict::Bad;
            }
            vec![r["body"]["member"]["ik"].as_str().unwrap_or("").into()]
        }
        "member.join" => vec![r["body"]["ik"].as_str().unwrap_or("").into()],
        _ => match st.and_then(|s| s.keys.get(author)) {
            Some(k) => k.clone(),
            None => return Verdict::Later,
        },
    };
    let mut ev = r.clone();
    let sig = ev.as_object_mut().and_then(|o| {
        o.remove("acc");
        o.remove("sig")
    });
    let sig = sig.and_then(|s| s.as_str().map(str::to_string)).unwrap_or_default();
    if !verify_any(&author_keys, &ev, &sig).await {
        return Verdict::Bad;
    }
    let host_keys: Vec<String> = if ty == "srv.create" {
        if h == author {
            author_keys
        } else {
            return Verdict::Later;
        }
    } else {
        match st {
            Some(s) if s.ever_hosts.iter().any(|x| x == h) => match s.keys.get(h) {
                Some(k) => k.clone(),
                None => return Verdict::Later,
            },
            _ => return Verdict::Later,
        }
    };
    if verify_any(&host_keys, &json!({ "id": r["id"], "a": sig, "h": h, "at": at }), hs).await {
        Verdict::Ok
    } else {
        Verdict::Bad
    }
}

async fn ingest(rt: &RtRef, records: Vec<Value>, source: &str) -> Vec<Value> {
    let now = dom::now();
    let sid = sid_of(rt);
    let list: Vec<Value> = records.into_iter().filter(valid_shape).filter(|r| r["gid"] == sid.as_str() && r["ts"].as_f64().unwrap_or(0.0) <= now + SKEW).collect();
    let (ctl_new, msg_new): (Vec<Value>, Vec<Value>) = {
        let r = rt.borrow();
        (
            list.iter().filter(|x| ss::is_control(x["type"].as_str().unwrap_or("")) && !r.ctl_ids.contains(x["id"].as_str().unwrap_or(""))).cloned().collect(),
            list.iter().filter(|x| ss::is_message(x["type"].as_str().unwrap_or(""))).cloned().collect(),
        )
    };
    for x in &list {
        let id = x["id"].as_str().unwrap_or("");
        if rt.borrow().ctl_ids.contains(id) {
            resolve_pending(rt, id, x.clone());
        }
    }
    let ctl_added = if ctl_new.is_empty() { vec![] } else { ingest_control(rt, ctl_new, source).await };
    let msg_added = if msg_new.is_empty() { vec![] } else { ingest_messages(rt, msg_new, source).await };
    for r in &ctl_added {
        resolve_pending(rt, r["id"].as_str().unwrap_or(""), r.clone());
    }
    ctl_added.into_iter().chain(msg_added).collect()
}

async fn ingest_control(rt: &RtRef, cands: Vec<Value>, source: &str) -> Vec<Value> {
    let now = dom::now();
    let mut seen = HashSet::new();
    let orphans: Vec<Value> = std::mem::take(&mut rt.borrow_mut().orphans).into_iter().filter(|(_, at)| now - at < 600_000.0).map(|(r, _)| r).collect();
    let mut pending: Vec<Value> = cands
        .into_iter()
        .chain(orphans)
        .filter(|r| {
            let id = r["id"].as_str().unwrap_or("").to_string();
            !rt.borrow().ctl_ids.contains(&id) && seen.insert(id)
        })
        .collect();
    let mut accepted: Vec<Value> = Vec::new();
    let mut progress = true;
    while !pending.is_empty() && progress {
        progress = false;
        let st = if accepted.is_empty() { rt.borrow().st.clone() } else { derive_rt(&rt.borrow(), &accepted) };
        let mut next = Vec::new();
        for r in pending {
            let v = if source == "local" { Verdict::Ok } else { verify_record(rt, &r, st.as_ref()).await };
            match v {
                Verdict::Ok => {
                    accepted.push(r);
                    progress = true;
                }
                Verdict::Later => next.push(r),
                Verdict::Bad => {}
            }
        }
        pending = next;
    }
    rt.borrow_mut().orphans.extend(pending.into_iter().map(|r| (r, now)));
    if accepted.is_empty() {
        return Vec::new();
    }
    let added = store::add_control(accepted).await;
    {
        let mut r = rt.borrow_mut();
        for a in &added {
            r.ctl_ids.insert(a["id"].as_str().unwrap_or("").into());
            r.ctl.push(a.clone());
        }
    }
    if !added.is_empty() {
        rederive(rt, &added, source);
        let retry = std::mem::take(&mut rt.borrow_mut().msg_orphans);
        if !retry.is_empty() {
            let r2 = rt.clone();
            dom::set_timeout(0, move || {
                dom::spawn(async move {
                    ingest_messages(&r2, retry, "live").await;
                })
            });
        }
    }
    added
}

fn mentions_me(rt: &Rt, r: &Value) -> bool {
    let name = state::my_name();
    let Some(text) = r["body"]["text"].as_str() else { return false };
    if name.is_empty() {
        return false;
    }
    let low = text.to_lowercase();
    if low.contains(&format!("@{}", name.to_lowercase())) {
        return true;
    }
    let can_ping_all = rt.st.as_ref().is_some_and(|st| ss::has(ss::base_perms(st, r["author"].as_str().unwrap_or("")), P::MANAGE_SERVER));
    can_ping_all && (low.contains("@everyone") || low.contains("@herkes"))
}

async fn ingest_messages(rt: &RtRef, mut recs: Vec<Value>, source: &str) -> Vec<Value> {
    let Some(st) = rt.borrow().st.clone() else {
        request_ctl(rt, None);
        return Vec::new();
    };
    let me = me();
    let host = is_host_rt(&rt.borrow());
    let mut accepted = Vec::new();
    let mut need_ctl = false;
    recs.sort_by(|a, b| a["ts"].as_f64().unwrap_or(0.0).total_cmp(&b["ts"].as_f64().unwrap_or(0.0)));
    for r in recs {
        let Some(ch) = r["ch"].as_str().map(str::to_string) else { continue };
        if !host && st.channels.contains_key(&ch) && !can_view(&st, &me, &ch) {
            continue;
        }
        let id = r["id"].as_str().unwrap_or("").to_string();
        if store::has_event(&id).await {
            resolve_pending(rt, &id, r.clone());
            continue;
        }
        if source != "local" {
            match verify_record(rt, &r, Some(&st)).await {
                Verdict::Ok => {}
                Verdict::Later => {
                    need_ctl = true;
                    if rt.borrow().msg_orphans.len() < 200 {
                        rt.borrow_mut().msg_orphans.push(r);
                    }
                    continue;
                }
                Verdict::Bad => continue,
            }
            if source == "live" {
                let target = if r["type"] == "msg" { None } else { store::get_event(r["body"]["target"].as_str().unwrap_or("")).await };
                let ev: Option<SsEvent> = serde_json::from_value(r.clone()).ok();
                let tev: Option<SsEvent> = target.as_ref().and_then(|t| serde_json::from_value(t.clone()).ok());
                if let Some(ev) = ev {
                    let chk = ss::check_message(Some(&st), &ev, &ss::MsgCtx { target: tev.as_ref(), ..Default::default() });
                    if !chk.ok && !(chk.reason == "target" || (chk.reason == "perm" && target.is_none() && r["type"] != "react")) {
                        continue;
                    }
                }
            }
        }
        accepted.push(r);
    }
    if need_ctl {
        request_ctl(rt, None);
    }
    if accepted.is_empty() {
        return Vec::new();
    }
    let added = store::add_events(accepted).await;
    let sid = sid_of(rt);
    let viewing = crate::space::server_view::viewing_channel(&sid);
    let mut unread_changed = false;
    for r in &added {
        let ts = r["ts"].as_f64().unwrap_or(0.0);
        let ch = r["ch"].as_str().unwrap_or("").to_string();
        let author = r["author"].as_str().unwrap_or("").to_string();
        {
            let mut x = rt.borrow_mut();
            if ts > x.last {
                x.last = ts;
            }
            x.count += 1;
            if x.caught.contains(&ch) && ts > num(&x.rec["full"][&ch]) {
                x.rec["full"][&ch] = json!(ts);
            }
        }
        if r["type"] == "msg" {
            {
                let mut x = rt.borrow_mut();
                let key = format!("{ch}|{author}");
                if x.last_msg_at.get(&key).is_none_or(|v| *v < ts) {
                    x.last_msg_at.insert(key, ts);
                }
            }
            if author != me && source != "sync-old" && !leaving(&rt.borrow()) {
                crate::shell::typing::remote_stopped(&format!("srv:{sid}:{ch}"), &author);
                let joined = st.members.get(&me).map(|m| m.joined_at).unwrap_or(0.0);
                let read_at = rt.borrow().rec["readAt"][&ch].as_f64().unwrap_or(joined);
                if ts > read_at && viewing.as_deref() != Some(ch.as_str()) {
                    let mentioned = mentions_me(&rt.borrow(), r);
                    {
                        let mut x = rt.borrow_mut();
                        if !x.rec["unread"].is_object() {
                            x.rec["unread"] = json!({});
                        }
                        let n = x.rec["unread"][&ch].as_u64().unwrap_or(0) + 1;
                        x.rec["unread"][&ch] = json!(n);
                        if mentioned {
                            if !x.rec["mentions"].is_object() {
                                x.rec["mentions"] = json!({});
                            }
                            let n = x.rec["mentions"][&ch].as_u64().unwrap_or(0) + 1;
                            x.rec["mentions"][&ch] = json!(n);
                        }
                    }
                    if mentioned && source == "live" && !crate::shell::status::is_dnd() {
                        let chn = st.channels.get(&ch).map(|c| c.name.clone()).unwrap_or_default();
                        let text: String = r["body"]["text"].as_str().unwrap_or("").chars().take(80).collect();
                        toast::info(&format!("{} → {} #{chn}: {text}", member_name_rt(&rt.borrow(), &author), st.name));
                    }
                    unread_changed = true;
                }
            }
        }
        resolve_pending(rt, r["id"].as_str().unwrap_or(""), r.clone());
    }
    if unread_changed || !added.is_empty() {
        save_rec(rt).await;
    }
    let (count, cap) = {
        let x = rt.borrow();
        (x.count, if is_host_rt(&x) { HOST_CAP } else { MEMBER_CAP })
    };
    if count > cap + 500 {
        let (r2, s2) = (rt.clone(), sid.clone());
        dom::spawn(async move {
            let n = store::prune(&s2, cap).await;
            let mut x = r2.borrow_mut();
            x.count = x.count.saturating_sub(n);
        });
    }
    let chs: HashSet<String> = added.iter().filter_map(|r| r["ch"].as_str().map(str::to_string)).collect();
    emit("ts:server", json!({ "sid": sid, "added": added, "chs": chs.into_iter().collect::<Vec<_>>() }));
    added
}

fn rederive(rt: &RtRef, added: &[Value], source: &str) {
    let prev_host = is_host_rt(&rt.borrow());
    let st = derive_rt(&rt.borrow(), &[]);
    rt.borrow_mut().st = st.clone();
    let sid = sid_of(rt);
    if let Some(st) = &st {
        {
            let mut x = rt.borrow_mut();
            x.rec["name"] = json!(st.name);
            x.rec["icon"] = json!(st.icon);
            x.rec["owner"] = json!(st.owner);
            x.rec["cn"] = json!(x.ctl.len());
            // Yedekten dönen cihaz günlüğü ancak barındırıcı anahtarıyla alabilir.
            let keys: serde_json::Map<String, Value> = st.hosts.iter().filter_map(|h| st.members.get(h)).map(|m| (m.fid.clone(), json!({ "ik": m.ik, "ek": m.ek }))).collect();
            x.rec["hostKeys"] = Value::Object(keys);
        }
        if source != "load" {
            let r2 = rt.clone();
            dom::spawn(async move { save_rec(&r2).await });
        }
        if st.deleted {
            remove_local(rt, "deleted");
            return;
        }
        let me = me();
        let fresh = source == "live" || source == "local";
        if let Some(mine) = st.former.get(&me) {
            let joined = rt.borrow().rec["joinedAt"].as_f64().unwrap_or(0.0);
            // "leave": başka bilgisayarımdan ayrıldım.
            if fresh && !st.members.contains_key(&me) && mine.left_at >= joined - SKEW {
                remove_local(rt, if mine.reason == "leave" { "left" } else { &mine.reason });
                return;
            }
        }
        if st.host_offers.contains(&me) && source != "load" {
            emit("ts:server-host-offer", json!({ "sid": sid }));
        }
    }
    let now_host = is_host_rt(&rt.borrow());
    if prev_host != now_host || now_host {
        sync_host_role(rt);
    }
    if !prev_host && now_host && source != "load" {
        let r2 = rt.clone();
        dom::set_timeout(1500, move || request_host_sync(&r2, None, 0.0, SYNC_LEVELS - 1, true));
    }
    if now_host && source != "load" {
        schedule_directory(rt);
    }
    emit("ts:server", json!({ "sid": sid, "ctl": true, "added": added }));
}

/// Signs and submits an event; resolves once a host accepted it.
pub async fn submit(sid: &str, ty: &str, body: Value, ch: Option<&str>) -> Result<Value, SubmitError> {
    let rt = get(sid).ok_or_else(|| SubmitError::new("no-server"))?;
    if rt.borrow().st.is_none() {
        return Err(SubmitError::new("no-server"));
    }
    if !is_online_rt(&rt.borrow()) {
        return Err(SubmitError::new("offline"));
    }
    crypto::public_keys().await;
    let last = if ss::is_control(ty) { rt.borrow().st.as_ref().map_or(0.0, |s| s.last) } else { 0.0 };
    let mut ev = json!({ "id": util::uuid(), "gid": sid, "author": me(), "type": ty, "body": body, "ts": control_ts(dom::now(), last, SKEW) });
    if let Some(c) = ch {
        ev["ch"] = json!(c);
    }
    let sig = sign_rt(&rt, &ev).await.ok_or_else(|| SubmitError::new("sig"))?;
    let mut r = ev;
    r["sig"] = json!(sig);
    if is_host_rt(&rt.borrow()) {
        return host_accept(&rt, r, "self").await;
    }
    let id = r["id"].as_str().unwrap_or("").to_string();
    let (tx, rx) = crate::modals::futures_oneshot::<Result<Value, SubmitError>>();
    rt.borrow_mut().pending.insert(id.clone(), Pending { r, tries: 0, done: Some(Box::new(tx)), ch: ch.map(str::to_string), timer: 0 });
    attempt_submit(&rt, &id);
    emit("ts:server", json!({ "sid": sid, "pending": true, "chs": [ch] }));
    rx.await.unwrap_or_else(|| Err(SubmitError::new("gone")))
}

fn attempt_submit(rt: &RtRef, id: &str) {
    let sid = sid_of(rt);
    let (r, ch, give_up) = {
        let mut x = rt.borrow_mut();
        let Some(p) = x.pending.get_mut(id) else { return };
        if p.tries >= SUB_TRIES {
            (p.r.clone(), p.ch.clone(), true)
        } else {
            p.tries += 1;
            (p.r.clone(), p.ch.clone(), false)
        }
    };
    if give_up {
        let p = rt.borrow_mut().pending.remove(id);
        emit("ts:server", json!({ "sid": sid, "pending": true, "chs": [ch] }));
        if let Some(f) = p.and_then(|p| p.done) {
            f(Err(SubmitError::new("timeout")));
        }
        return;
    }
    let restricted_ch = r["ch"].as_str().is_some_and(|c| restricted(rt.borrow().st.as_ref(), c));
    let r2 = rt.clone();
    dom::spawn(async move {
        if restricted_ch {
            let me = me();
            let hosts: Vec<String> = online_hosts(&r2.borrow()).into_iter().filter(|h| *h != me).collect();
            for h in hosts {
                if let Ok(mut b) = box_for(&r2, &h, &r).await {
                    b["k"] = json!("psub");
                    b["to"] = json!(h);
                    let t = topics(&r2.borrow()).sub;
                    publish(&r2, &t, &b, true).await;
                }
            }
        } else {
            let t = topics(&r2.borrow()).sub;
            publish(&r2, &t, &json!({ "k": "sub", "r": r }), true).await;
        }
    });
    let (r3, id2) = (rt.clone(), id.to_string());
    let timer = dom::set_timeout(SUB_TIMEOUT, move || attempt_submit(&r3, &id2));
    if let Some(p) = rt.borrow_mut().pending.get_mut(id) {
        p.timer = timer;
    }
}

fn resolve_pending(rt: &RtRef, id: &str, rec: Value) {
    let p = rt.borrow_mut().pending.remove(id);
    if let Some(p) = p {
        dom::clear_timeout(p.timer);
        if let Some(f) = p.done {
            f(Ok(rec));
        }
    }
}

pub fn pending_for(sid: &str, ch: &str) -> Vec<Value> {
    get(sid).map(|rt| rt.borrow().pending.values().filter(|p| p.ch.as_deref() == Some(ch) && p.r["type"] == "msg").map(|p| p.r.clone()).collect()).unwrap_or_default()
}

async fn last_msg_time(rt: &RtRef, ch: &str, fid: &str) -> f64 {
    let key = format!("{ch}|{fid}");
    if let Some(v) = rt.borrow().last_msg_at.get(&key) {
        return *v;
    }
    let sid = sid_of(rt);
    let recent = store::channel_events(&sid, ch, f64::INFINITY, f64::NEG_INFINITY, 200, true).await;
    let at = recent.iter().filter(|e| e["type"] == "msg" && e["author"] == fid).last().and_then(|e| e["ts"].as_f64()).unwrap_or(0.0);
    rt.borrow_mut().last_msg_at.insert(key, at);
    at
}

async fn host_accept(rt: &RtRef, r: Value, source: &str) -> Result<Value, SubmitError> {
    let sid = sid_of(rt);
    if !is_host_rt(&rt.borrow()) || !valid_shape(&r) || r["gid"] != sid.as_str() {
        return Err(SubmitError::new("shape"));
    }
    let now = dom::now();
    if (r["ts"].as_f64().unwrap_or(0.0) - now).abs() > SKEW {
        return Err(SubmitError::new("clock"));
    }
    let ty = r["type"].as_str().unwrap_or("").to_string();
    let id = r["id"].as_str().unwrap_or("").to_string();
    let is_ctl = ss::is_control(&ty);
    if !is_ctl && !ss::is_message(&ty) {
        return Err(SubmitError::new("type"));
    }
    let existing = if is_ctl { rt.borrow().ctl.iter().find(|x| x["id"] == id.as_str()).cloned() } else { store::get_event(&id).await };
    if let Some(ex) = existing {
        if source == "sub" {
            let restricted_ch = ex["ch"].as_str().is_some_and(|c| restricted(rt.borrow().st.as_ref(), c));
            if restricted_ch {
                send_to(rt, ex["author"].as_str().unwrap_or(""), &json!({ "k": "pev", "r": ex })).await;
            } else {
                let t = topics(&rt.borrow()).ev;
                publish(rt, &t, &json!({ "k": "ev", "r": ex }), true).await;
            }
        }
        return Ok(ex);
    }
    let st = rt.borrow().st.clone().ok_or_else(|| SubmitError::new("shape"))?;
    let author = r["author"].as_str().unwrap_or("").to_string();
    if source != "self" {
        let keys: Vec<String> = if ty == "member.join" { vec![r["body"]["ik"].as_str().unwrap_or("").into()] } else { st.keys.get(&author).cloned().unwrap_or_default() };
        let mut ev = r.clone();
        let sig = ev.as_object_mut().and_then(|o| {
            o.remove("acc");
            o.remove("sig")
        });
        if !verify_any(&keys, &ev, sig.as_ref().and_then(|s| s.as_str()).unwrap_or("")).await {
            return Err(SubmitError::new("sig"));
        }
    }
    if is_ctl {
        if ty == "srv.create" {
            return Err(SubmitError::new("type"));
        }
        let mut trial_ev = r.clone();
        trial_ev["acc"] = json!({ "h": me(), "at": now });
        let trial = derive_rt(&rt.borrow(), &[trial_ev]);
        if trial.as_ref().is_none_or(|t| t.rejected.contains(&id)) {
            let reason = if ty == "member.join" {
                if st.bans.contains_key(&author) {
                    "banned"
                } else if ss::invite_usable(&st, r["body"]["inv"].as_str().unwrap_or(""), now) {
                    "perm"
                } else {
                    "invite"
                }
            } else {
                "perm"
            };
            return Err(SubmitError::new(reason));
        }
    } else {
        let Some(ch) = r["ch"].as_str() else { return Err(SubmitError::new("shape")) };
        let target = if ty == "msg" { None } else { store::get_event(r["body"]["target"].as_str().unwrap_or("")).await };
        let last_at = if ty == "msg" { last_msg_time(rt, ch, &author).await } else { 0.0 };
        let ev: SsEvent = serde_json::from_value(r.clone()).map_err(|_| SubmitError::new("shape"))?;
        let tev: Option<SsEvent> = target.and_then(|t| serde_json::from_value(t).ok());
        let chk = ss::check_message(Some(&st), &ev, &ss::MsgCtx { now: Some(now), last_msg_at: Some(last_at), target: tev.as_ref() });
        if !chk.ok {
            return Err(SubmitError { reason: chk.reason.into(), wait: chk.wait });
        }
    }
    if source == "sub" || source == "invite" {
        let rank = host_rank(&rt.borrow());
        if rank > 0 {
            dom::sleep((rank.min(4) * 700) as i32).await;
            let done = if is_ctl { rt.borrow().ctl.iter().find(|x| x["id"] == id.as_str()).cloned() } else { store::get_event(&id).await };
            if let Some(d) = done {
                return Ok(d);
            }
        }
    }
    let at = dom::now() as i64;
    let hs = sign_rt(rt, &json!({ "id": id, "a": r["sig"], "h": me(), "at": at })).await.ok_or_else(|| SubmitError::new("sig"))?;
    let mut rec = r.clone();
    rec["acc"] = json!({ "h": me(), "at": at, "hs": hs });
    ingest(rt, vec![rec.clone()], "local").await;
    let restricted_ch = rec["ch"].as_str().is_some_and(|c| restricted(rt.borrow().st.as_ref(), c));
    if restricted_ch {
        deliver_private(rt, &rec).await;
    } else {
        let t = topics(&rt.borrow()).ev;
        publish(rt, &t, &json!({ "k": "ev", "r": rec }), true).await;
    }
    if ty == "member.kick" || ty == "ban.add" {
        schedule_rotate(rt);
    }
    Ok(rec)
}

async fn deliver_private(rt: &RtRef, rec: &Value) {
    let now = dom::now();
    let mut to: Vec<String> = vec![rec["author"].as_str().unwrap_or("").into()];
    {
        let x = rt.borrow();
        to.extend(online_hosts(&x));
        to.extend(x.members_seen.iter().filter(|(_, v)| now - v.at < MEMBER_STALE).map(|(k, _)| k.clone()));
    }
    let me = me();
    let mut seen = HashSet::new();
    let ch = rec["ch"].as_str().unwrap_or("").to_string();
    for fid in to {
        if fid == me || !seen.insert(fid.clone()) {
            continue;
        }
        let ok = rt.borrow().st.as_ref().is_some_and(|st| st.members.contains_key(&fid) && (st.hosts.contains(&fid) || can_view(st, &fid, &ch)));
        if ok {
            send_to(rt, &fid, &json!({ "k": "pev", "r": rec })).await;
        }
    }
}

async fn on_submission(rt: &RtRef, r: Value) {
    let author = r["author"].as_str().unwrap_or("").to_string();
    let id = r["id"].clone();
    if let Err(e) = host_accept(rt, r, "sub").await {
        if valid_fid(&author) && e.reason != "shape" && host_rank(&rt.borrow()) == 0 {
            send_to(rt, &author, &json!({ "k": "rej", "id": id, "reason": e.reason, "wait": e.wait })).await;
        }
    }
}

pub fn on_mqtt(topic: &str, payload: &mqtt::Payload) {
    let text = mqtt::payload_str(payload);
    let topic = topic.to_string();
    dom::spawn(async move { on_mqtt_async(&topic, text).await });
}

async fn on_mqtt_async(topic: &str, text: String) {
    if topic.starts_with("teamsync/inv/") {
        return on_invite(topic, text).await;
    }
    if topic.starts_with("teamsync/dir/") {
        return on_dir(topic, &text).await;
    }
    let parts: Vec<&str> = topic.split('/').collect();
    if parts.len() < 4 {
        return;
    }
    let Some(sid) = BY_TOPIC.with(|b| b.borrow().get(parts[2]).cloned()) else { return };
    let Some(rt) = get(&sid) else { return };
    let Ok(env) = serde_json::from_str::<Value>(&text) else { return };
    let (key, epoch) = {
        let r = rt.borrow();
        (r.key.clone(), r.rec["epoch"].as_i64().unwrap_or(1))
    };
    if env["v"] != 1 || env["e"].as_i64() != Some(epoch) {
        return;
    }
    let Some(key) = key else { return };
    let Ok(plain) = crypto::decrypt(&key, env["iv"].as_str().unwrap_or(""), env["ct"].as_str().unwrap_or("")).await else { return };
    let Ok(inner) = serde_json::from_str::<Value>(&plain) else { return };
    if !inner.is_object() {
        return;
    }
    let host = is_host_rt(&rt.borrow());
    match (parts[3], inner["k"].as_str().unwrap_or("")) {
        ("ev", "ev") => {
            ingest(&rt, vec![inner["r"].clone()], "live").await;
        }
        ("sub", "sub") if host => on_submission(&rt, inner["r"].clone()).await,
        ("sub", "psub") if host && inner["to"] == me().as_str() => {
            if let Some(r) = unbox(&rt, &inner).await {
                if r["author"] == inner["from"] {
                    on_submission(&rt, r).await;
                }
            }
        }
        ("eph", _) => on_eph(&rt, &inner),
        ("to", _) => on_direct(&rt, &inner).await,
        _ => {}
    }
}

fn note_presence(rt: &RtRef) {
    if rt.borrow().presence_timer != 0 {
        return;
    }
    let r2 = rt.clone();
    let t = dom::set_timeout(800, move || {
        r2.borrow_mut().presence_timer = 0;
        emit("ts:server-presence", json!({ "sid": sid_of(&r2) }));
    });
    rt.borrow_mut().presence_timer = t;
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0.0)
}

/// Hesabım başka bir bilgisayarda da barındırıcı: iki kopya birbirini tamamlar.
fn on_own_eph(rt: &RtRef, me: &str, m: &Value) {
    let other = m["dev"].as_str().is_some_and(|d| DEVICE.with(|x| x != d));
    if !other || !is_host_rt(&rt.borrow()) {
        return;
    }
    let r2 = rt.clone();
    let for_me = m["to"] == me;
    match m["k"].as_str() {
        Some("hhb") => {
            let behind = {
                let r = rt.borrow();
                num(&m["cn"]) > r.ctl.len() as f64 || num(&m["clast"]) > r.st.as_ref().map_or(0.0, |s| s.last)
            };
            if behind {
                request_ctl(rt, Some(me));
            }
            compare_host(rt, me, num(&m["n"]), num(&m["last"]));
        }
        Some("probe") => {
            dom::set_timeout((100.0 + js_sys::Math::random() * 800.0) as i32, move || dom::spawn(async move { send_host_hb(&r2).await }));
        }
        Some("creq") if for_me => {
            let me = me.to_string();
            dom::spawn(async move { serve_ctl(&r2, &me).await });
        }
        Some("hsreq") if for_me => {
            let (me, since) = (me.to_string(), num(&m["since"]));
            dom::spawn(async move { serve_host_sync(&r2, &me, since).await });
        }
        _ => {}
    }
}

/// Öbür barındırıcının sayıları benimkinden ilerideyse eksikler istenir. Bir
/// barındırıcı bu oturumda ilk kez görüldüyse sayılar eşit olsa da son 24 saat
/// karşılaştırılır (ikisi ayrı ayrı çevrimiçiyken farklı mesajlar almış olabilir).
fn compare_host(rt: &RtRef, fid: &str, their_n: f64, their_last: f64) {
    let level = {
        let mut r = rt.borrow_mut();
        let first = r.met_hosts.insert(fid.to_string());
        let diff = (their_n - r.count as f64).max(0.0);
        let known = num(&r.rec["hostGap"][fid]);
        if diff < known {
            r.rec["hostGap"][fid] = json!(diff);
        }
        if r.last == 0.0 && their_n > 0.0 {
            Some(SYNC_LEVELS - 1)
        } else if first && their_n > 0.0 {
            Some(1)
        } else if their_last > r.last || diff > known.min(diff) {
            Some(0)
        } else {
            None
        }
    };
    if let Some(level) = level {
        request_host_sync(rt, Some(fid), their_n, level, false);
    }
}

/// `hsres` bitti: hâlâ eksik varsa pencere genişler; tüm geçmişe bakıldığı
/// hâlde kapanmayan fark not edilir, yalnızca büyürse yeniden sorulur.
fn continue_host_sync(rt: &RtRef, from: &str) {
    let next = {
        let mut r = rt.borrow_mut();
        let hs = r.host_sync.clone();
        let missing = hs.their_n - r.count as f64;
        if hs.from != from || missing <= num(&r.rec["hostGap"][from]) {
            None
        } else if hs.level + 1 < SYNC_LEVELS {
            Some(HostSync { level: hs.level + 1, ..hs })
        } else {
            if !r.rec["hostGap"].is_object() {
                r.rec["hostGap"] = json!({});
            }
            r.rec["hostGap"][from] = json!(missing);
            None
        }
    };
    if let Some(n) = next {
        request_host_sync(rt, Some(&n.from), n.their_n, n.level, true);
    }
}

fn on_eph(rt: &RtRef, m: &Value) {
    let Some(fid) = m["fid"].as_str().filter(|f| valid_fid(f)).map(str::to_string) else { return };
    let me = me();
    if fid == me {
        on_own_eph(rt, &me, m);
        return;
    }
    let k = m["k"].as_str().unwrap_or("").to_string();
    let sid = sid_of(rt);
    let (has_st, is_member) = {
        let r = rt.borrow();
        (r.st.is_some(), r.st.as_ref().is_some_and(|s| s.members.contains_key(&fid)))
    };
    if !has_st {
        if k == "hhb" && peer_ek(&rt.borrow(), &fid).is_some() {
            request_ctl(rt, Some(&fid));
        }
        return;
    }
    if !is_member {
        if k == "hhb" {
            request_ctl(rt, None);
        }
        return;
    }
    if k == "bye" {
        {
            let mut r = rt.borrow_mut();
            r.hosts_seen.remove(&fid);
            r.members_seen.remove(&fid);
            for map in r.voice.values_mut() {
                map.remove(&fid);
            }
        }
        note_presence(rt);
        emit("ts:server-voice", json!({ "sid": sid }));
        emit("ts:servers", json!({ "sid": sid }));
        return;
    }
    let now = dom::now();
    let av = m["av"].as_str().map(crate::shell::profile::safe_media).unwrap_or_default();
    let prev = rt.borrow().members_seen.get(&fid).cloned();
    let st_s = m["st"].as_str().filter(|s| ["online", "idle", "dnd"].contains(s)).unwrap_or("online");
    rt.borrow_mut().members_seen.insert(
        fid.clone(),
        MemberSeen { at: now, hid: m["hid"].as_bool().unwrap_or(false) || m["hid"] == 1, st: st_s.into(), av: if av.is_empty() { prev.as_ref().map(|p| p.av.clone()).unwrap_or_default() } else { av } },
    );
    if prev.as_ref().is_none_or(|p| now - p.at > MEMBER_STALE) {
        note_presence(rt);
    }
    match k.as_str() {
        "hhb" => {
            let (is_listed_host, ctl_len, st_last, host) = {
                let r = rt.borrow();
                let Some(st) = &r.st else { return };
                (st.hosts.contains(&fid), r.ctl.len() as f64, st.last, is_host_rt(&r))
            };
            if !is_listed_host {
                return;
            }
            let was = rt.borrow().hosts_seen.get(&fid).cloned();
            rt.borrow_mut().hosts_seen.insert(fid.clone(), HostSeen { at: now });
            if was.is_none_or(|w| now - w.at > HOST_STALE) {
                note_presence(rt);
                emit("ts:server", json!({ "sid": sid, "online": true }));
            }
            if num(&m["cn"]) > ctl_len || num(&m["clast"]) > st_last {
                request_ctl(rt, Some(&fid));
            }
            if host {
                compare_host(rt, &fid, num(&m["n"]), num(&m["last"]));
            }
            if leaving(&rt.borrow()) {
                finish_leave(rt);
            }
        }
        "probe" => {
            let r2 = rt.clone();
            if is_host_rt(&rt.borrow()) {
                dom::set_timeout((100.0 + js_sys::Math::random() * 800.0) as i32, move || dom::spawn(async move { send_host_hb(&r2).await }));
            } else {
                dom::set_timeout((300.0 + js_sys::Math::random() * 2500.0) as i32, move || dom::spawn(async move { send_member_hb(&r2).await }));
            }
        }
        "creq" if m["to"] == me.as_str() && is_host_rt(&rt.borrow()) => {
            let r2 = rt.clone();
            dom::spawn(async move { serve_ctl(&r2, &fid).await });
        }
        "hreq" if m["to"] == me.as_str() && is_host_rt(&rt.borrow()) => {
            let (r2, m2) = (rt.clone(), m.clone());
            dom::spawn(async move { serve_history(&r2, &fid, &m2).await });
        }
        "hsreq" if m["to"] == me.as_str() && is_host_rt(&rt.borrow()) && rt.borrow().st.as_ref().is_some_and(|s| s.hosts.contains(&fid)) => {
            let (r2, since) = (rt.clone(), num(&m["since"]));
            dom::spawn(async move { serve_host_sync(&r2, &fid, since).await });
        }
        "typing" => {
            if let Some(ch) = m["ch"].as_str() {
                let name = member_name_rt(&rt.borrow(), &fid);
                crate::shell::typing::remote_typing(&format!("srv:{sid}:{ch}"), &fid, &name, m["tv"].as_str().unwrap_or(""));
            }
        }
        "vc" => on_voice_beacon(rt, &fid, m),
        "vcl" => {
            if let Some(ch) = m["ch"].as_str() {
                let removed = rt.borrow_mut().voice.get_mut(ch).map(|map| map.remove(&fid)).is_some();
                if removed {
                    emit("ts:server-voice", json!({ "sid": sid }));
                }
            }
        }
        "rekey" => {
            let newer = num(&m["epoch"]) > rt.borrow().rec["epoch"].as_f64().unwrap_or(1.0);
            if newer && rt.borrow().st.as_ref().is_some_and(|s| s.hosts.contains(&fid)) {
                let r2 = rt.clone();
                dom::spawn(async move { request_key(&r2, true).await });
            }
        }
        _ => {}
    }
}

async fn on_direct(rt: &RtRef, outer: &Value) {
    if outer["k"] != "box" {
        return;
    }
    let Some(m) = unbox(rt, outer).await.filter(|m| m.is_object()) else { return };
    let sid = sid_of(rt);
    let evs = |m: &Value| m["events"].as_array().map(|a| a.iter().take(400).cloned().collect::<Vec<_>>());
    match m["k"].as_str().unwrap_or("") {
        "pev" if !m["r"].is_null() => {
            ingest(rt, vec![m["r"].clone()], "live").await;
        }
        "cres" => {
            let Some(list) = evs(&m) else { return };
            let before = rt.borrow().ctl.len();
            ingest(rt, list, "sync").await;
            if m["done"].as_bool().unwrap_or(false) {
                let mut r = rt.borrow_mut();
                r.ctl_sync_fail = if r.ctl.len() == before { r.ctl_sync_fail + 1 } else { 0 };
                drop(r);
                emit("ts:server", json!({ "sid": sid, "synced": true }));
            }
        }
        "hres" | "hsres" => {
            let Some(list) = evs(&m) else { return };
            let min = list.iter().filter_map(|e| e["ts"].as_f64()).fold(f64::INFINITY, f64::min);
            let rid = m["rid"].as_str().unwrap_or("").to_string();
            if let Some(w) = rt.borrow_mut().hist_waiters.get_mut(&rid) {
                w.min = w.min.min(min);
            }
            ingest(rt, list, "sync").await;
            if !m["done"].as_bool().unwrap_or(false) {
                return;
            }
            if m["k"] == "hsres" {
                continue_host_sync(rt, outer["from"].as_str().unwrap_or(""));
            } else if let Some(ch) = m["ch"].as_str() {
                let more = m["more"].as_bool().unwrap_or(false);
                let w = rt.borrow_mut().hist_waiters.remove(&rid);
                if let Some(w) = w {
                    (w.done)(Some(HistPage { more, min: w.min }));
                }
                emit("ts:server-history", json!({ "sid": sid, "ch": ch, "more": more }));
            }
        }
        "rej" => {
            let Some(id) = m["id"].as_str() else { return };
            let p = rt.borrow_mut().pending.remove(id);
            if let Some(p) = p {
                dom::clear_timeout(p.timer);
                emit("ts:server", json!({ "sid": sid, "pending": true, "chs": [p.ch] }));
                if let Some(f) = p.done {
                    f(Err(SubmitError { reason: m["reason"].as_str().unwrap_or("rejected").into(), wait: num(&m["wait"]) }));
                }
            }
        }
        _ => {}
    }
}

fn my_presence_bits() -> Value {
    let st = crate::shell::status::effective();
    let av = state::with(|s| s.my_avatar.clone()).map(|a| crate::shell::profile::safe_media(&a)).unwrap_or_default();
    let mut v = json!({});
    if st != "invisible" {
        v["st"] = json!(st);
    }
    if !av.is_empty() {
        v["av"] = json!(av);
    }
    v
}

async fn send_host_hb(rt: &RtRef) {
    let mut m = {
        let r = rt.borrow();
        if !is_host_rt(&r) {
            return;
        }
        json!({ "k": "hhb", "cn": r.ctl.len(), "clast": r.st.as_ref().map(|s| s.last).unwrap_or(0.0), "n": r.count, "last": r.last })
    };
    for (k, v) in my_presence_bits().as_object().cloned().unwrap_or_default() {
        m[k] = v;
    }
    send_eph(rt, m).await;
}

async fn send_member_hb(rt: &RtRef) {
    if is_host_rt(&rt.borrow()) {
        return send_host_hb(rt).await;
    }
    if leaving(&rt.borrow()) {
        return;
    }
    if crate::shell::status::is_invisible() {
        send_eph(rt, json!({ "k": "hb", "hid": 1 })).await;
        return;
    }
    let mut m = json!({ "k": "hb" });
    for (k, v) in my_presence_bits().as_object().cloned().unwrap_or_default() {
        m[k] = v;
    }
    send_eph(rt, m).await;
}

fn request_ctl(rt: &RtRef, host: Option<&str>) {
    let now = dom::now();
    let to = {
        let r = rt.borrow();
        let backoff = if r.ctl_sync_fail > 2 { 300_000.0 } else { 15_000.0 };
        if now - r.ctl_sync_at < backoff {
            return;
        }
        host.map(str::to_string).or_else(|| pick_host(&r))
    };
    let Some(to) = to else { return };
    rt.borrow_mut().ctl_sync_at = now;
    let r2 = rt.clone();
    dom::spawn(async move {
        send_eph(&r2, json!({ "k": "creq", "to": to })).await;
    });
}

/// `force`: 30 sn'lik aralığı beklemez (pencere genişletme, yeni barındırıcı).
fn request_host_sync(rt: &RtRef, host: Option<&str>, their_n: f64, level: usize, force: bool) {
    let now = dom::now();
    if !force && now - rt.borrow().host_sync_at < 30_000.0 {
        return;
    }
    let to = host.map(str::to_string).or_else(|| pick_host(&rt.borrow()));
    let Some(to) = to else { return };
    let since = {
        let mut r = rt.borrow_mut();
        r.host_sync_at = now;
        r.host_sync = HostSync { from: to.clone(), their_n, level };
        sync_since(r.last, level)
    };
    let r2 = rt.clone();
    dom::spawn(async move {
        send_eph(&r2, json!({ "k": "hsreq", "to": to, "since": since })).await;
    });
}

async fn serve_ctl(rt: &RtRef, to: &str) {
    let events = {
        let r = rt.borrow();
        if !r.st.as_ref().is_some_and(|s| s.members.contains_key(to)) {
            return;
        }
        let mut e = r.ctl.clone();
        e.sort_by(|a, b| a["ts"].as_f64().unwrap_or(0.0).total_cmp(&b["ts"].as_f64().unwrap_or(0.0)));
        e
    };
    send_chunks(rt, to, "cres", events, json!({})).await;
}

async fn serve_history(rt: &RtRef, to: &str, m: &Value) {
    let Some(ch) = m["ch"].as_str() else { return };
    let ok = rt.borrow().st.as_ref().is_some_and(|st| st.members.contains_key(to) && can_view(st, to, ch));
    if !ok {
        return;
    }
    let limit = num(&m["limit"]);
    let limit = if limit > 0.0 { limit } else { 100.0 }.clamp(10.0, 200.0) as usize;
    let after = m["after"].as_f64().unwrap_or(f64::NEG_INFINITY);
    let before = m["before"].as_f64().unwrap_or(f64::INFINITY);
    let events = store::channel_events(&sid_of(rt), ch, before, after, limit, true).await;
    let more = events.len() >= limit;
    send_chunks(rt, to, "hres", events, json!({ "ch": ch, "more": more, "rid": m["rid"] })).await;
}

async fn serve_host_sync(rt: &RtRef, to: &str, since: f64) {
    serve_ctl(rt, to).await;
    let events = store::events_of(&sid_of(rt), since, HOST_CAP as usize, false).await;
    send_chunks(rt, to, "hsres", events, json!({})).await;
}

pub async fn open_channel(sid: &str, ch: &str) {
    let Some(rt) = get(sid) else { return };
    mark_read(sid, ch);
    rt.borrow_mut().rec["lastCh"] = json!(ch);
    save_rec(&rt).await;
    if is_host_rt(&rt.borrow()) {
        return;
    }
    let fresh = {
        let r = rt.borrow();
        r.caught.contains(ch) && r.hist_loaded.get(ch).is_some_and(|(at, _)| dom::now() - at < 60_000.0)
    };
    if !fresh && rt.borrow_mut().catching.insert(ch.to_string()) {
        catch_up(&rt, sid, ch).await;
        rt.borrow_mut().catching.remove(ch);
    }
}

/// Kanalın eksiksiz bilindiği an: kayıtlıysa o; eski kayıtlarda bu oturumdan
/// önceki en yeni mesaj (az önce gelen canlı mesaj boşluğu gizlemesin).
async fn complete_until(rt: &RtRef, sid: &str, ch: &str) -> Option<f64> {
    let (full, live_from) = {
        let r = rt.borrow();
        (num(&r.rec["full"][ch]), r.live_from)
    };
    if full > 0.0 {
        return Some(full);
    }
    store::channel_events(sid, ch, live_from, f64::NEG_INFINITY, 1, true).await.first().and_then(|e| e["ts"].as_f64())
}

/// Uygulama kapalıyken yazılanları, bilinen son ana ulaşana dek sayfa sayfa alır.
async fn catch_up(rt: &RtRef, sid: &str, ch: &str) {
    let gen = rt.borrow().sub_gen;
    let from = complete_until(rt, sid, ch).await;
    let mut before: Option<f64> = None;
    let mut more = false;
    for _ in 0..HIST_PAGES {
        let mut o = match from {
            Some(ts) => json!({ "after": ts - 60_000.0, "limit": 200 }),
            None => json!({ "limit": 100 }),
        };
        if let Some(b) = before {
            o["before"] = json!(b);
        }
        let Some(page) = request_history(rt, ch, o).await else { return };
        more = page.more;
        let next = page.min + 1.0;
        if from.is_none() || !page.more || !next.is_finite() || before.is_some_and(|b| next >= b) {
            break;
        }
        before = Some(next);
    }
    let newest = store::channel_events(sid, ch, f64::INFINITY, f64::NEG_INFINITY, 1, true).await.first().and_then(|e| e["ts"].as_f64());
    {
        let mut r = rt.borrow_mut();
        // `after` ile sorulduysa yanıt daha eskisi hakkında bir şey söylemez.
        let older = if from.is_none() { more } else { r.hist_loaded.get(ch).is_none_or(|h| h.1) };
        r.hist_loaded.insert(ch.to_string(), (dom::now(), older));
        if r.sub_gen != gen {
            return;
        }
        r.caught.insert(ch.to_string());
        if !r.rec["full"].is_object() {
            r.rec["full"] = json!({});
        }
        r.rec["full"][ch] = json!(newest.unwrap_or_else(|| dom::now() - SKEW));
    }
    save_rec(rt).await;
}

/// Barındırıcıdan daha eski mesajlar; barındırıcının kendisinde hepsi zaten var.
pub async fn load_older(sid: &str, ch: &str) -> bool {
    let Some(rt) = get(sid) else { return false };
    if is_host_rt(&rt.borrow()) {
        return false;
    }
    let oldest = store::channel_events(sid, ch, f64::INFINITY, f64::NEG_INFINITY, 1, false).await;
    let Some(ts) = oldest.first().and_then(|e| e["ts"].as_f64()) else { return false };
    let Some(page) = request_history(&rt, ch, json!({ "before": ts, "limit": 60 })).await else { return false };
    rt.borrow_mut().hist_loaded.insert(ch.to_string(), (dom::now(), page.more));
    page.more
}

async fn request_history(rt: &RtRef, ch: &str, opts: Value) -> Option<HistPage> {
    let to = pick_host(&rt.borrow())?;
    let rid = rand_hex(6);
    let (tx, rx) = crate::modals::futures_oneshot::<Option<HistPage>>();
    rt.borrow_mut().hist_waiters.insert(rid.clone(), HistWait { min: f64::INFINITY, done: Box::new(tx) });
    let (r2, rid2) = (rt.clone(), rid.clone());
    dom::set_timeout(8000, move || {
        let w = r2.borrow_mut().hist_waiters.remove(&rid2);
        if let Some(w) = w {
            (w.done)(None);
        }
    });
    let mut m = json!({ "k": "hreq", "to": to, "ch": ch, "rid": rid });
    for (k, v) in opts.as_object().cloned().unwrap_or_default() {
        m[k] = v;
    }
    send_eph(rt, m).await;
    rx.await.flatten()
}

fn schedule_rotate(rt: &RtRef) {
    dom::clear_timeout(rt.borrow().rotate_timer);
    let epoch = rt.borrow().rec["epoch"].as_i64().unwrap_or(1);
    let r2 = rt.clone();
    let t = dom::set_timeout(1500, move || dom::spawn(async move { rotate_key(&r2, epoch).await }));
    rt.borrow_mut().rotate_timer = t;
}

/// `expect`: zamanlandığı dönem. Hesap kimliği varsa anahtar türetilir: aynı
/// hesabın iki bilgisayarı aynı anda yenilese de aynı anahtar çıkar.
async fn rotate_key(rt: &RtRef, expect: i64) {
    let (host, sid, cur, old_key, by_me) = {
        let r = rt.borrow();
        (is_host_rt(&r), r.rec["gid"].as_str().unwrap_or("").to_string(), r.rec["epoch"].as_i64().unwrap_or(1), r.rec["key"].as_str().unwrap_or("").to_string(), r.rec["keyFrom"] == me().as_str())
    };
    if !host || rt.borrow().removed || (cur != expect && by_me) {
        return;
    }
    let epoch = cur + 1;
    let label = format!("ts-server-key-v1|{sid}|{epoch}|{}", crypto::hmac_hex(&old_key, "rotate"));
    let next = crypto::self_secret(&label).await.unwrap_or_else(crypto::new_group_key);
    send_eph(rt, json!({ "k": "rekey", "epoch": epoch })).await;
    dom::sleep(200).await;
    let rec = {
        let mut r = rt.borrow_mut();
        if r.rec["epoch"].as_i64().unwrap_or(1) != cur {
            return;
        }
        r.rec["key"] = json!(next);
        r.rec["epoch"] = json!(epoch);
        r.rec["keyFrom"] = json!(me());
        r.rec.clone()
    };
    save_rec(rt).await;
    let _ = activate(rec).await;
    let now = dom::now();
    // Kendi konum da: hesabım başka bir bilgisayarda da açık olabilir.
    let mut targets = vec![me()];
    {
        let r = rt.borrow();
        targets.extend(r.members_seen.iter().filter(|(fid, v)| now - v.at < MEMBER_STALE && r.st.as_ref().is_some_and(|s| s.members.contains_key(*fid))).map(|(k, _)| k.clone()));
    }
    for fid in targets {
        send_key(rt, &fid).await;
        dom::sleep(40).await;
    }
    emit("ts:server", json!({ "sid": sid, "rekey": true }));
}

async fn send_key(rt: &RtRef, fid: &str) {
    if client().is_none() {
        return;
    }
    let (ek, secret, sid, epoch) = {
        let r = rt.borrow();
        let Some(ek) = r.st.as_ref().and_then(|s| s.members.get(fid)).map(|m| m.ek.clone()).filter(|e| !e.is_empty()) else { return };
        (ek, json!({ "key": r.rec["key"], "epoch": r.rec["epoch"] }).to_string(), r.rec["gid"].as_str().unwrap_or("").to_string(), r.rec["epoch"].clone())
    };
    let Ok(wrapped) = crypto::wrap_for(&ek, &secret, &sid, "srv-key").await else { return };
    let mut payload = json!({ "type": "srv_key", "fromId": me(), "sid": sid, "epoch": epoch, "wrapped": wrapped, "ts": dom::now() as i64 });
    let Some(sig) = sign_rt(rt, &payload).await else { return };
    payload["sig"] = json!(sig);
    state::publish_user_event(fid, &payload, true);
}

async fn request_key(rt: &RtRef, urgent: bool) {
    if client().is_none() {
        return;
    }
    let now = dom::now();
    let me = me();
    let (hosts, sid, epoch, key_from) = {
        let r = rt.borrow();
        if now - r.key_req_at < if urgent { 5000.0 } else { 120_000.0 } {
            return;
        }
        let hosts: Vec<String> = known_hosts(&r).into_iter().filter(|h| *h != me).collect();
        (hosts, r.rec["gid"].as_str().unwrap_or("").to_string(), r.rec["epoch"].clone(), r.rec["keyFrom"].clone())
    };
    if hosts.is_empty() {
        return;
    }
    rt.borrow_mut().key_req_at = now;
    // `kf`: aynı dönemde iki barındırıcı ayrı ayrı anahtar yenilediyse ayırt edilir.
    let mut payload = json!({ "type": "srv_kreq", "fromId": me, "sid": sid, "epoch": epoch, "kf": key_from, "ts": now as i64 });
    let Some(sig) = sign_rt(rt, &payload).await else { return };
    payload["sig"] = json!(sig);
    for h in hosts {
        state::publish_user_event(&h, &payload, true);
    }
}

/// Barındırıcıyı duymuyorsam anahtar ben yokken değişmiş olabilir. Bu, tek
/// başına kalmış barındırıcı için de geçerlidir.
fn ask_key_if_alone(rt: &RtRef) {
    let alone = {
        let r = rt.borrow();
        if is_host_rt(&r) { pick_host(&r).is_none() } else { !is_online_rt(&r) }
    };
    if alone {
        let r2 = rt.clone();
        dom::spawn(async move { request_key(&r2, false).await });
    }
}

fn ask_keys_soon() {
    dom::set_timeout(6000, || all().iter().for_each(ask_key_if_alone));
}

pub fn on_personal_event(data: &Value) {
    let data = data.clone();
    dom::spawn(async move { personal_event(data).await });
}

async fn personal_event(data: Value) {
    ensure_started().await;
    let from = data["fromId"].as_str().unwrap_or("").to_string();
    let Some(sid) = data["sid"].as_str().map(str::to_string) else { return };
    if !valid_fid(&from) {
        return;
    }
    let Some(rt) = get(&sid) else { return };
    let (st, from_host, host_keys) = {
        let r = rt.borrow();
        let host = known_hosts(&r).contains(&from) && r.st.as_ref().is_none_or(|s| s.members.contains_key(&from));
        (r.st.clone(), host, host_iks(&r, &from))
    };
    let mut unsigned = data.clone();
    let sig = unsigned.as_object_mut().and_then(|o| o.remove("sig")).and_then(|s| s.as_str().map(str::to_string));
    let Some(sig) = sig else { return };
    if (dom::now() - num(&data["ts"])).abs() > SKEW {
        return;
    }
    match data["type"].as_str() {
        Some("srv_kreq") => {
            let Some(st) = st else { return };
            if !is_host_rt(&rt.borrow()) {
                return;
            }
            let k = format!("{sid}|{from}");
            let recent = KREQ_SEEN.with(|s| {
                let mut s = s.borrow_mut();
                let now = dom::now();
                if now - s.get(&k).copied().unwrap_or(0.0) < 8000.0 {
                    return true;
                }
                s.insert(k, now);
                false
            });
            if recent || !verify_any(&host_keys, &unsigned, &sig).await {
                return;
            }
            if st.members.contains_key(&from) {
                let (theirs, mine) = (num(&data["epoch"]), rt.borrow().rec["epoch"].as_f64().unwrap_or(1.0));
                if theirs < mine || (theirs == mine && data["kf"].as_str().is_some_and(|kf| me().as_str() < kf)) {
                    send_key(&rt, &from).await;
                }
            } else if let Some(f) = st.former.get(&from).filter(|f| f.reason != "leave") {
                let mut gone = json!({ "type": "srv_gone", "fromId": me(), "sid": sid, "fid": from, "reason": f.reason, "ts": dom::now() as i64 });
                let Some(s) = sign_rt(&rt, &gone).await else { return };
                gone["sig"] = json!(s);
                state::publish_user_event(&from, &gone, true);
            }
        }
        Some("srv_key") => {
            let Some(epoch) = data["epoch"].as_i64() else { return };
            // Yalnızca ŞU ANKİ barındırıcılar anahtar dağıtabilir: atılmış eski biri
            // yüksek dönemli anahtarla sonraki trafiği okuyabilirdi.
            if !from_host {
                return;
            }
            let (cur, key_from) = {
                let r = rt.borrow();
                (r.rec["epoch"].as_i64().unwrap_or(1), r.rec["keyFrom"].as_str().unwrap_or("").to_string())
            };
            let same_better = epoch == cur && !key_from.is_empty() && from < key_from;
            if epoch < cur || (epoch == cur && !same_better) {
                return;
            }
            if !verify_any(&host_keys, &unsigned, &sig).await {
                return;
            }
            let Ok(text) = crypto::unwrap(&data["wrapped"], &sid, "srv-key").await else { return };
            let Ok(info) = serde_json::from_str::<Value>(&text) else { return };
            if !info["key"].is_string() || info["epoch"].as_i64() != Some(epoch) {
                return;
            }
            let rec = {
                let mut r = rt.borrow_mut();
                r.rec["key"] = info["key"].clone();
                r.rec["epoch"] = json!(epoch);
                r.rec["keyFrom"] = json!(from);
                r.rec.clone()
            };
            save_rec(&rt).await;
            let _ = activate(rec).await;
            emit("ts:server", json!({ "sid": sid, "rekey": true }));
        }
        Some("srv_gone") => {
            if data["fid"] != me().as_str() || !from_host || !verify_any(&host_keys, &unsigned, &sig).await {
                return;
            }
            remove_local(&rt, if data["reason"] == "ban" { "ban" } else { "kick" });
        }
        _ => {}
    }
}

fn server_card(rt: &Rt) -> Value {
    let st = rt.st.as_ref().unwrap();
    let now = dom::now();
    let mut online: HashSet<String> = online_hosts(rt).into_iter().collect();
    for (fid, v) in &rt.members_seen {
        if now - v.at < MEMBER_STALE && st.members.contains_key(fid) {
            online.insert(fid.clone());
        }
    }
    online.insert(me());
    json!({
        "sid": rt.rec["gid"], "genesis": rt.rec["genesis"], "owner": st.owner, "name": st.name, "icon": st.icon,
        "desc": st.desc, "members": st.members.len(), "online": online.len()
    })
}

async fn on_invite(topic: &str, text: String) {
    if let Some(w) = REPLY_WAITERS.with(|r| r.borrow().get(topic).cloned()) {
        w(text);
        return;
    }
    let Some(entry) = INV_TOPICS.with(|i| i.borrow().get(topic).cloned()) else { return };
    let Some(rt) = get(&entry.sid) else { return };
    if !is_host_rt(&rt.borrow()) || rt.borrow().st.is_none() {
        return;
    }
    let Ok(msg) = serde_json::from_str::<Value>(&text) else { return };
    let Some(n) = msg["n"].as_str().filter(|n| (16..=32).contains(&n.len()) && n.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())).map(str::to_string) else { return };
    let reply_topic = format!("{topic}/r/{n}");
    let key = entry.key.clone();
    let reply = |payload: Value| {
        let (key, reply_topic) = (key.clone(), reply_topic.clone());
        async move {
            let Some(c) = client() else { return };
            if let Ok((iv, ct)) = crypto::encrypt(&key, &payload.to_string()).await {
                c.publish(&reply_topic, &json!({ "iv": iv, "ct": ct }).to_string(), PubOpts::QOS1);
            }
        }
    };
    let usable = rt.borrow().st.as_ref().is_some_and(|st| ss::invite_usable(st, &entry.code, dom::now()));
    if !usable {
        if host_rank(&rt.borrow()) == 0 {
            reply(json!({ "k": "err", "reason": "invite" })).await;
        }
        return;
    }
    match msg["k"].as_str() {
        Some("peek") => {
            let rank = host_rank(&rt.borrow());
            if rank > 0 {
                dom::sleep((rank * 900) as i32).await;
            }
            let mut card = server_card(&rt.borrow());
            card["k"] = json!("info");
            // Katılanın saati biraz geriyse katılma olayı davetten önceye düşmesin.
            card["last"] = json!(rt.borrow().st.as_ref().map_or(0.0, |s| s.last));
            card["exp"] = json!(rt.borrow().st.as_ref().and_then(|s| s.invites.get(&entry.code)).map(|i| i.exp).unwrap_or(0.0));
            reply(card).await;
        }
        Some("join") if msg["box"].is_object() => {
            let Ok(plain) = crypto::decrypt(&entry.key, msg["box"]["iv"].as_str().unwrap_or(""), msg["box"]["ct"].as_str().unwrap_or("")).await else { return };
            let Ok(req) = serde_json::from_str::<Value>(&plain) else { return };
            let ev = req["ev"].clone();
            let sid = sid_of(&rt);
            if !valid_shape(&ev) || ev["type"] != "member.join" || ev["gid"] != sid.as_str() || ev["body"]["inv"] != entry.code.as_str() {
                return;
            }
            let author = ev["author"].as_str().unwrap_or("").to_string();
            let mut already = rt.borrow().st.as_ref().and_then(|s| s.members.get(&author).cloned());
            if already.is_none() {
                if let Err(e) = host_accept(&rt, ev.clone(), "invite").await {
                    reply(json!({ "k": "err", "reason": e.reason })).await;
                    return;
                }
                already = rt.borrow().st.as_ref().and_then(|s| s.members.get(&author).cloned());
            }
            let ek = ev["body"]["ek"].as_str().unwrap_or("");
            if already.as_ref().is_none_or(|m| m.ek != ek) {
                reply(json!({ "k": "err", "reason": "member" })).await;
                return;
            }
            let secret = {
                let r = rt.borrow();
                json!({ "key": r.rec["key"], "epoch": r.rec["epoch"] }).to_string()
            };
            let Ok(wrapped) = crypto::wrap_for(ek, &secret, &sid, "srv-join").await else { return };
            let hek = match my_ek(&rt.borrow()) {
                Some(k) => json!(k),
                None => json!(crypto::identity_ek()),
            };
            let mut card = server_card(&rt.borrow());
            card["k"] = json!("ok");
            card["epoch"] = rt.borrow().rec["epoch"].clone();
            card["wrapped"] = wrapped;
            card["host"] = json!(me());
            card["hek"] = hek;
            reply(card).await;
        }
        _ => {}
    }
}

async fn invite_request(code: &str, mut payload: Value, timeout_ms: i32) -> Result<Value, SubmitError> {
    let c = client().ok_or_else(|| SubmitError::new("network"))?;
    let (topic, key_bytes) = invite_material(code);
    let key = crypto::aes_key_bytes(&key_bytes).await.map_err(|_| SubmitError::new("network"))?;
    let n = rand_hex(12);
    let reply_topic = format!("{topic}/r/{n}");
    payload["n"] = json!(n);
    let body = payload.to_string();
    let (tx, rx) = crate::modals::futures_oneshot::<Result<Value, SubmitError>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let retry = Rc::new(Cell::new(0));
    let finish = {
        let (tx, retry, reply_topic, c) = (tx.clone(), retry.clone(), reply_topic.clone(), c.clone());
        Rc::new(move |res: Result<Value, SubmitError>| {
            dom::clear_interval(retry.get());
            REPLY_WAITERS.with(|r| r.borrow_mut().remove(&reply_topic));
            c.unsubscribe(&reply_topic);
            if let Some(f) = tx.borrow_mut().take() {
                f(res)
            }
        })
    };
    let f2 = finish.clone();
    let timer = dom::set_timeout(timeout_ms, move || f2(Err(SubmitError::new("notfound"))));
    let f3 = finish.clone();
    REPLY_WAITERS.with(|r| {
        r.borrow_mut().insert(
            reply_topic.clone(),
            Rc::new(move |text: String| {
                let (key, f3) = (key.clone(), f3.clone());
                dom::spawn(async move {
                    let Ok(b) = serde_json::from_str::<Value>(&text) else { return };
                    let Ok(plain) = crypto::decrypt(&key, b["iv"].as_str().unwrap_or(""), b["ct"].as_str().unwrap_or("")).await else { return };
                    let Ok(res) = serde_json::from_str::<Value>(&plain) else { return };
                    dom::clear_timeout(timer);
                    if res["k"] == "err" {
                        f3(Err(SubmitError::new(res["reason"].as_str().unwrap_or("err"))));
                    } else {
                        f3(Ok(res));
                    }
                });
            }),
        )
    });
    let (c2, t2, b2, rt2, retry2) = (c.clone(), topic.clone(), body.clone(), reply_topic.clone(), retry.clone());
    c.subscribe_cb(&reply_topic, 1, Some(move |_| {
        c2.publish(&t2, &b2, PubOpts::QOS1);
        let (c3, t3, b3, rt3) = (c2.clone(), t2.clone(), b2.clone(), rt2.clone());
        retry2.set(dom::set_interval(3000, move || {
            if REPLY_WAITERS.with(|r| r.borrow().contains_key(&rt3)) {
                c3.publish(&t3, &b3, PubOpts::QOS1);
            }
        }));
    }));
    rx.await.unwrap_or_else(|| Err(SubmitError::new("notfound")))
}

pub async fn peek_invite(input: &str) -> Result<Value, SubmitError> {
    let code = parse_invite(input).ok_or_else(|| SubmitError::new("notfound"))?;
    if let Some((at, info)) = PEEK_CACHE.with(|p| p.borrow().get(&code).cloned()) {
        if dom::now() - at < 20_000.0 {
            return Ok(info);
        }
    }
    let info = invite_request(&code, json!({ "k": "peek" }), 9000).await?;
    if !info["sid"].is_string() || !info["genesis"].is_string() {
        return Err(SubmitError::new("notfound"));
    }
    PEEK_CACHE.with(|p| p.borrow_mut().insert(code, (dom::now(), info.clone())));
    Ok(info)
}

pub async fn join_with_invite(input: &str) -> Result<String, SubmitError> {
    ensure_started().await;
    let code = parse_invite(input).ok_or_else(|| SubmitError::new("notfound"))?;
    let keys = crypto::public_keys().await.ok_or_else(|| SubmitError::new("key"))?;
    let info = peek_invite(&code).await?;
    let sid = info["sid"].as_str().unwrap_or("").to_string();
    if let Some(rt) = get(&sid).filter(|r| is_member_rt(&r.borrow())) {
        if leaving(&rt.borrow()) {
            rt.borrow_mut().rec["leaving"] = Value::Null;
            save_rec(&rt).await;
            emit("ts:servers", json!({ "sid": sid }));
        }
        return Ok(sid);
    }
    let name = ss::clean_name(&json!(if state::my_name().is_empty() { me() } else { state::my_name() }), 40);
    let ev = json!({ "id": util::uuid(), "gid": sid, "author": me(), "type": "member.join", "body": { "name": name, "ik": keys["ik"], "ek": keys["ek"], "inv": code }, "ts": control_ts(dom::now(), num(&info["last"]), SKEW) });
    let sig = crypto::sign(&ev).await.ok_or_else(|| SubmitError::new("key"))?;
    let mut signed = ev.clone();
    signed["sig"] = json!(sig);
    let (_, key_bytes) = invite_material(&code);
    let k = crypto::aes_key_bytes(&key_bytes).await.map_err(|_| SubmitError::new("key"))?;
    let (iv, ct) = crypto::encrypt(&k, &json!({ "ev": signed }).to_string()).await.map_err(|_| SubmitError::new("key"))?;
    let res = invite_request(&code, json!({ "k": "join", "box": { "iv": iv, "ct": ct } }), 12_000).await?;
    let key_info: Value = crypto::unwrap(&res["wrapped"], &sid, "srv-join").await.ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| SubmitError::new("key"))?;
    if !key_info["key"].is_string() || key_info["epoch"].as_i64().is_none() {
        return Err(SubmitError::new("key"));
    }
    let order = get(&sid).and_then(|r| r.borrow().rec["order"].as_f64()).unwrap_or_else(dom::now);
    let icon = info["icon"].as_str().filter(|i| ss::valid_icon(i)).unwrap_or("");
    let host = res["host"].as_str().unwrap_or("").to_string();
    let hek = res["hek"].as_str().filter(|k| ss::valid_key(k)).unwrap_or("").to_string();
    let rec = json!({
        "gid": sid, "kind": "server", "key": key_info["key"], "epoch": key_info["epoch"], "keyFrom": host,
        "genesis": info["genesis"], "owner": info["owner"], "name": ss::clean_name(&info["name"], 60), "icon": icon,
        "createdAt": dom::now(), "joinedAt": ev["ts"].as_f64().unwrap_or(0.0) - 1000.0,
        "unread": {}, "mentions": {}, "readAt": {}, "lastCh": null, "order": order,
        "hostKeys": if hek.is_empty() { json!({}) } else { json!({ &host: { "ek": hek } }) }
    });
    store::put_space(&rec).await.map_err(|_| SubmitError::new("storage"))?;
    let rt = activate(rec).await.map_err(|_| SubmitError::new("key"))?;
    {
        let mut r = rt.borrow_mut();
        if !hek.is_empty() {
            r.boot_keys.insert(host.clone(), hek);
        }
        r.hosts_seen.insert(host.clone(), HostSeen { at: dom::now() });
        r.ctl_sync_at = 0.0;
    }
    request_ctl(&rt, Some(&host));
    emit("ts:servers", json!({ "sid": sid }));
    Ok(sid)
}

fn schedule_directory(rt: &RtRef) {
    dom::clear_timeout(rt.borrow().dir_timer);
    let r2 = rt.clone();
    let t = dom::set_timeout(4000, move || dom::spawn(async move { publish_directory(&r2).await }));
    rt.borrow_mut().dir_timer = t;
}

async fn publish_directory(rt: &RtRef) {
    let Some(c) = client() else { return };
    let (public, pub_inv, sid, card, published) = {
        let r = rt.borrow();
        if !is_host_rt(&r) || host_rank(&r) != 0 {
            return;
        }
        let Some(st) = &r.st else { return };
        let inv = ss::live_invites(st, dom::now()).into_iter().find(|i| i.public && i.exp == 0.0 && i.max == 0).map(|i| i.code.clone());
        (st.public, inv, r.rec["gid"].as_str().unwrap_or("").to_string(), server_card(&r), r.rec["dirPublished"].as_bool().unwrap_or(false))
    };
    let topic = invite::directory_topic(&sid);
    let Some(code) = pub_inv.filter(|_| public) else {
        if published {
            c.publish(&topic, "", PubOpts { qos: 1, retain: true });
            rt.borrow_mut().rec["dirPublished"] = json!(false);
            save_rec(rt).await;
        }
        return;
    };
    let Some(keys) = crypto::public_keys().await else { return };
    let ik = my_ik(&rt.borrow()).map(|k| json!(k)).unwrap_or_else(|| keys["ik"].clone());
    let icon = card["icon"].as_str().filter(|i| i.len() <= 16_000).unwrap_or("");
    let mut beacon = json!({
        "v": 1, "name": card["name"], "desc": card["desc"], "icon": icon, "members": card["members"], "online": card["online"],
        "code": code, "at": dom::now() as i64, "h": me(), "ik": ik
    });
    let Some(sig) = sign_rt(rt, &beacon).await else { return };
    beacon["sig"] = json!(sig);
    c.publish(&topic, &beacon.to_string(), PubOpts { qos: 1, retain: true });
    rt.borrow_mut().rec["dirPublished"] = json!(true);
    save_rec(rt).await;
}

async fn on_dir(topic: &str, text: &str) {
    if DIR.with(|d| d.borrow().is_none()) {
        return;
    }
    let Ok(b) = serde_json::from_str::<Value>(text) else { return };
    let at = b["at"].as_f64().unwrap_or(f64::NAN);
    if b["v"] != 1 || !b["code"].as_str().is_some_and(ss::valid_code) || !b["name"].is_string() || !at.is_finite() {
        return;
    }
    let now = dom::now();
    if now - at > 30.0 * 60.0 * 1000.0 || at > now + SKEW {
        return;
    }
    let mut unsigned = b.clone();
    let sig = unsigned.as_object_mut().and_then(|o| o.remove("sig")).and_then(|s| s.as_str().map(str::to_string)).unwrap_or_default();
    if !crypto::verify(b["ik"].as_str().unwrap_or(""), &unsigned, &sig).await {
        return;
    }
    let icon = b["icon"].as_str().filter(|i| ss::valid_icon(i)).unwrap_or("");
    let entry = json!({
        "code": b["code"], "name": ss::clean_name(&b["name"], 60), "desc": ss::clean_name(&b["desc"], 300), "icon": icon,
        "members": num(&b["members"]), "online": num(&b["online"]), "at": at
    });
    DIR.with(|d| {
        if let Some(m) = d.borrow_mut().as_mut() {
            m.insert(topic.to_string(), entry);
        }
    });
}

/// Public servers announced in the retained directory (3.5 s sweep).
pub async fn discover() -> Result<Vec<Value>, SubmitError> {
    let c = client().ok_or_else(|| SubmitError::new("network"))?;
    DIR.with(|d| *d.borrow_mut() = Some(IndexMap::new()));
    c.subscribe("teamsync/dir/v1/+", 0);
    dom::sleep(3500).await;
    c.unsubscribe("teamsync/dir/v1/+");
    let list: Vec<Value> = DIR.with(|d| d.borrow_mut().take()).map(|m| m.into_values().collect()).unwrap_or_default();
    let mine: HashSet<String> = all().iter().filter(|r| !leaving(&r.borrow())).filter_map(|r| r.borrow().rec["name"].as_str().map(str::to_string)).collect();
    let mut list: Vec<Value> = list
        .into_iter()
        .map(|mut x| {
            x["joinedName"] = json!(x["name"].as_str().is_some_and(|n| mine.contains(n)));
            x
        })
        .collect();
    list.sort_by(|a, b| num(&b["online"]).total_cmp(&num(&a["online"])).then(num(&b["members"]).total_cmp(&num(&a["members"]))));
    Ok(list)
}

pub fn voice_room(sid: &str, ch: &str) -> Option<(String, String)> {
    let rt = get(sid)?;
    let r = rt.borrow();
    let key = r.rec["key"].as_str().unwrap_or("");
    let epoch = r.rec["epoch"].as_i64().unwrap_or(1);
    Some((
        format!("sv-{}", &crypto::hmac_hex(key, &format!("voice|{sid}|{ch}|{epoch}"))[..24]),
        crypto::hmac_hex(key, &format!("vpw|{sid}|{ch}|{epoch}"))[..24].to_string(),
    ))
}

fn on_voice_beacon(rt: &RtRef, fid: &str, m: &Value) {
    let (Some(ch), Some(since)) = (m["ch"].as_str(), m["since"].as_f64()) else { return };
    if !rt.borrow().st.as_ref().is_some_and(|s| s.channels.contains_key(ch)) {
        return;
    }
    let fresh = {
        let mut r = rt.borrow_mut();
        for (c, map) in r.voice.iter_mut() {
            if c != ch {
                map.remove(fid);
            }
        }
        let map = r.voice.entry(ch.to_string()).or_default();
        let fresh = !map.contains_key(fid);
        let b = |k: &str| m[k].as_bool().unwrap_or(false);
        map.insert(fid.into(), VoiceEntry { fid: fid.into(), since: since.min(dom::now()), seen: dom::now(), mute: b("mute"), deaf: b("deaf"), live: b("live") });
        fresh
    };
    if fresh || m["changed"].as_bool().unwrap_or(false) {
        emit("ts:server-voice", json!({ "sid": sid_of(rt) }));
    }
}

pub fn voice_of(sid: &str, ch: &str) -> Vec<VoiceEntry> {
    let Some(rt) = get(sid) else { return Vec::new() };
    let me = me();
    let now = dom::now();
    // Read-only: views call this while they hold the server state borrowed.
    let r = rt.borrow();
    let Some(map) = r.voice.get(ch) else { return Vec::new() };
    let mut v: Vec<VoiceEntry> = map.iter().filter(|(fid, e)| **fid == me || now - e.seen <= VOICE_STALE).map(|(_, e)| e.clone()).collect();
    v.sort_by(|a, b| a.since.total_cmp(&b.since));
    v
}

fn my_voice_state() -> (bool, bool, bool) {
    state::with(|s| (!s.mic_enabled || !s.self_mic_on || s.deafened, s.deafened, s.screen_stream.is_some() || s.is_sharing))
}

fn with_voice(rt: &RtRef, token: u32, f: impl FnOnce(&mut MyVoice)) -> bool {
    match rt.borrow_mut().my_voice.as_mut().filter(|m| m.token == token) {
        Some(m) => {
            f(m);
            true
        }
        None => false,
    }
}

/// Kanaldaki kaydım silinir ve ötekilere söylenir: kanal değiştirince ya da giriş
/// yarıda kalınca adım eski kanalda görünmeye devam etmesin.
async fn drop_voice(rt: &RtRef, ch: &str) {
    if let Some(map) = rt.borrow_mut().voice.get_mut(ch) {
        map.remove(&me());
    }
    send_eph(rt, json!({ "k": "vcl", "ch": ch })).await;
    emit("ts:server-voice", json!({ "sid": sid_of(rt) }));
}

/// Biri atılınca anahtar, onunla da ses kanalının odası değişir: kanaldaki
/// herkes yeni odaya geçer, atılan kişi yeni anahtarı bilmediği için dışarıda kalır.
async fn hop_voice(rt: RtRef, token: u32) {
    let mut start = false;
    with_voice(&rt, token, |m| start = !std::mem::replace(&mut m.hopping, true));
    if !start {
        return;
    }
    state::with_mut(|s| s.room_hopping = true);
    let sid = sid_of(&rt);
    let (ch, room) = rt.borrow().my_voice.as_ref().map(|m| (m.ch.clone(), m.room.clone())).unwrap_or_default();
    let mut failed = false;
    if let Some((id, pw)) = voice_room(&sid, &ch).filter(|(id, _)| Some(id) != room.as_ref()) {
        with_voice(&rt, token, |m| m.room = None);
        crate::room::disconnect_app();
        dom::sleep(400).await;
        if with_voice(&rt, token, |m| m.room = Some(id.clone())) {
            state::with_mut(|s| s.is_joining = false);
            failed = !crate::room::start_app(voice_options(&rt, &ch, id, pw), None).await;
        }
    }
    if with_voice(&rt, token, |m| m.hopping = false) && failed {
        rt.borrow_mut().my_voice = None;
        drop_voice(&rt, &ch).await;
    }
    dom::set_timeout(0, || state::with_mut(|s| s.room_hopping = false));
}

fn voice_options(rt: &RtRef, ch: &str, id: String, pw: String) -> crate::room::StartOptions {
    let r = rt.borrow();
    let (server, channel) = r.st.as_ref().map(|s| (s.name.clone(), s.channels.get(ch).map(|c| c.name.clone()).unwrap_or_default())).unwrap_or_default();
    let ptt = storage::get("teamsync_ptt_enabled").as_deref() == Some("1");
    crate::room::StartOptions { room_id: id, password: pw, ptt, server_name: format!("{server} · {channel}"), joining: false, sfw: false, game_mode: false, relay: false }
}

async fn voice_loop() {
    for rt in all() {
        let room = state::with(|s| s.room.clone());
        let Some(mv) = rt.borrow().my_voice.clone().filter(|m| !m.hopping) else { continue };
        let sid = sid_of(&rt);
        if !room.is_empty() && mv.room.as_deref() == Some(room.as_str()) && voice_room(&sid, &mv.ch).is_some_and(|(id, _)| id != room) {
            dom::spawn(hop_voice(rt.clone(), mv.token));
            continue;
        }
        if !room.is_empty() && mv.room.as_deref() == Some(room.as_str()) {
            let (mute, deaf, live) = my_voice_state();
            let s = format!("{mute}|{deaf}|{live}");
            let changed = mv.last_state != s;
            if let Some(m) = rt.borrow_mut().my_voice.as_mut() {
                m.last_state = s;
            }
            send_eph(&rt, json!({ "k": "vc", "ch": mv.ch, "since": mv.since, "mute": mute, "deaf": deaf, "live": live, "changed": changed })).await;
            rt.borrow_mut().voice.entry(mv.ch.clone()).or_default().insert(me(), VoiceEntry { fid: me(), since: mv.since, seen: dom::now(), mute, deaf, live });
            if changed {
                emit("ts:server-voice", json!({ "sid": sid }));
            }
        } else {
            rt.borrow_mut().my_voice = None;
            drop_voice(&rt, &mv.ch).await;
        }
    }
}

pub async fn join_voice(sid: &str, ch: &str) -> bool {
    let Some(rt) = get(sid) else { return false };
    let (can_connect, online) = {
        let r = rt.borrow();
        let Some(st) = &r.st else { return false };
        if st.channels.get(ch).is_none_or(|c| c.kind != "voice") {
            return false;
        }
        (ss::has(ss::channel_perms(st, &me(), ch), P::CONNECT), is_online_rt(&r))
    };
    if !can_connect {
        toast::warn(&t("servers.noConnect"));
        return false;
    }
    if !online {
        toast::warn(&t("servers.offlineVoice"));
        return false;
    }
    let Some((id, pw)) = voice_room(sid, ch) else { return false };
    let room = state::with(|s| s.room.clone());
    if room == id {
        crate::shell::core::set_view("call", None);
        return true;
    }
    // Önceki kanaldan çıkılır; süren oda geçişi de iptal olur (kaydı gider).
    for o in all() {
        let old = o.borrow_mut().my_voice.take();
        if let Some(m) = old {
            drop_voice(&o, &m.ch).await;
        }
    }
    if !room.is_empty() {
        crate::room::disconnect_app();
        dom::sleep(400).await;
    }
    state::with_mut(|s| s.is_joining = false);
    let token = next_token();
    rt.borrow_mut().my_voice = Some(MyVoice { token, hopping: false, ch: ch.into(), since: dom::now(), room: Some(id.clone()), last_state: String::new() });
    if !crate::room::start_app(voice_options(&rt, ch, id, pw), None).await {
        // Hızlı çift tıklamada yarıda kesilen ilk açılış, sonrakinin kaydını silmesin.
        if with_voice(&rt, token, |_| ()) {
            rt.borrow_mut().my_voice = None;
            drop_voice(&rt, ch).await;
        }
        return false;
    }
    voice_loop().await;
    true
}

fn next_token() -> u32 {
    NEXT_TOKEN.with(|t| {
        t.set(t.get() + 1);
        t.get()
    })
}

pub fn leave_voice() {
    for rt in all() {
        let mut r = rt.borrow_mut();
        if r.my_voice.as_ref().is_some_and(|m| m.hopping) {
            r.my_voice = None;
        }
    }
    if crate::room::in_room() {
        crate::room::disconnect_app();
    }
}

/// The server voice channel I'm in, if the current call is one.
pub fn my_voice_channel() -> Option<(String, String)> {
    let room = state::with(|s| s.room.clone());
    all().into_iter().find_map(|rt| {
        let r = rt.borrow();
        let mv = r.my_voice.as_ref()?;
        (!room.is_empty() && mv.room.as_deref() == Some(room.as_str())).then(|| (r.rec["gid"].as_str().unwrap_or("").to_string(), mv.ch.clone()))
    })
}

pub fn my_voice_server() -> Option<String> {
    my_voice_channel().map(|(s, _)| s)
}

pub async fn create_server(name: &str, icon: &str) -> Result<String, SubmitError> {
    ensure_started().await;
    let keys = crypto::public_keys().await.ok_or_else(|| SubmitError::new("key"))?;
    let sid = util::uuid();
    let now = dom::now() as i64;
    let sname = {
        let n = ss::clean_name(&json!(name), 60);
        if n.is_empty() { "Sunucu".to_string() } else { n }
    };
    let my = if state::my_name().is_empty() { me() } else { state::my_name() };
    let genesis = json!({
        "id": util::uuid(), "gid": sid, "author": me(), "type": "srv.create", "ts": now,
        "body": { "name": sname, "icon": if ss::valid_icon(icon) { icon } else { "" }, "member": { "name": ss::clean_name(&json!(my), 40), "ik": keys["ik"], "ek": keys["ek"] } }
    });
    let rec = json!({
        "gid": sid, "kind": "server", "key": crypto::new_group_key(), "epoch": 1, "keyFrom": me(), "genesis": genesis["id"], "owner": me(),
        "name": genesis["body"]["name"], "icon": genesis["body"]["icon"], "createdAt": now, "joinedAt": now - 1000,
        "unread": {}, "mentions": {}, "readAt": {}, "lastCh": null, "order": now
    });
    store::put_space(&rec).await.map_err(|_| SubmitError::new("storage"))?;
    let rt = activate(rec).await.map_err(|_| SubmitError::new("key"))?;
    let sig = crypto::sign(&genesis).await.ok_or_else(|| SubmitError::new("sig"))?;
    let at = dom::now() as i64;
    let hs = crypto::sign(&json!({ "id": genesis["id"], "a": sig, "h": me(), "at": at })).await.ok_or_else(|| SubmitError::new("sig"))?;
    let mut stamped = genesis.clone();
    stamped["sig"] = json!(sig);
    stamped["acc"] = json!({ "h": me(), "at": at, "hs": hs });
    ingest(&rt, vec![stamped], "local").await;
    let (text_id, voice_id) = (format!("t-{}", rand_hex(5)), format!("v-{}", rand_hex(5)));
    submit(&sid, "ch.create", json!({ "id": text_id, "name": t("servers.defaultText"), "kind": "text" }), None).await?;
    submit(&sid, "ch.create", json!({ "id": voice_id, "name": t("servers.defaultVoice"), "kind": "voice" }), None).await?;
    rt.borrow_mut().rec["lastCh"] = json!(text_id);
    save_rec(&rt).await;
    emit("ts:servers", json!({ "sid": sid }));
    Ok(sid)
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", rand_hex(5))
}

pub async fn send_message(sid: &str, ch: &str, text: &str, reply: Option<&str>) -> Result<Option<Value>, SubmitError> {
    let mut t = crate::shell::emoji::replace_shortcodes(text.trim());
    if t.is_empty() {
        return Ok(None);
    }
    let res = crate::chat::check_text_with_ai(&t).await;
    if !res.ok {
        toast::danger(&crate::i18n::t("toast.aiContentBlocked"));
        t = res.text;
        if t.is_empty() {
            return Ok(None);
        }
    }
    let units: Vec<u16> = t.encode_utf16().take(4000).collect();
    let mut body = json!({ "text": String::from_utf16_lossy(&units) });
    if let Some(r) = reply {
        body["reply"] = json!(r);
    }
    submit(sid, "msg", body, Some(ch)).await.map(Some)
}

pub async fn edit_message(sid: &str, ch: &str, target: &str, text: &str) -> Result<Value, SubmitError> {
    let units: Vec<u16> = text.trim().encode_utf16().take(4000).collect();
    submit(sid, "msg.edit", json!({ "target": target, "text": String::from_utf16_lossy(&units) }), Some(ch)).await
}

pub async fn delete_message(sid: &str, ch: &str, target: &str) -> Result<Value, SubmitError> {
    submit(sid, "msg.del", json!({ "target": target }), Some(ch)).await
}

pub async fn react(sid: &str, ch: &str, target: &str, e: &str, remove: bool) -> Result<Value, SubmitError> {
    submit(sid, "react", json!({ "target": target, "e": e, "op": if remove { "remove" } else { "add" } }), Some(ch)).await
}

pub async fn create_invite(sid: &str, exp_ms: f64, max: u32, public: bool) -> Result<String, SubmitError> {
    let code = invite::code_from_bytes(&util::random_bytes(10));
    let mut body = json!({ "code": code, "exp": if exp_ms > 0.0 { (dom::now() + exp_ms) as i64 } else { 0 }, "max": max });
    if public {
        body["pub"] = json!(true);
    }
    submit(sid, "invite.create", body, None).await?;
    if let Some(rt) = get(sid).filter(|r| is_host_rt(&r.borrow())) {
        refresh_invite_subs(&rt).await;
    }
    Ok(code)
}

pub async fn set_public(sid: &str, value: bool) -> Result<(), SubmitError> {
    let Some(rt) = get(sid) else { return Ok(()) };
    let has_pub = rt.borrow().st.as_ref().is_some_and(|st| ss::live_invites(st, dom::now()).iter().any(|i| i.public && i.exp == 0.0 && i.max == 0));
    if value && !has_pub {
        create_invite(sid, 0.0, 0, true).await?;
    }
    submit(sid, "srv.update", json!({ "public": value }), None).await?;
    schedule_directory(&rt);
    Ok(())
}

pub async fn leave(sid: &str) -> Result<(), SubmitError> {
    let Some(rt) = get(sid) else { return Ok(()) };
    if rt.borrow().st.as_ref().is_some_and(|s| s.owner == me()) {
        return Err(SubmitError::new("owner"));
    }
    if rt.borrow().my_voice.is_some() {
        leave_voice();
    }
    if !is_member_rt(&rt.borrow()) {
        remove_local(&rt, "left");
        return Ok(());
    }
    // Barındırıcı yoksa kayıt gizli tutulur; biri görününce ayrılma gönderilir.
    // Aksi hâlde diğerleri beni sonsuza dek üye görürdü.
    rt.borrow_mut().rec["leaving"] = json!(dom::now_ms());
    save_rec(&rt).await;
    emit("ts:server", json!({ "sid": sid, "removed": true, "reason": "left" }));
    emit("ts:servers", json!({ "sid": sid }));
    finish_leave(&rt);
    Ok(())
}

fn finish_leave(rt: &RtRef) {
    if rt.borrow().removed || !is_online_rt(&rt.borrow()) || std::mem::replace(&mut rt.borrow_mut().leave_busy, true) {
        return;
    }
    let r2 = rt.clone();
    dom::spawn(async move {
        let sid = sid_of(&r2);
        let res = submit(&sid, "member.leave", json!({}), None).await;
        r2.borrow_mut().leave_busy = false;
        let retry = res.is_err_and(|e| matches!(e.reason.as_str(), "timeout" | "offline" | "clock" | "gone"));
        if !retry && leaving(&r2.borrow()) {
            remove_local(&r2, "left");
        }
    });
}

/// Generic control action (rename, roles, channels, bans, hosts…).
pub async fn act(sid: &str, ty: &str, body: Value) -> Result<Value, SubmitError> {
    submit(sid, ty, body, None).await
}

pub async fn create_channel(sid: &str, name: &str, kind: &str, topic: &str, overrides: Option<Value>) -> Result<Value, SubmitError> {
    let mut body = json!({ "id": new_id(if kind == "voice" { "v" } else { "t" }), "name": name, "kind": kind, "topic": topic });
    if let Some(o) = overrides {
        body["overrides"] = o;
    }
    submit(sid, "ch.create", body, None).await
}

pub async fn create_role(sid: &str, name: &str, color: &str, perms: u32, hoist: bool) -> Result<Value, SubmitError> {
    submit(sid, "role.create", json!({ "id": new_id("r"), "name": name, "color": color, "perms": perms, "hoist": hoist }), None).await
}

fn remove_local(rt: &RtRef, reason: &str) {
    if std::mem::replace(&mut rt.borrow_mut().removed, true) {
        return;
    }
    let room = state::with(|s| s.room.clone());
    let mv = rt.borrow_mut().my_voice.take();
    if mv.is_some_and(|m| m.hopping || (!room.is_empty() && m.room.as_deref() == Some(room.as_str()))) {
        leave_voice();
    }
    let reason = if leaving(&rt.borrow()) { "left" } else { reason };
    unsubscribe(rt);
    let sid = sid_of(rt);
    let topic = rt.borrow().topic.clone();
    BY_TOPIC.with(|b| b.borrow_mut().remove(&topic));
    SERVERS.with(|s| s.borrow_mut().shift_remove(&sid));
    let pend: Vec<Pending> = rt.borrow_mut().pending.drain().map(|(_, p)| p).collect();
    for p in pend {
        dom::clear_timeout(p.timer);
        if let Some(f) = p.done {
            f(Err(SubmitError::new("gone")));
        }
    }
    let s2 = sid.clone();
    dom::spawn(async move {
        let _ = store::delete_space(&s2).await;
    });
    let name = rt.borrow().st.as_ref().map(|s| s.name.clone()).or_else(|| rt.borrow().rec["name"].as_str().map(str::to_string)).unwrap_or_default();
    match reason {
        "kick" => toast::warn(&tv("servers.kickedToast", &[("name", &name)])),
        "ban" => toast::warn(&tv("servers.bannedToast", &[("name", &name)])),
        "deleted" => toast::warn(&tv("servers.deletedToast", &[("name", &name)])),
        _ => {}
    }
    emit("ts:server", json!({ "sid": sid, "removed": true, "reason": reason }));
    emit("ts:servers", json!({ "sid": sid }));
}

pub fn mark_read(sid: &str, ch: &str) {
    let Some(rt) = get(sid) else { return };
    let had = {
        let mut r = rt.borrow_mut();
        if !r.rec["readAt"].is_object() {
            r.rec["readAt"] = json!({});
        }
        r.rec["readAt"][ch] = json!(dom::now());
        let mut had = false;
        for k in ["unread", "mentions"] {
            if let Some(o) = r.rec[k].as_object_mut() {
                had |= o.remove(ch).is_some_and(|v| v.as_u64().unwrap_or(0) > 0);
            }
        }
        had
    };
    if had {
        let r2 = rt.clone();
        dom::spawn(async move { save_rec(&r2).await });
        emit("ts:servers", json!({ "sid": sid }));
    }
}

pub fn send_typing(sid: &str, ch: &str) {
    let Some(rt) = get(sid) else { return };
    let ch = ch.to_string();
    crate::shell::typing::local_activity(&format!("srv:{sid}:{ch}"), move |verb| {
        dom::spawn(async move {
            send_eph(&rt, json!({ "k": "typing", "ch": ch, "tv": verb })).await;
        })
    });
}

async fn ensure_started() {
    // Açılış sürüyorsa bitmesi beklenir; yoksa ilk olaylar boş listeye düşer.
    for _ in 0..100 {
        if !STARTING.with(|s| s.get()) {
            break;
        }
        dom::sleep(100).await;
    }
    if !STARTED.with(|s| s.get()) {
        start().await;
    }
}

/// Mesaj yedeğinden gelen üyelik kaydı: sunucu listede görünür, günlük ve
/// mesajlar barındırıcılardan istenir.
pub async fn adopt(rec: &Value) -> bool {
    let sid = rec["gid"].as_str().unwrap_or("");
    if !STARTED.with(|s| s.get()) || rec["kind"] != "server" || sid.is_empty() || get(sid).is_some() {
        return false;
    }
    let Ok(rt) = activate(rec.clone()).await else { return false };
    emit("ts:servers", json!({ "sid": sid }));
    dom::set_timeout(6000, move || ask_key_if_alone(&rt));
    true
}

pub async fn start() {
    if STARTED.with(|s| s.get()) || STARTING.with(|s| s.replace(true)) {
        return;
    }
    if me().is_empty() || crypto::public_keys().await.is_none() {
        STARTING.with(|s| s.set(false));
        return;
    }
    for rec in store::all_spaces().await {
        if rec["kind"] != "server" {
            continue;
        }
        if let Err(e) = activate(rec.clone()).await {
            crate::warn!("server could not be opened: {} {}", rec["gid"], js::js_err(e));
        }
    }
    STARTED.with(|s| s.set(true));
    STARTING.with(|s| s.set(false));
    let ids = vec![
        dom::set_interval(HOST_HB, || {
            for rt in all().into_iter().filter(|r| is_host_rt(&r.borrow())) {
                dom::spawn(async move { send_host_hb(&rt).await });
            }
        }),
        dom::set_interval(MEMBER_HB, || {
            for rt in all().into_iter().filter(|r| !is_host_rt(&r.borrow())) {
                dom::spawn(async move { send_member_hb(&rt).await });
            }
        }),
        dom::set_interval(VOICE_EVERY, || dom::spawn(voice_loop())),
        dom::set_interval(30_000, || {
            let now = dom::now();
            for rt in all() {
                let gone = rt.borrow().rec["leaving"].as_f64().is_some_and(|at| at > 0.0 && now - at > LEAVE_TTL);
                if gone {
                    remove_local(&rt, "left");
                    continue;
                }
                if is_host_rt(&rt.borrow()) {
                    ask_key_if_alone(&rt);
                    let r2 = rt.clone();
                    dom::spawn(async move { refresh_invite_subs(&r2).await });
                    let due = rt.borrow().st.as_ref().is_some_and(|s| s.public) && now - rt.borrow().dir_at > 300_000.0;
                    if due {
                        rt.borrow_mut().dir_at = now;
                        dom::spawn(async move { publish_directory(&rt).await });
                    }
                    continue;
                }
                let (online, joined) = {
                    let r = rt.borrow();
                    (is_online_rt(&r), r.rec["joinedAt"].as_f64().unwrap_or(0.0))
                };
                if now - joined > 60_000.0 {
                    ask_key_if_alone(&rt);
                }
                if rt.borrow().pending_online != Some(online) {
                    rt.borrow_mut().pending_online = Some(online);
                    emit("ts:servers", json!({ "sid": sid_of(&rt) }));
                }
            }
        }),
    ];
    TIMERS.with(|t| t.borrow_mut().extend(ids));
    ask_keys_soon();
    emit("ts:servers", json!({}));
}

fn say_bye() {
    for rt in all() {
        if is_member_rt(&rt.borrow()) {
            dom::spawn(async move {
                send_eph(&rt, json!({ "k": "bye" })).await;
            });
        }
    }
}

pub fn stop() {
    say_bye();
    for id in TIMERS.with(|t| std::mem::take(&mut *t.borrow_mut())) {
        dom::clear_interval(id);
    }
    for rt in all() {
        unsubscribe(&rt);
        let mut r = rt.borrow_mut();
        for t in [r.rotate_timer, r.dir_timer, r.presence_timer] {
            dom::clear_timeout(t);
        }
        r.removed = true;
        for (_, p) in r.pending.drain() {
            dom::clear_timeout(p.timer);
            if let Some(f) = p.done {
                f(Err(SubmitError::new("gone")));
            }
        }
    }
    SERVERS.with(|s| s.borrow_mut().clear());
    BY_TOPIC.with(|b| b.borrow_mut().clear());
    INV_TOPICS.with(|i| i.borrow_mut().clear());
    STARTED.with(|s| s.set(false));
    STARTING.with(|s| s.set(false));
}

pub fn on_connect(_c: &Rc<Client>) {
    for rt in all() {
        subscribe(&rt);
    }
    ask_keys_soon();
}

fn member_name_rt(rt: &Rt, fid: &str) -> String {
    if fid == me() {
        let n = state::my_name();
        return if n.is_empty() { fid.into() } else { n };
    }
    state::with(|s| s.friends.get(fid).map(|f| f.name.clone()))
        .filter(|n| !n.is_empty())
        .or_else(|| rt.st.as_ref().and_then(|st| st.members.get(fid).map(|m| m.name.clone()).or_else(|| st.former.get(fid).map(|f| f.name.clone()))))
        .unwrap_or_else(|| fid.into())
}

pub fn member_name(sid: &str, fid: &str) -> String {
    get(sid).map(|r| member_name_rt(&r.borrow(), fid)).unwrap_or_else(|| fid.into())
}

#[derive(Clone)]
pub struct ListEntry {
    pub sid: String,
    pub name: String,
    pub icon: String,
    pub online: bool,
    pub host: bool,
    pub owner: String,
    pub unread: u64,
    pub mentions: u64,
    pub ready: bool,
    pub order: f64,
}

pub fn list() -> Vec<ListEntry> {
    let sum = |v: &Value| v.as_object().map(|o| o.values().filter_map(|x| x.as_u64()).sum()).unwrap_or(0);
    let mut out: Vec<ListEntry> = all()
        .iter()
        .filter(|r| !r.borrow().removed && !leaving(&r.borrow()))
        .map(|rt| {
            let r = rt.borrow();
            ListEntry {
                sid: r.rec["gid"].as_str().unwrap_or("").into(),
                name: r.st.as_ref().map(|s| s.name.clone()).or_else(|| r.rec["name"].as_str().map(str::to_string)).unwrap_or_else(|| "?".into()),
                icon: r.st.as_ref().map(|s| s.icon.clone()).filter(|i| !i.is_empty()).or_else(|| r.rec["icon"].as_str().map(str::to_string)).unwrap_or_default(),
                online: is_online_rt(&r),
                host: is_host_rt(&r),
                owner: r.st.as_ref().map(|s| s.owner.clone()).unwrap_or_else(|| r.rec["owner"].as_str().unwrap_or("").into()),
                unread: sum(&r.rec["unread"]),
                mentions: sum(&r.rec["mentions"]),
                ready: is_member_rt(&r),
                order: r.rec["order"].as_f64().or_else(|| r.rec["createdAt"].as_f64()).unwrap_or(0.0),
            }
        })
        .collect();
    out.sort_by(|a, b| a.order.total_cmp(&b.order));
    out
}

pub struct Presence {
    pub online: bool,
    pub st: String,
    pub av: String,
}

pub fn member_presence(sid: &str, fid: &str) -> Option<Presence> {
    let rt = get(sid)?;
    if fid == me() {
        return Some(Presence { online: true, st: crate::shell::status::effective(), av: state::with(|s| s.my_avatar.clone()).unwrap_or_default() });
    }
    let friend = state::with(|s| s.friends.get(fid).cloned());
    let seen = rt.borrow().members_seen.get(fid).cloned();
    let online = seen.as_ref().is_some_and(|s| !s.hid && dom::now() - s.at < MEMBER_STALE) || friend.as_ref().is_some_and(|f| f.online);
    let mut st = if online { seen.as_ref().map(|s| s.st.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "online".into()) } else { "offline".into() };
    if friend.is_some() {
        st = crate::shell::status::status_of(fid);
    }
    let av = friend.and_then(|f| f.avatar).filter(|a| !a.is_empty()).or_else(|| seen.map(|s| s.av)).unwrap_or_default();
    Some(Presence { online, st, av })
}

pub fn total_unread() -> u64 {
    list().iter().map(|s| s.mentions).sum()
}

pub fn channel_last_msg_at(sid: &str, ch: &str, fid: &str) -> f64 {
    get(sid).and_then(|r| r.borrow().last_msg_at.get(&format!("{ch}|{fid}")).copied()).unwrap_or(0.0)
}

pub fn init() {
    dom::on_el(dom::window().as_ref(), "beforeunload", |_| say_bye());
}

/// History state of a channel: Some(more) once a history reply arrived.
pub fn history_more(sid: &str, ch: &str) -> Option<bool> {
    get(sid).and_then(|r| r.borrow().hist_loaded.get(ch).map(|(_, more)| *more))
}

/// (stored message count, control-log length) for the hosting tab.
pub fn storage_stats(sid: &str) -> (u32, usize) {
    get(sid).map(|r| (r.borrow().count, r.borrow().ctl.len())).unwrap_or((0, 0))
}
