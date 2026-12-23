//! Sunucusuz profil resimlerinin saf kısmı (js/profile-media.js): tanımlayıcı
//! biçimi, kabul edilen adresler, dosya imzası, parça hesabı ve sunucuya
//! yazılan satırların temizliği.

use serde_json::{Map, Value};

pub const KB: usize = 1024;
pub const MB: usize = 1024 * 1024;
/// Ağdan kabul edilen en büyük tek öğe.
pub const ITEM_BYTES: usize = 2 * MB;
/// Ham parça boyu (60 000 karakter base64).
pub const CHUNK: usize = 45_000;

/// `tsm:<sahibin friendId'si>:<sha256 hex>:<bayt>`
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaRef {
    pub fid: String,
    pub hash: String,
    pub size: usize,
}

impl MediaRef {
    pub fn text(&self) -> String {
        format!("tsm:{}:{}:{}", self.fid, self.hash, self.size)
    }
}

pub fn valid_fid(v: &str) -> bool {
    (3..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_hash(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn parse(v: &str) -> Option<MediaRef> {
    let mut it = v.strip_prefix("tsm:")?.split(':');
    let (fid, hash, size) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || !valid_fid(fid) || !valid_hash(hash) {
        return None;
    }
    if !(1..=8).contains(&size.len()) || !size.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let size: usize = size.parse().ok()?;
    (size > 0 && size <= ITEM_BYTES).then(|| MediaRef { fid: fid.into(), hash: hash.into(), size })
}

/// Eski Supabase "avatars" kovası adresi (yalnızca okunur).
pub fn is_legacy_url(v: &str) -> bool {
    (|| {
        if v.len() >= 400 {
            return None;
        }
        let (host, path) = v.strip_prefix("https://")?.split_once('/')?;
        let sub = host.strip_suffix(".supabase.co")?;
        let sub_ok = (8..=40).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        let file = path.strip_prefix("storage/v1/object/public/avatars/")?;
        let (p, q) = file.split_once('?').map_or((file, ""), |(p, q)| (p, q));
        let p_ok = (1..=160).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b));
        let q_ok = q.len() <= 60 && q.bytes().all(|b| b.is_ascii_alphanumeric() || b"=&._-".contains(&b));
        (sub_ok && p_ok && q_ok).then_some(())
    })()
    .is_some()
}

/// Yalnız yerelde duran eski base64 avatar.
pub fn is_local_data_image(v: &str) -> bool {
    (|| {
        if v.len() > 2 * MB || !v.is_ascii() {
            return None;
        }
        let head = v.get(..v.len().min(32))?.to_ascii_lowercase();
        let rest = head.strip_prefix("data:image/")?;
        let kind = ["png", "jpeg", "jpg", "gif", "webp"].iter().find(|k| rest.strip_prefix(**k).is_some_and(|r| r.starts_with(";base64,")))?;
        let body = v.get("data:image/".len() + kind.len() + ";base64,".len()..)?;
        (!body.is_empty() && body.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))).then_some(())
    })()
    .is_some()
}

/// Dosya imzasından resim türü; tanınmazsa boş metin.
pub fn sniff(b: &[u8]) -> &'static str {
    if b.len() < 12 {
        return "";
    }
    if b.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        "image/png"
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        "image/gif"
    } else if b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" {
        "image/webp"
    } else {
        ""
    }
}

pub fn chunk_count(size: usize) -> usize {
    size.div_ceil(CHUNK)
}

/// `i` numaralı parçanın beklenen boyu.
pub fn chunk_len(size: usize, i: usize) -> usize {
    size.saturating_sub(i * CHUNK).min(CHUNK)
}

pub fn fmt_size(n: usize) -> String {
    if n >= MB {
        if n % MB == 0 {
            return format!("{} MB", n / MB);
        }
        let v = n as f64 / MB as f64;
        return if n >= 10 * MB { format!("{v:.0} MB") } else { format!("{v:.1} MB") };
    }
    format!("{} KB", ((n as f64 / KB as f64).round() as usize).max(1))
}

