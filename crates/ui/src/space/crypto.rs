//! Per-device identity (ECDSA P-256 signing + ECDH P-256 agreement) and the
//! group/server crypto helpers (port of js/space/crypto.js).
//!
//! Private keys are non-extractable WebCrypto keys kept in IndexedDB
//! (`ts-identity`), exactly as before; Rust drives SubtleCrypto. Wire
//! formats are unchanged: base64 SPKI public keys, P1363 signatures over
//! `teamsync_core::canonical`, HKDF-SHA256 → AES-256-GCM key wrapping.

use crate::{dom, js, state, storage, toast};
use base64::Engine;
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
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

#[derive(Clone)]
struct Identity {
    fid: String,
    sign: JsValue,
    dh: JsValue,
    ik: String,
    ek: String,
}

thread_local! {
    static IDENTITY: RefCell<Option<Identity>> = const { RefCell::new(None) };
    static PUB_CACHE: RefCell<HashMap<String, JsValue>> = RefCell::new(HashMap::new());
    static PEERS: RefCell<(Option<String>, Map<String, Value>)> = RefCell::new((None, Map::new()));
}

async fn idb_req(r: &IdbRequest) -> Result<JsValue, JsValue> {
    let (tx, rx) = crate::modals::futures_oneshot::<Result<JsValue, JsValue>>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    let (t1, t2, r1, r2) = (tx.clone(), tx, r.clone(), r.clone());
    let ok = Closure::once(move || {
        if let Some(f) = t1.borrow_mut().take() {
            f(r1.result())
        }
    });
    let err = Closure::once(move || {
        if let Some(f) = t2.borrow_mut().take() {
            f(Err(js::get(r2.as_ref(), "error")))
        }
    });
    r.set_onsuccess(Some(ok.as_ref().unchecked_ref()));
    r.set_onerror(Some(err.as_ref().unchecked_ref()));
    let out = rx.await.unwrap_or_else(|| Err("cancelled".into()));
    drop((ok, err));
    out
}

async fn idb() -> Result<IdbDatabase, JsValue> {
    let open = dom::window().indexed_db()?.ok_or("no IndexedDB")?.open_with_u32(ID_DB, 1)?;
    let o2 = open.clone();
    let up = Closure::once(move || {
        if let Ok(db) = o2.result().and_then(|d| d.dyn_into::<IdbDatabase>()) {
            let _ = db.create_object_store("keys");
        }
    });
    open.set_onupgradeneeded(Some(up.as_ref().unchecked_ref()));
    let db = idb_req(&open).await?.dyn_into::<IdbDatabase>()?;
    drop(up);
    Ok(db)
}

async fn idb_get(key: &str) -> Option<JsValue> {
    let db = idb().await.ok()?;
    let st = db.transaction_with_str("keys").ok()?.object_store("keys").ok()?;
    let v = idb_req(&st.get(&key.into()).ok()?).await.ok()?;
    (!js::is_nullish(&v)).then_some(v)
}

async fn idb_put(key: &str, value: &JsValue) -> Result<(), JsValue> {
    let db = idb().await?;
    let st = db.transaction_with_str_and_mode("keys", IdbTransactionMode::Readwrite)?.object_store("keys")?;
    idb_req(&st.put_with_key(value, &key.into())?).await?;
    Ok(())
}

async fn export_spki(public: &JsValue) -> Result<String, JsValue> {
    Ok(b64(&buf_bytes(&sc("exportKey", &["spki".into(), public.clone()]).await?)))
}

async fn ensure_identity() -> Option<Identity> {
    let fid = state::friend_id();
    if fid.is_empty() {
        return None;
    }
    if let Some(i) = IDENTITY.with(|i| i.borrow().clone()).filter(|i| i.fid == fid) {
        return Some(i);
    }
    let rec = match idb_get(&fid).await {
        Some(r) => r,
        None => {
            let r: Result<JsValue, JsValue> = async {
                let sign = sc("generateKey", &[ec("ECDSA"), false.into(), usages(&["sign", "verify"])]).await?;
                let dh = sc("generateKey", &[ec("ECDH"), false.into(), usages(&["deriveBits"])]).await?;
                let ik = export_spki(&js::get(&sign, "publicKey")).await?;
                let ek = export_spki(&js::get(&dh, "publicKey")).await?;
                let rec = crate::jsobj! { "sign" => sign, "dh" => dh, "ik" => ik, "ek" => ek, "createdAt" => dom::now() };
                idb_put(&fid, &rec).await?;
                Ok(rec)
            }
            .await;
            match r {
                Ok(r) => r,
                Err(e) => {
                    crate::warn!("identity keys unavailable: {}", js::js_err(e));
                    return None;
                }
            }
        }
    };
    let id = Identity {
        fid: fid.clone(),
        sign: js::get(&rec, "sign"),
        dh: js::get(&rec, "dh"),
        ik: js::get_str(&rec, "ik").unwrap_or_default(),
        ek: js::get_str(&rec, "ek").unwrap_or_default(),
    };
    // Another login may have raced us; keep the current account's identity.
    if state::friend_id() == fid {
        IDENTITY.with(|i| *i.borrow_mut() = Some(id.clone()));
    }
    Some(id)
}

