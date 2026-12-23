//! Identities (ECDSA P-256 signing + ECDH P-256 agreement), friends' keys
//! (TOFU) and the group/server crypto helpers (port of js/space/crypto.js).
//!
//! İki tür kimlik:
//! * account: HESAP kimliği, hesabın tüm cihazlarında aynı. Özel anahtarlar
//!   yerel kabuğun `account_identity` deposunda (DPAPI, PKCS#8); burada yalnızca
//!   dışa aktarılamaz CryptoKey. Yalnızca hesabın kaynak cihazı üretir; kodla
//!   eklenen cihaz onu yedekten ya da acct_dev kanalından alır.
//! * device: eski sürümün cihaz başına anahtarı (IndexedDB `ts-identity`). Göç
//!   için ve eski sürüm üyeli gruplara imza için kalır.
//!
//! Wire formats are unchanged: base64 SPKI public keys, P1363 signatures over
//! `teamsync_core::canonical`, HKDF-SHA256 → AES-256-GCM key wrapping.

use crate::{dom, js, state, storage, toast};
use base64::Engine;
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use wasm_bindgen::prelude::*;
use web_sys::*;

const ID_DB: &str = "ts-identity";

pub fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
pub fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).unwrap_or_default()
}

fn subtle() -> SubtleCrypto {
    dom::window().crypto().expect("crypto").subtle()
}

async fn sc(method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    js::call_async(subtle().as_ref(), method, args).await
}

fn u8a(bytes: &[u8]) -> JsValue {
    js_sys::Uint8Array::from(bytes).into()
}

fn buf_bytes(v: &JsValue) -> Vec<u8> {
    js_sys::Uint8Array::new(v).to_vec()
}

fn usages(list: &[&str]) -> JsValue {
    js::arr(list.iter().map(|u| JsValue::from_str(u)))
}

fn ec(name: &str) -> JsValue {
    crate::jsobj! { "name" => name, "namedCurve" => "P-256" }
}

// ------------------------------------------------------------- identity

const MIG_T: &str = "ts-acct-migrate-v1";

#[derive(Clone)]
pub struct Identity {
    sign: JsValue,
    dh: JsValue,
    pub ik: String,
    pub ek: String,
}

impl Identity {
    fn keys(&self) -> Value {
        json!({ "ik": self.ik, "ek": self.ek })
    }
    fn has(&self, public: &str) -> bool {
        self.ik == public || self.ek == public
    }
}

#[derive(Clone)]
struct Ids {
    fid: String,
    account: Option<Identity>,
    device: Option<Identity>,
    mig: Option<Value>,
}

impl Ids {
    fn primary(&self) -> Option<&Identity> {
        self.account.as_ref().or(self.device.as_ref())
    }
}

type Waiters = Vec<Box<dyn FnOnce(Option<Ids>)>>;

thread_local! {
    static IDS: RefCell<Option<Ids>> = const { RefCell::new(None) };
    /// Yükleme sürerken gelen çağrılar aynı sonucu bekler (iki kez üretilmesin).
    static LOADING: RefCell<HashMap<String, Waiters>> = RefCell::new(HashMap::new());
    static ACCOUNT_TRY: Cell<f64> = const { Cell::new(0.0) };
    static ACCOUNT_RETRYING: Cell<bool> = const { Cell::new(false) };
    static PUB_CACHE: RefCell<HashMap<String, JsValue>> = RefCell::new(HashMap::new());
    static PEERS: RefCell<(Option<String>, Map<String, Value>)> = RefCell::new((None, Map::new()));
}

async fn idb_req(r: &IdbRequest) -> Result<JsValue, JsValue> {
    crate::idb::req(r).await
}

async fn idb() -> Result<IdbDatabase, JsValue> {
    crate::idb::open(ID_DB, 1, |db, _| {
        let _ = db.create_object_store("keys");
    })
    .await
}

async fn idb_get(key: &str) -> Result<Option<JsValue>, JsValue> {
    let st = idb().await?.transaction_with_str("keys")?.object_store("keys")?;
    let v = idb_req(&st.get(&key.into())?).await?;
    Ok((!js::is_nullish(&v)).then_some(v))
}

async fn idb_put(key: &str, value: &JsValue) -> Result<(), JsValue> {
    let st = idb().await?.transaction_with_str_and_mode("keys", IdbTransactionMode::Readwrite)?.object_store("keys")?;
    idb_req(&st.put_with_key(value, &key.into())?).await?;
    Ok(())
}

async fn export_b64(format: &str, key: &JsValue) -> Result<String, JsValue> {
    Ok(b64(&buf_bytes(&sc("exportKey", &[format.into(), key.clone()]).await?)))
}

