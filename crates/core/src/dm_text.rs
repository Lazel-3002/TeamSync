//! Uzun DM metnini, alıcının kabul ettiği boya bölme (js/renderer.js
//! `splitDmText`). Uzunluklar JS ile aynı ölçüyle: UTF-16 birimi.

pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

fn regional(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Önceki karaktere yapışan: birleşen işaret, varyasyon seçici, ten rengi, etiket.
fn extends(c: char) -> bool {
    matches!(c,
        '\u{200D}' | '\u{0300}'..='\u{036F}' | '\u{0483}'..='\u{0489}' | '\u{0591}'..='\u{05C7}' | '\u{0610}'..='\u{061A}'
        | '\u{064B}'..='\u{065F}' | '\u{0900}'..='\u{0903}' | '\u{093A}'..='\u{094F}' | '\u{0E31}' | '\u{0E34}'..='\u{0E3A}'
        | '\u{0E47}'..='\u{0E4E}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}'
        | '\u{FE00}'..='\u{FE0F}' | '\u{FE20}'..='\u{FE2F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
}

/// `max` UTF-16 birimini aşmayan parçalar; emoji dizileri bölünmez.
pub fn split_text(text: &str, max: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while utf16_len(rest) > max && max >= 2 {
        let mut used = 0;
        let mut flags = 0;
        let mut prev = '\0';
        let (mut cut, mut hard) = (0, rest.len());
        for (i, c) in rest.char_indices() {
            // Bayraklar iki bölgesel harften oluşur: çiftin ortasından kesilmez.
            let mid_flag = regional(c) && regional(prev) && flags % 2 == 1;
            if i > 0 && !extends(c) && prev != '\u{200D}' && !mid_flag && !(prev == '\r' && c == '\n') {
                cut = i;
            }
            if used + c.len_utf16() > max {
                hard = i;
                break;
            }
            used += c.len_utf16();
            flags = if regional(c) { flags + 1 } else { 0 };
            prev = c;
        }
        let at = if cut == 0 { hard } else { cut };
        parts.push(rest[..at].to_string());
        rest = &rest[at..];
    }
    if !rest.is_empty() {
        parts.push(rest.to_string());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_join_back_and_fit() {
        let family = "👨‍👩‍👧‍👦";
        for text in ["", "kısa", &"ş".repeat(95), &family.repeat(9), &"🇹🇷".repeat(20), &"e\u{301}".repeat(30)] {
            let parts = split_text(text, 25);
            assert_eq!(parts.concat(), text);
            assert!(parts.iter().all(|p| utf16_len(p) <= 25 && !p.is_empty()));
        }
    }

    #[test]
    fn emoji_sequences_stay_whole() {
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(split_text(&family.repeat(4), 25), vec![family.repeat(2), family.repeat(2)]);
        assert_eq!(split_text(&"🇹🇷".repeat(3), 6), vec!["🇹🇷", "🇹🇷", "🇹🇷"]);
        assert_eq!(split_text("aa👍🏽", 4), vec!["aa", "👍🏽"]);
        // Tek küme sınırdan uzunsa yine de ilerler.
        assert_eq!(split_text(&format!("a{}", "\u{301}".repeat(9)), 4).concat().chars().count(), 10);
    }
}
