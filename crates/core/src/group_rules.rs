//! Grup günlüğünün saf kuralları (js/space/groups.js): üyelik olaylarının
//! etkisi, kurucu devri, üye listesi birleştirme ve eşitleme pencereleri.

use crate::server_state::{valid_fid, valid_key};
use serde_json::{json, Value};

pub const MAX_MEMBERS: usize = 25;
/// Üyenin göçle geride kalan anahtarlarından en çok kaçı tutulur.
pub const MAX_OLD: usize = 4;
pub const SKEW: f64 = 5.0 * 60.0 * 1000.0;

/// Olaydan sonra grup anahtarı yenilenmeli mi?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotate {
    No,
    /// Biri ayrıldı ya da kurucu devredildi: bu cihaz yeniler.
    Now,
    /// Kurucu (aynı hesabın başka bir cihazı) birini çıkardı: o yenilemediyse.
    Fallback,
}

pub fn clean_name(n: &str) -> String {
    let mut out = String::new();
    let mut run = false;
    for c in n.chars() {
        if matches!(c, '\r' | '\n' | '<' | '>') {
            if !run {
                out.push(' ');
            }
            run = true;
        } else {
            out.push(c);
            run = false;
        }
    }
    out.trim().chars().take(60).collect()
}

fn joined_at(m: &Value) -> f64 {
    m["joinedAt"].as_f64().unwrap_or(0.0)
}

fn is(m: &Value, fid: &str) -> bool {
    m["fid"].as_str() == Some(fid)
}

pub fn member<'a>(rec: &'a Value, fid: &str) -> Option<&'a Value> {
    rec["members"].as_array()?.iter().find(|m| is(m, fid))
}

/// Güncel üye ya da `ts` anında henüz ayrılmamış eski üye.
pub fn member_at<'a>(rec: &'a Value, fid: &str, ts: Option<f64>) -> Option<&'a Value> {
    member(rec, fid).or_else(|| rec["former"].as_array()?.iter().find(|m| is(m, fid) && ts.is_none_or(|ts| ts <= m["removedAt"].as_f64().unwrap_or(0.0) + SKEW)))
}

/// Üyenin güncel ve göçle geride kalmış imza anahtarları.
pub fn keys_of(m: &Value) -> Vec<String> {
    let old = m["old"].as_array().into_iter().flatten().filter_map(|o| o["ik"].as_str());
    m["ik"].as_str().into_iter().chain(old).filter(|k| !k.is_empty()).map(str::to_string).collect()
}

pub fn clean_old(list: &Value) -> Vec<Value> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["ik"].as_str().is_some_and(valid_key) && (o["ek"].is_null() || o["ek"].as_str().is_some_and(valid_key)))
        .take(MAX_OLD)
        .map(|o| if o["ek"].is_null() { json!({ "ik": o["ik"] }) } else { json!({ "ik": o["ik"], "ek": o["ek"] }) })
        .collect()
}

/// Davet / anahtar yükündeki üye kaydı.
pub fn member_from_wire(m: &Value, now: f64) -> Value {
    let joined = m["joinedAt"].as_f64().filter(|v| *v > 0.0).unwrap_or(now);
    let mut out = json!({ "fid": m["fid"], "name": clean_name(m["name"].as_str().unwrap_or("")), "ik": m["ik"], "ek": m["ek"], "joinedAt": joined });
    let old: Vec<Value> = clean_old(&m["old"]).into_iter().filter(|o| o["ik"] != m["ik"]).collect();
    if !old.is_empty() {
        out["old"] = Value::Array(old);
    }
    out
}

pub fn valid_members(list: &Value) -> bool {
    list.as_array().is_some_and(|l| {
        (1..=MAX_MEMBERS).contains(&l.len()) && l.iter().all(|m| m["fid"].as_str().is_some_and(valid_fid) && m["ik"].as_str().is_some_and(valid_key) && m["ek"].as_str().is_some_and(valid_key))
    })
}

fn take_array(rec: &mut Value, k: &str) -> Vec<Value> {
    match rec[k].take() {
        Value::Array(a) => a,
        _ => Vec::new(),
    }
}

