//! Şifreli mesaj yedeğinin biçimi (js/msg-backup.js ile bayt bayt aynı).
//! Satır: nonce + AES-GCM(JSON zarf), AAD = "tsb1|<id>"; kimlikler HMAC ile gizli.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::Sha256;

/// Bayt; sunucu: octet_length(ct) <= 65536.
pub const PLAIN_MAX: usize = 60_000;
/// Yalnızca bu cihazı ilgilendiren kayıt alanları (son satırdakiler bu sürüme özgü).
const REC_DROP: [&str; 11] = [
    "unread", "mentions", "unconfirmed", "readAt", "lastCh", "dirPublished",
    "full", "hostGap", "syncGap", "inviteTries", "leaving",
];
const FILE_SIGNATURES: [&str; 6] = ["iVBORw0KGgo", "/9j/", "R0lGOD", "UklGR", "AAAAIGZ0eX", "JVBERi0"];

type HmacSha256 = Hmac<Sha256>;

fn mac(key: &[u8]) -> Option<HmacSha256> {
    <HmacSha256 as Mac>::new_from_slice(key).ok()
}

fn mac_of(m: &HmacSha256, data: &[u8]) -> [u8; 32] {
    let mut m = m.clone();
    m.update(data);
    m.finalize().into_bytes().into()
}

pub struct Keys {
    pub hex: String,
    enc: Aes256Gcm,
    mac: HmacSha256,
}

pub struct Sealed {
    pub nonce: String,
    pub ct: String,
    pub size: usize,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Refused {
    Unsafe,
    TooLarge,
}

fn pg_bytes(b: &[u8]) -> String {
    format!("\\x{}", hex::encode(b))
}

fn from_pg(s: &str) -> Option<Vec<u8>> {
    hex::decode(s.strip_prefix("\\x").unwrap_or(s)).ok()
}

pub fn valid_key(k: &str) -> bool {
    k.len() == 64 && k.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_fid(f: &str) -> bool {
    (3..=128).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Keys {
    pub fn derive(key_hex: &str) -> Option<Keys> {
        // HKDF-SHA256, 32 bayt çıktı (tek blok).
        let prk = mac_of(&mac(b"teamsync-backup-v1")?, &hex::decode(key_hex).ok()?);
        let prk = mac(&prk)?;
        let enc = mac_of(&prk, b"enc\x01");
        let sign = mac_of(&prk, b"mac\x01");
        Some(Keys { hex: key_hex.to_string(), enc: Aes256Gcm::new_from_slice(&enc).ok()?, mac: mac(&sign)? })
    }

    /// Sunucuya giden satır kimliği: açık ad yerine HMAC'in ilk 128 biti.
    pub fn id(&self, label: &str) -> String {
        hex::encode(&mac_of(&self.mac, label.as_bytes())[..16])
    }

    pub fn seal(&self, id: &str, env: &Value, iv: [u8; 12]) -> Result<Sealed, Refused> {
        self.seal_text(id, &check_plain(env)?, iv)
    }

    fn seal_text(&self, id: &str, text: &str, iv: [u8; 12]) -> Result<Sealed, Refused> {
        let aad = format!("tsb1|{id}");
        let ct = self
            .enc
            .encrypt(Nonce::from_slice(&iv), Payload { msg: text.as_bytes(), aad: aad.as_bytes() })
            .map_err(|_| Refused::TooLarge)?;
        Ok(Sealed { nonce: pg_bytes(&iv), ct: pg_bytes(&ct), size: ct.len() })
    }

    pub fn open(&self, id: &str, nonce: &str, ct: &str) -> Option<Value> {
        let iv = from_pg(nonce).filter(|n| n.len() == 12)?;
        let aad = format!("tsb1|{id}");
        let plain = self.enc.decrypt(Nonce::from_slice(&iv), Payload { msg: &from_pg(ct)?, aad: aad.as_bytes() }).ok()?;
        let env: Value = serde_json::from_slice(&plain).ok()?;
        env["k"].is_string().then_some(env)
    }
}

/// Gizlilik koruması: dosya içeriği hiçbir yoldan yedeğe girmez.
fn unsafe_text(v: &str) -> bool {
    let head: String = v.trim_start().chars().take(5).collect::<String>().to_ascii_lowercase();
    if head == "data:" || head == "blob:" {
        return true;
    }
    v.len() >= 512
        && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=') || c.is_whitespace())
        && FILE_SIGNATURES.iter().any(|s| v.contains(s))
}

fn has_unsafe(v: &Value) -> bool {
    match v {
        Value::String(s) => unsafe_text(s),
        Value::Array(a) => a.iter().any(has_unsafe),
        Value::Object(o) => o.values().any(has_unsafe),
        _ => false,
    }
}

fn check_plain(env: &Value) -> Result<String, Refused> {
    if has_unsafe(env) {
        return Err(Refused::Unsafe);
    }
    let text = env.to_string();
    if text.len() > PLAIN_MAX { Err(Refused::TooLarge) } else { Ok(text) }
}

/// Gövdenin son denetimi: yalnızca hex/ISO olmalı.
pub fn body_safe(body: &str) -> bool {
    let low = body.to_ascii_lowercase();
    !low.contains("data:") && !low.contains("blob:") && !FILE_SIGNATURES.iter().any(|s| body.contains(s))
}

fn fnv36(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for u in s.encode_utf16() {
        h = (h ^ u as u32).wrapping_mul(0x0100_0193);
    }
    let mut out = Vec::new();
    loop {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(h % 36) as usize] as char);
        h /= 36;
        if h == 0 {
            break;
        }
    }
    out.iter().rev().collect()
}

/// Yerel karşılaştırma izi: değişmeyen kayıt yeniden gönderilmez.
pub fn fingerprint(env: &Value) -> String {
    let text = env.to_string();
    format!("{}:{}", fnv36(&text), text.encode_utf16().count())
}

/// Dakikaya yuvarlanmış ISO zaman; geçersiz değerde `now`.
pub fn minute_iso(ts: f64, now: f64) -> String {
    let ok = |v: f64| v.is_finite() && v > 0.0 && v < 253_402_300_800_000.0;
    let v = if ok(ts) { ts } else if ok(now) { now } else { 0.0 };
    let min = (v / 60_000.0).floor() as i64;
    let (days, rest) = (min.div_euclid(1440), min.rem_euclid(1440));
    // Gün sayısı -> takvim (Howard Hinnant, civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:00.000Z", rest / 60, rest % 60)
}

fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0)
}

