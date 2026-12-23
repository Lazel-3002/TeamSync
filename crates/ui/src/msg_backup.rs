//! Uçtan uca şifreli MESAJ YEDEĞİ (js/msg-backup.js): Ayarlar > Hesap ve Cihaz.
//!
//! Sunucuya yalnızca HMAC kimlikli, AES-GCM şifreli satırlar gider (biçim:
//! `teamsync_core::backup`). Anahtar hesap başına rastgeledir, bu bilgisayarda
//! korumalı saklanır; yeni cihaza giriş koduyla ya da hesabın açık başka bir
//! cihazından gelir. Dosya içerikleri ve sunucu kanal mesajları yedeklenmez.

use crate::i18n::{self, t, tv};
use crate::shell::ui::icon;
use crate::space::{crypto, dm_e2ee, groups, servers, store};
use crate::supabase::{self, Error};
use crate::{accounts, bridge, dom, idb, js, net_settings, state, storage, toast, util};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;
use teamsync_core::backup as fmt;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{IdbDatabase, IdbTransactionMode};

const TABLE: &str = "msg_backup";
const FORMAT: u32 = 1;
/// Kullanıcı başına (istemcide uygulanır).
const QUOTA: f64 = 20.0 * 1024.0 * 1024.0;
const PRUNE_TO: f64 = 18.0 * 1024.0 * 1024.0;
const BATCH: usize = 40;
const PAGE: u32 = 500;
const DEBOUNCE: i32 = 3000;
const BACKOFF: [i32; 4] = [5000, 15_000, 60_000, 300_000];
const KEY_ASK_EVERY: i32 = 20_000;
const USAGE_EVERY: f64 = 600_000.0;
/// Yedek başka cihazdan silindi mi diye en sık bakma aralığı.
const REMOTE_CHECK_EVERY: f64 = 60_000.0;
const GROUP_TYPES: [&str; 7] = ["msg", "msg.del", "react", "rename", "member.add", "member.remove", "member.leave"];

/// Gönderilen satırın izi (IndexedDB `ts-backup-<KNK>` / `sent`). Kalıcı kuyruk
/// budur: açılışta yerel veri bununla karşılaştırılır, eksik/değişen gönderilir.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Sent {
    #[serde(default)]
    fp: String,
    #[serde(default)]
    size: f64,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    conv: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skipped: Option<u8>,
}

impl Sent {
    /// Kota budamasında sunucudan silindi; yeniden gönderilmez.
    fn pruned(&self) -> bool {
        self.fp == "p"
    }
    fn counted(&self) -> bool {
        self.skipped.is_none() && !self.pruned() && !self.fp.ends_with("|d")
    }
}

struct Want {
    conv: String,
    ts: f64,
    kind: &'static str,
    env: Value,
    del: bool,
}
type Wants = IndexMap<String, Want>;

struct Rt {
    fid: String,
    kind: String,
    slot: u32,
    uid: RefCell<Option<String>>,
    keys: RefCell<Option<Rc<fmt::Keys>>>,
    prefs: RefCell<Value>,
    sent: RefCell<HashMap<String, Sent>>,
    idb: RefCell<Option<IdbDatabase>>,
    status: Cell<&'static str>,
    pending: Cell<usize>,
    retry: Cell<usize>,
    timer: Cell<i32>,
    retry_timer: Cell<i32>,
    key_timer: Cell<i32>,
    dirty_dm: Cell<bool>,
    dirty_spaces: Cell<bool>,
    dirty_keys: Cell<bool>,
    dirty_full: Cell<bool>,
    added: RefCell<Vec<Value>>,
    keycheck_up: Cell<bool>,
    had_remote: Cell<bool>,
    mismatch: Cell<bool>,
    key_busy: Cell<bool>,
    flushing: Cell<bool>,
    again: Cell<bool>,
    deleting: Cell<bool>,
    restoring: Cell<bool>,
    restore_rows: Cell<usize>,
    last_key_reply: Cell<f64>,
    checked_at: Cell<f64>,
    /// Son denetimden beri gönderilenler.
    recent: RefCell<Vec<String>>,
}
type My = Rc<Rt>;

thread_local! {
    static RT: RefCell<Option<My>> = const { RefCell::new(None) };
    static HOOKED: Cell<bool> = const { Cell::new(false) };
}

enum Fail {
    Net(String),
    Other(String),
}

fn rt() -> Option<My> {
    RT.with(|r| r.borrow().clone())
}

fn current(my: &My) -> bool {
    RT.with(|r| r.borrow().as_ref().is_some_and(|x| Rc::ptr_eq(x, my)))
}

impl Rt {
    fn keys(&self) -> Option<Rc<fmt::Keys>> {
        self.keys.borrow().clone()
    }
    fn uid(&self) -> Option<String> {
        self.uid.borrow().clone()
    }
    fn enabled(&self) -> bool {
        self.prefs.borrow()["enabled"] != false
    }
    fn pref_num(&self, key: &str) -> f64 {
        self.prefs.borrow()[key].as_f64().unwrap_or(0.0)
    }
    fn set_pref(&self, key: &str, v: Value) {
        self.prefs.borrow_mut()[key] = v;
    }
    fn save_prefs(&self) {
        storage::set_json(&prefs_key(&self.fid), &*self.prefs.borrow());
    }
    fn usage(&self) -> (f64, f64, f64) {
        let p = self.prefs.borrow();
        let n = |k: &str| p["usage"][k].as_f64().unwrap_or(0.0);
        (n("bytes"), n("count"), n("at"))
    }
    fn set_usage(&self, bytes: f64, count: f64, at: f64) {
        self.set_pref("usage", json!({ "bytes": bytes.max(0.0), "count": count.max(0.0), "at": at }));
    }
}

fn prefs_key(fid: &str) -> String {
    format!("teamsync_backup_{fid}")
}

/// supabase.rs istekleri süresiz bekleyebilir; burada her birine sınır konur.
async fn within<T: 'static>(ms: i32, f: impl Future<Output = supabase::Result<T>> + 'static) -> Result<T, Fail> {
    let (tx, rx) = crate::modals::futures_oneshot::<supabase::Result<T>>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let late = tx.clone();
    let timer = dom::set_timeout(ms, move || {
        let tx = late.borrow_mut().take();
        if let Some(tx) = tx {
            tx(Err(Error { status: 0, code: String::new(), message: "timeout".into(), network: true }));
        }
    });
    dom::spawn(async move {
        let r = f.await;
        dom::clear_timeout(timer);
        let tx = tx.borrow_mut().take();
        if let Some(tx) = tx {
            tx(r);
        }
    });
    match rx.await {
        Some(Ok(v)) => Ok(v),
        Some(Err(e)) => Err(Fail::Net(e.message)),
        None => Err(Fail::Net(String::new())),
    }
}

// ---- yerel durum -------------------------------------------------------------

async fn load_sent(fid: &str) -> Result<(IdbDatabase, HashMap<String, Sent>), JsValue> {
    let db = idb::open(&format!("ts-backup-{fid}"), 1, |db, _| {
        let _ = db.create_object_store("sent");
    })
    .await?;
    let out: Rc<RefCell<HashMap<String, Sent>>> = Rc::default();
    let o = out.clone();
    let req = db.transaction_with_str("sent")?.object_store("sent")?.open_cursor()?;
    let _ = idb::walk(req, move |c| {
        let key = c.key().ok().and_then(|k| k.as_string());
        if let (Some(k), Some(v)) = (key, c.value().ok().and_then(js::from_js::<Sent>)) {
            o.borrow_mut().insert(k, v);
        }
        true
    })
    .await;
    let map = std::mem::take(&mut *out.borrow_mut());
    Ok((db, map))
}