/// Doğrulanmış bir olayı kayda uygular. `live`: olay şimdi yayınlandı (kendi
/// olayım ya da canlı konu); değilse eşitlemeyle sonradan geldi.
pub fn apply_event(rec: &mut Value, r: &Value, me: &str, live: bool) -> Rotate {
    let b = &r["body"];
    let ts = r["ts"].as_f64().unwrap_or(0.0);
    let ty = r["type"].as_str().unwrap_or("");
    let fid = b["fid"].as_str().unwrap_or("");
    match ty {
        "rename" => {
            rec["name"] = json!(clean_name(b["name"].as_str().unwrap_or("")));
            Rotate::No
        }
        "member.add" => {
            let mut ms = take_array(rec, "members");
            if let Some(m) = ms.iter_mut().find(|m| is(m, fid)) {
                // Yeniden ekleme: sonradan gelen eski çıkarma kaydı onu düşürmesin.
                if ts > joined_at(m) {
                    m["joinedAt"] = json!(ts);
                }
            } else if ms.len() < MAX_MEMBERS {
                ms.push(json!({ "fid": fid, "name": clean_name(b["name"].as_str().unwrap_or("")), "ik": b["ik"], "ek": b["ek"], "joinedAt": ts }));
                let former: Vec<Value> = take_array(rec, "former").into_iter().filter(|f| !is(f, fid)).collect();
                rec["former"] = Value::Array(former);
            }
            rec["members"] = Value::Array(ms);
            Rotate::No
        }
        "member.remove" | "member.leave" => {
            let found = member(rec, fid).cloned();
            // Son katılımdan önceki bir çıkarma/ayrılma yeniden ekleneni etkilemez.
            if !live && found.as_ref().is_some_and(|m| ts < joined_at(m)) {
                return Rotate::No;
            }
            if let Some(mut m) = found.clone() {
                let left: Vec<Value> = take_array(rec, "members").into_iter().filter(|x| !is(x, fid)).collect();
                rec["members"] = Value::Array(left);
                m["removedAt"] = json!(ts);
                let mut former = take_array(rec, "former");
                former.retain(|f| !is(f, fid));
                former.push(m);
                rec["former"] = Value::Array(former);
            }
            if fid == me {
                rec["removed"] = json!(true);
                Rotate::No
            } else if rec["owner"].as_str() == Some(fid) {
                // Kurucu ayrıldı: en eski üye kurucu olur (herkes aynı sonuca varır).
                rec["owner"] = oldest(rec["members"].as_array().into_iter().flatten()).map_or(Value::Null, |m| m["fid"].clone());
                if rec["owner"].as_str() == Some(me) { Rotate::Now } else { Rotate::No }
            } else if found.is_some() && rec["owner"].as_str() == Some(me) {
                if ty == "member.leave" { Rotate::Now } else { Rotate::Fallback }
            } else {
                Rotate::No
            }
        }
        _ => Rotate::No,
    }
}

/// Eşitlikte listedeki ilk üye (JS sort kararlıdır).
fn oldest<'a>(list: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    list.fold(None, |best: Option<&Value>, m| match best {
        Some(b) if joined_at(b) <= joined_at(m) => Some(b),
        _ => Some(m),
    })
}

/// Bildiğim kurucu ayrılırken çevrimdışıydım: `from`, onun yerine geçmesi
/// gereken üye mi? (Yük kurucuyu artık üye saymıyor ve listede kalanların en
/// eskisi gönderen.)
pub fn rightful_successor(rec: &Value, data: &Value, from: &str) -> bool {
    let owner = rec["owner"].as_str().unwrap_or("");
    let listed = |fid: &str| data["members"].as_array().into_iter().flatten().any(|m| is(m, fid));
    if owner == from || data["owner"].as_str() != Some(from) || listed(owner) {
        return false;
    }
    let Some(mine) = member(rec, from) else { return false };
    rec["members"].as_array().into_iter().flatten().filter(|m| m["fid"].as_str().is_some_and(|f| f != owner && listed(f))).all(|m| joined_at(mine) <= joined_at(m))
}

