//! Small shared helpers of the old renderer (validation, safe URLs, file
//! types, sizes, ids).

use wasm_bindgen::JsCast;

pub use crate::dom::esc as escape_html;

pub fn uuid() -> String {
    web_sys::window()
        .and_then(|w| w.crypto().ok())
        .map(|c| c.random_uuid())
        .unwrap_or_else(|| format!("{:x}", (js_sys::Math::random() * 1e16) as u64))
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    if let Some(c) = web_sys::window().and_then(|w| w.crypto().ok()) {
        let _ = c.get_random_values_with_u8_array(&mut v);
    }
    v
}

/// `Math.random().toString(16).slice(2, 2 + n)`-style short random hex.
pub fn rand_hex(n: usize) -> String {
    hex::encode(random_bytes(n.div_ceil(2)))[..n].to_string()
}

pub fn is_valid_peer_id(v: &str) -> bool {
    (1..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_valid_friend_event_id(v: &str) -> bool {
    (3..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn safe_dom_id(prefix: &str, value: &str) -> String {
    let clean: String = value
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .take(128)
        .collect();
    format!("{prefix}{clean}")
}

pub fn safe_avatar_url(v: &str) -> String {
    if v.len() > 2 * 1024 * 1024 {
        return String::new();
    }
    let l = v.to_ascii_lowercase();
    if l.starts_with("https://") {
        return v.to_string();
    }
    if let Some(rest) = l.strip_prefix("data:image/") {
        if rest.starts_with("svg+xml") {
            return String::new();
        }
        let sub_end = rest.find(';').unwrap_or(0);
        let sub = &rest[..sub_end];
        if sub_end > 0
            && sub.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
            && rest[sub_end..].starts_with(";base64,")
        {
            return v.to_string();
        }
    }
    String::new()
}

pub fn safe_avatar_opt(v: Option<&str>) -> Option<String> {
    v.map(safe_avatar_url).filter(|s| !s.is_empty())
}

pub fn safe_file_name(v: &str) -> String {
    let s: String = v
        .chars()
        .map(|c| if (c as u32) < 0x20 || "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .take(255)
        .collect();
    if s.is_empty() {
        "dosya".into()
    } else {
        s
    }
}

pub fn safe_media_url(v: &str, kind: &str) -> String {
    if v.len() > 30 * 1024 * 1024 {
        return String::new();
    }
    let l = v.to_ascii_lowercase();
    if kind == "image" && l.starts_with("data:image/svg+xml") {
        return String::new();
    }
    if l.starts_with("blob:") {
        return v.to_string();
    }
    let prefix = match kind {
        "image" => "data:image/",
        "video" => "data:video/",
        _ => "data:",
    };
    if !l.starts_with(prefix) {
        return String::new();
    }
    if kind == "file"
        && ["data:text/html", "data:text/javascript", "data:application/javascript", "data:image/svg+xml"]
            .iter()
            .any(|p| l.starts_with(p))
    {
        return String::new();
    }
    v.to_string()
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn is_image_file(name: &str, mime: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    if m.starts_with("image/") && !m.starts_with("image/svg+xml") {
        return true;
    }
    matches!(ext_of(name).as_str(), "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "avif" | "ico" | "heic" | "heif" | "tif" | "tiff")
}

pub fn is_video_file(name: &str, mime: &str) -> bool {
    if mime.to_ascii_lowercase().starts_with("video/") {
        return true;
    }
    matches!(ext_of(name).as_str(), "mp4" | "webm" | "mov" | "m4v" | "ogv")
}

pub fn is_pdf_file(name: &str, mime: &str) -> bool {
    mime.eq_ignore_ascii_case("application/pdf") || ext_of(name) == "pdf"
}

pub fn is_audio_file(name: &str, mime: &str) -> bool {
    mime.to_ascii_lowercase().starts_with("audio/") || matches!(ext_of(name).as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac")
}

pub fn is_previewable_file(name: &str, mime: &str) -> bool {
    if is_pdf_file(name, mime) || is_video_file(name, mime) || mime.to_ascii_lowercase().starts_with("text/") {
        return true;
    }
    matches!(
        ext_of(name).as_str(),
        "txt" | "md" | "markdown" | "csv" | "json" | "log" | "xml" | "ini" | "cfg" | "conf" | "yml" | "yaml" | "js" | "mjs" | "ts" | "css" | "html" | "htm"
    )
}

pub fn file_card_icon(name: &str, mime: &str) -> &'static str {
    if is_video_file(name, mime) {
        return r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="4" width="20" height="16" rx="3"></rect><polygon points="10 8.5 16.5 12 10 15.5 10 8.5" fill="currentColor" stroke="none"></polygon></svg>"#;
    }
    if is_audio_file(name, mime) {
        return r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 18V5l12-2v13"></path><circle cx="6" cy="18" r="3"></circle><circle cx="18" cy="16" r="3"></circle></svg>"#;
    }
    if matches!(ext_of(name).as_str(), "zip" | "rar" | "7z" | "tar" | "gz") {
        return r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="7" width="18" height="14" rx="2"></rect><path d="M3 7l3-4h5l1 2h6l3 4"></path><line x1="12" y1="7" x2="12" y2="21"></line></svg>"#;
    }
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path><polyline points="14 2 14 8 20 8"></polyline><line x1="8" y1="13" x2="16" y2="13"></line><line x1="8" y1="17" x2="13" y2="17"></line></svg>"#
}

pub fn format_file_size(bytes: f64) -> String {
    if !bytes.is_finite() || bytes <= 0.0 {
        return String::new();
    }
    if bytes < 1024.0 {
        return format!("{bytes} B");
    }
    if bytes < 1024.0 * 1024.0 {
        return format!("{:.1} KB", bytes / 1024.0);
    }
    format!("{:.2} MB", bytes / (1024.0 * 1024.0))
}

pub fn data_url_byte_size(data_url: &str) -> usize {
    let Some(comma) = data_url.find(',') else { return 0 };
    let data = &data_url[comma + 1..];
    let padding = if data.ends_with("==") { 2 } else if data.ends_with('=') { 1 } else { 0 };
    ((data.len() as f64 * 3.0 / 4.0).round() as usize).saturating_sub(padding)
}

pub fn data_url_to_blob(data_url: &str) -> Option<web_sys::Blob> {
    let rest = data_url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let (mime, b64) = match meta.strip_suffix(";base64") {
        Some(m) => (m, true),
        None => (meta, false),
    };
    let mime = if mime.is_empty() { "application/octet-stream" } else { mime };
    let bytes = if b64 {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(data.trim()).ok()?
    } else {
        js_sys::decode_uri_component(data).ok()?.as_string()?.chars().map(|c| c as u8).collect()
    };
    bytes_to_blob(&bytes, mime)
}

pub fn bytes_to_blob(bytes: &[u8], mime: &str) -> Option<web_sys::Blob> {
    let arr = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&arr);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts).ok()
}

/// The old `getAvatarHash`: 32-bit string hash in base 36.
pub fn avatar_hash(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    let mut hash: i32 = 0;
    for unit in s.encode_utf16() {
        hash = hash.wrapping_shl(5).wrapping_sub(hash).wrapping_add(unit as i32);
    }
    Some(to_base36(hash.unsigned_abs() as u64))
}

pub fn to_base36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(digits[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

pub fn object_url(blob: &web_sys::Blob) -> String {
    web_sys::Url::create_object_url_with_blob(blob).unwrap_or_default()
}

pub fn revoke_url(url: &str) {
    let _ = web_sys::Url::revoke_object_url(url);
}

pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

/// Truncates to `max` characters (not bytes).
pub fn trunc(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

pub fn json_str<'a>(v: &'a serde_json::Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

pub fn blob_from_js(v: wasm_bindgen::JsValue) -> Option<web_sys::Blob> {
    v.dyn_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn avatars() {
        assert_eq!(safe_avatar_url("https://x/y.png"), "https://x/y.png");
        assert_eq!(safe_avatar_url("data:image/png;base64,AAA"), "data:image/png;base64,AAA");
        assert_eq!(safe_avatar_url("data:image/svg+xml;base64,AAA"), "");
        assert_eq!(safe_avatar_url("http://x"), "");
        assert_eq!(to_base36(46655), "zzz");
    }
}

/// `CSS.escape` for attribute-selector values (`[data-uid="..."]`).
pub fn css_escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\a "),
            _ => out.push(c),
        }
    }
    out
}

/// `toLocaleUpperCase('tr-TR')` for one character (i → İ).
pub fn tr_upper(c: char) -> String {
    match c {
        'i' => "İ".into(),
        'ı' => "I".into(),
        c => c.to_uppercase().collect(),
    }
}