async fn export_spki(public: &JsValue) -> Result<String, JsValue> {
    export_b64("spki", public).await
}

pub fn migration_statement(fid: &str, ik: &str, ek: &str) -> Value {
    json!({ "t": MIG_T, "fid": fid, "ik": ik, "ek": ek })
}

/// Hesap kimliğini bu cihaz üretebilir mi? Kodla eklenmiş hesaplar asla üretmez
/// (aynı hesabın iki kimliği olur, arkadaşlar "anahtar değişti" uyarısı görür);
/// hesap türü henüz belli değilse de üretilmez.
fn may_create_account() -> bool {
    match state::with(|s| s.account_kind.clone()).as_str() {
        "legacy" => true,
        "cloud" => !crate::accounts::is_imported_slot(crate::accounts::current_slot()),
        _ => false,
    }
}

async fn load_device(fid: &str, create: bool) -> Result<Option<Identity>, JsValue> {
    let rec = match idb_get(fid).await {
        Ok(Some(r)) => r,
        Ok(None) if create => {
            let sign = sc("generateKey", &[ec("ECDSA"), false.into(), usages(&["sign", "verify"])]).await?;
            let dh = sc("generateKey", &[ec("ECDH"), false.into(), usages(&["deriveBits"])]).await?;
            let ik = export_spki(&js::get(&sign, "publicKey")).await?;
            let ek = export_spki(&js::get(&dh, "publicKey")).await?;
            let rec = crate::jsobj! { "sign" => sign, "dh" => dh, "ik" => ik, "ek" => ek, "createdAt" => dom::now() };
            idb_put(fid, &rec).await?;
            rec
        }
        Ok(None) => return Ok(None),
        // Okuma hatasında yeni anahtar üretmek var olanın üzerine yazardı.
        Err(e) if create => return Err(e),
        Err(_) => return Ok(None),
    };
    Ok(Some(Identity {
        sign: js::get_path(&rec, &["sign", "privateKey"]),
        dh: js::get_path(&rec, &["dh", "privateKey"]),
        ik: js::get_str(&rec, "ik").unwrap_or_default(),
        ek: js::get_str(&rec, "ek").unwrap_or_default(),
    }))
}

async fn import_account(rec: &Value) -> Result<Identity, JsValue> {
    let s = |k: &str| rec[k].as_str().unwrap_or("").to_string();
    let sk = sc("importKey", &["pkcs8".into(), u8a(&unb64(&s("sk"))), ec("ECDSA"), false.into(), usages(&["sign"])]).await?;
    let dk = sc("importKey", &["pkcs8".into(), u8a(&unb64(&s("dk"))), ec("ECDH"), false.into(), usages(&["deriveBits"])]).await?;
    Ok(Identity { sign: sk, dh: dk, ik: s("ik"), ek: s("ek") })
}

async fn sign_with(private: &JsValue, obj: &Value) -> Result<String, JsValue> {
    let data = teamsync_core::canonical::canonical(obj);
    let sig = sc("sign", &[ecdsa_params(), private.clone(), u8a(data.as_bytes())]).await?;
    Ok(b64(&buf_bytes(&sig)))
}

async fn load_account(fid: &str, device: Option<&Identity>) -> Result<Option<(Identity, Option<Value>)>, JsValue> {
    let mut rec = crate::bridge::account_identity(fid, "get", None).await;
    if rec.is_null() && may_create_account() {
        // Üretim anında DIŞA AKTARILABİLİR (kendi cihazlara taşınabilsin); ham
        // bayt yalnızca yerel kabuğun DPAPI deposuna yazılır.
        let sign = sc("generateKey", &[ec("ECDSA"), true.into(), usages(&["sign", "verify"])]).await?;
        let dh = sc("generateKey", &[ec("ECDH"), true.into(), usages(&["deriveBits"])]).await?;
        let ik = export_spki(&js::get(&sign, "publicKey")).await?;
        let ek = export_spki(&js::get(&dh, "publicKey")).await?;
        let mut out = json!({
            "v": 1, "fid": fid,
            "sk": export_b64("pkcs8", &js::get(&sign, "privateKey")).await?,
            "dk": export_b64("pkcs8", &js::get(&dh, "privateKey")).await?,
            "ik": ik, "ek": ek,
        });
        // Göç kanıtı: eski cihaz anahtarı yeni hesap anahtarlarını imzalar.
        if let Some(d) = device {
            let sig = sign_with(&d.sign, &migration_statement(fid, &ik, &ek)).await?;
            out["mig"] = json!({ "ik": d.ik, "sig": sig });
        }
        rec = crate::bridge::account_identity(fid, "set", Some(&out)).await;
    }
    if rec["fid"].as_str() != Some(fid) {
        return Ok(None);
    }
    let mig = Some(rec["mig"].clone()).filter(Value::is_object);
    Ok(Some((import_account(&rec).await?, mig)))
}

