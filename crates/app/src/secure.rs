//! Secret storage — replacement for Electron's `safeStorage`.
//!
//! New data is protected with Windows DPAPI (current user). Data written by
//! the Electron build is in Chromium's `os_crypt` format: `"v10" || nonce(12)
//! || AES-256-GCM(ciphertext || tag)`, keyed by `os_crypt.encrypted_key` in the
//! profile's `Local State` (itself `"DPAPI" || DPAPI blob`). Both are read, so
//! existing device identities keep working. (Chromium also falls back to raw
//! DPAPI for un-prefixed data, so the old app can read what we write.)

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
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

/// The Chromium os_crypt key of an Electron profile, if present.
fn os_crypt_key(profile: &Path) -> Option<[u8; 32]> {
    let text = std::fs::read_to_string(profile.join("Local State")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let b64 = v.get("os_crypt")?.get("encrypted_key")?.as_str()?;
    let raw = STANDARD.decode(b64).ok()?;
    let blob = raw.strip_prefix(b"DPAPI")?;
    let key = unprotect(blob)?;
    key.try_into().ok()
}

/// Decrypts data written either by this app (DPAPI) or by Electron's
/// `safeStorage` (`v10` + AES-GCM). `profile` is the folder holding the
/// Electron `Local State`.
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

pub fn read_secret_file(path: &Path, profile: &Path) -> Option<String> {
    let raw = std::fs::read(path).ok()?;
    let plain = decrypt_any(&raw, profile)?;
    String::from_utf8(plain).ok()
}

/// Writes `text` DPAPI-protected. Windows refuses to overwrite a hidden file
/// with some APIs, so the hidden attribute is dropped and restored around the write.
pub fn write_secret_file(path: &Path, text: &str, hidden: bool) -> std::io::Result<()> {
    let blob = protect(text.as_bytes()).ok_or_else(|| std::io::Error::other("DPAPI protect failed"))?;
    set_hidden(path, false);
    std::fs::write(path, blob)?;
    if hidden {
        set_hidden(path, true);
    }
    Ok(())
}

#[cfg(windows)]
fn set_hidden(path: &Path, hidden: bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let attrs = GetFileAttributesW(PCWSTR(wide.as_ptr()));
        if attrs == INVALID_FILE_ATTRIBUTES {
            return;
        }
        let next = if hidden { attrs | FILE_ATTRIBUTE_HIDDEN.0 } else { attrs & !FILE_ATTRIBUTE_HIDDEN.0 };
        if next != attrs {
            let _ = SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(next));
        }
    }
}

#[cfg(not(windows))]
fn set_hidden(_path: &Path, _hidden: bool) {}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("OS RNG");
    b
}
