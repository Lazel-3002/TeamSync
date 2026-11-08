//! Device-identity accounts (port of the credential code in the old main.js).
//!
//! Every derivation here MUST stay byte-identical to the Electron client:
//! existing users' Supabase accounts are addressed by these e-mails/passwords.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Slots at or above this number hold accounts imported from another device.
pub const IMPORTED_SLOT_BASE: u32 = 1000;

pub fn derive_device_id(secret: &str) -> String {
    let digest = Sha256::digest(format!("teamsync-device-id:{secret}").as_bytes());
    hex::encode(digest)[..40].to_string()
}

pub fn local_password(secret: &str, slot: u32) -> String {
    let src = if slot == 0 {
        format!("teamsync-device-pw:{secret}")
    } else {
        format!("teamsync-device-pw:{slot}:{secret}")
    };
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
    }
}

pub fn local_credentials(secret: &str, slot: u32) -> Credentials {
    credentials_for(&derive_device_id(secret), slot, &local_password(secret, slot))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountCode {
    pub code: String,
    pub device_id: String,
    pub slot: u32,
    /// Standard base64 password (as used for the Supabase login).
    pub password: String,
}

/// Formats `TS1-<40 hex device id>-<slot>-<43 char base64url password>`.
pub fn format_account_code(c: &Credentials) -> Option<String> {
    let raw = STANDARD.decode(&c.password).ok()?;
    Some(format!("TS1-{}-{}-{}", c.device_id, c.slot, URL_SAFE_NO_PAD.encode(raw)))
}

pub fn parse_account_code(code: &str) -> Option<AccountCode> {
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let rest = compact.strip_prefix("TS1-")?;
    let mut parts = rest.splitn(3, '-');
    let device_id = parts.next()?;
    let slot_s = parts.next()?;
    let pw = parts.next()?;
    let hex_ok = device_id.len() == 40 && device_id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let slot_ok = (1..=3).contains(&slot_s.len()) && slot_s.bytes().all(|b| b.is_ascii_digit());
    let pw_ok = pw.len() == 43 && pw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !(hex_ok && slot_ok && pw_ok) {
        return None;
    }
    let slot: u32 = slot_s.parse().ok()?;
    if slot >= IMPORTED_SLOT_BASE {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(pw).ok()?;
    Some(AccountCode {
        code: compact.clone(),
        device_id: device_id.to_string(),
        slot,
        password: STANDARD.encode(raw),
    })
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
}