fn announce_identity(fid: &str) {
    let fid = fid.to_string();
    dom::set_timeout(0, move || {
        dom::dispatch_custom(dom::document().as_ref(), "ts:identity", &crate::jsobj! { "fid" => fid, "account" => true });
    });
}

async fn build_ids(fid: &str) -> Option<Ids> {
    let existing = load_device(fid, false).await.ok().flatten();
    let account = match load_account(fid, existing.as_ref()).await {
        Ok(a) => a,
        Err(e) => {
            crate::warn!("account identity could not be loaded: {}", js::js_err(e));
            None
        }
    };
    // Hesap kimliği yoksa (kodla eklenmiş, henüz gelmedi) eski davranış: cihaz anahtarı.
    let device = match existing {
        Some(d) => Some(d),
        None if account.is_some() => None,
        None => match load_device(fid, true).await {
            Ok(d) => d,
            Err(e) => {
                crate::warn!("identity keys unavailable: {}", js::js_err(e));
                return None;
            }
        },
    };
    let (account, mig) = match account {
        Some((a, m)) => (Some(a), m),
        None => (None, None),
    };
    Some(Ids { fid: fid.to_string(), account, device, mig })
}

fn cur() -> Option<Ids> {
    let fid = state::friend_id();
    IDS.with(|i| i.borrow().as_ref().filter(|i| i.fid == fid).cloned())
}

/// Hesap kimliği sonradan geldiyse belleğe ekler.
fn adopt_account(fid: &str, account: Identity, mig: Option<Value>) {
    let added = state::friend_id() == fid
        && IDS.with(|i| match i.borrow_mut().as_mut() {
            Some(r) if r.fid == fid && r.account.is_none() => {
                r.account = Some(account);
                r.mig = mig;
                true
            }
            _ => false,
        });
    if added {
        announce_identity(fid);
    }
}

async fn ensure_ids() -> Option<Ids> {
    let fid = state::friend_id();
    if fid.is_empty() {
        return None;
    }
    if let Some(r) = cur() {
        if r.account.is_none() && !ACCOUNT_RETRYING.with(|a| a.get()) && dom::now() - ACCOUNT_TRY.with(|a| a.get()) > 5000.0 {
            ACCOUNT_RETRYING.with(|a| a.set(true));
            ACCOUNT_TRY.with(|a| a.set(dom::now()));
            if let Ok(Some((acct, mig))) = load_account(&fid, r.device.as_ref()).await {
                adopt_account(&fid, acct, mig);
            }
            ACCOUNT_RETRYING.with(|a| a.set(false));
            return cur().or(Some(r));
        }
        return Some(r);
    }
    let waiting = LOADING.with(|l| {
        l.borrow_mut().get_mut(&fid).map(|list| {
            let (tx, rx) = crate::modals::futures_oneshot::<Option<Ids>>();
            list.push(Box::new(tx));
            rx
        })
    });
    if let Some(rx) = waiting {
        return rx.await.flatten();
    }
    LOADING.with(|l| l.borrow_mut().insert(fid.clone(), Vec::new()));
    ACCOUNT_TRY.with(|a| a.set(dom::now()));
    let r = build_ids(&fid).await;
    // Başka bir hesaba geçildiyse etkin kimliğe dokunma.
    if let Some(ids) = r.as_ref().filter(|_| state::friend_id() == fid) {
        IDS.with(|i| *i.borrow_mut() = Some(ids.clone()));
        if ids.account.is_some() {
            announce_identity(&fid);
        }
    }
    let waiters = LOADING.with(|l| l.borrow_mut().remove(&fid)).unwrap_or_default();
    for f in waiters {
        f(r.clone());
    }
    r
}

/// Birincil kimliğin açık anahtarları `{ik, ek}` (hesap, yoksa cihaz);
/// gerekirse yükler/üretir.
pub async fn ensure_identity() -> Option<Value> {
    ensure_ids().await.and_then(|r| r.primary().map(Identity::keys))
}

/// `{ik, ek}` for profile answers and invites (creates the identity once).
pub async fn public_keys() -> Option<Value> {
    ensure_identity().await
}

pub fn public_keys_sync() -> Option<Value> {
    cur().and_then(|r| r.primary().map(Identity::keys))
}

pub fn account_keys_sync() -> Option<Value> {
    cur().and_then(|r| r.account.map(|a| a.keys()))
}

