//! Rich presence: my status (online/idle/dnd/invisible with expiry), custom
//! status, auto-idle, and what friends / room peers publish
//! (port of js/status.js). Wire fields: `v:2, st, cs{t,e}, act{n,sid,el}, pr`.

use crate::i18n::t;
use crate::shell::ui::esc;
use crate::{bridge, dom, state, storage};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use wasm_bindgen::JsCast;

const IDLE_KEY: &str = "teamsync_auto_idle_minutes";
const VALID: &[&str] = &["online", "idle", "dnd", "invisible"];
pub const DURATIONS: &[&str] = &["15m", "1h", "8h", "24h", "3d", "forever"];

fn duration_ms(key: &str) -> Option<f64> {
    let m = 60_000.0;
    Some(match key {
        "15m" => 15.0 * m,
        "1h" => 60.0 * m,
        "8h" => 480.0 * m,
        "24h" => 1440.0 * m,
        "3d" => 4320.0 * m,
        _ => return None,
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Custom {
    pub t: String,
    pub e: String,
    pub until: Option<f64>,
    /// Seçilen temizleme kuralı (düzenleme penceresi aynı seçimle açılsın).
    pub clear: Option<String>,
}

const CUSTOM_CLEAR: &[&str] = &["30m", "1h", "4h", "today", "never"];

#[derive(Default)]
struct Mine {
    status: String,
    until: Option<f64>,
    custom: Option<Custom>,
    auto_idle: bool,
}

thread_local! {
    static ME: RefCell<Mine> = RefCell::new(Mine { status: "online".into(), ..Default::default() });
    static LOADED_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    static PRESENCE_OF: RefCell<HashMap<String, Value>> = RefCell::new(HashMap::new());
    static BOUND: Cell<bool> = const { Cell::new(false) };
}

fn emit(name: &str, detail: Option<&str>) {
    let d = detail.map(|fid| crate::jsobj! { "fid" => fid }).unwrap_or(wasm_bindgen::JsValue::NULL);
    dom::dispatch_custom(dom::document().as_ref(), name, &d);
}

fn key(fid: &str) -> String {
    format!("teamsync_status_{fid}")
}

pub fn sanitize_custom(raw: &Value, keep_until: bool) -> Option<Custom> {
    if !raw.is_object() {
        return None;
    }
    let clean = |s: &str| -> String {
        let one: String = s.split(['\r', '\n']).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
        one.trim().chars().take(128).collect()
    };
    let text = raw["t"].as_str().or_else(|| raw["text"].as_str()).map(clean).unwrap_or_default();
    let emoji: String = raw["e"].as_str().or_else(|| raw["emoji"].as_str()).unwrap_or("").trim().chars().take(8).collect();
    if text.is_empty() && emoji.is_empty() {
        return None;
    }
    Some(Custom {
        t: text,
        e: emoji,
        until: if keep_until { raw["until"].as_f64() } else { None },
        clear: raw["clear"].as_str().filter(|c| keep_until && CUSTOM_CLEAR.contains(c)).map(str::to_string),
    })
}

fn load() {
    let fid = state::friend_id();
    if fid.is_empty() {
        return;
    }
    LOADED_FOR.with(|l| *l.borrow_mut() = Some(fid.clone()));
    let saved = storage::get_value(&key(&fid));
    ME.with(|m| {
        let mut m = m.borrow_mut();
        m.status = saved["status"].as_str().filter(|s| VALID.contains(s)).unwrap_or("online").to_string();
        m.until = saved["until"].as_f64();
        m.custom = sanitize_custom(&saved["custom"], true);
        m.auto_idle = false;
    });
}

fn save() {
    let fid = state::friend_id();
    if fid.is_empty() {
        return;
    }
    let v = ME.with(|m| {
        let m = m.borrow();
        json!({
            "status": m.status,
            "until": m.until,
            "custom": m.custom.as_ref().map(|c| {
                let mut o = json!({ "t": c.t, "e": c.e, "until": c.until });
                if let Some(k) = &c.clear {
                    o["clear"] = json!(k);
                }
                o
            })
        })
    });
    storage::set_json(&key(&fid), &v);
}

fn ensure_loaded() {
    let fid = state::friend_id();
    if !fid.is_empty() && LOADED_FOR.with(|l| l.borrow().as_deref() != Some(fid.as_str())) {
        load();
    }
}

fn expire() -> bool {
    let now = dom::now();
    let changed = ME.with(|m| {
        let mut m = m.borrow_mut();
        let mut ch = false;
        if m.until.is_some_and(|u| now >= u) {
            m.status = "online".into();
            m.until = None;
            ch = true;
        }
        if m.custom.as_ref().and_then(|c| c.until).is_some_and(|u| now >= u) {
            m.custom = None;
            ch = true;
        }
        ch
    });
    if changed {
        save();
        // Süreyi hangi çağrı doldurursa doldursun ekran yenilensin; çizim
        // ortasında tetiklenmesin diye ertelenir.
        dom::spawn(async { emit("ts:status", None) });
    }
    changed
}

pub fn raw_status() -> String {
    ensure_loaded();
    expire();
    ME.with(|m| m.borrow().status.clone())
}

pub fn effective() -> String {
    let s = raw_status();
    if s == "online" && ME.with(|m| m.borrow().auto_idle) {
        "idle".into()
    } else {
        s
    }
}

pub fn is_dnd() -> bool {
    effective() == "dnd"
}

pub fn is_invisible() -> bool {
    effective() == "invisible"
}

pub fn custom_active() -> Option<Custom> {
    ensure_loaded();
    expire();
    ME.with(|m| m.borrow().custom.clone()).map(|c| Custom { until: None, clear: None, ..c })
}

pub fn until() -> Option<f64> {
    ensure_loaded();
    ME.with(|m| m.borrow().until)
}

fn end_of_today() -> f64 {
    let d = js_sys::Date::new_0();
    d.set_hours(23);
    d.set_minutes(59);
    d.set_seconds(59);
    d.set_milliseconds(999);
    d.get_time()
}

fn publish_now() {
    crate::presence::publish_presence();
}

/// Invisible: say "offline" a few times (late subscribers, retained races).
fn publish_offline_burst() {
    for delay in [0, 700, 1600] {
        dom::set_timeout(delay, || {
            if !is_invisible() {
                return;
            }
            let fid = state::friend_id();
            if let Some(c) = state::global_mqtt().filter(|c| c.connected()) {
                if !fid.is_empty() {
                    c.publish(
                        &format!("teamsync/user/{fid}/presence"),
                        &json!({ "online": false, "id": fid }).to_string(),
                        crate::mqtt::PubOpts::default(),
                    );
                }
            }
        });
    }
}

pub fn set_status(status: &str, duration: &str) {
    if !VALID.contains(&status) {
        return;
    }
    ensure_loaded();
    let was_invisible = is_invisible();
    ME.with(|m| {
        let mut m = m.borrow_mut();
        m.status = status.into();
        m.until = if status == "online" { None } else { duration_ms(duration).map(|d| dom::now() + d) };
    });
    save();
    if status == "invisible" {
        publish_offline_burst();
    } else {
        publish_now();
    }
    if was_invisible && status != "invisible" {
        publish_now();
    }
    emit("ts:status", None);
}

/// `clear`: 30m / 1h / 4h / today / never.
pub fn set_custom(text: &str, emoji: &str, clear: &str) {
    ensure_loaded();
    let c = sanitize_custom(&json!({ "t": text, "e": emoji }), false).map(|mut c| {
        c.until = match clear {
            "30m" => Some(dom::now() + 30.0 * 60_000.0),
            "1h" => Some(dom::now() + 60.0 * 60_000.0),
            "4h" => Some(dom::now() + 240.0 * 60_000.0),
            "today" => Some(end_of_today()),
            _ => None,
        };
        c.clear = Some(if CUSTOM_CLEAR.contains(&clear) { clear } else { "never" }.to_string());
        c
    });
    ME.with(|m| m.borrow_mut().custom = c);
    save();
    publish_now();
    emit("ts:status", None);
}

/// Presence payload for my friends; `None` while invisible.
pub fn build_presence(mut base: Value) -> Option<Value> {
    let st = effective();
    if st == "invisible" {
        return None;
    }
    base["v"] = json!(2);
    base["st"] = json!(st);
    if let Some(c) = custom_active() {
        base["cs"] = json!({ "t": c.t, "e": c.e });
    }
    if let Some(a) = crate::shell::activity::presence_field() {
        base["act"] = a;
    }
    let rev = crate::shell::profile::rev();
    if rev > 0 {
        base["pr"] = json!(rev);
    }
    Some(base)
}

/// Presence carried inside room hellos (invisible shows as online in a room).
pub fn room_presence() -> Option<Value> {
    let st = effective();
    let mut out = json!({ "st": if st == "invisible" { "online".to_string() } else { st } });
    if let Some(a) = crate::shell::activity::presence_field() {
        out["act"] = a;
    }
    Some(out)
}

fn sanitize_act(raw: &Value, prev: Option<&Value>) -> Value {
    let Some(name) = raw["n"].as_str().map(|n| n.replace(['\r', '\n'], " ").trim().chars().take(80).collect::<String>()).filter(|n| !n.is_empty()) else {
        return Value::Null;
    };
    let sid = raw["sid"].as_i64().filter(|s| *s > 0 && *s < 100_000_000).unwrap_or(0);
    let el = raw["el"].as_f64().filter(|e| e.is_finite() && *e >= 0.0).map(|e| e.min(7.0 * 24.0 * 3600.0 * 1000.0)).unwrap_or(0.0);
    let candidate = dom::now() - el;
    // Keep the previous local start unless it drifted (avoids timer jitter).
    let start = prev
        .filter(|p| p["n"].as_str() == Some(name.as_str()))
        .and_then(|p| p["startLocal"].as_f64())
        .filter(|s| (s - candidate).abs() < 5000.0)
        .unwrap_or(candidate);
    json!({ "k": "play", "n": name, "sid": sid, "startLocal": start })
}

fn cs_key(v: &Value) -> String {
    if v.is_object() {
        format!("{}|{}", v["e"].as_str().unwrap_or(""), v["t"].as_str().unwrap_or(""))
    } else {
        String::new()
    }
}

fn act_key(v: &Value, with_sid: bool) -> String {
    if !v.is_object() {
        return String::new();
    }
    if with_sid {
        format!("{}|{}|{}", v["n"].as_str().unwrap_or(""), v["sid"], v["startLocal"])
    } else {
        format!("{}|{}", v["n"].as_str().unwrap_or(""), v["startLocal"])
    }
}

/// Stores a friend's rich presence; true when something visible changed.
pub fn ingest_presence(fid: &str, data: &Value) -> bool {
    if fid.is_empty() || !data.is_object() {
        return false;
    }
    let prev = PRESENCE_OF.with(|p| p.borrow().get(fid).cloned()).unwrap_or(Value::Null);
    let st = data["st"].as_str().filter(|s| ["online", "idle", "dnd"].contains(s)).unwrap_or("online");
    let cs = sanitize_custom(&data["cs"], false).map(|c| json!({ "t": c.t, "e": c.e })).unwrap_or(Value::Null);
    let act = sanitize_act(&data["act"], prev.get("act").filter(|a| a.is_object()));
    let pr = data["pr"].as_i64().filter(|p| *p > 0).unwrap_or(0);
    let v = data["v"].as_i64().unwrap_or(1);
    let next = json!({ "st": st, "cs": cs, "act": act, "pr": pr, "v": v, "at": dom::now() });
    let changed = prev["st"].as_str() != Some(st) || cs_key(&prev["cs"]) != cs_key(&cs) || act_key(&prev["act"], true) != act_key(&act, true);
    PRESENCE_OF.with(|p| p.borrow_mut().insert(fid.to_string(), next));
    if pr > 0 {
        crate::shell::profile::on_rev_seen(fid, pr);
    }
    if changed {
        emit("ts:presence", Some(fid));
    }
    changed
}

pub fn clear_presence(fid: &str) {
    if PRESENCE_OF.with(|p| p.borrow_mut().remove(fid)).is_some() {
        emit("ts:presence", Some(fid));
    }
}

pub fn ingest_room_presence(peer_id: &str, data: &Value) {
    if peer_id.is_empty() || !data.is_object() {
        return;
    }
    let prev = state::with(|s| s.room_presence_of.get(peer_id).cloned()).unwrap_or(Value::Null);
    let st = data["st"].as_str().filter(|s| ["online", "idle", "dnd"].contains(s)).unwrap_or("online");
    let act = sanitize_act(&data["act"], prev.get("act").filter(|a| a.is_object()));
    let changed = prev["st"].as_str() != Some(st) || act_key(&prev["act"], false) != act_key(&act, false);
    state::with_mut(|s| s.room_presence_of.insert(peer_id.to_string(), json!({ "st": st, "act": act })));
    if changed {
        crate::shell::tiles::update(peer_id);
    }
}

pub fn status_of(fid: &str) -> String {
    if !state::with(|s| s.friends.get(fid).is_some_and(|f| f.online)) {
        return "offline".into();
    }
    PRESENCE_OF.with(|p| p.borrow().get(fid).and_then(|v| v["st"].as_str().map(str::to_string))).unwrap_or_else(|| "online".into())
}

pub fn presence_of(fid: &str) -> Option<Value> {
    if !state::with(|s| s.friends.get(fid).is_some_and(|f| f.online)) {
        return None;
    }
    PRESENCE_OF.with(|p| p.borrow().get(fid).cloned())
}

pub fn idle_minutes() -> u32 {
    storage::get(IDLE_KEY).and_then(|v| v.trim().parse::<u32>().ok()).filter(|v| *v >= 1).map(|v| v.min(240)).unwrap_or(10)
}

pub fn set_auto_idle(on: bool) {
    let next = on && !crate::room::in_room();
    let changed = ME.with(|m| {
        let mut m = m.borrow_mut();
        let ch = m.auto_idle != next;
        m.auto_idle = next;
        ch
    });
    if changed {
        publish_now();
        emit("ts:status", None);
    }
}

async fn poll_idle() {
    if state::friend_id().is_empty() {
        return;
    }
    let secs = bridge::get_system_idle_time().await;
    if !secs.is_finite() {
        return;
    }
    if secs >= idle_minutes() as f64 * 60.0 {
        set_auto_idle(true);
    } else if secs < 15.0 {
        set_auto_idle(false);
    }
}

pub fn open_custom_dialog() {
    let cur = custom_active().unwrap_or_default();
    let overlay = dom::create("div");
    overlay.set_class_name("modal ts-custom-status-modal");
    dom::set_attr(&overlay, "data-i18n-ignore", "");
    overlay.set_inner_html(&format!(
        r#"
      <div class="mcard ts-cs-card" role="dialog" aria-modal="true">
        <h3>{}</h3>
        <div class="ts-cs-row">
          <input class="ts-cs-emoji" maxlength="8" value="{}" placeholder="{}" aria-label="{}" />
          <input class="ts-cs-text" maxlength="128" value="{}" placeholder="{}" />
        </div>
        <label class="ts-cs-label">{}</label>
        <select class="ts-cs-clear">
          <option value="today">{}</option>
          <option value="4h">{}</option>
          <option value="1h">{}</option>
          <option value="30m">{}</option>
          <option value="never">{}</option>
        </select>
        <div class="mactions">
          <button type="button" class="btn-sec ts-cs-clearbtn">{}</button>
          <button type="button" class="btn-sec ts-cs-cancel">{}</button>
          <button type="button" class="btn-pri ts-cs-save">{}</button>
        </div>
      </div>"#,
        esc(&t("status.customTitle")),
        esc(&cur.e),
        esc(&t("status.customEmoji")),
        esc(&t("status.customEmoji")),
        esc(&cur.t),
        esc(&t("status.customPlaceholder")),
        esc(&t("status.clearAfter")),
        esc(&t("status.clearToday")),
        esc(&t("status.clear4h")),
        esc(&t("status.clear1h")),
        esc(&t("status.clear30m")),
        esc(&t("status.clearNever")),
        esc(&t("status.clearCustom")),
        esc(&t("common.cancel")),
        esc(&t("common.save")),
    ));
    let _ = dom::body().append_child(&overlay);
    // "Hiçbir zaman" seçili durum düzenlenince sessizce bugüne düşmesin.
    if let Some(saved) = ME.with(|m| m.borrow().custom.clone()) {
        let key = saved.clear.unwrap_or_else(|| if saved.until.is_some() { "today" } else { "never" }.into());
        if let Some(sel) = dom::qs_in(&overlay, ".ts-cs-clear").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok()) {
            sel.set_value(&key);
        }
    }
    let o2 = overlay.clone();
    dom::on_el(&overlay, "mousedown", move |e| {
        if dom::event_target_el(&e).is_some_and(|t| o2.is_same_node(Some(&t))) {
            o2.remove();
        }
    });
    let q = |sel: &str| dom::qs_in(&overlay, sel);
    if let Some(b) = q(".ts-cs-cancel") {
        let o = overlay.clone();
        dom::on_el(&b, "click", move |_| o.remove());
    }
    if let Some(b) = q(".ts-cs-clearbtn") {
        let o = overlay.clone();
        dom::on_el(&b, "click", move |_| {
            set_custom("", "", "never");
            o.remove();
        });
    }
    let o3 = overlay.clone();
    let save = move || {
        let val = |sel: &str| dom::qs_in(&o3, sel).map(|e| dom::el_value(&e)).unwrap_or_default();
        set_custom(&val(".ts-cs-text"), &val(".ts-cs-emoji"), &val(".ts-cs-clear"));
        o3.remove();
    };
    if let Some(b) = q(".ts-cs-save") {
        let s = save.clone();
        dom::on_el(&b, "click", move |_| s());
    }
    if let Some(inp) = q(".ts-cs-text") {
        let o = overlay.clone();
        dom::on_el(&inp, "keydown", move |e| match dom::key_of(&e).as_str() {
            "Enter" => save(),
            "Escape" => o.remove(),
            _ => {}
        });
        dom::set_timeout(30, move || {
            let _ = inp.focus();
        });
    }
}

pub fn init() {
    if BOUND.with(|b| b.replace(true)) {
        return;
    }
    dom::set_interval(30_000, || dom::spawn(poll_idle()));
    bridge::listen("power-event", |v| {
        let name = v.as_string().unwrap_or_default();
        match name.as_str() {
            "lock-screen" | "suspend" => set_auto_idle(true),
            "unlock-screen" | "resume" => dom::spawn(poll_idle()),
            _ => {}
        }
    });
    for ev in ["mousedown", "keydown"] {
        dom::on_capture(dom::document().as_ref(), ev, |_: web_sys::Event| {
            if ME.with(|m| m.borrow().auto_idle) {
                set_auto_idle(false);
            }
        });
    }
    dom::set_interval(30_000, || {
        if state::friend_id().is_empty() {
            return;
        }
        ensure_loaded();
        let was_invisible = ME.with(|m| m.borrow().status == "invisible");
        if expire() {
            if was_invisible {
                publish_now();
            }
            publish_now();
        }
    });
}

/// Presence protocol version a friend last announced (acks need v2).
pub fn presence_version(fid: &str) -> i64 {
    PRESENCE_OF.with(|p| p.borrow().get(fid).and_then(|v| v["v"].as_i64())).unwrap_or(0)
}