async fn save_sent(my: &My, entries: Vec<(String, Option<Sent>)>) {
    if entries.is_empty() {
        return;
    }
    let db = my.idb.borrow().clone();
    let write = || -> Result<Option<web_sys::IdbTransaction>, JsValue> {
        let Some(db) = db else { return Ok(None) };
        let t = db.transaction_with_str_and_mode("sent", IdbTransactionMode::Readwrite)?;
        let s = t.object_store("sent")?;
        for (id, v) in &entries {
            match v {
                Some(v) => s.put_with_key(&js::to_js(v), &id.as_str().into())?,
                None => s.delete(&id.as_str().into())?,
            };
        }
        Ok(Some(t))
    };
    let t = write();
    {
        let mut sent = my.sent.borrow_mut();
        for (id, v) in entries {
            match v {
                Some(v) => sent.insert(id, v),
                None => sent.remove(&id),
            };
        }
    }
    if let Ok(Some(t)) = t {
        let _ = idb::done(&t).await;
    }
}

async fn clear_sent(my: &My) {
    my.sent.borrow_mut().clear();
    my.recent.borrow_mut().clear();
    let db = my.idb.borrow().clone();
    let Some(db) = db else { return };
    let t = db.transaction_with_str_and_mode("sent", IdbTransactionMode::Readwrite).and_then(|t| t.object_store("sent")?.clear().map(|_| t));
    if let Ok(t) = t {
        let _ = idb::done(&t).await;
    }
}

fn set_status(my: &My, status: &'static str) {
    if !current(my) {
        return;
    }
    my.status.set(status);
    update_card_status();
    dom::dispatch_custom(dom::document().as_ref(), "ts:backup", &crate::jsobj! { "status" => status });
}

fn retry_later(my: &My, f: impl FnOnce(My) + 'static) {
    if !current(my) {
        return;
    }
    dom::clear_timeout(my.retry_timer.get());
    let wait = BACKOFF[my.retry.get().min(BACKOFF.len() - 1)];
    my.retry.set(my.retry.get() + 1);
    let m = my.clone();
    my.retry_timer.set(dom::set_timeout(wait, move || {
        if current(&m) {
            f(m);
        }
    }));
}

// ---- başlatma / anahtar ------------------------------------------------------

pub fn start() {
    let (fid, kind) = state::with(|s| (s.friend_id.clone(), s.account_kind.clone()));
    if fid.is_empty() {
        return;
    }
    if let Some(my) = rt().filter(|r| r.fid == fid && r.kind == kind) {
        if my.keys().is_some() {
            schedule(&my, DEBOUNCE);
        }
        return;
    }
    stop();
    hook_once();
    let prefs = storage::get_json::<Value>(&prefs_key(&fid)).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let cloud = kind == "cloud";
    let my = Rc::new(Rt {
        slot: accounts::current_slot(),
        fid,
        kind,
        uid: RefCell::default(),
        keys: RefCell::default(),
        prefs: RefCell::new(prefs),
        sent: RefCell::default(),
        idb: RefCell::default(),
        status: Cell::new("idle"),
        pending: Cell::default(),
        retry: Cell::default(),
        timer: Cell::default(),
        retry_timer: Cell::default(),
        key_timer: Cell::default(),
        dirty_dm: Cell::new(true),
        dirty_spaces: Cell::new(true),
        dirty_keys: Cell::default(),
        dirty_full: Cell::new(true),
        added: RefCell::default(),
        keycheck_up: Cell::default(),
        had_remote: Cell::default(),
        mismatch: Cell::default(),
        key_busy: Cell::default(),
        flushing: Cell::default(),
        again: Cell::default(),
        deleting: Cell::default(),
        restoring: Cell::default(),
        restore_rows: Cell::default(),
        last_key_reply: Cell::default(),
        checked_at: Cell::default(),
        recent: RefCell::default(),
    });
    RT.with(|r| *r.borrow_mut() = Some(my.clone()));
    if !cloud {
        set_status(&my, "legacy");
        return;
    }
    dom::spawn(async move {
        if let Ok((db, sent)) = load_sent(&my.fid).await {
            if !current(&my) {
                db.close();
                return;
            }
            *my.sent.borrow_mut() = sent;
            *my.idb.borrow_mut() = Some(db);
        }
        boot(my).await;
    });
}

pub fn stop() {
    let Some(my) = RT.with(|r| r.borrow_mut().take()) else { return };
    dom::clear_timeout(my.timer.get());
    dom::clear_timeout(my.retry_timer.get());
    dom::clear_interval(my.key_timer.get());
    if let Some(db) = my.idb.borrow_mut().take() {
        db.close();
    }
    progress(None);
}

/// `Ok(None)`: sunucuda yedek yok. Oturum düşmüşse satır güvenliği de boş liste
/// döndürür; bu "silinmiş" sanılmasın diye oturum istekten sonra da doğrulanır.
async fn fetch_keycheck(my: &My) -> Result<Option<Value>, Fail> {
    let uid = my.uid().ok_or_else(|| Fail::Net("no session".into()))?;
    let q = supabase::from(TABLE).eq("user_id", &uid).eq("id", "keycheck").limit(1);
    let rows = within(15_000, q.select("id,nonce,ct")).await?;
    if supabase::user_id().await.as_deref() != Some(uid.as_str()) {
        return Err(Fail::Net("no session".into()));
    }
    Ok(rows.as_array().and_then(|a| a.first().cloned()))
}

fn open_row(keys: &fmt::Keys, row: &Value) -> Option<Value> {
    keys.open(row["id"].as_str()?, row["nonce"].as_str()?, row["ct"].as_str()?)
}

/// Anahtar yedekle eşleşiyorsa denetim satırının zamanı.
fn key_matches(keys: &fmt::Keys, row: &Value) -> Option<f64> {
    open_row(keys, row).filter(|e| e["k"] == "keycheck").map(|e| e["at"].as_f64().unwrap_or(0.0))
}

fn random_iv() -> [u8; 12] {
    util::random_bytes(12).try_into().unwrap_or([0; 12])
}

async fn upload_keycheck(my: &My, keys: &fmt::Keys) -> Result<(), Fail> {
    let at = dom::now_ms();
    let env = json!({ "k": "keycheck", "at": at });
    let s = keys.seal("keycheck", &env, random_iv()).map_err(|_| Fail::Other("keycheck".into()))?;
    let row = json!([{
        "user_id": my.uid(), "id": "keycheck", "conv": "keycheck", "ts": fmt::minute_iso(at as f64, 0.0),
        "v": FORMAT, "deleted": false, "nonce": s.nonce, "ct": s.ct,
    }]);
    within(15_000, supabase::from(TABLE).upsert(row, "user_id,id")).await?;
    my.keycheck_up.set(true);
    my.checked_at.set(dom::now());
    my.set_pref("kcAt", json!(at));
    my.save_prefs();
    Ok(())
}

