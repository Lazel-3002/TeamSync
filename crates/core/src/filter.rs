//! SFW text filter (port of the profanity matcher in the old renderer).
//! Matching intentionally errs on the side of blocking: glued, split,
//! typo'd (Levenshtein ≤ 1–2) and first/last-letter abbreviations count.

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

const BAD_WORDS: &[&str] = &[
    "amk", "amq", "aq", "oç", "piç", "yarak", "yarrak", "amcık", "sik", "sikerim", "siktir", "orospu", "göt",
    "pezevenk", "fuck", "shit", "bitch", "asshole", "döl", "dol", "meme", "yarak", "yarrag", "yaraq", "yarraq",
    "sg", "siktir", "sktir", "am", "kaltak", "sürtük", "pç",
];

/// `toLocaleLowerCase('tr-TR')` → NFKD → strip combining marks. The dotless
/// ı is kept (mapping it to i would make "sıkıntı" contain "sik").
fn tr_lower(c: char) -> String {
    match c {
        'I' => "ı".into(),
        'İ' => "i".into(),
        c => c.to_lowercase().collect(),
    }
}

pub fn normalize(text: &str) -> String {
    let lowered: String = text.chars().map(tr_lower).collect();
    lowered.nfkd().filter(|c| !is_combining_mark(*c)).collect()
}

fn is_az09(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

fn compact(s: &str) -> String {
    s.chars().filter(|c| is_az09(*c)).collect()
}

fn normalized_bad_words() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in BAD_WORDS {
        let n = normalize(w);
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn is_subsequence(short: &[char], long: &[char]) -> bool {
    let mut i = 0;
    for ch in long {
        if i < short.len() && *ch == short[i] {
            i += 1;
        }
        if i == short.len() {
            return true;
        }
    }
    !short.is_empty() && i == short.len()
}

fn levenshtein(a: &[char], b: &[char], limit: usize) -> usize {
    if a.len().abs_diff(b.len()) > limit {
        return limit + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (cur[j - 1] + 1).min(prev[j] + 1).min(prev[j - 1] + cost);
            row_min = row_min.min(cur[j]);
        }
        if row_min > limit {
            return limit + 1;
        }
        prev = cur;
    }
    prev[b.len()]
}

/// "a.m" style: an `a`, one or more non-alphanumerics, then `m`.
fn has_split_am(n: &str) -> bool {
    let cs: Vec<char> = n.chars().collect();
    for i in 0..cs.len() {
        if cs[i].eq_ignore_ascii_case(&'a') {
            let mut j = i + 1;
            while j < cs.len() && !cs[j].is_ascii_alphanumeric() {
                j += 1;
            }
            if j > i + 1 && j < cs.len() && cs[j].eq_ignore_ascii_case(&'m') {
                return true;
            }
        }
    }
    false
}

pub fn is_profane(text: &str) -> bool {
    let normalized = normalize(text);
    if normalized.is_empty() {
        return false;
    }
    let compact_text = compact(&normalized);
    let tokens: Vec<Vec<char>> = normalized
        .split(|c: char| !is_az09(c))
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().collect())
        .collect();
    normalized_bad_words().iter().any(|bad| {
        if bad.is_empty() {
            return false;
        }
        let compact_bad = compact(bad);
        let bad_len = bad.chars().count();
        let can_match_short = compact_bad.chars().count() >= 2 && bad != "am";
        if (bad_len >= 3 || can_match_short) && !compact_bad.is_empty() && compact_text.contains(&compact_bad) {
            return true;
        }
        if bad == "am" && has_split_am(&normalized) {
            return true;
        }
        let bad_chars: Vec<char> = bad.chars().collect();
        tokens.iter().any(|token| {
            if *token == bad_chars {
                return true;
            }
            if bad_chars.len() >= 3 && token.len() >= 3 {
                let limit = if bad_chars.len() >= 6 { 2 } else { 1 };
                if levenshtein(token, &bad_chars, limit) <= limit {
                    return true;
                }
            }
            bad_chars.len() >= 4
                && token.len() >= 2
                && token.len() < bad_chars.len()
                && token[0] == bad_chars[0]
                && token[token.len() - 1] == bad_chars[bad_chars.len() - 1]
                && is_subsequence(token, &bad_chars)
        })
    })
}

