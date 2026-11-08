//! End-to-end encrypted group chats over MQTT (port of js/space/groups.js).
//!
//! Each group has a random AES key (epoch-versioned). Topics are derived
//! with HMAC so the broker learns nothing: `teamsync/s/<T>/{ev,eph,to/<x>}`.
//! History is a signed append-only event log kept in IndexedDB and synced
//! peer-to-peer (heartbeats compare counts; `sreq`/`sres` fill gaps).

use crate::i18n::{t, tv};
use crate::mqtt::{self, Client, PubOpts};
use crate::space::{crypto, store};
use crate::{dom, js, state, toast, util};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::JsValue;

pub const MAX_MEMBERS: usize = 25;
const HB_EVERY: i32 = 20_000;
const BEACON_EVERY: i32 = 5_000;
const CALL_STALE: f64 = 13_000.0;
const MAX_TEXT: usize = 4000;
const BATCH: usize = 30;
const SKEW: f64 = 5.0 * 60.0 * 1000.0;

#[derive(Clone, Debug)]
pub struct Call {
    pub call_id: String,
    pub started_at: f64,
    pub started_by: String,
    pub participants: HashMap<String, f64>,
}

struct Rt {
    rec: Value,
    key: JsValue,
    topic: String,
    to_mine: String,
    last_ts: f64,
    count: u32,
    online: HashMap<String, f64>,
    call: Option<Call>,
    my_call: Option<Call>,
    seen_calls: HashSet<String>,
    syncing: f64,
    removed_handled: bool,
}

type RtRef = Rc<RefCell<Rt>>;