/// `grp_key` ile gelen üye listesi: bilinen eski anahtarlar korunur, listeden
/// düşenler `former`a geçer (eski mesajlarının imzası doğrulanabilsin).
pub fn replace_members(rec: &mut Value, incoming: &Value, me: &str, at: f64) {
    let prev = take_array(rec, "members");
    let next: Vec<Value> = incoming
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let mut m = member_from_wire(w, at);
            if let Some(p) = prev.iter().find(|p| p["fid"] == m["fid"]) {
                let mut known = vec![json!({ "ik": p["ik"], "ek": p["ek"] })];
                known.extend(p["old"].as_array().cloned().unwrap_or_default());
                known.extend(m["old"].as_array().cloned().unwrap_or_default());
                let mut merged: Vec<Value> = Vec::new();
                for o in known.iter().flat_map(|o| clean_old(&json!([o]))) {
                    if o["ik"] != m["ik"] && !merged.iter().any(|x| x["ik"] == o["ik"]) {
                        merged.push(o);
                    }
                }
                merged.truncate(MAX_OLD);
                if !merged.is_empty() {
                    m["old"] = Value::Array(merged);
                }
            }
            m
        })
        .collect();
    let stays = |f: &Value| next.iter().any(|m| m["fid"] == f["fid"]);
    let mut former = take_array(rec, "former");
    former.retain(|f| !stays(f));
    for mut p in prev.into_iter().filter(|p| !stays(p) && !is(p, me)) {
        p["removedAt"] = json!(at);
        former.retain(|f| f["fid"] != p["fid"]);
        former.push(p);
    }
    rec["former"] = Value::Array(former);
    rec["members"] = Value::Array(next);
}

