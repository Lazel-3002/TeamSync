//! Merge rules for the 1.x (Electron) -> 2.x (WebView2) data import.
//!
//! What the new profile already holds wins. Only lists and maps that grow over
//! time (messages, call log, friends lists, …) are united, so that a failed
//! import that is repeated after the app was used does not lose old history.

use serde_json::{Map, Value};
use std::collections::HashSet;

/// Microphone and speaker ids are salted per profile: the old ones mean
/// nothing in the new profile, the app falls back to the default device.
pub fn skip_key(key: &str) -> bool {
    matches!(key, "teamsync_mic_device_id" | "teamsync_speaker_id")
}

fn field<'a>(v: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().map(|n| &v[*n]).find(|x| x.is_string() || x.is_number())
}

/// Identity of a list entry: its id field, or the whole value.
fn ident(v: &Value, ids: &[&str]) -> String {
    field(v, ids).unwrap_or(v).to_string()
}

/// `old` entries missing in `new`, followed by `new`.
fn unite(old: &[Value], new: &[Value], ids: &[&str]) -> Vec<Value> {
    let known: HashSet<String> = new.iter().map(|v| ident(v, ids)).collect();
    let mut seen = HashSet::new();
    let mut out: Vec<Value> = old.iter().filter(|v| !known.contains(&ident(v, ids)) && seen.insert(ident(v, ids))).cloned().collect();
    out.extend(new.iter().cloned());
    out
}

fn num(v: &Value, name: &str) -> f64 {
    v[name].as_f64().unwrap_or(0.0)
}

fn last(mut list: Vec<Value>, max: usize) -> Vec<Value> {
    if list.len() > max {
        list.drain(..list.len() - max);
    }
    list
}

/// Missing keys are added; for equal keys `both` decides.
fn unite_maps(old: &Map<String, Value>, new: &Map<String, Value>, both: impl Fn(&Value, &Value) -> Value) -> Map<String, Value> {
    let mut out = new.clone();
    for (k, o) in old {
        match new.get(k) {
            Some(n) => out[k] = both(o, n),
            None => {
                out.insert(k.clone(), o.clone());
            }
        }
    }
    out
}

fn lists(o: &Value, n: &Value, merge: impl Fn(&[Value], &[Value]) -> Vec<Value>) -> Value {
    match (o.as_array(), n.as_array()) {
        (Some(o), Some(n)) => Value::Array(merge(o, n)),
        _ => n.clone(),
    }
}

fn by_time(mut list: Vec<Value>, name: &str) -> Vec<Value> {
    list.sort_by(|a, b| num(a, name).total_cmp(&num(b, name)));
    list
}

/// The value to store when the key exists in both profiles; `None` = leave the
/// new profile's value alone.
pub fn merge_value(key: &str, old: &str, new: &str) -> Option<String> {
    let has = |p: &str| key.starts_with(p);
    if old == new {
        return None;
    }
    let (o, n): (Value, Value) = (serde_json::from_str(old).ok()?, serde_json::from_str(new).ok()?);
    let keep = |_: &Value, n: &Value| n.clone();
    let merged = match (&o, &n) {
        (Value::Object(o), Value::Object(n)) => Value::Object(if has("teamsync_dms") {
            // {friend: [message]}: at most 1000 per friend, like saveDMs().
            unite_maps(o, n, |o, n| lists(o, n, |o, n| last(by_time(unite(o, n, &["id", "mid"]), "timestamp"), 1000)))
        } else if has("teamsync_dm_outbox_") {
            unite_maps(o, n, |o, n| lists(o, n, |o, n| unite(o, n, &["mid"])))
        } else if ["teamsync_nicknames", "teamsync_user_volumes", "teamsync_screen_audio_volumes", "teamsync_profile_cache", "teamsync_shortcut_bindings"].contains(&key)
            || ["teamsync_peer_keys_", "teamsync_dm_hidden_", "teamsync_rejected_requests_", "teamsync_chat_pins_", "teamsync_e2e_seen_", "teamsync_last_seen_"].iter().any(|p| has(p))
        {
            unite_maps(o, n, keep)
        } else {
            return None;
        }),
        (Value::Array(o), Value::Array(n)) => Value::Array(if has("teamsync_call_log_") {
            let mut list = unite(o, n, &["id"]);
            list.sort_by(|a, b| num(b, "start").total_cmp(&num(a, "start")));
            list.truncate(200);
            list
        } else if ["teamsync_removed_friends_", "teamsync_blocked_", "teamsync_outgoing_requests_"].iter().any(|p| has(p)) {
            unite(o, n, &["fid"])
        } else if key == "teamsync_device_accounts" {
            unite(o, n, &["slot"])
        } else if has("teamsync_bans_") || has("teamsync_chat_pins_") || has("teamsync_saved_palettes") || has("teamsync_favorite_palettes") {
            unite(o, n, &["id"])
        } else {
            return None;
        }),
        _ => return None,
    };
    if merged == n {
        return None;
    }
    serde_json::to_string(&merged).ok()
}