/// Denetim satırı bulundu. Zamanı bildiğimizden farklıysa yedek başka cihazda
/// silinip yeniden kurulmuştur: buradaki "gönderildi" izleri artık yalan.
async fn note_keycheck(my: &My, at: f64) {
    let known = my.pref_num("kcAt");
    if known != 0.0 && known != at {
        clear_sent(my).await;
        my.set_usage(0.0, 0.0, 0.0);
        my.dirty_full.set(true);
    }
    my.set_pref("kcAt", json!(at));
    my.save_prefs();
    my.keycheck_up.set(true);
    my.checked_at.set(dom::now());
    my.recent.borrow_mut().clear();
}

fn used_before(my: &My) -> bool {
    !my.sent.borrow().is_empty() || my.pref_num("lastOk") != 0.0
}

fn forget_uploads(my: &My) {
    my.keycheck_up.set(false);
    my.set_pref("enabled", json!(false));
    my.set_pref("lastOk", Value::Null);
    my.set_pref("kcAt", Value::Null);
    my.set_usage(0.0, 0.0, dom::now());
    my.save_prefs();
}

/// Yedek başka bir cihazdan silinmiş: yarım bir yedek yeniden başlatılmaz,
/// burada da kapanır. Kullanıcı açarsa her şey baştan gönderilir.
async fn deleted_elsewhere(my: &My) {
    let was_on = my.enabled();
    dom::clear_timeout(my.timer.get());
    let late = std::mem::take(&mut *my.recent.borrow_mut());
    if !late.is_empty() {
        let _ = delete_rows(my, &late).await;
    }
    clear_sent(my).await;
    forget_uploads(my);
    if was_on && current(my) {
        toast::warn(&t("backup.deletedElsewhere"));
    }
}

/// "ok" | "needKey" | "offline" | "off"
async fn ensure_key(my: &My) -> &'static str {
    let Ok(row) = fetch_keycheck(my).await else { return "offline" };
    if !current(my) {
        return "offline";
    }
    my.had_remote.set(row.is_some());
    my.keycheck_up.set(row.is_some());
    if row.is_none() && used_before(my) {
        deleted_elsewhere(my).await;
    }
    let stored = bridge::backup_key(my.slot, "get", None, false).await;
    if let Some(keys) = stored.as_deref().and_then(fmt::Keys::derive) {
        if let Some(row) = &row {
            let Some(at) = key_matches(&keys, row) else {
                my.mismatch.set(true);
                return "needKey";
            };
            note_keycheck(my, at).await;
        }
        *my.keys.borrow_mut() = Some(Rc::new(keys));
        my.mismatch.set(false);
        return "ok";
    }
    if row.is_some() {
        return "needKey";
    }
    if !my.enabled() {
        return "off";
    }
    // Sunucuda bu hesabın yedeği yok: anahtarı bu cihaz üretir.
    match bridge::backup_key(my.slot, "create", None, false).await.as_deref().and_then(fmt::Keys::derive) {
        Some(k) => {
            *my.keys.borrow_mut() = Some(Rc::new(k));
            "ok"
        }
        None => "offline",
    }
}

fn boot_soon(my: My) {
    dom::spawn(boot(my));
}

async fn boot(my: My) {
    if !current(&my) {
        return;
    }
    if !supabase::available() || !bridge::available() {
        return set_status(&my, "noserver");
    }
    if my.uid().is_none() {
        let uid = supabase::user_id().await;
        *my.uid.borrow_mut() = uid;
    }
    let res = if my.uid().is_none() { "offline" } else { ensure_key(&my).await };
    if !current(&my) {
        return;
    }
    match res {
        "ok" => {
            my.retry.set(0);
            after_key(&my).await;
        }
        "needKey" => {
            set_status(&my, "needKey");
            ask_key_loop(&my);
        }
        "off" => set_status(&my, "off"),
        _ => {
            set_status(&my, "offline");
            retry_later(&my, boot_soon);
        }
    }
}

async fn after_key(my: &My) {
    dom::clear_interval(my.key_timer.get());
    if my.pref_num("restoredAt") == 0.0 {
        if my.had_remote.get() {
            restore(true).await;
        } else {
            my.set_pref("restoredAt", json!(dom::now_ms()));
            my.save_prefs();
        }
    } else if my.had_remote.get() && dm_e2ee::needs_identity() {
        fetch_identity_row(my).await;
    }
    if !current(my) {
        return;
    }
    if !my.enabled() {
        return set_status(my, "off");
    }
    my.dirty_full.set(true);
    set_status(my, if my.pref_num("lastOk") != 0.0 { "ok" } else { "working" });
    schedule(my, 300);
}

/// Anahtarı hesabın açık olan diğer cihazından ister.
fn ask_key_loop(my: &My) {
    dom::clear_interval(my.key_timer.get());
    net_settings::send_own(&json!({ "k": "bkreq" }));
    let m = my.clone();
    my.key_timer.set(dom::set_interval(KEY_ASK_EVERY, move || {
        if !current(&m) || m.keys().is_some() {
            dom::clear_interval(m.key_timer.get());
            return;
        }
        net_settings::send_own(&json!({ "k": "bkreq" }));
    }));
}

/// Aynı hesabın başka cihazından gelen gövde (şifresi çözülmüş, tazelik ve
/// tekrar denetiminden geçmiş).
pub fn on_own_device(body: &Value, my_device_id: &str) {
    let Some(my) = rt() else { return };
    match body["k"].as_str() {
        Some("bkreq") => {
            let Some(keys) = my.keys() else { return };
            if dom::now() - my.last_key_reply.get() < 3000.0 {
                return;
            }
            my.last_key_reply.set(dom::now());
            net_settings::send_own(&json!({ "k": "bkkey", "to": body["dv"], "key": keys.hex }));
        }
        Some("bkkey") => {
            let Some(key) = body["key"].as_str().filter(|k| fmt::valid_key(k)).map(str::to_string) else { return };
            if my.keys().is_some() || body["to"].as_str() != Some(my_device_id) || my.key_busy.replace(true) {
                return;
            }
            dom::spawn(async move {
                let ok = take_key(&my, &key).await;
                my.key_busy.set(false);
                if ok {
                    toast::ok(&t("backup.keyReceived"));
                    after_key(&my).await;
                }
            });
        }
        _ => {}
    }
}

async fn take_key(my: &My, key: &str) -> bool {
    let Some(keys) = fmt::Keys::derive(key) else { return false };
    // Doğrulanamadı (çevrimdışı) ya da eski/yanlış anahtar: sormaya devam.
    let Ok(row) = fetch_keycheck(my).await else { return false };
    let at = row.as_ref().map(|r| key_matches(&keys, r));
    if at == Some(None) {
        return false;
    }
    let saved = bridge::backup_key(my.slot, "set", Some(key), my.mismatch.get()).await;
    if saved.as_deref() != Some(key) || !current(my) {
        return false;
    }
    my.had_remote.set(row.is_some());
    my.keycheck_up.set(row.is_some());
    if let Some(Some(at)) = at {
        note_keycheck(my, at).await;
    }
    *my.keys.borrow_mut() = Some(Rc::new(keys));
    my.mismatch.set(false);
    true
}

/// Geri yükleme daha önce yapılmış ama hesap kimliği gelmemiş cihaz.
async fn fetch_identity_row(my: &My) {
    let (Some(keys), Some(uid)) = (my.keys(), my.uid()) else { return };
    if crypto::account_keys_sync().is_some() {
        return;
    }
    let id = keys.id(&format!("id|{}", my.fid));
    let q = supabase::from(TABLE).eq("user_id", &uid).eq("id", &id).limit(1);
    let Ok(rows) = within(15_000, q.select("id,nonce,ct")).await else { return };
    let env = open_row(&keys, &rows[0]).filter(|e| e["k"] == "id" && e["id"].is_object());
    if let Some(env) = env.filter(|_| same_account(my)) {
        crypto::install_account_identity(&env["id"]).await;
    }
}

