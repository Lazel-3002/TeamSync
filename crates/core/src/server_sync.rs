//! Sunucu eşitlemesinin arayüzden bağımsız parçaları.

use serde_json::Value;
use std::collections::VecDeque;

/// Bir kutuya konacak olayların toplam boyutu. Kutu iki kez şifrelenip base64
/// olur (~1,78 kat); aracıya 62.000 karakterden uzunu gönderilmez.
pub const CHUNK_BYTES: usize = 30_000;

/// Olayları boyuta göre böler; sınırı tek başına aşan olay ayrı parça olur.
pub fn chunk_events(events: Vec<Value>, max: usize) -> VecDeque<Vec<Value>> {
    let mut out: VecDeque<Vec<Value>> = VecDeque::new();
    let mut size = 0;
    for e in events {
        let len = e.to_string().len();
        match out.back_mut() {
            Some(last) if size + len <= max => {
                last.push(e);
                size += len;
            }
            _ => {
                out.push_back(vec![e]);
                size = len;
            }
        }
    }
    out
}

/// Denetim olayının zamanı: saatim biraz geriyse olay, dayandığı olaydan
/// (ör. davetten) önceye düşüp "yetki yok" ile reddedilmesin.
pub fn control_ts(now: f64, last: f64, skew: f64) -> i64 {
    if last >= now && last - now < skew {
        last as i64 + 1
    } else {
        now as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chunks_keep_every_event_in_order() {
        let ev = |i: usize, n: usize| json!({ "i": i, "t": "x".repeat(n) });
        let evs = vec![ev(0, 400), ev(1, 400), ev(2, 5000), ev(3, 10), ev(4, 10)];
        let parts = chunk_events(evs.clone(), 1000);
        assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1, 2]);
        assert_eq!(parts.into_iter().flatten().collect::<Vec<_>>(), evs);
        assert!(chunk_events(vec![], 10).is_empty());
    }

    #[test]
    fn a_full_chunk_fits_in_one_publish() {
        let b64 = |n: usize| n.div_ceil(3) * 4;
        assert!(b64(b64(CHUNK_BYTES + 400) + 400) + 200 < 62_000);
    }

    #[test]
    fn control_time_follows_the_log() {
        assert_eq!(control_ts(1000.0, 500.0, 300.0), 1000);
        assert_eq!(control_ts(1000.0, 1000.0, 300.0), 1001);
        assert_eq!(control_ts(1000.0, 1200.0, 300.0), 1201);
        assert_eq!(control_ts(1000.0, 9000.0, 300.0), 1000);
    }
}