fn filled(v: &Value) -> bool {
    match v {
        Value::Object(o) => !o.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => false,
    }
}

/// DM kaydı -> zarf. Metin olmayanlarda İÇERİK ASLA alınmaz, yalnızca adı.
pub fn dm_envelope(fid: &str, m: &Value) -> Value {
    let kind = m["type"].as_str().filter(|t| ["text", "image", "video", "file"].contains(t)).unwrap_or("file");
    let mut out = json!({
        "k": "dm", "f": fid, "id": m["id"], "t": kind, "ts": int(&m["timestamp"]),
        "s": if m["sender"] == "me" { "me" } else { "them" },
    });
    if kind == "text" {
        out["c"] = match &m["content"] {
            Value::String(s) => json!(s),
            Value::Null => json!(""),
            v => json!(v.to_string()),
        };
        if m["isCensored"].as_bool().unwrap_or(false) {
            out["cen"] = json!(1);
        }
        let n = int(&m["count"]);
        if n > 1 {
            out["n"] = json!(n);
        }
        if let Some(mi) = m["mergedIds"].as_array().filter(|a| !a.is_empty()) {
            out["mi"] = json!(mi[mi.len().saturating_sub(50)..]);
        }
    } else if let Some(name) = m["fileName"].as_str().filter(|n| !n.is_empty()) {
        out["fn"] = json!(name.chars().take(255).collect::<String>());
    }
    if filled(&m["reactions"]) {
        out["rx"] = m["reactions"].clone();
    }
    if m["plain"].as_bool().unwrap_or(false) {
        out["pl"] = json!(1);
    }
    out
}

fn truthy(v: &Value) -> bool {
    v.as_bool().unwrap_or(false) || v.as_f64().is_some_and(|n| n != 0.0)
}

pub fn dm_from_envelope(env: &Value) -> Value {
    let kind = env["t"].as_str().filter(|t| ["text", "image", "video", "file"].contains(t)).unwrap_or("file");
    let text = kind == "text";
    let mut m = json!({
        "id": env["id"], "sender": if env["s"] == "me" { "me" } else { "them" }, "type": kind,
        "content": if text { env["c"].as_str().unwrap_or("") } else { "" }, "timestamp": int(&env["ts"]),
    });
    if text {
        if truthy(&env["cen"]) {
            m["isCensored"] = json!(true);
        }
        if int(&env["n"]) > 1 {
            m["count"] = json!(int(&env["n"]));
        }
        if env["mi"].is_array() {
            m["mergedIds"] = env["mi"].clone();
        }
    } else {
        if let Some(n) = env["fn"].as_str() {
            m["fileName"] = json!(n);
        }
        m["restored"] = json!(true);
    }
    if env["rx"].is_object() {
        m["reactions"] = env["rx"].clone();
    }
    if truthy(&env["pl"]) {
        m["plain"] = json!(true);
    }
    m
}