fn same_account(my: &My) -> bool {
    current(my) && state::with(|s| s.friend_id == my.fid)
}

// ---- toplama -----------------------------------------------------------------

fn collect_dms(my: &My, keys: &fmt::Keys, want: &mut Wants) {
    let mut assigned = false;
    let list: Vec<(String, f64, Value)> = state::with_mut(|s| {
        let mut out = Vec::new();
        if s.friend_id != my.fid {
            return out;
        }
        for (fid, msgs) in s.dms.iter_mut().filter(|(f, _)| fmt::valid_fid(f)) {
            for m in msgs.as_array_mut().into_iter().flatten().filter(|m| m.is_object()) {
                // Kimliksiz eski mesajlar bir kez kalıcı kimlik alır.
                if m["id"].as_str().is_none_or(str::is_empty) {
                    m["id"] = json!(util::uuid());
                    assigned = true;
                }
                out.push((fid.clone(), m["timestamp"].as_f64().unwrap_or(0.0), fmt::dm_envelope(fid, m)));
            }
        }
        out
    });
    let mut convs: HashMap<String, String> = HashMap::new();
    for (fid, ts, env) in list {
        let conv = convs.entry(fid.clone()).or_insert_with(|| keys.id(&format!("dm|{fid}"))).clone();
        let id = keys.id(&format!("dm|{fid}|{}", env["id"].as_str().unwrap_or("")));
        want.insert(id, Want { conv, ts, kind: "dm", env, del: false });
    }
    if assigned {
        crate::dm::save_dms();
    }
}

/// Hesap kimliği ve arkadaşların sabitlenmiş açık anahtarları.
async fn collect_keys(my: &My, keys: &fmt::Keys, want: &mut Wants) {
    if !same_account(my) {
        return;
    }
    let conv = keys.id("keys");
    let id = crypto::export_account_identity().await.filter(|i| i["fid"] == my.fid.as_str());
    if !same_account(my) {
        return;
    }
    if let Some(id) = id {
        want.insert(keys.id(&format!("id|{}", my.fid)), Want { conv: conv.clone(), ts: dom::now(), kind: "id", env: json!({ "k": "id", "id": id }), del: false });
    }
    for (fid, p) in crypto::peers_snapshot().into_iter().filter(|(f, _)| fmt::valid_fid(f)) {
        let mut env = p;
        if !env.is_object() {
            continue;
        }
        env["k"] = json!("pk");
        env["f"] = json!(fid);
        want.insert(keys.id(&format!("pk|{fid}")), Want { conv: conv.clone(), ts: dom::now(), kind: "pk", env, del: false });
    }
}

async fn add_group_events(keys: &fmt::Keys, want: &mut Wants, conv: &str, gid: &str, events: &[Value], lookup: bool) {
    let ts = |e: &Value| e["ts"].as_f64().unwrap_or(0.0);
    let row_id = |id: &str| keys.id(&format!("g|{gid}|e|{id}"));
    let known = |e: &&Value| e["id"].is_string() && e["type"].as_str().is_some_and(|t| GROUP_TYPES.contains(&t));
    let (dels, rest): (Vec<&Value>, Vec<&Value>) = events.iter().filter(known).partition(|e| e["type"] == "msg.del");
    for ev in rest {
        let id = row_id(ev["id"].as_str().unwrap_or(""));
        want.entry(id).or_insert_with(|| Want { conv: conv.into(), ts: ts(ev), kind: "ge", env: json!({ "k": "ge", "ev": ev }), del: false });
    }
    let by_id: HashMap<&str, &Value> = events.iter().filter_map(|e| Some((e["id"].as_str()?, e))).collect();
    for ev in dels {
        want.insert(row_id(ev["id"].as_str().unwrap_or("")), Want { conv: conv.into(), ts: ts(ev), kind: "ge", env: json!({ "k": "ge", "ev": ev }), del: false });
        let Some(target) = ev["body"]["target"].as_str() else { continue };
        let orig = match by_id.get(target) {
            Some(o) => Some((*o).clone()),
            None if lookup => store::get_event(target).await,
            None => None,
        };
        // Silinen mesajın içeriği sunucuda kalmasın: satır "deleted" işaretlenir.
        if let Some(o) = orig.filter(|o| o["type"] == "msg" && o["author"] == ev["author"]) {
            want.insert(row_id(target), Want { conv: conv.into(), ts: ts(&o), kind: "ge", env: json!({ "k": "del" }), del: true });
        }
    }
}

/// Dönen: bu bilgisayarda duran grup/sunucuların kimlikleri (okunamadıysa `None`).
async fn collect_spaces(my: &My, keys: &fmt::Keys, want: &mut Wants, full: bool) -> Option<HashSet<String>> {
    if !same_account(my) {
        return None;
    }
    let recs = store::read_spaces().await.ok()?;
    if !same_account(my) {
        return None;
    }
    let added = std::mem::take(&mut *my.added.borrow_mut());
    let mut live = HashSet::new();
    let mut group_conv: HashMap<String, String> = HashMap::new();
    for rec in &recs {
        let Some(gid) = rec["gid"].as_str() else { continue };
        let gone = |k: &str| !matches!(rec[k], Value::Null | Value::Bool(false));
        if gone("removed") || gone("leaving") || rec["kind"] == "ghost" {
            continue;
        }
        let server = rec["kind"] == "server";
        let tag = if server { "sv" } else { "g" };
        let conv = keys.id(&format!("{tag}|{gid}"));
        live.insert(conv.clone());
        let ts = rec["joinedAt"].as_f64().filter(|_| server).or(rec["createdAt"].as_f64()).unwrap_or(0.0);
        want.insert(keys.id(&format!("{tag}|{gid}|rec")), Want { conv: conv.clone(), ts, kind: "rec", env: json!({ "k": tag, "rec": fmt::clean_rec(rec) }), del: false });
        if server {
            continue;
        }
        if full {
            let evs = store::events_of(gid, 0.0, 20_000, true).await;
            if !same_account(my) {
                return None;
            }
            add_group_events(keys, want, &conv, gid, &evs, false).await;
        }
        group_conv.insert(gid.to_string(), conv);
    }
    if !full {
        for (gid, conv) in &group_conv {
            let evs: Vec<Value> = added.iter().filter(|e| e["gid"] == gid.as_str()).cloned().collect();
            if !evs.is_empty() {
                add_group_events(keys, want, conv, gid, &evs, true).await;
            }
        }
    }
    Some(live)
}

// ---- gönderim ----------------------------------------------------------------

fn paused(my: &My) -> bool {
    !current(my) || !my.enabled() || my.restoring.get() || my.deleting.get()
}

fn schedule(my: &My, delay: i32) {
    if paused(my) || my.keys().is_none() {
        return;
    }
    dom::clear_timeout(my.timer.get());
    let m = my.clone();
    my.timer.set(dom::set_timeout(delay, move || dom::spawn(flush(m))));
}

