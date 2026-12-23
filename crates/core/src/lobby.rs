//! Etkinlik lobileri: gelen listeyi birleştirme ve kurucu devri kuralları.

use serde_json::Value;
use std::collections::HashSet;

/// Vampir Köylü botlarının kimlik öneki.
pub const BOT_PREFIX: &str = "vvbot-";

fn id(l: &Value) -> &str {
    l["id"].as_str().unwrap_or("")
}

fn host(l: &Value) -> &str {
    l["hostId"].as_str().unwrap_or("")
}

/// Kurucu ayrılınca lobiyi devralacak oyuncu (kimlik, ad). UNO devredilmez
/// (oyun kurucunun bilgisayarında yaşar); bot kurucu olamaz.
pub fn next_host(lobby: &Value, leaving: &str) -> Option<(String, String)> {
    if lobby["activity"] == "uno" {
        return None;
    }
    lobby["players"].as_array()?.iter().find_map(|p| {
        let pid = p["id"].as_str().filter(|i| !i.is_empty() && *i != leaving && !i.starts_with(BOT_PREFIX))?;
        Some((pid.to_string(), p["name"].as_str().unwrap_or("").to_string()))
    })
}

pub struct Merged {
    pub list: Vec<Value>,
    /// Artık olmayan lobiler: bir başkasının eski listesi geri getirmesin.
    pub dropped: Vec<String>,
}

/// Liste bütünüyle değiştirilmez: aynı anda açılan iki lobiden biri
/// kayboluyordu. Bir lobi hakkında yalnızca kurucusu konuşabilir; başkasının
/// listesi en fazla hiç bilmediğimiz bir lobiyi tanıtır.
pub fn merge(current: &[Value], incoming: &[Value], sender: &str, me: &str, active: Option<&str>, closed: &HashSet<String>) -> Merged {
    let mut out = Merged { list: Vec::new(), dropped: Vec::new() };
    // Kuruculuk bize ancak içinde olduğumuz (UNO dışı) lobide geçebilir.
    let mine_ok = |l: &Value| active == Some(id(l)) && l["activity"] != "uno";
    for cur in current {
        if host(cur) == me {
            out.list.push(cur.clone());
            continue;
        }
        match incoming.iter().find(|l| id(l) == id(cur)) {
            Some(l) if sender == host(cur) || sender == host(l) => {
                if host(l) == me && !mine_ok(l) {
                    out.dropped.push(id(cur).to_string());
                } else {
                    out.list.push(l.clone());
                }
            }
            None if sender == host(cur) => out.dropped.push(id(cur).to_string()),
            _ => out.list.push(cur.clone()),
        }
    }
    for l in incoming {
        if out.list.iter().any(|c| id(c) == id(l)) || current.iter().any(|c| id(c) == id(l)) {
            continue;
        }
        let ok = if host(l) == me { mine_ok(l) } else { sender == host(l) || !closed.contains(id(l)) };
        if ok {
            out.list.push(l.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lob(id: &str, act: &str, host: &str, players: &[&str]) -> Value {
        json!({ "id": id, "activity": act, "hostId": host, "players": players.iter().map(|p| json!({ "id": p, "name": p.to_uppercase() })).collect::<Vec<_>>() })
    }
    fn ids(m: &Merged) -> Vec<&str> {
        m.list.iter().map(id).collect()
    }

    #[test]
    fn two_lobbies_opened_at_once_both_survive() {
        let none = HashSet::new();
        let (a, b) = (lob("A", "wt", "a", &["a"]), lob("B", "poll", "b", &["b"]));
        // c önce a'nın, sonra b'nin (A'yı henüz bilmeyen) listesini alır.
        let m = merge(&[], &[a], "a", "c", None, &none);
        let m = merge(&m.list, &[b], "b", "c", None, &none);
        assert_eq!(ids(&m), ["A", "B"]);
        assert!(m.dropped.is_empty());
    }

    #[test]
    fn only_the_host_closes_or_changes_a_lobby() {
        let none = HashSet::new();
        let cur = [lob("A", "wt", "a", &["a", "b"])];
        assert_eq!(ids(&merge(&cur, &[], "b", "c", None, &none)), ["A"]);
        let m = merge(&cur, &[], "a", "c", None, &none);
        assert!(m.list.is_empty());
        assert_eq!(m.dropped, ["A"]);
        // Eski bir kopya kapanmış lobiyi geri getiremez, kurucusu getirebilir.
        let closed: HashSet<String> = m.dropped.into_iter().collect();
        assert!(merge(&[], &cur, "b", "c", None, &closed).list.is_empty());
        assert_eq!(ids(&merge(&[], &cur, "a", "c", None, &closed)), ["A"]);
        // Üyenin eski üye listesi kurucununkini ezmez.
        let stale = [lob("A", "wt", "a", &["a"])];
        assert_eq!(merge(&cur, &stale, "b", "c", None, &none).list, cur);
        assert_eq!(merge(&cur, &stale, "a", "c", None, &none).list, stale);
    }

    #[test]
    fn handover() {
        let none = HashSet::new();
        let cur = [lob("A", "wt", "a", &["a", "b", "c"])];
        let new = [lob("A", "wt", "b", &["b", "c"])];
        for sender in ["a", "b"] {
            assert_eq!(merge(&cur, &new, sender, "c", None, &none).list, new);
        }
        // Başka bir üyenin geç kalan listesi yeni kurucuyu geri almaz.
        assert_eq!(merge(&new, &cur, "c", "d", None, &none).list, new);
        // Bana devir: yalnızca içindeysem ve UNO değilse.
        let mine = [lob("A", "wt", "c", &["c"])];
        assert_eq!(merge(&cur, &mine, "a", "c", Some("A"), &none).list, mine);
        assert_eq!(merge(&cur, &mine, "a", "c", None, &none).dropped, ["A"]);
        // Kendi kurduğum lobi başkasının listesiyle değişmez.
        assert_eq!(merge(&mine, &[], "a", "c", Some("A"), &none).list, mine);
    }

    #[test]
    fn next_host_rules() {
        assert_eq!(next_host(&lob("A", "vampire", "a", &["a", "vvbot-1", "b"]), "a"), Some(("b".into(), "B".into())));
        assert_eq!(next_host(&lob("A", "vampire", "a", &["a", "vvbot-1"]), "a"), None);
        assert_eq!(next_host(&lob("A", "uno", "a", &["a", "b"]), "a"), None);
        assert_eq!(next_host(&json!({}), "a"), None);
    }
}