/// `{ik, ek}` for profile answers and invites (creates the identity once).
pub async fn public_keys() -> Option<Value> {
    let id = ensure_identity().await?;
    Some(json!({ "ik": id.ik, "ek": id.ek }))
}

pub fn public_keys_sync() -> Option<Value> {
    let fid = state::friend_id();
    IDENTITY.with(|i| i.borrow().as_ref().filter(|i| i.fid == fid).map(|i| json!({ "ik": i.ik, "ek": i.ek })))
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

pub async fn sign(obj: &Value) -> Option<String> {
    let id = ensure_identity().await?;
    let data = teamsync_core::canonical::canonical(obj);
    let sig = sc("sign", &[ecdsa_params(), js::get(&id.sign, "privateKey"), u8a(data.as_bytes())]).await.ok()?;
    Some(b64(&buf_bytes(&sig)))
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

pub async fn unwrap(wrapped: &Value, salt: &str, info: &str) -> Result<String, JsValue> {
    let id = ensure_identity().await.ok_or("no identity")?;
    let epk = import_pub(wrapped["epk"].as_str().unwrap_or(""), "ek").await?;
    let bits = sc("deriveBits", &[crate::jsobj! { "name" => "ECDH", "public" => epk }, js::get(&id.dh, "privateKey"), 256.into()]).await?;
    let key = hkdf_key(&bits, salt, info).await?;
    decrypt(&key, wrapped["iv"].as_str().unwrap_or(""), wrapped["ct"].as_str().unwrap_or("")).await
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

/// TOFU: remembers a friend's public keys; warns when they change.
pub fn remember_peer(fid: &str, keys: &Value) -> bool {
    load_peers();
    let (Some(ik), Some(ek)) = (keys["ik"].as_str(), keys["ek"].as_str()) else { return false };
    if fid.is_empty() || !valid_key(ik) || !valid_key(ek) {
        return false;
    }
    let prev = PEERS.with(|p| p.borrow().1.get(fid).cloned());
    if let Some(p) = &prev {
        if p["ik"] == ik && p["ek"] == ek {
            return false;
        }
        let name = state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.to_string());
        toast::warn(&crate::i18n::tv("groups.keyChanged", &[("name", &name)]));
    }
    PEERS.with(|p| p.borrow_mut().1.insert(fid.to_string(), json!({ "ik": ik, "ek": ek, "at": dom::now() })));
    save_peers();
    dom::dispatch_custom(dom::document().as_ref(), "ts:peerkeys", &crate::jsobj! { "fid" => fid });
    true
}

pub fn peer_keys(fid: &str) -> Option<Value> {
    load_peers();
    PEERS.with(|p| p.borrow().1.get(fid).cloned())
}

/// Warms the identity after login (first creation can take a moment).
pub fn warm_up() {
    dom::spawn(async {
        ensure_identity().await;
    });
}

/// AES-GCM key from raw bytes.
pub async fn aes_key_bytes(raw: &[u8]) -> Result<JsValue, JsValue> {
    sc("importKey", &["raw".into(), u8a(raw), crate::jsobj! { "name" => "AES-GCM" }, false.into(), usages(&["encrypt", "decrypt"])]).await
}

/// Static-static ECDH with a peer's `ek` → HKDF(salt, info) → AES-GCM
/// (server pairwise boxes).
pub async fn pair_key(peer_ek: &str, salt: &str, info: &str) -> Result<JsValue, JsValue> {
    let id = ensure_identity().await.ok_or("no identity")?;
    let public = import_pub(peer_ek, "ek").await?;
    let bits = sc("deriveBits", &[crate::jsobj! { "name" => "ECDH", "public" => public }, js::get(&id.dh, "privateKey"), 256.into()]).await?;
    hkdf_key(&bits, salt, info).await
}

pub fn identity_ek() -> Option<String> {
    let fid = state::friend_id();
    IDENTITY.with(|i| i.borrow().as_ref().filter(|i| i.fid == fid).map(|i| i.ek.clone()))
}