async fn upload_batch(my: &My, keys: &fmt::Keys, items: &[(String, Want, String)]) -> Result<(), Fail> {
    let uid = my.uid();
    let mut rows = Vec::new();
    let mut done: Vec<(String, Sent)> = Vec::new();
    for (id, w, fp) in items {
        let mut s = Sent { fp: fp.clone(), size: 0.0, kind: w.kind.into(), conv: w.conv.clone(), skipped: None };
        match keys.seal(id, &w.env, random_iv()) {
            Ok(x) => {
                s.size = x.size as f64;
                rows.push(json!({
                    "user_id": uid, "id": id, "conv": w.conv, "ts": fmt::minute_iso(w.ts, dom::now()),
                    "v": FORMAT, "nonce": x.nonce, "ct": x.ct, "deleted": w.del,
                }));
            }
            // Yedeklenemez kayıt atlanır, değişmedikçe yeniden denenmez.
            Err(e) => {
                crate::warn!("message backup: entry skipped ({e:?})");
                s.skipped = Some(1);
            }
        }
        done.push((id.clone(), s));
    }
    if !rows.is_empty() {
        let body = Value::Array(rows);
        if !fmt::body_safe(&body.to_string()) {
            return Err(Fail::Other("unsafe upload body".into()));
        }
        within(20_000, supabase::from(TABLE).upsert(body, "user_id,id")).await?;
    }
    // Kullanım tahmini: üzerine yazılan satırın eski boyutu düşülür.
    let (mut bytes, mut count) = (0.0, 0.0);
    {
        let sent = my.sent.borrow();
        for (id, v) in &done {
            let prev = sent.get(id);
            bytes += v.size - prev.filter(|p| !p.pruned()).map_or(0.0, |p| p.size);
            count += f64::from(v.counted()) - f64::from(prev.is_some_and(Sent::counted));
        }
    }
    my.recent.borrow_mut().extend(done.iter().map(|(id, _)| id.clone()));
    save_sent(my, done.into_iter().map(|(id, v)| (id, Some(v))).collect()).await;
    let (b, c, at) = my.usage();
    my.set_usage(b + bytes, c + count, at);
    Ok(())
}

async fn delete_rows(my: &My, ids: &[String]) -> Result<(), Fail> {
    let uid = my.uid().ok_or_else(|| Fail::Net("no session".into()))?;
    for chunk in ids.chunks(100) {
        within(20_000, supabase::from(TABLE).eq("user_id", &uid).is_in("id", chunk).delete()).await?;
    }
    Ok(())
}

async fn flush(my: My) {
    let Some(keys) = my.keys() else { return };
    if paused(&my) {
        return;
    }
    if my.flushing.replace(true) {
        my.again.set(true);
        return;
    }
    let res = flush_inner(&my, &keys).await;
    my.flushing.set(false);
    if let (Err(e), true) = (res, current(&my)) {
        my.dirty_full.set(true); // eksik kalanlar sonraki taramada yeniden bulunur
        if let Fail::Other(m) = e {
            crate::warn!("message backup could not be sent: {m}");
        }
        if my.enabled() {
            set_status(&my, "offline");
            retry_later(&my, |m| schedule(&m, 0));
        }
    }
    if my.again.replace(false) {
        schedule(&my, DEBOUNCE);
    }
}

async fn flush_inner(my: &My, keys: &fmt::Keys) -> Result<(), Fail> {
    // Yedek bu arada başka cihazdan silinmiş ya da yeniden kurulmuş olabilir.
    if my.keycheck_up.get() && dom::now() - my.checked_at.get() > REMOTE_CHECK_EVERY {
        match fetch_keycheck(my).await? {
            Some(row) => match key_matches(keys, &row) {
                Some(at) => note_keycheck(my, at).await,
                None => {
                    // Başka anahtarla yeniden kurulmuş: anahtar yeniden istenir.
                    *my.keys.borrow_mut() = None;
                    boot_soon(my.clone());
                    return Ok(());
                }
            },
            None => {
                deleted_elsewhere(my).await;
                set_status(my, "off");
                return Ok(());
            }
        }
        if paused(my) {
            return Ok(());
        }
    }
    let full = my.dirty_full.replace(false);
    let mut want = Wants::new();
    if my.dirty_dm.replace(false) || full {
        collect_dms(my, keys, &mut want);
    }
    if my.dirty_keys.replace(false) || full {
        collect_keys(my, keys, &mut want).await;
    }
    let mut live = None;
    if my.dirty_spaces.replace(false) || full || !my.added.borrow().is_empty() {
        live = collect_spaces(my, keys, &mut want, full).await;
    }
    if paused(my) {
        my.dirty_full.set(true);
        return Ok(());
    }
    let (todo, gone) = {
        let sent = my.sent.borrow();
        let todo: Vec<(String, Want, String)> = want
            .into_iter()
            .filter_map(|(id, w)| {
                let fp = fmt::fingerprint(&w.env) + if w.del { "|d" } else { "" };
                let same = sent.get(&id).is_some_and(|p| p.fp == fp || p.pruned());
                (!same).then_some((id, w, fp))
            })
            .collect();
        // Bu bilgisayarda artık olmayan (ayrılınan) grup/sunucu satırları silinir.
        let gone: Vec<String> = match live.filter(|_| full) {
            Some(live) => sent.iter().filter(|(_, v)| (v.kind == "rec" || v.kind == "ge") && !v.pruned() && !live.contains(&v.conv)).map(|(id, _)| id.clone()).collect(),
            None => Vec::new(),
        };
        (todo, gone)
    };
    my.pending.set(todo.len() + gone.len());
    if my.pending.get() > 0 || !my.keycheck_up.get() {
        set_status(my, "working");
    }
    if !my.keycheck_up.get() {
        upload_keycheck(my, keys).await?;
    }
    for (i, batch) in todo.chunks(BATCH).enumerate() {
        if paused(my) {
            my.dirty_full.set(true);
            return Ok(());
        }
        upload_batch(my, keys, batch).await?;
        my.pending.set(todo.len().saturating_sub((i + 1) * BATCH) + gone.len());
        update_card_status();
    }
    if !gone.is_empty() {
        delete_rows(my, &gone).await?;
        save_sent(my, gone.iter().map(|id| (id.clone(), None)).collect()).await;
    }
    if paused(my) {
        return Ok(());
    }
    my.pending.set(0);
    my.retry.set(0);
    if !todo.is_empty() || !gone.is_empty() || my.pref_num("lastOk") == 0.0 {
        my.set_pref("lastOk", json!(dom::now_ms()));
    }
    my.save_prefs();
    let (bytes, _, at) = my.usage();
    if at == 0.0 || dom::now() - at > USAGE_EVERY || bytes > QUOTA * 0.95 {
        let _ = refresh_usage(my).await;
    }
    if my.enabled() {
        set_status(my, "ok");
    }
    Ok(())
}

struct UsageRow {
    id: String,
    ts: String,
    size: f64,
    deleted: bool,
}