pub fn device_keys_sync() -> Option<Value> {
    cur().and_then(|r| r.device.map(|d| d.keys()))
}

/// `{ik, sig}`: eski cihaz anahtarının hesap anahtarlarını onayladığı imza.
pub fn migration_proof_sync() -> Option<Value> {
    cur().filter(|r| r.account.is_some()).and_then(|r| r.mig)
}

/// ik veya ek ile eşleşen (bu cihazda özel anahtarı olan) kimlik; yoksa birincil.
pub async fn identity_for(public: &str) -> Option<Identity> {
    let r = ensure_ids().await?;
    let hit = [r.account.as_ref(), r.device.as_ref()].into_iter().flatten().find(|x| x.has(public)).or(r.primary()).cloned();
    hit
}

/// Bu açık anahtarın özel anahtarı bu cihazda mı?
pub fn holds(public: &str) -> bool {
    !public.is_empty() && cur().is_some_and(|r| [r.account.as_ref(), r.device.as_ref()].into_iter().flatten().any(|x| x.has(public)))
}

/// Kendi diğer cihazıma (yedek / acct_dev) taşınacak kimlik. Ham özel anahtar
/// ŞİFRELENMEDEN hiçbir yere gönderilmemeli ve günlüğe yazılmamalı.
pub async fn export_account_identity() -> Option<Value> {
    let fid = state::friend_id();
    if fid.is_empty() {
        return None;
    }
    let rec = crate::bridge::account_identity(&fid, "get", None).await;
    if rec["fid"].as_str() != Some(fid.as_str()) {
        return None;
    }
    let mut out = json!({ "fid": fid, "sk": rec["sk"], "dk": rec["dk"], "ik": rec["ik"], "ek": rec["ek"] });
    if rec["mig"].is_object() {
        out["mig"] = json!({ "ik": rec["mig"]["ik"], "sig": rec["mig"]["sig"] });
    }
    Some(out)
}

async fn pair_matches(private: &str, public: &str, alg: &str) -> Result<bool, JsValue> {
    let (pu, vu): (&[&str], &[&str]) = if alg == "ECDSA" { (&["sign"], &["verify"]) } else { (&["deriveBits"], &[]) };
    let private = sc("importKey", &["pkcs8".into(), u8a(&unb64(private)), ec(alg), true.into(), usages(pu)]).await?;
    let public = sc("importKey", &["spki".into(), u8a(&unb64(public)), ec(alg), true.into(), usages(vu)]).await?;
    let a = sc("exportKey", &["jwk".into(), private]).await?;
    let b = sc("exportKey", &["jwk".into(), public]).await?;
    let same = |k: &str| js::get_str(&a, k).is_some() && js::get_str(&a, k) == js::get_str(&b, k);
    Ok(js::get_str(&a, "crv").as_deref() == Some("P-256") && same("x") && same("y"))
}

fn identity_b64(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| (80..=400).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')))
}

/// Kendi diğer cihazımdan gelen hesap kimliğini kurar. Dönüş: "ok" | "same" |
/// "conflict" | "invalid".
pub async fn install_account_identity(m: &Value) -> &'static str {
    let fid = state::friend_id();
    let part = |k: &str| identity_b64(&m[k]).map(str::to_string);
    let (Some(sk), Some(dk), Some(ik), Some(ek)) = (part("sk"), part("dk"), part("ik"), part("ek")) else { return "invalid" };
    if fid.is_empty() || m["fid"].as_str() != Some(fid.as_str()) {
        return "invalid";
    }
    if !pair_matches(&sk, &ik, "ECDSA").await.unwrap_or(false) || !pair_matches(&dk, &ek, "ECDH").await.unwrap_or(false) {
        return "invalid";
    }
    if let Some(a) = ensure_ids().await.and_then(|r| r.account) {
        return if a.ik == ik && a.ek == ek { "same" } else { "conflict" };
    }
    let mut rec = json!({ "v": 1, "fid": fid, "sk": sk, "dk": dk, "ik": ik, "ek": ek });
    if let (Some(mik), Some(sig)) = (identity_b64(&m["mig"]["ik"]), m["mig"]["sig"].as_str()) {
        rec["mig"] = json!({ "ik": mik, "sig": sig });
    }
    let saved = crate::bridge::account_identity(&fid, "set", Some(&rec)).await;
    if saved["ik"].as_str() != Some(ik.as_str()) || saved["ek"].as_str() != Some(ek.as_str()) {
        return "conflict";
    }
    let Ok(acct) = import_account(&saved).await else { return "invalid" };
    adopt_account(&fid, acct, Some(saved["mig"].clone()).filter(Value::is_object));
    "ok"
}

