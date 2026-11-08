//! Friends' "last seen" times, kept on this device per account.

use super::{days_ago, me};
use crate::i18n::{format_time, t, tv};
use crate::{dom, state, storage};
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Default)]
struct Map {
    owner: String,
    at: HashMap<String, f64>,
    dirty: bool,
}

thread_local! {
    static M: RefCell<Map> = RefCell::new(Map::default());
}

fn key(fid: &str) -> String {
    format!("teamsync_last_seen_{fid}")
}

fn load() {
    let me = me();
    if me.is_empty() {
        return;
    }
    M.with(|m| {
        let mut m = m.borrow_mut();
        if m.owner == me {
            return;
        }
        m.owner = me.clone();
        m.at = storage::get(&key(&me)).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        m.dirty = false;
    });
}

fn save() {
    M.with(|m| {
        let mut m = m.borrow_mut();
        if !m.dirty || m.owner.is_empty() {
            return;
        }
        m.dirty = false;
        if let Ok(s) = serde_json::to_string(&m.at) {
            storage::try_set(&key(&m.owner), &s);
        }
    });
}

pub fn scan() {
    load();
    let now = dom::now();
    let online: Vec<String> = state::with(|s| s.friends.iter().filter(|(_, f)| f.online).map(|(k, _)| k.clone()).collect());
    M.with(|m| {
        let mut m = m.borrow_mut();
        for fid in online {
            let st = crate::shell::status::status_of(&fid);
            if st != "offline" && st != "invisible" && m.at.get(&fid).is_none_or(|t| now - t > 5000.0) {
                m.at.insert(fid, now);
                m.dirty = true;
            }
        }
    });
}

pub fn at(fid: &str) -> f64 {
    load();
    M.with(|m| m.borrow().at.get(fid).copied().unwrap_or(0.0))
}

pub fn mark(fid: &str, ts: f64) {
    load();
    M.with(|m| {
        let mut m = m.borrow_mut();
        m.at.insert(fid.to_string(), ts);
        m.dirty = true;
    });
    save();
}

pub fn label(fid: &str) -> String {
    let ts = at(fid);
    if ts <= 0.0 {
        return String::new();
    }
    let diff = dom::now() - ts;
    if diff < 90_000.0 {
        return t("presence.justNow");
    }
    if diff < 3_600_000.0 {
        return tv("presence.minutesAgo", &[("n", &((diff / 60_000.0).round().max(1.0) as u32))]);
    }
    match days_ago(ts) {
        0 => tv("presence.hoursAgo", &[("n", &((diff / 3_600_000.0).round().max(1.0) as u32))]),
        1 => tv("presence.yesterday", &[("time", &format_time(ts, None))]),
        d if d < 7 => tv("presence.daysAgo", &[("n", &d)]),
        _ => super::date_fmt(ts, crate::jsobj! { "day" => "numeric", "month" => "long" }),
    }
}

pub fn init() {
    dom::set_interval(10_000, || {
        scan();
        save();
    });
    dom::on_el(dom::document().as_ref(), "ts:presence", |_| scan());
    dom::on_el(dom::window().as_ref(), "beforeunload", |_| {
        scan();
        save();
    });
}