/// Grup/sunucu kaydının yedeğe giden hali.
pub fn clean_rec(rec: &Value) -> Value {
    let keep = |v: &Value| !v.as_str().is_some_and(|s| {
        let h: String = s.trim_start().chars().take(5).collect::<String>().to_ascii_lowercase();
        h == "data:" || h == "blob:"
    });
    let out: Map<String, Value> = rec
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| !REC_DROP.contains(&k.as_str()) && keep(v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Örnekler js/msg-backup.js kodundan Node ile üretildi.
    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const ID: &str = "c25201f9f48bdde78e315a4201d2ebcd";
    const NONCE: &str = "\\x000102030405060708090a0b";
    const TEXT: &str = "{\"k\":\"dm\",\"f\":\"KNK-1\",\"id\":\"m1\",\"s\":\"me\",\"t\":\"text\",\"ts\":1700000012345,\"c\":\"Merhaba ğüş 😀\",\"n\":2,\"mi\":[\"m0\"],\"pl\":1}";
    const CT: &str = "\\xd94b85179d491787ec4518920603524d7ff05b34f15585f5feeb1df25dd8f3d54ef04427457d6e0ca90f265ff60d39b9221e9bebf829663ecbc60febc0447cc0c3569fa6b44b508dd2220fab6aaae6753759c6a151a6da099ba219f987c747c86763e0bc3e1f9a0594375ccb5825ec82b22a11d11e69ebf0a03675a639d15da9092a699a664080980bb4";

    fn iv() -> [u8; 12] {
        std::array::from_fn(|i| i as u8)
    }

    #[test]
    fn matches_js_vectors() {
        let k = Keys::derive(KEY).unwrap();
        assert_eq!(k.id("dm|KNK-1|m1"), ID);
        let s = k.seal_text(ID, TEXT, iv()).unwrap();
        assert_eq!((s.nonce.as_str(), s.ct.as_str(), s.size), (NONCE, CT, 138));
        assert_eq!(fnv36("Merhaba ğüş 😀"), "15fv6pe");
        assert_eq!(minute_iso(1700000012345.0, 0.0), "2023-11-14T22:13:00.000Z");
        assert_eq!(minute_iso(1709210099999.0, 0.0), "2024-02-29T12:34:00.000Z");
        assert_eq!(minute_iso(1e300, 1709210099999.0), "2024-02-29T12:34:00.000Z");
    }

    #[test]
    fn dm_round_trip() {
        let k = Keys::derive(KEY).unwrap();
        let m = json!({ "id": "m1", "sender": "me", "type": "text", "content": "Merhaba ğüş 😀", "timestamp": 1700000012345i64, "count": 2, "mergedIds": ["m0"], "plain": true });
        let env = dm_envelope("KNK-1", &m);
        assert_eq!(k.open(ID, NONCE, CT).unwrap(), env);
        assert_eq!(dm_from_envelope(&env), m);
        // Satırlar takas edilemez.
        assert!(k.open("baska", NONCE, CT).is_none());
        // f64 zaman da aynı izi vermeli.
        let mut f = m.clone();
        f["timestamp"] = json!(1700000012345.0);
        assert_eq!(fingerprint(&dm_envelope("KNK-1", &f)), fingerprint(&env));
    }

    #[test]
    fn file_contents_never_leave() {
        let k = Keys::derive(KEY).unwrap();
        let img = json!({ "id": "a", "sender": "them", "type": "image", "content": "data:image/png;base64,AAAA", "fileName": "a.png", "timestamp": 5 });
        let env = dm_envelope("KNK-1", &img);
        assert!(env["c"].is_null() && env["fn"] == "a.png");
        assert!(k.seal("x", &env, iv()).is_ok());
        assert_eq!(k.seal("x", &json!({ "k": "g", "rec": { "icon": " Data:image/png" } }), iv()).err(), Some(Refused::Unsafe));
        let b64 = format!("iVBORw0KGgo{}", "A".repeat(600));
        assert_eq!(k.seal("x", &json!({ "k": "dm", "c": b64 }), iv()).err(), Some(Refused::Unsafe));
        assert_eq!(k.seal("x", &json!({ "k": "dm", "c": "ğ".repeat(40_000) }), iv()).err(), Some(Refused::TooLarge));
        assert_eq!(clean_rec(&json!({ "gid": "g1", "icon": "data:x", "unread": 3, "leaving": 1, "hostKeys": {} })), json!({ "gid": "g1", "hostKeys": {} }));
        assert!(body_safe("[{\"ct\":\"\\\\x00ff\"}]") && !body_safe("DATA:"));
    }
}
