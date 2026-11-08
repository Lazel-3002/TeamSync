//! Reliable DM delivery (outbox + acks for v2 clients) and reactions
//! (port of js/dm-extras.js).

use crate::mqtt::PubOpts;
use crate::shell::ui::esc;
use crate::{dom, state, storage};
use serde_json::{json, Map, Value};
use std::cell::RefCell;

const MAX_TRIES: u64 = 20;

thread_local! {
    static OUTBOX: RefCell<Map<String, Value>> = RefCell::new(Map::new());
    static LOADED_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn key(me: &str) -> String {
    format!("teamsync_dm_outbox_{me}")
}

fn ensure_loaded() {
    let me = state::friend_id();
    if me.is_empty() || LOADED_FOR.with(|l| l.borrow().as_deref() == Some(me.as_str())) {
        return;
    }
    LOADED_FOR.with(|l| *l.borrow_mut() = Some(me.clone()));
    let m = match storage::get_value(&key(&me)) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    OUTBOX.with(|o| *o.borrow_mut() = m);
}

fn persist() {
    let me = state::friend_id();
    if !me.is_empty() {
        OUTBOX.with(|o| storage::set_json(&key(&me), &*o.borrow()));
    }
}

fn publish(fid: &str, payload: &Value, qos1: bool) -> bool {
    match state::global_mqtt().filter(|c| c.connected()) {
        Some(c) if !fid.is_empty() => {
            c.publish(&format!("teamsync/user/{fid}/events"), &payload.to_string(), if qos1 { PubOpts::QOS1 } else { PubOpts::default() });
            true
        }
        _ => false,
    }
}

fn supports_ack(fid: &str) -> bool {
    crate::shell::status::presence_version(fid) >= 2
}

/// Runs `f` on the stored message `mid` (or a merged duplicate of it).
fn with_message<R>(fid: &str, mid: &str, f: impl FnOnce(&mut Value) -> R) -> Option<R> {
    state::with_mut(|s| {
        let list = s.dms.get_mut(fid)?.as_array_mut()?;
        let m = list.iter_mut().find(|m| m["id"].as_str() == Some(mid) || m["mergedIds"].as_array().is_some_and(|ids| ids.iter().any(|i| i.as_str() == Some(mid))))?;
        Some(f(m))
    })
}

fn rerender(fid: &str) {
    crate::dm::save_dms();
    if state::with(|s| s.active_dm.as_deref() == Some(fid)) {
        crate::dm::render_dms();
    }
}

/// Queues a sent DM until the friend acknowledges it (only v2 clients ack).
pub fn track(fid: &str, payload: &Value) -> bool {
    ensure_loaded();
    let Some(mid) = payload["mid"].as_str() else { return false };
    if !supports_ack(fid) {
        return false;
    }
    OUTBOX.with(|o| {
        let mut o = o.borrow_mut();
        let list = o.entry(fid.to_string()).or_insert_with(|| json!([]));
        if let Some(a) = list.as_array_mut() {
            a.push(json!({ "mid": mid, "payload": payload, "at": dom::now(), "tries": 1 }));
            if a.len() > 200 {
                let cut = a.len() - 200;
                a.drain(..cut);
            }
        }
    });
    persist();
    true
}

pub fn send_ack(to: &str, mid: &str) {
    if !mid.is_empty() {
        publish(to, &json!({ "type": "dm_ack", "fromId": state::friend_id(), "mid": mid }), false);
    }
}

pub fn on_ack(data: &Value) {
    ensure_loaded();
    let (Some(fid), Some(mid)) = (data["fromId"].as_str(), data["mid"].as_str()) else { return };
    let changed = OUTBOX.with(|o| {
        let mut o = o.borrow_mut();
        let Some(list) = o.get_mut(fid).and_then(|l| l.as_array_mut()) else { return false };
        let before = list.len();
        list.retain(|i| i["mid"].as_str() != Some(mid));
        let ch = list.len() != before;
        if list.is_empty() {
            o.remove(fid);
        }
        ch
    });
    if changed {
        persist();
    }
    let cleared = with_message(fid, mid, |m| m.as_object_mut().and_then(|o| o.remove("pending")).is_some()).unwrap_or(false);
    if cleared {
        rerender(fid);
    }
}

pub fn resend(fid: &str) {
    ensure_loaded();
    if state::global_mqtt().filter(|c| c.connected()).is_none() {
        return;
    }
    let payloads: Vec<Value> = OUTBOX.with(|o| {
        let mut o = o.borrow_mut();
        let Some(list) = o.get_mut(fid).and_then(|l| l.as_array_mut()) else { return Vec::new() };
        let mut out = Vec::new();
        for item in list.iter_mut() {
            let tries = item["tries"].as_u64().unwrap_or(0);
            if tries >= MAX_TRIES {
                continue;
            }
            item["tries"] = json!(tries + 1);
            out.push(item["payload"].clone());
        }
        list.retain(|i| i["tries"].as_u64().unwrap_or(0) < MAX_TRIES);
        out
    });
    persist();
    for (i, p) in payloads.into_iter().enumerate() {
        let fid = fid.to_string();
        dom::set_timeout(120 * i as i32, move || {
            publish(&fid, &p, false);
        });
    }
}

pub fn on_friend_online(fid: &str) {
    let fid = fid.to_string();
    dom::set_timeout(1500, move || resend(&fid));
}

pub fn is_pending(fid: &str, mid: &str) -> bool {
    ensure_loaded();
    OUTBOX.with(|o| o.borrow().get(fid).and_then(|l| l.as_array()).is_some_and(|l| l.iter().any(|i| i["mid"].as_str() == Some(mid))))
}

fn valid_emoji(e: &str) -> bool {
    let n = e.encode_utf16().count();
    n > 0 && n <= 16 && !e.chars().any(|c| matches!(c, '<' | '>' | '"' | '\'' | '&') || c.is_whitespace())
}

fn apply_reaction(m: &mut Value, who: &str, emoji: &str, remove: bool) {
    if !m["reactions"].is_object() {
        m["reactions"] = json!({});
    }
    let r = m["reactions"].as_object_mut().unwrap();
    let mut list: Vec<String> = r.get(emoji).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    list.retain(|w| w != who);
    if !remove {
        list.push(who.to_string());
    }
    if list.is_empty() {
        r.remove(emoji);
    } else {
        r.insert(emoji.to_string(), json!(list));
    }
    if r.is_empty() {
        m.as_object_mut().map(|o| o.remove("reactions"));
    }
}

pub fn toggle(fid: &str, mid: &str, emoji: &str) {
    if !valid_emoji(emoji) {
        return;
    }
    let op = with_message(fid, mid, |m| {
        let has = m["reactions"][emoji].as_array().is_some_and(|a| a.iter().any(|w| w == "me"));
        apply_reaction(m, "me", emoji, has);
        if has { "remove" } else { "add" }
    });
    let Some(op) = op else { return };
    rerender(fid);
    publish(fid, &json!({ "type": "dm_react", "fromId": state::friend_id(), "mid": mid, "e": emoji, "op": op }), true);
}

pub fn on_react(data: &Value) {
    let Some(fid) = data["fromId"].as_str() else { return };
    if !state::with(|s| s.friends.get(fid).is_some_and(|f| !f.is_muted)) {
        return;
    }
    let (Some(mid), Some(e)) = (data["mid"].as_str(), data["e"].as_str()) else { return };
    if !valid_emoji(e) {
        return;
    }
    if with_message(fid, mid, |m| apply_reaction(m, "them", e, data["op"] == "remove")).is_some() {
        rerender(fid);
    }
}

pub fn reactions_html(m: &Value) -> String {
    let (Some(r), Some(id)) = (m["reactions"].as_object(), m["id"].as_str()) else { return String::new() };
    let chips: String = r
        .iter()
        .map(|(e, who)| {
            let who = who.as_array().cloned().unwrap_or_default();
            let mine = who.iter().any(|w| w == "me");
            format!(
                r#"<button type="button" class="rx {}" data-rx="{}" data-mid="{}"><span class="rx-e">{}</span><span class="rx-n">{}</span></button>"#,
                if mine { "rx-mine" } else { "" },
                esc(e),
                esc(id),
                esc(e),
                who.len()
            )
        })
        .collect();
    if chips.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="rx-row">{chips}</div>"#)
    }
}

