//! Byte-compatible re-implementation of `CryptoJS.AES.encrypt(text, passphrase)`
//! and `CryptoJS.AES.decrypt(...)` as used by the old JavaScript client for MQTT
//! end-to-end encryption (`E2EE:` prefixed payloads).
//!
//! CryptoJS' passphrase mode is OpenSSL's `enc -aes-256-cbc -md md5`:
//! `EVP_BytesToKey(MD5, passphrase, salt, 1 round)` derives a 32 byte key and a
//! 16 byte IV, the plaintext is PKCS#7 padded, and the output is
//! `base64("Salted__" || salt || ciphertext)`.

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

const MAGIC: &[u8; 8] = b"Salted__";

fn evp_bytes_to_key(pass: &[u8], salt: &[u8; 8]) -> ([u8; 32], [u8; 16]) {
    let mut out = Vec::with_capacity(48);
    let mut prev: Vec<u8> = Vec::new();
    while out.len() < 48 {
        let mut h = Md5::new();
        h.update(&prev);
        h.update(pass);
        h.update(salt);
        prev = h.finalize().to_vec();
        out.extend_from_slice(&prev);
    }
    let mut key = [0u8; 32];
    let mut iv = [0u8; 16];
    key.copy_from_slice(&out[..32]);
    iv.copy_from_slice(&out[32..48]);
    (key, iv)
}

/// Encrypts `plaintext` with `passphrase` using the given 8 byte salt.
/// The caller supplies the salt so this crate stays free of an RNG.
pub fn encrypt(plaintext: &str, passphrase: &str, salt: [u8; 8]) -> String {
    let (key, iv) = evp_bytes_to_key(passphrase.as_bytes(), &salt);
    let ct = Aes256CbcEnc::new(&key.into(), &iv.into())
        .encrypt_padded_vec_mut::<Pkcs7>(plaintext.as_bytes());
    let mut blob = Vec::with_capacity(16 + ct.len());
    blob.extend_from_slice(MAGIC);
    blob.extend_from_slice(&salt);
    blob.extend_from_slice(&ct);
    STANDARD.encode(blob)
}

/// Decrypts a CryptoJS passphrase ciphertext. Returns `None` for a wrong key,
/// corrupted data, invalid UTF-8 or an empty result — exactly the cases in
/// which the JavaScript client threw and dropped the message.
pub fn decrypt(ciphertext_b64: &str, passphrase: &str) -> Option<String> {
    let blob = STANDARD.decode(ciphertext_b64.trim()).ok()?;
    if blob.len() < 16 + 16 || &blob[..8] != MAGIC || (blob.len() - 16) % 16 != 0 {
        return None;
    }
    let mut salt = [0u8; 8];
    salt.copy_from_slice(&blob[8..16]);
    let (key, iv) = evp_bytes_to_key(passphrase.as_bytes(), &salt);
    let pt = Aes256CbcDec::new(&key.into(), &iv.into())
        .decrypt_padded_vec_mut::<Pkcs7>(&blob[16..])
        .ok()?;
    let s = String::from_utf8(pt).ok()?;
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// The MQTT E2EE wrapper of the old client: the secret is the third topic
/// segment (`teamsync/<x>/<secret>/...`), and only JSON object payloads are
/// encrypted.
pub fn mqtt_secret_for_topic(topic: &str) -> Option<&str> {
    topic.split('/').nth(2).filter(|s| !s.is_empty())
}

pub const E2EE_PREFIX: &str = "E2EE:";

pub fn wrap_outgoing(topic: &str, message: &str, salt: [u8; 8]) -> String {
    if !message.trim_start().starts_with('{') {
        return message.to_string();
    }
    match mqtt_secret_for_topic(topic) {
        Some(secret) => format!("{E2EE_PREFIX}{}", encrypt(message, secret, salt)),
        None => message.to_string(),
    }
}

/// Returns `Some(plaintext)` for a usable message, `None` when an `E2EE:`
/// payload cannot be decrypted (the old client silently ignored those).
pub fn unwrap_incoming(topic: &str, message: &str) -> Option<String> {
    match message.strip_prefix(E2EE_PREFIX) {
        Some(rest) => decrypt(rest, mqtt_secret_for_topic(topic)?),
        None => Some(message.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let c = encrypt("{\"type\":\"hello\"}", "room-secret", [1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(c.starts_with("U2FsdGVkX1")); // "Salted__" in base64
        assert_eq!(decrypt(&c, "room-secret").as_deref(), Some("{\"type\":\"hello\"}"));
        assert_eq!(decrypt(&c, "wrong"), None);
    }

    #[test]
    fn decrypts_cryptojs_output() {
        // Produced by the vendored CryptoJS 4.2 build of the old client:
        // CryptoJS.AES.encrypt('{"type":"hello","ü":"çğış"}', 'KNK-SECRET').toString()
        let c = "U2FsdGVkX18CP3Rb6frp8SSsu+LfBeN9a8NE4D71z0Jgr7f5+PM/qsYmlaGSvFQwRugT9fVyS3lOdQnPc0mj/w==";
        assert_eq!(decrypt(c, "KNK-SECRET").as_deref(), Some("{\"type\":\"hello\",\"ü\":\"çğış\"}"));
        assert_eq!(decrypt(c, "KNK-SECRET2"), None);
    }

    #[test]
    fn topic_wrapping() {
        let t = "teamsync/user/KNK-ABC/events";
        let w = wrap_outgoing(t, "{\"x\":1}", [9; 8]);
        assert!(w.starts_with(E2EE_PREFIX));
        assert_eq!(unwrap_incoming(t, &w).as_deref(), Some("{\"x\":1}"));
        assert_eq!(wrap_outgoing(t, "plain", [9; 8]), "plain");
        assert_eq!(unwrap_incoming("a/b/c", "E2EE:garbage"), None);
    }
}