/// Sunucudaki kullanım (içerik indirilmez) + kota budaması.
async fn refresh_usage(my: &My) -> Result<(), Fail> {
    let Some(uid) = my.uid().filter(|_| current(my)) else { return Ok(()) };
    let mut list: Vec<UsageRow> = Vec::new();
    let mut last = String::new();
    loop {
        let q = supabase::from(TABLE).eq("user_id", &uid).gt("id", &last).order("id", true).limit(1000);
        let page = within(20_000, q.select("id,ts,size,deleted")).await?;
        let page = page.as_array().cloned().unwrap_or_default();
        list.extend(page.iter().map(|r| UsageRow {
            id: r["id"].as_str().unwrap_or("").into(),
            ts: r["ts"].as_str().unwrap_or("").into(),
            size: r["size"].as_f64().unwrap_or(0.0),
            deleted: r["deleted"].as_bool().unwrap_or(false),
        }));
        match page.last().and_then(|r| r["id"].as_str()) {
            Some(id) if page.len() >= 1000 => last = id.to_string(),
            _ => break,
        }
    }
    let mut bytes: f64 = list.iter().map(|r| r.size).sum();
    if bytes > QUOTA {
        let mut old: Vec<(String, String, f64)> = {
            let sent = my.sent.borrow();
            list.iter()
                .filter(|r| r.id != "keycheck" && !sent.get(&r.id).is_some_and(|v| ["rec", "id", "pk"].contains(&v.kind.as_str())))
                .map(|r| (r.ts.clone(), r.id.clone(), r.size))
                .collect()
        };
        old.sort_by(|a, b| a.0.cmp(&b.0));
        let mut victims = Vec::new();
        for (_, id, size) in old {
            if bytes <= PRUNE_TO {
                break;
            }
            bytes -= size;
            victims.push(id);
        }
        if !victims.is_empty() {
            delete_rows(my, &victims).await?;
            let marks = {
                let sent = my.sent.borrow();
                victims.iter().map(|id| (id.clone(), Some(Sent { fp: "p".into(), ..sent.get(id).cloned().unwrap_or_default() }))).collect()
            };
            save_sent(my, marks).await;
            let gone: HashSet<String> = victims.into_iter().collect();
            list.retain(|r| !gone.contains(&r.id));
        }
    }
    if my.deleting.get() {
        return Ok(());
    }
    let count = list.iter().filter(|r| r.id != "keycheck" && !r.deleted).count();
    my.set_usage(list.iter().map(|r| r.size).sum(), count as f64, dom::now());
    my.save_prefs();
    update_card_status();
    Ok(())
}

// ---- geri yükleme ------------------------------------------------------------

#[derive(Default)]
struct Counts {
    dm: usize,
    groups: usize,
    gev: usize,
    servers: usize,
}

async fn restore(auto: bool) {
    let Some(my) = rt() else { return };
    if my.restoring.get() {
        return;
    }
    let refuse = |key: &str| {
        if !auto {
            toast::warn(&t(key));
        }
    };
    let Some(keys) = my.keys() else { return refuse("backup.needKey") };
    let Some(uid) = my.uid().filter(|_| supabase::available()) else { return refuse("backup.statusOffline") };
    my.restoring.set(true);
    dom::clear_timeout(my.timer.get());
    set_status(&my, "restoring");
    my.restore_rows.set(0);
    progress(Some(0));
    let res = restore_inner(&my, &keys, &uid).await;
    my.restoring.set(false);
    if !current(&my) {
        return;
    }
    progress(None);
    match res {
        Ok(Some(c)) => {
            let any = c.dm + c.groups + c.gev + c.servers > 0;
            let msg = if any {
                tv("backup.restoreDone", &[("dm", &c.dm), ("groups", &c.groups), ("gmsg", &c.gev), ("servers", &c.servers)])
            } else {
                t("backup.restoreNothing")
            };
            toast::ok(&msg);
        }
        Ok(None) => {}
        Err(Fail::Net(m) | Fail::Other(m)) => toast::danger(&(t("backup.restoreFailed") + &m)),
    }
    set_status(&my, if my.enabled() { "ok" } else { "off" });
    my.dirty_full.set(true);
    schedule(&my, 500);
}

async fn restore_inner(my: &My, keys: &fmt::Keys, uid: &str) -> Result<Option<Counts>, Fail> {
    let mut counts = Counts::default();
    let (mut dms, mut recs, mut peers) = (Vec::new(), Vec::new(), Vec::new());
    let mut evs: IndexMap<String, Vec<Value>> = IndexMap::new();
    let mut identity = None;
    let mut sent: Vec<(String, Option<Sent>)> = Vec::new();
    let mut last = String::new();
    loop {
        let q = supabase::from(TABLE).eq("user_id", uid).gt("id", &last).order("id", true).limit(PAGE);
        let page = within(30_000, q.select("id,conv,ts,v,nonce,ct,deleted")).await?;
        let page = page.as_array().cloned().unwrap_or_default();
        for row in &page {
            let id = row["id"].as_str().unwrap_or("");
            if id == "keycheck" {
                continue;
            }
            let Some(mut env) = open_row(keys, row) else { continue };
            let mark = |kind: &str, del: bool, env: &Value| {
                let size = row["ct"].as_str().map_or(0, |c| c.len().saturating_sub(2) / 2) as f64;
                let fp = fmt::fingerprint(env) + if del { "|d" } else { "" };
                (id.to_string(), Some(Sent { fp, size, kind: kind.into(), conv: row["conv"].as_str().unwrap_or("").into(), skipped: None }))
            };
            if row["deleted"].as_bool().unwrap_or(false) || env["k"] == "del" {
                sent.push(mark("ge", true, &env));
                continue;
            }
            let fid_ok = env["f"].as_str().is_some_and(fmt::valid_fid);
            match env["k"].as_str().unwrap_or("") {
                "dm" if fid_ok && env["id"].is_string() => {
                    sent.push(mark("dm", false, &env));
                    dms.push(env);
                }
                k @ ("g" | "sv") if env["rec"]["gid"].is_string() && env["rec"]["key"].is_string() => {
                    let server = k == "sv";
                    let m = mark("rec", false, &env);
                    recs.push((server, env["rec"].take(), m));
                }
                "ge" if env["ev"]["gid"].is_string() && env["ev"]["id"].is_string() => {
                    sent.push(mark("ge", false, &env));
                    let ev = env["ev"].take();
                    evs.entry(ev["gid"].as_str().unwrap_or("").to_string()).or_default().push(ev);
                }
                "id" if env["id"].is_object() => {
                    sent.push(mark("id", false, &env));
                    identity = Some(env["id"].take());
                }
                "pk" if fid_ok => {
                    sent.push(mark("pk", false, &env));
                    peers.push(env);
                }
                _ => {}
            }
        }
        my.restore_rows.set(my.restore_rows.get() + page.len());
        if !current(my) {
            return Ok(None);
        }
        progress(Some(my.restore_rows.get()));
        match page.last().and_then(|r| r["id"].as_str()) {
            Some(id) if page.len() >= PAGE as usize => last = id.to_string(),
            _ => break,
        }
    }
    if !same_account(my) {
        return Ok(None);
    }
    // Kimlik gruplardan önce: bu cihaz grup olaylarını hesap anahtarıyla imzalasın.
    if let Some(id) = identity {
        if crypto::install_account_identity(&id).await == "conflict" {
            crate::warn!("message backup: the saved account identity differs from the one on this device");
        }
        if !same_account(my) {
            return Ok(None);
        }
    }
    for env in &peers {
        crypto::import_peer(env["f"].as_str().unwrap_or(""), env);
    }
    if !dms.is_empty() {
        counts.dm = merge_dms(&dms);
        crate::dm::save_dms();
    }

    let (mut adopt_g, mut adopt_s) = (Vec::new(), Vec::new());
    if !recs.is_empty() || !evs.is_empty() {
        let read = store::read_spaces().await.map_err(|e| Fail::Other(js::js_err(e)))?;
        let gid_of = |r: &Value| r["gid"].as_str().unwrap_or("").to_string();
        let mut local: HashMap<String, Value> = read.into_iter().map(|r| (gid_of(&r), r)).collect();
        for (server, mut rec, mark) in recs {
            if (rec["kind"] == "server") != server {
                continue;
            }
            let gid = gid_of(&rec);
            if !local.contains_key(&gid) {
                if server {
                    for k in ["unread", "mentions", "readAt"] {
                        rec[k] = json!({});
                    }
                    rec["lastCh"] = Value::Null;
                } else {
                    rec["unread"] = json!(0);
                }
                if !same_account(my) {
                    return Ok(None);
                }
                store::put_space(&rec).await.map_err(|e| Fail::Other(js::js_err(e)))?;
                local.insert(gid, rec.clone());
                if server {
                    counts.servers += 1;
                    adopt_s.push(rec);
                } else {
                    counts.groups += 1;
                    adopt_g.push(rec);
                }
            }
            sent.push(mark);
        }
        for (gid, list) in &evs {
            let ok = local.get(gid).is_some_and(|r| r["kind"] != "server" && r["kind"] != "ghost" && matches!(r["removed"], Value::Null | Value::Bool(false)));
            if ok && same_account(my) {
                counts.gev += store::add_events(list.clone()).await.len();
            }
        }
    }
    save_sent(my, sent).await;
    if !same_account(my) {
        return Ok(None);
    }
    for rec in &adopt_g {
        groups::adopt(rec).await;
    }
    for rec in &adopt_s {
        servers::adopt(rec).await;
    }
    let doc = dom::document();
    if counts.gev > 0 {
        for gid in evs.keys() {
            dom::dispatch_custom(doc.as_ref(), "ts:group", &crate::jsobj! { "gid" => gid.as_str() });
        }
    }
    if state::with(|s| s.active_dm.is_some()) {
        crate::dm::render_dms();
    }
    crate::shell::dm::render_list();
    crate::space::group_view::render_messages(false);
    dom::dispatch_custom(doc.as_ref(), "ts:servers", &js::obj());
    my.set_pref("restoredAt", json!(dom::now_ms()));
    my.save_prefs();
    Ok(Some(counts))
}

