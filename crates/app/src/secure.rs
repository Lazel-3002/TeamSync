//! Secret storage — replacement for Electron's `safeStorage`.
//!
//! Files are written in the format 1.x uses (Chromium's `os_crypt`):
//! `"v10" || nonce(12) || AES-256-GCM(ciphertext || tag)`, keyed by
//! `os_crypt.encrypted_key` in the profile's `Local State` (itself
//! `"DPAPI" || DPAPI blob`). `safeStorage.decryptString` refuses anything
//! without the `v10` prefix, so writing bare DPAPI blobs would make 1.x create
//! a new device identity when a user goes back to it. A profile without
//! `Local State` gets one; 1.x picks its key up.
//!
//! Bare DPAPI blobs (written by early 2.0 builds, and all `.bak` files — those
//! do not depend on `Local State`) are still read.

use crate::store::{self, Loaded};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Map, Value};
use std::path::Path;

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        let ok = if protect {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok.is_err() || out.pbData.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Some(v)
    }
}

#[cfg(not(windows))]
fn dpapi(data: &[u8], _protect: bool) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    dpapi(plain, true)
}

pub fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    dpapi(blob, false)
}

fn local_state(profile: &Path) -> std::path::PathBuf {
    profile.join("Local State")
}

/// The os_crypt key of the profile, if present and readable.
fn os_crypt_key(profile: &Path) -> Option<[u8; 32]> {
    let v = store::load_json(&local_state(profile), Value::is_object).good()?;
    let raw = STANDARD.decode(v["os_crypt"]["encrypted_key"].as_str()?).ok()?;
    unprotect(raw.strip_prefix(b"DPAPI")?)?.try_into().ok()
}

/// Like Chromium on its first start: a missing (or undecryptable) key is
/// created; every other setting in the file stays.
fn os_crypt_key_or_new(profile: &Path) -> Option<[u8; 32]> {
    if let Some(k) = os_crypt_key(profile) {
        return Some(k);
    }
    let path = local_state(profile);
    let key = random_bytes::<32>();
    let mut blob = b"DPAPI".to_vec();
    blob.extend(protect(&key)?);
    let mut state = match store::load_json(&path, Value::is_object) {
        Loaded::Good(v) => v,
        Loaded::Missing | Loaded::Broken => json!({}),
        Loaded::Busy => return None,
    };
    if !state["os_crypt"]["encrypted_key"].is_null() {
        // Başka Windows kullanıcısından kopyalanmış profil: eski anahtar yine de saklanır.
        let _ = std::fs::copy(&path, path.with_file_name(format!("Local State.bak-{}", store::now_ms())));
    }
    if !state["os_crypt"].is_object() {
        state["os_crypt"] = json!({});
    }
    state["os_crypt"]["encrypted_key"] = json!(STANDARD.encode(blob));
    store::save_json(&path, &state.to_string(), Value::is_object).ok()?;
    Some(key)
}

fn encrypt(text: &str, profile: &Path) -> Option<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(&os_crypt_key_or_new(profile)?).ok()?;
    let nonce = random_bytes::<12>();
    let ct = cipher.encrypt(Nonce::from_slice(&nonce), text.as_bytes()).ok()?;
    Some([b"v10".as_slice(), &nonce, &ct].concat())
}

/// Decrypts `v10` data and bare DPAPI blobs. `profile` holds `Local State`.
pub fn decrypt_any(blob: &[u8], profile: &Path) -> Option<Vec<u8>> {
    if let Some(rest) = blob.strip_prefix(b"v10") {
        if rest.len() < 12 + 16 {
            return None;
        }
        let key = os_crypt_key(profile)?;
        let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
        let (nonce, ct) = rest.split_at(12);
        return cipher.decrypt(Nonce::from_slice(nonce), ct).ok();
    }
    unprotect(blob)
}

fn decrypt_text(blob: &[u8], profile: &Path) -> Option<String> {
    String::from_utf8(decrypt_any(blob, profile)?).ok()
}

/// An encrypted file in the base profile; `check` tells usable content apart.
pub struct SecretFile<'a> {
    pub path: std::path::PathBuf,
    pub profile: &'a Path,
    pub hidden: bool,
    pub check: fn(&str) -> bool,
}

