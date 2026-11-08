//! Password-protected room chat encryption, wire-compatible with the old
//! WebCrypto code: PBKDF2-SHA256(password, "teamsync-salt", 100 000) → 256-bit
//! AES-GCM key; messages travel as `{cipher:[bytes], iv:[12 bytes]}` where
//! `cipher` includes the 16-byte GCM tag (WebCrypto's layout).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};

pub const SALT: &[u8] = b"teamsync-salt";
pub const ITERATIONS: u32 = 100_000;

pub type RoomKey = [u8; 32];

pub fn derive_key(password: &str) -> Option<RoomKey> {
    if password.is_empty() {
        return None;
    }
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), SALT, ITERATIONS, &mut key);
    Some(key)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Sealed {
    pub cipher: Vec<u8>,
    pub iv: Vec<u8>,
}

pub fn encrypt(text: &str, key: &RoomKey, iv: [u8; 12]) -> Option<Sealed> {
    let c = Aes256Gcm::new_from_slice(key).ok()?;
    let cipher = c.encrypt(Nonce::from_slice(&iv), text.as_bytes()).ok()?;
    Some(Sealed { cipher, iv: iv.to_vec() })
}

pub fn decrypt(data: &Sealed, key: &RoomKey) -> Option<String> {
    if data.iv.len() != 12 {
        return None;
    }
    let c = Aes256Gcm::new_from_slice(key).ok()?;
    let plain = c.decrypt(Nonce::from_slice(&data.iv), data.cipher.as_slice()).ok()?;
    String::from_utf8(plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vector produced by the old renderer (WebCrypto, Node 22):
    /// setupCrypto('gizli') then encrypt('merhaba dünya') with iv = 0..11.
    #[test]
    fn matches_webcrypto() {
        let key = derive_key("gizli").unwrap();
        assert_eq!(hex::encode(key), "640aaf912eae7ac66e648cd9facb3c94c4043e09f6d20c9e5de79d99db944c9f");
        let iv: [u8; 12] = core::array::from_fn(|i| i as u8);
        let s = encrypt("merhaba dünya", &key, iv).unwrap();
        assert_eq!(hex::encode(&s.cipher), "41efae05bf9da9e585f3fc7c3c63ca26b76f9202a7edec193d5416f444ae");
        assert_eq!(decrypt(&s, &key).as_deref(), Some("merhaba dünya"));
        let mut bad = s.clone();
        bad.cipher[0] ^= 1;
        assert_eq!(decrypt(&bad, &key), None);
        assert_eq!(derive_key(""), None);
    }
}
