//! Reliable DM delivery (outbox + acks for v2 clients) and reactions
//! (port of js/dm-extras.js).

use crate::shell::ui::esc;
use crate::{dom, state, storage};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

const MAX_TRIES: u64 = 20;

thread_local! {
    static OUTBOX: RefCell<Map<String, Value>> = RefCell::new(Map::new());
    static LOADED_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Yeniden gidecek dosyalar: (hesap, arkadaş, mesaj kimliği).
    static FILES: RefCell<VecDeque<(String, String, String)>> = const { RefCell::new(VecDeque::new()) };
    static FILES_BUSY: Cell<bool> = const { Cell::new(false) };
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
        Some(_) if !fid.is_empty() => {
            state::publish_user_event(fid, payload, qos1);
            true
        }
        _ => false,
    }
}

fn is_online(fid: &str) -> bool {
    state::with(|s| s.friends.get(fid).is_some_and(|f| f.online))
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

fn queue(fid: &str, item: Value) {
    OUTBOX.with(|o| {
        let mut o = o.borrow_mut();
        let list = o.entry(fid.to_string()).or_insert_with(|| json!([]));
        if let Some(a) = list.as_array_mut() {
            a.push(item);
            if a.len() > 200 {
                let cut = a.len() - 200;
                a.drain(..cut);
            }
        }
    });
    persist();
}

/// Gönderilen DM'yi kuyruğa alır; `true` → mesaj "bekliyor" işaretlenmeli.
///  - onay destekleyen arkadaş: onay gelene kadar bekler;
///  - çevrimdışı ya da hiç gönderilemeyen mesaj: arkadaş çevrimiçi olunca
///    gönderilir; o an hâlâ eski sürümse BİR kez gönderilip kuyruktan düşer.
pub fn track(fid: &str, payload: &Value, unsent: bool) -> bool {
    ensure_loaded();
    let Some(mid) = payload["mid"].as_str() else { return false };
    let ack = supports_ack(fid);
    if !ack && !unsent && is_online(fid) {
        return false;
    }
    queue(fid, json!({ "mid": mid, "payload": payload, "at": dom::now(), "tries": if unsent { 0 } else { 1 }, "once": !ack }));
    true
}

/// Çevrimdışı görünen arkadaşa giden dosya: içerik mesaj geçmişinde durur.
pub fn track_file(fid: &str, mid: &str) {
    ensure_loaded();
    queue(fid, json!({ "mid": mid, "file": true, "at": dom::now() }));
}

pub fn send_ack(to: &str, mid: &str) {
    if !mid.is_empty() {
        publish(to, &json!({ "type": "dm_ack", "fromId": state::friend_id(), "mid": mid }), false);
    }
}

pub fn on_ack(data: &Value) {
    ensure_loaded();
    let (Some(fid), Some(mid)) = (data["fromId"].as_str(), data["mid"].as_str()) else { return };
    settle(fid, mid);
}

fn drop_item(fid: &str, mid: &str) {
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
}

fn take_flag(m: &mut Value, key: &str) -> bool {
    m.as_object_mut().and_then(|o| o.remove(key)).is_some()
}

/// Kuyruktan düşürür, "bekliyor / iletilemedi" notunu kaldırır.
fn settle(fid: &str, mid: &str) {
    drop_item(fid, mid);
    if with_message(fid, mid, |m| take_flag(m, "pending") | take_flag(m, "failed")).unwrap_or(false) {
        rerender(fid);
    }
}

/// "Bekliyor" → "iletilemedi" (ya da yalnızca not kalkar).
fn give_up(fid: &str, mid: &str, failed: bool) -> bool {
    with_message(fid, mid, |m| {
        let was = take_flag(m, "pending");
        if was && failed {
            m["failed"] = json!(true);
        }
        was
    })
    .unwrap_or(false)
}

/// Dosyalar tek tek gider: alıcı aynı anda en çok dördünü kabul ediyor.
fn resend_file(fid: &str, mid: &str) {
    let job = (state::friend_id(), fid.to_string(), mid.to_string());
    let known = FILES.with(|f| {
        let mut f = f.borrow_mut();
        let known = f.contains(&job);
        if !known {
            f.push_back(job);
        }
        known
    });
    if known || FILES_BUSY.with(|b| b.replace(true)) {
        return;
    }
    dom::spawn(async {
        while let Some((me, fid, mid)) = FILES.with(|f| f.borrow_mut().pop_front()) {
            if state::friend_id() != me || !is_pending(&fid, &mid) {
                continue;
            }
            let Some(m) = with_message(&fid, &mid, |m| m.clone()).filter(|m| m["content"].as_str().is_some_and(|c| !c.is_empty())) else {
                // İçerik yer açmak için silinmiş: gönderilemez.
                drop_item(&fid, &mid);
                if give_up(&fid, &mid, true) {
                    rerender(&fid);
                }
                continue;
            };
            if is_online(&fid) && crate::dm::resend_dm_file(&fid, &m).await && state::friend_id() == me {
                settle(&fid, &mid);
            }
        }
        FILES_BUSY.with(|b| b.set(false));
    });
}

pub fn resend(fid: &str) {
    ensure_loaded();
    if state::global_mqtt().filter(|c| c.connected()).is_none() {
        return;
    }
    let ack = supports_ack(fid);
    let (mut send, mut files, mut given_up) = (Vec::new(), Vec::new(), Vec::new());
    OUTBOX.with(|o| {
        let mut o = o.borrow_mut();
        let Some(list) = o.get_mut(fid).and_then(|l| l.as_array_mut()) else { return };
        list.retain_mut(|item| {
            let mid = item["mid"].as_str().unwrap_or("").to_string();
            if item["file"] == true {
                files.push(mid);
                return true;
            }
            let tries = item["tries"].as_u64().unwrap_or(0);
            if tries >= MAX_TRIES {
                // Son denemeden de onay gelmedi: sonsuza dek "gönderiliyor" kalmasın.
                given_up.push((mid, true));
                return false;
            }
            item["tries"] = json!(tries + 1);
            if ack {
                item["once"] = json!(false);
            }
            send.push(item["payload"].clone());
            if item["once"] == true {
                // Eski sürüm alıcı: bir kez gönder, onay bekleme.
                given_up.push((mid, false));
                return false;
            }
            true
        });
        if list.is_empty() {
            o.remove(fid);
        }
    });
    if send.is_empty() && files.is_empty() && given_up.is_empty() {
        return;
    }
    persist();
    for mid in files {
        resend_file(fid, &mid);
    }
    let me = state::friend_id();
    for (i, p) in send.into_iter().enumerate() {
        let (fid, me) = (fid.to_string(), me.clone());
        dom::set_timeout(120 * i as i32, move || {
            if state::friend_id() == me {
                publish(&fid, &p, false);
            }
        });
    }
    let mut cleared = false;
    for (mid, failed) in given_up {
        cleared |= give_up(fid, &mid, failed);
    }
    if cleared {
        rerender(fid);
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
    let Some(r) = m["reactions"].as_object_mut() else { return };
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