pub fn forget_identity() {
    IDS.with(|i| *i.borrow_mut() = None);
}

async fn import_pub(spki_b64: &str, kind: &str) -> Result<JsValue, JsValue> {
    let key = format!("{kind}:{spki_b64}");
    if let Some(k) = PUB_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Ok(k);
    }
    let (alg, use_) = if kind == "ik" { (ec("ECDSA"), usages(&["verify"])) } else { (ec("ECDH"), usages(&[])) };
    let k = sc("importKey", &["spki".into(), u8a(&unb64(spki_b64)), alg, true.into(), use_]).await?;
    PUB_CACHE.with(|c| c.borrow_mut().insert(key, k.clone()));
    Ok(k)
}

fn ecdsa_params() -> JsValue {
    crate::jsobj! { "name" => "ECDSA", "hash" => "SHA-256" }
}

/// Birincil kimlikle (hesap, yoksa cihaz) imzalar.
pub async fn sign(obj: &Value) -> Option<String> {
    sign_as(obj, "").await
}

/// `ik` bu cihazdaki kimliklerden biriyse onunla, değilse birincille imzalar.
pub async fn sign_as(obj: &Value, ik: &str) -> Option<String> {
    let id = identity_for(ik).await?;
    sign_with(&id.sign, obj).await.ok()
}

pub async fn verify(ik_b64: &str, obj: &Value, sig_b64: &str) -> bool {
    let r: Result<bool, JsValue> = async {
        let k = import_pub(ik_b64, "ik").await?;
        let data = teamsync_core::canonical::canonical(obj);
        let ok = sc("verify", &[ecdsa_params(), k, u8a(&unb64(sig_b64)), u8a(data.as_bytes())]).await?;
        Ok(ok.as_bool().unwrap_or(false))
    }
    .await;
    r.unwrap_or(false)
}

/// AES-GCM key from a base64 raw key (group/server keys).
pub async fn aes_key(raw_b64: &str) -> Result<JsValue, JsValue> {
    sc("importKey", &["raw".into(), u8a(&unb64(raw_b64)), crate::jsobj! { "name" => "AES-GCM" }, false.into(), usages(&["encrypt", "decrypt"])]).await
}

pub async fn encrypt(key: &JsValue, text: &str) -> Result<(String, String), JsValue> {
    let iv = crate::util::random_bytes(12);
    let ct = sc("encrypt", &[crate::jsobj! { "name" => "AES-GCM", "iv" => js_sys::Uint8Array::from(&iv[..]) }, key.clone(), u8a(text.as_bytes())]).await?;
    Ok((b64(&iv), b64(&buf_bytes(&ct))))
}

pub async fn decrypt(key: &JsValue, iv_b64: &str, ct_b64: &str) -> Result<String, JsValue> {
    let pt = sc("decrypt", &[crate::jsobj! { "name" => "AES-GCM", "iv" => js_sys::Uint8Array::from(&unb64(iv_b64)[..]) }, key.clone(), u8a(&unb64(ct_b64))]).await?;
    String::from_utf8(buf_bytes(&pt)).map_err(|_| JsValue::from_str("utf8"))
}

/// HMAC-SHA256(key, label) as hex (topic/channel ids).
pub fn hmac_hex(raw_b64: &str, label: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut m = <Hmac<sha2::Sha256> as Mac>::new_from_slice(&unb64(raw_b64)).expect("hmac key");
    m.update(label.as_bytes());
    hex::encode(m.finalize().into_bytes())
}

pub fn new_group_key() -> String {
    b64(&crate::util::random_bytes(32))
}

/// Aynı hesabın bilgisayarlarının ortak hesaplayabildiği, hesap anahtarı
/// olmayanın hesaplayamadığı 32 bayt (base64): iki bilgisayar aynı anda anahtar
/// yenilerse ikisi de aynı anahtarı üretir.
pub async fn self_secret(label: &str) -> Option<String> {
    let acct = ensure_ids().await?.account?;
    let public = import_pub(&acct.ek, "ek").await.ok()?;
    let bits = derive_bits(&acct, &public).await.ok()?;
    hex::decode(hmac_hex(&b64(&buf_bytes(&bits)), label)).ok().map(|v| b64(&v))
}

