//! Hesap kuralları: arkadaş listesi birleştirme, yuva seçimi, kullanıcı adı.

/// Üç yönlü birleştirme: `base` son eşitlenen kimlikler. Dönen: yerelden
/// silinecekler (öbür cihazda çıkarılmış) ve eklenecekler (öbür cihazda eklenmiş).
pub fn merge_ids(base: Option<&[String]>, server: &[String], local: &[String]) -> (Vec<String>, Vec<String>) {
    let base = base.unwrap_or(local);
    let drop = local.iter().filter(|id| base.contains(id) && !server.contains(id)).cloned().collect();
    let add = server.iter().filter(|id| !local.contains(id) && !base.contains(id)).cloned().collect();
    (drop, add)
}

/// Silinmiş yuvalar yeniden kullanılmaz: o yuvayla giriş buluttaki eski hesabı açar.
pub fn next_fresh_slot(high: Option<u32>, local_slots: &[u32]) -> u32 {
    high.into_iter().chain(local_slots.iter().copied()).max().map_or(0, |h| h + 1)
}

/// Sunucudaki denetimle aynı: `^[A-Za-z0-9_.]{3,20}$`.
pub fn valid_username(v: &str) -> bool {
    (3..=20).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

pub fn suggest_username(name: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.chars() {
        if c.is_whitespace() {
            if !gap {
                out.push('_');
            }
            gap = true;
            continue;
        }
        gap = false;
        let c = match c {
            'ç' | 'Ç' => 'c',
            'ğ' | 'Ğ' => 'g',
            'ı' | 'İ' => 'i',
            'ö' | 'Ö' => 'o',
            'ş' | 'Ş' => 's',
            'ü' | 'Ü' => 'u',
            c => c,
        };
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            out.push(c);
        }
    }
    out.truncate(20); // yalnızca ASCII
    if out.len() >= 3 { out } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn merge_keeps_both_sides_changes() {
        // a: iki yanda da var; b: öbür cihazda çıkarıldı; c: burada eklendi;
        // d: öbür cihazda eklendi; e: burada çıkarıldı.
        let (drop, add) = merge_ids(Some(&v("a b e")), &v("a d e"), &v("a b c"));
        assert_eq!((drop, add), (v("b"), v("d")));
        // Taban bilinmiyorsa yerel liste taban sayılır.
        assert_eq!(merge_ids(None, &v("a x"), &v("a b")), (v("b"), v("x")));
    }

    #[test]
    fn deleted_slots_are_not_reused() {
        assert_eq!(next_fresh_slot(None, &[]), 0);
        assert_eq!(next_fresh_slot(Some(2), &[0]), 3);
        assert_eq!(next_fresh_slot(None, &[0, 1]), 2);
    }

    #[test]
    fn usernames() {
        assert!(valid_username("Ali_1.x") && !valid_username("ab") && !valid_username("çok_iyi") && !valid_username(&"a".repeat(21)));
        assert_eq!(suggest_username("Çağrı  Öz!"), "cagri_oz");
        assert_eq!(suggest_username("İ"), "");
    }
}