/// Kimlikle tekilleştirir; bu bilgisayarda olan mesaj buradaki gibi kalır.
fn merge_dms(envs: &[Value]) -> usize {
    state::with_mut(|s| {
        let mut added = 0;
        let mut index: HashMap<String, HashMap<String, usize>> = HashMap::new();
        for env in envs {
            let (fid, id) = (env["f"].as_str().unwrap_or(""), env["id"].as_str().unwrap_or(""));
            let slot = s.dms.entry(fid).or_insert_with(|| json!([]));
            if !slot.is_array() {
                *slot = json!([]);
            }
            let Some(list) = slot.as_array_mut() else { continue };
            let ids = index.entry(fid.to_string()).or_insert_with(|| {
                let mut m = HashMap::new();
                for (i, x) in list.iter().enumerate() {
                    for k in std::iter::once(&x["id"]).chain(x["mergedIds"].as_array().into_iter().flatten()) {
                        if let Some(k) = k.as_str() {
                            m.entry(k.to_string()).or_insert(i);
                        }
                    }
                }
                m
            });
            if let Some(local) = ids.get(id).and_then(|i| list.get_mut(*i)) {
                if env["n"].as_i64().unwrap_or(0) > local["count"].as_i64().unwrap_or(1) {
                    local["count"] = env["n"].clone();
                }
                if env["rx"].is_object() && local["reactions"].is_null() {
                    local["reactions"] = env["rx"].clone();
                }
                continue;
            }
            ids.insert(id.to_string(), list.len());
            list.push(fmt::dm_from_envelope(env));
            added += 1;
        }
        for fid in index.keys() {
            if let Some(l) = s.dms.get_mut(fid).and_then(Value::as_array_mut) {
                l.sort_by(|a, b| a["timestamp"].as_f64().unwrap_or(0.0).total_cmp(&b["timestamp"].as_f64().unwrap_or(0.0)));
            }
        }
        added
    })
}

/// Hesaba ait tüm satırları siler; yedekleme de kapanır, anahtar burada kalır.
async fn delete_server_backup() {
    let Some((my, uid)) = rt().and_then(|m| m.uid().map(|u| (m, u))) else {
        return toast::warn(&t("backup.statusOffline"));
    };
    // Süren gönderim, silmenin ardından satır eklemesin.
    my.deleting.set(true);
    dom::clear_timeout(my.timer.get());
    for _ in 0..125 {
        if !my.flushing.get() {
            break;
        }
        dom::sleep(200).await;
    }
    let res = within(30_000, supabase::from(TABLE).eq("user_id", &uid).delete()).await;
    if let Err(Fail::Net(m) | Fail::Other(m)) = res {
        my.deleting.set(false);
        my.dirty_full.set(true);
        schedule(&my, DEBOUNCE);
        return toast::danger(&(t("backup.deleteFailed") + &m));
    }
    clear_sent(&my).await;
    forget_uploads(&my);
    my.deleting.set(false);
    set_status(&my, "off");
    toast::ok(&t("backup.deleted"));
}

fn set_enabled(on: bool) {
    let Some(my) = rt() else { return };
    my.set_pref("enabled", json!(on));
    my.save_prefs();
    if !on {
        dom::clear_timeout(my.timer.get());
        set_status(&my, "off");
    } else if my.keys().is_some() {
        my.dirty_full.set(true);
        set_status(&my, "working");
        schedule(&my, 200);
    } else {
        my.retry.set(0);
        boot_soon(my);
    }
}

// ---- arayüz ------------------------------------------------------------------

fn progress(n: Option<usize>) {
    let el = dom::by_id("backup-progress");
    match n {
        None => {
            if let Some(el) = el {
                dom::remove_el(&el);
            }
        }
        Some(n) => {
            let el = el.unwrap_or_else(|| {
                let el = dom::create_with("div", "backup-progress", "");
                el.set_id("backup-progress");
                dom::set_attr(&el, "role", "status");
                dom::set_attr(&el, "aria-live", "polite");
                let _ = dom::body().append_child(&el);
                el
            });
            el.set_inner_html(&format!(
                r#"{}<span class="backup-progress-text">{}</span><span class="backup-progress-bar" aria-hidden="true"><span></span></span>"#,
                icon("refresh", 15),
                dom::esc(&restoring_text(n))
            ));
        }
    }
    update_card_status();
}

fn restoring_text(n: usize) -> String {
    if n > 0 { tv("backup.restoring", &[("n", &n)]) } else { t("backup.restoringStart") }
}

fn format_bytes(b: f64) -> String {
    let locale = i18n::locale_tag(&i18n::lang());
    let f = |v: f64| String::from(js_sys::Number::from(v).to_locale_string(&locale));
    let mb = 1024.0 * 1024.0;
    if b < mb { format!("{} KB", f((b.max(0.0) / 1024.0).round())) } else { format!("{} MB", f((b / mb * 10.0).round() / 10.0)) }
}