async fn hkdf_key(bits: &JsValue, salt: &str, info: &str) -> Result<JsValue, JsValue> {
    let base = sc("importKey", &["raw".into(), bits.clone(), "HKDF".into(), false.into(), usages(&["deriveKey"])]).await?;
    let params = crate::jsobj! {
        "name" => "HKDF", "hash" => "SHA-256",
        "salt" => js_sys::Uint8Array::from(salt.as_bytes()), "info" => js_sys::Uint8Array::from(info.as_bytes())
    };
    sc("deriveKey", &[params, base, crate::jsobj! { "name" => "AES-GCM", "length" => 256 }, false.into(), usages(&["encrypt", "decrypt"])]).await
}

/// Ephemeral-static ECDH: only the holder of `ek` can unwrap.
pub async fn wrap_for(recipient_ek: &str, secret: &str, salt: &str, info: &str) -> Result<Value, JsValue> {
    let recipient = import_pub(recipient_ek, "ek").await?;
    let eph = sc("generateKey", &[ec("ECDH"), true.into(), usages(&["deriveBits"])]).await?;
    let bits = sc("deriveBits", &[crate::jsobj! { "name" => "ECDH", "public" => recipient }, js::get(&eph, "privateKey"), 256.into()]).await?;
    let key = hkdf_key(&bits, salt, info).await?;
    let (iv, ct) = encrypt(&key, secret).await?;
    Ok(json!({ "epk": export_spki(&js::get(&eph, "publicKey")).await?, "iv": iv, "ct": ct }))
}

