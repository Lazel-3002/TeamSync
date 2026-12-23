//! Device-identity accounts (port of the credential code in the old main.js).
//!
//! Every derivation here MUST stay byte-identical to the Electron client:
//! existing users' Supabase accounts are addressed by these e-mails/passwords.

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD, URL_SAFE_NO_PAD};
use base64::engine::DecodePaddingMode;
use base64::{alphabet, Engine};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Node'un `Buffer.from(x, 'base64url')` davranışı: son karakterdeki artık bitler yok sayılır.
const URL_SAFE_LENIENT: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Slots at or above this number hold accounts imported from another device.
pub const IMPORTED_SLOT_BASE: u32 = 1000;

pub fn derive_device_id(secret: &str) -> String {
    let digest = Sha256::digest(format!("teamsync-device-id:{secret}").as_bytes());
    hex::encode(digest)[..40].to_string()
}

pub fn local_password(secret: &str, slot: u32) -> String {
    rotated_password(secret, slot, 0)
}

/// Password after `n` renewals of the login code (Settings > Connections).
/// `n == 0` is the original derivation.
pub fn rotated_password(secret: &str, slot: u32, n: u64) -> String {
    let mut src = if slot == 0 {
        format!("teamsync-device-pw:{secret}")
    } else {
        format!("teamsync-device-pw:{slot}:{secret}")
    };
    if n > 0 {
        src.push_str(&format!(":r{n}"));
    }
    STANDARD.encode(Sha256::digest(src.as_bytes()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credentials {
    pub email: String,
    pub password: String,
    pub device_id: String,
    pub slot: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// Set while a code renewal was interrupted: the login tries this one when
    /// `password` is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_password: Option<String>,
}

pub fn credentials_for(device_id: &str, slot: u32, password: &str) -> Credentials {
    let local = if slot == 0 {
        format!("d-{device_id}")
    } else {
        format!("d-{device_id}-{slot}")
    };
    Credentials {
        email: format!("{local}@device.teamsync.app"),
        password: password.to_string(),
        device_id: device_id.to_string(),
        slot,
        imported: false,
        pending_password: None,
    }
}

pub fn local_credentials(secret: &str, slot: u32) -> Credentials {
    credentials_for(&derive_device_id(secret), slot, &local_password(secret, slot))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountCode {
    /// Always the `TS1-` form: the channel key and the stored record are
    /// derived from it and must not change with the backup key.
    pub code: String,
    pub device_id: String,
    pub slot: u32,
    /// Standard base64 password (as used for the Supabase login).
    pub password: String,
    /// 64 hex characters, only in `TS2-` codes.
    pub backup_key: Option<String>,
}

/// Formats `TS1-<40 hex device id>-<slot>-<43 char base64url password>`.
pub fn format_account_code(c: &Credentials) -> Option<String> {
    let raw = STANDARD.decode(&c.password).ok()?;
    Some(format!("TS1-{}-{}-{}", c.device_id, c.slot, URL_SAFE_NO_PAD.encode(raw)))
}

fn is_b64url43(s: &str) -> bool {
    s.len() == 43 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `TS1-<device>-<slot>-<password>` or `TS2-<device>-<slot>-<password>-<backup key>`.
/// The base64url parts may contain dashes, so they are cut by length.
pub fn parse_account_code(code: &str) -> Option<AccountCode> {
    let compact: String = code.chars().filter(|c| !c.is_whitespace() && *c != '\u{feff}').collect();
    if !compact.is_ascii() {
        return None;
    }
    let (with_key, rest) = match compact.get(..4)? {
        "TS1-" => (false, &compact[4..]),
        "TS2-" => (true, &compact[4..]),
        _ => return None,
    };
    let mut parts = rest.splitn(3, '-');
    let device_id = parts.next()?;
    let slot_s = parts.next()?;
    let tail = parts.next()?;
    let hex_ok = device_id.len() == 40 && device_id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let slot_ok = (1..=3).contains(&slot_s.len()) && slot_s.bytes().all(|b| b.is_ascii_digit());
    if !(hex_ok && slot_ok) {
        return None;
    }
    let (pw, key) = if with_key {
        let key = tail.get(43..)?.strip_prefix('-')?;
        (&tail[..43], Some(key))
    } else {
        (tail, None)
    };
    if !is_b64url43(pw) || key.is_some_and(|k| !is_b64url43(k)) {
        return None;
    }
    let slot: u32 = slot_s.parse().ok()?;
    if slot >= IMPORTED_SLOT_BASE {
        return None;
    }
    let raw = URL_SAFE_LENIENT.decode(pw).ok()?;
    let backup_key = match key {
        Some(k) => Some(hex::encode(URL_SAFE_LENIENT.decode(k).ok().filter(|b| b.len() == 32)?)),
        None => None,
    };
    Some(AccountCode {
        code: format!("TS1-{device_id}-{slot_s}-{pw}"),
        device_id: device_id.to_string(),
        slot,
        password: STANDARD.encode(raw),
        backup_key,
    })
}

pub fn is_backup_key(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The code shown to the user: `TS2-…` when the account has a backup key.
pub fn display_account_code(ts1: &str, backup_key: Option<&str>) -> String {
    match backup_key.filter(|k| is_backup_key(k)).and_then(|k| hex::decode(k).ok()) {
        Some(k) if ts1.starts_with("TS1-") => format!("TS2{}-{}", &ts1[3..], URL_SAFE_NO_PAD.encode(k)),
        _ => ts1.to_string(),
    }
}

/// Key of the account's "my own devices" channel; one-way, from the TS1 code.
pub fn account_channel_key(ts1: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(b"teamsync-own-devices-v1").expect("HMAC accepts any key length");
    mac.update(ts1.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Stable name of an account in `backup-keys.bin` (the same after a code renewal).
pub fn account_ref(device_id: &str, slot: u32) -> String {
    format!("{device_id}:{slot}")
}

/// One slot of `account-rotation.bin`: `cur` renewals are in effect, `pending`
/// is a renewal whose server-side password change is not confirmed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rotation {
    pub cur: u64,
    pub pending: Option<u64>,
}

impl Rotation {
    pub fn from_json(v: Option<&serde_json::Value>) -> Self {
        let cur = v.and_then(|v| v.get("cur")).and_then(|c| c.as_u64()).unwrap_or(0);
        let pending = v.and_then(|v| v.get("pending")).and_then(|p| p.as_u64()).filter(|p| *p > cur);
        Rotation { cur, pending }
    }
    pub fn to_json(self) -> serde_json::Value {
        match self.pending {
            Some(p) => serde_json::json!({ "cur": self.cur, "pending": p }),
            None => serde_json::json!({ "cur": self.cur }),
        }
    }
    pub fn begin(self) -> Self {
        Rotation { cur: self.cur, pending: Some(self.cur.max(self.pending.unwrap_or(0)) + 1) }
    }
}

/// A record of `account-identity.bin` (the account's ECDSA/ECDH key pair).
pub fn valid_account_identity(v: &serde_json::Value, fid: &str) -> bool {
    let b64 = |s: &str, min: usize, max: usize| (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    if v["v"].as_f64() != Some(1.0) || v["fid"].as_str() != Some(fid) {
        return false;
    }
    if !["sk", "dk", "ik", "ek"].iter().all(|k| v[*k].as_str().is_some_and(|s| b64(s, 80, 400))) {
        return false;
    }
    v["mig"].is_null() || (v["mig"]["ik"].as_str().is_some_and(|s| b64(s, 80, 400)) && v["mig"]["sig"].as_str().is_some_and(|s| b64(s, 40, 200)))
}

pub fn valid_fid(fid: &str) -> bool {
    (3..=128).contains(&fid.len()) && fid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derivations_match_node() {
        // node -e "const c=require('crypto');const s='ab'.repeat(32);
        //   console.log(c.createHash('sha256').update('teamsync-device-id:'+s).digest('hex').slice(0,40))"
        let secret = "ab".repeat(32);
        let id = derive_device_id(&secret);
        // Reference values computed with Node's crypto (the old main.js code).
        assert_eq!(id, "fb4cc6ad8599cf616621910b045156af8dd5ffef");
        assert_eq!(local_password(&secret, 0), "KMMYPrMdxspk3oXcE8G7Soxs0nSUvMR2knC9ChqFYIg=");
        assert_eq!(local_password(&secret, 2), "PgG3o9LbyzExdNgbnZCiyW7+x7qY8Yf0GaHDz3nBXW0=");
        let code = format_account_code(&local_credentials(&secret, 0)).unwrap();
        assert_eq!(code, format!("TS1-{id}-0-KMMYPrMdxspk3oXcE8G7Soxs0nSUvMR2knC9ChqFYIg"));
        let c0 = local_credentials(&secret, 0);
        assert_eq!(c0.email, format!("d-{id}@device.teamsync.app"));
        assert_eq!(c0.password.len(), 44);
        let c2 = local_credentials(&secret, 2);
        assert_eq!(c2.email, format!("d-{id}-2@device.teamsync.app"));
        assert_ne!(c0.password, c2.password);
    }

    #[test]
    fn account_code_roundtrip() {
        let c = local_credentials(&"cd".repeat(32), 3);
        let code = format_account_code(&c).unwrap();
        assert!(code.starts_with("TS1-"));
        let parsed = parse_account_code(&format!("  {code} \n")).unwrap();
        assert_eq!(parsed.device_id, c.device_id);
        assert_eq!(parsed.slot, 3);
        assert_eq!(parsed.password, c.password);
        assert!(parse_account_code("TS1-zz-1-abc").is_none());
    }

    // Expected values: the functions of main.js (1.0.20) run in Node.
    #[test]
    fn ts2_codes_and_rotation_match_node() {
        let secret = "ab".repeat(32);
        let id = derive_device_id(&secret);
        assert_eq!(rotated_password(&secret, 0, 0), local_password(&secret, 0));
        assert_eq!(rotated_password(&secret, 0, 1), "Jkv9i4Sn8WwGXCnq3aUFzE4p0xdF5ysRaJXqFrMtxig=");
        assert_eq!(rotated_password(&secret, 2, 3), "SruSlk8/FpOWv5s0ZEGV3zN/AhxhfkeFyDO4ZoHUO3k=");
        let ts1 = format_account_code(&local_credentials(&secret, 0)).unwrap();
        assert_eq!(account_channel_key(&ts1), "31fbe7a764f74067ae5b709aa999ec1a1f9971a17cc47b3cecb1749d38374054");
        let key = "c3".repeat(32);
        let ts2 = display_account_code(&ts1, Some(&key));
        assert_eq!(ts2, format!("TS2{}-w8PDw8PDw8PDw8PDw8PDw8PDw8PDw8PDw8PDw8PDw8M", &ts1[3..]));
        assert_eq!(display_account_code(&ts1, None), ts1);
        assert_eq!(display_account_code(&ts1, Some("xyz")), ts1);
        let p = parse_account_code(&format!(" {ts2}\n")).unwrap();
        assert_eq!((p.code.as_str(), p.device_id.as_str(), p.slot), (ts1.as_str(), id.as_str(), 0));
        assert_eq!(p.backup_key.as_deref(), Some(key.as_str()));
        assert_eq!(parse_account_code(&ts1).unwrap().backup_key, None);
        // TS2 without a key, TS1 with one, unknown version.
        assert!(parse_account_code(&format!("TS2{}", &ts1[3..])).is_none());
        assert!(parse_account_code(&format!("{ts1}-{}", "A".repeat(43))).is_none());
        assert!(parse_account_code(&format!("TS3{}", &ts1[3..])).is_none());
        assert!(parse_account_code("TS2-ğ").is_none());
        // Parts made of nothing but dashes / underscores.
        let p = parse_account_code(&format!("TS2-{id}-7-{}-{}", "-".repeat(43), "_".repeat(43))).unwrap();
        assert_eq!(p.password, "++++++++++++++++++++++++++++++++++++++++++8=");
        assert_eq!(p.backup_key.as_deref(), Some("f".repeat(64).as_str()));
        // Leftover bits in the last character are ignored, like in Node.
        let p = parse_account_code(&format!("TS1-{id}-7-{}B", "A".repeat(42))).unwrap();
        assert_eq!(p.password, format!("{}=", "A".repeat(43)));
        assert!(p.code.ends_with("AB"));
    }

    #[test]
    fn rotation_steps() {
        use serde_json::json;
        let r = Rotation::from_json(None);
        assert_eq!(r, Rotation::default());
        let b = r.begin();
        assert_eq!(b.to_json(), json!({ "cur": 0, "pending": 1 }));
        assert_eq!(b.begin().pending, Some(2), "a second begin never reuses a counter");
        assert_eq!(Rotation::from_json(Some(&json!({ "cur": 3, "pending": 3 }))), Rotation { cur: 3, pending: None });
        assert_eq!(Rotation::from_json(Some(&json!({ "cur": -1, "pending": "x" }))), Rotation::default());
    }

    #[test]
    fn identity_records() {
        use serde_json::json;
        let k = "A".repeat(100);
        let mut v = json!({ "v": 1, "fid": "abc", "sk": k, "dk": k, "ik": k, "ek": k });
        assert!(valid_account_identity(&v, "abc"));
        assert!(!valid_account_identity(&v, "abd"));
        v["mig"] = json!({ "ik": k, "sig": "B".repeat(88) });
        assert!(valid_account_identity(&v, "abc"));
        v["mig"]["sig"] = json!("?");
        assert!(!valid_account_identity(&v, "abc"));
        v["mig"] = json!("x");
        assert!(!valid_account_identity(&v, "abc"));
        assert!(!valid_account_identity(&serde_json::Value::Null, "abc"));
        assert!(valid_fid("ab_-9") && !valid_fid("ab") && !valid_fid("a/b/c"));
    }
}