/// Eksik kaldıkça genişleyen eşitleme penceresi: 6 sa, 24 sa, 7 gün, hepsi.
pub const SYNC_LEVELS: usize = 4;
pub fn sync_since(last: f64, level: usize) -> f64 {
    const HOUR: f64 = 3_600_000.0;
    match level {
        0 => (last - 6.0 * HOUR).max(0.0),
        1 => (last - 24.0 * HOUR).max(0.0),
        2 => (last - 7.0 * 24.0 * HOUR).max(0.0),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> String {
        c.to_string().repeat(90)
    }
    fn m(fid: &str, joined: i64, k: char) -> Value {
        json!({ "fid": fid, "name": fid, "ik": key(k), "ek": key(k), "joinedAt": joined })
    }
    fn rec() -> Value {
        json!({ "gid": "g", "owner": "own", "members": [m("own", 1, 'a'), m("bob", 20, 'b'), m("eve", 10, 'c')], "former": [] })
    }
    fn ev(ty: &str, author: &str, fid: &str, ts: i64) -> Value {
        json!({ "type": ty, "author": author, "ts": ts, "body": { "fid": fid, "name": fid, "ik": key('z'), "ek": key('z') } })
    }

    #[test]
    fn owner_leaving_hands_over_to_the_oldest() {
        let mut r = rec();
        assert_eq!(apply_event(&mut r, &ev("member.leave", "own", "own", 100), "eve", true), Rotate::Now);
        assert_eq!(r["owner"], "eve");
        assert_eq!(r["former"][0]["fid"], "own");
        let mut r = rec();
        assert_eq!(apply_event(&mut r, &ev("member.leave", "own", "own", 100), "bob", true), Rotate::No);
        assert_eq!(r["owner"], "eve");
    }

    #[test]
    fn re_added_member_survives_an_old_removal() {
        let mut r = rec();
        apply_event(&mut r, &ev("member.remove", "own", "bob", 100), "bob", true);
        assert_eq!(r["removed"], true);
        // Yeni davetle gelen kayıt: katılım 200; eski çıkarma eşitlemeyle gelir.
        let mut r = json!({ "owner": "own", "members": [m("own", 1, 'a'), m("bob", 200, 'b')], "former": [] });
        assert_eq!(apply_event(&mut r, &ev("member.remove", "own", "bob", 100), "bob", false), Rotate::No);
        assert!(r["removed"].is_null());
        assert_eq!(r["members"].as_array().unwrap().len(), 2);
        // Çıkarmayı görmemiş üçüncü kişi: önce yeniden ekleme, sonra eski çıkarma.
        let mut r = rec();
        apply_event(&mut r, &ev("member.add", "own", "bob", 200), "eve", true);
        apply_event(&mut r, &ev("member.remove", "own", "bob", 100), "eve", false);
        assert!(member(&r, "bob").is_some());
        // Canlı gelen çıkarma saat farkına bakmadan uygulanır.
        apply_event(&mut r, &ev("member.remove", "own", "bob", 150), "eve", true);
        assert!(member(&r, "bob").is_none());
    }

    #[test]
    fn owner_device_rotates_after_leave_and_waits_after_remove() {
        let mut r = rec();
        assert_eq!(apply_event(&mut r, &ev("member.leave", "bob", "bob", 100), "own", true), Rotate::Now);
        let mut r = rec();
        assert_eq!(apply_event(&mut r, &ev("member.remove", "own", "bob", 100), "own", true), Rotate::Fallback);
        // Zaten listede olmayan birinin eski kaydı yeni bir dönem başlatmaz.
        assert_eq!(apply_event(&mut r, &ev("member.leave", "bob", "bob", 120), "own", false), Rotate::No);
    }

    #[test]
    fn successor_is_accepted_only_when_rightful() {
        let r = rec();
        let ok = json!({ "owner": "eve", "members": [m("eve", 10, 'c'), m("bob", 20, 'b')] });
        assert!(rightful_successor(&r, &ok, "eve"));
        // Daha yeni üye, kurucu listede duruyor, başka sahip: hepsi ret.
        let newer = json!({ "owner": "bob", "members": [m("eve", 10, 'c'), m("bob", 20, 'b')] });
        assert!(!rightful_successor(&r, &newer, "bob"));
        let still = json!({ "owner": "eve", "members": [m("own", 1, 'a'), m("eve", 10, 'c')] });
        assert!(!rightful_successor(&r, &still, "eve"));
        assert!(!rightful_successor(&r, &ok, "bob"));
        // Aradaki kurucu da ayrıldıysa sıradaki üye geçerli.
        let chain = json!({ "owner": "bob", "members": [m("bob", 20, 'b')] });
        assert!(rightful_successor(&r, &chain, "bob"));
        assert!(!rightful_successor(&r, &json!({ "owner": "new", "members": [m("new", 5, 'd')] }), "new"));
    }

    #[test]
    fn dropped_people_move_to_former_and_old_keys_stay() {
        let mut r = rec();
        r["members"][2]["old"] = json!([{ "ik": key('d') }]);
        let list = json!([m("own", 1, 'a'), m("eve", 10, 'e')]);
        replace_members(&mut r, &list, "own", 500.0);
        assert_eq!(r["former"][0]["fid"], "bob");
        assert_eq!(r["former"][0]["removedAt"], 500.0);
        assert_eq!(keys_of(member(&r, "eve").unwrap()), vec![key('e'), key('c'), key('d')]);
        assert!(member_at(&r, "bob", Some(400.0)).is_some());
        assert!(member_at(&r, "bob", Some(500.0 + SKEW + 1.0)).is_none());
        // Yeniden eklenen kişi `former`dan çıkar.
        let back = json!([m("own", 1, 'a'), m("eve", 10, 'e'), m("bob", 600, 'b')]);
        replace_members(&mut r, &back, "own", 700.0);
        assert!(r["former"].as_array().unwrap().is_empty());
    }

    #[test]
    fn sync_window_widens() {
        let last = 1.8e12;
        assert_eq!(last - sync_since(last, 0), 21_600_000.0);
        assert_eq!(last - sync_since(last, 2), 604_800_000.0);
        assert_eq!(sync_since(last, SYNC_LEVELS - 1), 0.0);
    }
}