/// Gönderen hangi ek'imi biliyorsa (hesap ya da eski cihaz) onunla açılır.
pub async fn unwrap(wrapped: &Value, salt: &str, info: &str) -> Result<String, JsValue> {
    let r = ensure_ids().await.ok_or("no identity")?;
    let epk = import_pub(wrapped["epk"].as_str().unwrap_or(""), "ek").await?;
    let mut last = JsValue::from_str("no identity");
    for id in [r.account, r.device].into_iter().flatten() {
        let out: Result<String, JsValue> = async {
            let key = hkdf_key(&derive_bits(&id, &epk).await?, salt, info).await?;
            decrypt(&key, wrapped["iv"].as_str().unwrap_or(""), wrapped["ct"].as_str().unwrap_or("")).await
        }
        .await;
        match out {
            Ok(t) => return Ok(t),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn derive_bits(id: &Identity, public: &JsValue) -> Result<JsValue, JsValue> {
    sc("deriveBits", &[crate::jsobj! { "name" => "ECDH", "public" => public.clone() }, id.dh.clone(), 256.into()]).await
}

// ----------------------------------------------------------- peer keys

fn load_peers() {
    let me = state::friend_id();
    if me.is_empty() || PEERS.with(|p| p.borrow().0.as_deref() == Some(me.as_str())) {
        return;
    }
    let m = match storage::get_value(&format!("teamsync_peer_keys_{me}")) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    PEERS.with(|p| *p.borrow_mut() = (Some(me), m));
}

fn save_peers() {
    let me = state::friend_id();
    if !me.is_empty() {
        PEERS.with(|p| storage::set_json(&format!("teamsync_peer_keys_{me}"), &p.borrow().1));
    }
}

pub fn valid_key(k: &str) -> bool {
    (80..=200).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
}

// Kayıt: { ik, ek, at, acct?, old?: [ik], rx?, pend?: { ik, ek, acct, at } }
//  acct: bu anahtarlar arkadaşın HESAP kimliği (v2 DM mümkün)
//  old:  doğrulanmış göçle geride kalan ik'ler
//  rx:   bu anahtarla v2 şifreli olay alındı (artık şifresiz olay reddedilir)
//  pend: ilk görülenden farklı, doğrulanmamış yeni anahtar; kullanıcı "Kabul et"
//        diyene kadar kullanılmaz (TOFU).

fn emit_peer(fid: &str, flag: &str) {
    let detail = crate::jsobj! { "fid" => fid };
    if !flag.is_empty() {
        js::set(&detail, flag, true);
    }
    dom::dispatch_custom(dom::document().as_ref(), "ts:peerkeys", &detail);
}

fn peer_name(fid: &str) -> String {
    state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.to_string())
}

fn put_peer(fid: &str, rec: Value) {
    PEERS.with(|p| p.borrow_mut().1.insert(fid.to_string(), rec));
    save_peers();
}

fn valid_keys(keys: &Value) -> Option<(&str, &str)> {
    let (ik, ek) = (keys["ik"].as_str()?, keys["ek"].as_str()?);
    (valid_key(ik) && valid_key(ek)).then_some((ik, ek))
}

fn mark_pending(fid: &str, ik: &str, ek: &str, acct: bool) {
    let Some(mut prev) = peer_keys(fid) else { return };
    prev["pend"] = json!({ "ik": ik, "ek": ek, "acct": acct, "at": dom::now_ms() });
    put_peer(fid, prev);
    toast::warn(&crate::i18n::tv("e2e.keyChangedToast", &[("name", &peer_name(fid))]));
    emit_peer(fid, "changed");
}

/// Yeni anahtara geçişte geride kalan ik'ler (en çok 4, yinelenmesiz).
fn old_iks(prev: &Value, new_ik: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let older = prev["old"].as_array().into_iter().flatten();
    for k in std::iter::once(&prev["ik"]).chain(older).filter_map(Value::as_str) {
        if !k.is_empty() && k != new_ik && !out.iter().any(|o| o == k) {
            out.push(k.to_string());
        }
    }
    out.truncate(4);
    out
}

fn migrate_peer(fid: &str, ik: &str, ek: &str) {
    let old = peer_keys(fid).map(|p| old_iks(&p, ik)).unwrap_or_default();
    put_peer(fid, json!({ "ik": ik, "ek": ek, "at": dom::now_ms(), "acct": true, "old": old }));
    emit_peer(fid, "migrated");
}

/// TOFU: ilk görülen anahtar sabitlenir. Yeni kayıtta true döner.
pub fn remember_peer(fid: &str, keys: &Value) -> bool {
    remember_peer_opts(fid, keys, false, None)
}

/// `acct`: anahtarlar hesap kimliği; `proof`: eski cihaz anahtarının göç
/// imzası `{ik, sig}`.
pub fn remember_peer_opts(fid: &str, keys: &Value, acct: bool, proof: Option<&Value>) -> bool {
    let Some((ik, ek)) = valid_keys(keys).filter(|_| !fid.is_empty()) else { return false };
    let Some(mut prev) = peer_keys(fid) else {
        put_peer(fid, json!({ "ik": ik, "ek": ek, "at": dom::now_ms(), "acct": acct }));
        emit_peer(fid, "");
        return true;
    };
    let prev_acct = prev["acct"] == true;
    if prev["ik"] == ik && prev["ek"] == ek {
        if acct && !prev_acct {
            prev["acct"] = json!(true);
            put_peer(fid, prev);
            emit_peer(fid, "");
        }
        return false;
    }
    if prev["old"].as_array().is_some_and(|o| o.iter().any(|k| k == ik)) {
        return false; // eski anahtar yeniden görünüyor
    }
    if prev["pend"]["ik"] == ik && prev["pend"]["ek"] == ek {
        return false;
    }
    if prev_acct && !acct {
        return false; // hesap anahtarı eski cihaz anahtarına inmez
    }
    if let Some(proof) = proof.filter(|p| p.is_object() && acct && !prev_acct) {
        // Eski cihaz anahtarından hesap anahtarına göç: kanıt doğrulanırsa sessizce.
        let (fid, ik, ek, proof, prev_ik) = (fid.to_string(), ik.to_string(), ek.to_string(), proof.clone(), prev["ik"].clone());
        dom::spawn(async move {
            let pik = proof["ik"].as_str().unwrap_or("").to_string();
            let ok = valid_key(&pik)
                && prev_ik == pik.as_str()
                && verify(&pik, &migration_statement(&fid, &ik, &ek), proof["sig"].as_str().unwrap_or("")).await;
            if peer_keys(&fid).is_none_or(|p| p["ik"] != prev_ik) {
                return;
            }
            if ok {
                migrate_peer(&fid, &ik, &ek);
            } else {
                mark_pending(&fid, &ik, &ek, true);
            }
        });
        return false;
    }
    mark_pending(fid, ik, ek, acct);
    false
}

/// Grup/sunucu günlüğünde eski anahtarla imzalı, doğrulanmış göç kaydı.
pub fn note_peer_migration(fid: &str, old_ik: &str, keys: &Value) -> bool {
    let Some((ik, ek)) = valid_keys(keys) else { return false };
    if peer_keys(fid).is_none_or(|p| p["ik"] != old_ik || p["ik"] == ik) {
        return false;
    }
    migrate_peer(fid, ik, ek);
    true
}

/// Bekleyen yeni anahtarı kullanıcı onayladı.
pub fn accept_peer_key(fid: &str) -> bool {
    let Some(prev) = peer_keys(fid) else { return false };
    let Some((ik, ek)) = valid_keys(&prev["pend"]) else { return false };
    let rec = json!({ "ik": ik, "ek": ek, "at": dom::now_ms(), "acct": prev["pend"]["acct"] == true, "old": old_iks(&prev, ik) });
    put_peer(fid, rec);
    emit_peer(fid, "accepted");
    true
}

/// Bu kişiden geçerli bir v2 olay alındı: artık şifresiz olayları reddedilir.
pub fn mark_rx(fid: &str) {
    let Some(mut prev) = peer_keys(fid).filter(|p| p["rx"].as_f64().unwrap_or(0.0) == 0.0) else { return };
    prev["rx"] = json!(dom::now_ms());
    put_peer(fid, prev);
    emit_peer(fid, "rx");
}

pub fn peer_keys(fid: &str) -> Option<Value> {
    load_peers();
    PEERS.with(|p| p.borrow().1.get(fid).filter(|v| v.is_object()).cloned())
}

/// Güncel ve göçle geride kalmış imza anahtarları.
pub fn trusted_iks(fid: &str) -> Vec<String> {
    let Some(p) = peer_keys(fid) else { return Vec::new() };
    let older = p["old"].as_array().into_iter().flatten();
    std::iter::once(&p["ik"]).chain(older).filter_map(|k| k.as_str().map(str::to_string)).collect()
}

/// Yedek için (bekleyen değişiklikler hariç).
pub fn peers_snapshot() -> Map<String, Value> {
    load_peers();
    PEERS.with(|p| {
        p.borrow()
            .1
            .iter()
            .filter_map(|(fid, p)| {
                let (ik, ek) = valid_keys(p)?;
                let old: Vec<&Value> = p["old"].as_array().into_iter().flatten().take(4).collect();
                let rx = u8::from(p["rx"].as_f64().unwrap_or(0.0) != 0.0);
                Some((fid.clone(), json!({ "ik": ik, "ek": ek, "acct": p["acct"] == true, "rx": rx, "old": old })))
            })
            .collect()
    })
}

/// Yedekten geri yükleme; bilinen kayda dokunmaz.
pub fn import_peer(fid: &str, p: &Value) -> bool {
    let Some((ik, ek)) = valid_keys(p).filter(|_| !fid.is_empty() && peer_keys(fid).is_none()) else { return false };
    let old: Vec<&str> = p["old"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|k| valid_key(k)).take(4).collect();
    let mut rec = json!({ "ik": ik, "ek": ek, "at": dom::now_ms(), "acct": p["acct"] == true, "old": old });
    if p["rx"] == true || p["rx"].as_f64().unwrap_or(0.0) != 0.0 {
        rec["rx"] = json!(dom::now_ms());
    }
    put_peer(fid, rec);
    emit_peer(fid, "");
    true
}

/// Warms the identity after login (first creation can take a moment).
pub fn warm_up() {
    dom::spawn(async {
        ensure_ids().await;
    });
}

/// AES-GCM key from raw bytes.
pub async fn aes_key_bytes(raw: &[u8]) -> Result<JsValue, JsValue> {
    sc("importKey", &["raw".into(), u8a(raw), crate::jsobj! { "name" => "AES-GCM" }, false.into(), usages(&["encrypt", "decrypt"])]).await
}

/// Static-static ECDH with a peer's `ek` → HKDF(salt, info) → AES-GCM.
/// `my_ek`: hangi kimliğimle (bu cihazda yoksa hata).
pub async fn pair_key_as(my_ek: &str, peer_ek: &str, salt: &str, info: &str) -> Result<JsValue, JsValue> {
    let id = identity_for(my_ek).await.filter(|i| i.ek == my_ek).ok_or("no identity")?;
    let public = import_pub(peer_ek, "ek").await?;
    hkdf_key(&derive_bits(&id, &public).await?, salt, info).await
}

pub fn identity_ek() -> Option<String> {
    cur().and_then(|r| r.primary().map(|p| p.ek.clone()))
}

fn gcm_params(iv: &[u8], aad: &str) -> JsValue {
    crate::jsobj! { "name" => "AES-GCM", "iv" => js_sys::Uint8Array::from(iv), "additionalData" => js_sys::Uint8Array::from(aad.as_bytes()) }
}

/// AES-GCM, ek doğrulanan veriyle (iv çağırandan). Dönüş: base64 şifreli metin.
pub async fn encrypt_aad(key: &JsValue, iv: &[u8], aad: &str, text: &str) -> Result<String, JsValue> {
    let ct = sc("encrypt", &[gcm_params(iv, aad), key.clone(), u8a(text.as_bytes())]).await?;
    Ok(b64(&buf_bytes(&ct)))
}

pub async fn decrypt_aad(key: &JsValue, iv: &[u8], aad: &str, ct_b64: &str) -> Result<String, JsValue> {
    let pt = sc("decrypt", &[gcm_params(iv, aad), key.clone(), u8a(&unb64(ct_b64))]).await?;
    String::from_utf8(buf_bytes(&pt)).map_err(|_| JsValue::from_str("utf8"))
}
