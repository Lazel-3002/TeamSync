//! Room chat encryption (port of setupCrypto / encryptMsg / decryptMsg).
//! The primitives live in `teamsync_core::roomcrypto` (byte-compatible with
//! the old WebCrypto implementation).

use serde_json::Value;
use teamsync_core::roomcrypto::{self, RoomKey, Sealed};

/// PBKDF2 runs ~100k rounds; yield once first so the "joining" UI paints.
pub async fn setup_room_key(password: &str) -> Option<RoomKey> {
    if password.is_empty() {
        return None;
    }
    crate::dom::sleep(0).await;
    roomcrypto::derive_key(password)
}

pub fn encrypt_msg(text: &str, key: &RoomKey) -> Option<Value> {
    let mut iv = [0u8; 12];
    iv.copy_from_slice(&crate::util::random_bytes(12));
    serde_json::to_value(roomcrypto::encrypt(text, key, iv)?).ok()
}

pub fn decrypt_msg(data: &Value, key: &RoomKey) -> Option<String> {
    let sealed: Sealed = serde_json::from_value(data.clone()).ok()?;
    roomcrypto::decrypt(&sealed, key)
}