/// Supabase'e giden her satır buradan geçer: data:/blob: değerler ve 2048
/// karakteri aşan metinler `null` olur (resim baytı sunucuya ASLA gitmez).
/// `dropped` atılan her alanın yoluyla çağrılır.
pub fn server_safe(v: &Value, path: &str, dropped: &mut dyn FnMut(&str)) -> Value {
    safe_at(v, path, 0, dropped).unwrap_or(Value::Null)
}

fn safe_at(v: &Value, path: &str, depth: u32, dropped: &mut dyn FnMut(&str)) -> Option<Value> {
    if depth > 6 {
        return None;
    }
    Some(match v {
        Value::String(s) => {
            let head: String = s.trim_start().chars().take(5).collect::<String>().to_ascii_lowercase();
            if head == "data:" || head == "blob:" || s.encode_utf16().count() > 2048 {
                dropped(path);
                Value::Null
            } else {
                v.clone()
            }
        }
        Value::Array(a) => Value::Array(a.iter().enumerate().map(|(i, x)| safe_at(x, &format!("{path}[{i}]"), depth + 1, dropped).unwrap_or(Value::Null)).collect()),
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, x) in o {
                if let Some(x) = safe_at(x, &format!("{path}.{k}"), depth + 1, dropped) {
                    out.insert(k.clone(), x);
                }
            }
            Value::Object(out)
        }
        _ => v.clone(),
    })
}