thread_local! {
    static GROUPS: RefCell<HashMap<String, RtRef>> = RefCell::new(HashMap::new());
    static BY_TOPIC: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static STARTED: Cell<bool> = const { Cell::new(false) };
    static STARTING: Cell<bool> = const { Cell::new(false) };
    static TIMERS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

fn me() -> String {
    state::friend_id()
}

fn client() -> Option<Rc<Client>> {
    state::global_mqtt().filter(|c| c.connected())
}

fn valid_fid(f: &str) -> bool {
    (3..=128).contains(&f.len()) && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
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

fn emit(name: &str, detail: Value) {
    dom::dispatch_custom(dom::document().as_ref(), name, &js::to_js(&detail));
}

fn get(gid: &str) -> Option<RtRef> {
    GROUPS.with(|g| g.borrow().get(gid).cloned())
}

pub fn exists(gid: &str) -> bool {
    get(gid).is_some()
}

fn members(rec: &Value) -> Vec<Value> {
    rec["members"].as_array().cloned().unwrap_or_default()
}

fn member_of(rec: &Value, fid: &str, ts: Option<f64>) -> Option<Value> {
    if let Some(m) = members(rec).into_iter().find(|m| m["fid"] == fid) {
        return Some(m);
    }
    rec["former"].as_array()?.iter().find(|x| x["fid"] == fid && ts.is_none_or(|ts| ts <= x["removedAt"].as_f64().unwrap_or(0.0) + SKEW)).cloned()
}

fn display_name_rec(rec: &Value, fid: &str) -> String {
    if fid == me() {
        let n = state::my_name();
        return if n.is_empty() { fid.into() } else { n };
    }
    state::with(|s| s.friends.get(fid).map(|f| f.name.clone()))
        .filter(|n| !n.is_empty())
        .or_else(|| member_of(rec, fid, None).and_then(|m| m["name"].as_str().map(str::to_string)).filter(|n| !n.is_empty()))
        .unwrap_or_else(|| fid.into())
}

fn title_rec(rec: &Value) -> String {
    if let Some(n) = rec["name"].as_str().filter(|n| !n.is_empty()) {
        return n.into();
    }
    let me = me();
    let others: Vec<String> = members(rec).iter().filter(|m| m["fid"] != me.as_str()).map(|m| display_name_rec(rec, m["fid"].as_str().unwrap_or(""))).collect();
    if others.is_empty() {
        t("groups.untitled")
    } else {
        others.join(", ")
    }
}

pub fn group_title(gid: &str) -> String {
    get(gid).map(|r| title_rec(&r.borrow().rec)).unwrap_or_default()
}

pub fn display_name(gid: &str, fid: &str) -> String {
    get(gid).map(|r| display_name_rec(&r.borrow().rec, fid)).unwrap_or_else(|| fid.into())
}

async fn activate(rec: Value) -> Result<RtRef, JsValue> {
    let gid = rec["gid"].as_str().unwrap_or("").to_string();
    let old = get(&gid);
    if let Some(o) = &old {
        unsubscribe(&o.borrow());
    }
    let k = rec["key"].as_str().unwrap_or("").to_string();
    let epoch = rec["epoch"].as_i64().unwrap_or(1);
    let key = crypto::aes_key(&k).await?;
    let topic = crypto::hmac_hex(&k, &format!("topic:v1|{gid}|{epoch}"))[..24].to_string();
    let to_mine = crypto::hmac_hex(&k, &format!("to|{}", me()))[..16].to_string();
    let rt = match &old {
        Some(o) => {
            let o = o.borrow();
            Rt {
                rec,
                key,
                topic: topic.clone(),
                to_mine,
                last_ts: o.last_ts,
                count: o.count,
                online: o.online.clone(),
                call: o.call.clone(),
                my_call: o.my_call.clone(),
                seen_calls: o.seen_calls.clone(),
                syncing: 0.0,
                removed_handled: false,
            }
        }
        None => Rt {
            rec,
            key,
            topic: topic.clone(),
            to_mine,
            last_ts: 0.0,
            count: 0,
            online: HashMap::new(),
            call: None,
            my_call: None,
            seen_calls: HashSet::new(),
            syncing: 0.0,
            removed_handled: false,
        },
    };
    if let Some(o) = &old {
        let t = o.borrow().topic.clone();
        BY_TOPIC.with(|b| b.borrow_mut().remove(&t));
    }
    let rt = Rc::new(RefCell::new(rt));
    GROUPS.with(|g| g.borrow_mut().insert(gid.clone(), rt.clone()));
    BY_TOPIC.with(|b| b.borrow_mut().insert(topic, gid.clone()));
    if old.is_none() {
        let newest = store::events_of(&gid, f64::NEG_INFINITY, 1, true).await;
        let count = store::count_of(&gid).await;
        let mut r = rt.borrow_mut();
        r.last_ts = newest.first().and_then(|e| e["ts"].as_f64()).unwrap_or(0.0);
        r.count = count;
    }
    subscribe(&rt);
    Ok(rt)
}

struct Topics {
    ev: String,
    eph: String,
    to: String,
}

fn topics(rt: &Rt) -> Topics {
    Topics { ev: format!("teamsync/s/{}/ev", rt.topic), eph: format!("teamsync/s/{}/eph", rt.topic), to: format!("teamsync/s/{}/to/{}", rt.topic, rt.to_mine) }
}

fn subscribe(rt: &RtRef) {
    let Some(c) = client() else { return };
    let t = topics(&rt.borrow());
    c.subscribe(&t.ev, 1);
    c.subscribe(&t.eph, 0);
    c.subscribe(&t.to, 1);
    let r2 = rt.clone();
    dom::set_timeout((400.0 + js_sys::Math::random() * 600.0) as i32, move || {
        dom::spawn(async move {
            send_eph(&r2, json!({ "k": "probe" })).await;
        })
    });
}

fn unsubscribe(rt: &Rt) {
    let Some(c) = client() else { return };
    let t = topics(rt);
    for x in [t.ev, t.eph, t.to] {
        c.unsubscribe(&x);
    }
}

async fn save_rec(rt: &RtRef) {
    let rec = rt.borrow().rec.clone();
    let _ = store::put_space(&rec).await;
}

async fn seal(key: &JsValue, epoch: i64, inner: &Value) -> Option<String> {
    let (iv, ct) = crypto::encrypt(key, &inner.to_string()).await.ok()?;
    Some(json!({ "v": 1, "e": epoch, "iv": iv, "ct": ct }).to_string())
}

async fn publish(rt: &RtRef, topic: &str, inner: &Value, qos1: bool) -> bool {
    let Some(c) = client() else { return false };
    let (key, epoch) = {
        let r = rt.borrow();
        (r.key.clone(), r.rec["epoch"].as_i64().unwrap_or(1))
    };
    let Some(body) = seal(&key, epoch, inner).await else { return false };
    if body.len() > 60_000 {
        return false;
    }
    c.publish(topic, &body, if qos1 { PubOpts::QOS1 } else { PubOpts::default() });
    true
}

async fn send_eph(rt: &RtRef, mut inner: Value) -> bool {
    inner["fid"] = json!(me());
    let topic = topics(&rt.borrow()).eph;
    publish(rt, &topic, &inner, false).await
}

async fn make_event(gid: &str, ty: &str, body: Value) -> Option<Value> {
    let ev = json!({ "id": util::uuid(), "gid": gid, "author": me(), "type": ty, "body": body, "ts": dom::now() as i64 });
    let sig = crypto::sign(&ev).await?;
    let mut ev = ev;
    ev["sig"] = json!(sig);
    Some(ev)
}

pub async fn publish_event(gid: &str, ty: &str, body: Value) -> Option<Value> {
    let rt = get(gid)?;
    let rec = make_event(gid, ty, body).await?;
    ingest(&rt, vec![rec.clone()], "local").await;
    let topic = topics(&rt.borrow()).ev;
    publish(&rt, &topic, &json!({ "k": "ev", "ev": rec }), true).await;
    Some(rec)
}

fn valid_shape(r: &Value) -> bool {
    r["id"].as_str().is_some_and(|i| i.len() <= 64)
        && r["gid"].is_string()
        && r["author"].as_str().is_some_and(valid_fid)
        && r["type"].as_str().is_some_and(|t| t.len() <= 32)
        && r["ts"].as_f64().is_some_and(f64::is_finite)
        && r["sig"].is_string()
        && r["body"].is_object()
}

fn check_permission(rec: &Value, r: &Value) -> bool {
    let b = &r["body"];
    match r["type"].as_str().unwrap_or("") {
        "msg" => b["text"].as_str().is_some_and(|t| !t.is_empty() && t.encode_utf16().count() <= MAX_TEXT),
        "react" => b["target"].is_string() && b["e"].as_str().is_some_and(|e| e.encode_utf16().count() <= 16),
        "msg.del" => b["target"].is_string(),
        "rename" => b["name"].is_string(),
        "member.add" => b["fid"].as_str().is_some_and(valid_fid) && b["ik"].as_str().is_some_and(crypto::valid_key) && b["ek"].as_str().is_some_and(crypto::valid_key),
        "member.remove" => r["author"] == rec["owner"] && b["fid"].as_str().is_some_and(valid_fid),
        "member.leave" => r["author"] == b["fid"],
        "call.start" => b["callId"].is_string(),
        _ => false,
    }
}

fn apply_effects(rt: &RtRef, r: &Value) {
    let gid;
    let rotate;
    {
        let mut x = rt.borrow_mut();
        let rec = &mut x.rec;
        gid = rec["gid"].as_str().unwrap_or("").to_string();
        let b = &r["body"];
        let ts = r["ts"].as_f64().unwrap_or(0.0);
        match r["type"].as_str().unwrap_or("") {
            "rename" => {
                rec["name"] = json!(clean_name(b["name"].as_str().unwrap_or("")));
                rotate = false;
            }
            "member.add" => {
                let fid = b["fid"].as_str().unwrap_or("");
                let mut ms = members(rec);
                if !ms.iter().any(|m| m["fid"] == fid) && ms.len() < MAX_MEMBERS {
                    ms.push(json!({ "fid": fid, "name": clean_name(b["name"].as_str().unwrap_or("")), "ik": b["ik"], "ek": b["ek"], "joinedAt": ts }));
                    rec["members"] = Value::Array(ms);
                    let former: Vec<Value> = rec["former"].as_array().cloned().unwrap_or_default().into_iter().filter(|f| f["fid"] != fid).collect();
                    rec["former"] = Value::Array(former);
                }
                rotate = false;
            }
            "member.remove" | "member.leave" => {
                let fid = b["fid"].as_str().unwrap_or("").to_string();
                let ms = members(rec);
                if let Some(m) = ms.iter().find(|m| m["fid"] == fid.as_str()).cloned() {
                    rec["members"] = Value::Array(ms.into_iter().filter(|x| x["fid"] != fid.as_str()).collect());
                    let mut former = rec["former"].as_array().cloned().unwrap_or_default();
                    let mut m = m;
                    m["removedAt"] = json!(ts);
                    former.push(m);
                    rec["former"] = Value::Array(former);
                }
                let me = me();
                if fid == me {
                    rec["removed"] = json!(true);
                    rotate = false;
                } else if rec["owner"] == fid.as_str() {
                    let mut ms = members(rec);
                    ms.sort_by(|a, b| a["joinedAt"].as_f64().unwrap_or(0.0).total_cmp(&b["joinedAt"].as_f64().unwrap_or(0.0)));
                    rec["owner"] = ms.first().map(|m| m["fid"].clone()).unwrap_or(Value::Null);
                    rotate = rec["owner"] == me.as_str();
                } else {
                    rotate = rec["owner"] == me.as_str() && r["type"] == "member.leave";
                }
            }
            _ => rotate = false,
        }
    }
    if rotate {
        dom::set_timeout(1500, move || dom::spawn(async move { rotate_key(&gid).await }));
    }
}

async fn ingest(rt: &RtRef, records: Vec<Value>, source: &str) -> Vec<Value> {
    let gid = rt.borrow().rec["gid"].as_str().unwrap_or("").to_string();
    let now = dom::now();
    let mut list: Vec<Value> = records.into_iter().filter(valid_shape).filter(|r| r["gid"] == gid.as_str() && r["ts"].as_f64().unwrap_or(0.0) <= now + SKEW).collect();
    list.sort_by(|a, b| a["ts"].as_f64().unwrap_or(0.0).total_cmp(&b["ts"].as_f64().unwrap_or(0.0)).then_with(|| a["id"].as_str().cmp(&b["id"].as_str())));
    let mut accepted = Vec::new();
    for r in list {
        if store::has_event(r["id"].as_str().unwrap_or("")).await {
            continue;
        }
        let rec = rt.borrow().rec.clone();
        let Some(m) = member_of(&rec, r["author"].as_str().unwrap_or(""), r["ts"].as_f64()) else { continue };
        let Some(ik) = m["ik"].as_str().map(str::to_string) else { continue };
        if source != "local" {
            let mut unsigned = r.clone();
            let sig = unsigned.as_object_mut().and_then(|o| o.remove("sig")).and_then(|s| s.as_str().map(str::to_string)).unwrap_or_default();
            if !crypto::verify(&ik, &unsigned, &sig).await {
                continue;
            }
        }
        if !check_permission(&rt.borrow().rec, &r) {
            continue;
        }
        apply_effects(rt, &r);
        accepted.push(r);
    }
    if accepted.is_empty() {
        return Vec::new();
    }
    let added = store::add_events(accepted).await;
    if added.is_empty() {
        return Vec::new();
    }
    {
        let mut x = rt.borrow_mut();
        for r in &added {
            let ts = r["ts"].as_f64().unwrap_or(0.0);
            if ts > x.last_ts {
                x.last_ts = ts;
            }
            x.count += 1;
        }
    }
    let my = me();
    let incoming: Vec<&Value> = added.iter().filter(|r| r["type"] == "msg" && r["author"] != my.as_str()).collect();
    if !incoming.is_empty() {
        if !crate::space::group_view::is_viewing(&gid) {
            let rec_title = title_rec(&rt.borrow().rec);
            {
                let mut x = rt.borrow_mut();
                let unread = x.rec["unread"].as_u64().unwrap_or(0) + incoming.len() as u64;
                x.rec["unread"] = json!(unread);
            }
            if source != "sync" && !crate::shell::status::is_dnd() {
                let last = incoming[incoming.len() - 1];
                let name = display_name_rec(&rt.borrow().rec, last["author"].as_str().unwrap_or(""));
                let text: String = last["body"]["text"].as_str().unwrap_or("").chars().take(80).collect();
                toast::info(&format!("{name} → {rec_title}: {text}"));
            }
        }
        for r in &incoming {
            crate::shell::typing::remote_stopped(&format!("grp:{gid}"), r["author"].as_str().unwrap_or(""));
        }
    }
    save_rec(rt).await;
    let (g2, r2) = (gid.clone(), rt.clone());
    dom::spawn(async move {
        let k = store::prune(&g2).await;
        if k > 0 {
            let mut x = r2.borrow_mut();
            x.count = x.count.saturating_sub(k);
        }
    });
    let removed = rt.borrow().rec["removed"].as_bool().unwrap_or(false) && !rt.borrow().removed_handled;
    if removed {
        rt.borrow_mut().removed_handled = true;
        if rt.borrow().my_call.is_some() {
            leave_call(&gid);
        }
        let title = title_rec(&rt.borrow().rec);
        unsubscribe(&rt.borrow());
        let topic = rt.borrow().topic.clone();
        BY_TOPIC.with(|b| b.borrow_mut().remove(&topic));
        GROUPS.with(|g| g.borrow_mut().remove(&gid));
        let _ = store::delete_space(&gid).await;
        toast::warn(&tv("groups.removedToast", &[("group", &title)]));
        emit("ts:group", json!({ "gid": gid, "removed": true }));
        return added;
    }
    emit("ts:group", json!({ "gid": gid }));
    added
}

pub fn on_mqtt(topic: &str, payload: &mqtt::Payload) {
    let parts: Vec<&str> = topic.split('/').collect();
    if parts.len() < 4 {
        return;
    }
    let Some(gid) = BY_TOPIC.with(|b| b.borrow().get(parts[2]).cloned()) else { return };
    let Some(rt) = get(&gid) else { return };
    let kind = parts[3].to_string();
    let Some(env) = mqtt::payload_json(payload) else { return };
    dom::spawn(async move {
        let (key, epoch) = {
            let r = rt.borrow();
            (r.key.clone(), r.rec["epoch"].as_i64().unwrap_or(1))
        };
        if env["v"] != 1 || env["e"].as_i64() != Some(epoch) {
            return;
        }
        let Ok(text) = crypto::decrypt(&key, env["iv"].as_str().unwrap_or(""), env["ct"].as_str().unwrap_or("")).await else { return };
        let Ok(inner) = serde_json::from_str::<Value>(&text) else { return };
        if !inner.is_object() {
            return;
        }
        match kind.as_str() {
            "ev" if inner["k"] == "ev" => {
                ingest(&rt, vec![inner["ev"].clone()], "live").await;
            }
            "eph" => on_ephemeral(&rt, &inner),
            "to" if inner["k"] == "sres" => {
                if let Some(evs) = inner["events"].as_array() {
                    ingest(&rt, evs.iter().take(BATCH * 2).cloned().collect(), "sync").await;
                    if inner["done"].as_bool().unwrap_or(false) {
                        rt.borrow_mut().syncing = 0.0;
                    }
                }
            }
            _ => {}
        }
    });
}

fn on_ephemeral(rt: &RtRef, m: &Value) {
    let Some(fid) = m["fid"].as_str().filter(|f| valid_fid(f)).map(str::to_string) else { return };
    if fid == me() || member_of(&rt.borrow().rec, &fid, None).is_none() {
        return;
    }
    rt.borrow_mut().online.insert(fid.clone(), dom::now());
    let gid = rt.borrow().rec["gid"].as_str().unwrap_or("").to_string();
    match m["k"].as_str().unwrap_or("") {
        "probe" => {
            let r2 = rt.clone();
            dom::set_timeout((100.0 + js_sys::Math::random() * 900.0) as i32, move || dom::spawn(async move { send_heartbeat(&r2).await }));
        }
        "hb" => {
            let pending_changed = {
                let mut x = rt.borrow_mut();
                let epoch = x.rec["epoch"].clone();
                let pk: Vec<Value> = x.rec["pendingKeys"].as_array().cloned().unwrap_or_default();
                if m["epoch"] == epoch && pk.iter().any(|p| p == fid.as_str()) {
                    x.rec["pendingKeys"] = Value::Array(pk.into_iter().filter(|p| p != fid.as_str()).collect());
                    true
                } else {
                    false
                }
            };
            if pending_changed {
                let r2 = rt.clone();
                dom::spawn(async move { save_rec(&r2).await });
            }
            let their_last = m["last"].as_f64().unwrap_or(0.0);
            let their_n = m["n"].as_f64().unwrap_or(0.0);
            let (last, count) = (rt.borrow().last_ts, rt.borrow().count as f64);
            if their_last > last + 1000.0 || (their_n > count && their_last >= last) {
                let since = if their_n > count { (last - 6.0 * 3600.0 * 1000.0).max(0.0) } else { (last - 120_000.0).max(0.0) };
                request_sync(rt, &fid, since);
            }
            emit("ts:group-presence", json!({ "gid": gid }));
        }
        "sreq" if m["to"] == me().as_str() => {
            let (r2, f2, since) = (rt.clone(), fid.clone(), m["since"].as_f64().unwrap_or(0.0));
            dom::spawn(async move { serve_sync(&r2, &f2, since).await });
        }
        "typing" => {
            let name = display_name_rec(&rt.borrow().rec, &fid);
            crate::shell::typing::remote_typing(&format!("grp:{gid}"), &fid, &name, m["tv"].as_str().unwrap_or(""));
        }
        "call" => on_call_beacon(rt, &fid, m),
        "callleave" => {
            let changed = {
                let mut x = rt.borrow_mut();
                match x.call.as_mut().filter(|c| m["callId"] == c.call_id.as_str()) {
                    Some(c) => c.participants.remove(&fid).is_some() || true,
                    None => false,
                }
            };
            if changed {
                refresh_call(rt);
            }
        }
        _ => {}
    }
}

async fn send_heartbeat(rt: &RtRef) {
    let (epoch, last, n) = {
        let r = rt.borrow();
        (r.rec["epoch"].clone(), r.last_ts, r.count)
    };
    send_eph(rt, json!({ "k": "hb", "epoch": epoch, "last": last, "n": n })).await;
}

fn request_sync(rt: &RtRef, from: &str, since: f64) {
    let now = dom::now();
    {
        let mut x = rt.borrow_mut();
        if x.syncing > 0.0 && now - x.syncing < 10_000.0 {
            return;
        }
        x.syncing = now;
    }
    let (r2, f2) = (rt.clone(), from.to_string());
    dom::spawn(async move {
        send_eph(&r2, json!({ "k": "sreq", "to": f2, "since": since })).await;
    });
}

async fn serve_sync(rt: &RtRef, to: &str, since: f64) {
    let (gid, key, topic) = {
        let r = rt.borrow();
        if member_of(&r.rec, to, None).is_none() {
            return;
        }
        (r.rec["gid"].as_str().unwrap_or("").to_string(), r.rec["key"].as_str().unwrap_or("").to_string(), r.topic.clone())
    };
    let events = store::events_of(&gid, since, 2000, false).await;
    let to_topic = format!("teamsync/s/{topic}/to/{}", &crypto::hmac_hex(&key, &format!("to|{to}"))[..16]);
    if events.is_empty() {
        publish(rt, &to_topic, &json!({ "k": "sres", "events": [], "done": true }), true).await;
        return;
    }
    let mut i = 0;
    while i < events.len() {
        let chunk: Vec<Value> = events[i..(i + BATCH).min(events.len())].to_vec();
        let mut slice = chunk.clone();
        while slice.len() > 1 && Value::Array(slice.clone()).to_string().len() > 40_000 {
            slice.truncate(slice.len().div_ceil(2));
        }
        let done = i + BATCH >= events.len() && slice.len() == chunk.len();
        publish(rt, &to_topic, &json!({ "k": "sres", "events": slice, "done": done }), true).await;
        i += slice.len();
        dom::sleep(70).await;
    }
}

/// Deterministic room id/password for the group call of this epoch.
pub fn call_room(gid: &str) -> Option<(String, String)> {
    let rt = get(gid)?;
    let r = rt.borrow();
    let key = r.rec["key"].as_str().unwrap_or("");
    let epoch = r.rec["epoch"].as_i64().unwrap_or(1);
    let id = format!("gc-{}", &crypto::hmac_hex(key, &format!("call|{gid}|{epoch}"))[..24]);
    let pw = crypto::hmac_hex(key, &format!("callpw|{gid}|{epoch}"))[..24].to_string();
    Some((id, pw))
}

fn active_call_rt(rt: &RtRef) -> Option<Call> {
    let mut x = rt.borrow_mut();
    let now = dom::now();
    let empty = match x.call.as_mut() {
        Some(c) => {
            c.participants.retain(|_, seen| now - *seen <= CALL_STALE);
            c.participants.is_empty()
        }
        None => return None,
    };
    if empty {
        x.call = None;
    }
    x.call.clone()
}

pub fn active_call(gid: &str) -> Option<Call> {
    get(gid).and_then(|r| active_call_rt(&r))
}

fn on_call_beacon(rt: &RtRef, fid: &str, m: &Value) {
    let (Some(call_id), Some(started_at), Some(by)) = (m["callId"].as_str(), m["startedAt"].as_f64(), m["startedBy"].as_str().filter(|b| valid_fid(b))) else { return };
    let gid = rt.borrow().rec["gid"].as_str().unwrap_or("").to_string();
    let ring;
    {
        let mut x = rt.borrow_mut();
        let fresh = x.call.as_ref().is_none_or(|c| c.call_id != call_id);
        if fresh {
            if let Some(c) = x.call.as_mut().filter(|c| !c.participants.is_empty() && c.started_at <= started_at) {
                // An older call is still running: they'll converge on ours.
                c.participants.insert(fid.to_string(), dom::now());
                drop(x);
                refresh_call(rt);
                return;
            }
            x.call = Some(Call { call_id: call_id.into(), started_at: started_at.min(dom::now()), started_by: by.into(), participants: HashMap::new() });
        }
        let call = {
            let c = x.call.as_mut().unwrap();
            c.participants.insert(fid.to_string(), dom::now());
            c.clone()
        };
        if x.my_call.as_ref().is_some_and(|mc| mc.call_id != call.call_id && call.started_at < mc.started_at) {
            x.my_call = Some(Call { participants: HashMap::new(), ..call.clone() });
        }
        ring = fresh && x.seen_calls.insert(call_id.to_string()) && x.my_call.is_none() && !crate::room::in_room();
    }
    if ring {
        crate::space::group_view::ring(&gid);
    }
    refresh_call(rt);
}

fn refresh_call(rt: &RtRef) {
    active_call_rt(rt);
    let gid = rt.borrow().rec["gid"].clone();
    emit("ts:group-call", json!({ "gid": gid }));
}

pub fn in_my_call(gid: &str) -> bool {
    let room = state::with(|s| s.room.clone());
    !room.is_empty() && call_room(gid).is_some_and(|(id, _)| id == room)
}

async fn beacon_loop() {
    let rts: Vec<RtRef> = GROUPS.with(|g| g.borrow().values().cloned().collect());
    for rt in rts {
        let gid = rt.borrow().rec["gid"].as_str().unwrap_or("").to_string();
        let my_call = rt.borrow().my_call.clone();
        if let Some(mc) = my_call {
            if in_my_call(&gid) {
                send_eph(&rt, json!({ "k": "call", "callId": mc.call_id, "startedAt": mc.started_at, "startedBy": mc.started_by, "name": state::my_name() })).await;
                let mut x = rt.borrow_mut();
                if x.call.as_ref().is_none_or(|c| c.call_id != mc.call_id) {
                    x.call = Some(Call { participants: HashMap::new(), ..mc.clone() });
                }
                if let Some(c) = x.call.as_mut() {
                    c.participants.insert(me(), dom::now());
                }
            } else if !crate::room::in_room() {
                send_eph(&rt, json!({ "k": "callleave", "callId": mc.call_id })).await;
                let mut x = rt.borrow_mut();
                if let Some(c) = x.call.as_mut() {
                    c.participants.remove(&me());
                }
                x.my_call = None;
            }
        }
        refresh_call(&rt);
    }
}

pub async fn start_or_join_call(gid: &str) {
    let Some(rt) = get(gid) else { return };
    let Some((id, pw)) = call_room(gid) else { return };
    let room = state::with(|s| s.room.clone());
    if room == id {
        crate::shell::core::set_view("call", None);
        return;
    }
    if !room.is_empty() {
        if !crate::modals::confirm(&t("groups.leaveCurrentTitle"), &t("groups.leaveCurrentBody")).await {
            return;
        }
        crate::room::disconnect_app();
        dom::sleep(400).await;
    }
    let ptt = crate::storage::get("teamsync_ptt_enabled").as_deref() == Some("1");
    let title = title_rec(&rt.borrow().rec);
    let current = active_call_rt(&rt).filter(|c| !c.participants.is_empty());
    let opts = |joining| crate::room::StartOptions { room_id: id.clone(), password: pw.clone(), ptt, server_name: title.clone(), joining, sfw: false, game_mode: false, relay: false };
    if let Some(c) = current {
        rt.borrow_mut().my_call = Some(Call { participants: HashMap::new(), ..c });
        state::with_mut(|s| s.is_joining = true);
        toast::info(&t("groups.joiningCall"));
        if !crate::room::start_app(opts(true), None).await {
            rt.borrow_mut().my_call = None;
            return;
        }
        let (r2, id2) = (rt.clone(), id.clone());
        dom::set_timeout(15_000, move || {
            let stale = state::with(|s| s.room == id2 && s.is_joining && s.peers.is_empty());
            if stale {
                state::with_mut(|s| s.is_joining = false);
                crate::room::disconnect_app();
                r2.borrow_mut().my_call = None;
                toast::warn(&t("groups.callGone"));
            }
        });
    } else {
        rt.borrow_mut().my_call = Some(Call { call_id: util::uuid(), started_at: dom::now(), started_by: me(), participants: HashMap::new() });
        state::with_mut(|s| s.is_joining = false);
        if !crate::room::start_app(opts(false), None).await {
            rt.borrow_mut().my_call = None;
            return;
        }
        let call_id = rt.borrow().my_call.as_ref().map(|c| c.call_id.clone()).unwrap_or_default();
        let g2 = gid.to_string();
        dom::spawn(async move {
            publish_event(&g2, "call.start", json!({ "callId": call_id })).await;
        });
    }
    let mc = rt.borrow().my_call.clone();
    if let Some(mc) = mc {
        rt.borrow_mut().call = Some(Call { participants: HashMap::from([(me(), dom::now())]), ..mc.clone() });
        send_eph(&rt, json!({ "k": "call", "callId": mc.call_id, "startedAt": mc.started_at, "startedBy": mc.started_by, "name": state::my_name() })).await;
    }
    refresh_call(&rt);
}

pub fn leave_call(gid: &str) {
    let rt = get(gid);
    if let Some(rt) = &rt {
        if let Some(mc) = rt.borrow().my_call.clone() {
            let r2 = rt.clone();
            dom::spawn(async move {
                send_eph(&r2, json!({ "k": "callleave", "callId": mc.call_id })).await;
            });
        }
    }
    if crate::room::in_room() {
        crate::room::disconnect_app();
    }
    if let Some(rt) = rt {
        {
            let mut x = rt.borrow_mut();
            x.my_call = None;
            if let Some(c) = x.call.as_mut() {
                c.participants.remove(&me());
            }
        }
        refresh_call(&rt);
    }
}

fn member_entry_for_me() -> Option<Value> {
    let keys = crypto::public_keys_sync()?;
    let name = state::my_name();
    Some(json!({ "fid": me(), "name": if name.is_empty() { me() } else { name }, "ik": keys["ik"], "ek": keys["ek"], "joinedAt": dom::now() }))
}

fn wire_members(rec: &Value) -> Value {
    Value::Array(
        members(rec)
            .iter()
            .map(|m| json!({ "fid": m["fid"], "name": m["name"], "ik": m["ik"], "ek": m["ek"], "joinedAt": m["joinedAt"] }))
            .collect(),
    )
}

pub async fn create_group(friend_ids: Vec<String>, name: &str) -> Option<(String, Vec<String>)> {
    crypto::public_keys().await?;
    let gid = util::uuid();
    let rec = json!({
        "gid": gid, "name": clean_name(name), "owner": me(), "epoch": 1, "key": crypto::new_group_key(),
        "members": [member_entry_for_me()?], "former": [], "createdAt": dom::now(),
        "unread": 0, "pendingInvites": [], "pendingKeys": []
    });
    store::put_space(&rec).await.ok()?;
    let rt = activate(rec).await.ok()?;
    let mut pending = Vec::new();
    let mut ready = Vec::new();
    for fid in friend_ids.into_iter().take(MAX_MEMBERS - 1) {
        let keys = if valid_fid(&fid) && fid != me() { crypto::peer_keys(&fid) } else { None };
        let Some(keys) = keys else {
            pending.push(fid);
            continue;
        };
        let fname = state::with(|s| s.friends.get(&fid).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.clone());
        publish_event(&gid, "member.add", json!({ "fid": fid, "name": clean_name(&fname), "ik": keys["ik"], "ek": keys["ek"] })).await;
        ready.push((fid, keys));
    }
    for (fid, keys) in &ready {
        send_invite(&rt, fid, keys).await;
    }
    rt.borrow_mut().rec["pendingInvites"] = json!(pending);
    save_rec(&rt).await;
    for fid in &pending {
        crate::shell::profile::request(fid, 0, true);
    }
    emit("ts:group", json!({ "gid": gid }));
    Some((gid, pending))
}

async fn wrap_key_for(rt: &RtRef, ek: &str, purpose: &str) -> Option<Value> {
    let (secret, gid) = {
        let r = rt.borrow();
        (json!({ "key": r.rec["key"], "epoch": r.rec["epoch"] }).to_string(), r.rec["gid"].as_str().unwrap_or("").to_string())
    };
    crypto::wrap_for(ek, &secret, &gid, purpose).await.ok()
}

/// 'invalid' | 'already' | 'full' | 'pending' | 'sent'
pub async fn invite(gid: &str, fid: &str) -> &'static str {
    let Some(rt) = get(gid) else { return "invalid" };
    if !valid_fid(fid) || fid == me() {
        return "invalid";
    }
    let ms = members(&rt.borrow().rec);
    if ms.iter().any(|m| m["fid"] == fid) {
        return "already";
    }
    if ms.len() >= MAX_MEMBERS {
        return "full";
    }
    let Some(keys) = crypto::peer_keys(fid) else {
        {
            let mut x = rt.borrow_mut();
            let mut p: Vec<Value> = x.rec["pendingInvites"].as_array().cloned().unwrap_or_default();
            if !p.iter().any(|v| v == fid) {
                p.push(json!(fid));
            }
            x.rec["pendingInvites"] = Value::Array(p);
        }
        save_rec(&rt).await;
        crate::shell::profile::request(fid, 0, true);
        return "pending";
    };
    let fname = state::with(|s| s.friends.get(fid).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| fid.into());
    publish_event(gid, "member.add", json!({ "fid": fid, "name": clean_name(&fname), "ik": keys["ik"], "ek": keys["ek"] })).await;
    send_invite(&rt, fid, &keys).await;
    {
        let mut x = rt.borrow_mut();
        let p: Vec<Value> = x.rec["pendingInvites"].as_array().cloned().unwrap_or_default().into_iter().filter(|v| v != fid).collect();
        x.rec["pendingInvites"] = Value::Array(p);
    }
    save_rec(&rt).await;
    "sent"
}

async fn send_invite(rt: &RtRef, fid: &str, keys: &Value) -> bool {
    let Some(c) = client() else { return false };
    let Some(wrapped) = wrap_key_for(rt, keys["ek"].as_str().unwrap_or(""), "grp-invite").await else { return false };
    let rec = rt.borrow().rec.clone();
    let mut payload = json!({
        "type": "grp_invite", "fromId": me(), "fromName": state::my_name(), "gid": rec["gid"], "epoch": rec["epoch"],
        "name": rec["name"], "owner": rec["owner"], "createdAt": rec["createdAt"],
        "members": wire_members(&rec), "wrapped": wrapped, "ts": dom::now() as i64
    });
    let Some(sig) = crypto::sign(&payload).await else { return false };
    payload["sig"] = json!(sig);
    c.publish(&format!("teamsync/user/{fid}/events"), &payload.to_string(), PubOpts::QOS1);
    true
}

async fn rotate_key(gid: &str) {
    let Some(rt) = get(gid) else { return };
    if rt.borrow().rec["owner"] != me().as_str() {
        return;
    }
    let rec = {
        let mut x = rt.borrow_mut();
        x.rec["key"] = json!(crypto::new_group_key());
        let e = x.rec["epoch"].as_i64().unwrap_or(1) + 1;
        x.rec["epoch"] = json!(e);
        let me = me();
        let pk: Vec<Value> = members(&x.rec).iter().filter(|m| m["fid"] != me.as_str()).map(|m| m["fid"].clone()).collect();
        x.rec["pendingKeys"] = Value::Array(pk);
        x.rec.clone()
    };
    save_rec(&rt).await;
    if let Ok(next) = activate(rec).await {
        deliver_keys(&next, None).await;
    }
    emit("ts:group", json!({ "gid": gid }));
}

async fn deliver_keys(rt: &RtRef, only: Option<&str>) {
    let Some(c) = client() else { return };
    let rec = rt.borrow().rec.clone();
    let pending: Vec<String> = rec["pendingKeys"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    for m in members(&rec) {
        let fid = m["fid"].as_str().unwrap_or("");
        let Some(ek) = m["ek"].as_str() else { continue };
        if fid == me() || only.is_some_and(|o| o != fid) || !pending.iter().any(|p| p == fid) {
            continue;
        }
        let Some(wrapped) = wrap_key_for(rt, ek, "grp-key").await else { continue };
        let mut payload = json!({
            "type": "grp_key", "fromId": me(), "gid": rec["gid"], "epoch": rec["epoch"], "name": rec["name"], "owner": rec["owner"],
            "members": wire_members(&rec), "wrapped": wrapped, "ts": dom::now() as i64
        });
        let Some(sig) = crypto::sign(&payload).await else { continue };
        payload["sig"] = json!(sig);
        c.publish(&format!("teamsync/user/{fid}/events"), &payload.to_string(), PubOpts::QOS1);
        dom::sleep(40).await;
    }
}

fn valid_members(list: &Value) -> bool {
    list.as_array().is_some_and(|l| {
        (1..=MAX_MEMBERS).contains(&l.len())
            && l.iter().all(|m| m["fid"].as_str().is_some_and(valid_fid) && m["ik"].as_str().is_some_and(crypto::valid_key) && m["ek"].as_str().is_some_and(crypto::valid_key))
    })
}

fn clean_members(list: &Value) -> Value {
    Value::Array(
        list.as_array()
            .into_iter()
            .flatten()
            .map(|m| json!({ "fid": m["fid"], "name": clean_name(m["name"].as_str().unwrap_or("")), "ik": m["ik"], "ek": m["ek"], "joinedAt": m["joinedAt"].as_f64().filter(|v| *v > 0.0).unwrap_or_else(dom::now) }))
            .collect(),
    )
}

fn strip_sig(v: &Value) -> (Value, String) {
    let mut u = v.clone();
    let sig = u.as_object_mut().and_then(|o| o.remove("sig")).and_then(|s| s.as_str().map(str::to_string)).unwrap_or_default();
    (u, sig)
}

pub fn on_personal_event(data: &Value) {
    let data = data.clone();
    dom::spawn(async move { personal_event(data).await });
}

async fn personal_event(data: Value) {
    ensure_started().await;
    let from = data["fromId"].as_str().unwrap_or("").to_string();
    let Some(gid) = data["gid"].as_str().filter(|g| g.len() <= 64).map(str::to_string) else { return };
    if !valid_fid(&from) {
        return;
    }
    let me = me();
    let in_members = |d: &Value| d["members"].as_array().is_some_and(|l| l.iter().any(|m| m["fid"] == me.as_str()));
    match data["type"].as_str() {
        Some("grp_invite") => {
            let Some(friend) = state::with(|s| s.friends.get(&from).cloned()) else { return };
            if friend.temporary || friend.is_muted || !valid_members(&data["members"]) || !in_members(&data) {
                return;
            }
            let Some(sender) = data["members"].as_array().and_then(|l| l.iter().find(|m| m["fid"] == from.as_str()).cloned()) else { return };
            let known = crypto::peer_keys(&from);
            if known.as_ref().is_some_and(|k| k["ik"] != sender["ik"]) {
                return; // key mismatch
            }
            let (unsigned, sig) = strip_sig(&data);
            if !crypto::verify(sender["ik"].as_str().unwrap_or(""), &unsigned, &sig).await {
                return;
            }
            if known.is_none() {
                crypto::remember_peer(&from, &json!({ "ik": sender["ik"], "ek": sender["ek"] }));
            }
            let existing = get(&gid);
            let epoch = data["epoch"].as_i64().unwrap_or(0);
            if existing.as_ref().is_some_and(|e| e.borrow().rec["epoch"].as_i64().unwrap_or(0) >= epoch && !e.borrow().rec["removed"].as_bool().unwrap_or(false)) {
                return;
            }
            let Ok(text) = crypto::unwrap(&data["wrapped"], &gid, "grp-invite").await else { return };
            let Ok(info) = serde_json::from_str::<Value>(&text) else { return };
            if !info["key"].is_string() || info["epoch"].as_i64() != Some(epoch) {
                return;
            }
            let (former, unread) = existing.map(|e| (e.borrow().rec["former"].clone(), e.borrow().rec["unread"].clone())).unwrap_or((json!([]), json!(0)));
            let rec = json!({
                "gid": gid, "name": clean_name(data["name"].as_str().unwrap_or("")),
                "owner": data["owner"].as_str().filter(|o| valid_fid(o)).unwrap_or(&from),
                "epoch": epoch, "key": info["key"], "members": clean_members(&data["members"]),
                "former": if former.is_array() { former } else { json!([]) },
                "createdAt": data["createdAt"].as_f64().filter(|v| *v > 0.0).unwrap_or_else(dom::now),
                "unread": unread, "pendingInvites": [], "pendingKeys": []
            });
            if store::put_space(&rec).await.is_err() {
                return;
            }
            let Ok(rt) = activate(rec).await else { return };
            let who = if friend.name.is_empty() { data["fromName"].as_str().unwrap_or(&from).to_string() } else { friend.name };
            toast::ok(&tv("groups.invitedToast", &[("name", &who), ("group", &title_rec(&rt.borrow().rec))]));
            emit("ts:group", json!({ "gid": gid }));
        }
        Some("grp_key") => {
            let Some(rt) = get(&gid) else { return };
            let epoch = data["epoch"].as_i64().unwrap_or(0);
            let rec = rt.borrow().rec.clone();
            if epoch <= rec["epoch"].as_i64().unwrap_or(0) || rec["owner"] != from.as_str() {
                return;
            }
            let Some(owner) = member_of(&rec, &from, None) else { return };
            if !valid_members(&data["members"]) || !in_members(&data) {
                return;
            }
            let (unsigned, sig) = strip_sig(&data);
            if !crypto::verify(owner["ik"].as_str().unwrap_or(""), &unsigned, &sig).await {
                return;
            }
            let Ok(text) = crypto::unwrap(&data["wrapped"], &gid, "grp-key").await else { return };
            let Ok(info) = serde_json::from_str::<Value>(&text) else { return };
            if info["epoch"].as_i64() != Some(epoch) {
                return;
            }
            let rec = {
                let mut x = rt.borrow_mut();
                x.rec["key"] = info["key"].clone();
                x.rec["epoch"] = json!(epoch);
                x.rec["members"] = clean_members(&data["members"]);
                x.rec["owner"] = data["owner"].clone();
                x.rec.clone()
            };
            save_rec(&rt).await;
            if let Ok(next) = activate(rec).await {
                dom::set_timeout(300, move || dom::spawn(async move { send_heartbeat(&next).await }));
            }
            emit("ts:group", json!({ "gid": gid }));
        }
        _ => {}
    }
}

pub fn on_friend_online(fid: &str) {
    if !STARTED.with(|s| s.get()) {
        return;
    }
    if crypto::peer_keys(fid).is_none() {
        let f = fid.to_string();
        dom::set_timeout((800.0 + js_sys::Math::random() * 1500.0) as i32, move || crate::shell::profile::request(&f, 0, true));
    }
    let f = fid.to_string();
    dom::set_timeout(2500, move || dom::spawn(async move { retry_pending(Some(&f)).await }));
}

async fn retry_pending(only: Option<&str>) {
    let rts: Vec<RtRef> = GROUPS.with(|g| g.borrow().values().cloned().collect());
    for rt in rts {
        let (gid, pending, has_keys_pending, owner_is_me) = {
            let r = rt.borrow();
            (
                r.rec["gid"].as_str().unwrap_or("").to_string(),
                r.rec["pendingInvites"].as_array().cloned().unwrap_or_default(),
                r.rec["pendingKeys"].as_array().is_some_and(|a| !a.is_empty()),
                r.rec["owner"] == me().as_str(),
            )
        };
        for fid in pending.iter().filter_map(|v| v.as_str()) {
            if only.is_some_and(|o| o != fid) {
                continue;
            }
            if crypto::peer_keys(fid).is_some() {
                invite(&gid, fid).await;
            }
        }
        if has_keys_pending && owner_is_me {
            deliver_keys(&rt, only).await;
        }
    }
}

pub async fn send_message(gid: &str, text: &str) -> Option<Value> {
    let mut t = crate::shell::emoji::replace_shortcodes(text.trim());
    if t.is_empty() {
        return None;
    }
    let res = crate::chat::check_text_with_ai(&t).await;
    if !res.ok {
        toast::danger(&crate::i18n::t("toast.aiContentBlocked"));
        t = res.text;
        if t.is_empty() {
            return None;
        }
    }
    let units: Vec<u16> = t.encode_utf16().take(MAX_TEXT).collect();
    publish_event(gid, "msg", json!({ "text": String::from_utf16_lossy(&units) })).await
}

pub async fn react(gid: &str, target: &str, e: &str, remove: bool) {
    publish_event(gid, "react", json!({ "target": target, "e": e, "op": if remove { "remove" } else { "add" } })).await;
}

pub async fn delete_message(gid: &str, target: &str) {
    publish_event(gid, "msg.del", json!({ "target": target })).await;
}

pub async fn rename(gid: &str, name: &str) {
    publish_event(gid, "rename", json!({ "name": clean_name(name) })).await;
}

pub async fn kick(gid: &str, fid: &str) {
    let Some(rt) = get(gid) else { return };
    if rt.borrow().rec["owner"] != me().as_str() || fid == me() {
        return;
    }
    publish_event(gid, "member.remove", json!({ "fid": fid })).await;
    rotate_key(gid).await;
}

pub async fn leave(gid: &str) {
    let Some(rt) = get(gid) else { return };
    if rt.borrow().my_call.is_some() {
        leave_call(gid);
    }
    publish_event(gid, "member.leave", json!({ "fid": me() })).await;
    dom::sleep(300).await;
    unsubscribe(&rt.borrow());
    let topic = rt.borrow().topic.clone();
    BY_TOPIC.with(|b| b.borrow_mut().remove(&topic));
    GROUPS.with(|g| g.borrow_mut().remove(gid));
    let _ = store::delete_space(gid).await;
    emit("ts:group", json!({ "gid": gid, "removed": true }));
}

pub fn send_typing(gid: &str) {
    let Some(rt) = get(gid) else { return };
    crate::shell::typing::local_activity(&format!("grp:{gid}"), move |verb| {
        dom::spawn(async move {
            send_eph(&rt, json!({ "k": "typing", "tv": verb })).await;
        })
    });
}

pub async fn load_events(gid: &str, limit: usize) -> Vec<Value> {
    if get(gid).is_none() {
        return Vec::new();
    }
    store::events_of(gid, f64::NEG_INFINITY, limit, true).await
}

pub fn mark_read(gid: &str) {
    let Some(rt) = get(gid) else { return };
    if rt.borrow().rec["unread"].as_u64().unwrap_or(0) == 0 {
        return;
    }
    rt.borrow_mut().rec["unread"] = json!(0);
    let r2 = rt.clone();
    dom::spawn(async move { save_rec(&r2).await });
    emit("ts:group", json!({ "gid": gid }));
}

async fn ensure_started() {
    if !STARTED.with(|s| s.get()) {
        start().await;
    }
}

pub async fn start() {
    if STARTED.with(|s| s.get()) || STARTING.with(|s| s.replace(true)) {
        return;
    }
    if me().is_empty() || crypto::public_keys().await.is_none() {
        STARTING.with(|s| s.set(false));
        return;
    }
    for rec in store::all_spaces().await {
        if rec["removed"].as_bool().unwrap_or(false) || rec["kind"] == "server" {
            continue;
        }
        if let Err(e) = activate(rec.clone()).await {
            crate::warn!("group could not be opened: {} {}", rec["gid"], js::js_err(e));
        }
    }
    STARTED.with(|s| s.set(true));
    STARTING.with(|s| s.set(false));
    let ids = vec![
        dom::set_interval(HB_EVERY, || {
            for rt in GROUPS.with(|g| g.borrow().values().cloned().collect::<Vec<_>>()) {
                dom::spawn(async move { send_heartbeat(&rt).await });
            }
        }),
        dom::set_interval(BEACON_EVERY, || dom::spawn(beacon_loop())),
        dom::set_interval(60_000, || dom::spawn(async { retry_pending(None).await })),
    ];
    TIMERS.with(|t| t.borrow_mut().extend(ids));
    emit("ts:group", json!({}));
}

pub fn stop() {
    for id in TIMERS.with(|t| std::mem::take(&mut *t.borrow_mut())) {
        dom::clear_interval(id);
    }
    for (_, rt) in GROUPS.with(|g| std::mem::take(&mut *g.borrow_mut())) {
        unsubscribe(&rt.borrow());
    }
    BY_TOPIC.with(|b| b.borrow_mut().clear());
    STARTED.with(|s| s.set(false));
    STARTING.with(|s| s.set(false));
    store::reset();
}

pub fn on_connect(_c: &Rc<Client>) {
    for rt in GROUPS.with(|g| g.borrow().values().cloned().collect::<Vec<_>>()) {
        subscribe(&rt);
    }
}

#[derive(Clone)]
pub struct ListEntry {
    pub gid: String,
    pub title: String,
    pub members: Vec<Value>,
    pub owner: String,
    pub unread: u64,
    pub last_ts: f64,
    /// Start time of the call running in the group, if any.
    pub call: Option<f64>,
}

pub fn list() -> Vec<ListEntry> {
    GROUPS.with(|g| g.borrow().values().cloned().collect::<Vec<_>>())
        .into_iter()
        .filter(|rt| !rt.borrow().rec["removed"].as_bool().unwrap_or(false))
        .map(|rt| {
            let call = active_call_rt(&rt).map(|c| c.started_at);
            let r = rt.borrow();
            ListEntry {
                gid: r.rec["gid"].as_str().unwrap_or("").into(),
                title: title_rec(&r.rec),
                members: members(&r.rec),
                owner: r.rec["owner"].as_str().unwrap_or("").into(),
                unread: r.rec["unread"].as_u64().unwrap_or(0),
                last_ts: if r.last_ts > 0.0 { r.last_ts } else { r.rec["createdAt"].as_f64().unwrap_or(0.0) },
                call,
            }
        })
        .collect()
}

pub fn get_entry(gid: &str) -> Option<ListEntry> {
    list().into_iter().find(|e| e.gid == gid)
}

pub fn online_of(gid: &str) -> HashMap<String, f64> {
    get(gid).map(|r| r.borrow().online.clone()).unwrap_or_default()
}

pub fn total_unread() -> usize {
    GROUPS.with(|g| g.borrow().values().map(|r| r.borrow().rec["unread"].as_u64().unwrap_or(0) as usize).sum())
}

pub fn init() {
    dom::on_el(dom::document().as_ref(), "ts:peerkeys", |e| {
        let fid = wasm_bindgen::JsCast::dyn_ref::<web_sys::CustomEvent>(&e).and_then(|c| js::get_str(&c.detail(), "fid"));
        if let Some(fid) = fid.filter(|_| STARTED.with(|s| s.get())) {
            dom::spawn(async move { retry_pending(Some(&fid)).await });
        }
    });
}

pub fn pending_invites(gid: &str) -> Vec<String> {
    get(gid)
        .map(|r| r.borrow().rec["pendingInvites"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}