fn is_letter_or_digit(c: char) -> bool {
    c.is_alphanumeric()
}

/// Replaces profane segments with █ (whitespace kept).
pub fn censor(text: &str) -> String {
    if !is_profane(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // Projection: compact a-z0-9 characters with their original indexes.
    let mut proj = String::new();
    let mut orig: Vec<usize> = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        for ch in normalize(&c.to_string()).chars() {
            if is_az09(ch) {
                proj.push(ch);
                orig.push(i);
            }
        }
    }
    let proj_chars: Vec<char> = proj.chars().collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for bad in normalized_bad_words() {
        let cb: Vec<char> = compact(&bad).chars().collect();
        if cb.len() < 2 {
            continue;
        }
        let mut from = 0;
        while from + cb.len() <= proj_chars.len() {
            let Some(found) = (from..=proj_chars.len() - cb.len()).find(|&k| proj_chars[k..k + cb.len()] == cb[..]) else { break };
            let first = orig[found];
            let last = orig[found + cb.len() - 1];
            let segment: String = chars[first..=last].iter().collect();
            let unseparated_am = bad == "am" && segment.chars().all(|c| c.is_ascii_alphanumeric());
            if !unseparated_am {
                let mut start = first;
                let mut end = last + 1;
                while start > 0 && !is_letter_or_digit(chars[start - 1]) && !chars[start - 1].is_whitespace() {
                    start -= 1;
                }
                while end < chars.len() && !is_letter_or_digit(chars[end]) && !chars[end].is_whitespace() {
                    end += 1;
                }
                ranges.push((start, end));
            }
            from = found + cb.len();
        }
    }
    // Fuzzy matches (typos/abbreviations): mask just the token.
    let mut i = 0;
    while i < chars.len() {
        if is_letter_or_digit(chars[i]) {
            let start = i;
            while i < chars.len() && is_letter_or_digit(chars[i]) {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let has_exact = ranges.iter().any(|&(s, e)| s >= start && e <= i);
            if !has_exact && is_profane(&token) {
                ranges.push((start, i));
            }
        } else {
            i += 1;
        }
    }
    if ranges.is_empty() {
        return text.to_string();
    }
    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in ranges {
        match merged.last_mut() {
            Some(prev) if s <= prev.1 => prev.1 = prev.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    let mut out: Vec<char> = chars.clone();
    for (s, e) in merged {
        for c in out.iter_mut().take(e).skip(s) {
            if !c.is_whitespace() {
                *c = '█';
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference outputs of the original JavaScript implementation (Node).
    const VECTORS: &[(&str, bool, &str)] = &[
        ("siktir git", true, "██████ ███"),
        ("S.İ.K", true, "█████"),
        ("fuuck", true, "█████"),
        ("a.m", true, "███"),
        ("ama neden", true, "███ neden"),
        ("sıkıntı yok", false, "sıkıntı yok"),
        ("merhaba dünya", false, "merhaba dünya"),
        ("hey fuck you", true, "hey ████ you"),
        ("amına", true, "█████"),
        ("SİK", true, "███"),
        ("göt", true, "███"),
        ("got it", true, "███ it"),
        ("memento", true, "████nto"),
        ("dolu bardak", true, "███u ██████"),
        ("I am here", true, "I ██ here"),
        ("Ölmek yok", false, "Ölmek yok"),
    ];

    #[test]
    fn matches_javascript() {
        for (input, profane, censored) in VECTORS {
            assert_eq!(is_profane(input), *profane, "is_profane({input:?})");
            assert_eq!(censor(input), *censored, "censor({input:?})");
        }
    }
}

/// `s.normalize('NFD').replace(/[\u0300-\u036f]/g, '')` — drops combining
/// diacritical marks (search keys).
pub fn strip_diacritics(s: &str) -> String {
    s.nfd().filter(|c| !('\u{0300}'..='\u{036f}').contains(c)).collect()
}