/// Arama sesi dosyasının türü (ilk 16 bayt yeter).
pub fn sniff_audio(b: &[u8]) -> Option<&'static str> {
    if b.len() < 12 {
        return None;
    }
    Some(match b {
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => "wav",
        [b'O', b'g', b'g', b'S', ..] => "ogg",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "webm",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "m4a",
        [b'I', b'D', b'3', ..] => "mp3",
        [0xff, x, ..] if x & 0xf6 == 0xf0 => "aac",
        [0xff, x, ..] if x & 0xe0 == 0xe0 => "mp3",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Beklenen değerler js/profile-media.js'in kendi çıktısıdır.
    #[test]
    fn refs_match_js() {
        let h = "ab".repeat(32);
        let ok = |s: &str| parse(s).map(|r| r.size);
        assert_eq!(parse(&format!("tsm:KNK-1:{h}:5000")), Some(MediaRef { fid: "KNK-1".into(), hash: h.clone(), size: 5000 }));
        assert_eq!(ok(&format!("tsm:KN:{h}:5000")), None);
        assert_eq!(ok(&format!("tsm:KNK-1:{}:5", h.to_uppercase())), None);
        assert_eq!(ok(&format!("tsm:KNK-1:{h}:0")), None);
        assert_eq!(ok(&format!("tsm:KNK-1:{h}:2097152")), Some(2_097_152));
        assert_eq!(ok(&format!("tsm:KNK-1:{h}:2097153")), None);
        assert_eq!(ok(&format!("tsm:KNK-1:{h}:123456789")), None);
        assert_eq!(ok(&format!("tsm:KNK 1:{h}:5")), None);
        assert_eq!(ok(&format!("tsm:KNK-1:{h}:5 ")), None);
        assert_eq!(ok(&format!("tsm:KNK-1:{h}:05")), Some(5));
        assert_eq!(parse(&format!("tsm:KNK-1:{h}:77")).unwrap().text(), format!("tsm:KNK-1:{h}:77"));
    }

    #[test]
    fn urls_match_js() {
        let base = "https://zperyrjpfumtblossyod.supabase.co/storage/v1/object/public/avatars/";
        for (u, want) in [
            (format!("{base}u1/a.png?t=1"), true),
            (format!("{base}u1/a.png?"), true),
            ("https://short.supabase.co/storage/v1/object/public/avatars/u1/a.png".into(), false),
            ("https://evil.example/a.png".into(), false),
            (base.to_string(), false),
            ("https://ZPERYRJPFUMT.supabase.co/storage/v1/object/public/avatars/a".into(), false),
            (format!("{base}a?b?c"), false),
        ] {
            assert_eq!(is_legacy_url(&u), want, "{u}");
        }
        for (d, want) in [
            ("data:image/png;base64,AAAA", true),
            ("DATA:IMAGE/JPG;BASE64,AA==", true),
            ("data:image/svg+xml;base64,AA", false),
            ("data:image/png;base64,", false),
            ("data:image/bmp;base64,AA", false),
            ("data:image/png;base64,A A", false),
            ("data:image/png;base64,ğ", false),
        ] {
            assert_eq!(is_local_data_image(d), want, "{d}");
        }
    }

    #[test]
    fn sizes_and_signatures_match_js() {
        let got: Vec<String> = [0, 500, 1024, 1536, 300 * 1024, 1_048_575, 1_048_576, 1_572_864, 2_097_152, 10_485_760, 11_000_000, 20 * 1_048_576].map(fmt_size).to_vec();
        assert_eq!(got, ["1 KB", "1 KB", "1 KB", "2 KB", "300 KB", "1024 KB", "1 MB", "1.5 MB", "2 MB", "10 MB", "10 MB", "20 MB"]);
        let pad = |b: &[u8]| { let mut v = b.to_vec(); v.resize(12, 0); v };
        assert_eq!(sniff(&pad(&[0x89, 0x50, 0x4e, 0x47, 13, 10, 0x1a, 10])), "image/png");
        assert_eq!(sniff(&pad(&[0xff, 0xd8, 0xff])), "image/jpeg");
        assert_eq!(sniff(&pad(b"GIF89a")), "image/gif");
        assert_eq!(sniff(&pad(b"GIF88a")), "");
        assert_eq!(sniff(b"RIFF\x01\x02\x03\x04WEBP"), "image/webp");
        assert_eq!(sniff(b"GIF89a"), "");
        assert_eq!((chunk_count(1), chunk_count(45_000), chunk_count(45_001)), (1, 1, 2));
        assert_eq!((chunk_len(100_000, 0), chunk_len(100_000, 2), chunk_len(100_000, 3)), (45_000, 10_000, 0));
    }

    #[test]
    fn server_rows_match_js() {
        let row = json!({ "a": "x", "b": " data:image/png;base64,AA", "c": ["blob:zz", "ok"], "d": { "e": "y".repeat(2049) }, "n": 3, "z": null,
            "deep": { "a": { "b": { "c": { "d": { "e": { "f": 1 } } } } } } });
        let mut n = 0;
        let out = server_safe(&row, "profiles", &mut |_| n += 1);
        assert_eq!(out, json!({ "a": "x", "b": null, "c": [null, "ok"], "d": { "e": null }, "n": 3, "z": null, "deep": { "a": { "b": { "c": { "d": { "e": {} } } } } } }));
        assert_eq!(n, 3);
    }
}

#[cfg(test)]
mod audio_tests {
    use super::sniff_audio;

    #[test]
    fn audio_types() {
        let pad = |h: &[u8]| [h, &[0u8; 16]].concat();
        assert_eq!(sniff_audio(b"RIFF\0\0\0\0WAVEfmt "), Some("wav"));
        assert_eq!(sniff_audio(&pad(b"OggS")), Some("ogg"));
        assert_eq!(sniff_audio(&pad(&[0x1a, 0x45, 0xdf, 0xa3])), Some("webm"));
        assert_eq!(sniff_audio(&pad(b"\0\0\0 ftypM4A ")), Some("m4a"));
        assert_eq!(sniff_audio(&pad(b"ID3\x04")), Some("mp3"));
        assert_eq!(sniff_audio(&pad(&[0xff, 0xf1])), Some("aac"));
        assert_eq!(sniff_audio(&pad(&[0xff, 0xfb])), Some("mp3"));
        assert_eq!(sniff_audio(&pad(b"MZ")), None);
        assert_eq!(sniff_audio(b"OggS"), None);
    }
}