pub fn init() {
    dom::set_interval(30_000, || {
        ensure_loaded();
        let now = dom::now();
        let due: Vec<String> = OUTBOX.with(|o| {
            o.borrow()
                .iter()
                .filter(|(fid, l)| state::with(|s| s.friends.get(*fid).is_some_and(|f| f.online)) && l.as_array().is_some_and(|a| a.iter().any(|i| now - i["at"].as_f64().unwrap_or(0.0) > 20_000.0)))
                .map(|(k, _)| k.clone())
                .collect()
        });
        for fid in due {
            resend(&fid);
        }
    });
    let Some(host) = dom::by_id("dm-messages") else { return };
    dom::on_el(&host, "click", |e| {
        let Some(fid) = state::with(|s| s.active_dm.clone()) else { return };
        if let Some(chip) = dom::closest(&e, "[data-rx]") {
            toggle(&fid, &dom::data(&chip, "mid").unwrap_or_default(), &dom::data(&chip, "rx").unwrap_or_default());
            return;
        }
        if let Some(add) = dom::closest(&e, "[data-react-open]") {
            let mid = dom::data(&add, "reactOpen").unwrap_or_default();
            crate::shell::emoji::open_picker(crate::shell::ui::Anchor::El(add.into()), "left", move |emoji| toggle(&fid, &mid, &emoji));
        }
    });
}