/// Same rule as saveDMs() when the storage is full: texts stay, the contents of
/// images and files are dropped.
pub fn without_media(dms: &str) -> Option<String> {
    let mut v: Value = serde_json::from_str(dms).ok()?;
    for list in v.as_object_mut()?.values_mut() {
        for m in list.as_array_mut().into_iter().flatten() {
            if m["type"].as_str() != Some("text") && m["content"].as_str().is_some_and(|c| !c.is_empty()) {
                m["content"] = "".into();
                m["expired"] = true.into();
            }
        }
    }
    serde_json::to_string(&v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn merge(key: &str, o: Value, n: Value) -> Option<Value> {
        merge_value(key, &o.to_string(), &n.to_string()).map(|t| serde_json::from_str(&t).unwrap())
    }

    #[test]
    fn messages_are_united() {
        let old = json!({ "a": [{ "id": "1", "timestamp": 1, "content": "x" }, { "id": "2", "timestamp": 2 }], "b": [{ "id": "9", "timestamp": 5 }] });
        let new = json!({ "a": [{ "id": "2", "timestamp": 2, "content": "newer" }, { "id": "3", "timestamp": 3 }], "c": [] });
        let m = merge("teamsync_dms_me", old.clone(), new.clone()).unwrap();
        assert_eq!(m["a"], json!([{ "id": "1", "timestamp": 1, "content": "x" }, { "id": "2", "timestamp": 2, "content": "newer" }, { "id": "3", "timestamp": 3 }]));
        assert_eq!(m["b"], old["b"]);
        assert_eq!(m["c"], json!([]));
        assert_eq!(merge("teamsync_dms_me", old, m.clone()), None, "a repeated import changes nothing");
        let many: Vec<Value> = (0..1500).map(|i| json!({ "id": i, "timestamp": i })).collect();
        let m = merge("teamsync_dms_me", json!({ "a": many[..1000] }), json!({ "a": many[900..] })).unwrap();
        assert_eq!((m["a"].as_array().unwrap().len(), &m["a"][0]["id"]), (1000, &json!(500)));
    }

    #[test]
    fn lists_and_maps() {
        assert_eq!(merge("teamsync_call_log_x", json!([{ "id": "a", "start": 1 }]), json!([{ "id": "b", "start": 2 }])), Some(json!([{ "id": "b", "start": 2 }, { "id": "a", "start": 1 }])));
        assert_eq!(
            merge("teamsync_blocked_x", json!([{ "fid": "a" }, { "fid": "b", "name": "old" }]), json!([{ "fid": "b", "name": "new" }])),
            Some(json!([{ "fid": "a" }, { "fid": "b", "name": "new" }]))
        );
        assert_eq!(merge("teamsync_nicknames", json!({ "a": "1", "b": "2" }), json!({ "a": "3" })), Some(json!({ "a": "3", "b": "2" })));
        assert_eq!(merge("teamsync_device_accounts", json!([{ "slot": 0 }, { "slot": 1000 }]), json!([{ "slot": 0, "n": 1 }])), Some(json!([{ "slot": 1000 }, { "slot": 0, "n": 1 }])));
    }

    #[test]
    fn everything_else_stays() {
        assert_eq!(merge("teamsync_profile", json!({ "a": 1 }), json!({ "b": 1 })), None);
        assert_eq!(merge_value("teamsync_theme", "navy", "black"), None);
        assert_eq!(merge_value("teamsync_dms_x", "{broken", "{}"), None);
        assert_eq!(merge("teamsync_dms_x", json!([]), json!({})), None);
        assert!(skip_key("teamsync_mic_device_id") && !skip_key("teamsync_mic_volume"));
    }

    #[test]
    fn media_can_be_dropped() {
        let t = without_media(r#"{"a":[{"type":"text","content":"hi"},{"type":"image","content":"data:"},{"type":"file","content":""}]}"#).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&t).unwrap(),
            json!({ "a": [{ "type": "text", "content": "hi" }, { "type": "image", "content": "", "expired": true }, { "type": "file", "content": "" }] })
        );
    }
}