fn status_info() -> (&'static str, String) {
    let Some(my) = rt() else { return ("idle", t("backup.statusNever")) };
    let working = my.status.get() == "working";
    match my.status.get() {
        "needKey" => ("warn", t("backup.needKey")),
        "noserver" | "offline" => ("warn", t("backup.statusOffline")),
        "off" => ("idle", t("backup.statusOff")),
        "restoring" => ("checking", restoring_text(my.restore_rows.get())),
        _ if working && my.pending.get() > 0 => ("checking", tv("backup.statusPending", &[("n", &my.pending.get())])),
        _ if my.pref_num("lastOk") == 0.0 => {
            if working { ("checking", t("backup.statusWorking")) } else { ("idle", t("backup.statusNever")) }
        }
        _ => {
            let (bytes, count, at) = my.usage();
            let count = if at != 0.0 { count as usize } else { my.sent.borrow().values().filter(|v| v.counted()).count() };
            let time = i18n::format_date_time(my.pref_num("lastOk"));
            ("ok", tv("backup.statusLine", &[("time", &time), ("count", &count), ("used", &format_bytes(bytes)), ("quota", &format_bytes(QUOTA))]))
        }
    }
}

fn update_card_status() {
    let Some(card) = dom::by_id("backup-status") else { return };
    let (kind, text) = status_info();
    dom::set_attr(&card, "data-state", kind);
    if let Some(el) = dom::qs_in(&card, ".backup-status-text").filter(|e| dom::text_of(e) != text) {
        dom::set_text(&el, &text);
    }
    let my = rt();
    let disable = |id: &str, off: bool| {
        if let Some(b) = dom::by_id(id) {
            js::set(b.as_ref(), "disabled", off);
        }
    };
    let busy = my.as_ref().is_none_or(|m| m.restoring.get() || m.deleting.get());
    disable("backup-restore-btn", busy || my.as_ref().is_none_or(|m| m.keys().is_none()));
    disable("backup-delete-btn", busy || my.as_ref().is_none_or(|m| m.uid().is_none()));
    if let Some(m) = my {
        dom::set_checked("backup-enabled", m.enabled());
    }
}

/// Ayarlardaki yedek kartını çizer.
pub fn render_card() {
    let Some(card) = dom::by_id("settings-backup-card") else { return };
    let (fid, kind) = state::with(|s| (s.friend_id.clone(), s.account_kind.clone()));
    if !fid.is_empty() && !rt().is_some_and(|r| r.fid == fid && r.kind == kind) {
        start();
    }
    let e = |k: &str| dom::esc(&t(k));
    let head = format!(r#"<h3 class="settings-section-title backup-title">{}<span>{}</span></h3>"#, icon("shield", 15), e("backup.title"));
    if kind != "cloud" {
        card.set_inner_html(&format!(
            r#"{head}<div class="settings-callout net-callout" role="note">{}<p>{}</p></div>
<button type="button" id="backup-go-migrate" class="settings-test-button net-go-account">{}<span>{}</span></button>"#,
            icon("info", 18),
            e("backup.legacy"),
            icon("server", 15),
            e("backup.goMigrate")
        ));
        dom::on_click("backup-go-migrate", |_| {
            if let Some(el) = dom::by_id("settings-login-code-legacy").or_else(|| dom::by_id("settings-migrate-legacy")) {
                let _ = js::call(el.as_ref(), "scrollIntoView", &[crate::jsobj! { "block" => "center", "behavior" => "smooth" }]);
            }
            dom::set_timeout(250, || dom::focus_id("settings-migrate-legacy"));
        });
        return;
    }
    let facts: String = [("check", "backup.what"), ("image", "backup.noMedia"), ("lock", "backup.encrypted"), ("alert", "backup.lost")]
        .iter()
        .map(|(i, k)| format!("<li>{}<span>{}</span></li>", icon(i, 15), e(k)))
        .collect();
    card.set_inner_html(&format!(
        r#"{head}<div class="settings-row net-switch-row backup-switch-row">
<div><strong id="backup-enabled-label">{}</strong><p id="backup-enabled-desc">{}</p></div>
<label class="switch"><input type="checkbox" id="backup-enabled" aria-labelledby="backup-enabled-label" aria-describedby="backup-enabled-desc"><span class="slider round"></span></label>
</div>
<p id="backup-status" class="backup-status" role="status" aria-live="polite"><span class="net-dot" aria-hidden="true"></span><span class="backup-status-text"></span></p>
<ul class="backup-facts">{facts}</ul>
<div class="net-actions backup-actions">
<button type="button" id="backup-restore-btn" class="settings-test-button net-go-account">{}<span>{}</span></button>
<button type="button" id="backup-delete-btn" class="settings-test-button net-danger-btn">{}<span>{}</span></button>
</div>"#,
        e("backup.switch"),
        e("backup.switchDesc"),
        icon("refresh", 15),
        e("backup.restore"),
        icon("trash", 15),
        e("backup.delete")
    ));
    dom::set_checked("backup-enabled", rt().is_none_or(|r| r.enabled()));
    dom::on_id("backup-enabled", "change", |_| set_enabled(dom::checked("backup-enabled")));
    dom::on_click("backup-restore-btn", |_| dom::spawn(restore(false)));
    dom::on_click("backup-delete-btn", |_| {
        dom::spawn(async {
            if crate::modals::confirm_with(&t("backup.deleteTitle"), &t("backup.deleteConfirm"), true, &t("backup.deleteYes")).await {
                delete_server_backup().await;
            }
        })
    });
    update_card_status();
    if let Some(my) = rt().filter(|m| m.keys().is_some() && dom::now() - m.usage().2 > 60_000.0) {
        dom::spawn(async move {
            let _ = refresh_usage(&my).await;
        });
    }
}

pub fn is_active() -> bool {
    rt().is_some_and(|m| m.keys().is_some() && m.enabled()) && state::with(|s| s.account_kind == "cloud")
}

// ---- olay kancaları ----------------------------------------------------------

/// Geri yükleme sürerken gelen değişiklik kaçmaz: sonunda tam tarama yapılır.
fn mark(f: impl FnOnce(&My)) {
    if let Some(my) = rt().filter(|m| m.keys().is_some()) {
        f(&my);
        schedule(&my, DEBOUNCE);
    }
}

pub fn note_dm_change() {
    mark(|m| m.dirty_dm.set(true));
}

fn hook_once() {
    if HOOKED.with(|h| h.replace(true)) {
        return;
    }
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:group", |e| {
        let d = e.dyn_ref::<web_sys::CustomEvent>().map(|c| c.detail()).unwrap_or(JsValue::NULL);
        mark(|m| {
            let new = js::get_arr(&d, "added");
            let new = new.iter().filter_map(js::from_js::<Value>);
            m.added.borrow_mut().extend(new.filter(|r| r["type"].as_str().is_some_and(|t| GROUP_TYPES.contains(&t))));
            if js::get_bool(&d, "removed").unwrap_or(false) {
                m.dirty_full.set(true);
            }
            m.dirty_spaces.set(true);
        });
    });
    dom::on_el(doc.as_ref(), "ts:servers", |_| mark(|m| m.dirty_spaces.set(true)));
    for ev in ["ts:identity", "ts:peerkeys"] {
        dom::on_el(doc.as_ref(), ev, |_| mark(|m| m.dirty_keys.set(true)));
    }
    dom::on_el(dom::window().as_ref(), "online", |_| {
        let Some(my) = rt() else { return };
        if my.keys().is_some() {
            schedule(&my, 500);
        } else if my.status.get() == "offline" {
            my.retry.set(0);
            boot_soon(my);
        }
    });
}