impl SecretFile<'_> {
    fn decode(&self, blob: &[u8]) -> Option<String> {
        decrypt_text(blob, self.profile).filter(|t| (self.check)(t))
    }

    pub fn load(&self) -> Loaded<String> {
        store::load(&self.path, |b| self.decode(b))
    }

    pub fn save(&self, text: &str) -> std::io::Result<()> {
        let blob = encrypt(text, self.profile).ok_or_else(|| std::io::Error::other("encryption is not available"))?;
        store::save(&self.path, &blob, self.hidden, |b| self.decode(b).is_some(), |old| self.for_backup(old))
    }

    fn for_backup(&self, old: Vec<u8>) -> Vec<u8> {
        self.decode(&old).and_then(|t| protect(t.as_bytes())).unwrap_or(old)
    }

    /// True when the main file holds `text` in the format 1.x reads.
    pub fn main_is_current(&self, text: &str) -> bool {
        std::fs::read(&self.path).is_ok_and(|b| b.starts_with(b"v10") && self.decode(&b).is_some_and(|t| t.trim() == text))
    }

    /// A file that is written once never gets a backup from `save`.
    pub fn ensure_backup(&self, text: &str) {
        let bak = store::bak_path(&self.path);
        if std::fs::read(&bak).ok().and_then(|b| self.decode(&b)).as_deref() == Some(text) {
            return;
        }
        if let Some(blob) = protect(text.as_bytes()) {
            let _ = store::write_atomic(&bak, &blob, self.hidden);
        }
    }
}

fn is_json_object(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.is_object())
}

/// An encrypted JSON object in the base profile.
pub fn map_file<'a>(base: &'a Path, name: &str) -> SecretFile<'a> {
    SecretFile { path: base.join(name), profile: base, hidden: false, check: is_json_object }
}

impl SecretFile<'_> {
    /// `None`: the file exists but cannot be opened right now (do not write).
    /// An undecodable file counts as empty; `save_map` keeps it as `.bak-<time>`.
    pub fn load_map(&self) -> Option<Map<String, Value>> {
        match self.load() {
            Loaded::Good(t) => serde_json::from_str::<Value>(&t).ok().and_then(|v| v.as_object().cloned()).or_else(|| Some(Map::new())),
            Loaded::Missing | Loaded::Broken => Some(Map::new()),
            Loaded::Busy => None,
        }
    }

    pub fn save_map(&self, map: &Map<String, Value>) -> std::io::Result<()> {
        self.save(&serde_json::to_string(map)?)
    }
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("OS RNG");
    b
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;

    #[test]
    fn v10_roundtrip_and_backup() {
        let d = TempDir::new("secure");
        let f = map_file(&d.0, "keys.bin");
        assert_eq!(f.load_map(), Some(Map::new()));
        let mut m = Map::new();
        m.insert("a".into(), json!("ğüş"));
        f.save_map(&m).unwrap();
        let first = std::fs::read(&f.path).unwrap();
        assert!(first.starts_with(b"v10"), "1.x only reads v10 blobs");
        assert_eq!(f.load_map().as_ref(), Some(&m));
        let old = m.clone();
        m.insert("b".into(), json!(1));
        f.save_map(&m).unwrap();
        // The backup is readable without Local State.
        std::fs::remove_file(local_state(&d.0)).unwrap();
        assert_eq!(f.load_map(), Some(old));
        // Bare DPAPI blobs of the first 2.0 builds.
        std::fs::write(&f.path, protect(b"{\"x\":1}").unwrap()).unwrap();
        assert_eq!(f.load_map().unwrap()["x"], 1);
    }

    #[test]
    fn local_state_keeps_other_settings() {
        let d = TempDir::new("localstate");
        std::fs::write(local_state(&d.0), r#"{"browser":{"x":1},"os_crypt":{"audit_enabled":true}}"#).unwrap();
        let k = os_crypt_key_or_new(&d.0).unwrap();
        assert_eq!(os_crypt_key_or_new(&d.0), Some(k), "the key is stable");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(local_state(&d.0)).unwrap()).unwrap();
        assert_eq!(v["browser"]["x"], 1);
        assert_eq!(v["os_crypt"]["audit_enabled"], true);
    }

    #[test]
    fn undecodable_file_is_kept() {
        let d = TempDir::new("undecodable");
        let f = map_file(&d.0, "keys.bin");
        std::fs::write(&f.path, b"v10garbage-garbage-garbage-garbage").unwrap();
        assert_eq!(f.load(), Loaded::Broken);
        f.save_map(&Map::new()).unwrap();
        let kept = d.names().into_iter().find(|n| n.starts_with("keys.bin.bak-")).expect("quarantined");
        assert_eq!(std::fs::read(d.0.join(kept)).unwrap(), b"v10garbage-garbage-garbage-garbage");
    }
}
