//! Server invite codes (port of the invite helpers in js/space/servers.js).
//! A code derives (PBKDF2-SHA256, 60k rounds) both the rendezvous topic and
//! the AES key used on it, so the broker never sees the code.

use sha2::{Digest, Sha256};

pub const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// `(topic, aes_key)`: topic = `teamsync/inv/<hex(bits[0..16])>`.
pub fn material(code: &str) -> (String, [u8; 32]) {
    let mut bits = [0u8; 48];
    pbkdf2::pbkdf2_hmac::<Sha256>(code.as_bytes(), b"teamsync-invite-v1", 60_000, &mut bits);
    let mut key = [0u8; 32];
    key.copy_from_slice(&bits[16..48]);
    (format!("teamsync/inv/{}", hex::encode(&bits[..16])), key)
}

/// 10 random bytes → 10 chars (`byte % 32`).
pub fn code_from_bytes(bytes: &[u8]) -> String {
    bytes.iter().take(10).map(|b| ALPHABET[(*b % 32) as usize] as char).collect()
}

fn is_code_char(c: char) -> bool {
    matches!(c, 'A'..='H' | 'J'..='N' | 'P'..='Z' | '2'..='9')
}

/// Accepts `ABCDE-FGH23`, `ABCDEFGH23` or `teamsync://invite/…` anywhere in
/// the text (upper-cased first), like the old regex.
pub fn parse(text: &str) -> Option<String> {
    let up = text.to_uppercase();
    let chars: Vec<char> = up.chars().collect();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for start in 0..chars.len() {
        if start > 0 && is_word(chars[start - 1]) {
            continue;
        }
        let take5 = |from: usize| -> Option<String> {
            let s: String = chars.get(from..from + 5)?.iter().collect();
            s.chars().all(is_code_char).then_some(s)
        };
        let Some(a) = take5(start) else { continue };
        let mut next = start + 5;
        if chars.get(next) == Some(&'-') {
            next += 1;
        }
        let Some(b) = take5(next) else { continue };
        let end = next + 5;
        if chars.get(end).is_some_and(|c| is_word(*c)) {
            continue;
        }
        return Some(format!("{a}{b}"));
    }
    None
}

pub fn link(code: &str) -> String {
    format!("teamsync://invite/{code}")
}

/// `teamsync/dir/v1/<sha256("dir|sid")[..24]>`.
pub fn directory_topic(sid: &str) -> String {
    format!("teamsync/dir/v1/{}", &hex::encode(Sha256::digest(format!("dir|{sid}").as_bytes()))[..24])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectors from WebCrypto (Node 22).
    #[test]
    fn matches_webcrypto() {
        let (topic, key) = material("ABCDEFGH23");
        assert_eq!(topic, "teamsync/inv/e8d24516c973ed1c446fe7f6c683e0bc");
        assert_eq!(hex::encode(key), "6b2d8a7c4fee995fe4bb749b34c52e0cc1a165146413f5b455afbd62e671ee06");
        assert_eq!(directory_topic("srv1"), "teamsync/dir/v1/95f7b768fe973b1f3152ca6a");
    }

    #[test]
    fn parsing() {
        assert_eq!(parse("join: teamsync://invite/abcde-fgh23 ok").as_deref(), Some("ABCDEFGH23"));
        assert_eq!(parse("ABCDEFGH23").as_deref(), Some("ABCDEFGH23"));
        assert_eq!(parse("XABCDEFGH23"), None);
        assert_eq!(parse("ABCDEFGHI3"), None);
        assert_eq!(code_from_bytes(&[0, 31, 32, 255, 1, 2, 3, 4, 5, 6]), "A9A9BCDEFG");
    }
}
